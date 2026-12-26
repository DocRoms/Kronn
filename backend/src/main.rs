use std::sync::Arc;
use tokio::sync::RwLock;

use kronn::{
    build_router,
    core::{config, mcp_scanner},
    db::Database,
    workflows::WorkflowEngine,
    AppState, DEFAULT_MAX_CONCURRENT_AGENTS,
};

// ─── Main ───────────────────────────────────────────────────────────────────

// A parent and its terminal children can all point at the same dirty checkout.
// Remember only explicit decisions to keep it during this boot. A successful
// removal still clears each run's own path, and errors can be retried.
async fn purge_unless_retained(
    retained: &mut std::collections::HashSet<(std::path::PathBuf, std::path::PathBuf)>,
    repo: &std::path::Path,
    workspace: &std::path::Path,
    purge: impl std::future::Future<Output = anyhow::Result<bool>>,
) -> anyhow::Result<bool> {
    let key = (repo.to_owned(), workspace.to_owned());
    if retained.contains(&key) {
        return Ok(false);
    }
    let removed = purge.await?;
    if !removed {
        retained.insert(key);
    }
    Ok(removed)
}

fn main() -> anyhow::Result<()> {
    // The crates below the top one call up through hooks: a provider left out
    // of the link must stop the server here, not fail a request later.
    let missing = kronn::missing_uplinks();
    anyhow::ensure!(
        missing.is_empty(),
        "this binary was linked without {}",
        missing.join(", ")
    );
    let args: Vec<String> = std::env::args().skip(1).collect();
    match kronn::core::cli_args::cli_action(&args) {
        kronn::core::cli_args::CliAction::Run => {}
        kronn::core::cli_args::CliAction::PrintVersion => {
            println!("kronn {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        kronn::core::cli_args::CliAction::PrintHelp => {
            println!("{}", kronn::core::cli_args::HELP);
            return Ok(());
        }
        kronn::core::cli_args::CliAction::CleanGitConfig => {
            let file = kronn::core::git_global_config::global_config_path()
                .ok_or_else(|| anyhow::anyhow!("cannot locate the global git config"))?;
            kronn::core::git_global_config::cleanup_interactive(
                &file,
                &mut std::io::stdin().lock(),
                &mut std::io::stdout(),
            )
            .map_err(anyhow::Error::msg)?;
            return Ok(());
        }
        kronn::core::cli_args::CliAction::Refuse(reason) => anyhow::bail!(reason),
    }
    // An operator-set KRONN_AUTH_TOKEN enables auth through the config, then
    // leaves this process's environment before any thread exists (removing a
    // variable is not thread-safe): children never inherit the admin token.
    let env_token = kronn::core::config::take_env_auth_token();
    // Same for the operator's raw key: kept in memory, never inherited.
    kronn::core::keyvault::take_env_kek();
    kronn::runtime_builder().build()?.block_on(run(env_token))
}

async fn run(env_token: Option<String>) -> anyhow::Result<()> {
    // Exactly ONE backend per data dir, taken before `config::load()` (which
    // may rewrite config.toml): a second process must not write anything.
    // Held for the whole process lifetime.
    let data_dir_lock = config::acquire_data_dir_lock()?;

    // Load config before tracing init so `debug_mode` can influence the
    // tracing filter's default level; `config::load()` logs no config text (kind and position only).
    // Also arms the process timezone and anti-hallucination mode, shared with the desktop boot.
    let mut app_config = kronn::load_startup_config().await?;

    // Initialize tracing — write to stdout (Docker best practice: stdout for
    // logs, stderr for panics) AND to the in-memory ringbuffer that the
    // Settings > Debug viewer reads via `GET /api/debug/logs`.
    //
    // Filter precedence:
    //   1. `RUST_LOG` env var if set AND non-empty (CLI `--debug` flag /
    //      `make start DEBUG=1` sets `RUST_LOG=kronn=debug,tower_http=debug`
    //      — always wins).
    //   2. `config.server.debug_mode = true` → default to `debug`.
    //   3. Default `info` (production-friendly).
    //
    // Bug 2026-04-15: docker-compose writes `RUST_LOG=${KRONN_RUST_LOG:-}`
    // which resolves to an EMPTY STRING (not unset) when `KRONN_RUST_LOG`
    // isn't defined. `try_from_default_env()` doesn't treat empty as
    // missing — it parses `""` into a filter that matches nothing, so
    // the debug_mode toggle and the log viewer silently died together.
    // Fix: treat whitespace-only `RUST_LOG` as "not set".
    let default_filter = if app_config.server.debug_mode {
        "kronn=debug,tower_http=debug"
    } else {
        "kronn=info,tower_http=info"
    };
    let filter_src = kronn::core::child_env::var("RUST_LOG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_filter.to_string());
    use tracing_subscriber::prelude::*;
    let env_filter = tracing_subscriber::EnvFilter::new(&filter_src);
    // Persistent log file in the data dir (append, no ANSI). Without it a
    // crash or watcher-kill is only diagnosable from the operator's
    // terminal scrollback. Best-effort: an unwritable data dir must not
    // block boot.
    let file_layer = kronn::core::config::config_dir()
        .ok()
        .and_then(|dir| {
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("kronn.log"))
                .ok()
        })
        .map(|file| {
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(std::sync::Arc::new(file))
        });
    tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stdout))
        .with(file_layer)
        .with(kronn::core::log_buffer::BufferLayer)
        .init();

    tracing::info!("tracing initialized — filter: {}", filter_src);
    tracing::info!("timezone: {}", kronn::core::timezone::current());
    kronn::core::config::warn_secrets_taken_from_env(env_token.is_some());

    tracing::info!("Kronn — Entering the grid...");
    if app_config.server.debug_mode {
        tracing::info!(
            "Debug mode is ON (config.server.debug_mode = true). To turn off: Settings UI or edit config.toml."
        );
    }
    let config_source = config::config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "<unknown>".into());
    tracing::info!("Config loaded from {}", config_source);

    // `KRONN_PORT` (a worker lane's own port) overrides the saved port for this
    // process only: `runtime_port` is never written back to config.toml.
    if let Some(port) = kronn::core::listen_guard::port_override(
        kronn::core::child_env::var("KRONN_PORT").ok().as_deref(),
    ) {
        app_config.server.runtime_port = Some(port);
    }
    let port = app_config.server.listening_port();
    // KT-1492: "Protect the Kronn vault from agents" (on unless the config says
    // otherwise): what a trust level grants runs without access to the data dir.
    kronn::core::trust_sandbox::set_protect_vault(app_config.server.protect_vault_from_agents);
    // Host binding priority:
    //   1. `KRONN_HOST` env — explicit opt-in (e.g. `KRONN_HOST=0.0.0.0` to
    //      expose a NATIVE instance on the LAN for the contacts / P2P feature,
    //      which otherwise binds 127.0.0.1 and is unreachable cross-machine).
    //   2. A real container → 0.0.0.0 so nginx can reach us.
    //   3. `config.server.host` (default 127.0.0.1 — localhost only).
    let requested_host = kronn::core::net_expose::resolve_bind_host(
        kronn::core::child_env::var("KRONN_HOST").ok().as_deref(),
        kronn::core::env::is_docker(),
        &app_config.server.host,
    );
    // KT-1596 — real container detection (KRONN_IN_DOCKER / /.dockerenv), NOT the
    // old KRONN_DATA_DIR proxy: a native install relocating its data dir must not
    // silently switch the guards to docker mode (where an unset KRONN_BIND reads
    // as "not exposed" even when the actual bind host is 0.0.0.0).
    let is_docker = kronn::core::env::is_docker();
    let kronn_bind = kronn::core::child_env::var("KRONN_BIND").ok();
    // KT-1596 — a requested exposure that nothing encrypts never serves the token
    // in clear: a native instance falls back to loopback and says so (Settings
    // shows why), Docker — whose publish is outside this process — refuses below.
    // There is no in-process TLS yet, hence `tls_enabled = false`.
    let boot_bind = kronn::core::net_expose::boot_bind(
        &requested_host,
        is_docker,
        kronn_bind.as_deref(),
        false,
        kronn::core::net_expose::proxy_declared_for(&app_config.server),
    );
    let host = boot_bind.bind_host.clone();
    // Record what we actually bound so the "Allow connections from other
    // devices" toggle can tell the UI whether a restart is still pending.
    kronn::core::net_expose::record_bound_host(&host);

    // Make the backend URL available to every child process we spawn —
    // the kronn-internal MCP bridge running inside the agent's child
    // process inherits this env var and calls back to the right port.
    // Pre-fix the script defaulted to :3140, which broke whenever the
    // backend ran on any other port (sandbox tests, custom configs).
    // We only set it when the operator hasn't already pinned a value
    // (Docker compose may inject the cluster-internal hostname).
    if kronn::core::child_env::var("KRONN_BACKEND_URL").is_err() {
        // Loopback is correct for both native and Docker: agents run
        // inside the same container/process tree as the backend, so
        // 127.0.0.1:<port> always reaches us. Nginx + cross-container
        // setups override this via the env.
        // The runtime runs: the overlay, never a live write.
        kronn::core::child_env::set_overlay_var(
            "KRONN_BACKEND_URL",
            format!("http://127.0.0.1:{}", port),
        );
    }

    // Open database
    // An error (disk too full for the pre-migration backup, a failed migration)
    // reaches the startup screen instead of panicking the backend thread.
    let database = Arc::new(
        Database::open()
            .map_err(|e| anyhow::anyhow!("Kronn could not open its database: {e:#}"))?,
    );
    tracing::info!(
        "Database opened at {}/kronn.db",
        config::config_dir().unwrap().display()
    );

    // Resolve the encryption key now that the DB is open — `config::load`
    // deliberately never mints one — then load the encrypted credentials. Runs
    // before the auth-token handling below, which reads the stored token.
    kronn::resolve_key_and_credentials(&mut app_config, &database, env_token).await?;
    // Before any request resolves a project's AI doc folder (KT-263).
    kronn::arm_docs_locations(&database).await?;

    let max_agents = if app_config.server.max_concurrent_agents > 0 {
        app_config.server.max_concurrent_agents
    } else {
        DEFAULT_MAX_CONCURRENT_AGENTS
    };

    // Log auth status
    if app_config.server.auth_token.is_some() {
        tracing::info!("API authentication enabled (Bearer token)");
    } else {
        tracing::warn!("API authentication disabled — API is open to anyone on the network");
    }

    // Security guard (0.8.11) — refuse to start when the operator exposed the
    // instance to the LAN but left the API unauthenticated. Secure-by-default:
    // a fresh `docker compose up` publishes on 127.0.0.1 (see docker-compose.yml
    // `KRONN_BIND`), so this never fires for the standard install. Exposing to
    // the LAN then requires a token, auth, or an explicit risk acknowledgment.
    let ack_insecure = kronn::core::child_env::var("KRONN_ALLOW_INSECURE_LAN")
        .map(|v| matches!(v.trim(), "1" | "true" | "yes"))
        .unwrap_or(false);
    if let Some(msg) = kronn::core::net_expose::insecure_lan_boot_error(
        boot_bind.reachable_from_network,
        app_config.server.auth_enabled,
        app_config.server.auth_token_or_lock(),
        ack_insecure,
    ) {
        tracing::error!("{msg}");
        return Err(anyhow::anyhow!(msg));
    }
    // KT-1596 — Docker cannot fall back to loopback (the publish is outside this
    // process), so a plain-HTTP publish with no declared proxy ends startup there.
    if let Some(msg) = boot_bind.fatal.as_deref() {
        tracing::error!("{msg}");
        return Err(anyhow::anyhow!(msg.to_string()));
    }
    if let Some(notice) = boot_bind.notice() {
        tracing::warn!("{notice}");
    }

    // KT-619 — an operator who lost the admin secret asks for a new one by
    // creating `recover-admin-secret` in the private directory; this honours it
    // and consumes it. Runs BEFORE the bootstrap below so a recovery on an
    // install that never bootstrapped delivers once, not twice.
    //
    // Never fatal, and never silent: a refused recovery leaves the request in
    // place for the next boot.
    match database
        .with_conn(kronn::core::operator_secret::recover_if_requested)
        .await
    {
        Ok(Some(path)) => tracing::warn!(
            "Recovery request honoured: a NEW publication admin secret was written to {} — the previous one no longer authenticates",
            path.display()
        ),
        Ok(None) => {}
        Err(error) => tracing::error!(
            "Publication admin secret recovery failed ({error}); the request file was left in place"
        ),
    }

    // KT-619 — mint the publication bootstrap on a fresh install, so the
    // operator finds it without being told to run anything. Idempotent: a
    // second boot sees the row and does nothing.
    //
    // The PATH is logged, never the secret. A failure here is not fatal: no
    // secret means no important card can be published, which is the fail-closed
    // state the contract already describes — refusing to start would be worse.
    match database
        .with_conn(kronn::core::operator_secret::ensure_bootstrap)
        .await
    {
        Ok(Some(path)) => tracing::info!(
            "Publication bootstrap written to {} — enrol a credential in Settings to publish important cards",
            path.display()
        ),
        Ok(None) => {}
        Err(error) => tracing::warn!(
            "Publication bootstrap unavailable ({error}); important cards cannot be published until it exists"
        ),
    }

    // Before any launch: which projects hand their agents a GitHub token (D2).
    match kronn::core::github_connection::load_grants(
        &database,
        app_config.encryption_secret.as_deref(),
    )
    .await
    {
        Ok(n) => tracing::info!("GitHub connections loaded: {n} connected project(s)"),
        Err(e) => tracing::error!("GitHub connections not loaded (no agent gets a token): {e}"),
    }

    match kronn::bootstrap_external_api_connections(&database, &mut app_config).await {
        Ok(true) => {
            if let Err(e) = config::save(&app_config).await {
                tracing::error!("External API runtime configuration reconciliation failed: {e}");
            }
        }
        Ok(false) => {}
        Err(e) => tracing::error!("External API connection backfill failed: {e}"),
    }

    match kronn::bootstrap_access_levels(&database, &app_config).await {
        Ok(0) => {}
        Ok(written) => tracing::info!("Access levels carried from the agent switches: {written}"),
        Err(e) => tracing::error!("Access level migration failed: {e}"),
    }

    if let Err(e) =
        kronn::core::model_catalog::migrate_hardcoded_catalog_once(&database, &app_config).await
    {
        tracing::error!("Model catalog migration failed: {e}");
    }

    // KT-1030: Kronn's default todo board, installed once.
    kronn::core::default_todo::install_on_boot(&database, &app_config.language).await;

    // Build state via the shared factory — keep both mains in sync when
    // new runtime fields are added to AppState (see lib.rs doc).
    let config_arc = Arc::new(RwLock::new(app_config));
    let state =
        AppState::new_defaults(config_arc, database, max_agents).with_data_dir_lock(data_dir_lock);

    // Fire up the kronn-docs sidecar in the background — its start is
    // best-effort (graceful skip if deps are missing) so we don't block
    // the backend boot on it.
    {
        let sc = state.docs_sidecar.clone();
        tokio::spawn(async move { sc.start().await });
    }

    // B6 — webhook the runs the PREVIOUS process died holding (flipped to
    // Interrupted by the boot reconcile). The engine-spawn tail can never
    // notify these; without this, "cron died at 6am" stays silent — the
    // exact case the failure webhook exists for. Best-effort, bounded.
    {
        let st = state.clone();
        tokio::spawn(async move {
            kronn::core::run_notify::notify_boot_interrupted(&st).await;
        });
    }

    // Workflow engine gets a clone of the state so it can spawn runs that
    // need full access (batch fan-out, ws broadcasts, agent semaphore).
    let workflow_engine = Arc::new(WorkflowEngine::new(state.clone()));

    // ── Orphan scan (workflow_runs) ─────────────────────────────────────────
    // Superseded by the boot reconcile in `Database::open_path` (0.8.11 B5):
    // zombies are flipped to `Interrupted` there — the terminal state the UI,
    // the duration averages, and the failure webhook all expect. The legacy
    // UPDATE here marked them `Failed` AFTER that reconcile (so it always
    // matched 0 rows) and would have mislabeled + bypassed the boot
    // notification if it ever fired. Kept as an assertion-style probe only.
    match state
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM workflow_runs WHERE status IN ('Running', 'Pending')",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(Into::into)
        })
        .await
    {
        Ok(0) => tracing::info!("Orphan scan: nothing to clean up (boot reconcile already ran)"),
        Ok(n) => tracing::warn!(
            target: "kronn::invariant",
            "Orphan scan: {n} workflow_runs still Running/Pending AFTER the boot reconcile — \
             this should be impossible, investigate db::open_path ordering"
        ),
        Err(e) => tracing::warn!("Orphan scan probe failed: {}", e),
    }

    // ── Plugins ───────────────────────────────────────────────────────────
    // Catalogue rows re-mirrored (a plugin configured before a registry
    // enrichment sees it without « Refresh registry »), hashes, the seal of the
    // launches stored before approvals, then every CLI file: the desktop runs
    // the same function (KT-2355).
    let secret = state.config.read().await.encryption_secret.clone();
    mcp_scanner::prepare_plugins_in(&state.db, secret).await;

    // KT-1750 — the commit identity and sign-off each project card set, before the
    // first worker commit or merge of this boot reads them.
    match state
        .db
        .with_read_conn(kronn::db::projects::list_projects)
        .await
    {
        Ok(projects) => {
            for project in projects {
                if let Some(workspace) = project.workspace {
                    kronn::core::commit_policy::register_project(
                        &kronn::core::scanner::resolve_host_path(&project.path),
                        &workspace.commit,
                    );
                }
            }
        }
        Err(e) => tracing::warn!("project commit settings not loaded: {e}"),
    }

    // Durable agent-dispatch recovery runs before the legacy awaiting scan.
    // A Running row means the process died mid-turn; return it to Pending so
    // the worker can either resume execution or observe an already-persisted
    // KT-373 — publish the disk thresholds before anything can provision, so a
    // configured floor applies to the very first worktree of this boot.
    {
        let config = state.config.read().await;
        kronn::core::worktree::set_disk_thresholds(
            config.server.disk_warning_gib,
            config.server.disk_critical_gib,
        );
        kronn::core::disk_usage::set_disk_policy(
            config.server.disk_launch_min_free_gib,
            config.server.disk_sweep_idle_hours,
        );
        kronn::core::disk_usage::set_stalled_build_days(config.server.disk_stalled_build_days);
        kronn::core::disk_usage::set_worktree_caps(
            config.server.disk_worktree_warn_count,
            config.server.disk_worktree_warn_gib,
        );
        // KT-1438 — the lane-seed switches, before the first worktree of this boot.
        kronn::core::task_worker_lane_seeds::set_seed_policy(
            config.server.lane_seeds_copy_enabled,
            config.server.lane_seeds_adopt_suggested,
        );
        // KT-1633 — the background-priority switch, before the first worker of this boot.
        kronn::core::background_priority::set_enabled(config.workers.background_priority);
        // KT-1718 — the shell limits of a Claude task worker, before the first one.
        kronn::core::task_worker_env::set_bash_timeouts(&config.workers);
        kronn::core::worktree::set_os_junk_patterns(&config.workers.os_junk_patterns);
        // KT-2084 — the build outputs a discussion delete never counts as work.
        kronn::core::worktree::set_regenerable_outputs(&config.server.regenerable_outputs);
        // KT-1750 — the commit identity and sign-off every project inherits.
        kronn::core::commit_policy::set_global_settings(&config.workers.commit);
        // KT-1748 — the managed worktree roots, before the first launch of this boot.
        kronn::core::worktree::set_global_managed_worktree_roots(&config.workers);
        // KT-1742 — how lanes are warmed: the global entry now, each project's own
        // below, before the first lane of this boot.
        kronn::core::task_worker_lane_settings::set_global(&config.workers.lane_warm);
        // KT-2129 — the longest a validation or Exec command may run.
        kronn::core::task_worker_lane_settings::set_global_validation_ceiling(&config.workers);
    }
    // KT-1751 fourth review — every project registered and its lane entry
    // published, shared with the desktop boot.
    let lane_warm = state.config.read().await.workers.lane_warm.clone();
    if let Err(error) = kronn::arm_lane_settings(&state.db, &lane_warm).await {
        tracing::warn!("project lane settings not loaded: {error}");
    }
    // KT-1633 — ask the host once whether its priority launcher runs, off the
    // async path, before recovery can dispatch a worker. A spawn only reads the answer.
    kronn::core::background_priority::check_launcher_at_boot().await;
    // reply without spending tokens twice.
    match state
        .db
        .with_conn(kronn::db::agent_dispatch::recover_after_restart)
        .await
    {
        Ok(recovery)
            if recovery.requeued > 0
                || recovery.cancelled_workflow_children > 0
                || recovery.superseded > 0
                || recovery.finished_executions > 0 =>
        {
            tracing::warn!(
                "Agent dispatch recovery: requeued {} ordinary job(s), cancelled {} child job(s) whose workflow owner was interrupted, retired {} job(s) the room had already moved past, cancelled {} job(s) of finished executions",
                recovery.requeued,
                recovery.cancelled_workflow_children,
                recovery.superseded,
                recovery.finished_executions
            )
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("Agent dispatch recovery failed: {error}"),
    }
    match state
        .db
        .with_conn(kronn::db::agent_jobs::recover_after_restart)
        .await
    {
        Ok(requeued) if requeued > 0 => tracing::warn!(
            "Agent resume recovery: requeued {requeued} backend-owned job(s) interrupted by restart"
        ),
        Ok(_) => {}
        Err(error) => tracing::warn!("Agent resume recovery failed: {error}"),
    }

    // KT-2084 — a Kronn stopped mid-judgement left its private copy of a git state
    // behind: removed before the first judgement of this boot.
    let snapshots = kronn::core::lane_git::snapshot::sweep_leftovers();
    if snapshots > 0 {
        tracing::info!(snapshots, "git snapshots of an earlier run removed");
    }
    // 0.11.0 (KT-322) — reconcile the orchestration tree before the dispatcher
    // can claim recovered worker jobs. Every in-flight execution is first made
    // visibly Interrupted, then classified against its durable lineage and the
    // real Git refs. Managed workspaces orphaned by FK SET NULL are collected
    // only when their checkout is provably ours and clean.
    // Resumes that can replay validations or rebuild a candidate are only
    // collected here; they start once the listener is bound.
    let orchestration_recovery = kronn::api::orchestration::reconcile_at_boot(&state).await;
    if orchestration_recovery.interrupted > 0
        || orchestration_recovery.worker_sessions_stopped > 0
        || !orchestration_recovery.deferred_resumes.is_empty()
        || orchestration_recovery.orphan_workspaces_removed > 0
        || orchestration_recovery.orphan_lane_targets_removed > 0
        || !orchestration_recovery.errors.is_empty()
    {
        tracing::warn!(
            interrupted = orchestration_recovery.interrupted,
            worker_sessions_stopped = orchestration_recovery.worker_sessions_stopped,
            classified = orchestration_recovery.classified,
            resumed_or_parked = orchestration_recovery.resumed_or_parked,
            deferred = orchestration_recovery.deferred_resumes.len(),
            orphans_removed = orchestration_recovery.orphan_workspaces_removed,
            orphans_preserved = orchestration_recovery.orphan_workspaces_preserved,
            lane_targets_removed = orchestration_recovery.orphan_lane_targets_removed,
            lane_targets_preserved = orchestration_recovery.orphan_lane_targets_preserved,
            lane_target_bytes = orchestration_recovery.orphan_lane_target_bytes,
            lane_targets_unmarked = orchestration_recovery.lane_targets_unmarked,
            errors = ?orchestration_recovery.errors,
            "Task orchestration boot reconciliation completed"
        );
    }
    // KT-1649 — a dependency fetch's scratch project is removed when its step
    // ends, but a killed backend never ran that: sweep what it left.
    if let Ok(root) = kronn::core::task_worker_dep_fetch::scratch_root() {
        let swept = kronn::core::task_worker_dep_fetch::sweep_stale_scratch(&root);
        if swept > 0 {
            tracing::info!(
                swept,
                "dependency fetch scratch projects of an earlier run removed"
            );
        }
    }
    // KT-1318 — the boot pass above is not enough on a host that stays up for
    // weeks: orphaned lane build dirs are swept periodically as well.
    kronn::api::disk::spawn_periodic_sweep(state.db.clone());
    // KT-1256 — the lane-target sweep's readable view: what boot removed, what
    // it would remove, what it kept and which `target/wt-*` are not Kronn's.
    for line in &orchestration_recovery.lane_target_report {
        tracing::info!("lane targets: {line}");
    }
    kronn::api::orchestration::start_resilience_watchdog(state.clone());
    kronn::api::orchestration::start_merge_sweep(state.clone());
    kronn::api::orchestration::overlaps::start(state.clone());
    kronn::core::pull_request_ci::start(state.clone());
    // KT-2225 — after the boot reconcile: every in-flight row it left is driven.
    kronn::api::orchestration::start_undriven_integration_sweep(state.clone());

    // KT-289 — remove checkout directories left discoverable by terminal runs
    // from an earlier process. Run this after dispatch recovery: children owned
    // by an interrupted workflow have now been cancelled, so a terminal parent
    // whose final durable reader disappeared during recovery can be purged on
    // this boot instead of remaining visible until the next one. Interrupted
    // runs themselves remain evidence/resumable and are deliberately excluded.
    // KT-2088 — a Failed run resumable from its failed step keeps its worktree
    // and what the resume needs for the same lifetime as an Interrupted one;
    // past it, released here, its worktree goes with the purge below.
    let resumable_ttl_days = state
        .config
        .read()
        .await
        .server
        .interrupted_worktree_ttl_days;
    let expired =
        kronn::workflows::failed_resume::expire(&state.db, resumable_ttl_days, chrono::Utc::now())
            .await;
    if expired > 0 {
        tracing::info!(
            expired,
            ttl_days = resumable_ttl_days,
            "Failed runs no longer resumable from their failed step released"
        );
    }
    let cleanup_candidates = state
        .db
        .with_conn(kronn::db::workflows::terminal_workspace_cleanup_candidates)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!("Terminal workflow worktree scan failed: {error}");
            Vec::new()
        });
    let mut retained = std::collections::HashSet::new();
    for candidate in cleanup_candidates {
        let repo_path = kronn::core::scanner::resolve_host_path(&candidate.project_path);
        let workspace_path = kronn::core::scanner::resolve_host_path(&candidate.workspace_path);
        let managed_root = repo_path.join(".kronn").join("worktrees");
        let is_managed =
            workspace_path.starts_with(&managed_root) && workspace_path != managed_root;
        let purged = if !workspace_path.exists() {
            true
        } else if !is_managed {
            tracing::warn!(
                run_id = %candidate.run_id,
                path = %workspace_path.display(),
                "refusing to purge terminal workflow path outside .kronn/worktrees"
            );
            false
        } else {
            match purge_unless_retained(
                &mut retained,
                &repo_path,
                &workspace_path,
                kronn::workflows::workspace::Workspace::purge_terminal_checkout(
                    &repo_path,
                    &workspace_path,
                ),
            )
            .await
            {
                Ok(removed) => removed,
                Err(error) => {
                    tracing::warn!(
                        run_id = %candidate.run_id,
                        path = %workspace_path.display(),
                        "terminal workflow worktree purge failed: {error}"
                    );
                    false
                }
            }
        };
        if purged {
            let run_id = candidate.run_id;
            let persisted_path = candidate.workspace_path;
            if let Err(error) = state
                .db
                .with_conn(move |conn| {
                    kronn::db::workflows::mark_workspace_cleaned(conn, &run_id, &persisted_path)
                })
                .await
            {
                tracing::warn!("failed to clear purged workflow workspace path: {error}");
            }
        }
    }

    // KT-798 — an Interrupted run nobody resumed within its lifetime gives its
    // worktree back; dirty checkouts stay and unintegrated commits keep a branch.
    let interrupted_ttl_days = state
        .config
        .read()
        .await
        .server
        .interrupted_worktree_ttl_days;
    let reclaimed = kronn::workflows::interrupted_worktrees::reclaim_stale_interrupted_worktrees(
        &state.db,
        interrupted_ttl_days,
        chrono::Utc::now(),
    )
    .await;
    if reclaimed != Default::default() {
        tracing::info!(
            reclaimed = reclaimed.reclaimed,
            preserved_branches = reclaimed.preserved_branches,
            kept_dirty = reclaimed.kept_dirty,
            kept_other = reclaimed.kept_other,
            ttl_days = interrupted_ttl_days,
            "Interrupted workflow worktree reclamation completed"
        );
    }

    // KT-910 — artifacts directories of runs that ended or no longer exist.
    let swept =
        kronn::workflows::run_artifacts::sweep(&state.db, interrupted_ttl_days, chrono::Utc::now())
            .await;
    if swept > 0 {
        tracing::info!(swept, "Run artifacts directories removed");
    }

    // KT-2100 — registrations made before Kronn locked its own are locked now,
    // before the prune below runs git on them. KT-2157 — only those Kronn records.
    let registrations = kronn::workflows::workspace::sweep_kronn_registrations(&state.db).await;
    if registrations.locked > 0 || !registrations.findings.is_empty() {
        tracing::warn!(
            locked = registrations.locked,
            released = registrations.released,
            findings = ?registrations.findings,
            "Kronn worktree registrations swept"
        );
    }
    // Checkouts deleted without git (or nested inside a removed run worktree)
    // leave admin entries that slow every `git worktree` call.
    let pruned = kronn::workflows::workspace::prune_orphan_worktrees(&state.db).await;
    if pruned > 0 {
        tracing::info!(pruned, "Orphan Kronn worktree entries pruned");
    }

    // Partial-response recovery — agents whose `full_response` was being
    // checkpointed into discussions.partial_response when the previous
    // process died. Convert each into an Agent message with an "interrupted"
    // footer so the user sees what was thought instead of a silent gap.
    //
    // Broadcast PartialResponseRecovered over the WS so any already-connected
    // frontend refetches the affected discs and shows the recovered messages
    // immediately — without this, a user who reopens the app before the
    // recovery finishes and retypes their prompt ends up with two agent
    // responses on the same disc (the recovered one + the new run).
    let recovered = state
        .db
        .with_conn(kronn::db::discussions::recover_partial_responses)
        .await;
    match recovered {
        Ok(ids) if !ids.is_empty() => {
            tracing::warn!(
                "Partial-response recovery: {} discussion(s) had in-flight agent output \
                 from a previous process, saved as Agent messages with footer",
                ids.len()
            );
            let _ = state
                .ws_broadcast
                .send(kronn::models::WsMessage::PartialResponseRecovered {
                    discussion_ids: ids,
                });
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("Partial-response recovery failed: {}", e),
    }

    // Boot reconcile n°3, AFTER partial recovery. Catches the work
    // the other two reconciles miss: an agent run that was OWED (a queued batch
    // child, or a human message whose auto-reply never spawned) and was
    // orphaned by the restart before producing any durable trace. It marks
    // them interrupted (a notice message) — it NEVER re-spawns, because an
    // interruption may be deliberate (the user shut the machine). Runs after
    // recovery so a disc whose partial was just turned into an Agent message is
    // correctly seen as answered and skipped.
    let awaiting = state
        .db
        .with_conn(kronn::db::discussions::reconcile_awaiting_agents)
        .await;
    match awaiting {
        Ok(ids) if !ids.is_empty() => {
            tracing::warn!(
                "Awaiting-agent reconcile: {} discussion(s) were owed an agent run that never \
                 started before the restart — marked interrupted (not re-spawned)",
                ids.len()
            );
            let _ = state
                .ws_broadcast
                .send(kronn::models::WsMessage::AgentRunsInterrupted {
                    discussion_ids: ids,
                });
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("Awaiting-agent reconcile failed: {}", e),
    }

    kronn::api::discussions::start_agent_dispatcher(state.clone());
    kronn::api::agent_jobs::start_agent_resume_runner(state.clone());

    // KT-984 — run retention runs as a periodic, chunked task, never at boot.
    kronn::core::run_retention::spawn(state.db.clone(), state.config.clone());
    // KT-2141 — drop what interrupted database copies left behind.
    kronn::core::backup_files::spawn_boot_sweep(state.db.path().clone());

    match state
        .db
        .with_conn(|conn| {
            kronn::db::execution_variable_snapshots::purge_expired(conn, chrono::Utc::now())
        })
        .await
    {
        Ok(0) => {}
        Ok(count) => tracing::info!("Purged {count} expired execution-variable snapshot(s)"),
        Err(error) => tracing::warn!("Execution-variable snapshot purge failed: {error}"),
    }
    purge_settled_worker_launches(&state.db).await;
    // Expiry is enforced continuously as well as at boot. Reveals and runtime
    // loads already reject expired rows; this bounded sweep irreversibly drops
    // ciphertext without extending retention on reads.
    {
        let purge_db = state.db.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
            interval.tick().await;
            loop {
                interval.tick().await;
                match purge_db
                    .with_conn(|conn| {
                        kronn::db::execution_variable_snapshots::purge_expired(
                            conn,
                            chrono::Utc::now(),
                        )
                    })
                    .await
                {
                    Ok(0) => {}
                    Ok(count) => {
                        tracing::info!("Purged {count} expired execution-variable snapshot(s)")
                    }
                    Err(error) => {
                        tracing::warn!("Execution-variable snapshot purge failed: {error}")
                    }
                }
                purge_settled_worker_launches(&purge_db).await;
            }
        });
    }

    // Auto-discover and import API keys from agent config files (~/.vibe/.env, ~/.codex/auth.json, etc.)
    // Skipped while the credential store is locked: they would go to config.toml in clear.
    if kronn::core::credential_store::refuse_credential_change().is_ok() {
        let discovered = kronn::core::key_discovery::discover_keys().await;
        // Adopted only once saved: a failed save never leaves unsaved keys live.
        let mut live = state.config.write().await;
        let mut config = live.clone();
        let mut imported = 0u32;
        for dk in discovered {
            if !config.tokens.keys.iter().any(|k| k.value == dk.value) {
                let is_first = !config.tokens.keys.iter().any(|k| k.provider == dk.provider);
                config.tokens.keys.push(kronn::models::ApiKey {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: dk.suggested_name.clone(),
                    provider: dk.provider,
                    value: dk.value,
                    active: is_first,
                });
                imported += 1;
            }
        }
        if imported > 0 {
            match config::save(&config).await {
                Ok(_) => {
                    *live = config;
                    tracing::info!("Auto-imported {} API key(s) from agent configs", imported)
                }
                Err(e) => tracing::error!(
                    "Found {} API key(s) in agent configs but saving them FAILED: {e:#}; none \
                     was imported",
                    imported
                ),
            }
        }
    }

    // KT-819 A4 — a project installed before KT-841 still carries the "FIRST-RUN
    // TASK" block in the docs entry file every agent reads, until an audit runs.
    // At boot no audit holds a project's docs, so it is retired here.
    // The project list is read first and the connection released: the file I/O
    // below never holds the single DB connection.
    {
        let db = state.db.clone();
        match db.with_conn(kronn::db::projects::list_projects).await {
            Ok(projects) => {
                let cleanup = tokio::task::spawn_blocking(move || {
                    for p in &projects {
                        let resolved = kronn::core::scanner::resolve_host_path(&p.path);
                        match kronn::core::scanner::retire_legacy_bootstrap_block(&resolved) {
                            Ok(true) => tracing::info!(
                                "Removed the legacy bootstrap instruction from the docs entry of {}",
                                p.name
                            ),
                            Ok(false) => {}
                            Err(e) => tracing::warn!(
                                "Legacy bootstrap instruction kept in {}: {e}",
                                p.name
                            ),
                        }
                    }
                })
                .await;
                if let Err(e) = cleanup {
                    tracing::warn!("Legacy bootstrap cleanup failed: {}", e);
                }
            }
            Err(e) => tracing::warn!("Legacy bootstrap cleanup failed: {}", e),
        }
    }

    // Keep .kronn/ out of git status in all projects (local exclude, never .gitignore)
    // (retroactive fix — also migrates old .kronn-tmp/ and .kronn-worktrees/ patterns)
    {
        let db = state.db.clone();
        if let Err(e) = db
            .with_conn(|conn| {
                let projects = kronn::db::projects::list_projects(conn)?;
                for p in &projects {
                    let resolved = kronn::core::scanner::resolve_host_path(&p.path);
                    if resolved.join(".kronn").exists()
                        || resolved.join(".kronn-tmp").exists()
                        || resolved.join(".kronn-worktrees").exists()
                    {
                        mcp_scanner::ensure_local_exclude(&p.path, ".kronn/");
                    }
                }
                Ok(())
            })
            .await
        {
            tracing::warn!("Gitignore startup fix failed: {}", e);
        }
    }

    // Migrate worktrees from /data/workspaces/ to .kronn/worktrees/ inside each repo
    {
        let db = state.db.clone();
        if let Err(e) = db.with_conn(|conn| {
            let projects = kronn::db::projects::list_projects(conn)?;
            let discussions = kronn::db::discussions::list_discussions(conn)?;

            for disc in &discussions {
                let old_path = match &disc.workspace_path {
                    Some(p) if p.starts_with("/data/workspaces/") => p.clone(),
                    _ => continue,
                };
                let branch = match &disc.worktree_branch {
                    Some(b) => b.clone(),
                    None => continue,
                };
                let project = match projects.iter().find(|p| Some(&p.id) == disc.project_id.as_ref()) {
                    Some(p) => p,
                    None => continue,
                };

                let resolved = kronn::core::scanner::resolve_host_path(&project.path);
                let repo_path = std::path::Path::new(&resolved);

                match kronn::core::worktree::reattach_worktree(
                    repo_path, &project.name, &disc.title, &branch,
                ) {
                    Ok(info) => {
                        let _ = kronn::db::discussions::update_discussion_workspace(
                            conn, &disc.id, &info.path, &info.branch,
                        );
                        tracing::info!(
                            "Migrated worktree for discussion '{}': {} -> {}",
                            disc.title, old_path, info.path
                        );
                    }
                    Err(e) => {
                        tracing::warn!(
                            "Failed to migrate worktree for '{}': {} — clearing stale path",
                            disc.title, e
                        );
                        // Clear stale path so it doesn't keep failing
                        let _ = conn.execute(
                            "UPDATE discussions SET workspace_path = NULL, worktree_branch = NULL WHERE id = ?1",
                            rusqlite::params![disc.id],
                        );
                    }
                }
            }
            Ok(())
        }).await {
            tracing::warn!("Worktree migration failed: {}", e);
        }
    }

    // Start workflow engine in background
    let engine = workflow_engine.clone();
    tokio::spawn(async move { engine.start().await });

    // 0.10.0 — Continual Learning staleness sweep (hourly). Spawn mirrored in
    // desktop/src-tauri/src/main.rs — the feature is in the lib, the spawn is
    // per-binary.
    let learning_sweep = std::sync::Arc::new(kronn::core::learning_sweep::LearningSweep::new(
        state.db.clone(),
    ));
    tokio::spawn(async move { learning_sweep.start().await });

    // KT-1692 — probe every API connection's token at start and once a day, so
    // an expired or revoked one is flagged before a workflow needs it.
    kronn::core::token_checks::spawn_scheduler(state.clone());

    // 0.8.11 (B6) — periodic DB backup (default every 24h, keep 7). Targets
    // KRONN_BACKUP_DIR (a host-mounted dir outside the data volume) when set;
    // KRONN_BACKUP_INTERVAL_HOURS=0 disables it entirely.
    if let Some(backup_scheduler) = kronn::core::backup::BackupScheduler::from_env(state.db.clone())
    {
        tokio::spawn(async move { backup_scheduler.start().await });
    }

    // Start WebSocket client manager (outbound connections to contacts)
    let ws_state = state.clone();
    tokio::spawn(async move { kronn::core::ws_client::run(ws_state).await });

    // Media generation worker. Reclaims first: a job left `running` by a
    // killed process is already generating and already billed, so it must
    // resume polling instead of being abandoned or paid for twice.
    let media_state = state.clone();
    tokio::spawn(async move { kronn::agents::media_runner::run_loop(media_state).await });

    // KT-915 — render the resources of every project ahead of its first
    // listing, and again after they are edited. Its own task, low priority: it
    // never delays the boot nor a request, and stops with the server. Mirrored
    // in desktop/src-tauri/src/main.rs (feature in the lib, spawn per-binary).
    let prewarm = kronn::api::projects::resource_prewarm::Prewarm::start(state.db.clone());
    let stop_prewarm = prewarm.shutdown_token();

    // Build router
    let deferred_resume_state = state.clone();
    let frontend_dist = frontend_dist_dir(
        kronn::core::child_env::var("KRONN_FRONTEND_DIST")
            .ok()
            .as_deref(),
    );
    let frontend_service = frontend_dist
        .as_deref()
        .map(|dist| kronn::api::live_pages::serve_app_documents(dist, state.clone()));
    let mut app = build_router(state);
    if let (Some(dist), Some(service)) = (frontend_dist.as_deref(), frontend_service) {
        // Same mount as the desktop's embedded server: /api/* → API, the rest → the UI.
        tracing::info!("Serving the built UI from {}", dist.display());
        if let Some(problem) = frontend_dist_problem(dist) {
            tracing::warn!("{problem}");
        }
        app = axum::Router::new().merge(app).fallback_service(service);
    }

    // Start server
    let addr = format!("{}:{}", host, port);
    tracing::info!("Listening on {}", addr);

    // Banner entry URL. `kronn start-dev` exports KRONN_DEV_UI_URL (the Vite
    // dev UI): in native dev THIS port serves the API only, so the banner must
    // point at the UI. Without the override — Docker (the gateway serves the UI
    // on this port) or a bare backend — it shows the backend address as before.
    let backend_url = format!("http://{}:{}", host, port);
    let dev_ui = kronn::core::child_env::var("KRONN_DEV_UI_URL")
        .ok()
        .filter(|s| !s.is_empty());
    let entry = banner_entry_url(&backend_url, dev_ui.as_deref());

    println!();
    println!("  ╔═══════════════════════════════════════╗");
    println!("  ║                                       ║");
    println!("  ║   K R O N N   v{:<23}║", env!("CARGO_PKG_VERSION"));
    println!("  ║   ─────────────────                   ║");
    println!("  ║   Entering the grid...                ║");
    println!("  ║                                       ║");
    println!("  ║   → {:<32}║", entry);
    println!("  ║   Agents: max {} concurrent          ║", max_agents);
    println!("  ║                                       ║");
    println!("  ╚═══════════════════════════════════════╝");
    println!();
    if let Some(ref ui) = dev_ui {
        println!("  Native dev — open the UI at {}", osc8_link(ui));
        println!("  ({} is the API only, not the UI.)", backend_url);
        println!();
    }

    if let Err(refusal) = kronn::core::listen_guard::refuse_if_port_served(&host, port) {
        tracing::error!("{refusal}");
        anyhow::bail!(refusal);
    }
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    kronn::api::orchestration::spawn_deferred_boot_resumes(
        deferred_resume_state,
        orchestration_recovery.deferred_resumes,
    );

    kronn::core::peer_links::start_accepting_requests();
    // Graceful shutdown: wait for SIGTERM/SIGINT, then let in-flight requests finish
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        stop_prewarm.cancel();
    })
    .await;
    // The warm-up leaves between two resources: wait for it to, whether the
    // server stopped or failed, rather than cut a rendering short.
    prewarm.stop().await;
    served?;

    tracing::info!("Kronn — Shutdown complete.");
    Ok(())
}

