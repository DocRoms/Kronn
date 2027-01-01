//! KT-2203 — the plugin and model connections an imported file's steps name
//! that this Kronn does not have, and the local connection the importer binds
//! each one to.
//!
//! A connection id is local to the Kronn that made it: the file carries it as
//! a reference. The preview lists each foreign id once, with the plugin it is
//! for (`api_plugin_slug` on an ApiCall step or a Quick API, the export's
//! `connection_plugins` map for an Agent step's `mcp_config_ids`), the steps
//! that use it and this Kronn's connections of the same plugin. The import
//! replaces the foreign id with the chosen one wherever it appears.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{bail, Result};
use rusqlite::Connection;

use crate::models::{
    AgentType, ConnectionImportCandidate, ConnectionImportChange, ConnectionImportChoice,
    ConnectionImportNeed, ConnectionImportNote, ConnectionImportUsage, ExternalApiConnection,
    ExternalApiConnectionPreset, QuickApi, QuickPrompt, ShadowAgent, StepType, Workflow,
    WorkflowStep, WorkflowTrigger,
};

pub const PLUGIN: &str = "plugin_connection";
pub const MODEL: &str = "model_connection";

/// What a model connection must serve where the file uses it: a connection
/// that cannot is never offered, so never preselected.
#[derive(Debug, Clone, PartialEq)]
enum Serves {
    /// An agent / connection pair: the connection goes with this agent
    /// (`external_api_connections::agent_mismatch`, the save's rule).
    Agent(AgentType),
    /// A Decide step: an OpenRouter connection whose decision model is this
    /// one, the run's rule (`workflows::decide_step::callable_decision_model`,
    /// a layer above this one).
    Decision(Option<String>),
}

impl Serves {
    fn allows(&self, connection: &ExternalApiConnection) -> bool {
        match self {
            Self::Agent(agent) => {
                crate::db::external_api_connections::agent_mismatch(connection, agent).is_none()
            }
            Self::Decision(model) => {
                let callable = (connection.origin_preset
                    == ExternalApiConnectionPreset::OpenRouter)
                    .then_some(connection.decision_model.as_deref())
                    .flatten()
                    .map(str::trim)
                    .filter(|model| !model.is_empty());
                callable.is_some() && callable == model.as_deref()
            }
        }
    }
}

/// One place a connection id is named.
struct Slot {
    kind: &'static str,
    /// The plugin a plugin config is for, when the file says so.
    plugin: Option<String>,
    /// What a model connection must serve there.
    serves: Option<Serves>,
    /// A Quick Prompt's own connection: the prompt's agent.
    prompt: Option<AgentType>,
}

impl Slot {
    fn plugin(plugin: Option<String>) -> Self {
        Self {
            kind: PLUGIN,
            plugin,
            serves: None,
            prompt: None,
        }
    }

    fn model(serves: Option<Serves>) -> Self {
        Self {
            kind: MODEL,
            plugin: None,
            serves,
            prompt: None,
        }
    }
}

type Visit<'v> = dyn FnMut(Slot, &mut String) + 'v;

fn visit_agent(choice: &mut ShadowAgent, visit: &mut Visit<'_>) {
    let serves = Some(Serves::Agent(choice.agent.clone()));
    if let Some(id) = choice
        .connection_id
        .as_mut()
        .filter(|id| !id.trim().is_empty())
    {
        visit(Slot::model(serves), id);
    }
}

