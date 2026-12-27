//! KT-2569 — the CI result of a pull request, posted in the rooms that link it.
//!
//! One loop owned by the backend asks GitHub about the open pull requests a
//! room's plan links on its project's repository, so no agent has to. A room is
//! told of a verdict once: checks in progress say nothing, and a verdict that is
//! not certain (GitHub unreachable, a list cut short) is not one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use anyhow::{bail, Context};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::core::github_connection as github;
use crate::core::room_lang::RoomLang;
use crate::models::{PullRequestCiState as CiState, WsMessage};
use crate::AppState;

pub mod follow;
mod review_rules;
mod reviews;

/// Pull requests asked about in one pass, the least recently checked first.
const MAX_PULLS_PER_PASS: usize = 30;
/// Pages of 100 entries of one list read before giving up on a verdict.
const MAX_PAGES: usize = 10;
/// How long the checks must have been over before they count as all green: a job
/// that waits for another is only listed once that one has ended.
const QUIET_SECS: i64 = 60;
/// A closed pull request is looked at again after this long, in case it reopens.
const CLOSED_RECHECK_HOURS: i64 = 6;
const MAX_QUOTED_CHARS: usize = 160;

/// A check that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Failure {
    /// The check run's id, which is also its Actions job's; `None` for a status.
    id: Option<u64>,
    name: String,
    url: Option<String>,
    others: usize,
    cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Verdict {
    /// `None`: in progress, or no check at all.
    state: Option<CiState>,
    /// Checks that passed.
    checks: i64,
    failure: Option<Failure>,
}

impl Verdict {
    fn none() -> Self {
        Self {
            state: None,
            checks: 0,
            failure: None,
        }
    }
}

#[derive(Debug, Clone)]
struct Observation {
    head: String,
    base: String,
    open: bool,
    /// Nothing but a human's merge is missing.
    mergeable: bool,
    verdict: Verdict,
}

/// What a check says, whatever kind of check it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Pending,
    Passed,
    Skipped,
    Cancelled,
    Failed,
}

fn outcome(status: Option<&str>, conclusion: Option<&str>) -> Outcome {
    match (status, conclusion) {
        (Some("completed"), Some("success")) => Outcome::Passed,
        (Some("completed"), Some("skipped" | "neutral")) => Outcome::Skipped,
        // GitHub gave up waiting for it: it never ended.
        (Some("completed"), Some("stale")) => Outcome::Pending,
        (Some("completed"), Some("cancelled")) => Outcome::Cancelled,
        (Some("completed"), Some(_)) => Outcome::Failed,
        _ => Outcome::Pending,
    }
}

struct Check<'a> {
    run: &'a Value,
    outcome: Outcome,
    /// Its workflow run was replaced by a newer one of the same workflow.
    replaced: bool,
}

/// What GitHub holds about a commit, each list complete.
#[derive(Debug, Clone, Default)]
struct Reported {
    /// Every attempt of every check, not only the latest of each suite.
    checks: Vec<Value>,
    workflow_runs: Vec<Value>,
    /// The latest status of each context, and the state GitHub combines them to.
    statuses: Vec<Value>,
    combined: Option<String>,
}

/// The verdict of a commit's checks.
#[cfg(all(test, feature = "full-tests"))]
fn read_checks(reported: &Reported, now: DateTime<Utc>) -> Verdict {
    checks_and_jobs(reported, now).0
}

