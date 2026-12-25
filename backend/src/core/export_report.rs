//! KT-1843 — what an export names and does not carry: a file meant to be
//! handed to someone else is complete, or says exactly what it leaves out.
//! KT-2206 — an id a step pastes in its text (a script, a prompt) is followed
//! like a typed field: the export carries the object, the summary says why,
//! and the import rewrites the pasted id to the copy.
use std::collections::{BTreeMap, BTreeSet};

use crate::core::skill_bundle::uuid_starts;
use crate::models::{QuickApi, QuickPrompt, Workflow, WorkflowStep};

pub use crate::core::export_graph::Row;
pub use crate::models::{CitedObject, CitedPlace, NotCarried};

/// A saved object an id pasted in a step can name.
#[derive(Debug, Clone)]
pub struct Known {
    pub kind: &'static str,
    pub name: String,
    pub project: Option<String>,
}

/// The ids of this Kronn's saved objects an id pasted in a step can name.
#[derive(Debug, Default)]
pub struct KnownIds(BTreeMap<String, Known>);

impl KnownIds {
    /// Reads ids only: an export must not fail on a row another reader
    /// would refuse (a page whose first revision is not written yet).
    pub fn load(conn: &rusqlite::Connection) -> anyhow::Result<Self> {
        let mut known = BTreeMap::new();
        for (table, name, kind) in [
            ("live_pages", "title", "page"),
            ("workflows", "name", "workflow"),
            ("quick_prompts", "name", "quick_prompt"),
            ("quick_apis", "name", "quick_api"),
            ("quick_execs", "name", "quick_exec"),
        ] {
            let mut rows = conn.prepare(&format!(
                "SELECT t.id, t.{name}, p.name FROM {table} t \
                 LEFT JOIN projects p ON p.id = t.project_id"
            ))?;
            let found = rows.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            for row in found {
                let (id, name, project) = row?;
                known.insert(
                    id,
                    Known {
                        kind,
                        name,
                        project,
                    },
                );
            }
        }
        Ok(Self(known))
    }

