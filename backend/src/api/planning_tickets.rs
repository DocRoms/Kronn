//! KT-2695 — one task, in Kronn and in the tracker its project declares.
//!
//! The project profile names the tracker; no tool names one. GitHub and GitLab
//! are reached with the CLI the user signed in, Jira with the project's API
//! connection and its access rules. Agents share one account there, so Kronn
//! decides between agents and the tracker only shows another person.
use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::agent_api::AgentApiCallRequest;
use crate::core::api_access::ApiCaller;
use crate::core::bridge_token::BridgeCaller;
use crate::core::project_profile::{Tracker, TrackerKind};
use crate::db::planning::{NotFree, TicketClaim};
use crate::models::{
    ApiErrorCode, ApiResponse, PlanningActor, PlanningAssigneeInput, PlanningTaskDetail,
    PlanningTicket,
};
use crate::AppState;

/// How a call to the tracker failed. Only `Lost` may have done something.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Failure {
    Refused(String),
    Lost(String),
}

impl Failure {
    fn text(self) -> String {
        match self {
            Self::Refused(text) | Self::Lost(text) => text,
        }
    }
}

#[async_trait::async_trait]
pub(crate) trait Transport: Send + Sync {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Failure>;
}

/// `gh api` or `glab api` in the project's folder.
struct ForgeCli {
    program: &'static str,
    repo: std::path::PathBuf,
    env: Vec<(String, String)>,
}

#[async_trait::async_trait]
impl Transport for ForgeCli {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Failure> {
        let (program, repo, env) = (self.program, self.repo.clone(), self.env.clone());
        let (method, path) = (method.to_string(), path.to_string());
        tokio::task::spawn_blocking(move || {
            let mut command = match program {
                "glab" => crate::api::git_ops::glab_command(&repo),
                _ => crate::api::git_ops::host_cli_command(program, &repo, &env),
            };
            command.args(["api", "--method", &method, &path]);
            let input = body.map(|body| body.to_string()).unwrap_or_default();
            if !input.is_empty() {
                command.args(["--header", "Content-Type: application/json", "--input", "-"]);
            }
            let output = crate::core::cmd::run_bounded_output(
                &mut command,
                input.as_bytes(),
                std::time::Duration::from_secs(30),
            )
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => {
                    Failure::Refused(format!("`{program}` is not installed where Kronn looks"))
                }
                _ => Failure::Lost(format!("`{program}` could not run: {error}")),
            })?;
            let crate::core::cmd::BoundedOutput::Exited(output) = output else {
                return Err(Failure::Lost(format!("`{program}` did not answer in time")));
            };
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !output.status.success() {
                let text = crate::api::git_ops::scrub_command_text(stderr.trim(), &env);
                let text = format!("`{program}` answered: {text}");
                return Err(if refused(&stderr) {
                    Failure::Refused(text)
                } else {
                    Failure::Lost(text)
                });
            }
            serde_json::from_slice(&output.stdout)
                .map_err(|_| Failure::Lost(format!("`{program}` gave an unreadable answer")))
        })
        .await
        .unwrap_or_else(|error| Err(Failure::Lost(error.to_string())))
    }
}

/// The tracker itself said no: nothing was written.
fn refused(text: &str) -> bool {
    let text = text.to_lowercase();
    (text.contains("http 4") && !text.contains("http 408"))
        || ["auth login", "not logged", "unauthorized", "no git remote"]
            .iter()
            .any(|word| text.contains(word))
}

/// The project's API connection, through the broker every agent call takes:
/// same visibility, same access rules, same log.
struct ApiConnection {
    state: AppState,
    caller: Option<ApiCaller>,
    project: String,
    plugin: &'static str,
    config: String,
}

#[async_trait::async_trait]
impl Transport for ApiConnection {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Failure> {
        let mut request: AgentApiCallRequest = serde_json::from_value(json!({
            "project_id": self.project, "api_plugin_slug": self.plugin,
            "api_config_id": self.config, "endpoint_path": path, "method": method, "body": body,
        }))
        .map_err(|error| Failure::Refused(error.to_string()))?;
        request.caller = self.caller.clone();
        let Json(response) =
            crate::api::agent_api::agent_api_call(State(self.state.clone()), None, Json(request))
                .await;
        let Some(answer) = response.data else {
            // The broker refused before sending anything.
            return Err(Failure::Refused(response.error.unwrap_or_default()));
        };
        if answer.success {
            return Ok(answer.data.unwrap_or(Value::Null));
        }
        let text = answer.error.unwrap_or(answer.summary);
        Err(if refused(&text) {
            Failure::Refused(text)
        } else {
            Failure::Lost(text)
        })
    }
}

