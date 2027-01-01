//! KT-2313 (#953) — an import rewrites the copies it once made. The definition is the file's;
//! what this Kronn alone decides stays: an approval of an unchanged line, a switch, a secret
//! the file holds masked.
use crate::api::workflows::line_identities;
use crate::core::baseline::export_secrets::REDACTED;
use crate::core::resource_refs;
use crate::db::bundle_children::Target;
use crate::db::resource_identities::CopyKind;
use crate::db::workflow_edits::{self, WORKFLOW};
use crate::models::{
    ArtifactBundleFile, AutoDisableReason, CreateLivePageDataset, ImportDropped, QuickApi,
    QuickExec, QuickPrompt, Workflow, WorkflowStep,
};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeMap;

/// What an update wrote, to decide which workflows stay enabled.
#[derive(Default)]
pub struct Written {
    /// Enabled before, and written again.
    workflows: BTreeMap<String, String>,
    /// What now runs a command nobody reviewed here, and the Quick Prompts and Quick APIs that
    /// wait for a secret.
    unreviewed: Vec<Changed>,
    /// What changed, as it was: its kind in the review of changes, its id, its definition.
    before: Vec<(&'static str, String, Value)>,
}

/// A resource the steps of a workflow may name, by its id or by a reference.
struct Changed {
    kind: &'static str,
    id: String,
    slugs: Vec<String>,
    project: Option<String>,
}

impl Changed {
    fn of(kind: &'static str, id: &str, names: &[&str], project: Option<&str>) -> Self {
        let slug = |name: &&str| crate::core::repository_resources::ascii_slug(name);
        Self {
            kind,
            id: id.to_owned(),
            slugs: names.iter().map(slug).collect(),
            project: project.map(str::to_owned),
        }
    }

    fn named_by(&self, conn: &Connection, workflow: &Workflow) -> Result<bool> {
        let project = self.project.as_deref();
        resource_refs::runs_resource(conn, workflow, self.kind, &self.id, &self.slugs, project)
    }
}

impl Written {
    fn holds(&self, kind: &str, id: &str) -> bool {
        self.unreviewed
            .iter()
            .any(|changed| changed.kind == kind && changed.id == id)
    }

    /// A workflow the import adds: its command lines are new here.
    pub fn added_workflow(&mut self, workflow: &Workflow) {
        if steps(workflow).any(|step| !line_identities(step).is_empty()) {
            let project = workflow.project_id.as_deref();
            let changed = Changed::of(WORKFLOW, &workflow.id, &[&workflow.name], project);
            self.unreviewed.push(changed);
        }
    }

    pub fn added_quick_exec(&mut self, exec: &QuickExec) {
        let project = exec.project_id.as_deref();
        let changed = Changed::of("qe", &exec.id, &[&exec.name], project);
        self.unreviewed.push(changed);
    }
}

fn steps(workflow: &Workflow) -> impl Iterator<Item = &WorkflowStep> {
    workflow.steps.iter().chain(&workflow.on_failure)
}

/// Whether `text` is `masked` with its secrets in clear.
fn unmasks(masked: &str, text: &str) -> bool {
    let parts: Vec<&str> = masked.split(REDACTED).collect();
    let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
        return false;
    };
    let middle = &parts[1..parts.len() - 1];
    let Some(mut rest) = text
        .strip_prefix(first)
        .and_then(|rest| rest.strip_suffix(last))
    else {
        return false;
    };
    middle.iter().all(|part| match rest.find(part) {
        Some(at) => {
            rest = &rest[at + part.len()..];
            true
        }
        None => false,
    })
}

/// Whether `here` is `file`, but for the secrets the file holds masked.
fn same_but_masked(file: &Value, here: &Value) -> bool {
    match (file, here) {
        (Value::String(file), Value::String(here)) if file.contains(REDACTED) => {
            unmasks(file, here)
        }
        (Value::Object(file), Value::Object(here)) => {
            file.len() == here.len()
                && file
                    .iter()
                    .all(|(key, value)| here.get(key).is_some_and(|v| same_but_masked(value, v)))
        }
        (Value::Array(file), Value::Array(here)) => {
            file.len() == here.len() && file.iter().zip(here).all(|(a, b)| same_but_masked(a, b))
        }
        _ => file == here,
    }
}

fn masked(value: &impl serde::Serialize) -> bool {
    serde_json::to_string(value).is_ok_and(|text| text.contains(REDACTED))
}