/// Every connection id a step names, mutable, with its kind and the plugin it
/// is for when the step or the file says so. `mcp_config_ids` is deduplicated
/// afterwards: two foreign ids bound to the same local one name it once.
fn visit_step(step: &mut WorkflowStep, plugins: &BTreeMap<String, String>, visit: &mut Visit<'_>) {
    let slug = step
        .api_plugin_slug
        .clone()
        .filter(|slug| !slug.trim().is_empty());
    if let Some(id) = step
        .api_config_id
        .as_mut()
        .filter(|id| !id.trim().is_empty())
    {
        let plugin = slug.or_else(|| plugins.get(id.as_str()).cloned());
        visit(Slot::plugin(plugin), id);
    }
    if !step.mcp_config_ids.is_empty() {
        for id in step
            .mcp_config_ids
            .iter_mut()
            .filter(|id| !id.trim().is_empty())
        {
            let plugin = plugins.get(id.as_str()).cloned();
            visit(Slot::plugin(plugin), id);
        }
        let mut seen = BTreeSet::new();
        step.mcp_config_ids.retain(|id| seen.insert(id.clone()));
    }
    // As `connection_pairs::pairs` reads it: an Agent step pairs its own
    // connection with its agent.
    let own = (step.step_type == StepType::Agent).then(|| Serves::Agent(step.agent.clone()));
    if let Some(id) = step
        .agent_settings
        .as_mut()
        .and_then(|settings| settings.connection_id.as_mut())
        .filter(|id| !id.trim().is_empty())
    {
        visit(Slot::model(own), id);
    }
    if let Some(decide) = step.decide.as_mut() {
        // As `decide_step::own_model` reads it.
        let model = decide
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_owned);
        if let Some(id) = decide
            .connection_id
            .as_mut()
            .filter(|id| !id.trim().is_empty())
        {
            visit(Slot::model(Some(Serves::Decision(model))), id);
        }
    }
    for shadow in &mut step.shadows {
        if let Some(choice) = shadow.agent.as_mut() {
            visit_agent(choice, visit);
        }
    }
    if let Some(choice) = step
        .shadow_merge
        .as_mut()
        .and_then(|merge| merge.agent.as_mut())
    {
        visit_agent(choice, visit);
    }
}

/// The plugin config a Watch trigger polls through.
fn visit_trigger(
    trigger: &mut WorkflowTrigger,
    plugins: &BTreeMap<String, String>,
    visit: &mut Visit<'_>,
) {
    let WorkflowTrigger::Watch(watch) = trigger else {
        return;
    };
    let slug = watch
        .api_plugin_slug
        .clone()
        .filter(|slug| !slug.trim().is_empty());
    if let Some(id) = watch
        .api_config_id
        .as_mut()
        .filter(|id| !id.trim().is_empty())
    {
        let plugin = slug.or_else(|| plugins.get(id.as_str()).cloned());
        visit(Slot::plugin(plugin), id);
    }
}

fn visit_workflow(
    workflow: &mut Workflow,
    plugins: &BTreeMap<String, String>,
    visit: &mut Visit<'_>,
) {
    for step in workflow
        .steps
        .iter_mut()
        .chain(workflow.on_failure.iter_mut())
    {
        visit_step(step, plugins, visit);
    }
    visit_trigger(&mut workflow.trigger, plugins, visit);
}

fn visit_quick_api(api: &mut QuickApi, visit: &mut Visit<'_>) {
    if !api.api_config_id.trim().is_empty() {
        let plugin = Some(api.api_plugin_slug.clone()).filter(|slug| !slug.trim().is_empty());
        visit(Slot::plugin(plugin), &mut api.api_config_id);
    }
}

/// The prompt's own connection (validated against its agent by the save,
/// `api::quick_prompts::validate_connection_target`, and hydrated onto the
/// steps that run it) and its settings' one, which neither the save nor a run
/// reads: no agent rule for it.
fn visit_quick_prompt(prompt: &mut QuickPrompt, visit: &mut Visit<'_>) {
    let agent = prompt.agent.clone();
    if let Some(id) = prompt
        .connection_id
        .as_mut()
        .filter(|id| !id.trim().is_empty())
    {
        let slot = Slot {
            prompt: Some(agent.clone()),
            ..Slot::model(Some(Serves::Agent(agent)))
        };
        visit(slot, id);
    }
    if let Some(id) = prompt
        .agent_settings
        .as_mut()
        .and_then(|settings| settings.connection_id.as_mut())
        .filter(|id| !id.trim().is_empty())
    {
        visit(Slot::model(None), id);
    }
}

/// What the exported content's plugin configs are for: config id → plugin id,
/// for every config a step or a Quick API names that exists here.
pub fn connection_plugins<'a>(
    conn: &Connection,
    workflows: impl IntoIterator<Item = &'a Workflow>,
    quick_apis: impl IntoIterator<Item = &'a QuickApi>,
) -> Result<BTreeMap<String, String>> {
    plugins_of(conn, plugin_config_ids(workflows, quick_apis))
}

