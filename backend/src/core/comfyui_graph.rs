//! A ComfyUI graph a person saved, with the inputs and outputs they declared (KT-2729).
//! Nothing here knows a model or a node by its name: what a server can run is what its
//! own `/object_info` says.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::comfyui::{execution_ms, OutputFile};
use crate::models::{
    GraphDefinition, GraphInput, GraphInputKind, GraphMissing, GraphOutput, GraphRun, GraphTarget,
    MediaModality, MAX_MEDIA_SEED,
};

pub const MAX_GRAPH_BYTES: usize = 2 * 1024 * 1024;
const MAX_NODES: usize = 1000;
const MAX_DECLARED: usize = 40;
const MAX_FILES: usize = 32;
const MAX_TEXT: usize = 20_000;
pub const TIMEOUT_SECS: std::ops::RangeInclusive<u32> = 60..=6 * 3600;

type Nodes = Map<String, Value>;

/// The nodes of a graph in the API format, with why another one is refused.
pub fn nodes_of(graph: &Value) -> Result<&Nodes, String> {
    let nodes = graph.as_object().ok_or("a workflow is a JSON object")?;
    if nodes.get("nodes").is_some_and(Value::is_array) {
        return Err(
            "this file is the editor's format, which ComfyUI cannot run as it is. In ComfyUI, \
             use « Export (API) », or run it once and take it from the history"
                .into(),
        );
    }
    if nodes.is_empty() || nodes.len() > MAX_NODES {
        return Err(format!("a workflow has 1 to {MAX_NODES} nodes"));
    }
    for (id, node) in nodes {
        if !node["class_type"].is_string() || !node["inputs"].is_object() {
            return Err(format!("node {id} lacks its `class_type` or its `inputs`"));
        }
    }
    Ok(nodes)
}

/// A value that comes from another node: `["12", 0]`.
fn is_link(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|pair| pair.len() == 2 && pair[0].is_string() && pair[1].is_u64())
}

/// Limits no value can meet are refused at save, not at each launch.
fn sound_limits(min: Option<f64>, max: Option<f64>, whole: bool) -> Result<(), String> {
    if whole
        && [min, max]
            .iter()
            .flatten()
            .any(|limit| limit.fract() != 0.0)
    {
        return Err("the limits of a whole number are whole".into());
    }
    match (min, max) {
        (Some(min), Some(max)) if min > max => {
            Err(format!("its minimum {min} is above its maximum {max}"))
        }
        _ => Ok(()),
    }
}

fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Everything that must hold before a definition is saved.
pub fn validate(definition: &GraphDefinition) -> Result<(), String> {
    let nodes = nodes_of(&definition.graph)?;
    if definition.graph.to_string().len() > MAX_GRAPH_BYTES {
        return Err(format!(
            "a workflow is at most {} MB",
            MAX_GRAPH_BYTES / 1024 / 1024
        ));
    }
    if !TIMEOUT_SECS.contains(&definition.timeout_secs) {
        return Err(format!(
            "the time limit goes from {} to {} seconds",
            TIMEOUT_SECS.start(),
            TIMEOUT_SECS.end()
        ));
    }
    if let Some(endpoint) = &definition.endpoint {
        let plain = reqwest::Url::parse(endpoint).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        });
        if !plain {
            return Err("the address is http:// or https://, without a user name".into());
        }
    }
    if definition.inputs.len() > MAX_DECLARED || definition.outputs.len() > MAX_DECLARED {
        return Err(format!(
            "at most {MAX_DECLARED} inputs and {MAX_DECLARED} outputs"
        ));
    }
    let mut names = BTreeSet::new();
    let mut fed = BTreeSet::new();
    for input in &definition.inputs {
        let named = |problem: &str| format!("input « {} »: {problem}", input.name);
        if !valid_name(&input.name) || !names.insert(input.name.as_str()) {
            return Err(named("a name is unique, in a-z, 0-9 and _"));
        }
        if input.targets.is_empty() {
            return Err(named("it feeds no node"));
        }
        let whole = input.kind == GraphInputKind::Integer;
        sound_limits(input.min, input.max, whole).map_err(|problem| named(&problem))?;
        for target in &input.targets {
            let place = format!("{}.{}", target.node, target.field);
            let Some(node) = nodes.get(&target.node) else {
                return Err(named(&format!("there is no node {}", target.node)));
            };
            // A field left at its default may be absent from the graph: it is added.
            if node["inputs"].get(&target.field).is_some_and(is_link) {
                return Err(named(&format!("{place} comes from another node")));
            }
            if !fed.insert((target.node.as_str(), target.field.as_str())) {
                return Err(named(&format!("{place} is fed twice")));
            }
            if target.offset.is_some() && input.kind != GraphInputKind::Seed {
                return Err(named("only a seed has an offset"));
            }
            let numeric = matches!(input.kind, GraphInputKind::Integer | GraphInputKind::Number);
            if (target.min.is_some() || target.max.is_some()) && !numeric {
                return Err(named("only a number has a limit on a node"));
            }
            sound_limits(target.min, target.max, whole)
                .map_err(|problem| named(&format!("{place}: {problem}")))?;
        }
        if input.kind == GraphInputKind::Choice && input.choices.is_empty() {
            return Err(named("it has no choice to offer"));
        }
        if input.kind == GraphInputKind::Image && input.default.is_some() {
            return Err(named(
                "a picture has no default: it is a file of another run",
            ));
        }
        if let Some(default) = &input.default {
            accept(input, default)
                .map_err(|problem| named(&format!("default value: {problem}")))?;
        }
    }
    let mut names = BTreeSet::new();
    for output in &definition.outputs {
        let named = |problem: &str| format!("output « {} »: {problem}", output.name);
        if !valid_name(&output.name) || !names.insert(output.name.as_str()) {
            return Err(named("a name is unique, in a-z, 0-9 and _"));
        }
        if !nodes.contains_key(&output.node) {
            return Err(named(&format!("there is no node {}", output.node)));
        }
    }
    if !definition.outputs.iter().any(|output| output.default) {
        return Err("declare at least one output made by default".into());
    }
    Ok(())
}