/// What `current` keeps when its file does. A secret never goes into a step that changed: it
/// could then be sent elsewhere.
fn keep_step(step: &mut WorkflowStep, current: &WorkflowStep) -> Result<()> {
    step.id = current.id.clone();
    step.gate_notify_url = current.gate_notify_url.clone();
    let mut file = serde_json::to_value(&*step)?;
    let mut here = serde_json::to_value(current)?;
    for value in [&mut file, &mut here] {
        for local in [
            "exec_unmodelled_args_approved",
            "exec_approved_by_trust",
            "exec_agent_written",
            "exec_agent_lines",
        ] {
            value.as_object_mut().and_then(|step| step.remove(local));
        }
    }
    if masked(&file) && same_but_masked(&file, &here) {
        *step = current.clone();
    } else if line_identities(step) == line_identities(current) {
        step.exec_unmodelled_args_approved = current.exec_unmodelled_args_approved;
        step.exec_agent_written = current.exec_agent_written;
        step.exec_agent_lines = current.exec_agent_lines.clone();
    }
    // An approval a level gave is not a person's.
    if current.exec_approved_by_trust.is_some() {
        step.exec_unmodelled_args_approved = None;
    }
    step.exec_approved_by_trust = None;
    Ok(())
}

/// The name an update gives: the file's, unless another resource here bears it.
fn name_of(
    conn: &Connection,
    table: &str,
    column: &str,
    id: &str,
    file: &str,
    here: &str,
) -> Result<String> {
    let taken: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE {column} = ?1 AND id <> ?2)"),
        [file, id],
        |row| row.get(0),
    )?;
    Ok(if taken { here } else { file }.to_owned())
}

/// The title an update gives the Artifact `id`.
fn page_title(conn: &Connection, id: &str, file: &str) -> Result<String> {
    let here: String =
        conn.query_row("SELECT title FROM live_pages WHERE id = ?1", [id], |row| {
            row.get(0)
        })?;
    name_of(conn, "live_pages", "title", id, file, &here)
}

/// Writes `workflow` over the copy that bears its id.
pub fn update_workflow(
    conn: &Connection,
    mut workflow: Workflow,
    written: &mut Written,
) -> Result<Workflow> {
    let current = crate::db::workflows::get_workflow(conn, &workflow.id)?
        .context("The copy to update no longer exists")?;
    workflow.created_at = current.created_at;
    workflow.pinned = current.pinned;
    workflow.retention = current.retention;
    workflow.enabled = current.enabled;
    workflow.name = name_of(
        conn,
        "workflows",
        "name",
        &workflow.id,
        &workflow.name,
        &current.name,
    )?;
    let mut unreviewed = false;
    for (chain, before) in [
        (&mut workflow.steps, &current.steps),
        (&mut workflow.on_failure, &current.on_failure),
    ] {
        for step in chain {
            let known = before.iter().find(|known| known.name == step.name);
            if let Some(known) = known {
                keep_step(step, known)?;
            }
            let lines = line_identities(step);
            let changed = !lines.is_empty() && known.map(line_identities).as_ref() != Some(&lines);
            unreviewed |= changed;
        }
    }
    if unreviewed {
        let names = [current.name.as_str(), workflow.name.as_str()];
        let project = workflow.project_id.as_deref();
        let changed = Changed::of(WORKFLOW, &workflow.id, &names, project);
        written.unreviewed.push(changed);
    }
    let approved = |step: &WorkflowStep| step.exec_unmodelled_args_approved == Some(true);
    if current.enabled || steps(&current).any(approved) {
        use crate::api::workflows::execution_fingerprint;
        let was = execution_fingerprint(&current);
        if was != execution_fingerprint(&workflow) {
            let users = std::slice::from_ref(&workflow.id);
            if current.enabled {
                written.before.push((WORKFLOW, workflow.id.clone(), was));
            } else {
                workflow_edits::remember(conn, users, WORKFLOW, &workflow.id, &was, "import")?;
            }
        }
    }
    if current.enabled {
        written
            .workflows
            .insert(workflow.id.clone(), workflow.name.clone());
    }
    let author = crate::models::WorkflowAuthor::import();
    if !crate::db::workflows::update_workflow_by(conn, &workflow, &author)? {
        anyhow::bail!("The copy to update no longer exists");
    }
    Ok(workflow)
}

/// What a Quick Prompt or a Quick API sends, and to whom.
fn sent(quick: &impl serde::Serialize) -> Result<Value> {
    let mut value = serde_json::to_value(quick)?;
    for other in [
        "name",
        "icon",
        "description",
        "pinned",
        "created_at",
        "updated_at",
    ] {
        value.as_object_mut().and_then(|quick| quick.remove(other));
    }
    Ok(value)
}