/// The plugin config ids the steps and Quick APIs name.
pub fn plugin_config_ids<'a>(
    workflows: impl IntoIterator<Item = &'a Workflow>,
    quick_apis: impl IntoIterator<Item = &'a QuickApi>,
) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let none = BTreeMap::new();
    let mut take = |slot: Slot, id: &mut String| {
        if slot.kind == PLUGIN {
            ids.insert(id.clone());
        }
    };
    for workflow in workflows {
        visit_workflow(&mut workflow.clone(), &none, &mut take);
    }
    for api in quick_apis {
        visit_quick_api(&mut api.clone(), &mut take);
    }
    ids
}

/// The plugin each of `ids` is for, on this Kronn; an unknown id is left out.
pub fn plugins_of(conn: &Connection, ids: BTreeSet<String>) -> Result<BTreeMap<String, String>> {
    let mut plugins = BTreeMap::new();
    for id in ids {
        if let Some(config) = crate::db::mcps::get_config(conn, &id)? {
            plugins.insert(id, config.server_id);
        }
    }
    Ok(plugins)
}

/// Each plugin's name on this Kronn: the installed ones, else the built-in
/// registry's for a plugin this Kronn never installed.
pub(super) fn plugin_names(conn: &Connection) -> Result<HashMap<String, String>> {
    let mut servers: HashMap<String, String> = crate::core::registry::builtin_registry()
        .into_iter()
        .map(|definition| (definition.id, definition.name))
        .collect();
    servers.extend(
        crate::db::mcps::list_servers(conn)?
            .into_iter()
            .map(|server| (server.id, server.name)),
    );
    Ok(servers)
}

/// The content an import is about to create.
pub struct Imported<'a> {
    pub workflows: Vec<&'a Workflow>,
    pub quick_prompts: Vec<&'a QuickPrompt>,
    pub quick_apis: Vec<&'a QuickApi>,
    /// The file's `connection_plugins`.
    pub plugins: &'a BTreeMap<String, String>,
    /// The connections an earlier import chose: by their name in the file.
    pub kept: &'a BTreeMap<String, super::connection_names::Kept>,
}

/// For [`Imported::kept`], where there was no earlier import.
pub static NONE_KEPT: BTreeMap<String, super::connection_names::Kept> = BTreeMap::new();

/// Who uses a connection, and where.
struct Owner<'o> {
    kind: &'static str,
    id: &'o str,
    name: &'o str,
}

/// Where in the owner: a step (by name) or the Watch trigger.
enum Place<'p> {
    Whole,
    Step(&'p str),
    Trigger,
}

fn usage<'u>(
    usages: &'u mut Vec<ConnectionImportUsage>,
    owner: &Owner<'_>,
) -> &'u mut ConnectionImportUsage {
    let index = match usages
        .iter()
        .position(|u| u.owner_kind == owner.kind && u.owner_id == owner.id)
    {
        Some(index) => index,
        None => {
            usages.push(ConnectionImportUsage {
                owner_kind: owner.kind.into(),
                owner_id: owner.id.into(),
                owner: owner.name.into(),
                steps: Vec::new(),
                trigger: false,
                prompt_agent: None,
            });
            usages.len() - 1
        }
    };
    &mut usages[index]
}