    #[cfg(test)]
    pub fn of(ids: &[(&str, &'static str)]) -> Self {
        Self(
            ids.iter()
                .map(|(id, kind)| {
                    (
                        id.to_string(),
                        Known {
                            kind,
                            name: format!("{kind} {}", &id[..8.min(id.len())]),
                            project: None,
                        },
                    )
                })
                .collect(),
        )
    }

    pub fn get(&self, id: &str) -> Option<&Known> {
        self.0.get(id)
    }

    /// The saved objects `ids` name, each once, as `(kind, id)`.
    fn known_among(&self, ids: impl IntoIterator<Item = String>) -> Vec<(&'static str, String)> {
        let mut seen = BTreeSet::new();
        let mut cited = Vec::new();
        for id in ids {
            if let Some(known) = self.0.get(&id) {
                if seen.insert(id.clone()) {
                    cited.push((known.kind, id));
                }
            }
        }
        cited
    }

    /// Whether this instance still has the object `id`.
    pub fn knows(&self, id: &str) -> bool {
        self.0.contains_key(&id.to_ascii_lowercase())
    }

    /// The saved objects `workflow`'s steps write the id of, in their
    /// scripts, prompts or any other text (never a typed field), each once,
    /// as `(kind, id)`.
    pub fn cited_by(&self, workflow: &Workflow) -> Vec<(&'static str, String)> {
        self.known_among(
            workflow
                .steps
                .iter()
                .chain(&workflow.on_failure)
                .flat_map(step_text_ids),
        )
    }

    /// The saved objects `text` (a prompt, a skill) writes the id of.
    pub fn cited_in(&self, text: &str) -> Vec<(&'static str, String)> {
        self.known_among(uuids_in(text).into_iter().map(str::to_ascii_lowercase))
    }
}

/// What the file holds: the bundled skills, and every other bundled object
/// (the exported root included).
#[derive(Debug, Default)]
pub struct Carried {
    pub skills: BTreeSet<String>,
    pub directives: BTreeSet<String>,
    pub profiles: BTreeSet<String>,
    pub objects: BTreeSet<String>,
}

/// Every `8-4-4-4-12` hexadecimal id written in `text`.
fn uuids_in(text: &str) -> Vec<&str> {
    uuid_starts(text)
        .into_iter()
        .map(|start| &text[start..start + 36])
        .collect()
}

/// Every whole id written in a step's texts, lowercase: exactly those
/// [`replace_pasted_ids`] would rewrite, never a typed field.
fn step_text_ids(step: &WorkflowStep) -> Vec<String> {
    let found = std::cell::RefCell::new(Vec::new());
    let mut copy = step.clone();
    // Answering `None`, it rewrites nothing and cannot fail on the copy.
    let _ = replace_pasted_ids(&mut copy, &|id| {
        found.borrow_mut().push(id.to_string());
        None
    });
    found.into_inner()
}

/// What a pasted id becomes: `Some(new id)` for an object the import copies.
pub type Replace<'a> = &'a dyn Fn(&str) -> Option<String>;

/// `text` with each whole id `replace` answers for rewritten, and how many
/// were; `None` when none is. Case does not matter.
fn replace_in(text: &str, replace: Replace<'_>) -> Option<(String, usize)> {
    // Uuids, and the custom ids (skills, directives, profiles) a text names:
    // `replace` answers only for the ids it knows.
    let mut found: Vec<(usize, usize)> = uuid_starts(text)
        .into_iter()
        .map(|start| (start, start + 36))
        .chain(
            crate::core::skill_bundle::custom_id_spans(text)
                .into_iter()
                .map(|span| (span.start, span.end)),
        )
        .collect();
    found.sort_unstable();
    let mut output = String::with_capacity(text.len());
    let mut last = 0;
    let mut count = 0;
    for (start, end) in found {
        if start < last {
            continue;
        }
        let id = text[start..end].to_ascii_lowercase();
        if let Some(target) = replace(&id).filter(|target| *target != id) {
            output.push_str(&text[last..start]);
            output.push_str(&target);
            last = end;
            count += 1;
        }
    }
    (count > 0).then(|| {
        output.push_str(&text[last..]);
        (output, count)
    })
}

/// [`replace_in`] over every string and object key of `value`, except under
/// the keys `skip` names, at any depth.
fn replace_in_json(value: &mut serde_json::Value, skip: &[&str], replace: Replace<'_>) -> usize {
    use serde_json::Value;
    match value {
        Value::String(text) => replace_pasted_ids_in_text(text, replace),
        Value::Array(items) => items
            .iter_mut()
            .map(|item| replace_in_json(item, skip, replace))
            .sum(),
        Value::Object(map) => {
            let mut count = 0;
            for (key, mut item) in std::mem::take(map) {
                if !skip.contains(&key.as_str()) {
                    count += replace_in_json(&mut item, skip, replace);
                }
                let key = match replace_in(&key, replace) {
                    Some((rewritten, renamed)) => {
                        count += renamed;
                        rewritten
                    }
                    None => key,
                };
                map.insert(key, item);
            }
            count
        }
        _ => 0,
    }
}

/// The step fields that hold a saved object's id by type: the import remaps
/// them itself, and fails when one is not in the file.
const TYPED_STEP_FIELDS: [&str; 9] = [
    "id",
    "sub_workflow_id",
    "quick_prompt_id",
    "batch_quick_prompt_id",
    "batch_chain_prompt_ids",
    "quick_api_id",
    "skill_ids",
    "profile_ids",
    "directive_ids",
];

/// A step's shadows: their label and inline prompt are text; their id,
/// projects, agent, skill swaps and Quick Prompt (and its versions) are typed.
fn replace_in_shadows(shadows: &mut serde_json::Value, replace: Replace<'_>) -> usize {
    let Some(shadows) = shadows.as_array_mut() else {
        return 0;
    };
    let mut count = 0;
    for shadow in shadows
        .iter_mut()
        .filter_map(|shadow| shadow.as_object_mut())
    {
        for (key, field) in shadow.iter_mut() {
            count += match key.as_str() {
                "label" => replace_in_json(field, &[], replace),
                "prompt" => replace_in_json(field, &["id"], replace),
                _ => 0,
            };
        }
    }
    count
}

/// KT-2206 — rewrites every whole id `replace` answers for that `step`
/// pastes in its texts (a script, its stdin, a prompt, a shadow's inline
/// prompt, a JsonData payload), typed fields aside, and says how many it
/// rewrote.
pub fn replace_pasted_ids(step: &mut WorkflowStep, replace: Replace<'_>) -> anyhow::Result<usize> {
    let mut value = serde_json::to_value(&*step)?;
    let Some(fields) = value.as_object_mut() else {
        return Ok(0);
    };
    let mut count = 0;
    for (key, field) in fields.iter_mut() {
        count += match key.as_str() {
            key if TYPED_STEP_FIELDS.contains(&key) => 0,
            "shadows" => replace_in_shadows(field, replace),
            "collect_api_data" => {
                replace_in_json(field, &["quick_api_id", "quick_exec_id"], replace)
            }
            "page_publish" => replace_in_json(field, &["page_id"], replace),
            _ => replace_in_json(field, &[], replace),
        };
    }
    if count > 0 {
        *step = serde_json::from_value(value)?;
    }
    Ok(count)
}

/// The whole ids `step` pastes in its texts (typed fields aside) that `wanted`
/// answers true for, each once.
pub fn pasted_ids_where(step: &WorkflowStep, wanted: &dyn Fn(&str) -> bool) -> Vec<String> {
    let found = std::cell::RefCell::new(BTreeSet::new());
    let mut copy = step.clone();
    let note = |id: &str| {
        if wanted(id) {
            found.borrow_mut().insert(id.to_string());
        }
        None
    };
    // Answering `None`, it rewrites nothing and cannot fail on the copy.
    let _ = replace_pasted_ids(&mut copy, &note);
    found.into_inner().into_iter().collect()
}

/// [`pasted_ids_where`] over one text, a Quick Prompt's template.
pub fn pasted_ids_in_text_where(text: &str, wanted: &dyn Fn(&str) -> bool) -> Vec<String> {
    let found = std::cell::RefCell::new(BTreeSet::new());
    let note = |id: &str| {
        if wanted(id) {
            found.borrow_mut().insert(id.to_string());
        }
        None
    };
    let mut copy = text.to_owned();
    replace_pasted_ids_in_text(&mut copy, &note);
    found.into_inner().into_iter().collect()
}

/// [`replace_pasted_ids`] over one text, a Quick Prompt's template.
pub fn replace_pasted_ids_in_text(text: &mut String, replace: Replace<'_>) -> usize {
    match replace_in(text, replace) {
        Some((rewritten, count)) => {
            *text = rewritten;
            count
        }
        None => 0,
    }
}

fn custom_directive(id: &str) -> bool {
    crate::core::directives::get_directive(id).is_none_or(|directive| !directive.is_builtin)
}

fn custom_profile(id: &str) -> bool {
    crate::core::profiles::get_profile(id).is_none_or(|profile| !profile.is_builtin)
}

struct Report<'a> {
    carried: &'a Carried,
    /// The cited objects the summary shows ([`crate::core::export_graph`]).
    rows: &'a BTreeMap<String, Row>,
    found: BTreeMap<(String, String), BTreeSet<CitedPlace>>,
}

impl Report<'_> {
    fn add(&mut self, kind: &str, id: &str, place: &CitedPlace) {
        self.found
            .entry((kind.to_string(), id.to_string()))
            .or_default()
            .insert(place.clone());
    }