/// A secret kept here comes back only when all the rest of what it is sent with is the same.
pub fn update_quick_prompt(
    conn: &Connection,
    mut prompt: QuickPrompt,
    written: &mut Written,
) -> Result<()> {
    let current = crate::db::quick_prompts::get_quick_prompt(conn, &prompt.id)?
        .context("The copy to update no longer exists")?;
    if masked(&prompt) && same_but_masked(&sent(&prompt)?, &sent(&current)?) {
        prompt = QuickPrompt {
            name: prompt.name,
            icon: prompt.icon,
            description: prompt.description,
            updated_at: prompt.updated_at,
            ..current.clone()
        };
    }
    if sent(&prompt)? != sent(&current)? {
        let was = serde_json::to_value(&current)?;
        written.before.push(("prompt", prompt.id.clone(), was));
    }
    if masked(&prompt) {
        let names = [current.name.as_str(), prompt.name.as_str()];
        let project = prompt.project_id.as_deref();
        let changed = Changed::of("prompt", &prompt.id, &names, project);
        written.unreviewed.push(changed);
    }
    crate::db::quick_prompts::update_quick_prompt(conn, &prompt)
}

pub fn update_quick_api(conn: &Connection, mut api: QuickApi, written: &mut Written) -> Result<()> {
    let current = crate::db::quick_apis::get_quick_api(conn, &api.id)?
        .context("The copy to update no longer exists")?;
    if masked(&api) && same_but_masked(&sent(&api)?, &sent(&current)?) {
        api = QuickApi {
            name: api.name,
            icon: api.icon,
            description: api.description,
            updated_at: api.updated_at,
            ..current.clone()
        };
    }
    if sent(&api)? != sent(&current)? {
        let was = serde_json::to_value(&current)?;
        written.before.push(("qa", api.id.clone(), was));
    }
    if masked(&api) {
        let names = [current.name.as_str(), api.name.as_str()];
        let project = api.project_id.as_deref();
        let changed = Changed::of("qa", &api.id, &names, project);
        written.unreviewed.push(changed);
    }
    crate::db::quick_apis::update_quick_api(conn, &api)
}

/// One that now runs something else waits for a person again, a fixed command too unless the
/// person was shown this one before the update (`confirmed`).
pub fn update_quick_exec(
    conn: &Connection,
    mut exec: QuickExec,
    confirmed: bool,
    written: &mut Written,
) -> Result<()> {
    use crate::api::quick_execs::{execution_digest, imported_mark};
    let current = crate::db::quick_execs::get_quick_exec(conn, &exec.id)?
        .context("The copy to update no longer exists")?;
    let same = execution_digest(&current) == execution_digest(&exec);
    exec.unmodelled_args_approved = None;
    exec.approved_by_trust = None;
    if same {
        let by_person = current.approved_by_trust != Some(true);
        exec.unmodelled_args_approved = current.unmodelled_args_approved.filter(|_| by_person);
        exec.agent_written = current.agent_written;
    } else {
        let by_agent = !confirmed || current.agent_written == Some(true);
        exec.agent_written = imported_mark(by_agent, exec.agent_written);
        let was = serde_json::to_value(&current)?;
        written.before.push(("qe", exec.id.clone(), was));
        let names = [current.name.as_str(), exec.name.as_str()];
        let project = exec.project_id.as_deref();
        let changed = Changed::of("qe", &exec.id, &names, project);
        written.unreviewed.push(changed);
    }
    crate::db::quick_execs::update_quick_exec(conn, &exec)
}

