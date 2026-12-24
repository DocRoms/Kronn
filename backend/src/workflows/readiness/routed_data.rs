//! KT-2636. A routed HTTP error carries plain text. A jump can also bypass
//! the producer entirely. Neither path supplies structured step data.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::models::{
    ConditionAction, LivePageWriteOperation, StepType, Workflow, WorkflowStep, WorkflowWarning,
    WorkflowWarningKind,
};
use crate::workflows::{doctrine_warnings::can_emit, template::placeholders};

#[derive(Clone, Copy)]
struct Route<'a> {
    from: usize,
    to: usize,
    signal: &'a str,
    action: &'static str,
    plain_error: bool,
}

#[derive(Default, Clone)]
struct Routes<'a> {
    jumps: Vec<Route<'a>>,
    fallthrough: bool,
}

fn routes(steps: &[WorkflowStep]) -> Vec<Routes<'_>> {
    let mut edges = vec![Routes::default(); steps.len()];
    let mut reachable = BTreeSet::new();
    let mut pending = vec![0];
    while let Some(from) = pending.pop() {
        if from >= steps.len() || !reachable.insert(from) {
            continue;
        }
        let step = &steps[from];
        let mut seen = BTreeSet::new();
        // Only a successful step can continue without an explicit route.
        // For steps with a known success signal, a terminal rule or an
        // unconditional jump on that signal removes the sequential edge.
        let mut diverted = BTreeSet::new();
        for rule in &step.on_result {
            let signal = rule.contains.as_str();
            // The first matching rule wins. An HTTP failure emits both ERROR
            // and http_<status>, in the same response.
            if signal.is_empty() || !seen.insert(signal) || can_emit(step, signal) == Some(false) {
                continue;
            }
            if step.step_type == StepType::Exec {
                let paired = match signal {
                    "OK" => "exit_0",
                    "exit_0" => "OK",
                    "killed" => "ERROR",
                    _ if signal.starts_with("exit_") => "ERROR",
                    _ => "",
                };
                if seen.contains(paired) {
                    continue;
                }
            }
            if step.step_type == StepType::JsonData && signal != "OK"
                || step.step_type == StepType::TransformData && !matches!(signal, "OK" | "ERROR")
            {
                continue;
            }
            let http_failure = if step.step_type == StepType::ApiCall {
                match signal {
                    "ERROR" | "OK" | "PAGINATION_TRUNCATED" => false,
                    "NO_RESULTS" if step.api_extract.as_ref().is_some_and(|s| s.fail_on_empty) => {
                        false
                    }
                    _ => {
                        let Some(code) = signal
                            .strip_prefix("http_")
                            .and_then(|s| s.parse::<u16>().ok())
                        else {
                            continue;
                        };
                        if !(100..600).contains(&code) || signal != format!("http_{code}") {
                            continue;
                        }
                        !(200..300).contains(&code)
                    }
                }
            } else {
                false
            };
            if http_failure && seen.contains("ERROR") {
                continue;
            }
            let (action, to) = match &rule.action {
                ConditionAction::Skip => ("Skip", from + 2),
                ConditionAction::Goto {
                    step_name,
                    max_iterations,
                } if *max_iterations != Some(0) => {
                    let Some(to) = steps.iter().position(|s| s.name == *step_name) else {
                        continue;
                    };
                    ("Goto", to)
                }
                ConditionAction::Stop | ConditionAction::Guard => {
                    diverted.insert(signal);
                    continue;
                }
                _ => continue,
            };
            // A successful capped Goto can eventually fall through.
            if !matches!(
                rule.action,
                ConditionAction::Goto {
                    max_iterations: Some(_),
                    ..
                }
            ) {
                diverted.insert(signal);
            }
            if to < steps.len() {
                pending.push(to);
                edges[from].jumps.push(Route {
                    from,
                    to,
                    action,
                    signal,
                    plain_error: http_failure
                        || step.step_type == StepType::ApiCall && signal == "ERROR",
                });
            }
        }
        edges[from].fallthrough = match step.step_type {
            StepType::Exec => !diverted.contains("OK") && !diverted.contains("exit_0"),
            StepType::JsonData | StepType::TransformData => !diverted.contains("OK"),
            StepType::ApiCall => {
                !diverted.contains("OK")
                    || step.api_extract.as_ref().is_some_and(|s| s.fail_on_empty)
                        && !diverted.contains("NO_RESULTS")
            }
            _ => true,
        };
        if edges[from].fallthrough {
            pending.push(from + 1);
        }
    }
    edges
}

