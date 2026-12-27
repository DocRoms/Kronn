//! Explicit PR and CI subscriptions. Only the project chooses a forge and repository.
//! Network calls are outside the transaction that advances the cursor and posts the turn.
use super::{github, quoted, Client, Pull, RoomLang, MAX_PULLS_PER_PASS};
use crate::models::{MessageTarget, MessageTargetKind};
use anyhow::{bail, Context};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

mod forge;
#[cfg(all(test, feature = "full-tests"))]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Forge {
    Github,
    Gitlab(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Repository {
    project: String,
    forge: Forge,
    slug: String,
    path: PathBuf,
}

impl Repository {
    fn host(&self) -> &str {
        match &self.forge {
            Forge::Github => "github.com",
            Forge::Gitlab(host) => host,
        }
    }
    fn of(conn: &Connection, project: &str) -> anyhow::Result<Option<Self>> {
        let Some(p) = crate::db::projects::get_project(conn, project)? else {
            return Ok(None);
        };
        let path = crate::core::scanner::resolve_host_path(&p.path);
        let Some(remote) = p
            .repo_url
            .filter(|s| !s.trim().is_empty())
            .or_else(|| github::git_remote_urls(&path).into_iter().next())
        else {
            return Ok(None);
        };
        let Some((forge, slug)) = repository(&remote) else {
            return Ok(None);
        };
        Ok(Some(Self {
            project: project.into(),
            forge,
            slug,
            path,
        }))
    }
}

fn repository(remote: &str) -> Option<(Forge, String)> {
    let (forge, slug) = if let Some(slug) = github::github_repo_slug(remote) {
        (Forge::Github, slug.to_ascii_lowercase())
    } else {
        // An SSH transport port is not a web or API port.
        let remote = remote.trim();
        if remote.contains(['?', '#', '\\']) || remote.chars().any(char::is_control) {
            return None;
        }
        if remote.split_once("://").is_some_and(|(_, rest)| {
            rest.split_once('/').is_some_and(|(_, path)| {
                path.contains('@') || path.split('/').any(|p| matches!(p, "." | ".."))
            })
        }) {
            return None;
        }
        let web = if remote.starts_with("ssh://") {
            let ssh = reqwest::Url::parse(remote).ok()?;
            format!("https://{}{}", ssh.host_str()?, ssh.path())
        } else {
            crate::api::git_ops::normalize_git_remote_web_url(remote)?
        };
        let (host, slug) = web.strip_prefix("https://")?.split_once('/')?;
        let host = host.to_ascii_lowercase();
        let (name, port) = host
            .split_once(':')
            .map_or((host.as_str(), None), |(n, p)| (n, Some(p)));
        if name.len() > 253
            || name.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            || port.is_some_and(|p| {
                !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().unwrap_or(0) == 0
            })
        {
            return None;
        }
        (
            Forge::Gitlab(host),
            slug.trim_end_matches('/')
                .trim_end_matches(".git")
                .to_owned(),
        )
    };
    if slug.len() > 256
        || !slug.contains('/')
        || slug.split('/').any(|part| {
            part.is_empty()
                || matches!(part, "." | "..")
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        return None;
    }
    Some((forge, slug))
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Target {
    repo: Repository,
    kind: String,
    number: i64,
}

impl Target {
    pub(super) fn linked(&self, pull: &Pull) -> bool {
        self.repo.forge == Forge::Github
            && self.kind == "pr"
            && self.repo.project == pull.project_id
            && self.repo.slug == pull.repository
            && self.number == i64::from(pull.number)
    }

    fn url(&self) -> String {
        let segment = match (&self.repo.forge, self.kind.as_str()) {
            (Forge::Github, "pr") => "pull",
            (Forge::Github, _) => "actions/runs",
            (Forge::Gitlab(_), "pr") => "-/merge_requests",
            (Forge::Gitlab(_), _) => "-/pipelines",
        };
        format!(
            "https://{}/{}/{segment}/{}",
            self.repo.host(),
            self.repo.slug,
            self.number
        )
    }
}

/// Public projection for people in the discussion. No credential, CLI session
/// identifier or local checkout path is returned.
#[derive(Serialize)]
pub struct Follow {
    id: String,
    kind: String,
    number: String,
    url: String,
    alias: String,
    checked_at: Option<String>,
    unavailable: bool,
    verdict: Option<String>,
}

enum Registration {
    Complete(Option<String>),
    Check(Repository),
}

pub async fn subscribe(
    db: &crate::db::Database,
    room: String,
    credential: String,
    spec: String,
) -> anyhow::Result<Option<String>> {
    subscribe_with(db, room, credential, spec, forge::authenticated).await
}

async fn subscribe_with(
    db: &crate::db::Database,
    room: String,
    credential: String,
    spec: String,
    check: impl FnOnce(&Repository) -> bool + Send + 'static,
) -> anyhow::Result<Option<String>> {
    let args = (room.clone(), credential.clone(), spec.clone());
    let registration = db
        .with_conn(move |c| register(c, &args.0, &args.1, &args.2, None))
        .await?;
    let repo = match registration {
        Registration::Complete(id) => return Ok(id),
        Registration::Check(repo) => repo,
    };
    // Never hold a SQLite transaction across a network or keychain call.
    let verified = tokio::task::spawn_blocking(move || {
        if !check(&repo) {
            bail!(
                "GitLab authentication unavailable for {}. Check glab auth status --hostname {}",
                repo.host(),
                repo.host()
            );
        }
        Ok(repo)
    })
    .await??;
    db.with_conn(
        move |c| match register(c, &room, &credential, &spec, Some(&verified))? {
            Registration::Complete(id) => Ok(id),
            Registration::Check(_) => bail!("project repository changed during registration"),
        },
    )
    .await
}

fn register(
    conn: &Connection,
    room: &str,
    credential: &str,
    spec: &str,
    verified: Option<&Repository>,
) -> anyhow::Result<Registration> {
    let tx = conn.unchecked_transaction()?;
    let Some((seat, bound)) =
        crate::db::discussion_sessions::authenticate_by_resume_credential(&tx, credential)?
    else {
        return Ok(Registration::Complete(None));
    };
    if room != bound {
        return Ok(Registration::Complete(None));
    }
    let (kind, id) = spec.split_once(':').context("use pr:123 or run:456")?;
    let number = id
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == id)
        .context("invalid follow number")?;
    if !matches!(kind, "pr" | "run") || (kind == "pr" && number > i64::from(u32::MAX)) {
        bail!("use pr:123 or run:456");
    }
    let project: String = tx
        .query_row(
            "SELECT project_id FROM discussions
         WHERE id=?1 AND project_id IS NOT NULL AND archived=0",
            [room],
            |r| r.get(0),
        )
        .optional()?
        .context("a follow needs an active project discussion")?;
    let repo = Repository::of(&tx, &project)?.context("no supported project repository")?;
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM discussion_follows
         WHERE discussion_id=?1 AND cli_session_id=?2 AND project_id=?3
           AND forge=?4 AND repository=?5 AND kind=?6 AND number=?7",
            params![room, seat, project, repo.host(), repo.slug, kind, number],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Ok(Registration::Complete(existing));
    }
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM discussion_follows WHERE discussion_id=?1",
        [room],
        |r| r.get(0),
    )?;
    if count >= 64 {
        bail!("this discussion already has 64 follows");
    }
    if let Some(expected) = verified {
        if expected != &repo {
            bail!("project repository changed during registration");
        }
    } else if matches!(repo.forge, Forge::Gitlab(_)) {
        return Ok(Registration::Check(repo));
    }
    let id = uuid::Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO discussion_follows
         (id,discussion_id,cli_session_id,project_id,forge,repository,kind,number)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            id,
            room,
            seat,
            project,
            repo.host(),
            repo.slug,
            kind,
            number
        ],
    )?;
    tx.commit()?;
    Ok(Registration::Complete(Some(id)))
}

