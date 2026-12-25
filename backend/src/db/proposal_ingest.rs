//! Validate and store planning proposals on the connection that records their message.
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The mutation an item requests. `open` is a local navigation, never persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProposalItemAction {
    Create,
    Status,
    Complete,
    Unblock,
}

/// The proposed fields for one item — a flat union covering every action
/// (create carries title/description/priority/placement/is_primary; the
/// mutations carry task_id and, for `status`, the target status).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProposalItemPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub placement: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub is_primary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<String>,
    /// KT-2302 — the task a created one goes under (an id or `KT-N`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_id: Option<String>,
}

// ─── Fence parsing (mirrors frontend lib/planningProposal.ts) ────────────────

/// One parsed, validated item ready to persist (create_many expands to N).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProposalItem {
    pub action: ProposalItemAction,
    pub payload: ProposalItemPayload,
}

const PRIORITIES: &[&str] = &["critical", "high", "normal", "low"];
const PLACEMENTS: &[&str] = &["active", "later"];
const STATUSES: &[&str] = &["idea", "todo", "in_progress", "blocked", "done", "archived"];

/// Extract the JSON body of each ```kronn-plan-action``` fence, in order.
pub fn extract_plan_action_fences(content: &str) -> Vec<String> {
    let mut fences = Vec::new();
    let mut in_fence = false;
    let mut buf = String::new();
    for line in content.lines() {
        let trimmed = line.trim_start();
        if !in_fence
            && trimmed.starts_with("```")
            && trimmed.trim_start_matches('`').trim() == "kronn-plan-action"
        {
            in_fence = true;
            buf.clear();
            continue;
        }
        if in_fence && trimmed.starts_with("```") {
            fences.push(std::mem::take(&mut buf));
            in_fence = false;
            continue;
        }
        if in_fence {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    fences
}

fn non_empty(value: &serde_json::Value, key: &str) -> Option<String> {
    let s = value.get(key)?.as_str()?;
    (!s.trim().is_empty()).then(|| s.to_string())
}

fn validated(value: &serde_json::Value, key: &str, allowed: &[&str]) -> Option<Option<String>> {
    match value.get(key) {
        None => Some(None),
        Some(v) => {
            let s = v.as_str()?;
            allowed.contains(&s).then(|| Some(s.to_string()))
        }
    }
}

/// A parent reference, when one is given, is a non-empty string; `null`
/// gives none.
fn parent_ref(value: &serde_json::Value) -> Option<Option<String>> {
    match value.get("parent_id") {
        None | Some(serde_json::Value::Null) => Some(None),
        Some(_) => Some(Some(non_empty(value, "parent_id")?)),
    }
}

/// One task to create; `inherited` is the parent a `create_many` names for
/// every task that names none of its own (KT-2302).
fn parse_create(value: &serde_json::Value, inherited: Option<&str>) -> Option<ParsedProposalItem> {
    let title = non_empty(value, "title")?;
    // description, when present, must be a string.
    let description = match value.get("description") {
        None => None,
        Some(v) => Some(v.as_str()?.to_string()),
    };
    let priority = validated(value, "priority", PRIORITIES)?;
    let placement = validated(value, "placement", PLACEMENTS)?;
    let is_primary = match value.get("is_primary") {
        None => None,
        Some(v) => Some(v.as_bool()?),
    };
    let parent_id = parent_ref(value)?.or_else(|| inherited.map(str::to_string));
    Some(ParsedProposalItem {
        action: ProposalItemAction::Create,
        payload: ProposalItemPayload {
            title: Some(title),
            description,
            priority,
            placement,
            is_primary,
            task_id: None,
            status: None,
            parent_id,
        },
    })
}

/// Parse one fence's JSON into persistable items. Returns `None` for an invalid
/// fence or an `open` action (navigation, never persisted) — the message is
/// then kept raw with no proposal.
pub fn parse_proposal_items(json: &str) -> Option<Vec<ParsedProposalItem>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    match value.get("action")?.as_str()? {
        "open" => None,
        "create" => Some(vec![parse_create(&value, None)?]),
        "create_many" => {
            let tasks = value.get("tasks")?.as_array()?;
            if tasks.is_empty() {
                return None;
            }
            let parent = parent_ref(&value)?;
            tasks
                .iter()
                .map(|task| parse_create(task, parent.as_deref()))
                .collect()
        }
        "status" => {
            let task_id = non_empty(&value, "task_id")?;
            let status = value.get("status")?.as_str()?;
            if !STATUSES.contains(&status) {
                return None;
            }
            Some(vec![ParsedProposalItem {
                action: ProposalItemAction::Status,
                payload: ProposalItemPayload {
                    task_id: Some(task_id),
                    status: Some(status.to_string()),
                    ..Default::default()
                },
            }])
        }
        action @ ("complete" | "unblock") => {
            let task_id = non_empty(&value, "task_id")?;
            let act = if action == "complete" {
                ProposalItemAction::Complete
            } else {
                ProposalItemAction::Unblock
            };
            Some(vec![ParsedProposalItem {
                action: act,
                payload: ProposalItemPayload {
                    task_id: Some(task_id),
                    ..Default::default()
                },
            }])
        }
        _ => None,
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod parse_tests {
    use super::*;

    #[test]
    fn extracts_and_parses_create_many_into_n_items() {
        let content = "prose\n\n```kronn-plan-action\n{\"action\":\"create_many\",\"tasks\":[{\"title\":\"A\"},{\"title\":\"B\",\"priority\":\"high\"}]}\n```\nmore prose";
        let fences = extract_plan_action_fences(content);
        assert_eq!(fences.len(), 1);
        let items = parse_proposal_items(&fences[0]).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].action, ProposalItemAction::Create);
        assert_eq!(items[0].payload.title.as_deref(), Some("A"));
        assert_eq!(items[1].payload.priority.as_deref(), Some("high"));
    }

    #[test]
    fn open_and_invalid_are_dropped() {
        assert!(parse_proposal_items("{\"action\":\"open\"}").is_none());
        assert!(parse_proposal_items("{\"action\":\"create\"}").is_none()); // no title
        assert!(parse_proposal_items(
            "{\"action\":\"status\",\"task_id\":\"KT-1\",\"status\":\"bogus\"}"
        )
        .is_none());
        assert!(parse_proposal_items("not json").is_none());
    }

    #[test]
    fn mutations_parse_task_id() {
        let complete =
            parse_proposal_items("{\"action\":\"complete\",\"task_id\":\"KT-9\"}").unwrap();
        assert_eq!(complete[0].action, ProposalItemAction::Complete);
        assert_eq!(complete[0].payload.task_id.as_deref(), Some("KT-9"));
        let status = parse_proposal_items(
            "{\"action\":\"status\",\"task_id\":\"KT-9\",\"status\":\"in_progress\"}",
        )
        .unwrap();
        assert_eq!(status[0].payload.status.as_deref(), Some("in_progress"));
    }
}

// ─── Ingestion (called from insert_message, same transaction) ────────────────

impl ProposalItemAction {
    pub fn as_db_str(self) -> &'static str {
        match self {
            ProposalItemAction::Create => "create",
            ProposalItemAction::Status => "status",
            ProposalItemAction::Complete => "complete",
            ProposalItemAction::Unblock => "unblock",
        }
    }

    pub fn from_db_str(s: &str) -> Option<ProposalItemAction> {
        match s {
            "create" => Some(ProposalItemAction::Create),
            "status" => Some(ProposalItemAction::Status),
            "complete" => Some(ProposalItemAction::Complete),
            "unblock" => Some(ProposalItemAction::Unblock),
            _ => None,
        }
    }
}