// Explore paths that still lack the producer's data. Reaching it successfully
// ends such a path, even if a loop first took us past it.
fn missing_at<'a>(producer: usize, edges: &[Routes<'a>]) -> Vec<Option<Route<'a>>> {
    let mut why = vec![None; edges.len()];
    let mut seen = vec![false; edges.len()];
    let mut work = VecDeque::from([(0, None)]);
    while let Some((at, cause)) = work.pop_front() {
        if at >= edges.len() || seen[at] {
            continue;
        }
        seen[at] = true;
        why[at] = cause;
        if at != producer && edges[at].fallthrough {
            work.push_back((at + 1, cause));
        }
        for &edge in &edges[at].jumps {
            if at == producer && !edge.plain_error {
                continue;
            }
            let bypass = at < producer && producer < edge.to;
            work.push_back((
                edge.to,
                if at == producer || bypass {
                    Some(edge)
                } else {
                    cause
                },
            ));
        }
    }
    why
}

pub(super) fn warnings(wf: &Workflow) -> Vec<WorkflowWarning> {
    let steps = &wf.steps;
    if steps.iter().all(|step| step.on_result.is_empty()) {
        return Vec::new();
    }
    let edges = routes(steps);
    if edges.iter().all(|node| node.jumps.is_empty()) {
        return Vec::new();
    }
    let mut readers = BTreeMap::<usize, Vec<(usize, String)>>::new();
    let mut warnings = Vec::new();
    for (i, reader) in steps.iter().enumerate() {
        for path in required_inputs(reader) {
            if let Some(field) = path.strip_prefix("previous_step.") {
                if structured(field) {
                    for edge in edges
                        .iter()
                        .flat_map(|node| &node.jumps)
                        .filter(|e| e.plain_error && e.to == i)
                    {
                        warnings.push(warning(wf, i, edge.from, &path, edge));
                    }
                }
                continue;
            }
            let Some(rest) = path.strip_prefix("steps.") else {
                continue;
            };
            let producer = steps[..i]
                .iter()
                .enumerate()
                .filter_map(|(idx, s)| {
                    let field = rest.strip_prefix(&s.name)?.strip_prefix('.')?;
                    structured(field).then_some((s.name.len(), idx))
                })
                .max();
            if let Some((_, idx)) = producer {
                readers.entry(idx).or_default().push((i, path));
            }
        }
    }
    for (producer, uses) in readers {
        let missing = missing_at(producer, &edges);
        for (reader, path) in uses {
            if let Some(edge) = &missing[reader] {
                warnings.push(warning(wf, reader, producer, &path, edge));
            }
        }
    }
    warnings
}

fn structured(field: &str) -> bool {
    matches!(
        field.split('.').next(),
        Some("data" | "data_json" | "summary" | "status")
    )
}

fn warning(
    wf: &Workflow,
    reader: usize,
    producer: usize,
    path: &str,
    edge: &Route<'_>,
) -> WorkflowWarning {
    let name = |i: usize| &wf.steps[i].name;
    let route = format!(
        "{} [{}] → {} → {}",
        name(edge.from),
        edge.signal,
        edge.action,
        name(edge.to)
    );
    let reason = if edge.from == producer {
        "renvoie uniquement un texte d’erreur"
    } else {
        "est ignorée"
    };
    WorkflowWarning {
        workflow_id: wf.id.clone(),
        workflow_name: wf.name.clone(),
        steps: vec![name(producer).clone(), name(reader).clone()],
        kind: WorkflowWarningKind::MissingStepData,
        message: format!(
            "Étape « {} » : lecture de {path}. Sur le parcours {route}, l’étape « {} » {reason}.",
            name(reader),
            name(producer)
        ),
        action:
            r#"Ajoutez ?? "null" après le filtre | sh éventuel ou évitez l’étape de lecture sur ce parcours."#
                .into(),
    }
}