fn checks_and_jobs(reported: &Reported, now: DateTime<Utc>) -> (Verdict, Vec<Failure>) {
    // The newest run of each workflow and event, and what each suite belongs to.
    let mut newest: HashMap<(u64, &str), &Value> = HashMap::new();
    let mut suites: HashMap<u64, (u64, &str)> = HashMap::new();
    for run in &reported.workflow_runs {
        let key = (
            run["workflow_id"].as_u64().unwrap_or_default(),
            run["event"].as_str().unwrap_or_default(),
        );
        if let Some(suite) = run["check_suite_id"].as_u64() {
            suites.insert(suite, key);
        }
        let kept = newest.entry(key).or_insert(run);
        if run["id"].as_u64() > kept["id"].as_u64() {
            *kept = run;
        }
    }

    // A check run again under the same name replaces the earlier one. One that
    // was skipped replaces nothing: it did not run the check again.
    let mut latest: BTreeMap<(String, String), Check> = BTreeMap::new();
    for run in &reported.checks {
        let suite = run["check_suite"]["id"].as_u64().unwrap_or_default();
        let workflow = suites.get(&suite);
        let owner = match workflow {
            Some((id, event)) => format!("workflow:{id}:{event}"),
            None => format!("suite:{suite}"),
        };
        let name = run["name"].as_str().unwrap_or_default().to_string();
        let check = Check {
            run,
            outcome: outcome(run["status"].as_str(), run["conclusion"].as_str()),
            replaced: workflow
                .and_then(|key| newest.get(key))
                .is_some_and(|run| run["check_suite_id"].as_u64() != Some(suite)),
        };
        match latest.entry((owner, name)) {
            std::collections::btree_map::Entry::Vacant(free) => {
                free.insert(check);
            }
            std::collections::btree_map::Entry::Occupied(mut kept) => {
                let earlier = kept.get();
                let newer = run["id"].as_u64() > earlier.run["id"].as_u64();
                let ran = check.outcome != Outcome::Skipped;
                let earlier_ran = earlier.outcome != Outcome::Skipped;
                if (newer && (ran || !earlier_ran)) || (!newer && ran && !earlier_ran) {
                    kept.insert(check);
                }
            }
        }
    }

    let (mut passed, mut pending, mut last_end) = (0, false, None::<DateTime<Utc>>);
    let mut ended_at = |at: Option<&str>| {
        if let Some(at) = at.and_then(|at| DateTime::parse_from_rfc3339(at).ok()) {
            last_end = last_end.max(Some(at.with_timezone(&Utc)));
        }
    };
    // A gate reports a non-success when a required job was cancelled.
    // Keep that aggregate behind the job that explains the cancellation.
    let cancelled_suites: HashSet<_> = latest
        .values()
        .filter(|check| check.outcome == Outcome::Cancelled && !check.replaced)
        .filter_map(|check| check.run["check_suite"]["id"].as_u64())
        .collect();
    let mut aggregate_gates = HashSet::new();
    let mut failed: Vec<(Option<&str>, Failure)> = Vec::new();
    let failure = |id, name: &str, url: Option<&str>, cancelled| Failure {
        id,
        name: name.to_string(),
        url: url.map(str::to_string),
        others: 0,
        cancelled,
    };
    for ((_, name), check) in &latest {
        let ended = check.run["completed_at"].as_str();
        ended_at(ended);
        if matches!(name.as_str(), "ci-quality-gates" | "ci-build-gates")
            && check.run["check_suite"]["id"]
                .as_u64()
                .is_some_and(|id| cancelled_suites.contains(&id))
        {
            aggregate_gates.extend(check.run["id"].as_u64());
        }
        match check.outcome {
            Outcome::Pending => pending = true,
            Outcome::Passed => passed += 1,
            Outcome::Skipped => {}
            // What a newer push or label cancelled on purpose.
            Outcome::Cancelled if check.replaced => {}
            Outcome::Cancelled | Outcome::Failed => failed.push((
                ended,
                failure(
                    check.run["id"].as_u64(),
                    name,
                    check.run["html_url"].as_str(),
                    check.outcome == Outcome::Cancelled,
                ),
            )),
        }
    }
    // An earlier run may have been started again: any run counts as in progress.
    for run in &reported.workflow_runs {
        ended_at(run["updated_at"].as_str());
        pending |= outcome(run["status"].as_str(), run["conclusion"].as_str()) == Outcome::Pending;
    }
    let mut approval = false;
    for run in newest.values() {
        match outcome(run["status"].as_str(), run["conclusion"].as_str()) {
            Outcome::Failed if run["conclusion"] == "action_required" => approval = true,
            // A workflow stopped before any job started has no check of its own.
            Outcome::Failed | Outcome::Cancelled if failed.is_empty() => failed.push((
                run["updated_at"].as_str(),
                failure(
                    None,
                    run["name"].as_str().unwrap_or("workflow"),
                    run["html_url"].as_str(),
                    run["conclusion"] == "cancelled",
                ),
            )),
            _ => {}
        }
    }
    for status in &reported.statuses {
        let ended = status["updated_at"].as_str();
        ended_at(ended);
        match status["state"].as_str() {
            Some("success") => passed += 1,
            Some("pending") => pending = true,
            _ => failed.push((
                ended,
                failure(
                    None,
                    status["context"].as_str().unwrap_or("status"),
                    status["target_url"].as_str(),
                    false,
                ),
            )),
        }
    }

    // GitHub combines no status at all to « pending ».
    pending |= !reported.statuses.is_empty() && reported.combined.as_deref() != Some("success");

    let others = failed.len().saturating_sub(1);
    let jobs = failed.iter().map(|(_, f)| f.clone()).collect();
    let first = failed
        .into_iter()
        .min_by_key(|(end, failure)| {
            (
                failure.id.is_some_and(|id| aggregate_gates.contains(&id)),
                failure.cancelled,
                end.unwrap_or("~"),
            )
        })
        .map(|(_, failure)| Failure { others, ..failure });
    let settled = last_end.is_some_and(|end| (now - end).num_seconds() >= QUIET_SECS);
    let state = if first.is_some() {
        Some(CiState::Red)
    } else if approval {
        Some(CiState::Approval)
    } else if !pending && passed > 0 && settled {
        Some(CiState::Green)
    } else {
        None
    };
    (
        Verdict {
            state,
            checks: passed,
            failure: first,
        },
        jobs,
    )
}

