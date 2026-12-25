//! Public, advisory review status of a linked pull request (KT-2595).
use super::{
    github,
    review_rules::{oid, slug, Revision},
    Observation, Pull, RoomLang,
};
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Summary {
    pub text: String,
    pub pending: bool,
}
impl Summary {
    pub fn unknown(lang: RoomLang) -> Self {
        Self {
            pending: true,
            text: lang
                .pick(
                    "Revues à vérifier",
                    "Reviews to verify",
                    "Revisiones por verificar",
                    "待核实的审查",
                )
                .into(),
        }
    }
}
#[derive(Default)]
struct Scope {
    planned: bool,
    suggested: bool,
    exceptions: BTreeSet<String>,
}

// Replaying snapshots of the tags preserves the author of an exception when
// somebody later adds an unrelated tag. No title, comment or review prose.
fn author(conn: &Connection, task: &str, tag: &str) -> anyhow::Result<Option<String>> {
    let mut statement = conn.prepare(
        "SELECT actor_kind,actor_id,actor_session_id,changes_json
           FROM planning_task_events WHERE task_id=?1 AND action IN ('created','updated')
             AND json_type(changes_json,'$.tags')='array' ORDER BY rowid",
    )?;
    let mut rows = statement.query([task])?;
    let mut by = None;
    while let Some(row) = rows.next()? {
        let changes: serde_json::Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        if !changes["tags"]
            .as_array()
            .is_some_and(|tags| tags.iter().any(|value| value == tag))
        {
            by = None;
        } else if by.is_none() {
            let kind: String = row.get(0)?;
            let id: Option<String> = row.get(1)?;
            let session: Option<i64> = row.get(2)?;
            let label = id
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 48
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                })
                .unwrap_or(kind);
            by = Some(match session {
                Some(n) => format!("{label} #{n}"),
                None => label,
            });
        }
    }
    Ok(by)
}

fn plan(conn: &Connection, room: &str, pull: &Pull) -> anyhow::Result<BTreeMap<String, Scope>> {
    let mut scopes: BTreeMap<String, Scope> = BTreeMap::new();
    let mut statement = conn.prepare(
        "SELECT DISTINCT t.id,l.url,g.tag FROM planning_task_discussions d
         JOIN planning_tasks t ON t.id=d.task_id
         JOIN planning_task_links l ON l.task_id=t.id
         JOIN planning_task_tags g ON g.task_id=t.id
        WHERE d.discussion_id=?1 AND t.status NOT IN ('done','archived')
          AND (g.tag LIKE 'pr-review:%' OR g.tag LIKE 'pr-except:%')",
    )?;
    let mut rows = statement.query([room])?;
    while let Some(row) = rows.next()? {
        if !github::linked_pull_numbers(&pull.repository, &[row.get(1)?])
            .contains(&u64::from(pull.number))
        {
            continue;
        }
        let tag: String = row.get(2)?;
        let lower = tag.to_ascii_lowercase();
        let fields: Vec<_> = lower.split(':').collect();
        match fields.as_slice() {
            ["pr-review", name] if slug(name) => {
                scopes.entry((*name).into()).or_default().planned = true
            }
            ["pr-except", name, reason @ ("duplicate" | "generated" | "out-of-scope")]
                if slug(name) =>
            {
                if let Some(by) = author(conn, &row.get::<_, String>(0)?, &tag)? {
                    scopes
                        .entry((*name).into())
                        .or_default()
                        .exceptions
                        .insert(format!("{by} ({reason})"));
                }
            }
            _ => {}
        }
    }
    Ok(scopes)
}

struct Evidence {
    reference: String,
    current: bool,
    findings: i64,
}