// Inspect rendered fields only. An example in the description or a literal
// JsonData payload is not a request for the value.
fn required_inputs(step: &WorkflowStep) -> BTreeSet<String> {
    let mut templates: Vec<&str> = Vec::new();
    let mut typed = Vec::new();
    match step.step_type {
        StepType::Agent => {
            templates.push(&step.prompt_template);
            templates.extend(step.room_id.as_deref());
            if step.quick_prompt_id.is_some() && step.prompt_template.trim().is_empty() {
                templates.extend(step.quick_prompt_variables.values().map(String::as_str));
            }
        }
        StepType::Exec => {
            templates.extend(step.exec_args.iter().map(String::as_str));
            if step
                .exec_setup_command
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            {
                templates.extend(step.exec_setup_args.iter().map(String::as_str));
            }
            templates.extend(step.exec_stdin.as_deref());
        }
        StepType::ApiCall | StepType::BatchApiCall => {
            if step.step_type == StepType::BatchApiCall {
                templates.extend(step.batch_items_from.as_deref());
            }
            templates.extend(step.api_endpoint_path.as_deref());
            for map in [&step.api_headers, &step.api_query, &step.api_path_params]
                .into_iter()
                .flatten()
            {
                templates.extend(map.values().map(String::as_str));
            }
            if let Some(body) = &step.api_body {
                body_strings(body, &mut templates);
            }
        }
        StepType::BatchQuickPrompt => templates.extend(step.batch_items_from.as_deref()),
        StepType::Gate => {
            templates.extend(step.gate_message.as_deref());
            templates.extend(step.gate_notify_url.as_deref());
        }
        StepType::Notify => {
            if let Some(cfg) = &step.notify_config {
                templates.push(&cfg.url);
                templates.push(&cfg.body_template);
            }
        }
        StepType::SubWorkflow | StepType::TriggerWorkflow => {
            templates.extend(step.sub_workflow_variables.values().map(String::as_str));
        }
        StepType::CollectApiData => {
            if let Some(cfg) = &step.collect_api_data {
                for source in &cfg.sources {
                    templates.extend(source.variables.values().map(String::as_str));
                    if let Some(exec) = &source.quick_exec {
                        templates.extend(exec.args.iter().map(String::as_str));
                    }
                }
            }
        }
        StepType::DelegateSubtasks => {
            templates.push(&step.prompt_template);
            if let Some(cfg) = &step.delegate_subtasks {
                templates.push(&cfg.parent_task);
                templates.extend(cfg.target_branch.as_deref());
            }
        }
        StepType::Decide => {
            if let Some(cfg) = &step.decide {
                templates.push(&cfg.state);
            }
        }
        StepType::TaskBoard => {
            if let Some(cfg) = &step.task_board {
                for value in [
                    &cfg.tag,
                    &cfg.task,
                    &cfg.before,
                    &cfg.column,
                    &cfg.title,
                    &cfg.description,
                    &cfg.tags,
                ] {
                    templates.push(value);
                }
            }
        }
        StepType::TransformData => {
            if let Some(cfg) = &step.transform_data {
                typed.push(&cfg.input_from);
            }
        }
        StepType::PublishPageData => {
            if let Some(cfg) = &step.page_publish {
                templates.push(&cfg.page_id);
                for write in &cfg.writes {
                    if write.operation != LivePageWriteOperation::Clear {
                        typed.push(&write.value_from);
                    }
                    templates.extend(write.observed_at.as_deref());
                    templates.extend(write.dedupe_key.as_deref());
                }
            }
        }
        StepType::JsonData => {}
    }
    let typed: Vec<_> = typed
        .into_iter()
        .map(|s| {
            if s.contains("{{") {
                s.clone()
            } else {
                format!("{{{{{s}}}}}")
            }
        })
        .collect();
    templates.extend(typed.iter().map(String::as_str));
    templates
        .into_iter()
        .flat_map(|text| placeholders(text).unwrap_or_default())
        .filter(|(_, guarded)| !guarded)
        .map(|(path, _)| path.to_owned())
        .collect()
}

fn body_strings<'a>(body: &'a serde_json::Value, out: &mut Vec<&'a str>) {
    match body {
        serde_json::Value::Object(map) => map.values().for_each(|v| body_strings(v, out)),
        serde_json::Value::Array(items) => items.iter().for_each(|v| body_strings(v, out)),
        serde_json::Value::String(s) => out.push(s),
        _ => {}
    }
}