// ─── GitHub ─────────────────────────────────────────────────────────────────

struct Client<'a> {
    http: reqwest::Client,
    api_base: &'a str,
    token: &'a str,
}

impl Client<'_> {
    /// `None` when GitHub says the token may not read it, or that it is not
    /// there; an error for anything that may pass.
    async fn get(&self, path: &str) -> anyhow::Result<Option<Value>> {
        let response =
            github::request(&self.http, &format!("{}/{path}", self.api_base), self.token)
                .send()
                .await?;
        let status = response.status();
        let exhausted = response
            .headers()
            .get("x-ratelimit-remaining")
            .is_some_and(|left| left.as_bytes() == b"0");
        if status.is_success() {
            return Ok(Some(response.json().await?));
        }
        if matches!(status.as_u16(), 403 | 404) && !exhausted {
            return Ok(None);
        }
        bail!("GitHub answered {status}")
    }

    /// Every entry `path` lists under `key`, and the last page's body. An error
    /// when the token may not read it or the list is not whole: neither gives a
    /// verdict.
    async fn list(&self, path: &str, key: &str) -> anyhow::Result<(Vec<Value>, Value)> {
        let mut all = Vec::new();
        // The list may change between two pages: its total then does, or an
        // entry comes twice. The next pass reads it again.
        let (mut total, mut seen) = (None, HashSet::new());
        for page in 1..=MAX_PAGES {
            let mut body = self
                .get(&format!("{path}per_page=100&page={page}"))
                .await?
                .with_context(|| format!("{key} cannot be read"))?;
            let announced = body["total_count"]
                .as_u64()
                .with_context(|| format!("{key} has no total"))?
                as usize;
            let Value::Array(entries) = body[key].take() else {
                bail!("{key} is not a list");
            };
            let distinct = entries
                .iter()
                .all(|entry| entry["id"].as_u64().is_some_and(|id| seen.insert(id)));
            if *total.get_or_insert(announced) != announced || !distinct {
                bail!("{key} changed while it was read");
            }
            let last = entries.is_empty();
            all.extend(entries);
            if all.len() == announced {
                return Ok((all, body));
            }
            if last || all.len() > announced {
                break;
            }
        }
        bail!("{key} is incomplete")
    }

    async fn observe(
        &self,
        slug: &str,
        number: u32,
    ) -> anyhow::Result<(Observation, follow::Snapshot)> {
        let pull = self
            .get(&format!("repos/{slug}/pulls/{number}"))
            .await?
            .context("the pull request cannot be read")?;
        let head = pull["head"]["sha"]
            .as_str()
            .filter(|sha| !sha.is_empty())
            .context("the pull request has no head")?
            .to_string();
        if !head.bytes().all(|c| c.is_ascii_hexdigit()) || head.len() > 64 {
            bail!("invalid head");
        }
        let open = match pull["state"].as_str() {
            Some("open") => true,
            Some("closed") => false,
            _ => bail!("unknown pull state"),
        };
        let mut observation = Observation {
            base: pull["base"]["sha"].as_str().unwrap_or_default().into(),
            open,
            mergeable: pull["draft"] != true && pull["mergeable_state"] == "clean",
            verdict: Verdict::none(),
            head,
        };
        if !open {
            let snapshot = follow::Snapshot::closed(
                &observation,
                pull["merged"] == true || pull["merged_at"].is_string(),
            );
            return Ok((observation, snapshot));
        }
        let head = &observation.head;
        let commit = format!("repos/{slug}/commits/{head}");
        // The statuses are read last: one published meanwhile is then seen.
        let (checks, _) = self
            .list(&format!("{commit}/check-runs?filter=all&"), "check_runs")
            .await?;
        let runs = format!("repos/{slug}/actions/runs?head_sha={head}&");
        let (workflow_runs, _) = self.list(&runs, "workflow_runs").await?;
        let (statuses, body) = self.list(&format!("{commit}/status?"), "statuses").await?;
        let reported = Reported {
            checks,
            workflow_runs,
            statuses,
            combined: body["state"].as_str().map(str::to_string),
        };
        let (verdict, jobs) = checks_and_jobs(&reported, Utc::now());
        observation.verdict = verdict;
        let snapshot = follow::Snapshot::github(&observation, jobs, slug);
        Ok((observation, snapshot))
    }

    /// The step a job failed at and the first failure it reported, when GitHub
    /// has them. The job's log is never read.
    async fn failure_detail(&self, slug: &str, id: u64, cancelled: bool) -> Detail {
        let job = self.get(&format!("repos/{slug}/actions/jobs/{id}")).await;
        if cancelled {
            return Detail {
                unassigned: job.ok().flatten().as_ref().is_some_and(no_runner),
                ..Detail::default()
            };
        }
        let job = job.ok().flatten();
        let failed_step = job.as_ref().and_then(|job| {
            job["steps"]
                .as_array()?
                .iter()
                .find(|step| step["conclusion"] == "failure")
                .and_then(|step| step["name"].as_str())
        });
        if failed_step == Some("Block obsolete revision")
            && matches!(
                job.as_ref().and_then(|job| job["name"].as_str()),
                Some("ci-quality-gates" | "ci-build-gates")
            )
        {
            return Detail {
                obsolete: true,
                ..Detail::default()
            };
        }
        let step = failed_step.and_then(quoted);
        let annotations = self
            .get(&format!("repos/{slug}/check-runs/{id}/annotations"))
            .await;
        let first = annotations.ok().flatten().and_then(|all| {
            all.as_array()?
                .iter()
                .filter(|note| note["annotation_level"] == "failure")
                .filter_map(|note| {
                    [&note["title"], &note["message"]]
                        .into_iter()
                        .filter_map(Value::as_str)
                        .find(|text| !text.trim().is_empty())
                })
                .find(|text| !text.starts_with("Process completed with exit code"))
                .and_then(quoted)
        });
        Detail {
            step,
            first,
            ..Detail::default()
        }
    }
}