/// A workflow the update wrote stays enabled unless a person has something to decide: a command
/// that changed, an approval, a secret the file held masked. One that runs a changed command
/// through another workflow or a Quick Exec waits as well, whoever made it. The names of those
/// it disabled.
pub fn settle(conn: &Connection, mut written: Written, export: &str) -> Result<Vec<String>> {
    let all = crate::db::workflows::list_workflows(conn)?;
    loop {
        let mut reached = Vec::new();
        for workflow in &all {
            if written.holds(WORKFLOW, &workflow.id) {
                continue;
            }
            for changed in &written.unreviewed {
                if changed.named_by(conn, workflow)? {
                    let project = workflow.project_id.as_deref();
                    reached.push(Changed::of(
                        WORKFLOW,
                        &workflow.id,
                        &[&workflow.name],
                        project,
                    ));
                    break;
                }
            }
        }
        if reached.is_empty() {
            break;
        }
        written.unreviewed.extend(reached);
    }
    let by_id: std::collections::HashMap<String, Workflow> = all
        .iter()
        .map(|workflow| (workflow.id.clone(), workflow.clone()))
        .collect();
    let waiting: std::collections::BTreeSet<String> =
        crate::db::workflows::list_auto_disabled(conn)?
            .into_iter()
            .map(|workflow| workflow.id)
            .collect();
    let mut disabled = Vec::new();
    for workflow in &all {
        // Already off for a review: what changed since joins what it will show.
        if waiting.contains(&workflow.id) {
            remember_used(conn, workflow, &written)?;
            continue;
        }
        if !workflow.enabled {
            continue;
        }
        let changed = written.holds(WORKFLOW, &workflow.id);
        let waits = || {
            masked(&(&workflow.steps, &workflow.on_failure))
                || crate::workflows::readiness::assess_in_db(conn, workflow, &by_id)
                    .blockers
                    .iter()
                    .any(|blocker| {
                        blocker.kind == crate::models::WorkflowBlockerKind::HumanApproval
                    })
        };
        if changed || (written.workflows.contains_key(&workflow.id) && waits()) {
            let summary = format!("updated from the file of « {export} »");
            crate::db::workflows::pause_workflow(
                conn,
                &workflow.id,
                AutoDisableReason::Imported,
                "import",
                &summary,
            )?;
            remember_used(conn, workflow, &written)?;
            disabled.push(workflow.name.clone());
        }
    }
    Ok(disabled)
}

/// What a person had running in `workflow`, for the review of what changed. An earlier version
/// kept for the same review stays the one shown.
fn remember_used(conn: &Connection, workflow: &Workflow, written: &Written) -> Result<()> {
    for (kind, id, was) in &written.before {
        let its_own = *kind == WORKFLOW && *id == workflow.id;
        let used = written
            .unreviewed
            .iter()
            .find(|changed| *kind != WORKFLOW && changed.kind == *kind && changed.id == *id);
        let used = match used {
            Some(changed) => changed.named_by(conn, workflow)?,
            None => false,
        };
        if its_own || used {
            let users = std::slice::from_ref(&workflow.id);
            workflow_edits::remember(conn, users, kind, id, was, "import")?;
        }
    }
    Ok(())
}

/// What the export of `root_id` no longer holds stays here, and nothing starts it by itself any
/// more: its workflows are off, and those that still run one of its resources. Deleting them is
/// the person's. The names of the workflows it turned off beside them.
pub fn set_aside(
    conn: &Connection,
    root_id: &str,
    dropped: &[(CopyKind, Target)],
    export: &str,
) -> Result<Vec<String>> {
    let pause = |id: &str, summary: &str| {
        let reason = AutoDisableReason::Imported;
        crate::db::workflows::pause_workflow(conn, id, reason, "import", summary)
    };
    let mut callers = Vec::new();
    for (kind, target) in dropped {
        let named = match kind {
            CopyKind::Workflow => WORKFLOW,
            CopyKind::QuickPrompt => "prompt",
            CopyKind::QuickApi => "qa",
            CopyKind::QuickExec => "qe",
            CopyKind::Page => "page",
        };
        if *kind == CopyKind::Workflow {
            let summary = format!("no longer in the file of « {export} »");
            pause(&target.id, &summary)?;
        }
        if *kind != CopyKind::Page {
            let project = kind.project_of(conn, &target.id)?.flatten();
            let gone = Changed::of(named, &target.id, &[&target.name], project.as_deref());
            let summary = format!(
                "runs « {} », no longer in the file of « {export} »",
                target.name
            );
            for workflow in crate::db::workflows::list_workflows(conn)? {
                if workflow.enabled && gone.named_by(conn, &workflow)? {
                    pause(&workflow.id, &summary)?;
                    callers.push(workflow.name);
                }
            }
        }
        crate::db::bundle_children::set_aside(conn, root_id, *kind, &target.id)?;
    }
    Ok(callers)
}