    fn skill(&mut self, id: &str, place: &CitedPlace) {
        if id.starts_with("custom-") && !self.carried.skills.contains(id) {
            self.add("skill", id, place);
        }
    }

    fn bindings(&mut self, profiles: &[String], directives: &[String], place: &CitedPlace) {
        for id in profiles.iter().filter(|id| custom_profile(id)) {
            if !self.carried.profiles.contains(id) {
                self.add("profile", id, place);
            }
        }
        for id in directives.iter().filter(|id| custom_directive(id)) {
            if !self.carried.directives.contains(id) {
                self.add("directive", id, place);
            }
        }
    }

    fn cited(&mut self, ids: impl IntoIterator<Item = String>, place: &CitedPlace) {
        for id in ids {
            if let Some(row) = self.rows.get(&id) {
                self.add(row.kind, &id, place);
            }
        }
    }

    fn step(&mut self, step: &WorkflowStep, place: &CitedPlace) {
        for id in &step.skill_ids {
            self.skill(id, place);
        }
        for shadow in &step.shadows {
            for id in shadow.skills.values().filter(|id| !id.is_empty()) {
                self.skill(id, place);
            }
        }
        self.bindings(&step.profile_ids, &step.directive_ids, place);
        self.cited(step_text_ids(step), place);
    }
}

/// The ids `text` writes, lowercase.
fn text_ids(text: &str) -> impl Iterator<Item = String> + '_ {
    uuids_in(text).into_iter().map(str::to_ascii_lowercase)
}

/// What an export says about the objects its content names (KT-1843,
/// KT-2206).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExportReport {
    /// One per object and place the file does not hold.
    pub not_carried: Vec<NotCarried>,
    /// One per object the steps cite outside `typed`, carried or not, and
    /// one per bound skill, directive or profile that no longer exists.
    pub cited: Vec<CitedObject>,
}

fn owner(name: &str) -> CitedPlace {
    CitedPlace {
        workflow_id: None,
        owner: name.to_string(),
        step: None,
    }
}