/// KT-2118 — the worker launches settled past their retention go, at boot and hourly.
async fn purge_settled_worker_launches(db: &kronn::db::Database) {
    match db
        .with_conn(|conn| kronn::db::worker_processes::prune_settled(conn, chrono::Utc::now()))
        .await
    {
        Ok(0) => {}
        Ok(count) => tracing::info!("Purged {count} settled worker launch record(s)"),
        Err(error) => tracing::warn!("Settled worker launch purge failed: {error}"),
    }
}

/// The built frontend a headless `kronn` serves next to its API, when
/// `KRONN_FRONTEND_DIST` names one. Unset or empty: API only, as before. The
/// Windows end-to-end job opens the UI through this, the way the desktop does.
fn frontend_dist_dir(value: Option<&str>) -> Option<std::path::PathBuf> {
    value
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
}

/// Why a named `KRONN_FRONTEND_DIST` would serve nothing: a typo, or a frontend
/// that was never built, would otherwise only show as a blank page and 404s.
fn frontend_dist_problem(dist: &std::path::Path) -> Option<String> {
    if dist.join("index.html").is_file() {
        return None;
    }
    Some(format!(
        "KRONN_FRONTEND_DIST={} has no index.html: the UI will not load (is it the built `frontend/dist`?)",
        dist.display()
    ))
}