/// What the answer of a workflow's update tells.
pub fn summary(disabled: &[String], dropped: &[(CopyKind, Target)]) -> Option<String> {
    let mut lines = Vec::new();
    if !disabled.is_empty() {
        lines.push(format!(
            "Disabled until a person reviews what changed: {}.",
            disabled.join(", ")
        ));
    }
    if !dropped.is_empty() {
        let names: Vec<&str> = dropped.iter().map(|(_, t)| t.name.as_str()).collect();
        lines.push(format!(
            "No longer in the file, kept here and left to delete: {}.",
            names.join(", ")
        ));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// What an import's answer says of them.
pub fn shown(dropped: &[(CopyKind, Target)]) -> Vec<ImportDropped> {
    use crate::models::ArtifactResourceKind as Kind;
    dropped
        .iter()
        .map(|(kind, target)| ImportDropped {
            kind: match kind {
                CopyKind::Page => Kind::Artifact,
                CopyKind::Workflow => Kind::Workflow,
                CopyKind::QuickPrompt => Kind::QuickPrompt,
                CopyKind::QuickApi => Kind::QuickApi,
                CopyKind::QuickExec => Kind::QuickExec,
            },
            id: target.id.clone(),
            name: target.name.clone(),
        })
        .collect()
}

/// An Artifact as an export holds it.
pub struct PageUpdate<'a> {
    pub title: &'a str,
    pub html: &'a str,
    pub files: &'a [ArtifactBundleFile],
    pub media: bool,
    pub agent: Option<&'a str>,
    pub datasets: &'a [CreateLivePageDataset],
    /// `None`: the file does not say.
    pub embed_origins: Option<&'a [String]>,
}

/// The kind of the dataset `name` of a page, when it has one.
fn kind_here(conn: &Connection, page_id: &str, name: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT kind FROM live_page_datasets WHERE page_id = ?1 AND name = ?2",
            [page_id, name],
            |row| row.get(0),
        )
        .optional()?)
}

fn same_kind(name: &str, here: &str, file: Option<&str>) -> Result<()> {
    anyhow::ensure!(
        Some(here) == file,
        "The dataset « {name} » is of another kind here: import the Artifact as a new copy"
    );
    Ok(())
}

/// Before anything is written: the data of each page an update rewrites stays of its kind.
pub fn check_data(
    conn: &Connection,
    bundle: &Value,
    targets: &crate::db::bundle_children::Targets,
) -> Result<()> {
    for (kind, page) in crate::db::bundle_children::carried(bundle) {
        let source = page["id"].as_str().unwrap_or_default();
        let Some(target) = targets
            .get(&(kind, source.to_owned()))
            .filter(|_| kind == CopyKind::Page)
        else {
            continue;
        };
        for dataset in page["datasets"].as_array().into_iter().flatten() {
            let name = dataset["name"].as_str().unwrap_or_default();
            if let Some(here) = kind_here(conn, &target.id, name)? {
                same_kind(name, &here, dataset["kind"].as_str())?;
            }
        }
    }
    Ok(())
}

/// After the commit: the old revisions go where a limit says so. The import is done whatever
/// comes of it.
pub fn pages_saved(conn: &Connection, pages: &[String], kept: u32) {
    if pages.is_empty() {
        return;
    }
    match crate::core::asset_store::root() {
        Ok(root) => {
            for page in pages {
                crate::db::page_history::after_save(conn, &root, page, kept);
            }
        }
        Err(error) => tracing::warn!("The revisions over the limit stay: {error}"),
    }
}

/// The file's definition becomes a new revision of the Artifact `id`. Its address, its settings
/// and the values of its data stay.
pub fn update_page(conn: &Connection, id: &str, page: &PageUpdate) -> Result<()> {
    use crate::db::live_pages;
    for dataset in page.datasets {
        let kind = serde_json::to_value(dataset.kind)?;
        let Some(here) = kind_here(conn, id, &dataset.name)? else {
            live_pages::add_live_page_dataset_in(conn, id, dataset)?;
            continue;
        };
        same_kind(&dataset.name, &here, kind.as_str())?;
        let schema = dataset.schema.as_ref().map(serde_json::to_string);
        conn.execute(
            "UPDATE live_page_datasets
                SET schema_json = ?3, max_points = coalesce(?4, max_points), max_age_days = ?5
              WHERE page_id = ?1 AND name = ?2",
            rusqlite::params![
                id,
                dataset.name,
                schema.transpose()?,
                dataset.max_points,
                dataset.max_age_days
            ],
        )?;
    }
    let edit = live_pages::RevisionEdit {
        html: Some(page.html),
        whole: Some(crate::db::page_files::receive_exported(page.files)?),
        media: Some(page.media),
        agent: page.agent,
        ..Default::default()
    };
    live_pages::save_revision_in(conn, id, &edit, None)?;
    conn.execute(
        "UPDATE live_pages SET title = ?2 WHERE id = ?1",
        [id, &page_title(conn, id, page.title)?],
    )?;
    if let Some(origins) = page.embed_origins {
        let origins = crate::core::embed_origins::normalize_declared(origins);
        conn.execute(
            "UPDATE live_pages SET declared_embed_origins = ?2 WHERE id = ?1",
            [id, &serde_json::to_string(&origins)?],
        )?;
    }
    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "copy_update_tests.rs"]
mod tests;