/// Each connection the imported content names that this Kronn lacks, or has
/// but cannot run where the file uses it (a model connection of another agent),
/// in the order the file first names it, with this Kronn's candidates for it.
pub fn needs(
    conn: &Connection,
    imported: &Imported<'_>,
    project_id: Option<&str>,
) -> Result<Vec<ConnectionImportNeed>> {
    let mut order: Vec<(String, String)> = Vec::new();
    let mut found: HashMap<(String, String), ConnectionImportNeed> = HashMap::new();
    // What each model connection must serve, wherever it is used.
    let mut serves: HashMap<(String, String), Vec<Serves>> = HashMap::new();
    let mut record = |slot: Slot, id: &str, owner: &Owner<'_>, place: Place<'_>| {
        let key = (slot.kind.to_owned(), id.to_owned());
        let need = found.entry(key.clone()).or_insert_with(|| {
            order.push(key.clone());
            ConnectionImportNeed {
                kind: slot.kind.into(),
                id: id.into(),
                plugin: None,
                plugin_name: None,
                usages: Vec::new(),
                candidates: Vec::new(),
                preselected: None,
                kept: false,
                changed: None,
                local_label: None,
                local_misfit: Vec::new(),
                for_agents: Vec::new(),
                for_decision_models: Vec::new(),
            }
        });
        if need.plugin.is_none() {
            need.plugin = slot.plugin;
        }
        if let Some(rule) = slot.serves {
            let rules = serves.entry(key).or_default();
            if !rules.contains(&rule) {
                rules.push(rule);
            }
        }
        let usage = usage(&mut need.usages, owner);
        if slot.prompt.is_some() {
            usage.prompt_agent = slot.prompt;
        }
        match place {
            Place::Whole => {}
            Place::Step(step) => {
                if !usage.steps.iter().any(|name| name == step) {
                    usage.steps.push(step.to_owned());
                }
            }
            Place::Trigger => usage.trigger = true,
        }
    };
    for workflow in &imported.workflows {
        let owner = Owner {
            kind: "workflow",
            id: &workflow.id,
            name: &workflow.name,
        };
        for step in workflow.steps.iter().chain(workflow.on_failure.iter()) {
            visit_step(&mut step.clone(), imported.plugins, &mut |slot, id| {
                record(slot, id, &owner, Place::Step(&step.name))
            });
        }
        visit_trigger(
            &mut workflow.trigger.clone(),
            imported.plugins,
            &mut |slot, id| record(slot, id, &owner, Place::Trigger),
        );
    }
    for api in &imported.quick_apis {
        let owner = Owner {
            kind: "quick_api",
            id: &api.id,
            name: &api.name,
        };
        visit_quick_api(&mut (*api).clone(), &mut |slot, id| {
            record(slot, id, &owner, Place::Whole)
        });
    }
    for prompt in &imported.quick_prompts {
        let owner = Owner {
            kind: "quick_prompt",
            id: &prompt.id,
            name: &prompt.name,
        };
        visit_quick_prompt(&mut (*prompt).clone(), &mut |slot, id| {
            record(slot, id, &owner, Place::Whole)
        });
    }
    if order.is_empty() {
        return Ok(Vec::new());
    }
    let configs = crate::db::mcps::list_configs(conn)?;
    let servers = plugin_names(conn)?;
    let models = crate::db::external_api_connections::list(conn)?;
    let server_name = |id: &str| servers.get(id).cloned().unwrap_or_else(|| id.to_owned());
    let mut needs = Vec::new();
    for key in order {
        let mut need = found.remove(&key).expect("recorded");
        if need.kind == PLUGIN {
            let present = configs.iter().find(|config| config.id == need.id);
            if present.is_some_and(|config| {
                need.plugin
                    .as_deref()
                    .is_none_or(|plugin| plugin == config.server_id)
            }) {
                continue;
            }
            let mut candidates: Vec<_> = configs
                .iter()
                .filter(|config| {
                    need.plugin
                        .as_deref()
                        .is_none_or(|plugin| plugin == config.server_id)
                })
                .collect();
            // The config the legacy rebind would take comes first.
            candidates.sort_by_key(|config| {
                let linked = project_id
                    .is_some_and(|project| config.project_ids.iter().any(|p| p == project));
                (!linked, !config.is_global)
            });
            need.candidates = candidates
                .into_iter()
                .map(|config| ConnectionImportCandidate {
                    id: config.id.clone(),
                    label: {
                        let label = config.label.trim();
                        if label.is_empty() {
                            server_name(&config.server_id)
                        } else if need.plugin.is_some() {
                            label.to_owned()
                        } else {
                            format!("{} · {label}", server_name(&config.server_id))
                        }
                    },
                })
                .collect();
            need.plugin_name = need.plugin.as_deref().map(server_name);
            if need.plugin.is_some() {
                need.preselected = preselected(&need);
            }
        } else {
            // Only a connection every use can run on: the agent it pairs
            // with, or a Decide step's decision model.
            let rules = serves.get(&key).map(Vec::as_slice).unwrap_or_default();
            // One this Kronn has is kept where it fits; where it does not (a
            // workflow saved before KT-2032, a preset changed since), it is a
            // row too, bound like a missing one.
            if let Some(local) = models.iter().find(|model| model.id == need.id) {
                let fits = rules.iter().all(|rule| rule.allows(local));
                if fits {
                    continue;
                }
                need.local_label = Some(local.display_name.clone());
                for rule in rules.iter().filter(|rule| !rule.allows(local)) {
                    let misfit = match rule {
                        Serves::Agent(_) => "agent",
                        Serves::Decision(_) => "decision",
                    };
                    if !need.local_misfit.iter().any(|m| m == misfit) {
                        need.local_misfit.push(misfit.into());
                    }
                }
            }
            for rule in rules {
                match rule {
                    Serves::Agent(agent) => {
                        if !need.for_agents.contains(agent) {
                            need.for_agents.push(agent.clone());
                        }
                    }
                    Serves::Decision(Some(model)) => {
                        if !need.for_decision_models.contains(model) {
                            need.for_decision_models.push(model.clone());
                        }
                    }
                    Serves::Decision(None) => {}
                }
            }
            need.candidates = models
                .iter()
                .filter(|model| rules.iter().all(|rule| rule.allows(model)))
                .map(|model| ConnectionImportCandidate {
                    id: model.id.clone(),
                    label: model.display_name.clone(),
                })
                .collect();
            need.preselected = preselected(&need);
        }
        let label = |id: &str| {
            let found = need.candidates.iter().find(|one| one.id == id);
            found.map(|one| one.label.clone())
        };
        if let Some(kept) = imported.kept.get(&need.id) {
            match (label(&kept.connection), kept.now.as_deref().and_then(label)) {
                (Some(_), None) => {
                    need.kept = true;
                    need.preselected = Some(kept.connection.clone());
                }
                // Two answers for one name: the importer says which.
                (Some(label), Some(now)) => {
                    need.preselected = None;
                    need.changed = Some(ConnectionImportChange {
                        id: kept.connection.clone(),
                        label,
                        now,
                    });
                }
                (None, _) => {}
            }
        }
        needs.push(need);
    }
    Ok(needs)
}