/// Persist the durable proposals for one Agent message's `kronn-plan-action`
/// fences, in the CALLER's transaction (so a proposal exists iff its message
/// exists). Deterministic IDs (`proposal:<msg>:<fence>` / `…:<item>`) +
/// `INSERT OR IGNORE` make re-ingestion (bulk import, replay) a no-op — never a
/// duplicate. A message with no valid fence is a no-op; `open` is not persisted.
pub fn ingest_message_proposals(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
    content: &str,
) -> Result<()> {
    // Cheap early-out: the vast majority of messages carry no fence.
    if !content.contains("kronn-plan-action") {
        return Ok(());
    }
    let now = Utc::now().to_rfc3339();
    for (fence_index, fence) in extract_plan_action_fences(content).into_iter().enumerate() {
        let Some(items) = parse_proposal_items(&fence) else {
            continue;
        };
        if items.is_empty() {
            continue;
        }
        let proposal_id = format!("proposal:{message_id}:{fence_index}");
        conn.execute(
            "INSERT OR IGNORE INTO planning_proposals
                 (id, discussion_id, source_message_id, fence_index,
                  aggregate_state, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?5)",
            params![
                proposal_id,
                discussion_id,
                message_id,
                fence_index as i64,
                now
            ],
        )?;
        for (item_index, item) in items.into_iter().enumerate() {
            let item_id = format!("{proposal_id}:{item_index}");
            let payload = serde_json::to_string(&item.payload)?;
            // A task outside the room's project is refused on arrival, with
            // its reason on the card, and never offered for acceptance.
            let refused = match (&item.payload.task_id, &item.payload.parent_id) {
                (Some(task), _) => task_outside_room(conn, discussion_id, task)?,
                (None, Some(parent)) => parent_outside_room(conn, discussion_id, parent)?,
                (None, None) => None,
            };
            conn.execute(
                "INSERT OR IGNORE INTO planning_proposal_items
                     (id, proposal_id, item_index, action, payload_json, state,
                      rejected_reason, decided_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    item_id,
                    proposal_id,
                    item_index as i64,
                    item.action.as_db_str(),
                    payload,
                    if refused.is_some() {
                        "rejected"
                    } else {
                        "pending"
                    },
                    refused,
                    refused.as_ref().map(|_| now.clone()),
                ],
            )?;
        }
    }
    Ok(())
}

