use super::*;
use crate::db::data_import::Values;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write as _;
use uuid::Uuid;

#[derive(Clone)]
struct Resource {
    kind: ResourceKind,
    id: String,
    name: String,
    value: Value,
}

impl Resource {
    fn new(kind: ResourceKind, value: impl serde::Serialize) -> Result<Self> {
        let value = serde_json::to_value(value)?;
        let id = value["id"]
            .as_str()
            .context("Missing resource identity")?
            .to_owned();
        let name = value
            .get("name")
            .or_else(|| value.get("title"))
            .and_then(Value::as_str)
            .unwrap_or(&id)
            .to_owned();
        Ok(Self {
            kind,
            id,
            name,
            value,
        })
    }

    /// The declared, immutable identity used by `resource_identities`
    /// (ADR-005 slice 3): an Artifact's real `slug`, or the bundle's own `id`
    /// for the other kinds — none of which expose a separate slug field yet.
    fn slug(&self) -> &str {
        if self.kind == ResourceKind::Artifact {
            self.value["slug"].as_str().unwrap()
        } else {
            &self.id
        }
    }
}

struct PlannedResource {
    source: Resource,
    target_id: String,
    entry: ArtifactImportEntry,
    candidate: Option<Value>,
    explicit: Option<ArtifactImportAction>,
    /// It rewrites the local copy `target_id`, or leaves it when nothing changed.
    updates: bool,
}

impl PlannedResource {
    /// The import writes it, as a new copy or over the one already here.
    fn is_written(&self) -> bool {
        matches!(
            self.entry.disposition,
            ArtifactImportDisposition::Create | ArtifactImportDisposition::Update
        )
    }
}

/// KT-2313 — the copies an update rewrites, and those the export dropped.
struct Update {
    copy: crate::db::repository_bundles::KnownCopy,
    targets: crate::db::bundle_children::Targets,
    dropped: Vec<(
        crate::db::resource_identities::CopyKind,
        crate::db::bundle_children::Target,
    )>,
}

/// What `request` brings, for the copy it is of.
fn arrival<'a>(
    request: &'a ArtifactImportRequest,
    bundle: &'a Value,
) -> crate::db::repository_bundles::Arrival<'a> {
    let here = |origin: &&crate::models::RepositoryBundleOrigin| {
        Some(&origin.project_id) == request.project_id.as_ref()
    };
    let origin = request.bundle_origin.as_ref().filter(here);
    crate::db::repository_bundles::Arrival {
        kind: crate::models::ProjectRepositoryResourceKind::Artifact,
        project_id: request.project_id.as_deref(),
        path: origin.map(|origin| origin.path.as_str()),
        bundle,
    }
}

/// The copy an import is of, as its preview shows it.
fn existing_copy(
    conn: &Connection,
    request: &ArtifactImportRequest,
    bundle: &Value,
) -> Result<Option<(crate::models::ImportCopy, Update)>> {
    use crate::db::{bundle_children, repository_bundles};
    let Some(copy) = repository_bundles::known_copy(conn, &arrival(request, bundle))? else {
        return Ok(None);
    };
    let Some(page) = crate::db::live_pages::get_live_page_summary(conn, &copy.target_id)? else {
        return Ok(None);
    };
    let project = request.project_id.as_deref();
    let dropped = bundle_children::dropped(conn, &copy.target_id, bundle, project)?;
    let shown = crate::models::ImportCopy {
        id: copy.target_id.clone(),
        name: page.title,
        status: copy.status(),
        to_confirm: copy.to_confirm(),
        seen: copy.seen(),
        other_origin: copy.other_origin.clone(),
        other_identity: copy.other_identity,
        changed_children: copy.changed_children.clone(),
        dropped: crate::api::copy_update::shown(&dropped),
    };
    let targets = bundle_children::targets(conn, &copy.target_id, bundle, project)?;
    Ok(Some((
        shown,
        Update {
            copy,
            targets,
            dropped,
        },
    )))
}

struct ImportPlan {
    resources: Vec<PlannedResource>,
    /// The bundle's custom skills and what the import does with each.
    bundled_skills: Vec<BundledSkill>,
    skills: Vec<SkillImportDecision>,
    /// The bundle's custom directives and profiles (KT-1843).
    bundled_directives: Vec<Directive>,
    bundled_profiles: Vec<AgentProfile>,
    bindings: Vec<BindingImportDecision>,
    /// The file's config → plugin map, and the connections the created
    /// resources name that this Kronn lacks (KT-2203).
    connection_plugins: BTreeMap<String, String>,
    connections: Vec<ConnectionImportNeed>,
    preview: ArtifactImportPreview,
    /// Distinct origins the bundle's Pages embed from, sorted.
    embed_origins: Vec<String>,
    /// KT-2324 — the names chosen for created Artifacts and workflows.
    names: BTreeMap<(ResourceKind, String), String>,
    update: Option<Update>,
}

/// The origins every Page of the bundle embeds from: what its HTML writes,
/// plus what it declares (content a script adds at runtime). Declarations that
/// are not valid origins are informative only and simply dropped.
fn bundle_embed_origins(resources: &[Resource]) -> Vec<String> {
    let mut origins = BTreeSet::new();
    for page in resources
        .iter()
        .filter(|r| r.kind == ResourceKind::Artifact)
    {
        let html = page.value["html"].as_str().unwrap_or_default();
        origins.extend(crate::core::embed_origins::declared_origins(html));
        let declared = page.value["embed_origins"].as_array().into_iter().flatten();
        for origin in declared.filter_map(Value::as_str) {
            if let Ok(origin) = crate::core::embed_origins::normalize_origin(origin) {
                origins.insert(origin);
            }
        }
    }
    origins
        .into_iter()
        .take(crate::core::embed_origins::MAX_EMBED_ORIGINS)
        .collect()
}

/// The allowed-sites list once the user's choices for this import are added.
/// Only origins the bundle declares can be added this way.
fn origins_to_allow(plan: &ImportPlan, request: &ArtifactImportRequest) -> Result<Vec<String>> {
    let mut chosen = BTreeSet::new();
    for origin in &request.allow_embed_origins {
        let origin =
            crate::core::embed_origins::normalize_origin(origin).map_err(|e| anyhow!(e))?;
        if !plan.embed_origins.contains(&origin) {
            bail!("{origin} is not embedded by this Artifact");
        }
        chosen.insert(origin);
    }
    Ok(chosen.into_iter().collect())
}

type Remap = BTreeMap<ResourceKind, HashMap<String, String>>;

/// The bundle's custom skills by source id, and the local id each gets
/// (predicted for a preview, real once written).
struct SkillRemap<'a> {
    bundled: &'a BTreeSet<String>,
    ids: &'a HashMap<String, String>,
    /// Bundled directives and profiles, by source id (KT-1843).
    bindings: &'a crate::core::binding_bundle::BindingIds,
}

/// A bundle's files beside its resources: skills, directives, profiles.
struct BundledFiles {
    skills: Vec<BundledSkill>,
    directives: Vec<Directive>,
    profiles: Vec<AgentProfile>,
    connection_plugins: BTreeMap<String, String>,
}

fn kind_key(kind: ResourceKind) -> String {
    serde_json::to_value(kind)
        .expect("enum serializes")
        .as_str()
        .unwrap()
        .to_owned()
}

fn canonical(mut value: Value, kind: ResourceKind) -> Value {
    if let Some(object) = value.as_object_mut() {
        // A local approval does not make a stored copy differ from the import.
        for key in [
            "id",
            "created_at",
            "updated_at",
            "pinned",
            "enabled",
            "unmodelled_args_approved",
        ] {
            object.remove(key);
        }
        if kind == ResourceKind::Workflow {
            for group in ["steps", "on_failure"] {
                if let Some(steps) = object.get_mut(group).and_then(Value::as_array_mut) {
                    for step in steps {
                        if let Some(step) = step.as_object_mut() {
                            step.remove("id");
                            step.remove("exec_unmodelled_args_approved");
                        }
                    }
                }
            }
        }
        // A file from before bare exports carries values; a stored page is
        // compared without them, so neither side's values make them differ.
        // A stored page lists its datasets by name, whatever the file's order.
        if kind == ResourceKind::Artifact {
            if let Some(datasets) = object.get_mut("datasets").and_then(Value::as_array_mut) {
                datasets.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                for dataset in datasets.iter_mut().filter_map(Value::as_object_mut) {
                    dataset.insert("has_current".into(), json!(false));
                    dataset.insert("current".into(), Value::Null);
                    dataset.insert("points".into(), json!([]));
                    dataset.remove("updated_at");
                }
            }
        }
    }
    value
}

/// KT-2206 — the import-copy history kind of a local object of `kind`.
fn copy_kind(kind: ResourceKind) -> crate::db::resource_identities::CopyKind {
    use crate::db::resource_identities::CopyKind;
    match kind {
        ResourceKind::Artifact => CopyKind::Page,
        ResourceKind::Workflow => CopyKind::Workflow,
        ResourceKind::QuickPrompt => CopyKind::QuickPrompt,
        ResourceKind::QuickApi => CopyKind::QuickApi,
        ResourceKind::QuickExec => CopyKind::QuickExec,
    }
}

fn load_existing(conn: &Connection, kind: ResourceKind, id: &str) -> Result<Option<Value>> {
    Ok(match kind {
        ResourceKind::Artifact => {
            // An imported identity is an ID, never a coincidentally equal slug.
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM live_pages WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )?;
            if exists {
                // Compared without data: `canonical` drops a bundle page's values.
                Some(serde_json::to_value(export_bare_page(conn, id)?)?)
            } else {
                None
            }
        }
        ResourceKind::Workflow => crate::db::workflows::get_workflow(conn, id)?
            .map(serde_json::to_value)
            .transpose()?,
        ResourceKind::QuickPrompt => crate::db::quick_prompts::get_quick_prompt(conn, id)?
            .map(serde_json::to_value)
            .transpose()?,
        ResourceKind::QuickApi => crate::db::quick_apis::get_quick_api(conn, id)?
            .map(serde_json::to_value)
            .transpose()?,
        ResourceKind::QuickExec => crate::db::quick_execs::get_quick_exec(conn, id)?
            .map(serde_json::to_value)
            .transpose()?,
    })
}

fn validate_page(page: &ArtifactBundlePage) -> Result<()> {
    if page.title.trim().is_empty() || page.title.chars().count() > 200 {
        bail!("Artifact title must contain 1–200 characters");
    }
    if let Err(message) = crate::api::live_pages::validate_page_html(&page.html) {
        bail!("Artifact {}", message.trim_start_matches("Artifact "));
    }
    if page.slug.is_empty()
        || page.slug.len() > 120
        || page.slug.starts_with('-')
        || page.slug.ends_with('-')
        || page.slug.contains("--")
        || uuid::Uuid::parse_str(&page.slug).is_ok()
        || !page
            .slug
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        bail!("Invalid Artifact slug");
    }
    crate::db::data_import::check(&page.datasets)?;
    action_dependencies(&page.html)?;
    // Nothing is written yet: a preview says the same as the import.
    crate::db::page_files::check_exported(&page.files)?;
    Ok(())
}