/// The one candidate of the name the file gives (KT-2202), else the only one there is.
fn preselected(need: &ConnectionImportNeed) -> Option<String> {
    let name = super::connection_names::own_name(&need.id, need.plugin.as_deref());
    let mut same = need
        .candidates
        .iter()
        .filter(|candidate| Some(candidate.label.as_str()) == name);
    match (same.next(), same.next(), need.candidates.as_slice()) {
        (Some(one), None, _) | (None, _, [one]) => Some(one.id.clone()),
        _ => None,
    }
}

/// The importer's choices, checked against what the import needs now.
#[derive(Debug, Default, Clone)]
pub struct ConnectionRemap {
    /// (kind, foreign id) → the local id that replaces it.
    chosen: HashMap<(String, String), String>,
    /// Plugin config ids the importer chose to configure later: the legacy
    /// rebind leaves them as the file names them.
    deferred: BTreeSet<String>,
}

impl ConnectionRemap {
    /// Every choice names a connection the import needs, once, and a local
    /// connection among that need's candidates (so of the same plugin, or one
    /// its uses can run on). `conn` only words the refusal of a connection
    /// that exists here but is not a candidate.
    pub fn new(
        conn: &Connection,
        needs: &[ConnectionImportNeed],
        choices: &[ConnectionImportChoice],
    ) -> Result<Self> {
        let mut remap = Self::default();
        let mut seen = BTreeSet::new();
        for choice in choices {
            let Some(need) = needs
                .iter()
                .find(|need| need.kind == choice.kind && need.id == choice.source_id)
            else {
                bail!("Unknown connection choice: {}", choice.source_id);
            };
            if !seen.insert((&choice.kind, &choice.source_id)) {
                bail!("Duplicate connection choice: {}", choice.source_id);
            }
            match &choice.target_id {
                Some(target) => {
                    if !need.candidates.iter().any(|c| &c.id == target) {
                        let exists = if need.kind == PLUGIN {
                            crate::db::mcps::get_config(conn, target)?.is_some()
                        } else {
                            crate::db::external_api_connections::get(conn, target)?.is_some()
                        };
                        if !exists {
                            bail!(
                                "The connection {target} chosen for {} is not on this Kronn",
                                choice.source_id
                            );
                        }
                        if need.kind == PLUGIN {
                            bail!(
                                "The connection {target} chosen for {} is a config of another plugin",
                                choice.source_id
                            );
                        }
                        bail!(
                            "The connection {target} chosen for {} cannot run where the file uses it ({})",
                            choice.source_id,
                            requirement(need)
                        );
                    }
                    remap.chosen.insert(
                        (choice.kind.clone(), choice.source_id.clone()),
                        target.clone(),
                    );
                }
                None if choice.kind == PLUGIN => {
                    remap.deferred.insert(choice.source_id.clone());
                }
                None => {}
            }
        }
        // What was chosen before stays when the request says nothing of it.
        for need in needs.iter().filter(|need| need.kept) {
            if !seen.contains(&(&need.kind, &need.id)) {
                let key = (need.kind.clone(), need.id.clone());
                remap
                    .chosen
                    .extend(need.preselected.clone().map(|id| (key, id)));
            }
        }
        Ok(remap)
    }