/// The account Kronn acts with in the tracker.
#[derive(Debug, Clone, PartialEq)]
struct Account {
    id: Value,
    name: String,
}

/// One tracker, whatever its kind: the only place that knows their shapes.
struct Desk<'a> {
    tracker: &'a Tracker,
    api: &'a dyn Transport,
}

impl Desk<'_> {
    fn kind(&self) -> &'static str {
        kind_name(self.tracker.kind)
    }

    /// The path of the project's tickets.
    fn issues(&self) -> Result<String, Failure> {
        let key = self.tracker.project_key.as_deref();
        if let Some(key) = key {
            plain(key)?;
        }
        Ok(match self.tracker.kind {
            TrackerKind::Github => format!("repos/{}/issues", key.unwrap_or("{owner}/{repo}")),
            TrackerKind::Gitlab => format!(
                "projects/{}/issues",
                key.map(|key| key.replace('/', "%2F"))
                    .unwrap_or_else(|| ":id".into())
            ),
            TrackerKind::Jira => "/rest/api/3/issue".into(),
            TrackerKind::Linear => return Err(no_connection(self.tracker.kind)),
        })
    }

    async fn account(&self) -> Result<Account, Failure> {
        let (path, id, name) = match self.tracker.kind {
            TrackerKind::Github => ("user", "login", "login"),
            TrackerKind::Gitlab => ("user", "id", "username"),
            TrackerKind::Jira => ("/rest/api/3/myself", "accountId", "displayName"),
            TrackerKind::Linear => return Err(no_connection(self.tracker.kind)),
        };
        let me = self.api.call("GET", path, None).await?;
        match (&me[id], me[name].as_str()) {
            (Value::Null, _) | (_, None) => Err(Failure::Refused(
                "the tracker did not name the account".into(),
            )),
            (id, Some(name)) => Ok(Account {
                id: id.clone(),
                name: name.into(),
            }),
        }
    }

    async fn create(
        &self,
        title: &str,
        text: &str,
        marker: &str,
    ) -> Result<(String, String), Failure> {
        let path = self.issues()?;
        let made = match self.tracker.kind {
            TrackerKind::Jira => {
                let Some(project) = self.tracker.project_key.as_deref() else {
                    return Err(Failure::Refused(
                        "the project profile's [tracker] must set `project_key` for Jira".into(),
                    ));
                };
                let paragraphs: Vec<Value> = text
                    .split("\n\n")
                    .filter(|part| !part.trim().is_empty())
                    .map(|part| json!({"type": "paragraph", "content": [{"type": "text", "text": part}]}))
                    .collect();
                let fields = json!({
                    "project": {"key": project}, "issuetype": {"name": "Task"},
                    "summary": title, "labels": [marker],
                    "description": {"type": "doc", "version": 1, "content": paragraphs},
                });
                self.api
                    .call("POST", &path, Some(json!({"fields": fields})))
                    .await?
            }
            TrackerKind::Gitlab => {
                let body = json!({"title": title, "description": marked(text, marker)});
                self.api.call("POST", &path, Some(body)).await?
            }
            _ => {
                let body = json!({"title": title, "body": marked(text, marker)});
                self.api.call("POST", &path, Some(body)).await?
            }
        };
        self.read_ticket(&made)
            .ok_or_else(|| Failure::Lost("the tracker did not name the new ticket".into()))
    }

    /// The ticket that carries `marker`, read from the latest ones: a search
    /// index is late just after a creation.
    async fn find(&self, marker: &str) -> Result<Option<(String, String)>, Failure> {
        let path = self.issues()?;
        let found = match self.tracker.kind {
            TrackerKind::Jira => {
                let path = format!(
                    "/rest/api/3/search/jql?fields=summary&jql=labels%20%3D%20%22{marker}%22"
                );
                self.api.call("GET", &path, None).await?["issues"].take()
            }
            TrackerKind::Gitlab => {
                self.api
                    .call(
                        "GET",
                        &format!("{path}?order_by=created_at&per_page=100"),
                        None,
                    )
                    .await?
            }
            _ => {
                self.api
                    .call(
                        "GET",
                        &format!("{path}?state=all&sort=created&per_page=100"),
                        None,
                    )
                    .await?
            }
        };
        let text = ["body", "description"];
        Ok(found.as_array().into_iter().flatten().find_map(|ticket| {
            let ours = self.tracker.kind == TrackerKind::Jira
                || text
                    .iter()
                    .any(|field| ticket[*field].as_str().is_some_and(|t| t.contains(marker)));
            ours.then(|| self.read_ticket(ticket)).flatten()
        }))
    }

    fn read_ticket(&self, ticket: &Value) -> Option<(String, String)> {
        match self.tracker.kind {
            TrackerKind::Github => Some((
                format!("#{}", ticket["number"].as_u64()?),
                ticket["html_url"].as_str()?.into(),
            )),
            TrackerKind::Gitlab => Some((
                format!("#{}", ticket["iid"].as_u64()?),
                ticket["web_url"].as_str()?.into(),
            )),
            TrackerKind::Jira => {
                let key = ticket["key"].as_str()?;
                let site = ticket["self"].as_str()?.split("/rest/").next()?;
                Some((key.into(), format!("{site}/browse/{key}")))
            }
            TrackerKind::Linear => None,
        }
    }

    /// The path of one ticket.
    fn ticket(&self, key: &str) -> Result<String, Failure> {
        let key = key.trim_start_matches('#');
        plain(key)?;
        Ok(format!("{}/{key}", self.issues()?))
    }

    /// Who has the ticket, once it is the very one the task is linked to: the
    /// profile may name another project since, where the same key exists.
    async fn owners(&self, linked: &PlanningTicket) -> Result<Vec<Account>, Failure> {
        let key = linked.key.as_deref().unwrap_or_default();
        let mut path = self.ticket(key)?;
        if self.tracker.kind == TrackerKind::Jira {
            path.push_str("?fields=assignee");
        }
        let mut ticket = self.api.call("GET", &path, None).await?;
        let address = self.read_ticket(&ticket).map(|(_, url)| url);
        if self.kind() != linked.kind || address != linked.url {
            return Err(Failure::Refused(
                "the project's tracker is not the one this ticket was created in".into(),
            ));
        }
        let (list, id, name) = match self.tracker.kind {
            TrackerKind::Github => (ticket["assignees"].take(), "login", "login"),
            TrackerKind::Gitlab => (ticket["assignees"].take(), "id", "username"),
            _ => (
                match ticket["fields"]["assignee"].take() {
                    Value::Null => json!([]),
                    one => json!([one]),
                },
                "accountId",
                "displayName",
            ),
        };
        let Some(list) = list.as_array() else {
            return Err(Failure::Lost(
                "the tracker did not say who has the ticket".into(),
            ));
        };
        Ok(list
            .iter()
            .map(|owner| Account {
                id: owner[id].clone(),
                name: owner[name].as_str().unwrap_or("someone").into(),
            })
            .collect())
    }

    /// Add this account to a free ticket without taking it from a person who
    /// arrived since the reading; that person's name when there is one.
    async fn assign(
        &self,
        linked: &PlanningTicket,
        me: &Account,
    ) -> Result<Option<String>, Failure> {
        let ticket = self.ticket(linked.key.as_deref().unwrap_or_default())?;
        match self.tracker.kind {
            TrackerKind::Github => {
                let body = json!({"assignees": [me.id]});
                let path = format!("{ticket}/assignees");
                self.api.call("POST", &path, Some(body)).await?;
                Ok(None)
            }
            TrackerKind::Gitlab => {
                self.append_on_gitlab(linked, me).await?;
                Ok(None)
            }
            _ => self.assign_on_jira(&ticket, me).await,
        }
    }

    /// GitLab's REST call replaces the assignees; only this one adds.
    async fn append_on_gitlab(&self, linked: &PlanningTicket, me: &Account) -> Result<(), Failure> {
        let url = linked.url.as_deref().unwrap_or_default();
        let project = url
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'))
            .and_then(|(_, path)| path.split_once("/-/"))
            .map(|(project, _)| project)
            .ok_or_else(|| Failure::Refused("the ticket's address names no project".into()))?;
        let key = linked.key.as_deref().unwrap_or_default();
        let answer = self
            .api
            .call(
                "POST",
                "graphql",
                Some(json!({
                    "query": "mutation($project: ID!, $issue: String!, $users: [String!]!) { \
                              issueSetAssignees(input: {projectPath: $project, iid: $issue, \
                              assigneeUsernames: $users, operationMode: APPEND}) { errors } }",
                    "variables": {
                        "project": project, "issue": key.trim_start_matches('#'), "users": [me.name],
                    },
                })),
            )
            .await?;
        let refusals = [
            &answer["errors"],
            &answer["data"]["issueSetAssignees"]["errors"],
        ];
        if answer["data"]["issueSetAssignees"].is_null()
            || refusals
                .iter()
                .any(|list| list.as_array().is_some_and(|list| !list.is_empty()))
        {
            return Err(Failure::Refused(format!(
                "GitLab refused the assignment: {}",
                json!(refusals)
            )));
        }
        Ok(())
    }

    /// Jira only replaces the assignee. A person replaced between the reading
    /// and the writing gets the ticket back, only while the newest change is
    /// this one; anything less certain is left as it is, for a person to check.
    async fn assign_on_jira(&self, ticket: &str, me: &Account) -> Result<Option<String>, Failure> {
        let path = format!("{ticket}/assignee");
        let to = |id: &Value| Some(json!({"accountId": id}));
        let other = |now: &Value| {
            let taken = !now.is_null() && now["accountId"] != me.id;
            taken.then(|| now["displayName"].as_str().unwrap_or("someone").to_string())
        };
        let (now, earlier) = self.jira_assignment(ticket).await?;
        if let Some(name) = other(&now) {
            return Ok(Some(name));
        }
        self.api.call("PUT", &path, to(&me.id)).await?;
        let (now, newest) = self.jira_assignment(ticket).await?;
        if let Some(name) = other(&now) {
            return Ok(Some(name));
        }
        let mark = earlier.map_or(0, |(id, _)| id);
        let change = newest
            .filter(|(id, change)| *id > mark && change["to"] == me.id && !now.is_null())
            .map(|(_, change)| change)
            .ok_or_else(|| {
                Failure::Refused("Jira's history does not show this assignment".into())
            })?;
        let before = &change["from"];
        if before.is_null() || *before == me.id {
            return Ok(None);
        }
        self.api.call("PUT", &path, to(before)).await?;
        let (now, _) = self.jira_assignment(ticket).await?;
        other(&now).map(Some).ok_or_else(|| {
            let name = change["fromString"].as_str().unwrap_or("someone");
            Failure::Refused(format!(
                "{name} took the ticket first and Jira does not show it given back"
            ))
        })
    }

    /// Who has the ticket now, and the newest change of assignee with its number.
    async fn jira_assignment(
        &self,
        ticket: &str,
    ) -> Result<(Value, Option<(u64, Value)>), Failure> {
        let path = format!("{ticket}?fields=assignee&expand=changelog");
        let mut answer = self.api.call("GET", &path, None).await?;
        // An absent part is unknown, not empty: nothing may be decided on it.
        let (Some(histories), Some(_)) = (
            answer["changelog"]["histories"].as_array(),
            answer["fields"].get("assignee"),
        ) else {
            return Err(Failure::Refused(
                "Jira did not show the ticket's assignee and its history".into(),
            ));
        };
        let newest = histories
            .iter()
            .filter_map(|entry| {
                let id = entry["id"].as_str()?.parse::<u64>().ok()?;
                let items = entry["items"].as_array()?;
                let change = items.iter().rfind(|item| item["field"] == "assignee")?;
                Some((id, change.clone()))
            })
            .max_by_key(|(id, _)| *id);
        Ok((answer["fields"]["assignee"].take(), newest))
    }
}

