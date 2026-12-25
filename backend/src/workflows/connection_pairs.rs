//! The agent / named-connection pairs a workflow's steps run on (KT-2032).
//!
//! A step's `agent_settings.connection_id`, a shadow's agent and its merge's
//! agent each pair an agent with a connection. The run refuses a pair whose
//! connection is gone or goes with another agent
//! (`steps::resolve_step_connection`); saving refuses it first with the same
//! rule (`external_api_connections::agent_mismatch`), and the readiness check
//! reports it on a workflow saved before.

use crate::models::{AgentType, ExternalApiConnection, ShadowAgent, StepType, WorkflowStep};

/// One pair a run would check.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionPair {
    pub step: String,
    /// `Some("shadow `x`")` or `Some("merge")`; `None` for the step itself.
    pub part: Option<String>,
    /// The shadow's id, for a shadow's pair.
    pub shadow_id: Option<String>,
    pub agent: AgentType,
    pub connection_id: String,
}

/// A pair the run would refuse, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct PairRefusal {
    pub pair: ConnectionPair,
    /// The agent the connection goes with; `None` when it does not exist.
    pub expected: Option<AgentType>,
}

impl PairRefusal {
    pub fn message(&self) -> String {
        let pair = &self.pair;
        let place = match &pair.part {
            Some(_) => match &pair.shadow_id {
                Some(id) => format!("Étape « {} », ombre « {id} »", pair.step),
                None => format!("Étape « {} », fusion", pair.step),
            },
            None => format!("Étape « {} »", pair.step),
        };
        let connection = &pair.connection_id;
        match &self.expected {
            Some(expected) => format!(
                "{place} : la connexion {connection} est incompatible avec {:?}. Choisissez l’agent {expected:?} pour la connexion {connection}.",
                pair.agent
            ),
            None => format!(
                "{place} : la connexion {connection} n’existe pas. Choisissez une connexion disponible."
            ),
        }
    }
}

fn shadow_pair(
    step: &str,
    part: String,
    shadow_id: Option<String>,
    choice: &ShadowAgent,
) -> Option<ConnectionPair> {
    // As `shadow::apply_shadow_agent` applies it: a blank id is no connection.
    let connection_id = choice
        .connection_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())?;
    Some(ConnectionPair {
        step: step.to_string(),
        part: Some(part),
        shadow_id,
        agent: choice.agent.clone(),
        connection_id: connection_id.to_string(),
    })
}

/// Every pair `steps` name: each Agent step's own connection, each shadow's
/// agent and the shadow merge's agent.
pub fn pairs(steps: &[WorkflowStep]) -> Vec<ConnectionPair> {
    let mut found = Vec::new();
    for step in steps {
        let name = &step.name;
        if step.step_type == StepType::Agent {
            if let Some(connection_id) = step
                .agent_settings
                .as_ref()
                .and_then(|settings| settings.connection_id.as_deref())
                .filter(|id| !id.trim().is_empty())
            {
                found.push(ConnectionPair {
                    step: name.clone(),
                    part: None,
                    shadow_id: None,
                    agent: step.agent.clone(),
                    connection_id: connection_id.to_string(),
                });
            }
        }
        for shadow in &step.shadows {
            if let Some(choice) = &shadow.agent {
                found.extend(shadow_pair(
                    name,
                    format!("shadow `{}`", shadow.id),
                    Some(shadow.id.clone()),
                    choice,
                ));
            }
        }
        if let Some(choice) = step.shadow_merge.as_ref().and_then(|m| m.agent.as_ref()) {
            found.extend(shadow_pair(name, "merge".into(), None, choice));
        }
    }
    found
}

/// The pairs of `steps` the run would refuse, each connection read through
/// `lookup` (`Ok(None)` = it does not exist).
pub fn refusals(
    steps: &[WorkflowStep],
    mut lookup: impl FnMut(&str) -> anyhow::Result<Option<ExternalApiConnection>>,
) -> anyhow::Result<Vec<PairRefusal>> {
    let mut refused = Vec::new();
    for pair in pairs(steps) {
        let expected = match lookup(&pair.connection_id)? {
            Some(connection) => {
                match crate::db::external_api_connections::agent_mismatch(&connection, &pair.agent)
                {
                    Some(expected) => Some(expected),
                    None => continue,
                }
            }
            None => None,
        };
        refused.push(PairRefusal { pair, expected });
    }
    Ok(refused)
}