    /// What an import without a screen to choose on takes: the connection of the name the
    /// file gives, never the only one there is, which may be for something else.
    pub fn same_name(needs: &[ConnectionImportNeed]) -> Self {
        let chosen = needs.iter().filter_map(|need| {
            if let Some(changed) = &need.changed {
                return Some(((need.kind.clone(), need.id.clone()), changed.id.clone()));
            }
            let target = need.preselected.clone()?;
            let key = (need.kind.clone(), need.id.clone());
            if need.kept {
                return Some((key, target));
            }
            let label = need.candidates.iter().find(|one| one.id == target)?;
            let name = super::connection_names::own_name(&need.id, need.plugin.as_deref())?;
            (label.label == name).then_some((key, target))
        });
        Self {
            chosen: chosen.collect(),
            deferred: BTreeSet::new(),
        }
    }

    /// A connection someone changed here since the last import, that an update would put
    /// back without the importer having said which one to use.
    pub fn undecided<'n>(
        &self,
        needs: &'n [ConnectionImportNeed],
    ) -> Option<&'n ConnectionImportNeed> {
        needs.iter().find(|need| {
            need.changed.is_some() && self.target(need.kind == PLUGIN, &need.id).is_none()
        })
    }

    /// The importer chose to configure this plugin config later, or chose nothing for one
    /// the file names: no other is put in its place without a word.
    pub fn is_deferred(&self, id: &str) -> bool {
        self.deferred.contains(id) || super::connection_names::is_name(id)
    }

    /// What `id` was replaced with.
    pub(super) fn target(&self, plugin: bool, id: &str) -> Option<&str> {
        let kind = if plugin { PLUGIN } else { MODEL };
        let target = self.chosen.get(&(kind.to_owned(), id.to_owned()));
        target.map(String::as_str)
    }

    fn replace(&self, slot: Slot, id: &mut String) {
        if let Some(target) = self.chosen.get(&(slot.kind.to_owned(), id.clone())) {
            *id = target.clone();
        }
    }

    /// Steps, failure steps and the Watch trigger.
    pub fn apply_to_workflow(&self, workflow: &mut Workflow, plugins: &BTreeMap<String, String>) {
        visit_workflow(workflow, plugins, &mut |slot, id| self.replace(slot, id));
    }

    pub fn apply_to_quick_api(&self, api: &mut QuickApi) {
        visit_quick_api(api, &mut |slot, id| self.replace(slot, id));
    }

    pub fn apply_to_quick_prompt(&self, prompt: &mut QuickPrompt) {
        visit_quick_prompt(prompt, &mut |slot, id| self.replace(slot, id));
    }
}

/// What a model connection must serve, in words: `agent LiteLlm`, `decision
/// model m`.
fn requirement(need: &ConnectionImportNeed) -> String {
    let mut parts: Vec<String> = need
        .for_agents
        .iter()
        .map(|agent| format!("agent {agent:?}"))
        .collect();
    parts.extend(
        need.for_decision_models
            .iter()
            .map(|model| format!("decision model {model}")),
    );
    if parts.is_empty() {
        "no connection here fits".into()
    } else {
        parts.join(", ")
    }
}