/// A name that goes into a path: a profile or a tracker wrote it, and it must
/// not lead the call elsewhere.
fn plain(name: &str) -> Result<(), Failure> {
    let part = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    if name.split('/').all(part) {
        return Ok(());
    }
    Err(Failure::Refused(format!(
        "`{name}` is not a project or ticket name Kronn can use"
    )))
}

fn marked(text: &str, marker: &str) -> String {
    format!("{text}\n\n<!-- {marker} -->")
}

fn kind_name(kind: TrackerKind) -> &'static str {
    match kind {
        TrackerKind::Github => "github",
        TrackerKind::Gitlab => "gitlab",
        TrackerKind::Jira => "jira",
        TrackerKind::Linear => "linear",
    }
}

fn no_connection(kind: TrackerKind) -> Failure {
    Failure::Refused(format!(
        "Kronn has no API connection to {} for this project",
        kind_name(kind)
    ))
}

/// Create the ticket, or finish a creation whose answer was lost.
async fn open_ticket(
    state: &AppState,
    task: &PlanningTaskDetail,
    desk: &Desk<'_>,
    actor: &PlanningActor,
) -> anyhow::Result<PlanningTicket> {
    let row = |state: &str, error: Option<String>| PlanningTicket {
        kind: desk.kind().into(),
        state: state.into(),
        key: None,
        url: None,
        error,
    };
    // Access is checked before anything is recorded or sent.
    if let Err(failure) = desk.account().await {
        return Ok(row("failed", Some(failure.text())));
    }
    let (id, kind) = (task.summary.id.clone(), desk.kind());
    let claim = state
        .db
        .with_conn(move |conn| crate::db::planning::claim_ticket(conn, &id, kind))
        .await?;
    let settled = match claim {
        TicketClaim::Linked(ticket) => return Ok(ticket),
        TicketClaim::Busy => return Ok(row("pending", None)),
        TicketClaim::Create { marker } => {
            let text = ticket_text(task);
            match desk.create(&task.summary.title, &text, &marker).await {
                Ok((key, url)) => linked(desk.kind(), key, url),
                Err(Failure::Refused(text)) => row("failed", Some(text)),
                Err(Failure::Lost(text)) => row("uncertain", Some(text)),
            }
        }
        TicketClaim::Find { marker } => match desk.find(&marker).await {
            Ok(Some((key, url))) => linked(desk.kind(), key, url),
            Ok(None) => row(
                "uncertain",
                Some(
                    "no ticket of this task was found yet; Kronn creates no second one. \
                     Look in the tracker, then call again or link the ticket to the task"
                        .into(),
                ),
            ),
            Err(failure) => row("uncertain", Some(failure.text())),
        },
    };
    let (id, saved, actor) = (task.summary.id.clone(), settled.clone(), actor.clone());
    state
        .db
        .with_conn(move |conn| crate::db::planning::settle_ticket(conn, &id, &saved, &actor))
        .await?;
    Ok(settled)
}