fn parse_resources(
    request: &ArtifactImportRequest,
    content: &str,
) -> Result<(Vec<Resource>, BundledFiles)> {
    if request.content.len() > MAX_BUNDLE_BYTES {
        bail!("Artifact bundle exceeds 64 MiB");
    }
    let bundle: ArtifactBundle = serde_json::from_str(content).context("Invalid Artifact JSON")?;
    if bundle.kind != BUNDLE_KIND
        || !(MIN_BUNDLE_VERSION..=BUNDLE_VERSION).contains(&bundle.version)
    {
        bail!("Unsupported Artifact bundle kind or version");
    }
    let skills = bundle.referenced_skills;
    let connection_plugins = bundle.connection_plugins;
    let (directives, profiles) = (bundle.referenced_directives, bundle.referenced_profiles);
    let bundled_skill_ids: BTreeSet<String> = skills.iter().map(|skill| skill.id.clone()).collect();
    let mut resources = Vec::new();
    for page in std::iter::once(bundle.artifact).chain(bundle.referenced_artifacts) {
        validate_page(&page)?;
        resources.push(Resource::new(ResourceKind::Artifact, page)?);
    }
    // An artifact may come from another instance: only a human of this one approves.
    for mut workflow in bundle.referenced_workflows {
        super::super::workflows::clear_human_approvals(&mut workflow.steps);
        super::super::workflows::clear_human_approvals(&mut workflow.on_failure);
        super::super::workflows::validate_workflow_for_import_bundled(
            &workflow,
            &bundled_skill_ids,
        )
        .map_err(anyhow::Error::msg)?;
        resources.push(Resource::new(ResourceKind::Workflow, workflow)?);
    }
    for prompt in bundle.referenced_quick_prompts {
        validate_prompt_variables(&prompt.variables).map_err(anyhow::Error::msg)?;
        // KT-1998 — a bundled Quick Prompt's model, like a saved one's.
        crate::models::check_agent_settings_model(prompt.agent_settings.as_ref())
            .map_err(|error| anyhow!("Quick Prompt `{}`: {error}", prompt.name))?;
        resources.push(Resource::new(ResourceKind::QuickPrompt, prompt)?);
    }
    for api in bundle.referenced_quick_apis {
        validate_prompt_variables(&api.variables).map_err(anyhow::Error::msg)?;
        resources.push(Resource::new(ResourceKind::QuickApi, api)?);
    }
    for mut exec in bundle.referenced_quick_execs {
        // KT-2212 — approvals and the writer are this instance's (set again
        // when the import is written), and a bundled line passes a create's checks.
        exec.unmodelled_args_approved = None;
        exec.approved_by_trust = None;
        // The file can say an agent wrote the line, never take that back.
        exec.agent_written = crate::api::quick_execs::imported_mark(false, exec.agent_written);
        exec.command = exec.command.trim().to_string();
        validate_prompt_variables(&exec.variables).map_err(anyhow::Error::msg)?;
        crate::api::quick_execs::validate_saved(&exec)
            .map_err(|error| anyhow!("Quick Exec `{}`: {error}", exec.name))?;
        if let Some(error) = crate::core::inline_code::quick_exec_validation_error(
            &exec.name,
            &exec.command,
            &exec.args,
            false,
        ) {
            bail!(error);
        }
        resources.push(Resource::new(ResourceKind::QuickExec, exec)?);
    }
    if resources.len() > MAX_BUNDLE_ITEMS {
        bail!("Artifact bundle exceeds 512 dependencies");
    }
    let mut ids = BTreeSet::new();
    let mut page_aliases = BTreeMap::new();
    for resource in &resources {
        if resource.id.is_empty()
            || resource.id.len() > 128
            || !ids.insert((resource.kind, &resource.id))
        {
            bail!("Invalid or duplicate bundle resource identity");
        }
        if resource.kind == ResourceKind::Artifact {
            for alias in [
                resource.id.as_str(),
                resource.value["slug"].as_str().unwrap(),
            ] {
                if page_aliases
                    .insert(alias.to_owned(), resource.id.clone())
                    .is_some_and(|owner| owner != resource.id)
                {
                    bail!("Ambiguous Artifact id or slug: {alias}");
                }
            }
        }
    }
    Ok((
        resources,
        BundledFiles {
            skills,
            directives,
            profiles,
            connection_plugins,
        },
    ))
}

fn remap_for(resources: &[PlannedResource]) -> Remap {
    let mut map = BTreeMap::new();
    for kind in [
        ResourceKind::Artifact,
        ResourceKind::Workflow,
        ResourceKind::QuickPrompt,
        ResourceKind::QuickApi,
        ResourceKind::QuickExec,
    ] {
        map.insert(kind, HashMap::new());
    }
    for item in resources {
        let ids = map.get_mut(&item.source.kind).unwrap();
        ids.insert(item.source.id.clone(), item.target_id.clone());
        if item.source.kind == ResourceKind::Artifact {
            ids.insert(
                item.source.value["slug"].as_str().unwrap().to_owned(),
                item.target_id.clone(),
            );
        }
    }
    map
}

/// KT-2344 — a board Kronn ships, its workflow actions pointed at the
/// workflows an earlier install created (`shipped id → local id`).
pub fn remap_shipped_workflow_actions(
    html: &str,
    workflows: HashMap<String, String>,
) -> Result<String> {
    let mut map: Remap = [
        ResourceKind::Artifact,
        ResourceKind::Workflow,
        ResourceKind::QuickPrompt,
        ResourceKind::QuickApi,
        ResourceKind::QuickExec,
    ]
    .into_iter()
    .map(|kind| (kind, HashMap::new()))
    .collect();
    map.insert(ResourceKind::Workflow, workflows);
    remap_html(html, &map, None)
}

fn remap_html(html: &str, map: &Remap, project_id: Option<&str>) -> Result<String> {
    let mut output = html.to_owned();
    // Replace only parsed JSON bodies, in reverse byte order. JS/CSS/text that
    // happens to contain the same identifier is intentionally preserved.
    let mut seen = BTreeSet::new();
    let ranges: Vec<_> = crate::db::live_page_actions::page_action_block_ranges(html)
        .into_iter()
        .filter(|(reference, _)| seen.insert(reference.clone()))
        .collect();
    for (_, range) in ranges.into_iter().rev() {
        let mut body: Value = serde_json::from_str(&html[range.clone()])?;
        let action: ActionFence = serde_json::from_value(body.clone())?;
        let kind = match action.kind {
            DiscussionActionKind::Workflow => ResourceKind::Workflow,
            DiscussionActionKind::QuickPrompt => ResourceKind::QuickPrompt,
            DiscussionActionKind::QuickApi => ResourceKind::QuickApi,
            DiscussionActionKind::QuickExec => ResourceKind::QuickExec,
            DiscussionActionKind::Invalid => bail!("Invalid Artifact action"),
        };
        let target = map[&kind]
            .get(&action.target_id)
            .ok_or_else(|| anyhow!("Missing action dependency: {}", action.target_id))?;
        let mut changed = false;
        if &action.target_id != target {
            body["target_id"] = json!(target);
            changed = true;
        }
        if body["project_id"].is_string() && body["project_id"] != json!(project_id) {
            body["project_id"] = json!(project_id);
            changed = true;
        }
        if !changed {
            continue;
        }
        // Literal '<' must stay escaped inside an HTML script element.
        let replacement = serde_json::to_string(&body)?.replace('<', "\\u003c");
        output.replace_range(range, &replacement);
    }
    Ok(output)
}

fn remap_value(
    resource: &Resource,
    map: &Remap,
    skills: &SkillRemap<'_>,
    project_id: Option<&str>,
) -> Result<Value> {
    let index = remap_index(map);
    remap_value_counted(resource, map, skills, project_id, &|id| {
        index.get(id).cloned()
    })
    .map(|(value, _)| value)
}

/// What each bundled id pasted in a text becomes, by lowercase source id
/// (KT-2206): a text may write an id in either case.
fn pasted_index<'a>(
    ids: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> HashMap<String, String> {
    ids.into_iter()
        .map(|(source, target)| (source.to_ascii_lowercase(), target.clone()))
        .collect()
}

/// [`pasted_index`] of a [`Remap`].
fn remap_index(map: &Remap) -> HashMap<String, String> {
    pasted_index(map.values().flatten())
}

/// No pasted id is rewritten: what a reused object's typed fields point to
/// decides whether it must be copied, as before KT-2206.
fn keep_pasted(_: &str) -> Option<String> {
    None
}