/// [`refusals`] against the connections stored in `conn`.
pub(crate) fn refusals_in_db(
    conn: &rusqlite::Connection,
    steps: &[WorkflowStep],
) -> anyhow::Result<Vec<PairRefusal>> {
    refusals(steps, |id| {
        crate::db::external_api_connections::get(conn, id)
    })
}

/// KT-2203 — what an imported workflow, as stored, leaves to configure about
/// connections: each pair the run would refuse (its connection is not here,
/// or goes with another agent), each Decide step whose connection is not here
/// or has not its decision model (`decide_step::callable_decision_model`, the
/// run's rule) and each plugin config not here. The import lets them through,
/// as it always did, and says so, from this one list.
pub fn import_notes(
    conn: &rusqlite::Connection,
    workflow: &crate::models::Workflow,
    plugins: &std::collections::BTreeMap<String, String>,
) -> anyhow::Result<Vec<crate::models::ConnectionImportNote>> {
    use crate::core::connection_import::{finish, note, NoteOwner, MODEL};
    let owner = NoteOwner {
        kind: "workflow",
        id: &workflow.id,
        name: &workflow.name,
    };
    let mut notes = Vec::new();
    for chain in [&workflow.steps, &workflow.on_failure] {
        for refusal in refusals_in_db(conn, chain)? {
            let pair = refusal.pair;
            let reason = if refusal.expected.is_some() {
                "other_agent"
            } else {
                "missing"
            };
            let mut note = note(reason, MODEL, &owner, &pair.connection_id);
            note.step = Some(pair.step);
            note.part = match (&pair.shadow_id, &pair.part) {
                (Some(_), _) => Some("shadow".into()),
                (None, Some(_)) => Some("merge".into()),
                (None, None) => None,
            };
            note.shadow_id = pair.shadow_id;
            note.agent = Some(pair.agent);
            note.expected_agent = refusal.expected;
            if note.expected_agent.is_some() {
                note.connection_label =
                    crate::db::external_api_connections::get(conn, &pair.connection_id)?
                        .map(|connection| connection.display_name);
            }
            notes.push(finish(note));
        }
        for step in chain.iter() {
            let Some(decide) = step.decide.as_ref() else {
                continue;
            };
            let Some(id) = decide
                .connection_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
            else {
                continue;
            };
            let model = super::decide_step::own_model(decide);
            let local = crate::db::external_api_connections::get(conn, id)?;
            let reason = match &local {
                None => "missing",
                Some(connection) => {
                    let callable = super::decide_step::callable_decision_model(connection);
                    if callable.is_some() && callable == model {
                        continue;
                    }
                    "decision_model"
                }
            };
            let mut note = note(reason, MODEL, &owner, id);
            note.step = Some(step.name.clone());
            note.part = Some("decision".into());
            note.decision_model = model.map(str::to_owned);
            note.connection_label = local.map(|connection| connection.display_name);
            notes.push(finish(note));
        }
    }
    notes.extend(crate::core::connection_import::workflow_plugin_notes(
        conn, workflow, plugins,
    )?);
    Ok(notes)
}

/// The save's check: `Err` with every refused pair of both chains, one per line.
pub fn validate_in_db(
    conn: &rusqlite::Connection,
    steps: &[WorkflowStep],
    on_failure: &[WorkflowStep],
) -> Result<(), String> {
    let mut messages = Vec::new();
    for chain in [steps, on_failure] {
        let refused = refusals_in_db(conn, chain)
            .map_err(|error| format!("The step connections could not be checked: {error}"))?;
        messages.extend(refused.iter().map(PairRefusal::message));
    }
    if messages.is_empty() {
        Ok(())
    } else {
        Err(messages.join("\n"))
    }
}