/// What the exported objects (bundled included) name: a custom skill,
/// directive or profile the file does not hold (it no longer exists), and,
/// for each of `rows`, every step, prompt or bundled skill, directive or
/// profile (`texts`: name, text) that writes its id.
pub fn report(
    exported: Exported<'_>,
    carried: &Carried,
    rows: &BTreeMap<String, Row>,
    known: &KnownIds,
) -> ExportReport {
    let Exported {
        workflows,
        quick_prompts,
        quick_apis,
        texts,
        pages,
    } = exported;
    let mut report = Report {
        carried,
        rows,
        found: BTreeMap::new(),
    };
    for workflow in workflows {
        let place = CitedPlace {
            workflow_id: Some(workflow.id.clone()),
            ..owner(&workflow.name)
        };
        for id in
            crate::workflows::refs::ids_of(&workflow.refs, crate::models::ResourceRefKind::Skill)
        {
            report.skill(id, &place);
        }
        for step in workflow.steps.iter().chain(&workflow.on_failure) {
            let place = CitedPlace {
                step: Some(step.name.clone()),
                ..place.clone()
            };
            report.step(step, &place);
        }
    }
    for prompt in quick_prompts {
        for id in &prompt.skill_ids {
            report.skill(id, &owner(&prompt.name));
        }
        report.bindings(
            &prompt.profile_ids,
            &prompt.directive_ids,
            &owner(&prompt.name),
        );
        report.cited(text_ids(&prompt.prompt_template), &owner(&prompt.name));
    }
    for api in quick_apis {
        report.bindings(&api.profile_ids, &api.directive_ids, &owner(&api.name));
    }
    for (name, text) in texts {
        report.cited(text_ids(text), &owner(name));
    }
    for (title, targets) in pages {
        report.cited(targets.iter().cloned(), &owner(title));
    }
    let mut not_carried = BTreeSet::new();
    let mut cited = Vec::new();
    for ((kind, id), places) in report.found {
        let missing = matches!(kind.as_str(), "skill" | "directive" | "profile");
        let row = rows.get(&id).filter(|_| !missing);
        let included = row.is_some_and(|row| row.included) && carried.objects.contains(&id);
        if !included {
            not_carried.extend(places.iter().map(|place| NotCarried {
                kind: kind.clone(),
                id: id.clone(),
                named_in: match &place.step {
                    Some(step) => format!("{} › {step}", place.owner),
                    None => place.owner.clone(),
                },
            }));
        }
        let found = known.0.get(&id).filter(|_| !missing);
        cited.push(CitedObject {
            name: found.map(|known| known.name.clone()).unwrap_or_default(),
            project: found.and_then(|known| known.project.clone()),
            kind,
            id,
            included,
            missing,
            reason: row.and_then(|row| row.reason),
            brought_by: row.and_then(|row| row.brought_by.clone()),
            named_in: places.into_iter().collect(),
        });
    }
    ExportReport {
        not_carried: not_carried.into_iter().collect(),
        cited,
    }
}

/// What an export carries that can name another object.
#[derive(Default, Clone, Copy)]
pub struct Exported<'a> {
    pub workflows: &'a [&'a Workflow],
    pub quick_prompts: &'a [&'a QuickPrompt],
    pub quick_apis: &'a [&'a QuickApi],
    /// A bundled skill's, directive's or profile's name and text.
    pub texts: &'a [(String, String)],
    /// A bundled page's title and the ids its buttons run.
    pub pages: &'a [(String, Vec<String>)],
}

/// KT-2206 — blanks the name and project of every cited object the file does
/// not carry: a bridge token may not see it, and only the file is checked.
/// Its reason is a code ([`crate::models::CitedReason`]): it names nothing.
pub fn hide_uncarried_names(cited: &mut [CitedObject]) {
    for object in cited.iter_mut().filter(|object| !object.included) {
        object.name.clear();
        object.project = None;
    }
}

/// KT-2206 — a text a bundled skill, directive or profile is made of, read
/// for the ids it pastes: `(name, text)` and the objects it cites.
pub fn bound_text(kind: &str, id: &str) -> Option<(String, String)> {
    match kind {
        "skill" if id.starts_with("custom-") => {
            crate::core::skill_bundle::bundle_skill(id).map(|skill| (skill.name, skill.content))
        }
        "directive" if custom_directive(id) => crate::core::directives::get_directive(id)
            .map(|directive| (directive.name, directive.content)),
        "profile" if custom_profile(id) => crate::core::profiles::get_profile(id)
            .map(|profile| (profile.name, profile.persona_prompt)),
        _ => None,
    }
}

/// The skills a skill's text names (KT-1843): they travel with it.
pub fn skills_in_text(text: &str) -> Vec<(&'static str, String)> {
    let mut ids = BTreeSet::new();
    crate::core::skill_bundle::ids_in_text(text, &mut ids);
    ids.into_iter().map(|id| ("skill", id)).collect()
}

/// A step's or a Quick object's custom profiles and directives, for the export graph.
pub fn binding_edges(profiles: &[String], directives: &[String]) -> Vec<(&'static str, String)> {
    profiles
        .iter()
        .map(|id| ("profile", id.clone()))
        .chain(directives.iter().map(|id| ("directive", id.clone())))
        .collect()
}

/// The bundled skills, directives and profiles of a file, and what an import
/// does with each one.
pub struct BundledFiles<'a> {
    pub skills: &'a mut [crate::models::BundledSkill],
    pub skill_decisions: &'a [crate::models::SkillImportDecision],
    pub directives: &'a mut [crate::models::Directive],
    pub profiles: &'a mut [crate::models::AgentProfile],
    pub binding_decisions: &'a [crate::models::BindingImportDecision],
}