/// The ids a remapped workflow's steps or Quick Prompt's template name in
/// their texts that a directive and a profile of the file received apart.
fn ambiguous_in_value(
    kind: ResourceKind,
    value: &Value,
    ambiguous: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    match kind {
        ResourceKind::Workflow => serde_json::from_value::<Workflow>(value.clone())
            .map(|workflow| {
                workflow
                    .steps
                    .iter()
                    .chain(&workflow.on_failure)
                    .flat_map(|step| crate::core::export_report::pasted_ids_where(step, ambiguous))
                    .collect()
            })
            .unwrap_or_default(),
        ResourceKind::QuickPrompt => serde_json::from_value::<QuickPrompt>(value.clone())
            .map(|prompt| {
                crate::core::export_report::pasted_ids_in_text_where(
                    &prompt.prompt_template,
                    ambiguous,
                )
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// [`remap_value`], with how many ids of bundled objects pasted in a step's
/// text or a Quick Prompt's template it rewrote as `pasted` says (KT-2206).
fn remap_value_counted(
    resource: &Resource,
    map: &Remap,
    skills: &SkillRemap<'_>,
    project_id: Option<&str>,
    pasted: crate::core::export_report::Replace<'_>,
) -> Result<(Value, usize)> {
    let mut pasted_ids = 0;
    let mut value = resource.value.clone();
    if resource.kind != ResourceKind::Artifact {
        value["project_id"] = json!(project_id);
    }
    match resource.kind {
        ResourceKind::Artifact => {
            value["html"] = json!(remap_html(
                resource.value["html"].as_str().unwrap(),
                map,
                project_id
            )?);
        }
        ResourceKind::Workflow => {
            let mut workflow: Workflow = serde_json::from_value(value)?;
            for step in workflow
                .steps
                .iter_mut()
                .chain(workflow.on_failure.iter_mut())
            {
                super::super::workflows::remap_workflow_step_dependencies(
                    step,
                    &map[&ResourceKind::QuickPrompt],
                    &map[&ResourceKind::QuickApi],
                    &map[&ResourceKind::QuickExec],
                    &map[&ResourceKind::Artifact],
                    true,
                )
                .map_err(anyhow::Error::msg)?;
                if let Some(id) = step.sub_workflow_id.as_mut() {
                    *id = map[&ResourceKind::Workflow]
                        .get(id)
                        .ok_or_else(|| anyhow!("Missing sub-workflow dependency: {id}"))?
                        .clone();
                }
                crate::core::skill_bundle::remap_ids(&mut step.skill_ids, skills.ids);
                skills
                    .bindings
                    .remap(&mut step.profile_ids, &mut step.directive_ids);
                if let Some(payload) = step.json_data_payload.as_mut() {
                    crate::core::skill_bundle::remap_payload(payload, skills.ids);
                }
                pasted_ids += crate::core::export_report::replace_pasted_ids(step, pasted)?;
                let by_name = |id: &str| skills.bindings.named_target(id);
                crate::core::export_report::replace_pasted_ids(step, &by_name)?;
            }
            let maps = crate::workflows::refs::RefRemaps {
                pages: &map[&ResourceKind::Artifact],
                workflows: &map[&ResourceKind::Workflow],
                quick_prompts: &map[&ResourceKind::QuickPrompt],
                quick_apis: &map[&ResourceKind::QuickApi],
                quick_execs: &map[&ResourceKind::QuickExec],
                bundled_skills: skills.bundled,
                skills: Some(skills.ids),
            };
            crate::workflows::refs::remap(&workflow.name, &mut workflow.refs, &maps)
                .map_err(anyhow::Error::msg)?;
            crate::workflows::shadow::remap_imported(
                &mut workflow,
                skills.ids,
                &map[&ResourceKind::QuickPrompt],
            );
            value = serde_json::to_value(workflow)?;
        }
        ResourceKind::QuickPrompt => {
            let mut prompt: QuickPrompt = serde_json::from_value(value)?;
            pasted_ids += crate::core::export_report::replace_pasted_ids_in_text(
                &mut prompt.prompt_template,
                pasted,
            );
            let by_name = |id: &str| skills.bindings.named_target(id);
            crate::core::export_report::replace_pasted_ids_in_text(
                &mut prompt.prompt_template,
                &by_name,
            );
            crate::core::skill_bundle::remap_ids(&mut prompt.skill_ids, skills.ids);
            skills
                .bindings
                .remap(&mut prompt.profile_ids, &mut prompt.directive_ids);
            value = serde_json::to_value(prompt)?;
        }
        ResourceKind::QuickApi => {
            let mut api: QuickApi = serde_json::from_value(value)?;
            skills
                .bindings
                .remap(&mut api.profile_ids, &mut api.directive_ids);
            value = serde_json::to_value(api)?;
        }
        _ => {}
    }
    Ok((value, pasted_ids))
}

fn execution_requirements(
    conn: &Connection,
    resources: &[PlannedResource],
    bundled_skills: &BTreeSet<String>,
    project_id: Option<&str>,
) -> Result<Vec<ArtifactImportWarning>> {
    let mut references = BTreeSet::new();
    // A created resource's connections are listed, with what to bind them
    // to, by `connection_import::needs` (KT-2203); a reused one stays as it is.
    let mut collect = |value: &Value, connections: bool| {
        for field in [
            "skill_ids",
            "profile_ids",
            "directive_ids",
            "mcp_config_ids",
        ] {
            if field == "mcp_config_ids" && !connections {
                continue;
            }
            if let Some(ids) = value[field].as_array() {
                for id in ids.iter().filter_map(Value::as_str) {
                    references.insert((field.to_owned(), id.to_owned()));
                }
            }
        }
        if !connections {
            return;
        }
        for id in [
            value["connection_id"].as_str(),
            value["agent_settings"]["connection_id"].as_str(),
        ]
        .into_iter()
        .flatten()
        {
            if !id.is_empty() {
                references.insert(("connection_id".into(), id.to_owned()));
            }
        }
        if let Some(id) = value["api_config_id"].as_str().filter(|id| !id.is_empty()) {
            references.insert(("mcp_config_ids".into(), id.to_owned()));
        }
    };
    for item in resources {
        let value = if item.entry.disposition == ArtifactImportDisposition::Reuse {
            item.candidate.as_ref().unwrap_or(&item.source.value)
        } else {
            &item.source.value
        };
        let connections = !item.is_written();
        if item.source.kind == ResourceKind::Workflow {
            for group in ["steps", "on_failure"] {
                for step in value[group].as_array().into_iter().flatten() {
                    collect(step, connections);
                }
            }
        } else if item.source.kind != ResourceKind::Artifact {
            collect(value, connections);
        }
    }
    let mut warnings = Vec::new();
    // A repository skill is the import project's own once bound (#790): the
    // catalog never knows it, the project's repository does.
    let (repository, references): (Vec<_>, Vec<_>) =
        references.into_iter().partition(|(kind, id)| {
            kind == "skill_ids"
                && crate::core::repository_skills::repository_skill_slug(id).is_some()
        });
    let repository_ids: Vec<String> = repository.into_iter().map(|(_, id)| id).collect();
    for id in crate::core::repository_skills::rebind_repository_skills(
        conn,
        repository_ids.iter(),
        project_id,
        false,
    )?
    .missing
    {
        warnings.push(ArtifactImportWarning {
            kind: "skill".into(),
            id,
        });
    }
    for (kind, id) in references {
        let (available, warning_kind) = match kind.as_str() {
            // A bundled skill is reused or created by the import itself.
            "skill_ids" => (
                bundled_skills.contains(&id) || crate::core::skills::get_skill(&id).is_some(),
                "skill",
            ),
            "profile_ids" => (crate::core::profiles::get_profile(&id).is_some(), "profile"),
            "directive_ids" => (
                crate::core::directives::get_directive(&id).is_some(),
                "directive",
            ),
            "connection_id" => (
                crate::db::external_api_connections::get(conn, &id)?.is_some(),
                "model_connection",
            ),
            "mcp_config_ids" => (
                crate::db::mcps::get_config(conn, &id)?.is_some(),
                "plugin_connection",
            ),
            _ => unreachable!("known reference field"),
        };
        if !available {
            warnings.push(ArtifactImportWarning {
                kind: warning_kind.into(),
                id,
            });
        }
    }
    Ok(warnings)
}

/// The connections the resources this import creates name that this Kronn
/// lacks (KT-2203). A reused resource keeps what it has.
fn created_connection_needs(
    conn: &Connection,
    planned: &[PlannedResource],
    plugins: &BTreeMap<String, String>,
    kept: &BTreeMap<String, crate::core::connection_names::Kept>,
    project_id: Option<&str>,
) -> Result<Vec<ConnectionImportNeed>> {
    let created = |kind: ResourceKind| {
        planned
            .iter()
            .filter(move |item| item.source.kind == kind && item.is_written())
    };
    let workflows: Vec<Workflow> = created(ResourceKind::Workflow)
        .map(|item| serde_json::from_value(item.source.value.clone()))
        .collect::<Result<_, _>>()?;
    let quick_prompts: Vec<QuickPrompt> = created(ResourceKind::QuickPrompt)
        .map(|item| serde_json::from_value(item.source.value.clone()))
        .collect::<Result<_, _>>()?;
    let quick_apis: Vec<QuickApi> = created(ResourceKind::QuickApi)
        .map(|item| serde_json::from_value(item.source.value.clone()))
        .collect::<Result<_, _>>()?;
    crate::core::connection_import::needs(
        conn,
        &crate::core::connection_import::Imported {
            workflows: workflows.iter().collect(),
            quick_prompts: quick_prompts.iter().collect(),
            quick_apis: quick_apis.iter().collect(),
            plugins,
            kept,
        },
        project_id,
    )
}

fn prepare_plan(conn: &Connection, request: &ArtifactImportRequest) -> Result<ImportPlan> {
    let kept =
        crate::core::connection_names::kept(conn, &request.content, request.project_id.as_deref())?;
    let (resources, files) = parse_resources(request, &request.content)?;
    let BundledFiles {
        skills: bundled_skills,
        directives: bundled_directives,
        profiles: bundled_profiles,
        connection_plugins,
    } = files;
    let embed_origins = bundle_embed_origins(&resources);
    if let Some(project) = &request.project_id {
        if crate::db::projects::get_project(conn, project)?.is_none() {
            bail!("Import project not found");
        }
    }
    let known: BTreeSet<_> = resources.iter().map(|r| (r.kind, r.id.clone())).collect();
    let mut approved_execs = BTreeSet::new();
    for id in &request.approved_quick_exec_ids {
        if !known.contains(&(ResourceKind::QuickExec, id.clone()))
            || !approved_execs.insert(id.clone())
        {
            bail!("Unknown or duplicate Quick Exec approval");
        }
    }
    let mut choices = BTreeMap::new();
    for choice in &request.choices {
        let key = (choice.kind, choice.source_id.clone());
        if !known.contains(&key) || choices.insert(key, choice).is_some() {
            bail!("Unknown or duplicate import choice");
        }
    }
    let mut names = BTreeMap::new();
    for chosen in &request.names {
        let name = chosen.name.trim();
        let key = (chosen.kind, chosen.source_id.clone());
        if !matches!(chosen.kind, ResourceKind::Artifact | ResourceKind::Workflow)
            || !known.contains(&key)
            || name.is_empty()
            || name.chars().count() > 200
            || names.insert(key, name.to_owned()).is_some()
        {
            bail!("Unknown, duplicate or invalid import name");
        }
    }
    let root_key = (resources[0].kind, resources[0].id.clone());
    if choices
        .get(&root_key)
        .is_some_and(|choice| choice.action == ArtifactImportAction::Reuse)
    {
        bail!("The imported root Artifact must be a new resource");
    }
    let bundle: Value = serde_json::from_str(&request.content)?;
    let (existing_copy, update) = match existing_copy(conn, request, &bundle)? {
        Some((copy, update)) => (Some(copy), request.update_copy.map(|_| update)),
        None => (None, None),
    };
    let empty_data = crate::db::data_import::without_values(&bundle)?;
    let brought = crate::db::shared_files::contents(&bundle)?;
    drop(bundle);
    // A page is the same when its files of the library hold the same, whatever their ids.
    // One id may hold something else here than in the export: each side reads its own.
    let with_files = |mut value: Value, kind: ResourceKind, files: &[(String, String)]| {
        if kind == ResourceKind::Artifact {
            crate::db::shared_files::by_content(conn, &mut value, files)?;
        }
        Ok::<_, anyhow::Error>(value)
    };
    let by_content = |value: Value, kind: ResourceKind| with_files(value, kind, &brought);
    if request.update_copy.is_some() && update.is_none() {
        bail!("No copy of this export is left in this project: import it as a new one first");
    }
    let project_key =
        crate::db::resource_identities::project_key(conn, request.project_id.as_deref())?;
    let mut planned = Vec::new();
    let mut observations = Vec::new();
    // KT-2206 — source id → the local object an earlier import made of it:
    // that import pasted its id where the file pastes the source's.
    let mut earlier_copies = HashMap::new();
    for source in resources {
        let key = (source.kind, source.id.clone());
        let choice = choices.get(&key);
        let is_root = key == root_key;
        if is_root {
            // The root is always new (a fresh copy per import, never reused —
            // see `artifact_roundtrip_imports_legacy_values_exports_bare_and_reuses_previous_import_identities`).
            // Observe the identity this slug currently maps to, so committing
            // a DIFFERENT mapping between preview and commit invalidates the
            // stale preview, without hydrating every previous copy.
            let prior_identity = crate::db::resource_identities::lookup_scoped(
                conn,
                &project_key,
                &kind_key(source.kind),
                source.slug(),
            )?;
            if let Some(id) = &prior_identity {
                earlier_copies.insert(source.id.to_ascii_lowercase(), id.clone());
            }
            observations
                .push(json!({"kind":source.kind,"id":source.id,"prior_identity":prior_identity}));
            let over = update.as_ref().map(|update| update.copy.target_id.clone());
            let candidate = match &over {
                Some(id) => load_existing(conn, source.kind, id)?,
                None => None,
            };
            if let Some(id) = &over {
                earlier_copies.insert(source.id.to_ascii_lowercase(), id.clone());
            }
            planned.push(PlannedResource {
                target_id: over.clone().unwrap_or_else(|| Uuid::new_v4().to_string()),
                updates: over.is_some(),
                entry: ArtifactImportEntry {
                    kind: source.kind,
                    source_id: source.id.clone(),
                    name: source.name.clone(),
                    disposition: match over {
                        Some(_) => ArtifactImportDisposition::Update,
                        None => ArtifactImportDisposition::Create,
                    },
                    existing_id: over,
                    reason: "root".into(),
                    quick_exec: None,
                    quick_api: None,
                    suggested_name: None,
                },
                source,
                candidate,
                explicit: choice.map(|c| c.action),
            });
            continue;
        }
        let over = update.as_ref().and_then(|update| {
            update
                .targets
                .get(&(copy_kind(source.kind), source.id.clone()))
        });
        let over = over.filter(|_| choice.is_none());
        let mut candidate_ids = BTreeSet::from([source.id.clone()]);
        candidate_ids.extend(crate::db::resource_identities::lookup_scoped(
            conn,
            &project_key,
            &kind_key(source.kind),
            source.slug(),
        )?);
        if let Some(id) = choice.and_then(|choice| choice.target_id.as_ref()) {
            candidate_ids.insert(id.clone());
        }
        candidate_ids.extend(over.map(|over| over.id.clone()));
        let mut candidates = Vec::new();
        for id in candidate_ids {
            if let Some(mut value) = load_existing(conn, source.kind, &id)? {
                // The number an import gave the name of its copy is no change of its definition,
                // and an update keeps it.
                let field = match source.kind {
                    ResourceKind::Artifact => "title",
                    _ => "name",
                };
                if let Some(name) = numbered(value[field].as_str(), &source.name) {
                    if over.is_some_and(|over| over.id == id) {
                        names
                            .entry((source.kind, source.id.clone()))
                            .or_insert(name);
                    }
                    value[field] = json!(source.name);
                }
                candidates.push((id, value));
            }
        }
        observations.push(json!({"kind":source.kind,"id":source.id,"candidates":candidates}));
        let mut expected = source.value.clone();
        if source.kind != ResourceKind::Artifact {
            expected["project_id"] = json!(request.project_id);
        }
        let canonical_expected = canonical(expected, source.kind);
        let candidate = if let Some(over) = over {
            candidates.iter().find(|(id, _)| id == &over.id).cloned()
        } else if let Some(choice) = choice.filter(|c| c.action == ArtifactImportAction::Reuse) {
            let id = choice
                .target_id
                .as_ref()
                .context("A reuse choice requires a target identity")?;
            Some(
                candidates
                    .iter()
                    .find(|(candidate, _)| candidate == id)
                    .ok_or_else(|| anyhow!("Reuse target no longer exists: {id}"))?
                    .clone(),
            )
        } else {
            candidates
                .iter()
                .find(|(_, value)| canonical(value.clone(), source.kind) == canonical_expected)
                .or_else(|| candidates.iter().find(|(id, _)| id == &source.id))
                .or_else(|| candidates.first())
                .cloned()
        };
        let updates = over.is_some();
        let (disposition, reason) = if updates {
            (ArtifactImportDisposition::Update, "update")
        } else if is_root || choice.is_some_and(|c| c.action == ArtifactImportAction::Create) {
            (
                ArtifactImportDisposition::Create,
                if is_root { "root" } else { "chosen" },
            )
        } else if choice.is_some_and(|c| c.action == ArtifactImportAction::Reuse) {
            (ArtifactImportDisposition::Reuse, "chosen")
        } else if let Some((_, value)) = &candidate {
            if canonical(value.clone(), source.kind) == canonical_expected {
                (ArtifactImportDisposition::Reuse, "identical")
            } else {
                (ArtifactImportDisposition::Conflict, "changed")
            }
        } else {
            (ArtifactImportDisposition::Create, "missing")
        };
        let existing_id = candidate.as_ref().map(|(id, _)| id.clone());
        if let Some(id) = &existing_id {
            earlier_copies.insert(source.id.to_ascii_lowercase(), id.clone());
        }
        let target_id = if disposition == ArtifactImportDisposition::Create {
            Uuid::new_v4().to_string()
        } else {
            existing_id.clone().unwrap()
        };
        let entry = ArtifactImportEntry {
            kind: source.kind,
            source_id: source.id.clone(),
            name: source.name.clone(),
            disposition,
            existing_id,
            reason: reason.into(),
            quick_exec: None,
            quick_api: None,
            suggested_name: None,
        };
        planned.push(PlannedResource {
            source,
            target_id,
            entry,
            candidate: candidate.map(|(_, value)| value),
            explicit: choice.map(|c| c.action),
            updates,
        });
    }
    // KT-2206 — a skill, directive or profile an earlier import of this file
    // wrote names, where the file pastes the id of an object it carries, a
    // copy some earlier import made of that very object, and nothing else.
    // The history keeps every copy: a text reused by a later import still
    // names the copy it was first wired to — while that copy exists in the
    // destination project. A deleted copy makes the text another text: a
    // skill becomes a conflict, a directive or profile is created again.
    let history = crate::db::resource_identities::import_copies(
        conn,
        &project_key,
        request.project_id.as_deref(),
        planned.iter().map(|item| item.source.id.as_str()),
    )?;
    // What this plan itself reuses is this import's target, whoever owns it
    // (a global copy a project import falls back to, an explicit Reuse
    // choice): a text naming it is wired right. A Reuse target is the
    // candidate `earlier_copies` holds for that source (`target_id` =
    // `existing_id`). Any other earlier copy counts only through `history`,
    // which every Artifact import fills (`commit_plan`). An identity another
    // writer made (repository sync, Quick API or Prompt routes) has no history
    // row, so a text naming it shows as a conflict, never wired wrong. A copy
    // found through the global fallback, or reached as a Conflict this plan
    // does not reuse, does not count.
    let reused: HashMap<String, &str> = planned
        .iter()
        .filter(|item| item.updates || item.entry.disposition == ArtifactImportDisposition::Reuse)
        .map(|item| (item.source.id.to_ascii_lowercase(), item.target_id.as_str()))
        .collect();
    let copy_of = |file: &str, local: &str| {
        reused
            .get(file)
            .is_some_and(|target| target.eq_ignore_ascii_case(local))
            || history.contains(&(file.to_owned(), local.to_owned()))
    };
    let bindings =
        crate::core::binding_bundle::plan_pasted(&bundled_directives, &bundled_profiles, &copy_of)
            .map_err(anyhow::Error::msg)?;
    // A preview knows only the ids of what it reuses.
    let predicted_bindings = crate::core::binding_bundle::predicted_ids(&bindings);
    let skills = crate::core::skill_bundle::plan_pasted(
        &bundled_skills,
        &request.skill_choices,
        request.project_id.as_deref(),
        &copy_of,
    )
    .map_err(anyhow::Error::msg)?;
    let bundled_skill_ids: BTreeSet<String> = bundled_skills
        .iter()
        .map(|skill| skill.id.clone())
        .collect();
    let predicted_skill_ids = crate::core::skill_bundle::predicted_ids(&skills);
    let skill_remap = SkillRemap {
        bundled: &bundled_skill_ids,
        ids: &predicted_skill_ids,
        bindings: &predicted_bindings,
    };
    let mut issues = Vec::new();
    // A reused publisher must not keep pointing at the old Artifact. Propagate
    // required copies through the graph until no retained definition changes.
    for _ in 0..=planned.len() {
        let map = remap_for(&planned);
        let index = remap_index(&map);
        let mut changed = false;
        for item in &mut planned {
            if item.entry.disposition == ArtifactImportDisposition::Create {
                continue;
            }
            let remap = |pasted: crate::core::export_report::Replace<'_>| {
                remap_value_counted(
                    &item.source,
                    &map,
                    &skill_remap,
                    request.project_id.as_deref(),
                    pasted,
                )
                .and_then(|(value, _)| {
                    by_content(canonical(value, item.source.kind), item.source.kind)
                })
            };
            let remapped = remap(&keep_pasted)?;
            // KT-2206 — what an earlier import of this file wrote is the
            // file with its pasted ids rewritten to that import's copies. It
            // is reused only when they are this import's copies too.
            let (identical, rewired) = match &item.candidate {
                Some(candidate) if item.explicit.is_none() || item.updates => {
                    let candidate = canonical(candidate.clone(), item.source.kind);
                    let candidate = with_files(candidate, item.source.kind, &[])?;
                    let identical =
                        candidate == remapped || candidate == remap(&|id| index.get(id).cloned())?;
                    let rewired =
                        !identical && candidate == remap(&|id| earlier_copies.get(id).cloned())?;
                    (identical, rewired)
                }
                _ => (false, false),
            };
            if item.updates {
                let (disposition, reason) = match (identical, item.entry.reason.as_str()) {
                    (true, "root") => (ArtifactImportDisposition::Reuse, "root"),
                    (true, _) => (ArtifactImportDisposition::Reuse, "identical"),
                    (false, "root") => (ArtifactImportDisposition::Update, "root"),
                    (false, _) => (ArtifactImportDisposition::Update, "update"),
                };
                item.entry.disposition = disposition;
                item.entry.reason = reason.into();
                continue;
            }
            if identical {
                item.entry.disposition = ArtifactImportDisposition::Reuse;
                item.entry.reason = "identical".into();
                continue;
            }
            // It pastes the earlier copy of an object this import copies
            // again (a root Artifact is new on each import): reused, the new
            // copies would call or write into the old ones. Copied, as a
            // typed dependency that moves is.
            if rewired {
                item.entry.disposition = ArtifactImportDisposition::Create;
                item.entry.reason = "retargeted".into();
                item.target_id = Uuid::new_v4().to_string();
                changed = true;
                continue;
            }
            let mut source_scoped = item.source.value.clone();
            if item.source.kind != ResourceKind::Artifact {
                source_scoped["project_id"] = json!(request.project_id);
            }
            let source_scoped = canonical(source_scoped, item.source.kind);
            if remapped != by_content(source_scoped, item.source.kind)? {
                if item.explicit == Some(ArtifactImportAction::Reuse) {
                    issues.push(format!(
                        "{} must be copied because its dependency destination changes",
                        item.source.name
                    ));
                } else {
                    item.entry.disposition = ArtifactImportDisposition::Create;
                    item.entry.reason = "retargeted".into();
                    item.target_id = Uuid::new_v4().to_string();
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    for item in planned.iter().filter(|item| item.updates) {
        issues.extend(data_of_another_kind(item));
    }
    issues.sort();
    issues.dedup();
    let map = remap_for(&planned);
    let index = remap_index(&map);
    let pasted = |id: &str| index.get(id).cloned();
    let mut pasted_ids_replaced = 0;
    // KT-1843 — an id a text names that a directive and a profile of the file
    // received apart cannot be rewritten: the import says which to fix.
    // A preview cannot name every new id: an id that may be taken apart is
    // reported as possible, one both kinds already map apart as certain.
    let possible = crate::core::binding_bundle::possibly_apart(&bindings);
    let (mut ambiguous_names, mut possible_names) = (BTreeSet::new(), BTreeSet::new());
    for item in &planned {
        if item.is_written() {
            let (_, count) = remap_value_counted(
                &item.source,
                &map,
                &skill_remap,
                request.project_id.as_deref(),
                &pasted,
            )?;
            pasted_ids_replaced += count;
            // Read in the source text: a predicted rewrite of the reused kind
            // would otherwise hide the id the created kind may leave alone.
            let named = ambiguous_in_value(item.source.kind, &item.source.value, &|id| {
                skill_remap.bindings.ambiguous(id) || possible.contains(id)
            });
            for id in named {
                if skill_remap.bindings.ambiguous(&id) {
                    ambiguous_names.insert(id);
                } else {
                    possible_names.insert(id);
                }
            }
        }
    }
    pasted_ids_replaced += crate::core::export_report::replace_pasted_ids_in_files(
        crate::core::export_report::BundledFiles {
            skills: &mut bundled_skills.clone(),
            skill_decisions: &skills,
            directives: &mut bundled_directives.clone(),
            profiles: &mut bundled_profiles.clone(),
            binding_decisions: &bindings,
        },
        &pasted,
    );
    for item in &mut planned {
        if !item.is_written() {
            continue;
        }
        match item.source.kind {
            ResourceKind::QuickExec => {
                let exec: QuickExec = serde_json::from_value(item.source.value.clone())?;
                let before = item.candidate.as_ref().filter(|_| item.updates);
                let before: Option<QuickExec> = before
                    .map(|value| serde_json::from_value(value.clone()))
                    .transpose()?;
                // It runs what a person here already accepted.
                if before.as_ref().is_some_and(|before| {
                    let mut file = exec.clone();
                    file.project_id.clone_from(&before.project_id);
                    crate::api::quick_execs::execution_digest(before)
                        == crate::api::quick_execs::execution_digest(&file)
                }) {
                    continue;
                }
                item.entry.quick_exec = Some(ArtifactImportExecReview {
                    command: exec.command,
                    args: exec.args,
                    approved: approved_execs.contains(&item.source.id),
                    previous: before.map(|before| ArtifactImportExecLine {
                        command: before.command,
                        args: before.args,
                    }),
                });
            }
            ResourceKind::QuickApi => {
                let api: QuickApi = serde_json::from_value(item.source.value.clone())?;
                item.entry.quick_api = Some(ArtifactImportApiReview {
                    method: api.api_method,
                    endpoint: api.api_endpoint_path,
                    plugin: api.api_plugin_slug,
                });
            }
            _ => {}
        }
    }
    // KT-2324 — a created Artifact or workflow named like a local one (or an
    // earlier entry of the file) is offered a free name.
    let mut taken = BTreeMap::from([
        (
            ResourceKind::Artifact,
            local_names(conn, "SELECT title FROM live_pages")?,
        ),
        (
            ResourceKind::Workflow,
            local_names(conn, "SELECT name FROM workflows")?,
        ),
    ]);
    for item in &mut planned {
        let Some(taken) = taken.get_mut(&item.source.kind) else {
            continue;
        };
        if item.entry.disposition != ArtifactImportDisposition::Create {
            continue;
        }
        if taken.contains(&item.entry.name) {
            let free = distinct_name(&item.entry.name, taken);
            taken.insert(free.clone());
            // An import that gives no name of its own takes the free one.
            names
                .entry((item.source.kind, item.source.id.clone()))
                .or_insert_with(|| free.clone());
            item.entry.suggested_name = Some(free);
        } else {
            taken.insert(item.entry.name.clone());
        }
    }
    let mut warnings = execution_requirements(
        conn,
        &planned,
        &bundled_skill_ids,
        request.project_id.as_deref(),
    )?;
    warnings.extend(ambiguous_names.into_iter().map(|id| ArtifactImportWarning {
        kind: "ambiguous_binding_id".into(),
        id,
    }));
    warnings.extend(possible_names.into_iter().map(|id| ArtifactImportWarning {
        kind: "ambiguous_binding_id_maybe".into(),
        id,
    }));
    let connections = created_connection_needs(
        conn,
        &planned,
        &connection_plugins,
        &kept,
        request.project_id.as_deref(),
    )?;
    // The connections to bind are part of what was reviewed; the choices
    // made for them are checked against this Kronn when the import commits.
    let connection_keys: Vec<_> = connections.iter().map(|n| (&n.kind, &n.id)).collect();
    let digest = Sha256::digest(serde_json::to_vec(&json!({
        "content":request.content,"project_id":request.project_id,"choices":request.choices,"approved_quick_exec_ids":approved_execs,"observations":observations,"warnings":warnings,"skills":skills,"connections":connection_keys,"update":request.update_copy.and(existing_copy.as_ref())
    }))?).iter().fold(String::with_capacity(64), |mut result, byte| {
        write!(&mut result, "{byte:02x}").expect("writing to String"); result
    });
    let copies = planned
        .iter()
        .filter(|item| item.updates && item.source.kind == ResourceKind::Artifact)
        .map(|item| (item.source.id.clone(), item.target_id.clone()))
        .collect::<BTreeMap<_, _>>();
    let data = match copies.is_empty() {
        true => Vec::new(),
        false => {
            let bundle = serde_json::from_str(&request.content)?;
            crate::db::data_import::offered(conn, &bundle, &copies)?
        }
    };
    let preview = ArtifactImportPreview {
        page_runtime_left_out: request
            .content
            .contains(crate::core::page_outside::OTHER_RUNTIME)
            && serde_json::from_str::<Value>(&request.content)?
                [crate::core::page_outside::OTHER_RUNTIME]
                == true,
        data,
        empty_data: crate::db::data_import::still_empty(conn, empty_data, &copies)?,
        title: planned[0].source.name.clone(),
        entries: planned.iter().map(|r| r.entry.clone()).collect(),
        can_import: issues.is_empty()
            && planned.iter().all(|r| {
                r.entry.disposition != ArtifactImportDisposition::Conflict
                    && r.entry.quick_exec.as_ref().is_none_or(|exec| exec.approved)
            }),
        issues,
        warnings,
        digest,
        // Filled by the caller, which knows this Kronn's allowed sites.
        embed_origins: Vec::new(),
        skills: skills.clone(),
        bindings: bindings.clone(),
        connections: connections.clone(),
        pasted_ids_replaced: u32::try_from(pasted_ids_replaced).unwrap_or(u32::MAX),
        existing_copy,
    };
    Ok(ImportPlan {
        resources: planned,
        bundled_skills,
        skills,
        bundled_directives,
        bundled_profiles,
        bindings,
        connection_plugins,
        connections,
        preview,
        embed_origins,
        names,
        update,
    })
}

/// A dataset keeps its values through an update, so it cannot become of another kind.
fn data_of_another_kind(item: &PlannedResource) -> Vec<String> {
    let datasets = |value: &Value| value["datasets"].as_array().cloned().unwrap_or_default();
    let here = item.candidate.as_ref().map(datasets).unwrap_or_default();
    datasets(&item.source.value)
        .iter()
        .filter(|file| {
            here.iter()
                .any(|known| known["name"] == file["name"] && known["kind"] != file["kind"])
        })
        .map(|file| {
            let name = file["name"].as_str().unwrap_or_default();
            format!(
                "The dataset « {name} » of {} is of another kind here: import the Artifact as a new copy",
                item.source.name
            )
        })
        .collect()
}

/// `name`, when it is `source` with the number [`distinct_name`] adds to a taken one.
fn numbered(name: Option<&str>, source: &str) -> Option<String> {
    let name = name?;
    let number = name
        .strip_prefix(source)?
        .strip_prefix(" (")?
        .strip_suffix(')')?;
    number.parse::<u32>().ok().map(|_| name.to_owned())
}

fn local_names(conn: &Connection, sql: &str) -> Result<BTreeSet<String>> {
    let mut statement = conn.prepare(sql)?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(names)
}

/// The first `name (n)` no local resource bears, as the UI's `distinctName`.
fn distinct_name(name: &str, taken: &BTreeSet<String>) -> String {
    (2..)
        .map(|index| format!("{name} ({index})"))
        .find(|candidate| !taken.contains(candidate))
        .expect("an unbounded range always finds a free name")
}

pub async fn preview(
    State(state): State<AppState>,
    Json(request): Json<ArtifactImportRequest>,
) -> Json<ApiResponse<ArtifactImportPreview>> {
    let allowed = state.config.read().await.embed_allowed_origins.clone();
    match state
        .db
        .with_read_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            prepare_plan(&tx, &request).map(|plan| {
                let mut preview = plan.preview;
                preview.embed_origins = plan
                    .embed_origins
                    .into_iter()
                    .map(|origin| ArtifactImportEmbedOrigin {
                        already_allowed: allowed.contains(&origin),
                        origin,
                    })
                    .collect();
                preview
            })
        })
        .await
    {
        Ok(preview) => Json(ApiResponse::ok(preview)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::ArtifactPreview,
            error.to_string(),
        )),
    }
}

fn record_origin(conn: &Connection, project_key: &str, resource: &PlannedResource) -> Result<()> {
    crate::db::resource_identities::upsert(
        conn,
        project_key,
        &kind_key(resource.source.kind),
        resource.source.slug(),
        &resource.target_id,
    )
}

/// The repository skill ids the bundle's workflows (steps and shadows) and
/// prompts name.
fn named_repository_skills(resources: &[PlannedResource]) -> BTreeSet<String> {
    let mut named = BTreeSet::new();
    let mut take = |value: &Value| {
        if let Some(id) = value
            .as_str()
            .filter(|id| crate::core::repository_skills::repository_skill_slug(id).is_some())
        {
            named.insert(id.to_owned());
        }
    };
    for item in resources {
        let value = &item.source.value;
        for id in value["skill_ids"].as_array().into_iter().flatten() {
            take(id);
        }
        for step in ["steps", "on_failure"]
            .iter()
            .flat_map(|group| value[*group].as_array().into_iter().flatten())
        {
            for id in step["skill_ids"].as_array().into_iter().flatten() {
                take(id);
            }
            for shadow in step["shadows"].as_array().into_iter().flatten() {
                for (from, to) in shadow["skills"].as_object().into_iter().flatten() {
                    take(&Value::String(from.clone()));
                    take(to);
                }
            }
        }
    }
    named
}

/// Drop workflow-step skill/profile/directive references that don't resolve
/// on this instance instead of silently carrying a dangling id into the new
/// local copy — `execution_requirements` already warns about the same gap,
/// this is what makes the created step act on it (ADR-005 slice 3). A
/// repository skill is never dropped: bound to the import project, it loads
/// once that project uses it, and a run stops by its name until then (#790).
fn resolve_step_requirements(step: &mut WorkflowStep) {
    step.skill_ids.retain(|id| {
        crate::core::repository_skills::repository_skill_slug(id).is_some()
            || crate::core::skills::get_skill(id).is_some()
    });
    step.profile_ids
        .retain(|id| crate::core::profiles::get_profile(id).is_some());
    step.directive_ids
        .retain(|id| crate::core::directives::get_directive(id).is_some());
}

fn create_imported_page(
    tx: &rusqlite::Transaction<'_>,
    item: &PlannedResource,
    map: &Remap,
    skills: &SkillRemap<'_>,
    project_id: Option<&str>,
    title: Option<&str>,
) -> Result<LivePage> {
    let mut exported: ArtifactBundlePage =
        serde_json::from_value(remap_value(&item.source, map, skills, project_id)?)?;
    let now = Utc::now();
    let mut slug = exported.slug;
    let mut stem = item.source.value["slug"].as_str().unwrap().to_owned();
    // KT-2324 — a page imported under another title reads it in its address too.
    if let Some(title) = title {
        exported.title = title.to_owned();
        let derived = crate::api::live_pages::slugify(title);
        let derived = derived[..derived.len().min(87)].trim_end_matches('-');
        if crate::api::live_pages::valid_slug(derived) {
            slug = derived.to_owned();
            stem = derived.to_owned();
        }
    }
    while crate::db::live_pages::slug_is_taken(tx, &slug)? {
        let stem = &stem[..stem.len().min(87)]; // validated ASCII slug
        slug = format!("{}-{}", stem.trim_end_matches('-'), Uuid::new_v4().simple());
    }
    let revision_id = Uuid::new_v4().to_string();
    let page = LivePage {
        id: item.target_id.clone(),
        project_id: project_id.map(str::to_owned),
        title: exported.title,
        slug,
        current_revision_id: revision_id.clone(),
        data_revision: 0,
        created_at: now,
        updated_at: now,
        last_published_at: None,
        pinned: false,
        archived: false,
        html_size_bytes: exported.html.len() as u64,
    };
    let revision = LivePageRevision {
        id: revision_id,
        page_id: page.id.clone(),
        revision: 1,
        html: exported.html,
        created_by_agent: exported.created_by_agent,
        created_at: now,
        files: crate::db::page_files::receive_exported(&exported.files)?,
        media: exported.media,
    };
    let datasets: Vec<_> = exported
        .datasets
        .iter()
        .map(|dataset| CreateLivePageDataset {
            name: dataset.name.clone(),
            kind: dataset.kind,
            initial: dataset.has_current.then(|| dataset.current.clone()),
            schema: dataset.schema.clone(),
            max_points: Some(dataset.max_points),
            max_age_days: dataset.max_age_days,
        })
        .collect();
    crate::db::live_pages::create_live_page_in_transaction(tx, &page, &revision, &datasets, None)?;
    // What the Artifact declares it embeds (content its scripts build) travels
    // on: the next export merges it with what the HTML spells out. Never a
    // permission: those stay in this Kronn's config.
    tx.execute(
        "UPDATE live_pages SET declared_embed_origins = ?1 WHERE id = ?2",
        rusqlite::params![
            serde_json::to_string(&crate::core::embed_origins::normalize_declared(
                &exported.embed_origins
            ))?,
            page.id
        ],
    )?;
    for dataset in exported.datasets {
        // A dataset that arrives without value or point was written here, now.
        let updated_at = if dataset.has_current || !dataset.points.is_empty() {
            dataset.updated_at
        } else {
            now
        };
        tx.execute(
            "UPDATE live_page_datasets SET updated_at = ?1 WHERE page_id = ?2 AND name = ?3",
            rusqlite::params![updated_at.to_rfc3339(), page.id, dataset.name],
        )?;
        for point in dataset.points {
            tx.execute("INSERT INTO live_page_dataset_points
                (id, dataset_id, observed_at, payload_json, dedupe_key, created_at)
                SELECT ?1, id, ?2, ?3, ?4, ?5 FROM live_page_datasets WHERE page_id = ?6 AND name = ?7",
                rusqlite::params![Uuid::new_v4().to_string(), point.observed_at.to_rfc3339(),
                    serde_json::to_string(&point.payload)?, point.dedupe_key, now.to_rfc3339(), page.id, dataset.name])?;
        }
    }
    Ok(page)
}

/// KT-2313 — the definition of the export becomes a new revision of the Artifact already here.
/// Its address, its settings and the values of its data stay.
fn update_imported_page(
    tx: &rusqlite::Transaction<'_>,
    item: &PlannedResource,
    map: &Remap,
    skills: &SkillRemap<'_>,
    project_id: Option<&str>,
    choices: &[crate::models::DataImportChoice],
    title: Option<&str>,
) -> Result<LivePage> {
    let id = item.target_id.as_str();
    let exported: ArtifactBundlePage =
        serde_json::from_value(remap_value(&item.source, map, skills, project_id)?)?;
    let values: Vec<_> = exported
        .datasets
        .iter()
        .map(|dataset| {
            let values = Values {
                current: dataset.has_current.then(|| dataset.current.clone()),
                points: dataset.points.clone(),
            };
            let chosen = choices
                .iter()
                .find(|choice| choice.page_id == item.source.id && choice.dataset == dataset.name);
            (values, chosen)
        })
        .collect();
    if item.entry.disposition == ArtifactImportDisposition::Update {
        let datasets: Vec<CreateLivePageDataset> = exported
            .datasets
            .iter()
            .map(|dataset| CreateLivePageDataset {
                name: dataset.name.clone(),
                kind: dataset.kind,
                initial: None,
                schema: dataset.schema.clone(),
                max_points: Some(dataset.max_points),
                max_age_days: dataset.max_age_days,
            })
            .collect();
        let update = crate::api::copy_update::PageUpdate {
            title: title.unwrap_or(&exported.title),
            html: &exported.html,
            files: &exported.files,
            media: exported.media,
            agent: exported.created_by_agent.as_deref(),
            datasets: &datasets,
            values: &values,
            embed_origins: Some(&exported.embed_origins),
        };
        crate::api::copy_update::update_page(tx, id, &update)?;
    } else {
        // The same Artifact, other data.
        for (dataset, (values, choice)) in exported.datasets.iter().zip(&values) {
            crate::db::data_import::write(tx, id, &dataset.name, values, *choice)?;
        }
    }
    crate::db::live_pages::get_live_page_summary(tx, id)?
        .context("The Artifact to update no longer exists")
}

fn commit_plan(
    tx: &rusqlite::Transaction<'_>,
    mut plan: ImportPlan,
    request: &ArtifactImportRequest,
    by_agent: bool,
    imported_execs: &mut Vec<QuickExec>,
    limits: crate::models::AssetLimits,
) -> Result<ArtifactImportResult> {
    let bundle: Value = serde_json::from_str(&request.content)?;
    let project = request.project_id.as_deref();
    let shared = crate::db::shared_files::arrive(tx, &bundle, project, limits)?;
    for item in &mut plan.resources {
        let page = item.source.kind == ResourceKind::Artifact && !shared.is_empty();
        if let Some(page) = item.source.value.as_object_mut().filter(|_| page) {
            crate::core::page_outside::with_local_ids(page, &shared);
        }
    }
    let map = remap_for(&plan.resources);
    let index = remap_index(&map);
    let now = Utc::now();
    let project_key =
        crate::db::resource_identities::project_key(tx, request.project_id.as_deref())?;
    // KT-2203 — the connection choices are checked before any file below is
    // written. What stays to configure (a pair of another agent, a Quick
    // Prompt stored without its connection) goes through, in `notes`.
    let connections = crate::core::connection_import::ConnectionRemap::new(
        tx,
        &plan.connections,
        &request.connection_choices,
    )?;
    // An update would put back what someone changed here since.
    if let Some(need) = connections
        .undecided(&plan.connections)
        .filter(|_| plan.update.is_some())
    {
        bail!(
            "The connection for {} was changed here since the last import: choose the one to use",
            need.id
        );
    }
    let mut connection_notes = Vec::new();
    let mut confirmed = BTreeSet::new();
    let mut written = crate::api::copy_update::Written::default();
    // KT-2206 — the skills, directives and profiles it creates name the
    // copies the file brings, as the scripts do.
    let (mut bundled_skills, mut bundled_directives, mut bundled_profiles) = (
        plan.bundled_skills.clone(),
        plan.bundled_directives.clone(),
        plan.bundled_profiles.clone(),
    );
    crate::core::export_report::replace_pasted_ids_in_files(
        crate::core::export_report::BundledFiles {
            skills: &mut bundled_skills,
            skill_decisions: &plan.skills,
            directives: &mut bundled_directives,
            profiles: &mut bundled_profiles,
            binding_decisions: &plan.bindings,
        },
        &|id| index.get(id).cloned(),
    );
    // Skills are files, written first: a later failure leaves them, and the
    // next import of this bundle reuses them.
    let mut skill_ids = crate::core::skill_bundle::apply(
        &bundled_skills,
        &plan.skills,
        request.project_id.as_deref(),
    )
    .map_err(anyhow::Error::msg)?;
    let named = named_repository_skills(&plan.resources);
    skill_ids.extend(
        crate::core::repository_skills::rebind_repository_skills(
            tx,
            named.iter(),
            request.project_id.as_deref(),
            true,
        )?
        .ids,
    );
    let bundled_skill_ids: BTreeSet<String> = plan
        .bundled_skills
        .iter()
        .map(|skill| skill.id.clone())
        .collect();
    let binding_ids = crate::core::binding_bundle::apply_decided(
        &bundled_directives,
        &bundled_profiles,
        &plan.bindings,
    )
    .map_err(anyhow::Error::msg)?;
    let skill_remap = SkillRemap {
        bundled: &bundled_skill_ids,
        ids: &skill_ids,
        bindings: &binding_ids,
    };
    // KT-2324 — the review names the Artifact a workflow came with; the UI
    // reads this fixed wording and translates it.
    let disabled_summary = plan
        .resources
        .iter()
        .find(|item| item.source.kind == ResourceKind::Artifact)
        .map_or_else(
            || "imported from an artifact".to_owned(),
            |root| {
                let key = (root.source.kind, root.source.id.clone());
                let title = plan.names.get(&key).unwrap_or(&root.entry.name);
                format!("imported from the artifact « {title} »")
            },
        );
    // Create action targets first, so Page action ingestion can resolve all of
    // them. Workflows contain JSON references and remain disabled throughout.
    for item in plan
        .resources
        .iter()
        .filter(|item| item.source.kind != ResourceKind::Artifact && item.is_written())
    {
        let mut value = remap_value(
            &item.source,
            &map,
            &skill_remap,
            request.project_id.as_deref(),
        )?;
        // With the ids this import gave, the ambiguity is certain.
        confirmed.extend(ambiguous_in_value(item.source.kind, &value, &|id| {
            binding_ids.ambiguous(id)
        }));
        value["id"] = json!(item.target_id);
        value["created_at"] = json!(now);
        value["updated_at"] = json!(now);
        value["pinned"] = json!(false);
        let updates = item.updates;
        // An imported Prompt/API may shadow a shared `ref:` an enabled
        // workflow uses: those workflows are disabled once its alias is in.
        let mut shadowing: Option<(&str, &str, String)> = None;
        match item.source.kind {
            ResourceKind::QuickPrompt => {
                let mut prompt: QuickPrompt = serde_json::from_value(value)?;
                connections.apply_to_quick_prompt(&mut prompt);
                connection_notes.extend(
                    crate::core::connection_import::clear_unusable_prompt_connection(
                        tx,
                        &mut prompt,
                    )?,
                );
                if updates {
                    crate::api::copy_update::update_quick_prompt(tx, prompt, &mut written)?;
                } else {
                    crate::db::quick_prompts::insert_quick_prompt(tx, &prompt)?;
                    shadowing = Some(("prompt", "Quick Prompt", prompt.name));
                }
            }
            ResourceKind::QuickApi => {
                // Retarget to a local API config for the same plugin, reusing
                // the same rebind the legacy workflow-import endpoint uses.
                let mut api: QuickApi = serde_json::from_value(value)?;
                connections.apply_to_quick_api(&mut api);
                super::super::workflows::rebind_quick_api_config_except(
                    tx,
                    &mut api,
                    request.project_id.as_deref(),
                    &connections,
                );
                connection_notes.extend(crate::core::connection_import::quick_api_note(tx, &api)?);
                if updates {
                    crate::api::copy_update::update_quick_api(tx, api, &mut written)?;
                } else {
                    crate::db::quick_apis::insert_quick_api(tx, &api)?;
                    shadowing = Some(("qa", "Quick API", api.name));
                }
            }
            ResourceKind::QuickExec => {
                // KT-2212 — never the file's approvals, and the writer is the
                // agent that imports it (bridge token or marker), or the file's
                // agent mark: a human's import never clears it.
                let mut exec: QuickExec = serde_json::from_value(value)?;
                exec.unmodelled_args_approved = None;
                exec.approved_by_trust = None;
                exec.agent_written =
                    crate::api::quick_execs::imported_mark(by_agent, exec.agent_written);
                exec.command = exec.command.trim().to_string();
                if updates {
                    crate::api::copy_update::update_quick_exec(tx, exec, true, &mut written)?;
                } else {
                    crate::db::quick_execs::insert_quick_exec(tx, &exec)?;
                    written.added_quick_exec(&exec);
                    imported_execs.push(exec.clone());
                    shadowing = Some(("qe", "Quick Exec", exec.name));
                }
            }
            ResourceKind::Workflow => {
                let mut workflow: Workflow = serde_json::from_value(value)?;
                workflow.enabled = false;
                if let Some(name) = plan.names.get(&(item.source.kind, item.source.id.clone())) {
                    workflow.name = name.clone();
                }
                for step in workflow
                    .steps
                    .iter_mut()
                    .chain(workflow.on_failure.iter_mut())
                {
                    step.id = Some(Uuid::new_v4().to_string());
                    step.gate_notify_url = None;
                    resolve_step_requirements(step);
                }
                connections.apply_to_workflow(&mut workflow, &plan.connection_plugins);
                for steps in [&mut workflow.steps, &mut workflow.on_failure] {
                    super::super::workflows::rebind_api_configs_except(
                        tx,
                        steps,
                        request.project_id.as_deref(),
                        &connections,
                    );
                }
                connection_notes.extend(crate::workflows::connection_pairs::import_notes(
                    tx,
                    &workflow,
                    &plan.connection_plugins,
                )?);
                if updates {
                    crate::api::copy_update::update_workflow(tx, workflow, &mut written)?;
                } else {
                    written.added_workflow(&workflow);
                    crate::db::workflows::insert_workflow_by(
                        tx,
                        &workflow,
                        &crate::models::WorkflowAuthor::import(),
                    )?;
                    crate::db::workflows::mark_auto_disabled(
                        tx,
                        &workflow.id,
                        crate::models::AutoDisableReason::Imported,
                        "import",
                        &disabled_summary,
                    )?;
                }
            }
            ResourceKind::Artifact => unreachable!("filtered above"),
        }
        record_origin(tx, &project_key, item)?;
        if let Some((kind, label, name)) = shadowing {
            crate::core::resource_refs::disable_workflows_naming(
                tx,
                kind,
                &item.target_id,
                &[crate::core::repository_resources::ascii_slug(&name)],
                crate::models::AutoDisableReason::Imported,
                "import",
                &format!("{label} « {name} » created by import (shadows a shared reference)"),
            )?;
        }
    }
    // KT-2206 — the next imports of this file know what this one wired each
    // object it carries to, copied or reused.
    let copies = plan
        .resources
        .iter()
        .map(|item| (item.source.id.clone(), item.target_id.clone()))
        .collect();
    crate::core::connection_names::keep(tx, &request.content, &copies, &connections)?;
    for item in &plan.resources {
        crate::db::resource_identities::record_import_copy(
            tx,
            &project_key,
            copy_kind(item.source.kind),
            &item.source.id,
            &item.target_id,
        )?;
    }
    let mut root = None;
    for (index, item) in plan.resources.iter().enumerate() {
        if item.source.kind != ResourceKind::Artifact || !(item.updates || item.is_written()) {
            continue;
        }
        let project_id = request.project_id.as_deref();
        let title = plan.names.get(&(item.source.kind, item.source.id.clone()));
        let title = title.map(String::as_str);
        let page = if item.updates {
            update_imported_page(
                tx,
                item,
                &map,
                &skill_remap,
                project_id,
                &request.data_choices,
                title,
            )?
        } else {
            create_imported_page(tx, item, &map, &skill_remap, project_id, title)?
        };
        record_origin(tx, &project_key, item)?;
        if index == 0 {
            crate::db::export_readmes::keep(tx, "artifact", &page.id, &request.content)?;
            root = Some(page);
        }
    }
    let root = root.context("Imported root Artifact missing")?;
    for item in plan.resources.iter().skip(1) {
        // A resource the import only reused is not its own.
        if item.updates || item.is_written() {
            crate::db::bundle_children::record(
                tx,
                &root.id,
                copy_kind(item.source.kind),
                &item.source.id,
                &item.target_id,
                item.entry.disposition == ArtifactImportDisposition::Create,
            )?;
        }
    }
    let (disabled, dropped) = match &plan.update {
        Some(update) => {
            use crate::api::copy_update::{set_aside, settle};
            let mut disabled = set_aside(tx, &root.id, &update.dropped, &root.title)?;
            disabled.extend(settle(tx, written, &root.title)?);
            (disabled, crate::api::copy_update::shown(&update.dropped))
        }
        None => Default::default(),
    };
    Ok(ArtifactImportResult {
        artifact: root,
        disabled,
        dropped,
        entries: plan.preview.entries,
        skills: plan.skills,
        bindings: plan.bindings,
        allowed_embed_origins: Vec::new(),
        not_allowed_embed_origins: Vec::new(),
        embed_origins_error: None,
        connection_notes,
        warnings: confirmed
            .into_iter()
            .map(|id| ArtifactImportWarning {
                kind: "ambiguous_binding_id".into(),
                id,
            })
            .collect(),
    })
}

/// Import a bundle Kronn ships itself, inside the caller's transaction: every
/// dependency is a fresh copy, so nothing the user already has is reused or
/// changed. Workflows land disabled, as for any import.
pub fn import_shipped_in_transaction(
    tx: &rusqlite::Transaction<'_>,
    content: String,
) -> Result<ArtifactImportResult> {
    let mut request = ArtifactImportRequest {
        content,
        project_id: None,
        choices: Vec::new(),
        approved_quick_exec_ids: Vec::new(),
        preview_digest: None,
        allow_embed_origins: Vec::new(),
        skill_choices: Vec::new(),
        connection_choices: Vec::new(),
        bundle_origin: None,
        names: vec![],
        data_choices: Vec::new(),
        update_copy: None,
        update_seen: None,
    };
    request.choices = parse_resources(&request, &request.content)?
        .0
        .into_iter()
        .skip(1)
        .map(|resource| ArtifactImportChoice {
            kind: resource.kind,
            source_id: resource.id,
            action: ArtifactImportAction::Create,
            target_id: None,
        })
        .collect();
    let plan = prepare_plan(tx, &request)?;
    if !plan.preview.can_import {
        bail!(
            "Shipped Artifact cannot be imported: {}",
            plan.preview.issues.join("; ")
        );
    }
    // Kronn ships it: no agent wrote it.
    commit_plan(
        tx,
        plan,
        &request,
        false,
        &mut Vec::new(),
        Default::default(),
    )
}

pub async fn import(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Json(request): Json<ArtifactImportRequest>,
) -> Json<ApiResponse<ArtifactImportResult>> {
    // KT-2212 — the Quick Execs an agent imports are its lines (as through
    // `/api/quick-execs/import`): they wait for a human's activation.
    let by_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    if by_agent && request.update_copy.is_some() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::ArtifactImport,
            "Updating a copy from an export is a human action",
        ));
    }
    let revisions_kept = state.config.read().await.server.page_revisions_kept;
    let limits = state.config.read().await.asset_limits.unwrap_or_default();
    // Sites to allow are checked against a snapshot of the configuration
    // before anything is written. The configuration is NOT locked while the
    // import is planned and written: only the final update takes the lock.
    let allowed_now = if request.allow_embed_origins.is_empty() {
        Vec::new()
    } else {
        state.config.read().await.embed_allowed_origins.clone()
    };
    // KT-2202 — the committed bundle this content is, checked before anything
    // (a skill file) is written, and recorded with the copy.
    let bundle_oid = match &request.bundle_origin {
        None => None,
        Some(origin) => match crate::api::workflows::verified_bundle_oid(
            &state,
            origin,
            crate::models::ProjectRepositoryResourceKind::Artifact,
            request.project_id.as_deref(),
            &request.content,
        )
        .await
        {
            Ok(oid) => Some(oid),
            Err(error) => return Json(ApiResponse::err_coded(ApiErrorCode::ArtifactOrigin, error)),
        },
    };
    let imported = state
        .db
        .with_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let bundle: Value = serde_json::from_str(&request.content)?;
            if let Some(mode) = request.update_copy {
                use crate::db::repository_bundles::{copy_to_update, recheck};
                let confirmed = mode == crate::models::BundleCopyUpdate::Overwrite;
                let seen = request.update_seen.as_deref();
                let arrival = arrival(&request, &bundle);
                let copy = copy_to_update(&tx, &arrival, confirmed, seen)?;
                recheck(&tx, &arrival, &copy)?;
            }
            let plan = prepare_plan(&tx, &request)?;
            if request.preview_digest.as_deref() != Some(plan.preview.digest.as_str()) {
                bail!("Artifact import preview is stale; review the import again");
            }
            if !plan.preview.can_import {
                bail!("Resolve Artifact import conflicts and approve each new Quick Exec first");
            }
            let allow = origins_to_allow(&plan, &request)?;
            crate::core::embed_origins::apply_changes(&allowed_now, &allow, &[]).map_err(
                |error| {
                    anyhow!("The chosen sites cannot be allowed, nothing was imported: {error}")
                },
            )?;
            let mut execs = Vec::new();
            let mut result = commit_plan(&tx, plan, &request, by_agent, &mut execs, limits)?;
            if let (Some(origin), Some(oid)) = (&request.bundle_origin, &bundle_oid) {
                crate::db::repository_bundles::record_origin(
                    &tx,
                    origin,
                    crate::models::ProjectRepositoryResourceKind::Artifact,
                    request.project_id.as_deref(),
                    &result.artifact.id,
                    oid,
                )?;
            }
            let origin = request.bundle_origin.as_ref();
            crate::db::repository_bundles::record_import(
                &tx,
                crate::models::ProjectRepositoryResourceKind::Artifact,
                &result.artifact.id,
                origin.map(|origin| origin.path.as_str()),
                &bundle,
            )?;
            tx.commit()?;
            if request.update_copy.is_some() {
                let revised = result.entries.iter().filter(|entry| {
                    entry.kind == ResourceKind::Artifact
                        && entry.disposition == ArtifactImportDisposition::Update
                });
                let revised: Vec<String> = revised
                    .filter_map(|entry| entry.existing_id.clone())
                    .collect();
                crate::api::copy_update::pages_saved(conn, &revised, revisions_kept);
            }
            result.allowed_embed_origins = allow;
            Ok((result, execs))
        })
        .await;
    match imported {
        Ok((mut imported, execs)) => {
            // KT-2212 — each Quick Exec an agent imported waits for a human:
            // its activation card goes to the agent's room, as for a Quick Exec
            // the agent saves itself (nothing for a human's import).
            for exec in &execs {
                crate::api::quick_execs::announce_to_caller(
                    &state,
                    bridge.as_ref(),
                    marker.as_ref(),
                    exec,
                )
                .await;
            }
            // The sites the user chose join the allowed list only now that the
            // import is committed; a cancelled import never reaches this point.
            // Anything that keeps them out from here on (the list changed in
            // the meantime, the configuration cannot be saved) is reported.
            if !imported.allowed_embed_origins.is_empty() {
                let mut config = state.config.write().await;
                let outcome = match crate::core::embed_origins::apply_changes(
                    &config.embed_allowed_origins,
                    &imported.allowed_embed_origins,
                    &[],
                ) {
                    Ok(next) => {
                        let previous = std::mem::replace(&mut config.embed_allowed_origins, next);
                        crate::core::config::save(&config).await.map_err(|error| {
                            config.embed_allowed_origins = previous;
                            format!("The configuration could not be saved: {error}")
                        })
                    }
                    Err(error) => Err(error),
                };
                drop(config);
                if outcome.is_ok() {
                    crate::api::live_pages::announce_embed_origins_changed(&state);
                }
                if let Err(error) = outcome {
                    tracing::warn!("Imported Artifact, but could not allow its sites: {error}");
                    imported.not_allowed_embed_origins =
                        std::mem::take(&mut imported.allowed_embed_origins);
                    imported.embed_origins_error = Some(error);
                }
            }
            Json(ApiResponse::ok(imported))
        }
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::ArtifactImport,
            error.to_string(),
        )),
    }
}