/// A Quick Prompt's own connection that this Kronn lacks, or that goes with
/// another agent (the save's rule, `api::quick_prompts::
/// validate_connection_target`), once remapped: it was left to configure
/// later. The column is a foreign key
/// (`db/sql/153_quick_prompt_external_connection.sql`, `ON DELETE SET NULL`),
/// so the prompt is stored without one, as after its connection is deleted,
/// and the note returned says what that means for it. A blank id is no
/// connection: cleared without a note.
pub fn clear_unusable_prompt_connection(
    conn: &Connection,
    prompt: &mut QuickPrompt,
) -> Result<Option<ConnectionImportNote>> {
    let Some(id) = prompt.connection_id.clone() else {
        return Ok(None);
    };
    if id.trim().is_empty() {
        prompt.connection_id = None;
        return Ok(None);
    }
    let local = crate::db::external_api_connections::get(conn, &id)?;
    let usable = local.as_ref().is_some_and(|connection| {
        crate::db::external_api_connections::agent_mismatch(connection, &prompt.agent).is_none()
    });
    if usable {
        return Ok(None);
    }
    prompt.connection_id = None;
    let reason = if prompt.agent == AgentType::Custom {
        "prompt_custom"
    } else {
        "prompt_default_endpoint"
    };
    let owner = NoteOwner {
        kind: "quick_prompt",
        id: &prompt.id,
        name: &prompt.name,
    };
    let mut note = note(reason, MODEL, &owner, &id);
    note.connection_label = local.map(|connection| connection.display_name);
    note.agent = Some(prompt.agent.clone());
    Ok(Some(finish(note)))
}

/// Who a note is about.
pub struct NoteOwner<'a> {
    /// `workflow`, `quick_api` or `quick_prompt`.
    pub kind: &'static str,
    pub id: &'a str,
    pub name: &'a str,
}

/// A note with its place and reason, every detail unset and no message yet:
/// [`finish`] writes it.
pub fn note(
    reason: &str,
    kind: &str,
    owner: &NoteOwner<'_>,
    connection_id: &str,
) -> ConnectionImportNote {
    ConnectionImportNote {
        reason: reason.into(),
        kind: kind.into(),
        owner_kind: owner.kind.into(),
        owner_id: owner.id.into(),
        owner: owner.name.into(),
        step: None,
        part: None,
        shadow_id: None,
        connection_id: connection_id.into(),
        connection_label: None,
        plugin_name: None,
        agent: None,
        expected_agent: None,
        decision_model: None,
        message: String::new(),
    }
}

/// The note with its English sentence, for API and MCP clients.
pub fn finish(mut note: ConnectionImportNote) -> ConnectionImportNote {
    let mut place = match note.owner_kind.as_str() {
        "quick_api" => format!("Quick API « {} »", note.owner),
        "quick_prompt" => format!("Quick Prompt « {} »", note.owner),
        _ => format!("Workflow « {} »", note.owner),
    };
    if let Some(step) = &note.step {
        place.push_str(&format!(", step `{step}`"));
    }
    match note.part.as_deref() {
        Some("shadow") => place.push_str(&format!(
            ", shadow `{}`",
            note.shadow_id.as_deref().unwrap_or_default()
        )),
        Some("merge") => place.push_str(", merge"),
        Some("decision") => place.push_str(", decision"),
        Some("trigger") => place.push_str(", Watch trigger"),
        _ => {}
    }
    let id = &note.connection_id;
    let connection = match &note.connection_label {
        Some(label) => format!("« {label} » ({id})"),
        None => id.clone(),
    };
    let agent = |agent: &Option<AgentType>| {
        agent
            .as_ref()
            .map(|agent| format!("{agent:?}"))
            .unwrap_or_default()
    };
    note.message = match note.reason.as_str() {
        "missing" if note.kind == PLUGIN => format!(
            "{place}: plugin connection {id}{} is not on this Kronn: it fails until a connection is chosen there.",
            note.plugin_name
                .as_deref()
                .map(|name| format!(" ({name})"))
                .unwrap_or_default()
        ),
        "missing" => format!(
            "{place}: model connection {id} is not on this Kronn: the run refuses it until a connection is chosen there."
        ),
        "other_agent" => format!(
            "{place}: connection {connection} goes with agent {}, not {}: the run refuses it until a fitting connection is chosen.",
            agent(&note.expected_agent),
            agent(&note.agent)
        ),
        "decision_model" => match note.decision_model.as_deref() {
            Some(model) => format!(
                "{place}: connection {connection} is not an OpenRouter connection with decision model {model}: the run refuses it until a fitting connection is chosen."
            ),
            // `decide_step::route_for` calls the step's own model on a
            // connection: without one, no connection serves it.
            None => format!(
                "{place}: the step names no decision model of its own, so connection {connection} cannot serve it: the run refuses it until the step names one."
            ),
        },
        "prompt_custom" => format!(
            "{place} is stored without a connection: a Custom prompt cannot run until one is chosen."
        ),
        _ => format!(
            "{place} is stored without a connection: it, and the steps that run it on the same agent, use this Kronn's default {} endpoint until one is chosen.",
            agent(&note.agent)
        ),
    };
    note
}

