//! KT-1702. Predict integration without writing either checkout or its index.
//! The durable snapshot belongs to the delivery. Review may see a newer target.

use super::{short_sha, RoomLang};
use crate::core::{docs_citations, lane_git, worktree};
use crate::db::Database;
use crate::models::{
    DeliveryMergeCheck, DeliveryMergeState as State, TaskExecutionDetail, TaskExecutionStatus,
};
use std::path::Path;

fn simulate(
    repo: &Path,
    branch: &str,
    head: &str,
    prior: Option<DeliveryMergeCheck>,
) -> Option<DeliveryMergeCheck> {
    let tip = worktree::integration_target_tip(repo, branch).ok()?;
    if let Some(prior) = prior {
        if prior.target_branch == branch && prior.target_sha.as_deref() == Some(&tip) {
            return Some(prior);
        }
    }
    // A CLI can supply an abbreviated SHA. Feed only resolved object IDs to --stdin.
    let head = worktree::resolve_commit(repo, head).ok()?;
    // In batch mode git exits successfully even for a conflict. The first field of
    // each result is 1 (clean) or 0 (conflicted), followed by the tree and paths.
    let raw = lane_git::git_output_without_drivers(
        repo,
        &[
            "merge-tree",
            "--write-tree",
            "--stdin",
            "--name-only",
            "--no-messages",
            "-z",
        ],
        format!("{tip} {head}\n").as_bytes(),
    )?;
    let mut fields = raw.strip_suffix(b"\0\0")?.split(|byte| *byte == 0);
    let status = fields.next()?;
    let tree = std::str::from_utf8(fields.next()?).ok()?;
    if tree.len() != tip.len() || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let conflicts: Vec<_> = fields
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    let state = match status {
        b"1" if conflicts.is_empty() => State::Clean,
        b"0" if !conflicts.is_empty() => {
            if conflicts
                .iter()
                .all(|path| docs_citations::merge::anchor_only_in_tree(repo, tree, path))
            {
                State::Citations
            } else {
                State::Conflicts
            }
        }
        _ => return None,
    };
    Some(DeliveryMergeCheck {
        target_branch: branch.to_owned(),
        target_sha: Some(tip),
        tree_sha: Some(tree.to_owned()),
        state,
        conflicts,
    })
}

pub(super) async fn check(
    repo: std::path::PathBuf,
    branch: String,
    head: String,
    prior: Option<DeliveryMergeCheck>,
) -> DeliveryMergeCheck {
    let target_branch = branch.clone();
    tokio::task::spawn_blocking(move || simulate(&repo, &branch, &head, prior))
        .await
        .ok()
        .flatten()
        .unwrap_or(DeliveryMergeCheck {
            target_branch,
            target_sha: None,
            tree_sha: None,
            conflicts: Vec::new(),
            state: State::Unavailable,
        })
}

pub(super) fn refusal(check: &DeliveryMergeCheck) -> Option<String> {
    let branch = &check.target_branch;
    match check.state {
        State::Clean | State::Citations => None,
        State::Unavailable => Some(format!("Cannot verify the merge into {branch}. Ask the principal to check the local target branch and git merge-tree support, then redeliver.")),
        State::Conflicts => {
            let paths = check.conflicts.iter().map(|p|format!("{p:?}")).collect::<Vec<_>>().join(", ");
            Some(format!("Delivery conflicts with {branch} in {paths}. Please merge the current {branch} into your branch, resolve the conflicts and redeliver. If you cannot merge, ask the principal to do it."))
        }
    }
}

pub(super) fn notice(check: &DeliveryMergeCheck, lang: RoomLang) -> String {
    let dest = format!(
        "{}@{}",
        check.target_branch,
        short_sha(check.target_sha.as_deref().unwrap_or_default())
    );
    if check.state == State::Citations {
        lang.pick(
            format!("Seules les références de la documentation sont en conflit avec {dest}. L’intégration les résoudra."),
            format!("Only documentation citations conflict with {dest}. Integration will resolve them."),
            format!("Solo hay conflictos de citas de documentación con {dest}. La integración los resolverá."),
            format!("与 {dest} 的冲突仅涉及文档引用，集成时会自动解决。"),
        )
    } else {
        lang.pick(
            format!("Fusion sans conflit avec {dest}."),
            format!("Delivery merges cleanly into {dest}."),
            format!("Fusión sin conflictos con {dest}."),
            format!("可无冲突地合并到 {dest}。"),
        )
    }
}

/// Run outside the database lock. Compare the delivered commit, never a later HEAD.
pub async fn refresh_review_merge(db: &Database, detail: &mut TaskExecutionDetail) {
    let exec = &detail.lineage.execution;
    if exec.status != TaskExecutionStatus::AwaitingReview {
        return;
    }
    let Some(branch) = detail.target_branch.clone() else {
        return;
    };
    let Some(delivery) = detail
        .attempts
        .iter()
        .find(|a| a.attempt_no == exec.attempt_no)
        .and_then(|a| a.delivery.as_ref())
    else {
        return;
    };
    let id = exec.id.clone();
    let repo = db
        .with_read_conn(move |conn| {
            crate::db::discussion_workspaces::get_managed_for_execution(conn, &id)
        })
        .await
        .ok()
        .flatten()
        .and_then(|w| w.canonical_path);
    detail.review_merge = Some(match repo {
        Some(repo) => {
            check(
                repo.into(),
                branch,
                delivery.head_sha.clone(),
                delivery.merge_check.clone(),
            )
            .await
        }
        None => DeliveryMergeCheck {
            target_branch: branch,
            target_sha: None,
            tree_sha: None,
            conflicts: Vec::new(),
            state: State::Unavailable,
        },
    });
}