/// KT-2206 — rewrites the ids pasted in the texts of the bundled skills,
/// directives and profiles the import writes (not those it reuses), and says
/// how many it rewrote.
pub fn replace_pasted_ids_in_files(files: BundledFiles<'_>, replace: Replace<'_>) -> usize {
    use crate::models::{BindingKind, SkillConflictResolution, SkillImportAction};
    let skill_created = |id: &str| {
        files.skill_decisions.iter().any(|decision| {
            decision.source_id == id
                && match decision.action {
                    SkillImportAction::Reuse => false,
                    SkillImportAction::Conflict => {
                        decision.resolution != Some(SkillConflictResolution::UseExisting)
                    }
                    SkillImportAction::Create => true,
                }
        })
    };
    // A binding the file holds twice is created once: both are rewritten.
    let binding_created = |kind: BindingKind, id: &str| {
        files.binding_decisions.iter().any(|decision| {
            decision.kind == kind && decision.source_id == id && decision.existing_id.is_none()
        })
    };
    let mut count = 0;
    for skill in files.skills.iter_mut().filter(|s| skill_created(&s.id)) {
        let rewritten = replace_pasted_ids_in_text(&mut skill.content, replace);
        if rewritten > 0 {
            skill.sha256 = crate::core::skill_bundle::sha256_hex(&skill.content);
            count += rewritten;
        }
    }
    for directive in files.directives.iter_mut() {
        if binding_created(BindingKind::Directive, &directive.id) {
            count += replace_pasted_ids_in_text(&mut directive.content, replace);
        }
    }
    for profile in files.profiles.iter_mut() {
        if binding_created(BindingKind::Profile, &profile.id) {
            count += replace_pasted_ids_in_text(&mut profile.persona_prompt, replace);
        }
    }
    count
}