/// The plugin configs a stored workflow's steps and Watch trigger name that
/// this Kronn does not have: each fails until one is chosen there.
pub fn workflow_plugin_notes(
    conn: &Connection,
    workflow: &Workflow,
    plugins: &BTreeMap<String, String>,
) -> Result<Vec<ConnectionImportNote>> {
    let owner = NoteOwner {
        kind: "workflow",
        id: &workflow.id,
        name: &workflow.name,
    };
    /// A plugin config named by a step (by name) or by the Watch trigger.
    struct Named {
        step: Option<String>,
        trigger: bool,
        plugin: Option<String>,
        id: String,
    }
    let mut slots: Vec<Named> = Vec::new();
    for step in workflow.steps.iter().chain(workflow.on_failure.iter()) {
        visit_step(&mut step.clone(), plugins, &mut |slot, id| {
            if slot.kind == PLUGIN {
                slots.push(Named {
                    step: Some(step.name.clone()),
                    trigger: false,
                    plugin: slot.plugin,
                    id: id.clone(),
                });
            }
        });
    }
    visit_trigger(&mut workflow.trigger.clone(), plugins, &mut |slot, id| {
        slots.push(Named {
            step: None,
            trigger: true,
            plugin: slot.plugin,
            id: id.clone(),
        });
    });
    let names = plugin_names(conn)?;
    let mut notes = Vec::new();
    let mut seen = BTreeSet::new();
    for named in slots {
        if !seen.insert((named.step.clone(), named.trigger, named.id.clone()))
            || crate::db::mcps::get_config(conn, &named.id)?.is_some()
        {
            continue;
        }
        let mut note = note("missing", PLUGIN, &owner, &named.id);
        note.step = named.step;
        note.part = named.trigger.then(|| "trigger".to_owned());
        note.plugin_name = named
            .plugin
            .map(|plugin| names.get(&plugin).cloned().unwrap_or(plugin));
        notes.push(finish(note));
    }
    Ok(notes)
}

/// A stored Quick API's plugin config this Kronn does not have.
pub fn quick_api_note(conn: &Connection, api: &QuickApi) -> Result<Option<ConnectionImportNote>> {
    let id = api.api_config_id.trim();
    if id.is_empty() || crate::db::mcps::get_config(conn, id)?.is_some() {
        return Ok(None);
    }
    let owner = NoteOwner {
        kind: "quick_api",
        id: &api.id,
        name: &api.name,
    };
    let mut note = note("missing", PLUGIN, &owner, id);
    let plugin = api.api_plugin_slug.trim();
    if !plugin.is_empty() {
        note.plugin_name = Some(
            plugin_names(conn)?
                .get(plugin)
                .cloned()
                .unwrap_or_else(|| plugin.to_owned()),
        );
    }
    Ok(Some(finish(note)))
}

#[cfg(test)]
#[path = "connection_import_test.rs"]
mod tests;