/// The project of a proposal's room (`None` for a General room).
pub fn room_project(conn: &Connection, discussion_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT project_id FROM discussions WHERE id = ?1",
            params![discussion_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Why an item may not touch its task from this room: the task must belong to
/// the room's project and to no other (a General room only reaches
/// project-less tasks), the same rule as a bridge token's write.
pub(crate) fn task_outside_room(
    conn: &Connection,
    discussion_id: &str,
    task_ref: &str,
) -> Result<Option<String>> {
    let Some(task_id) = crate::db::task_reference::lookup_task_id(conn, task_ref)? else {
        return Ok(None);
    };
    let mut stmt =
        conn.prepare("SELECT project_id FROM planning_task_projects WHERE task_id = ?1")?;
    let projects = stmt
        .query_map(params![task_id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let room = room_project(conn, discussion_id)?;
    Ok(match room {
        Some(project) if projects.contains(&project) && projects.len() > 1 => {
            Some("the task is shared with other projects".to_string())
        }
        Some(project) if projects.contains(&project) => None,
        None if projects.is_empty() => None,
        _ => Some("the task is outside this discussion's project".to_string()),
    })
}

/// KT-2302 — why a created task may not go under `parent_ref`: the parent must
/// exist and be a task this room may touch.
pub(crate) fn parent_outside_room(
    conn: &Connection,
    discussion_id: &str,
    parent_ref: &str,
) -> Result<Option<String>> {
    if crate::db::task_reference::lookup_task_id(conn, parent_ref)?.is_none() {
        return Ok(Some("the parent task does not exist".to_string()));
    }
    Ok(task_outside_room(conn, discussion_id, parent_ref)?.map(|why| format!("parent: {why}")))
}