fn linked(kind: &str, key: String, url: String) -> PlanningTicket {
    PlanningTicket {
        kind: kind.into(),
        state: "linked".into(),
        key: Some(key),
        url: Some(url),
        error: None,
    }
}

fn ticket_text(task: &PlanningTaskDetail) -> String {
    let mut text = task.description.trim().to_string();
    if !task.definition_of_done.is_empty() {
        text.push_str("\n\n## Definition of done\n\n");
        for item in &task.definition_of_done {
            let mark = if item.completed { "x" } else { " " };
            text.push_str(&format!("- [{mark}] {}\n", item.sentence));
        }
    }
    format!("{}\n\nKronn: {}", text.trim(), task.summary.reference)
        .trim()
        .into()
}

/// What the tracker says once Kronn's own part is done.
#[derive(Debug, PartialEq)]
enum Outside {
    /// Assigned to Kronn's account there.
    Assigned,
    /// Another person has it: the caller must not start.
    TakenBy(String),
    /// Not reached, or it refused: Kronn's part stays and is said unconfirmed.
    Unconfirmed(String),
}

async fn take_outside(desk: &Desk<'_>, linked: &PlanningTicket) -> Outside {
    let others = |owners: &[Account], me: &Account| {
        let names: Vec<_> = owners
            .iter()
            .filter(|owner| owner.id != me.id)
            .map(|owner| owner.name.clone())
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    };
    let attempt = async {
        let me = desk.account().await?;
        let owners = desk.owners(linked).await?;
        if let Some(names) = others(&owners, &me) {
            return Ok(Outside::TakenBy(names));
        }
        if owners.is_empty() {
            if let Some(name) = desk.assign(linked, &me).await? {
                return Ok(Outside::TakenBy(name));
            }
            // Reading then writing is not one step there: read again.
            let owners = desk.owners(linked).await?;
            if let Some(names) = others(&owners, &me) {
                return Ok(Outside::TakenBy(names));
            }
            if owners.is_empty() {
                return Err(Failure::Refused(
                    "the tracker accepted the assignment but shows nobody on the ticket".into(),
                ));
            }
        }
        Ok::<_, Failure>(Outside::Assigned)
    };
    attempt
        .await
        .unwrap_or_else(|failure| Outside::Unconfirmed(failure.text()))
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TicketRequest {
    #[serde(default)]
    pub assignee: Option<PlanningAssigneeInput>,
    #[serde(default)]
    pub actor: PlanningActor,
}

/// Who writes in the tracker, and how far its launch lets it.
#[derive(Clone)]
pub struct Writer {
    /// `None`: not launched by Kronn (the user, or a CLI of theirs).
    pub launch: Option<Launch>,
}

#[derive(Clone)]
pub struct Launch {
    pub caller: ApiCaller,
    /// The only project whose connections it may use below Full access.
    pub project: Option<String>,
    pub full: bool,
}

impl Writer {
    fn of(bridge: Option<axum::Extension<BridgeCaller>>) -> Self {
        Self {
            launch: bridge.map(|axum::Extension(bridge)| Launch {
                caller: bridge.api_caller(),
                full: bridge.full_access,
                project: bridge.project,
            }),
        }
    }
}

/// The tracker of a task's project, with the way to reach it.
struct Reach {
    tracker: Tracker,
    api: Box<dyn Transport>,
}

/// `Ok(None)`: the project declares no tracker. `Err`: it does, and cannot be used.
async fn reach(
    state: &AppState,
    task: &PlanningTaskDetail,
    writer: Writer,
) -> Result<Option<Reach>, String> {
    let [project] = task.summary.project_ids.as_slice() else {
        return match task.summary.project_ids.len() {
            0 => Ok(None),
            _ => Err("the task has several projects: a ticket needs one".into()),
        };
    };
    let id = project.clone();
    let found = state
        .db
        .with_read_conn(move |conn| {
            Ok((
                crate::db::projects::get_project(conn, &id)?,
                crate::db::mcps::configs_for_project(conn, &id)?,
            ))
        })
        .await
        .map_err(|error| error.to_string())?;
    let Some(record) = found.0 else {
        return Err("the task's project no longer exists".into());
    };
    let repo = crate::core::scanner::resolve_host_path(&record.path);
    let folder = repo.clone();
    let tracker = tokio::task::spawn_blocking(move || {
        crate::core::project_profile::declared_tracker(&folder)
    })
    .await
    .map_err(|error| error.to_string())??;
    let Some(tracker) = tracker else {
        return Ok(None);
    };
    if let Some(launch) = &writer.launch {
        if !launch.full && launch.project.as_ref() != Some(project) {
            return Err("this agent may use only its own project's connections".into());
        }
    }
    let program = match tracker.kind {
        TrackerKind::Github => "gh",
        TrackerKind::Gitlab => "glab",
        TrackerKind::Jira => {
            let plugin = "mcp-atlassian";
            let config = found
                .1
                .into_iter()
                .find(|config| config.server_id == plugin)
                .ok_or_else(|| no_connection(tracker.kind).text())?;
            return Ok(Some(Reach {
                tracker,
                api: Box::new(ApiConnection {
                    state: state.clone(),
                    caller: writer.launch.map(|launch| launch.caller),
                    project: project.clone(),
                    plugin,
                    config: config.id,
                }),
            }));
        }
        TrackerKind::Linear => return Err(no_connection(tracker.kind).text()),
    };
    // The CLI is the user's own sign-in: no access rule covers it, so an agent
    // Kronn launched needs the level that already lets it run that CLI.
    if writer.launch.is_some_and(|launch| !launch.full) {
        return Err(format!(
            "writing with `{program}` needs Full access for this agent; ask the user to open it in the discussion"
        ));
    }
    Ok(Some(Reach {
        api: Box::new(ForgeCli {
            program,
            env: crate::core::github_connection::env_for_launch(Some(project)).await,
            repo,
        }),
        tracker,
    }))
}

fn refuse<T: serde::Serialize>(error: anyhow::Error) -> ApiResponse<T> {
    let code = if error.downcast_ref::<NotFree>().is_some() {
        ApiErrorCode::Conflict
    } else if error.to_string().contains("not found") {
        ApiErrorCode::NotFound
    } else {
        ApiErrorCode::Validation
    };
    ApiResponse::err_coded(code, error.to_string())
}

async fn read(state: &AppState, id: String) -> anyhow::Result<PlanningTaskDetail> {
    state
        .db
        .with_read_conn(move |conn| {
            let id = crate::db::task_reference::lookup_task_id(conn, &id)?;
            match id {
                Some(id) => crate::db::planning::get_task(conn, &id),
                None => Ok(None),
            }
        })
        .await?
        .ok_or_else(|| anyhow::anyhow!("Planning task not found"))
}

/// Create the task's ticket in its project's tracker. Calling again after a
/// lost answer finds that ticket instead of creating another.
pub async fn ticket_for(
    state: &AppState,
    id: String,
    request: TicketRequest,
    writer: Writer,
) -> ApiResponse<PlanningTaskDetail> {
    let task = match read(state, id).await {
        Ok(task) => task,
        Err(error) => return refuse(error),
    };
    let reach = match reach(state, &task, writer).await {
        Ok(Some(reach)) => reach,
        Ok(None) => {
            return ApiResponse::err_coded(
                ApiErrorCode::Validation,
                "this task's project declares no tracker: add a [tracker] table to its kronn/project.toml",
            )
        }
        Err(reason) => return ApiResponse::err_coded(ApiErrorCode::Validation, reason),
    };
    let desk = Desk {
        tracker: &reach.tracker,
        api: reach.api.as_ref(),
    };
    let ticket = match open_ticket(state, &task, &desk, &request.actor).await {
        Ok(ticket) => ticket,
        Err(error) => return refuse(error),
    };
    match read(state, task.summary.id.clone()).await {
        Ok(mut task) => {
            // A failure before anything was recorded is said too.
            task.ticket = Some(ticket);
            ApiResponse::ok(task)
        }
        Err(error) => refuse(error),
    }
}

/// Take a free task and start it, in Kronn then in its tracker.
pub async fn take(
    state: &AppState,
    id: String,
    request: TicketRequest,
    writer: Writer,
) -> ApiResponse<PlanningTaskDetail> {
    let (assignee, actor) = (request.assignee, request.actor.clone());
    let taken = match state
        .db
        .with_conn(move |conn| crate::db::planning::take_task(conn, &id, assignee, &actor))
        .await
    {
        Ok(taken) => taken,
        Err(error) => return refuse(error),
    };
    let mut task = taken.task.clone();
    let Some(linked) = task.ticket.clone().filter(|ticket| ticket.key.is_some()) else {
        return ApiResponse::ok(task);
    };
    let outside = match reach(state, &task, writer).await {
        Ok(Some(reach)) => {
            let desk = Desk {
                tracker: &reach.tracker,
                api: reach.api.as_ref(),
            };
            take_outside(&desk, &linked).await
        }
        Ok(None) => Outside::Unconfirmed("the project no longer declares a tracker".into()),
        Err(reason) => Outside::Unconfirmed(reason),
    };
    match outside {
        Outside::Assigned | Outside::Unconfirmed(_) => {
            let error = match outside {
                Outside::Unconfirmed(reason) => Some(format!(
                    "taken in Kronn only, not confirmed there: {reason}"
                )),
                _ => None,
            };
            if let Some(ticket) = task.ticket.as_mut() {
                ticket.error = error.clone();
            }
            let id = task.summary.id.clone();
            let noted = state
                .db
                .with_conn(move |conn| {
                    crate::db::planning::note_ticket(conn, &id, error.as_deref())
                })
                .await;
            match noted {
                Ok(()) => ApiResponse::ok(task),
                Err(error) => refuse(error),
            }
        }
        Outside::TakenBy(names) => {
            let already = taken.already;
            let key = linked.key.unwrap_or_default();
            let undone = state
                .db
                .with_conn(move |conn| crate::db::planning::undo_take(conn, &taken, &request.actor))
                .await
                .unwrap_or(false);
            let kept = if undone || already {
                ""
            } else {
                "; the task changed meanwhile, so Kronn left it as it is"
            };
            ApiResponse::err_coded(
                ApiErrorCode::Conflict,
                format!("{key} is already taken by {names} in the tracker{kept}"),
            )
        }
    }
}

pub async fn create_ticket(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<BridgeCaller>>,
    Path(id): Path<String>,
    Json(request): Json<TicketRequest>,
) -> Json<ApiResponse<PlanningTaskDetail>> {
    Json(ticket_for(&state, id, request, Writer::of(bridge)).await)
}

pub async fn take_task(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<BridgeCaller>>,
    Path(id): Path<String>,
    Json(request): Json<TicketRequest>,
) -> Json<ApiResponse<PlanningTaskDetail>> {
    Json(take(&state, id, request, Writer::of(bridge)).await)
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "planning_tickets_tests.rs"]
mod tests;