// Only a completed independent response is evidence. Missing, failed or
// self-authored attempts cannot clear an earlier finding. The position is
// the actual reviewer in the private record, including a named replacement.
fn evidence(
    conn: &Connection,
    room: &str,
    pull: &Pull,
    seen: &Observation,
    revision: &Revision,
) -> anyhow::Result<BTreeMap<String, Evidence>> {
    let mut results = BTreeMap::new();
    let mut statement = conn.prepare(
       "SELECT r.angle,r.id,r.head_sha,r.tree_sha,v.position,v.findings_count,v.target,
                 r.base_sha, COALESCE(json_array_length(r.result_json,'$.left_out'),0)
          FROM review_requests r JOIN review_request_reviewers v ON r.id=v.review_id
         WHERE r.project_id=?1 AND r.discussion_id=?2 AND r.status='done'
           AND json_extract(r.result_json,'$.status')='done'
           AND r.finished_at IS NOT NULL AND length(trim(r.requested_by))>0
           AND v.status='answered' AND v.independent=1 AND v.findings_count>=0
           AND length(trim(v.target))>0 AND length(trim(v.model))>0 AND v.target<>r.requested_by COLLATE NOCASE
           AND r.angle LIKE ?3
         ORDER BY r.created_at DESC,r.rowid DESC,v.position")?;
    let prefix = format!("pr-{}:", pull.number);
    let mut rows = statement.query(params![pull.project_id, room, format!("{prefix}%")])?;
    let mut latest = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let angle: String = row.get(0)?;
        let Some(scope) = angle.strip_prefix(&prefix).filter(|s| slug(s)) else {
            continue;
        };
        let id: String = row.get(1)?;
        let sha: String = row.get(2)?;
        let tree: Option<String> = row.get(3)?;
        let position: u32 = row.get(4)?;
        let count: i64 = row.get(5)?;
        let target: String = row.get(6)?;
        let base: String = row.get(7)?;
        let omitted: i64 = row.get(8)?;
        let fork = revision.fork.as_deref().unwrap_or(&seen.base);
        let covered = oid(fork) && base == fork && omitted == 0;
        // A partial review can report a problem, never clear one.
        if !covered && count == 0 {
            continue;
        }
        if !oid(&sha) || uuid::Uuid::parse_str(&id).is_err() {
            continue;
        }
        if latest.entry(scope.to_owned()).or_insert_with(|| id.clone()) != &id {
            continue;
        }
        let record = results.entry(scope.to_owned()).or_insert_with(|| Evidence {
            reference: format!("{} · #{}", &sha[..8], id),
            current: covered
                && (sha == seen.head
                    || tree
                        .as_deref()
                        .is_some_and(|t| oid(t) && Some(t) == revision.tree.as_deref())),
            findings: 0,
        });
        record.reference.push_str(&format!("/{position}"));
        // Public agent slugs only. A connection id, its private name and
        // provider model stay with the reviewer row the reference names.
        if let Some(agent) = target.strip_prefix("agent:").filter(|s| slug(s)) {
            record.reference.push_str(&format!(" ({agent})"));
        }
        record.findings = record.findings.saturating_add(count);
    }
    Ok(results)
}

pub(super) fn summary(
    conn: &Connection,
    room: &str,
    pull: &Pull,
    seen: &Observation,
    revision: &Revision,
    lang: RoomLang,
) -> anyhow::Result<Summary> {
    if seen.verdict.state.is_none() {
        return Ok(Summary::default());
    }
    let mut scopes = plan(conn, room, pull)?;
    for name in &revision.scopes {
        scopes.entry(name.clone()).or_default().suggested = true;
    }
    let ledger: i64 = conn.query_row(
        "SELECT count(*) FROM review_findings WHERE repo=?1 COLLATE NOCASE AND pr_number=?2
           AND status NOT IN ('fixed','dismissed')",
        params![pull.repository, pull.number],
        |r| r.get(0),
    )?;
    let mut lines = vec![];
    let uncertain = revision.unknown && (revision.configured || !scopes.is_empty());
    let mut pending = uncertain || ledger > 0;
    if uncertain {
        lines.push(Summary::unknown(lang).text);
    }
    let findings = lang.pick(
        "constats ouverts",
        "open findings",
        "hallazgos abiertos",
        "待处理问题",
    );
    if ledger > 0 {
        lines.push(format!("{findings} · {ledger}"));
    }
    let evidence = evidence(conn, room, pull, seen, revision)?;
    for (name, result) in &evidence {
        if result.findings > 0 {
            scopes.entry(name.clone()).or_default();
        }
    }
    for (name, item) in scopes {
        let mut line = name.clone();
        if item.planned {
            line.push_str(lang.pick(" (prévue)", " (planned)", " (prevista)", "（计划）"));
        }
        if item.suggested {
            line.push_str(lang.pick(
                " (demandée par le projet)",
                " (project rule)",
                " (regla del proyecto)",
                "（项目规则）",
            ));
        }
        let result = evidence.get(&name);
        let clean = result.is_some_and(|r| r.current && r.findings == 0);
        let open = result.is_some_and(|r| r.findings > 0);
        let exception = !item.exceptions.is_empty();
        pending |= open || (!clean && (item.planned || !exception));
        let state = if open {
            findings
        } else if clean {
            lang.pick("validée", "passed", "aprobada", "通过")
        } else if exception && !item.planned {
            lang.pick("dispensée", "waived", "exenta", "已豁免")
        } else if result.is_some() {
            lang.pick("à refaire", "recheck", "repetir", "需重审")
        } else {
            lang.pick("en attente", "pending", "pendiente", "待审")
        };
        line.push_str(&format!(" · {state}"));
        if let Some(r) = result {
            if open {
                line.push_str(&format!(" ({})", r.findings));
            }
            line.push_str(&format!(" · {}", r.reference));
        }
        for by in &item.exceptions {
            line.push_str(lang.pick(
                " · exception de ",
                " · exception by ",
                " · excepción de ",
                " · 例外申请人 ",
            ));
            line.push_str(by);
        }
        lines.push(line);
    }
    Ok(Summary {
        text: lines.join("\n"),
        pending,
    })
}