/// A character that breaks a line, reorders the text around it or is not seen.
fn reorders(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
        | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// A text written outside Kronn, as inline code: one line, short, and nothing in
/// it can close the quote. `None` when nothing is left.
fn quoted(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let kept: String = line
        .chars()
        .filter(|c| !c.is_control() && !reorders(*c) && *c != '`')
        .take(MAX_QUOTED_CHARS)
        .collect();
    let kept = kept.trim();
    (!kept.is_empty()).then(|| format!("`{kept}`"))
}

// ─── Rooms ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Pull {
    project_id: String,
    repository: String,
    number: u32,
}

#[derive(Debug, Clone)]
struct Linked {
    pull: Pull,
    repo: std::path::PathBuf,
    rooms: Vec<String>,
}

/// Every pull request an open task of a room's plan links on the repository of
/// the room's project. A row whose link is gone is dropped: linked again, the
/// pull request starts with a fresh observation.
fn linked_pulls(conn: &Connection) -> anyhow::Result<Vec<Linked>> {
    let links = conn
        .prepare(
            "SELECT DISTINCT d.id, d.project_id, l.url
               FROM planning_task_links l
               JOIN planning_tasks t ON t.id = l.task_id
               JOIN planning_task_discussions p ON p.task_id = t.id
               JOIN discussions d ON d.id = p.discussion_id
              WHERE t.status NOT IN ('done', 'archived') AND d.archived = 0
                AND d.project_id IS NOT NULL
                AND l.url LIKE 'https://github.com/%/pull/%'",
        )?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut slugs: HashMap<String, Vec<String>> = HashMap::new();
    let mut paths = HashMap::new();
    let mut linked: BTreeMap<Pull, Linked> = BTreeMap::new();
    for (room, project_id, url) in links {
        if !slugs.contains_key(&project_id) {
            let of_project = match crate::db::projects::get_project(conn, &project_id)? {
                Some(project) => {
                    let path = crate::core::scanner::resolve_host_path(&project.path);
                    paths.insert(project_id.clone(), path.clone());
                    project
                        .repo_url
                        .into_iter()
                        .chain(github::git_remote_urls(&path))
                        .filter_map(|url| github::github_repo_slug(&url))
                        .map(|slug| slug.to_ascii_lowercase())
                        .collect()
                }
                None => Vec::new(),
            };
            slugs.insert(project_id.clone(), of_project);
        }
        for slug in &slugs[&project_id] {
            let numbers = github::linked_pull_numbers(slug, std::slice::from_ref(&url));
            for number in numbers.into_iter().filter_map(|n| u32::try_from(n).ok()) {
                let pull = Pull {
                    project_id: project_id.clone(),
                    repository: slug.clone(),
                    number,
                };
                let entry = linked.entry(pull.clone()).or_insert_with(|| Linked {
                    pull,
                    repo: paths[&project_id].clone(),
                    rooms: Vec::new(),
                });
                if !entry.rooms.contains(&room) {
                    entry.rooms.push(room.clone());
                }
            }
        }
    }
    let known = conn
        .prepare(
            "SELECT discussion_id, repository, number, COALESCE(d.project_id,'')
                    FROM pull_request_ci c JOIN discussions d ON d.id=c.discussion_id",
        )?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Pull {
                    project_id: row.get(3)?,
                    repository: row.get(1)?,
                    number: row.get(2)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (room, pull) in known {
        if !linked
            .get(&pull)
            .is_some_and(|entry| entry.rooms.contains(&room))
        {
            conn.execute(
                "DELETE FROM pull_request_ci
                  WHERE discussion_id = ?1 AND repository = ?2 AND number = ?3",
                params![room, pull.repository, pull.number],
            )?;
        }
    }
    Ok(linked.into_values().collect())
}

/// When each pull request was last asked about, whether GitHub answered or not:
/// one that cannot be read then lets the others through.
type Attempts = HashMap<Pull, String>;

/// The ones to ask about now: never asked first, then the oldest attempt.
fn due(
    conn: &Connection,
    now: DateTime<Utc>,
    attempts: &mut Attempts,
) -> anyhow::Result<Vec<Linked>> {
    let reopened_after = (now - chrono::Duration::hours(CLOSED_RECHECK_HOURS)).to_rfc3339();
    let mut due = Vec::new();
    let all = linked_pulls(conn)?;
    attempts.retain(|pull, _| all.iter().any(|linked| linked.pull == *pull));
    for linked in all {
        let (rows, checked_at, closed): (i64, Option<String>, Option<bool>) = conn.query_row(
            "SELECT COUNT(*), MIN(c.checked_at), MIN(c.closed) FROM pull_request_ci c
               JOIN discussions d ON d.id=c.discussion_id
              WHERE c.repository = ?1 AND c.number = ?2 AND d.project_id = ?3",
            params![
                linked.pull.repository,
                linked.pull.number,
                linked.pull.project_id
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let new_room = (rows as usize) < linked.rooms.len();
        let asleep = closed == Some(true) && checked_at.as_deref() > Some(&reopened_after);
        if new_room || !asleep {
            let attempted = attempts.get(&linked.pull).cloned();
            due.push((attempted.max(checked_at.filter(|_| !new_room)), linked));
        }
    }
    due.sort_by(|a, b| a.0.cmp(&b.0));
    let due: Vec<Linked> = due
        .into_iter()
        .take(MAX_PULLS_PER_PASS)
        .map(|(_, linked)| linked)
        .collect();
    for linked in &due {
        attempts.insert(linked.pull.clone(), now.to_rfc3339());
    }
    Ok(due)
}

/// Record the initial observation quietly unless the room needs to know
/// about reviews accompanying an already green pull request.
fn record(
    conn: &Connection,
    room: &str,
    pull: &Pull,
    seen: &Observation,
    now: &str,
    reviews: &str,
) -> anyhow::Result<bool> {
    let known = conn
        .query_row(
            "SELECT head_sha, state, cancelled, reviews FROM pull_request_ci
              WHERE discussion_id = ?1 AND repository = ?2 AND number = ?3",
            params![room, pull.repository, pull.number],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let state = seen.verdict.state;
    let cancelled = seen
        .verdict
        .failure
        .as_ref()
        .is_some_and(|failure| failure.cancelled);
    let changed = match (&known, state) {
        (None, _) => {
            conn.execute(
                "INSERT INTO pull_request_ci
                   (discussion_id, repository, number, head_sha, state, closed, changed_at,
                    checked_at, cancelled, reviews)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9)",
                params![
                    room,
                    pull.repository,
                    pull.number,
                    seen.head,
                    state.map(CiState::as_str),
                    !seen.open,
                    now,
                    cancelled,
                    reviews
                ],
            )?;
            return Ok(state == Some(CiState::Green) && !reviews.is_empty());
        }
        (Some(_), None) => false,
        (Some((head, before, was_cancelled, previous)), Some(state)) => {
            *head != seen.head
                || previous != reviews
                || before.as_deref() != Some(state.as_str())
                || *was_cancelled != cancelled
        }
    };
    if changed {
        conn.execute(
            "UPDATE pull_request_ci
                SET head_sha = ?4, state = ?5, closed = 0, changed_at = ?6, checked_at = ?6, cancelled = ?7, reviews = ?8
              WHERE discussion_id = ?1 AND repository = ?2 AND number = ?3",
            params![
                room,
                pull.repository,
                pull.number,
                seen.head,
                state.map(CiState::as_str),
                now,
                cancelled, reviews
            ],
        )?;
    } else {
        conn.execute(
            "UPDATE pull_request_ci SET closed = ?4, checked_at = ?5
              WHERE discussion_id = ?1 AND repository = ?2 AND number = ?3",
            params![room, pull.repository, pull.number, !seen.open, now],
        )?;
    }
    Ok(changed)
}

// A queued job can have a started_at timestamp even when no runner took it.
// Be explicit only when GitHub supplies all three pieces of evidence.
fn no_runner(job: &Value) -> bool {
    job["conclusion"] == "cancelled"
        && job["runner_id"] == 0
        && job["runner_name"] == ""
        && job["steps"].as_array().is_some_and(Vec::is_empty)
}

#[derive(Default)]
struct Detail {
    step: Option<String>,
    first: Option<String>,
    unassigned: bool,
    obsolete: bool,
}

fn notice(
    lang: RoomLang,
    pull: &Pull,
    seen: &Observation,
    detail: &Detail,
    reviews: &reviews::Summary,
) -> String {
    let Pull {
        repository, number, ..
    } = pull;
    let link = format!("[PR #{number}](https://github.com/{repository}/pull/{number})");
    let head: String = seen.head.chars().take(7).collect();
    let at = Utc::now().format("%Y-%m-%d %H:%M UTC");
    let checks = seen.verdict.checks;
    match seen.verdict.state {
        Some(CiState::Red) => {
            let Some(failure) = &seen.verdict.failure else {
                return String::new();
            };
            let name = quoted(&failure.name).unwrap_or_else(|| "`?`".into());
            let job = match failure
                .url
                .as_deref()
                .filter(|url| url.starts_with("https://") && !url.contains([')', ' ', '\n']))
            {
                Some(url) => format!("[{name}]({url})"),
                None => name,
            };
            let mut text = if detail.obsolete {
                lang.pick(
                    format!("⏸ **Révision dépassée** sur {link} (`{head}`), {at}. {job} a bloqué cette révision. Consultez les contrôles du dernier commit"),
                    format!("⏸ **Obsolete revision** on {link} (`{head}`), {at}. {job} blocked this revision. Check the latest commit"),
                    format!("⏸ **Revisión obsoleta** en {link} (`{head}`), {at}. {job} bloqueó esta revisión. Consulta el último commit"),
                    format!("⏸ **旧版本** {link}（`{head}`），{at}。{job} 已阻止此版本合并。请查看最新提交的检查"),
                )
            } else if failure.cancelled {
                let mut message = lang.pick(
                    format!("⏸ **CI bloquée** sur {link} (`{head}`), {at}. GitHub a annulé {job}"),
                    format!("⏸ **CI blocked** on {link} (`{head}`), {at}. GitHub cancelled {job}"),
                    format!("⏸ **CI bloqueada** en {link} (`{head}`), {at}. GitHub canceló {job}"),
                    format!("⏸ **CI 受阻** {link}（`{head}`），{at}。GitHub 已取消 {job}"),
                );
                if detail.unassigned {
                    message += lang.pick(
                        " avant l’attribution d’un runner",
                        " before a runner was assigned",
                        " antes de asignar un runner",
                        "，尚未分配运行器",
                    );
                }
                message += lang.pick(
                    ". Relancez le workflow dans GitHub Actions",
                    ". Re-run the workflow in GitHub Actions",
                    ". Vuelve a ejecutar el flujo de trabajo en GitHub Actions",
                    "。请在 GitHub Actions 中重新运行工作流",
                );
                message
            } else {
                lang.pick(
                    format!("❌ **CI en échec** : {link} (`{head}`), {at}. Job en échec : {job}"),
                    format!("❌ **CI failed**: {link} (`{head}`), {at}. Failing job: {job}"),
                    format!("❌ **CI con errores**: {link} (`{head}`), {at}. Job con error: {job}"),
                    format!("❌ **CI 失败**：{link}（`{head}`），{at}。失败的任务：{job}"),
                )
            };
            if let Some(step) = &detail.step {
                text += &lang.pick(
                    format!(", étape {step}"),
                    format!(", step {step}"),
                    format!(", paso {step}"),
                    format!("，步骤 {step}"),
                );
            }
            text += lang.pick(".", ".", ".", "。");
            if let Some(first) = &detail.first {
                text += &lang.pick(
                    format!("\n\nPremier échec signalé : {first}"),
                    format!("\n\nFirst failure reported: {first}"),
                    format!("\n\nPrimer error notificado: {first}"),
                    format!("\n\n首个报告的失败：{first}"),
                );
            }
            if failure.others > 0 {
                let others = failure.others;
                text += &lang.pick(
                    format!("\n\nAutres contrôles bloquants : {others}."),
                    format!("\n\nOther blocking checks: {others}."),
                    format!("\n\nOtros controles que bloquean la fusión: {others}."),
                    format!("\n\n其他阻止合并的检查：{others}。"),
                );
            }
            text
        }
        Some(CiState::Green) => {
            let mut text = lang.pick(
                format!("✅ **CI verte** : {link} (`{head}`), {at}. Contrôles réussis : {checks}."),
                format!("✅ **CI green**: {link} (`{head}`), {at}. Checks passed: {checks}."),
                format!("✅ **CI en verde**: {link} (`{head}`), {at}. Controles superados: {checks}."),
                format!("✅ **CI 通过**：{link}（`{head}`），{at}。通过的检查：{checks}。"),
            );
            if seen.mergeable && !reviews.pending {
                text += lang.pick(
                    "\n\n@user Elle peut être fusionnée : la décision revient à un humain.",
                    "\n\n@user It can be merged: that decision is a human's.",
                    "\n\n@user Se puede fusionar: la decisión corresponde a una persona.",
                    "\n\n@user 可以合并：由人工决定。",
                );
            }
            text
        }
        Some(CiState::Approval) => lang.pick(
            format!("⏸️ **CI en attente** : {link} (`{head}`). @user GitHub attend une approbation humaine pour lancer ses workflows."),
            format!("⏸️ **CI waiting**: {link} (`{head}`). @user GitHub needs a human's approval to run its workflows."),
            format!("⏸️ **CI en espera**: {link} (`{head}`). @user GitHub necesita la aprobación de una persona para ejecutar sus workflows."),
            format!("⏸️ **CI 等待中**：{link}（`{head}`）。@user GitHub 需要人工批准才能运行其工作流。"),
        ),
        None => String::new(),
    }
}

/// Keep only Git facts from the same project and both ends of this comparison.
/// A transient read failure must not hide a new task, review or finding.
fn record_with_reviews(
    conn: &Connection,
    room: &str,
    pull: &Pull,
    seen: &Observation,
    now: &str,
    revision: &review_rules::Revision,
) -> anyhow::Result<Option<(RoomLang, reviews::Summary)>> {
    let lang = crate::db::discussions::room_lang(conn, room);
    let observed = seen.verdict.state.is_some();
    let previous = if observed && revision.unknown {
        let value: Option<String> = conn
            .query_row(
                "SELECT review_context FROM pull_request_ci
              WHERE discussion_id=?1 AND repository=?2 AND number=?3 AND head_sha=?4",
                params![room, pull.repository, pull.number, seen.head],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        value
            .and_then(|s| serde_json::from_str::<(String, String, review_rules::Revision)>(&s).ok())
            .filter(|(project, base, _)| *project == pull.project_id && *base == seen.base)
            .map(|(_, _, known)| known)
    } else {
        None
    };
    let summary = reviews::summary(
        conn,
        room,
        pull,
        seen,
        previous.as_ref().unwrap_or(revision),
        lang,
    )
    .unwrap_or_else(|_| reviews::Summary::unknown(lang));
    let tell = record(conn, room, pull, seen, now, &summary.text)?;
    if observed && previous.is_none() {
        let snapshot = (!revision.unknown)
            .then(|| serde_json::to_string(&(&pull.project_id, &seen.base, revision)))
            .transpose()?;
        conn.execute(
            "UPDATE pull_request_ci SET review_context=?4
            WHERE discussion_id=?1 AND repository=?2 AND number=?3 AND review_context IS NOT ?4",
            params![room, pull.repository, pull.number, snapshot],
        )?;
    }
    Ok(tell.then_some((lang, summary)))
}

/// The rooms that have to be told; each message is written with the row it
/// answers, so a crash neither repeats nor loses one.
fn tell_rooms(
    conn: &Connection,
    linked: &Linked,
    seen: &Observation,
    detail: &Detail,
    revision: &review_rules::Revision,
    reading: Option<&follow::Reading>,
) -> anyhow::Result<Vec<(String, Option<String>)>> {
    let transaction = conn.unchecked_transaction()?;
    let now = Utc::now().to_rfc3339();
    let mut told = Vec::new();
    let mut deliveries = match reading {
        Some(reading) => reading.record(&transaction)?,
        None => follow::Notices::new(),
    };
    for room in &linked.rooms {
        let Some((lang, summary)) =
            record_with_reviews(&transaction, room, &linked.pull, seen, &now, revision)?
        else {
            continue;
        };
        let mut content = notice(lang, &linked.pull, seen, detail, &summary);
        let reviews = (!summary.text.is_empty()).then_some(summary.text);
        if let Some(text) = &reviews {
            content.push_str("\n\n");
            content.push_str(text);
        }
        // One turn when a linked task and explicit subscribers see the same event.
        let delivery = deliveries.remove(room);
        if let (Some(extra), Some(reading)) = (&delivery, reading) {
            let suffix = reading.message(lang, extra, Some(seen));
            if !suffix.is_empty() {
                content.push_str("\n\n");
                content.push_str(suffix.trim_start());
            }
        }
        let message = crate::api::orchestration::orchestrator_message(
            format!("pr-ci:{}", uuid::Uuid::new_v4()),
            content,
        );
        crate::db::discussions::insert_message(&transaction, room, &message)?;
        if let Some(extra) = delivery {
            crate::db::discussions::replace_message_targets(
                &transaction,
                &message.id,
                &extra.targets,
            )?;
        }
        // It informs: no agent owes an answer.
        transaction.execute(
            "INSERT OR IGNORE INTO message_no_reply (message_id) VALUES (?1)",
            [&message.id],
        )?;
        told.push((room.clone(), reviews));
    }
    if let Some(reading) = reading {
        reading.post(&transaction, deliveries)?;
    }
    transaction.commit()?;
    Ok(told)
}

/// Whether one of the rooms will hear of `seen`: the detail of a failure is only
/// asked for then.
fn is_news(
    conn: &Connection,
    linked: &Linked,
    seen: &Observation,
    revision: &review_rules::Revision,
) -> anyhow::Result<bool> {
    let trial = conn.unchecked_transaction()?;
    let mut news = false;
    for room in &linked.rooms {
        news |= record_with_reviews(&trial, room, &linked.pull, seen, "", revision)?.is_some();
    }
    trial.rollback()?;
    Ok(news)
}

/// One pass over the linked pull requests, against `api_base`.
async fn check_once(
    state: &AppState,
    api_base: &str,
    attempts: &mut Attempts,
) -> anyhow::Result<()> {
    let now = Utc::now();
    let mut asked = std::mem::take(attempts);
    let (due, asked) = state
        .db
        .with_conn(move |conn| Ok((due(conn, now, &mut asked)?, asked)))
        .await?;
    *attempts = asked;
    let mut follows = state.db.with_conn(follow::due).await?;
    for linked in due {
        let subscribed = follows
            .keys()
            .find(|t| t.linked(&linked.pull))
            .cloned()
            .and_then(|target| follows.remove(&target).map(|ids| (target, ids)));
        let Some((_, token)) = github::env_for_launch(Some(&linked.pull.project_id))
            .await
            .into_iter()
            .next()
        else {
            if let Some((_, ids)) = subscribed {
                state
                    .db
                    .with_conn(move |conn| follow::unavailable(conn, &ids))
                    .await?;
            }
            continue; // The project is not connected to GitHub.
        };
        let client = Client {
            http: github::http_client(),
            api_base,
            token: &token,
        };
        let Pull {
            repository, number, ..
        } = linked.pull.clone();
        let (seen, mut snapshot) = match client.observe(&repository, number).await {
            Ok(seen) => seen,
            Err(error) => {
                if let Some((_, ids)) = subscribed {
                    state
                        .db
                        .with_conn(move |conn| follow::unavailable(conn, &ids))
                        .await?;
                }
                tracing::debug!(%repository, number, "CI state not read: {error:#}");
                continue;
            }
        };
        let reading = if let Some((target, ids)) = subscribed {
            if seen.open {
                snapshot.reviews(&client, &repository, number).await;
            }
            Some(follow::Reading {
                target,
                ids,
                snapshot,
            })
        } else {
            None
        };
        let verdict = seen.verdict.state;
        let revision = if verdict.is_some() {
            review_rules::revision(linked.repo.clone(), seen.base.clone(), seen.head.clone()).await
        } else {
            review_rules::Revision::default()
        };
        let failed = seen
            .verdict
            .failure
            .as_ref()
            .and_then(|failure| failure.id.map(|id| (id, failure.cancelled)));
        let news = if failed.is_some() {
            let (ask, observed, revision) = (linked.clone(), seen.clone(), revision.clone());
            state
                .db
                .with_conn(move |conn| is_news(conn, &ask, &observed, &revision))
                .await?
        } else {
            false
        };
        let detail = match failed.filter(|_| news) {
            Some((id, cancelled)) => client.failure_detail(&repository, id, cancelled).await,
            None => Detail::default(),
        };
        let told = state
            .db
            .with_conn(move |conn| {
                tell_rooms(conn, &linked, &seen, &detail, &revision, reading.as_ref())
            })
            .await?;
        for (discussion_id, reviews) in told {
            if let Some(ci) = verdict {
                let _ = state.ws_broadcast.send(WsMessage::PullRequestCiChanged {
                    discussion_id,
                    repository: repository.clone(),
                    number,
                    ci,
                    reviews,
                });
            }
        }
    }
    follow::check(state, api_base, follows).await
}

/// The backend's loop, at the period set in Settings > Workers. `0` turns it
/// off and forgets what was seen, so turning it on again starts in silence.
pub fn start(state: AppState) {
    tokio::spawn(async move {
        let mut attempts = Attempts::new();
        loop {
            let minutes = state
                .config
                .read()
                .await
                .workers
                .effective_pull_request_ci_poll_min();
            tokio::time::sleep(Duration::from_secs(u64::from(minutes.max(1)) * 60)).await;
            let pass = if minutes == 0 {
                state
                    .db
                    .with_conn(|conn| {
                        conn.execute("DELETE FROM pull_request_ci", [])?;
                        Ok(())
                    })
                    .await
            } else {
                check_once(&state, &github::api_base(), &mut attempts).await
            };
            if let Err(error) = pass {
                tracing::warn!("pull request CI pass failed: {error:#}");
            }
        }
    });
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "pull_request_ci_test.rs"]
mod tests;