#[cfg(test)]
mod model_id_guard_tests {
    use super::*;

    fn content(model: &str) -> String {
        let now = Utc::now();
        serde_json::to_string(&json!({
            "kind": BUNDLE_KIND, "version": BUNDLE_VERSION, "exported_at": now,
            "artifact": {
                "id": "page-1", "title": "Guarded", "slug": "guarded",
                "html": "<h1>Guarded</h1>", "created_by_agent": null, "datasets": [],
            },
            "referenced_quick_prompts": [{
                "id": "qp-src", "name": "Bundled", "icon": "✨",
                "prompt_template": "Say hello", "variables": [], "agent": "OpenCode",
                "agent_settings": { "model": model },
                "created_at": now, "updated_at": now,
            }],
        }))
        .unwrap()
    }

    /// KT-1998 — an Artifact import refuses a bundled Quick Prompt whose model
    /// is bad, before its plan is committed; nothing is written.
    #[tokio::test]
    async fn model_id_guard_artifact_import_refuses_a_bundled_prompt_model() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let padded = format!("{}gpt-5", " ".repeat(100_000));
        for bad in ["--help", " -c", "\ngpt-5\n", "\tgpt-5", padded.as_str()] {
            let Json(refused) = import(
                State(state.clone()),
                None,
                None,
                Json(ArtifactImportRequest {
                    content: content(bad),
                    project_id: None,
                    choices: vec![],
                    approved_quick_exec_ids: vec![],
                    preview_digest: None,
                    allow_embed_origins: vec![],
                    skill_choices: vec![],
                    connection_choices: vec![],
                    bundle_origin: None,
                    names: vec![],
                    data_choices: Vec::new(),
                    update_copy: None,
                    update_seen: None,
                }),
            )
            .await;
            let error = refused.error.expect("refused");
            assert!(error.contains("Quick Prompt `Bundled`"), "{bad:?}: {error}");
            assert!(
                error.contains("must not start with '-'") || error.contains("one line"),
                "{bad:?}: {error}"
            );
        }
        let prompts = state
            .db
            .with_conn(crate::db::quick_prompts::list_quick_prompts)
            .await
            .unwrap();
        assert!(prompts.is_empty(), "nothing is written");
        // The same bundle with a plain id passes this check (it then stops at
        // the preview digest, which this test does not compute).
        let request = ArtifactImportRequest {
            content: content("gpt-5"),
            project_id: None,
            choices: vec![],
            approved_quick_exec_ids: vec![],
            preview_digest: None,
            allow_embed_origins: vec![],
            skill_choices: vec![],
            connection_choices: vec![],
            bundle_origin: None,
            names: vec![],
            data_choices: Vec::new(),
            update_copy: None,
            update_seen: None,
        };
        parse_resources(&request, &request.content).expect("a plain id is accepted");
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn maps() -> Remap {
        BTreeMap::from([
            (ResourceKind::Artifact, HashMap::new()),
            (
                ResourceKind::Workflow,
                HashMap::from([("old".into(), "new".into())]),
            ),
            (ResourceKind::QuickPrompt, HashMap::new()),
            (ResourceKind::QuickApi, HashMap::new()),
            (ResourceKind::QuickExec, HashMap::new()),
        ])
    }