pub fn stop(conn: &Connection, room: &str, id: &str) -> anyhow::Result<bool> {
    Ok(conn.execute(
        "DELETE FROM discussion_follows WHERE discussion_id=?1 AND id=?2",
        params![room, id],
    )? == 1)
}

const ACTIVE: &str = " FROM discussion_follows f
    JOIN discussions d ON d.id=f.discussion_id AND d.project_id=f.project_id AND d.archived=0
    JOIN discussion_sessions s ON s.id=f.cli_session_id AND s.disc_id=d.id AND s.status<>'left' ";

pub fn list(conn: &Connection, room: &str) -> anyhow::Result<Vec<Follow>> {
    let mut q = conn.prepare(&format!(
        "SELECT f.id,f.project_id,f.forge,f.repository,f.kind,f.number,
                f.cli_session_id,s.agent_type,f.checked_at,f.unavailable,f.verdict
         {ACTIVE} WHERE d.id=?1 ORDER BY f.rowid"
    ))?;
    let mut rows = q.query([room])?;
    let mut items = Vec::new();
    let mut repository = None;
    while let Some(row) = rows.next()? {
        // Every row in this discussion belongs to the same current project.
        if repository.is_none() {
            repository = Repository::of(conn, &row.get::<_, String>(1)?)?;
        }
        let Some(repo) = &repository else { break };
        if row.get::<_, String>(2)? != repo.host() || row.get::<_, String>(3)? != repo.slug {
            continue;
        }
        let target = Target {
            repo: repo.clone(),
            kind: row.get(4)?,
            number: row.get(5)?,
        };
        let alias = crate::db::discussion_sessions::cli_session_identity(conn, row.get(6)?)?
            .1
            .unwrap_or(row.get(7)?);
        items.push(Follow {
            id: row.get(0)?,
            url: target.url(),
            kind: target.kind,
            number: target.number.to_string(),
            alias,
            checked_at: row.get(8)?,
            unavailable: row.get(9)?,
            verdict: row.get(10)?,
        });
    }
    Ok(items)
}

