//! KT-1771. An optional short rework of an already committed fix.
//! A review with verify_only is persisted only after every check succeeds.
//! The queue prefix is a scheduling hint and never grants delivery authority.
use super::*;
use crate::models::VerifyOnly;

pub(super) fn validate(decision: &ReviewDecisionV1) -> Result<()> {
    let Some(request) = &decision.verify_only else {
        return Ok(());
    };
    anyhow::ensure!(
        decision.decision == ReviewVerdict::RequestChanges,
        "verify_only requires request_changes"
    );
    anyhow::ensure!(
        matches!(request.head_sha.len(), 40 | 64)
            && request
                .head_sha
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "verify_only needs a full lowercase commit SHA"
    );
    anyhow::ensure!(
        !request.checks.is_empty() && request.checks.iter().all(|c| c.quick_exec_id.is_none()),
        "verify_only needs explicit checks with command and optional timeout_secs"
    );
    validate_new_validation_specs(&request.checks).map_err(anyhow::Error::msg)
}

pub(super) enum Mode {
    Ordinary,
    Full(String),
    Checked(String),
}

fn unavailable(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    [
        "permission denied",
        "operation not permitted",
        "read-only file system",
        "eacces",
        "eperm",
        "erofs",
    ]
    .iter()
    .any(|token| lower.contains(token))
}

async fn pinned_tree(
    db: &Database,
    exec: &TaskExecution,
    sha: &str,
) -> Result<std::path::PathBuf, String> {
    let facts = delivery_git_facts(db, exec).await?;
    if facts.head_sha != sha || !facts.own_commit {
        return Err(format!(
            "verify_only needs the committed fix at {sha}, lane HEAD is {}",
            facts.head_sha
        ));
    }
    Ok(facts.repo)
}

pub(super) async fn prepare(
    db: &Database,
    exec: &TaskExecution,
    target: &MessageTarget,
    request: &VerifyOnly,
    lang: RoomLang,
) -> Result<Mode, String> {
    if target.kind != MessageTargetKind::DiscussionAgent
        || target.cli_session_id.is_some()
        || !crate::agents::runner::is_http_chat_agent(&target.agent_type)
    {
        return Ok(Mode::Full(
            "only a native HTTP worker can be restricted to delivery".into(),
        ));
    }
    let repo = pinned_tree(db, exec, &request.head_sha).await?;
    let cwd = repo.clone();
    let launch = tokio::task::spawn_blocking(move || {
        crate::core::task_worker_sandbox::Confinement::for_verification::<
            crate::core::task_worker_env::WorkerLane,
        >(&cwd)
    })
    .await
    .map_err(|e| e.to_string())?;
    let launch = match launch {
        Ok(sandbox) => ValidationLaunch::Confined(sandbox),
        Err(reason) => return Ok(Mode::Full(reason)),
    };
    check(db, exec, request, lang, &repo, &launch).await
}

async fn check(
    db: &Database,
    exec: &TaskExecution,
    request: &VerifyOnly,
    lang: RoomLang,
    repo: &std::path::Path,
    launch: &ValidationLaunch,
) -> Result<Mode, String> {
    let mut brief = lang.pick(
        "Vérifiez les résultats puis livrez ce HEAD via `task_exec_deliver` sans rien modifier.",
        "Review the results and deliver this HEAD via `task_exec_deliver` without editing.",
        "Revisa los resultados y entrega este HEAD mediante `task_exec_deliver` sin editar.",
        "检查结果并用 `task_exec_deliver` 交付此 HEAD，请勿编辑。"
    ).to_owned();
    brief.push_str(&format!("\nHEAD {}", request.head_sha));
    for spec in &request.checks {
        let result = run_one_validation_with(spec, repo, launch).await;
        pinned_tree(db, exec, &request.head_sha).await?;
        if result.exit_code != Some(0) {
            let reason = format!(
                "{} (exit {:?})\n{}",
                spec.command, result.exit_code, result.output
            );
            if unavailable(&result.output) {
                return Ok(Mode::Full(reason));
            }
            return Err(format!(
                "verify_only stopped before dispatch. The delivery still awaits review.\n{reason}"
            ));
        }
        brief.push_str(&format!(
            "\n- OK ({} ms) {}",
            result.duration_ms, spec.command
        ));
    }
    Ok(Mode::Checked(brief))
}