/// [`report`]'s `not_carried` when the file follows no citation.
#[cfg(test)]
pub fn not_carried(
    workflows: &[&Workflow],
    quick_prompts: &[&QuickPrompt],
    quick_apis: &[&QuickApi],
    carried: &Carried,
    known: &KnownIds,
) -> Vec<NotCarried> {
    let mut rows = BTreeMap::new();
    for workflow in workflows {
        for (kind, id) in known.cited_by(workflow) {
            if !carried.objects.contains(&id) {
                rows.insert(
                    id,
                    Row {
                        kind,
                        included: false,
                        reason: None,
                        brought_by: None,
                    },
                );
            }
        }
    }
    report(
        Exported {
            workflows,
            quick_prompts,
            quick_apis,
            texts: &[],
            pages: &[],
        },
        carried,
        &rows,
        known,
    )
    .not_carried
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ids_are_read_from_a_page_the_page_reader_refuses() {
        let db = crate::db::Database::open_in_memory().unwrap();
        let known = db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO live_pages(id, project_id, title, slug, created_at, updated_at) \
                     VALUES ('page-1', NULL, 'P', 'p', '2026-11-18T00:00:00Z', '2026-11-18T00:00:00Z')",
                    [],
                )?;
                assert!(
                    crate::db::live_pages::list_live_pages(conn).is_err(),
                    "the fixture is a page without a revision"
                );
                KnownIds::load(conn)
            })
            .await
            .unwrap();
        assert_eq!(known.get("page-1").map(|known| known.kind), Some("page"));
    }

    #[test]
    fn uuids_are_found_whole_wherever_a_text_writes_them() {
        let id = "4339ea95-1c2d-4e5f-8a9b-0123456789ab";
        assert_eq!(uuids_in(&format!("WF = '{id}'")), [id]);
        assert_eq!(uuids_in(&format!("{id},{id}")), [id, id]);
        assert_eq!(uuids_in(&format!("/api/pages/{id}/data")), [id]);
        // A longer hexadecimal run, a truncated id, no id at all.
        assert!(uuids_in(&format!("a{id}")).is_empty());
        assert!(uuids_in(&format!("{id}0")).is_empty());
        assert!(uuids_in(&id[..35]).is_empty());
        assert!(uuids_in("4339ea95_1c2d_4e5f_8a9b_0123456789ab").is_empty());
        assert!(uuids_in("").is_empty());
    }

    const OTHER: &str = "4339ea95-1c2d-4e5f-8a9b-0123456789ab";
    const PAGE: &str = "0b6f6a52-5a0f-4a43-9c2e-0f5e6c0f7a11";

    fn workflow(extra: serde_json::Value) -> Workflow {
        let mut value = serde_json::json!({
            "id": "wf-1", "name": "Review", "project_id": null,
            "trigger": {"type": "Manual"}, "steps": [], "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null,
                       "require_approval": false},
            "workspace_config": null, "concurrency_limit": null, "enabled": true,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        });
        for (key, field) in extra.as_object().unwrap() {
            value[key] = field.clone();
        }
        serde_json::from_value(value).unwrap()
    }

    fn prompt(extra: serde_json::Value) -> QuickPrompt {
        let mut value = serde_json::json!({
            "id": "qp-1", "name": "Daily", "icon": "x", "prompt_template": "Go",
            "variables": [], "agent": "ClaudeCode", "project_id": null,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        });
        for (key, field) in extra.as_object().unwrap() {
            value[key] = field.clone();
        }
        serde_json::from_value(value).unwrap()
    }

    fn item(kind: &str, id: &str, named_in: &str) -> NotCarried {
        NotCarried {
            kind: kind.into(),
            id: id.into(),
            named_in: named_in.into(),
        }
    }

    fn carried(skills: &[&str], objects: &[&str]) -> Carried {
        Carried {
            skills: skills.iter().map(|id| id.to_string()).collect(),
            objects: objects.iter().map(|id| id.to_string()).collect(),
            ..Carried::default()
        }
    }

    #[test]
    fn a_custom_skill_the_file_does_not_hold_is_reported_wherever_it_is_bound() {
        let wf = workflow(serde_json::json!({
            "refs": {"rubric": {"kind": "skill", "id": "custom-ref"}},
            "steps": [{"name": "review", "skill_ids": ["custom-gone", "custom-kept", "rust"],
                       "shadows": [{"id": "s1", "skills": {"custom-kept": "custom-shadow", "rust": ""}}]}],
            "on_failure": [{"name": "alert", "skill_ids": ["custom-late"]}],
        }));
        let qp = prompt(serde_json::json!({"skill_ids": ["custom-qp", "custom-kept"]}));
        let found = not_carried(
            &[&wf],
            &[&qp],
            &[],
            &carried(&["custom-kept"], &[]),
            &KnownIds::default(),
        );
        assert_eq!(
            found,
            [
                item("skill", "custom-gone", "Review › review"),
                item("skill", "custom-late", "Review › alert"),
                item("skill", "custom-qp", "Daily"),
                item("skill", "custom-ref", "Review"),
                item("skill", "custom-shadow", "Review › review"),
            ]
        );
    }

    #[test]
    fn custom_directives_and_profiles_are_reported_and_builtin_ones_are_not() {
        let wf = workflow(serde_json::json!({
            "steps": [{"name": "review",
                       "directive_ids": ["token-saver", "custom-tone"],
                       "profile_ids": ["architect", "custom-lead"]}],
        }));
        let qp = prompt(serde_json::json!({
            "directive_ids": ["json-output", "custom-table"],
            "profile_ids": ["tech-lead", "custom-pm"],
        }));
        let found = not_carried(
            &[&wf],
            &[&qp],
            &[],
            &Carried::default(),
            &KnownIds::default(),
        );
        assert_eq!(
            found,
            [
                item("directive", "custom-table", "Daily"),
                item("directive", "custom-tone", "Review › review"),
                item("profile", "custom-lead", "Review › review"),
                item("profile", "custom-pm", "Daily"),
            ]
        );

        // A Quick API binds them too, and what the file holds is not reported.
        let api: QuickApi = serde_json::from_value(serde_json::json!({
            "id": "qa-1", "name": "Metrics", "icon": "x", "description": "",
            "project_id": null, "api_plugin_slug": "x", "api_config_id": "c",
            "api_endpoint_path": "/", "variables": [],
            "directive_ids": ["custom-api", "custom-tone"], "profile_ids": ["custom-ops"],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        }))
        .unwrap();
        let held = Carried {
            directives: ["custom-tone", "custom-table"].map(String::from).into(),
            profiles: ["custom-lead", "custom-ops"].map(String::from).into(),
            ..Carried::default()
        };
        assert_eq!(
            not_carried(&[&wf], &[&qp], &[&api], &held, &KnownIds::default()),
            [
                item("directive", "custom-api", "Metrics"),
                item("profile", "custom-pm", "Daily"),
            ]
        );
    }

    #[test]
    fn a_saved_object_a_step_text_names_is_reported_unless_the_file_holds_it() {
        let upper = OTHER.to_ascii_uppercase();
        let wf = workflow(serde_json::json!({
            "steps": [
                {"name": "ctx", "prompt_template": format!("Trigger {upper} then read {PAGE}")},
                {"name": "fail", "prompt_template": "Unknown 00000000-0000-4000-8000-000000000000"},
            ],
            "on_failure": [{"name": "alert", "prompt_template": format!("See {PAGE}")}],
        }));
        let known = KnownIds::of(&[(OTHER, "workflow"), (PAGE, "page")]);
        assert_eq!(
            not_carried(&[&wf], &[], &[], &Carried::default(), &known),
            [
                item("page", PAGE, "Review › alert"),
                item("page", PAGE, "Review › ctx"),
                item("workflow", OTHER, "Review › ctx"),
            ]
        );
        assert_eq!(
            not_carried(&[&wf], &[], &[], &carried(&[], &[PAGE]), &known),
            [item("workflow", OTHER, "Review › ctx")]
        );
        assert!(not_carried(&[&wf], &[], &[], &carried(&[], &[PAGE, OTHER]), &known).is_empty());
    }

    /// KT-2206 — one row per object, whatever the number of places naming
    /// it; what the file carries by type is no row, a missing skill is one.
    #[test]
    fn the_report_has_one_row_per_cited_object_with_every_place_naming_it() {
        let steps: Vec<_> = (0..73)
            .map(|index| {
                serde_json::json!({"name": format!("s{index}"),
                    "exec_args": [format!("A='{OTHER}'"), format!("B='{PAGE}'")],
                    "exec_stdin": OTHER})
            })
            .collect();
        let mut wf = workflow(serde_json::json!({"steps": steps}));
        wf.steps[0].skill_ids = vec!["custom-gone".into()];
        let known = KnownIds::of(&[(OTHER, "workflow"), (PAGE, "page")]);
        let held = carried(&[], &["wf-1", PAGE, OTHER]);
        // The graph made OTHER a row; PAGE is carried by type, no row.
        let row_of = |included: bool| {
            BTreeMap::from([(
                OTHER.to_string(),
                Row {
                    kind: "workflow",
                    included,
                    reason: (!included).then_some(crate::models::CitedReason::TooLarge),
                    brought_by: None,
                },
            )])
        };
        let exported = Exported {
            workflows: &[&wf],
            ..Exported::default()
        };
        let found = report(exported, &held, &row_of(true), &known);
        assert!(found.not_carried == [item("skill", "custom-gone", "Review › s0")]);
        assert_eq!(found.cited.len(), 2, "{:?}", found.cited);
        let skill = &found.cited[0];
        assert_eq!(
            (skill.kind.as_str(), skill.missing, skill.included),
            ("skill", true, false)
        );
        assert_eq!(skill.name, "");
        let row = &found.cited[1];
        assert_eq!((row.kind.as_str(), row.id.as_str()), ("workflow", OTHER));
        assert!(row.included && !row.missing && row.reason.is_none());
        assert_eq!(row.name, "workflow 4339ea95");
        assert_eq!(row.named_in.len(), 73);
        assert_eq!(
            row.named_in[0],
            CitedPlace {
                workflow_id: Some("wf-1".into()),
                owner: "Review".into(),
                step: Some("s0".into()),
            }
        );

        // Left out of the file, the row stays with its reason, and every
        // place is reported.
        let found = report(
            exported,
            &carried(&[], &["wf-1", PAGE]),
            &row_of(false),
            &known,
        );
        assert!(!found.cited[1].included);
        assert_eq!(
            found.cited[1].reason,
            Some(crate::models::CitedReason::TooLarge)
        );
        assert_eq!(found.not_carried.len(), 1 + 73);

        // A bridge token gets no name of what the file does not carry.
        let mut cited = found.cited;
        cited[1].project = Some("Ops".into());
        hide_uncarried_names(&mut cited);
        assert_eq!(
            (cited[1].name.as_str(), cited[1].project.as_deref()),
            ("", None)
        );
    }

    /// KT-2206 — a citation is an id in a text: a typed field (a Quick
    /// Prompt, a sub-workflow, a shadow's prompt) is no citation, an inline
    /// shadow prompt, a Quick Prompt's template and a bundled skill's text are.
    #[test]
    fn only_texts_cite_and_every_text_is_a_place() {
        let wf = workflow(serde_json::json!({"steps": [{
            "name": "agent", "quick_prompt_id": OTHER, "sub_workflow_id": OTHER,
            "page_publish": {"page_id": PAGE},
            "shadows": [
                {"id": "s1", "prompt": {"type": "quick_prompt", "id": PAGE}},
                {"id": "s2", "prompt": {"type": "inline", "template": format!("Read {PAGE}")}},
            ],
        }]}));
        let known = KnownIds::of(&[(OTHER, "workflow"), (PAGE, "page")]);
        assert_eq!(known.cited_by(&wf), [("page", PAGE.to_string())]);

        let qp = prompt(serde_json::json!({"prompt_template": format!("Run {OTHER}")}));
        let rows = BTreeMap::from([(
            OTHER.to_string(),
            Row {
                kind: "workflow",
                included: true,
                reason: None,
                brought_by: None,
            },
        )]);
        let texts = [("Relais".to_string(), format!("Trigger {OTHER}"))];
        let found = report(
            Exported {
                workflows: &[&wf],
                quick_prompts: &[&qp],
                quick_apis: &[],
                texts: &texts,
                pages: &[],
            },
            &carried(&[], &[OTHER]),
            &rows,
            &known,
        );
        assert_eq!(found.cited.len(), 1);
        let owners: Vec<_> = found.cited[0]
            .named_in
            .iter()
            .map(|place| place.owner.as_str())
            .collect();
        assert_eq!(owners, ["Daily", "Relais"]);
    }

    #[test]
    fn a_shadow_inline_prompt_is_rewritten_and_its_typed_parts_are_not() {
        let new = "11111111-2222-4333-8444-555555555555";
        let mut wf = workflow(serde_json::json!({"steps": [{
            "name": "agent",
            "shadows": [
                {"id": OTHER, "prompt": {"type": "quick_prompt", "id": OTHER}},
                {"id": "s2", "prompt": {"type": "inline", "template": format!("Run {OTHER}")}},
            ],
        }]}));
        let replace = |id: &str| (id == OTHER).then(|| new.to_string());
        assert_eq!(replace_pasted_ids(&mut wf.steps[0], &replace).unwrap(), 1);
        let shadows = serde_json::to_value(&wf.steps[0].shadows).unwrap();
        assert_eq!(shadows[0]["id"], OTHER);
        assert_eq!(shadows[0]["prompt"]["id"], OTHER);
        assert_eq!(shadows[1]["prompt"]["template"], format!("Run {new}"));
    }

    #[test]
    fn the_files_an_import_creates_name_the_copies() {
        let new = "11111111-2222-4333-8444-555555555555";
        let replace = |id: &str| (id == OTHER).then(|| new.to_string());
        let content = format!("---\nname: Relais\n---\nTrigger {OTHER}\n");
        let mut skills = vec![crate::models::BundledSkill {
            id: "custom-relais".into(),
            name: "Relais".into(),
            version: None,
            sha256: crate::core::skill_bundle::sha256_hex(&content),
            content,
        }];
        let decision = |action| crate::models::SkillImportDecision {
            source_id: "custom-relais".into(),
            name: "Relais".into(),
            action,
            existing_id: None,
            resolution: None,
        };
        let files = |skills: &mut [crate::models::BundledSkill], decisions| {
            replace_pasted_ids_in_files(
                BundledFiles {
                    skills,
                    skill_decisions: decisions,
                    directives: &mut [],
                    profiles: &mut [],
                    binding_decisions: &[],
                },
                &replace,
            )
        };
        // A skill the import reuses keeps its text.
        let reused = [decision(crate::models::SkillImportAction::Reuse)];
        assert_eq!(files(&mut skills, &reused), 0);
        let created = [decision(crate::models::SkillImportAction::Create)];
        assert_eq!(files(&mut skills, &created), 1);
        assert!(skills[0].content.contains(new));
        assert_eq!(
            skills[0].sha256,
            crate::core::skill_bundle::sha256_hex(&skills[0].content)
        );
    }

    #[test]
    fn a_pasted_id_is_rewritten_in_texts_and_payload_keys_never_in_typed_fields() {
        let new = "11111111-2222-4333-8444-555555555555";
        let mut wf = workflow(serde_json::json!({"steps": [{
            "name": "cycle", "step_type": {"type": "Exec"}, "exec_command": "echo",
            "exec_args": [format!("WF='{}'", OTHER.to_ascii_uppercase()), format!("a{OTHER}")],
            "exec_stdin": format!("{OTHER},{OTHER}"),
            "prompt_template": format!("Trigger {OTHER}"),
            "json_data_payload": {OTHER: [OTHER, PAGE]},
            "sub_workflow_id": OTHER, "quick_prompt_id": OTHER,
        }]}));
        let replace = |id: &str| (id == OTHER).then(|| new.to_string());
        let step = &mut wf.steps[0];
        assert_eq!(replace_pasted_ids(step, &replace).unwrap(), 6);
        // A longer hexadecimal run is another value.
        assert_eq!(step.exec_args, [format!("WF='{new}'"), format!("a{OTHER}")]);
        assert_eq!(
            step.exec_stdin.as_deref(),
            Some(format!("{new},{new}").as_str())
        );
        assert_eq!(step.prompt_template, format!("Trigger {new}"));
        assert_eq!(
            step.json_data_payload,
            Some(serde_json::json!({new: [new, PAGE]}))
        );
        // The import remaps these itself, and fails on one the file lacks.
        assert_eq!(step.sub_workflow_id.as_deref(), Some(OTHER));
        assert_eq!(step.quick_prompt_id.as_deref(), Some(OTHER));
        assert_eq!(replace_pasted_ids(step, &replace).unwrap(), 0);

        let mut template = format!("Read {PAGE}");
        assert_eq!(replace_pasted_ids_in_text(&mut template, &replace), 0);
        assert_eq!(template, format!("Read {PAGE}"));
    }

    #[test]
    fn a_workflow_cites_each_known_object_once() {
        let wf = workflow(serde_json::json!({
            "steps": [{"name": "a", "prompt_template": format!("{PAGE} {OTHER} {PAGE}")}],
            "on_failure": [{"name": "b", "prompt_template": OTHER.to_ascii_uppercase()}],
        }));
        let known = KnownIds::of(&[(OTHER, "workflow"), (PAGE, "page")]);
        assert_eq!(
            known.cited_by(&wf),
            [("page", PAGE.to_string()), ("workflow", OTHER.to_string())]
        );
        assert!(KnownIds::default().cited_by(&wf).is_empty());
    }
}