pub(super) type Batch = BTreeMap<Target, Vec<String>>;

pub(super) fn due(conn: &Connection) -> anyhow::Result<Batch> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        &format!("DELETE FROM discussion_follows WHERE id NOT IN (SELECT f.id {ACTIVE})"),
        [],
    )?;
    let mut batch = Batch::new();
    let now = Utc::now().to_rfc3339();
    {
        let mut q = tx.prepare(
            "SELECT project_id,forge,repository,kind,number FROM discussion_follows
            GROUP BY project_id,forge,repository,kind,number
            ORDER BY COALESCE(MIN(checked_at),''),MIN(rowid) LIMIT ?1",
        )?;
        let keys = q
            .query_map([MAX_PULLS_PER_PASS as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (project, host, slug, kind, number) in keys {
            let ids = tx
                .prepare(
                    "SELECT id FROM discussion_follows
                 WHERE project_id=?1 AND forge=?2 AND repository=?3 AND kind=?4 AND number=?5",
                )?
                .query_map(params![project, host, slug, kind, number], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let repo = Repository::of(&tx, &project)?;
            if let Some(repo) = repo.filter(|r| r.host() == host && r.slug == slug) {
                for id in &ids {
                    tx.execute(
                        "UPDATE discussion_follows SET checked_at=?2 WHERE id=?1",
                        params![id, now],
                    )?;
                }
                batch.insert(Target { repo, kind, number }, ids);
            } else {
                for id in &ids {
                    tx.execute("DELETE FROM discussion_follows WHERE id=?1", [id])?;
                }
            }
        }
    }
    tx.commit()?;
    Ok(batch)
}

pub(super) fn unavailable(conn: &Connection, ids: &[String]) -> anyhow::Result<()> {
    for id in ids {
        conn.execute(
            "UPDATE discussion_follows SET unavailable=1 WHERE id=?1",
            [id],
        )?;
    }
    Ok(())
}

#[derive(Debug, Default)]
pub(super) struct Snapshot {
    head: String,
    verdict: Option<&'static str>,
    review: Option<String>,
    closed: Option<&'static str>,
    jobs: Vec<(String, Option<String>)>,
}

#[derive(Default)]
pub(super) struct Delivery {
    moved: bool,
    reviewed: bool,
    changed: bool,
    pub(super) targets: Vec<MessageTarget>,
}

pub(super) type Notices = BTreeMap<String, Delivery>;

pub(super) struct Reading {
    pub(super) target: Target,
    pub(super) ids: Vec<String>,
    pub(super) snapshot: Snapshot,
}

impl Reading {
    /// Run under the message transaction. A stop, session departure or
    /// project switch while the network was busy wins over an in-flight reply.
    pub(super) fn record(&self, conn: &Connection) -> anyhow::Result<Notices> {
        let target = &self.target;
        let seen = &self.snapshot;
        let mut notices = Notices::new();
        if Repository::of(conn, &target.repo.project)?.as_ref() != Some(&target.repo) {
            return Ok(notices);
        }
        let mut query = conn.prepare(&format!(
            "SELECT f.discussion_id,f.cli_session_id,s.agent_type,f.head,f.verdict,f.review
             {ACTIVE} WHERE f.id=?1"
        ))?;
        for id in &self.ids {
            let Some((room, seat, agent, head, verdict, review)) = query
                .query_row([id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                })
                .optional()?
            else {
                continue;
            };
            let moved = head.as_ref().is_some_and(|h| h != &seen.head);
            // A pending rerun after labelling a PR must not erase the last
            // reported failure for that SHA. Another SHA always starts fresh.
            let changed = seen.verdict.is_some() && (moved || verdict.as_deref() != seen.verdict);
            let reviewed = review
                .as_ref()
                .zip(seen.review.as_ref())
                .is_some_and(|(a, b)| a != b);
            if seen.closed.is_some() || (target.kind == "run" && seen.verdict.is_some()) {
                conn.execute("DELETE FROM discussion_follows WHERE id=?1", [id])?;
            } else {
                conn.execute(
                    "UPDATE discussion_follows SET head=?2,
                     verdict=CASE WHEN ?3 THEN ?4 ELSE COALESCE(?4,verdict) END,
                     review=COALESCE(?5,review),unavailable=0 WHERE id=?1",
                    params![id, seen.head, moved, seen.verdict, seen.review],
                )?;
            }
            if !moved && !changed && !reviewed && seen.closed.is_none() {
                continue;
            }
            // Peers can subscribe at different times. Combine what changed
            // for them before composing the one message for this room.
            let delivery = notices.entry(room).or_default();
            delivery.moved |= moved;
            delivery.reviewed |= reviewed;
            delivery.changed |= changed;
            delivery.targets.push(MessageTarget {
                kind: MessageTargetKind::Cli,
                agent_type: crate::db::discussions::parse_agent_type(&agent)?,
                cli_session_id: Some(seat),
                connection_id: None,
                tier: None,
            });
        }
        Ok(notices)
    }

    pub(super) fn message(
        &self,
        lang: RoomLang,
        delivery: &Delivery,
        linked: Option<&super::Observation>,
    ) -> String {
        let target = &self.target;
        let seen = &self.snapshot;
        let kind = if target.kind == "pr" { "PR" } else { "CI" };
        let mut text = if linked.is_some() {
            String::new()
        } else {
            format!(
                "[{kind} #{}]({}) · {}",
                target.number,
                target.url(),
                seen.head.chars().take(8).collect::<String>()
            )
        };
        let mut add = |part: &str| {
            if !text.is_empty() {
                text.push_str(" · ");
            }
            text.push_str(part);
        };
        if delivery.moved {
            add(lang.pick("nouveau commit", "new commit", "nuevo commit", "新提交"));
        }
        if delivery.reviewed {
            add(lang.pick("nouvelle revue", "new review", "nueva revisión", "新评审"));
        }
        if let Some(closed) = seen.closed {
            add(if closed == "merged" {
                lang.pick("fusionnée", "merged", "fusionada", "已合并")
            } else {
                lang.pick("fermée", "closed", "cerrada", "已关闭")
            });
        } else if delivery.changed {
            if linked.is_none() {
                add(match seen.verdict {
                    Some("green") => lang.pick("CI réussie", "CI passed", "CI superada", "CI 通过"),
                    Some("cancelled") => {
                        lang.pick("CI annulée", "CI cancelled", "CI cancelada", "CI 已取消")
                    }
                    Some("approval") => lang.pick(
                        "approbation requise",
                        "approval needed",
                        "requiere aprobación",
                        "需要批准",
                    ),
                    Some("skipped") => {
                        lang.pick("CI ignorée", "CI skipped", "CI omitida", "CI 已跳过")
                    }
                    _ => lang.pick("CI en échec", "CI failed", "CI fallida", "CI 失败"),
                });
            }
            // The linked CI notice already includes its first failing job.
            let primary = linked.and_then(|obs| obs.verdict.failure.as_ref());
            let jobs: Vec<_> = seen
                .jobs
                .iter()
                .filter(|(name, url)| {
                    !primary.is_some_and(|job| job.name == *name && job.url == *url)
                })
                .collect();
            for (name, url) in jobs.iter().take(12) {
                let name = quoted(name).unwrap_or_else(|| "CI".into());
                text.push_str("\n- ");
                text.push_str(&name);
                if let Some(url) = url {
                    text.push_str(" · ");
                    text.push_str(url);
                }
            }
            if jobs.len() > 12 {
                text.push_str(&format!("\n+ {}", jobs.len() - 12));
            }
        }
        text
    }

    pub(super) fn post(&self, conn: &Connection, notices: Notices) -> anyhow::Result<()> {
        for (room, delivery) in notices {
            let lang = crate::db::discussions::room_lang(conn, &room);
            let message = crate::api::orchestration::orchestrator_message(
                format!("follow:{}", uuid::Uuid::new_v4()),
                self.message(lang, &delivery, None),
            );
            crate::db::discussions::insert_message(conn, &room, &message)?;
            crate::db::discussions::replace_message_targets(conn, &message.id, &delivery.targets)?;
            conn.execute(
                "INSERT INTO message_no_reply(message_id) VALUES (?1)",
                [&message.id],
            )?;
        }
        Ok(())
    }
}

pub(super) async fn check(
    state: &crate::AppState,
    api_base: &str,
    batch: Batch,
) -> anyhow::Result<()> {
    for (target, ids) in batch {
        let observed = target.observe(api_base).await;
        state
            .db
            .with_conn(move |conn| {
                let Ok(snapshot) = observed else {
                    return unavailable(conn, &ids);
                };
                let reading = Reading {
                    target,
                    ids,
                    snapshot,
                };
                let tx = conn.unchecked_transaction()?;
                reading.post(&tx, reading.record(&tx)?)?;
                tx.commit()?;
                Ok(())
            })
            .await?;
    }
    Ok(())
}