/// URL shown in the startup banner's "→" line. Returns the dev-UI override when
/// it is set and non-empty (`kronn start-dev` exports KRONN_DEV_UI_URL — in
/// native dev the listen port serves the API only), otherwise the backend
/// address (Docker, where the gateway serves the UI on this port, or a bare
/// backend with no separate UI server).
fn banner_entry_url(backend_url: &str, dev_ui: Option<&str>) -> String {
    match dev_ui {
        Some(ui) if !ui.is_empty() => ui.to_string(),
        _ => backend_url.to_string(),
    }
}

/// Wrap `url` in an OSC 8 terminal hyperlink so it's clickable (iTerm2,
/// Terminal.app, WezTerm, kitty, VS Code…) — but only when stdout is a real
/// terminal. Piped/redirected output (logs, CI) gets the plain URL so no escape
/// bytes leak into files.
fn osc8_link(url: &str) -> String {
    use std::io::IsTerminal;
    osc8(url, std::io::stdout().is_terminal())
}

/// Pure core of [`osc8_link`] — split out so the escape construction is unit
/// testable without a TTY. `tty=false` returns the bare URL.
fn osc8(url: &str, tty: bool) -> String {
    if tty {
        // ESC ] 8 ; ; <url> ST <url> ESC ] 8 ; ; ST   (ST = ESC \)
        format!("\x1b]8;;{url}\x1b\\{url}\x1b]8;;\x1b\\")
    } else {
        url.to_string()
    }
}