    #[test]
    fn import_accepts_the_same_page_html_as_create_and_update() {
        let page = |html: String| ArtifactBundlePage {
            files: Vec::new(),
            id: "page-1".into(),
            title: "Heavy".into(),
            slug: "heavy".into(),
            html,
            created_by_agent: None,
            datasets: Vec::new(),
            embed_origins: Vec::new(),
            media: false,
        };
        for html in [
            "<h1>Light</h1>".to_string(),
            "x".repeat(2 * 1024 * 1024),
            " ".repeat(3),
            "x".repeat(crate::api::live_pages::PAGE_HTML_SAFETY_BYTES + 1),
        ] {
            assert_eq!(
                validate_page(&page(html.clone())).is_ok(),
                crate::api::live_pages::validate_page_html(&html).is_ok(),
                "import and create disagree on {} bytes",
                html.len()
            );
        }
    }

    #[test]
    fn an_imported_point_over_the_dataset_write_limit_is_refused() {
        let point = |size: usize| ArtifactBundlePoint {
            observed_at: chrono::Utc::now(),
            payload: serde_json::json!({ "b": "A".repeat(size) }),
            dedupe_key: None,
        };
        let page = |points| ArtifactBundlePage {
            files: Vec::new(),
            id: "page-1".into(),
            title: "Series".into(),
            slug: "series".into(),
            html: "<h1>Series</h1>".into(),
            created_by_agent: None,
            datasets: vec![ArtifactBundleDataset {
                name: "series".into(),
                kind: LivePageDatasetKind::TimeSeries,
                has_current: false,
                current: serde_json::Value::Null,
                schema: None,
                max_points: 10,
                max_age_days: None,
                updated_at: chrono::Utc::now(),
                points,
            }],
            embed_origins: Vec::new(),
            media: false,
        };
        let limit = crate::db::live_pages::DEFAULT_MAX_DATASET_WRITE_BYTES;
        assert!(validate_page(&page(vec![point(16)])).is_ok());
        let error = validate_page(&page(vec![point(16), point(limit + 1)]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("Dataset 'series'"), "{error}");
        assert!(error.contains("limit"), "{error}");
    }

    #[test]
    fn remap_html_changes_only_first_action_body_and_preserves_script_boundaries() {
        let html = r#"<p>Équipe 🦀 old</p><script>const literal = 'old';</script>
<script type="application/kronn-action" data-action-id="go">{"kind":"workflow","target_id":"old","values":[{"name":"note","value":"<b>old</b>"}]}</script>
<script type="application/kronn-action" data-action-id="go">{"kind":"workflow","target_id":"ignored"}</script>"#;
        let remapped = remap_html(html, &maps(), None).unwrap();
        assert!(remapped.contains("<p>Équipe 🦀 old</p><script>const literal = 'old';</script>"));
        assert!(remapped.contains(r#""target_id":"new""#));
        assert!(remapped.contains(r#""target_id":"ignored""#));
        let actions = crate::db::live_page_actions::extract_page_action_blocks(&remapped);
        let body: Value = serde_json::from_str(&actions[0].1).unwrap();
        assert_eq!(body["values"][0]["value"], "<b>old</b>");
        assert!(!actions[0].1.contains('<'));
    }

    /// KT-1843 — an id a text names that a directive and a profile of the file
    /// received apart is reported, in a workflow's steps and in a Quick Prompt's
    /// template; the typed lists and an id with one meaning are not.
    #[test]
    fn an_id_a_text_names_that_two_kinds_took_apart_is_reported() {
        let bindings = crate::core::binding_bundle::BindingIds {
            directives: HashMap::from([
                ("custom-tone".to_string(), "custom-tone-2".to_string()),
                ("custom-only".to_string(), "custom-only-2".to_string()),
            ]),
            profiles: HashMap::from([("custom-tone".to_string(), "custom-tone".to_string())]),
        };
        let workflow = json!({
            "id": "wf-1", "name": "Review", "project_id": null,
            "trigger": {"type": "Manual"}, "actions": [],
            "safety": {"sandbox": false, "require_approval": false},
            "enabled": true,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
            "steps": [{"name": "s", "exec_command": "python3",
                       "exec_args": ["-c", "D = ['custom-tone', 'custom-only']"],
                       "directive_ids": ["custom-tone"]}],
            "on_failure": [],
        });
        assert_eq!(
            ambiguous_in_value(ResourceKind::Workflow, &workflow, &|id| bindings
                .ambiguous(id)),
            ["custom-tone"]
        );
        let prompt = json!({
            "id": "qp-1", "name": "Daily", "icon": "x",
            "prompt_template": "Use custom-tone and custom-only.",
            "variables": [], "agent": "ClaudeCode", "project_id": null,
            "directive_ids": ["custom-tone"],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        });
        assert_eq!(
            ambiguous_in_value(ResourceKind::QuickPrompt, &prompt, &|id| bindings
                .ambiguous(id)),
            ["custom-tone"]
        );
    }

    #[test]
    fn remap_html_is_byte_identical_when_no_reference_changes() {
        let html = r#"<p>🦀</p><script type="application/kronn-action" data-action-id="go">{ "kind": "workflow", "target_id": "old" }</script>"#;
        let mut map = maps();
        map.get_mut(&ResourceKind::Workflow)
            .unwrap()
            .insert("old".into(), "old".into());
        assert_eq!(remap_html(html, &map, None).unwrap(), html);
        assert!(remap_html(
            html,
            &BTreeMap::from([(ResourceKind::Workflow, HashMap::new())]),
            None
        )
        .is_err());
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod page_files_tests {
    use super::*;
    use crate::db::live_pages::{save_revision_in, RevisionEdit};

    fn asked(content: String) -> ArtifactImportRequest {
        serde_json::from_value(json!({ "content": content })).unwrap()
    }

    async fn imported(state: &AppState, content: String) -> ApiResponse<ArtifactImportResult> {
        let mut request = asked(content);
        let Json(seen) = preview(State(state.clone()), Json(request.clone())).await;
        assert!(seen.success, "{:?}", seen.error);
        request.preview_digest = seen.data.map(|seen| seen.digest);
        import(State(state.clone()), None, None, Json(request))
            .await
            .0
    }

    /// KT-2521 — a page leaves with its files and comes back with the same bytes; one
    /// without files is written as before.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_page_travels_with_its_files() {
        let data = tempfile::tempdir().unwrap();
        crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap()),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let page = |files: Value, version: u32| {
            json!({
                "kind": BUNDLE_KIND, "version": version, "exported_at": Utc::now(),
                "artifact": {
                    "id": "page-1", "title": "Files", "slug": "files",
                    "html": "<h1>Files</h1>", "created_by_agent": null, "datasets": [],
                    "files": files,
                },
            })
            .to_string()
        };
        // cHt9 is « p{} ».
        for (files, why) in [
            (json!([{"path": "../a.css", "base64": "cHt9"}]), "'..'"),
            (json!([{"path": "a.css", "base64": "?"}]), "base64"),
            (
                json!([{"path": "a.png", "base64": "cHt9"}]),
                "does not hold",
            ),
        ] {
            let Json(refused) = import(
                State(state.clone()),
                None,
                None,
                Json(asked(page(files, 3))),
            )
            .await;
            let error = refused.error.unwrap_or_default();
            assert!(error.contains(why), "{error} / {why}");
        }
        let bare = imported(&state, page(json!([]), 2)).await;
        assert!(bare.success, "{:?}", bare.error);
        let exported = state
            .db
            .with_conn(|conn| {
                let id: String =
                    conn.query_row("SELECT id FROM live_pages", [], |row| row.get(0))?;
                let before = export_bundle(conn, &id)?;
                assert_eq!(before.version, VERSION_WITHOUT_FILES);
                assert!(!serde_json::to_string(&before)?.contains("\"files\":"));
                let root = crate::core::asset_store::root()?;
                let store = crate::db::page_files::Store {
                    root: &root,
                    limits: AssetLimits {
                        min_free_mb: 0,
                        ..Default::default()
                    },
                };
                let files = [LivePageFileChange {
                    path: "css/a.css".into(),
                    content: Some("p{}".into()),
                    ..Default::default()
                }];
                let edit = RevisionEdit {
                    files: &files,
                    ..Default::default()
                };
                save_revision_in(conn, &id, &edit, Some(store))?;
                let bundle = export_bundle(conn, &id)?;
                crate::db::page_files::delete_page(conn, &root, &id)?;
                Ok(bundle)
            })
            .await
            .unwrap();
        assert_eq!(exported.version, BUNDLE_VERSION);
        let content = serde_json::to_string(&exported).unwrap();
        let back = imported(&state, content).await;
        assert!(back.success, "{:?}", back.error);
        let text = state
            .db
            .with_conn(|conn| {
                let id: String =
                    conn.query_row("SELECT id FROM live_pages", [], |row| row.get(0))?;
                let detail = crate::db::live_pages::get_live_page(conn, &id)?.unwrap();
                let file = &detail.revision.files[0];
                assert_eq!(file.path, "css/a.css");
                crate::db::page_files::text_of(&crate::core::asset_store::root()?, file)
            })
            .await
            .unwrap();
        assert_eq!(text, "p{}");
    }
}