/// What a person approved: the graph, its declarations, its time limit, and the address
/// it really runs at. Its name and its notes can change without asking again.
pub fn digest(definition: &GraphDefinition, address: &str) -> String {
    // Objects are written in the order of their keys: the same graph, the same digest.
    fn ordered(value: &Value, out: &mut String) {
        match value {
            Value::Object(map) => {
                let sorted: BTreeMap<_, _> = map.iter().collect();
                out.push('{');
                for (key, value) in sorted {
                    out.push_str(&Value::from(key.as_str()).to_string());
                    out.push(':');
                    ordered(value, out);
                    out.push(',');
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for item in items {
                    ordered(item, out);
                    out.push(',');
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let whole = serde_json::json!({
        "graph": definition.graph,
        "inputs": definition.inputs,
        "outputs": definition.outputs,
        "timeout_secs": definition.timeout_secs,
        "address": address.trim_end_matches('/'),
    });
    let mut text = String::new();
    ordered(&whole, &mut text);
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The value as the graph takes it, or what the input accepts.
fn accept(input: &GraphInput, value: &Value) -> Result<Value, String> {
    let in_range = |number: f64| {
        let low = input.min.is_none_or(|min| number >= min);
        let high = input.max.is_none_or(|max| number <= max);
        (low && high)
            .then_some(())
            .ok_or_else(|| match (input.min, input.max) {
                (Some(min), Some(max)) => format!("from {min} to {max}"),
                (Some(min), None) => format!("at least {min}"),
                (None, Some(max)) => format!("at most {max}"),
                (None, None) => unreachable!("no limit refuses nothing"),
            })
    };
    match input.kind {
        GraphInputKind::Text | GraphInputKind::Image => match value.as_str() {
            Some(text) if text.chars().count() <= MAX_TEXT => Ok(value.clone()),
            Some(_) => Err(format!("at most {MAX_TEXT} characters")),
            None => Err("a text".into()),
        },
        GraphInputKind::Integer => {
            let number = value.as_i64().ok_or("a whole number")?;
            in_range(number as f64)?;
            Ok(value.clone())
        }
        GraphInputKind::Number => {
            in_range(value.as_f64().filter(|n| n.is_finite()).ok_or("a number")?)?;
            Ok(value.clone())
        }
        GraphInputKind::Boolean => value
            .is_boolean()
            .then(|| value.clone())
            .ok_or_else(|| "true or false".into()),
        GraphInputKind::Choice => value
            .as_str()
            .filter(|asked| input.choices.iter().any(|choice| choice == asked))
            .map(Value::from)
            .ok_or_else(|| format!("one of {}", input.choices.join(", "))),
        GraphInputKind::Seed => value
            .as_u64()
            .filter(|seed| *seed <= MAX_MEDIA_SEED)
            .map(Value::from)
            .ok_or_else(|| format!("a whole number from 0 to {MAX_MEDIA_SEED}")),
    }
}

/// What a launch gives, by input name or through the words every generation takes.
#[derive(Debug, Default, Clone)]
pub struct Asked {
    pub inputs: Map<String, Value>,
    pub prompt: Option<String>,
    pub seed: Option<u64>,
    /// Ids of the pictures sent as references, in order.
    pub images: Vec<String>,
    /// Empty: the outputs made by default.
    pub outputs: Vec<String>,
}

/// What a launch asks for once checked: a value for each input, but a seed nobody chose,
/// and the outputs in their declared order. The same launch sent again gives the same.
pub fn resolve(
    definition: &GraphDefinition,
    asked: &Asked,
) -> Result<(BTreeMap<String, Value>, Vec<GraphOutput>), String> {
    let of_kind = |kind: GraphInputKind| -> Vec<&GraphInput> {
        definition
            .inputs
            .iter()
            .filter(|input| input.kind == kind)
            .collect()
    };
    let accepted = || match definition.inputs.len() {
        0 => "this workflow takes no input".to_string(),
        _ => format!("this workflow takes {}", described(&definition.inputs)),
    };
    let mut given = asked.inputs.clone();
    if let Some(unknown) = given
        .keys()
        .find(|name| !definition.inputs.iter().any(|input| input.name == **name))
    {
        return Err(format!("unknown input « {unknown} »: {}", accepted()));
    }
    let mut common = |kind: GraphInputKind, word: &str, values: Vec<Value>| {
        if values.is_empty() {
            return Ok(());
        }
        let places = of_kind(kind);
        // One picture per input, in order; a text or a seed only where one place exists.
        let fits = match kind {
            GraphInputKind::Image => values.len() <= places.len(),
            _ => places.len() == 1,
        };
        if !fits {
            return Err(format!(
                "`{word}` does not say which input it is for: use `inputs`; {}",
                accepted()
            ));
        }
        for (input, value) in places.iter().zip(values) {
            if given.insert(input.name.clone(), value).is_some() {
                return Err(format!(
                    "« {} » is given twice, in `inputs` and in `{word}`",
                    input.name
                ));
            }
        }
        Ok(())
    };
    common(
        GraphInputKind::Text,
        "prompt",
        asked
            .prompt
            .iter()
            .map(|text| Value::from(text.as_str()))
            .collect(),
    )?;
    common(
        GraphInputKind::Seed,
        "seed",
        asked.seed.map(Value::from).into_iter().collect(),
    )?;
    common(
        GraphInputKind::Image,
        "reference_asset_ids",
        asked
            .images
            .iter()
            .map(|id| Value::from(id.as_str()))
            .collect(),
    )?;

    let mut values = BTreeMap::new();
    for input in &definition.inputs {
        let value = match (given.get(&input.name), &input.default, input.kind) {
            (Some(value), _, _) => value.clone(),
            (None, None, GraphInputKind::Seed) => continue,
            (None, Some(default), _) => default.clone(),
            (None, None, _) => {
                return Err(format!("« {} » is needed: {}", input.name, accepted()));
            }
        };
        let value = accept(input, &value)
            .map_err(|expected| format!("« {} » must be {expected}", input.name))?;
        values.insert(input.name.clone(), value);
    }

    let known = |name: &String| definition.outputs.iter().any(|output| output.name == *name);
    if let Some(unknown) = asked.outputs.iter().find(|name| !known(name)) {
        let names: Vec<&str> = definition.outputs.iter().map(|o| o.name.as_str()).collect();
        return Err(format!(
            "unknown output « {unknown} »: {}",
            names.join(", ")
        ));
    }
    let outputs = definition
        .outputs
        .iter()
        .filter(|output| match asked.outputs.is_empty() {
            true => output.default,
            false => asked.outputs.contains(&output.name),
        })
        .cloned()
        .collect();
    Ok((values, outputs))
}

/// Gives a value to the seeds nobody chose.
pub fn draw_seeds(definition: &GraphDefinition, values: &mut BTreeMap<String, Value>, seed: u64) {
    for input in &definition.inputs {
        if input.kind == GraphInputKind::Seed {
            values
                .entry(input.name.clone())
                .or_insert_with(|| Value::from(seed.min(MAX_MEDIA_SEED)));
        }
    }
}

/// The inputs in one line, for a refusal or an agent choosing a workflow.
pub fn described(inputs: &[GraphInput]) -> String {
    let one = |input: &GraphInput| {
        let kind = input.kind.as_str();
        match input.default.is_some() || input.kind == GraphInputKind::Seed {
            true => format!("{} ({kind}, optional)", input.name),
            false => format!("{} ({kind})", input.name),
        }
    };
    inputs.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// The value one node gets: a seed with its offset, a number inside the node's own limits.
fn for_node(value: &Value, target: &GraphTarget) -> Value {
    if let (Some(offset), Some(seed)) = (target.offset, value.as_u64()) {
        return Value::from(seed + u64::from(offset));
    }
    let Some(number) = value
        .as_f64()
        .filter(|_| target.min.is_some() || target.max.is_some())
    else {
        return value.clone();
    };
    let kept = number
        .max(target.min.unwrap_or(f64::NEG_INFINITY))
        .min(target.max.unwrap_or(f64::INFINITY));
    match value.is_f64() || kept.fract() != 0.0 {
        true => Value::from(kept),
        false => Value::from(kept as i64),
    }
}

/// Takes out the outputs nobody asked for, with every node only they needed: ComfyUI
/// computes what its output nodes need, and refuses a graph for any node it holds.
fn prune(nodes: &mut Nodes, declared: &[GraphOutput], asked: &[GraphOutput]) {
    let kept: BTreeSet<&str> = asked.iter().map(|output| output.node.as_str()).collect();
    let mut leaving: Vec<String> = declared.iter().map(|output| output.node.clone()).collect();
    while let Some(id) = leaving.pop() {
        let feeds_another = nodes.values().any(|node| {
            let fields = node["inputs"].as_object().into_iter().flatten();
            fields
                .into_iter()
                .any(|(_, value)| is_link(value) && value[0] == id.as_str())
        });
        if kept.contains(id.as_str()) || feeds_another {
            continue;
        }
        let Some(gone) = nodes.remove(&id) else {
            continue;
        };
        let fields = gone["inputs"].as_object().into_iter().flatten();
        leaving.extend(
            fields
                .filter(|(_, value)| is_link(value))
                .filter_map(|(_, link)| link[0].as_str().map(str::to_string)),
        );
    }
}

/// The graph to send. `uploaded`: the file ComfyUI gave each picture, by input name.
pub fn build(
    definition: &GraphDefinition,
    run: &GraphRun,
    uploaded: &BTreeMap<String, String>,
) -> Result<Value, String> {
    let mut graph = definition.graph.clone();
    let nodes = graph.as_object_mut().ok_or("a workflow is a JSON object")?;
    for input in &definition.inputs {
        let Some(value) = run.inputs.get(&input.name) else {
            continue;
        };
        let value = match input.kind {
            GraphInputKind::Image => Value::from(
                uploaded
                    .get(&input.name)
                    .ok_or_else(|| format!("the picture « {} » was not sent", input.name))?
                    .as_str(),
            ),
            _ => value.clone(),
        };
        for target in &input.targets {
            let node = nodes
                .get_mut(&target.node)
                .ok_or_else(|| format!("there is no node {}", target.node))?;
            // The key as it is written: « sign_mode.fill » is one field.
            node["inputs"][target.field.as_str()] = for_node(&value, target);
        }
    }
    prune(nodes, &definition.outputs, &run.outputs);
    Ok(graph)
}

/// What the server lacks to run this very launch: its values in place, the outputs it
/// does not ask for taken out. Only a picture is not checked, sent just before the graph.
pub fn missing_for(
    definition: &GraphDefinition,
    run: &GraphRun,
    object_info: &Value,
) -> Result<Vec<GraphMissing>, String> {
    let pictures: Vec<GraphInput> = definition
        .inputs
        .iter()
        .filter(|input| input.kind == GraphInputKind::Image)
        .cloned()
        .collect();
    let to_send = pictures
        .iter()
        .map(|input| (input.name.clone(), String::new()))
        .collect();
    let graph = build(definition, run, &to_send)?;
    Ok(missing(&graph, &pictures, object_info))
}

/// What one field accepts, from its line in `/object_info`.
enum Accepted<'a> {
    /// A closed list of values.
    Listed(Vec<&'a Value>),
    /// Files a person sends: the list is what is there today.
    Sent,
    /// Each choice brings fields of its own, written `field.sub_field`.
    Branches(Vec<(&'a str, &'a Value)>),
    Free,
}

fn accepted(line: &Value) -> Accepted<'_> {
    let options = &line[1];
    let sent = [
        "image_upload",
        "video_upload",
        "audio_upload",
        "file_upload",
    ]
    .iter()
    .any(|kind| options[*kind] == true);
    if sent {
        return Accepted::Sent;
    }
    // A list ComfyUI fills from elsewhere is not the whole of it.
    if options.get("remote").is_some() {
        return Accepted::Free;
    }
    if let Some(list) = line[0].as_array() {
        return Accepted::Listed(list.iter().collect());
    }
    let list = options["options"].as_array();
    match (line[0].as_str(), list) {
        (Some("COMBO"), Some(list)) => Accepted::Listed(list.iter().collect()),
        (Some(kind), Some(list)) if kind.starts_with("COMFY_DYNAMICCOMBO") => Accepted::Branches(
            list.iter()
                .filter_map(|choice| Some((choice["key"].as_str()?, &choice["inputs"])))
                .collect(),
        ),
        _ => Accepted::Free,
    }
}

/// The declared line of a field, in the required or the optional inputs.
fn line_of<'a>(inputs: &'a Value, field: &str) -> Option<&'a Value> {
    ["required", "optional"]
        .iter()
        .find_map(|part| inputs[*part].get(field))
}

/// What the server lacks to run this graph: a node it does not have, or a value outside
/// a closed list, which is most often a model file. An empty answer does not promise the
/// graph works: some nodes exist and fail on a machine.
pub fn missing(graph: &Value, inputs: &[GraphInput], object_info: &Value) -> Vec<GraphMissing> {
    let Ok(nodes) = nodes_of(graph) else {
        return Vec::new();
    };
    // Its values come with the launch, checked then.
    let fed: BTreeSet<(&str, &str)> = inputs
        .iter()
        .flat_map(|input| &input.targets)
        .map(|target| (target.node.as_str(), target.field.as_str()))
        .collect();
    let mut found = Vec::new();
    for (id, node) in nodes {
        let class = node["class_type"].as_str().unwrap_or_default();
        let lacks = |field: Option<&str>, value: Option<String>| GraphMissing {
            node: id.clone(),
            class_type: class.to_string(),
            field: field.map(str::to_string),
            value,
        };
        let Some(known) = object_info.get(class) else {
            found.push(lacks(None, None));
            continue;
        };
        let Some(values) = node["inputs"].as_object() else {
            continue;
        };
        check_fields(&known["input"], "", values, &mut |field, value| {
            if !fed.contains(&(id.as_str(), field)) {
                let shown = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string);
                found.push(lacks(Some(field), Some(shown)));
            }
        });
    }
    found
}

fn check_fields(
    declared: &Value,
    prefix: &str,
    values: &Map<String, Value>,
    refuse: &mut dyn FnMut(&str, &Value),
) {
    for part in ["required", "optional"] {
        for (name, line) in declared[part].as_object().into_iter().flatten() {
            let field = format!("{prefix}{name}");
            let Some(value) = values.get(&field).filter(|value| !is_link(value)) else {
                continue;
            };
            match accepted(line) {
                Accepted::Free | Accepted::Sent => {}
                Accepted::Listed(list) => {
                    if !list.contains(&value) {
                        refuse(&field, value);
                    }
                }
                Accepted::Branches(branches) => {
                    match branches
                        .iter()
                        .find(|(key, _)| Some(*key) == value.as_str())
                    {
                        Some((_, own)) => check_fields(own, &format!("{field}."), values, refuse),
                        None => refuse(&field, value),
                    }
                }
            }
        }
    }
}

/// One gap in words.
pub fn said(gap: &GraphMissing) -> String {
    match (&gap.field, &gap.value) {
        (Some(field), Some(value)) => format!(
            "node {} ({}) has no « {value} » for {field}",
            gap.node, gap.class_type
        ),
        _ => format!("the node type {} (node {})", gap.class_type, gap.node),
    }
}

/// After the file the node writes: `props/barrel` gives `barrel`.
fn output_name(node: &Value) -> String {
    let prefix = node["inputs"]["filename_prefix"]
        .as_str()
        .unwrap_or_default();
    let last = prefix.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain: String = last
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(30)
        .collect();
    let name = plain.trim_matches('_');
    // ComfyUI's own default says nothing of the file.
    match name.starts_with(|c: char| c.is_ascii_lowercase()) && name != "comfyui" {
        true => name.to_string(),
        false => "result".into(),
    }
}

/// What the graph seems to take and make, for a person to correct: its pictures, its long
/// texts, its seeds together with the gaps between them, and its nodes that save.
pub fn suggest(graph: &Value, object_info: &Value) -> (Vec<GraphInput>, Vec<GraphOutput>) {
    let Ok(nodes) = nodes_of(graph) else {
        return Default::default();
    };
    let mut order: Vec<&String> = nodes.keys().collect();
    order.sort_by_key(|id| (id.parse::<u64>().unwrap_or(u64::MAX), id.as_str()));
    let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
    let mut seeds: Vec<(u64, GraphTarget)> = Vec::new();
    for id in order {
        let node = &nodes[id];
        let Some(known) = node["class_type"].as_str().and_then(|c| object_info.get(c)) else {
            continue;
        };
        for (field, value) in node["inputs"].as_object().into_iter().flatten() {
            let Some(line) = line_of(&known["input"], field).filter(|_| !is_link(value)) else {
                continue;
            };
            let target = GraphTarget {
                node: id.clone(),
                field: field.clone(),
                offset: None,
                min: None,
                max: None,
            };
            let is_seed = line[1]["control_after_generate"] == true
                || field == "seed"
                || field.ends_with("_seed");
            if let (true, Some(seed)) = (is_seed, value.as_u64()) {
                seeds.push((seed, target));
            } else if matches!(accepted(line), Accepted::Sent) {
                inputs.push(input_of(
                    "image",
                    GraphInputKind::Image,
                    None,
                    target,
                    &inputs,
                ));
            } else if line[0] == "STRING" && line[1]["multiline"] == true {
                let text = Some(value.clone()).filter(Value::is_string);
                inputs.push(input_of(
                    "text",
                    GraphInputKind::Text,
                    text,
                    target,
                    &inputs,
                ));
            }
        }
        if known["output_node"] == true {
            if let Some(kind) = saved_kind(node, nodes, object_info) {
                outputs.push(GraphOutput {
                    name: numbered(
                        &output_name(node),
                        outputs.iter().map(|o: &GraphOutput| o.name.as_str()),
                    ),
                    node: id.clone(),
                    kind,
                    default: true,
                });
            }
        }
    }
    if let Some(first) = seeds.iter().map(|(seed, _)| *seed).min() {
        let targets = seeds
            .into_iter()
            .map(|(seed, target)| GraphTarget {
                // Two seeds far apart were drawn apart: they are not an offset.
                offset: Some(seed - first)
                    .filter(|gap| (1..=10_000).contains(gap))
                    .map(|gap| gap as u32),
                ..target
            })
            .collect();
        inputs.push(GraphInput {
            name: "seed".into(),
            label: String::new(),
            kind: GraphInputKind::Seed,
            default: None,
            min: None,
            max: None,
            choices: Vec::new(),
            targets,
        });
    }
    (inputs, outputs)
}

fn numbered<'a>(name: &str, taken: impl Iterator<Item = &'a str>) -> String {
    let taken: Vec<&str> = taken.collect();
    let names = std::iter::once(name.to_string()).chain((2..).map(|n| format!("{name}_{n}")));
    let mut free = names.filter(|name| !taken.contains(&name.as_str()));
    free.next().unwrap_or_default()
}

fn input_of(
    name: &str,
    kind: GraphInputKind,
    default: Option<Value>,
    target: GraphTarget,
    taken: &[GraphInput],
) -> GraphInput {
    GraphInput {
        name: numbered(name, taken.iter().map(|input| input.name.as_str())),
        label: String::new(),
        kind,
        default,
        min: None,
        max: None,
        choices: Vec::new(),
        targets: vec![target],
    }
}

/// What an output node saves, from the type of what reaches it. `None`: it only shows.
fn saved_kind(node: &Value, nodes: &Nodes, object_info: &Value) -> Option<MediaModality> {
    // A node that saves names its file; one that shows does not.
    let inputs = node["inputs"].as_object()?;
    inputs.keys().find(|field| field.starts_with("filename"))?;
    let types: Vec<&str> = inputs
        .values()
        .filter(|value| is_link(value))
        .filter_map(|link| {
            let source = nodes.get(link[0].as_str()?)?["class_type"].as_str()?;
            object_info[source]["output"][link[1].as_u64()? as usize].as_str()
        })
        .collect();
    Some(if types.contains(&"VIDEO") {
        MediaModality::Video
    } else if types.contains(&"IMAGE") {
        MediaModality::Image
    } else {
        MediaModality::File
    })
}

/// When a run gives up, counted from now.
pub fn deadline(run: &GraphRun, now: DateTime<Utc>) -> DateTime<Utc> {
    now + chrono::Duration::seconds(i64::from(run.timeout_secs))
}

/// The id ComfyUI gave a graph it queued, or why it refused it. `None`: the answer is not
/// ComfyUI's, which may have taken the graph all the same.
pub fn queued(answer: &str) -> Result<Option<String>, String> {
    let value: Value = serde_json::from_str(answer).unwrap_or_default();
    if let Some(id) = value["prompt_id"].as_str().filter(|id| !id.is_empty()) {
        return Ok(Some(id.to_string()));
    }
    if !value["error"].is_object() && !value["node_errors"].is_object() {
        return Ok(None);
    }
    let mut said = vec![value["error"]["message"]
        .as_str()
        .unwrap_or("ComfyUI did not queue the workflow")
        .to_string()];
    for (id, node) in value["node_errors"].as_object().into_iter().flatten() {
        let class = node["class_type"].as_str().unwrap_or_default();
        for error in node["errors"].as_array().into_iter().flatten() {
            let text = |key: &str| error[key].as_str().unwrap_or_default().to_string();
            said.push(format!(
                "node {id} ({class}): {} {}",
                text("message"),
                text("details")
            ));
        }
    }
    Err(said.join("; ").chars().take(600).collect())
}

/// One file a run made, under the name of its output.
#[derive(Debug, Clone, PartialEq)]
pub struct MadeFile {
    pub name: String,
    pub kind: MediaModality,
    pub file: OutputFile,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Finished {
    NotYet,
    Failed(String),
    Made {
        files: Vec<MadeFile>,
        took_ms: Option<u64>,
    },
}

/// What `/history/<id>` says of a run: the files of each output asked, in the declared
/// order, whatever name the node reports them under (`images`, `3d`, `audio`…).
pub fn finished(
    prompt_id: &str,
    history: &str,
    outputs: &[GraphOutput],
) -> Result<Finished, String> {
    let value: Value = serde_json::from_str(history)
        .map_err(|error| format!("ComfyUI's history could not be read: {error}"))?;
    let Some(entry) = value.get(prompt_id) else {
        return Ok(Finished::NotYet);
    };
    let status = &entry["status"];
    if status["status_str"] == "error" {
        let failure = status["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|message| message[0] == "execution_error")
            .map(|message| &message[1]);
        let said = |key: &str| {
            failure
                .and_then(|f| f[key].as_str())
                .unwrap_or_default()
                .trim()
        };
        let what = match said("exception_message") {
            "" => "it reported an execution error",
            what => what,
        };
        let place = match (said("node_id"), said("node_type")) {
            ("", _) => String::new(),
            (id, class) => format!("node {id} ({class}): "),
        };
        return Ok(Finished::Failed(
            format!("{place}{what}").chars().take(400).collect(),
        ));
    }
    if status["completed"] != true {
        return Ok(Finished::NotYet);
    }
    let mut files = Vec::new();
    for output in outputs {
        let reported = entry["outputs"][&output.node].as_object();
        let made: Vec<OutputFile> = reported
            .into_iter()
            .flat_map(|by_type| by_type.values())
            .filter_map(Value::as_array)
            .flatten()
            .filter(|file| file["type"] == "output")
            .filter_map(|file| {
                Some(OutputFile {
                    filename: file["filename"].as_str()?.to_string(),
                    subfolder: file["subfolder"].as_str().unwrap_or_default().to_string(),
                    kind: String::new(),
                })
            })
            .collect();
        if made.is_empty() {
            return Ok(Finished::Failed(format!(
                "the output « {} » (node {}) saved no file",
                output.name, output.node
            )));
        }
        for (at, file) in made.into_iter().enumerate() {
            files.push(MadeFile {
                name: match at {
                    0 => output.name.clone(),
                    _ => format!("{}_{}", output.name, at + 1),
                },
                kind: output.kind,
                file,
            });
        }
    }
    if files.len() > MAX_FILES {
        return Ok(Finished::Failed(format!(
            "it made {} files, more than the {MAX_FILES} one launch brings back",
            files.len()
        )));
    }
    Ok(Finished::Made {
        files,
        took_ms: execution_ms(entry),
    })
}

/// The name a result takes in the discussion: the picture's it was made from, its
/// output's, and ComfyUI's extension.
pub fn file_name(from: Option<&str>, output: &str, made: &str, id: &str) -> String {
    let stem: String = from
        .map(|name| name.rsplit_once('.').map_or(name, |(stem, _)| stem))
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    let stem = stem.trim_matches('-');
    let from = if stem.is_empty() {
        String::new()
    } else {
        format!("{stem}-")
    };
    let extension = made
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .filter(|e| (1..=8).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or_else(|| "bin".into());
    format!("{from}{output}-{}.{extension}", &id[..id.len().min(8)])
}

/// The first seed of a run, which names it as a whole.
pub fn seed_of(definition: &GraphDefinition, inputs: &BTreeMap<String, Value>) -> Option<u64> {
    let mut seeds = definition
        .inputs
        .iter()
        .filter(|input| input.kind == GraphInputKind::Seed);
    inputs.get(&seeds.next()?.name)?.as_u64()
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "comfyui_graph_test.rs"]
mod tests;