/// Wait for SIGTERM or SIGINT (Ctrl+C / Docker stop).
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("Failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => tracing::info!("Received Ctrl+C, shutting down gracefully..."),
        _ = terminate => tracing::info!("Received SIGTERM, shutting down gracefully..."),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn terminal_cleanup_skips_only_checkouts_retained_during_this_boot() {
        use std::path::Path;

        let mut retained = std::collections::HashSet::new();
        let repo = Path::new("repo");
        let workspace = Path::new("repo/.kronn/worktrees/shared");
        let other = Path::new("repo/.kronn/worktrees/other");
        assert!(
            !purge_unless_retained(&mut retained, repo, workspace, async { Ok(false) })
                .await
                .unwrap()
        );
        assert!(
            !purge_unless_retained(&mut retained, repo, workspace, async {
                panic!("inspected twice")
            })
            .await
            .unwrap()
        );
        assert!(
            purge_unless_retained(&mut retained, repo, other, async { Ok(true) })
                .await
                .unwrap()
        );
        assert_eq!(retained.len(), 1);
        assert!(
            purge_unless_retained(&mut Default::default(), repo, workspace, async { Ok(true) })
                .await
                .unwrap()
        );
    }

    #[test]
    fn frontend_dist_is_served_only_when_named() {
        assert_eq!(frontend_dist_dir(None), None);
        assert_eq!(frontend_dist_dir(Some("  ")), None);
        assert_eq!(
            frontend_dist_dir(Some(" ../frontend/dist ")),
            Some(std::path::PathBuf::from("../frontend/dist"))
        );
    }

    #[test]
    fn a_frontend_dist_without_an_index_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let problem = frontend_dist_problem(dir.path()).expect("an empty directory serves nothing");
        assert!(problem.contains("no index.html"), "{problem}");
        assert!(
            problem.contains(&dir.path().display().to_string()),
            "{problem}"
        );
        assert!(frontend_dist_problem(&dir.path().join("typo")).is_some());
        std::fs::write(dir.path().join("index.html"), "<html></html>").unwrap();
        assert_eq!(frontend_dist_problem(dir.path()), None);
    }

    #[test]
    fn banner_uses_backend_url_without_override() {
        assert_eq!(
            banner_entry_url("http://127.0.0.1:3140", None),
            "http://127.0.0.1:3140",
            "no override (Docker / bare backend) → show the backend address"
        );
    }

    #[test]
    fn banner_uses_dev_ui_override_when_set() {
        // Native dev: :3140 is API-only, so the banner must point at the Vite UI.
        assert_eq!(
            banner_entry_url("http://127.0.0.1:3140", Some("http://localhost:5173")),
            "http://localhost:5173"
        );
    }

    #[test]
    fn banner_ignores_empty_override() {
        assert_eq!(
            banner_entry_url("http://127.0.0.1:3140", Some("")),
            "http://127.0.0.1:3140",
            "an empty KRONN_DEV_UI_URL must not blank out the banner"
        );
    }

    #[test]
    fn osc8_plain_when_not_a_tty() {
        // Redirected/piped output (logs, CI) must stay free of escape bytes —
        // cross-platform, no OS gating.
        assert_eq!(
            osc8("http://localhost:5173", false),
            "http://localhost:5173"
        );
    }

    #[test]
    fn osc8_wraps_url_in_hyperlink_on_a_tty() {
        let s = osc8("http://localhost:5173", true);
        assert!(
            s.starts_with("\x1b]8;;http://localhost:5173\x1b\\"),
            "opens the OSC 8 link: {s:?}"
        );
        assert!(
            s.ends_with("\x1b]8;;\x1b\\"),
            "closes the OSC 8 link: {s:?}"
        );
        assert!(
            s.contains("http://localhost:5173"),
            "keeps the visible URL label"
        );
    }
}
