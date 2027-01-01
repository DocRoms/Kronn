use super::*;

#[test]
fn every_route_of_the_inventory_is_protected() {
    for (method, pattern) in [
        ("POST", "/api/config/recovery/set"),
        ("GET", "/api/config/export"),
        ("POST", "/api/mcps/configs/{id}/reveal"),
        ("POST", "/api/external-api/connections/{id}/reveal"),
        ("POST", "/api/execution-context/{run_kind}/{run_id}/reveal"),
        ("POST", "/api/config/auth-token/regenerate"),
        ("POST", "/api/config/network-exposure"),
        ("POST", "/api/config/sync-agent-tokens"),
        ("POST", "/api/config/server"),
        ("PUT", "/api/projects/{id}/github"),
        // Everything `is_destructive` lists.
        ("POST", "/api/setup/reset"),
        ("POST", "/api/config/import"),
        ("PUT", "/api/projects/{id}/lane-seeds"),
        ("POST", "/api/agents/uninstall"),
        // The sensitive deletions, an explicit list.
        ("DELETE", "/api/projects/{id}"),
        ("DELETE", "/api/mcps/configs/{id}"),
        ("DELETE", "/api/external-api/connections/{id}"),
        ("DELETE", "/api/config/api-keys/{id}"),
        ("DELETE", "/api/config/recovery/set-aside-files/{name}"),
        ("POST", "/api/human-credentials/revoke"),
        ("POST", "/api/human-credentials/enrol"),
        ("POST", "/api/human-credentials/admin/rotate"),
    ] {
        assert_eq!(
            protection(method, pattern),
            Protection::Always,
            "{method} {pattern}"
        );
    }
}

/// Owner decision, 28/10: the everyday deletions stay open, and a new DELETE
/// route is open until it is added to the list on purpose.
#[test]
fn an_everyday_deletion_is_open() {
    for pattern in [
        "/api/discussions/{id}",
        "/api/discussions/{id}/messages/{message_id}",
        "/api/planning/tasks/{id}/blockers/{blocker_id}",
        "/api/workflows/{id}",
        "/api/workflows/{id}/runs/{run_id}",
        "/api/pages/{id}",
        "/api/quick-prompts/{id}",
        "/api/quick-apis/{id}",
        "/api/quick-execs/{id}",
        "/api/skills/{id}",
        "/api/profiles/{id}",
        "/api/directives/{id}",
        "/api/contacts/{id}",
        "/api/something/new/{id}",
    ] {
        assert_eq!(protection("DELETE", pattern), Protection::Open, "{pattern}");
    }
    // The destructive gate (local or token) is not this module's to loosen.
    assert!(crate::is_destructive(
        &axum::http::Method::DELETE,
        "/api/discussions/{id}"
    ));
}

#[test]
fn a_head_is_protected_like_the_get_it_runs() {
    assert_eq!(protection("HEAD", "/api/config/export"), Protection::Always);
    assert_eq!(protection("HEAD", "/api/discussions"), Protection::Open);
}

#[test]
fn the_routes_that_decide_in_the_handler_are_conditional() {
    for (method, pattern) in [
        ("POST", "/api/mcps/bundles/export"),
        ("PUT", "/api/mcps/custom/{server_id}"),
        ("PUT", "/api/external-api/connections/{id}"),
        ("POST", "/api/quick-execs"),
        ("PUT", "/api/quick-execs/{id}"),
        ("PUT", "/api/workflows/{id}"),
        ("PATCH", "/api/workflows/{id}/step"),
        ("POST", "/api/human-credentials/rotate"),
        // KT-2332: a widening asks, a strict lowering the handler proves does not.
        ("PUT", "/api/projects/{id}/validations-access"),
        // KT-2332: the prerequisite is checked before the code is asked.
        ("POST", "/api/agents/install"),
        ("POST", "/api/mcps/playwright/install-browser"),
        // KT-2342: a plugin's reach widened asks, a proven narrowing does not.
        ("PATCH", "/api/mcps/configs/{id}"),
        ("PATCH", "/api/mcps/configs/{id}/projects"),
        ("PUT", "/api/mcps/servers/{server_id}/access-policy"),
        ("POST", "/api/projects/bootstrap"),
        // KT-2355: a launch only a human may approve asks wherever it is written.
        ("POST", "/api/mcps/bundles/import"),
        ("POST", "/api/mcps/configs"),
        ("POST", "/api/mcps/host-discovery/adopt"),
        ("POST", "/api/mcps/configs/{id}/approve-launch"),
    ] {
        assert_eq!(
            protection(method, pattern),
            Protection::Conditional,
            "{method} {pattern}"
        );
    }
}

#[test]
fn reads_and_the_routes_with_their_own_proof_stay_open() {
    for (method, pattern) in [
        ("GET", "/api/config/tokens"),
        ("GET", "/api/config/server"),
        ("GET", "/api/discussions"),
        ("GET", "/api/mcps/configs"),
        // The trust routes check the code themselves: asking twice spends two.
        ("PUT", "/api/trust/instance"),
        ("DELETE", "/api/trust/rooms/{id}"),
        ("POST", "/api/trust/proof/disable"),
        ("POST", "/api/trust/grants"),
        // A restore carries the recovery passphrase; a lost key has no seed to check.
        ("POST", "/api/config/recovery/restore"),
        ("POST", "/api/config/recovery/start-new-key"),
    ] {
        assert_eq!(
            protection(method, pattern),
            Protection::Open,
            "{method} {pattern}"
        );
    }
}

#[test]
fn the_object_is_the_values_of_the_pattern_segments() {
    assert_eq!(object_of("/api/config/export", "/api/config/export"), "-");
    assert_eq!(
        object_of(
            "/api/mcps/configs/{id}/reveal",
            "/api/mcps/configs/c1/reveal"
        ),
        "c1"
    );
    assert_eq!(
        object_of(
            "/api/execution-context/{run_kind}/{run_id}/reveal",
            "/api/execution-context/workflow/r9/reveal"
        ),
        "workflow/r9"
    );
}

#[test]
fn the_body_field_is_read_from_json_only() {
    assert_eq!(
        body_code(br#"{"exposed":true,"kronn_confirm":" 123456 "}"#),
        Some("123456".into())
    );
    assert_eq!(body_code(br#"{"kronn_confirm":""}"#), None);
    assert_eq!(body_code(br#"{"kronn_confirm":12}"#), None);
    assert_eq!(body_code(b"not json"), None);
}

#[test]
fn a_grant_is_single_use_and_bound_to_its_call() {
    let target = target_of("delete", "/api/projects/p1");
    assert_eq!(target, "DELETE /api/projects/p1");
    let grant = mint(&target, 1_000);
    assert!(grant.starts_with("kgr_"));
    assert!(consume(&grant, &target, 1_010));
    assert!(
        !consume(&grant, &target, 1_011),
        "a grant is spent by its first use"
    );
}

#[test]
fn a_grant_for_another_call_is_refused_and_burnt() {
    let grant = mint("DELETE /api/projects/p1", 1_000);
    assert!(!consume(&grant, "DELETE /api/projects/p2", 1_001));
    assert!(
        !consume(&grant, "DELETE /api/projects/p1", 1_002),
        "a mismatched attempt burns the grant"
    );
}

#[test]
fn a_grant_expires() {
    let target = "POST /api/config/export";
    let grant = mint(target, 1_000);
    assert!(!consume(&grant, target, 1_000 + GRANT_TTL_SECS));
    assert!(!consume("kgr_unknown", target, 1_000));
}

#[test]
fn grants_are_bounded() {
    let first = mint("GET /a", 1_000);
    for index in 0..MAX_GRANTS {
        mint(&format!("GET /b{index}"), 1_001 + index as u64);
    }
    assert!(!consume(&first, "GET /a", 1_100), "the oldest was dropped");
}

#[test]
fn the_data_dir_overlap_covers_inside_equal_and_containing() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_path_buf();
    let data = root.join("data");
    std::fs::create_dir_all(data.join("inner")).unwrap();
    std::fs::create_dir_all(root.join("other")).unwrap();
    assert!(overlaps_data_dir(&data, &data));
    assert!(overlaps_data_dir(&data.join("inner"), &data));
    assert!(overlaps_data_dir(&data.join("not-yet"), &data));
    assert!(
        overlaps_data_dir(&root, &data),
        "a parent contains the vault"
    );
    assert!(overlaps_data_dir(&data.join("inner").join(".."), &data));
    assert!(!overlaps_data_dir(&root.join("other"), &data));
    assert!(!overlaps_data_dir(&root.join("data-sibling"), &data));
    #[cfg(unix)]
    {
        let link = root.join("other").join("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&data, &link).unwrap();
        assert!(overlaps_data_dir(&link, &data), "a symlink to the vault");
    }
}

/// The overlap reads a path as the file system does: a `..` after a link climbs
/// from its target, a dangling link leads to its target, a relative path starts
/// from the working directory.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn the_data_dir_overlap_reads_a_path_as_the_file_system_does() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_path_buf();
    let data = root.join("data");
    std::fs::create_dir_all(data.join("inner")).unwrap();
    std::fs::create_dir_all(root.join("other")).unwrap();
    let into = root.join("other").join("into");
    std::os::unix::fs::symlink(data.join("inner"), &into).unwrap();
    assert!(
        overlaps_data_dir(&into.join(".."), &data),
        "a `..` after a link"
    );
    let dangling = root.join("other").join("dangling");
    std::os::unix::fs::symlink(data.join("future"), &dangling).unwrap();
    assert!(overlaps_data_dir(&dangling, &data), "a dangling link");
    let cwd = std::env::current_dir().unwrap();
    let up: PathBuf = std::iter::repeat_n("..", cwd.components().count() + 2).collect();
    let relative = up.join(data.strip_prefix("/").unwrap());
    assert!(overlaps_data_dir(&relative, &data), "a relative path");
    assert!(!overlaps_data_dir(&root.join("other/missing/.."), &data));
    assert!(
        overlaps_data_dir(&root.join("other/missing/../into"), &data),
        "a link reached through a missing folder's `..`"
    );
}

/// Every `(method, pattern)` the production router registers under `/api/`,
/// read from the route table of `lib.rs` (the part before its tests).
fn registered_routes() -> Vec<(String, String)> {
    let source = include_str!("../lib.rs");
    let start = source
        .find("pub fn build_router_with_auth")
        .expect("the router builder");
    let table = &source[start..];
    let table = &table[..table.find("#[cfg(all(test").unwrap_or(table.len())];
    let mut routes = Vec::new();
    for chunk in table.split(".route(").skip(1) {
        let Some(open) = chunk.find('"') else {
            continue;
        };
        let rest = &chunk[open + 1..];
        let Some(close) = rest.find('"') else {
            continue;
        };
        let path = &rest[..close];
        if !path.starts_with("/api/") {
            continue;
        }
        // The handlers follow the path, up to the end of this `.route(` call.
        let handlers = &rest[close + 1..];
        let bytes = handlers.as_bytes();
        for verb in ["get", "post", "put", "patch", "delete"] {
            let needle = format!("{verb}(");
            let mut from = 0;
            while let Some(at) = handlers[from..].find(&needle) {
                let at = from + at;
                let before = if at == 0 { b' ' } else { bytes[at - 1] };
                // `.put(`, ` put(`, `(put(`; never `::delete(` or `my_delete(`.
                if !(before.is_ascii_alphanumeric() || before == b'_' || before == b':') {
                    routes.push((verb.to_ascii_uppercase(), path.to_string()));
                }
                from = at + needle.len();
            }
        }
    }
    routes.sort();
    routes.dedup();
    routes
}

/// The routes `is_destructive` gates that deliberately do not ask for the
/// strong confirmation (owner decision, 28/10): they are not a secret and not an
/// operation on the instance. They keep their local-or-token gate. Everything
/// else the destructive gate covers is in `ALWAYS`, `SENSITIVE_DELETES`,
/// `OWN_PROOF` or a `/api/trust` route.
const OPEN_ON_PURPOSE: &[(&str, &str)] = &[
    // Maintenance.
    ("POST", "/api/debug/logs/clear"),
    ("POST", "/api/api-call-logs/purge"),
    (
        "POST",
        "/api/orchestration/provider-quotas/{provider}/rearm",
    ),
    ("POST", "/api/audit-runs/cleanup"),
    // KT-1656: masks credentials in the stored text of one discussion; returns none.
    ("POST", "/api/maintenance/redact-discussion"),
    ("POST", "/api/rtk/deactivate"),
    ("POST", "/api/config/embed-origins"),
    ("POST", "/api/projects/{id}/context-audit/baseline"),
    ("POST", "/api/projects/{id}/audit-attestation"),
    ("POST", "/api/mcps/custom/{server_id}/cleanup-orphan-env"),
    // KT-2333: the MCP writes and the host CLI scan return no secret; the
    // local-or-token gate keeps a LAN peer from changing a plugin or reading
    // the host files. The reveal, the export, a custom spec and a plugin's
    // deletion ask for the code besides. The scan asks none: with an
    // authenticator enrolled, a launch it adopts waits for approval (KT-2355).
    ("POST", "/api/mcps/refresh"),
    ("POST", "/api/mcps/custom/import-file"),
    ("PUT", "/api/mcps/context/{project_id}/{slug}"),
    ("GET", "/api/mcps/host-discovery"),
    // Everyday deletions: a message, a discussion, a task, a workflow, a page, a
    // Quick Prompt / API / Exec, a skill, a profile, a directive, a contact, …
    ("DELETE", "/api/contacts/{id}"),
    // KT-2729: a draft runs nothing until its approval, which asks for the code.
    ("POST", "/api/media/workflows"),
    ("POST", "/api/media/workflows/inspect"),
    ("GET", "/api/media/workflows/history"),
    ("DELETE", "/api/media/workflows/{id}"),
    // KT-2371 — a contact leaves a shared discussion: access taken back.
    ("DELETE", "/api/discussions/{id}/share/{contact_id}"),
    ("DELETE", "/api/directives/{id}"),
    ("DELETE", "/api/discussions/{id}"),
    ("DELETE", "/api/discussions/{id}/context-files/{file_id}"),
    // A file of the library, deleted as easily as one of a discussion.
    ("DELETE", "/api/assets/{id}"),
    // Stops waking an agent for a pull request or a run; asked again in one call.
    ("DELETE", "/api/discussions/{id}/follows/{follow_id}"),
    ("DELETE", "/api/discussions/{id}/messages/{message_id}"),
    ("DELETE", "/api/lite-llm/model-failures"),
    ("DELETE", "/api/live-page-actions/{id}/trust"),
    ("DELETE", "/api/pages/{id}/approvals/{approval}"),
    ("DELETE", "/api/pages/{id}"),
    ("DELETE", "/api/pages/{id}/datasets/{name}"),
    ("DELETE", "/api/pages/{id}/discussions/{discussion_id}"),
    ("DELETE", "/api/planning/tasks/{id}/assignees"),
    ("DELETE", "/api/planning/tasks/{id}/blockers/{blocker_id}"),
    ("DELETE", "/api/planning/tasks/{id}/discussions"),
    ("DELETE", "/api/profiles/{id}"),
    ("DELETE", "/api/projects/{id}/template-merge"),
    ("DELETE", "/api/quick-apis/{id}"),
    ("DELETE", "/api/quick-execs/{id}"),
    ("DELETE", "/api/quick-prompts/{id}"),
    ("DELETE", "/api/quick-prompts/{id}/versions/{version_index}"),
    ("DELETE", "/api/skills/{id}"),
    ("DELETE", "/api/user-context/{name}"),
    ("DELETE", "/api/workflow-runs/{run_id}"),
    // KT-1990: the Artifacts a person made from a run's executions.
    ("DELETE", "/api/workflow-runs/{run_id}/step-artifacts"),
    ("DELETE", "/api/workflows/{id}"),
    ("DELETE", "/api/workflows/{id}/revisions/{revision}"),
    ("DELETE", "/api/workflows/{id}/runs"),
    ("DELETE", "/api/workflows/{id}/runs/{run_id}"),
    ("DELETE", "/api/workflows/{id}/runs/{run_id}/test-worktree"),
];

/// A new `is_destructive` route fails here until it is classified on purpose:
/// asking for the code (`ALWAYS`, `SENSITIVE_DELETES`, a conditional route, a
/// route with its own proof) or staying open (`OPEN_ON_PURPOSE`).
#[test]
fn every_destructive_route_is_classified_on_purpose() {
    let routes = registered_routes();
    assert!(routes.len() > 100, "the scan found {} routes", routes.len());
    let mut unclassified = Vec::new();
    for (method, pattern) in &routes {
        let verb = method.parse::<axum::http::Method>().unwrap();
        if !crate::is_destructive(&verb, pattern) {
            continue;
        }
        let asks = protection(method, pattern) != Protection::Open;
        let own_proof = pattern.starts_with("/api/trust")
            || OWN_PROOF.iter().any(|(m, p)| m == method && p == pattern);
        let open = OPEN_ON_PURPOSE
            .iter()
            .any(|(m, p)| m == method && p == pattern);
        if !(asks || own_proof || open) {
            unclassified.push(format!("{method} {pattern}"));
        }
        assert!(
            !(asks && open),
            "{method} {pattern} is both protected and open on purpose"
        );
    }
    assert!(
        unclassified.is_empty(),
        "classify these in `strong_confirm` (ALWAYS / SENSITIVE_DELETES) or in OPEN_ON_PURPOSE: {unclassified:#?}"
    );
}

/// KT-2333 — every MCP route that changes something is gated, by one rule:
/// only these reads, probes and previews stay open to a token-less peer.
#[test]
fn every_mcp_write_route_is_gated() {
    const OPEN: &[(&str, &str)] = &[
        ("POST", "/api/mcps/test-all"),
        ("POST", "/api/mcps/check-tokens"),
        ("POST", "/api/mcps/bundles/preview"),
        ("POST", "/api/mcps/bundles/import-preview"),
        ("POST", "/api/mcps/configs/{id}/probe"),
        ("POST", "/api/mcps/configs/{id}/check-token"),
    ];
    let mut checked = 0;
    for (method, pattern) in registered_routes() {
        if !pattern.starts_with("/api/mcps") {
            continue;
        }
        let verb = method.parse::<axum::http::Method>().unwrap();
        let open = (method == "GET" && pattern != "/api/mcps/host-discovery")
            || OPEN.iter().any(|(m, p)| *m == method && *p == pattern);
        assert_eq!(
            crate::is_destructive(&verb, &pattern),
            !open,
            "{method} {pattern}"
        );
        checked += 1;
    }
    assert!(checked > 25, "the scan found {checked} MCP routes");
}

/// KT-2333 — every production function that writes a plugin config, its
/// scope, its launch or a server, with the routes that reach it (each gated),
/// or why none does. A new caller fails the scan below until listed here.
type PluginWriter = (&'static str, &'static str, &'static [Route], &'static str);
type Route = (&'static str, &'static str);
const PLUGIN_WRITERS: &[PluginWriter] = &[
    (
        "api/projects/bootstrap.rs",
        "bootstrap_in",
        &[("POST", "/api/projects/bootstrap")],
        "",
    ),
    (
        "api/setup.rs",
        "do_import_db",
        &[("POST", "/api/config/import")],
        "",
    ),
    (
        "api/setup.rs",
        "import_clear_statements",
        &[("POST", "/api/config/import")],
        "",
    ),
    (
        "api/setup.rs",
        "clear_reset_tables",
        &[("POST", "/api/setup/reset")],
        "",
    ),
    (
        "core/keystore.rs",
        "reencrypt_rows",
        &[("POST", "/api/config/recovery/reencrypt")],
        "also the boot's move of a file key: without an enrolment it approves the launch \
         it makes readable, as a write would; enrolled it approves nothing",
    ),
    (
        "core/keystore.rs",
        "restore_locked_files",
        &[("POST", "/api/config/recovery/reencrypt")],
        "",
    ),
    (
        "api/mcps.rs",
        "create_in",
        &[("POST", "/api/mcps/configs")],
        "",
    ),
    (
        "api/mcps.rs",
        "approve_config_launch",
        &[("POST", "/api/mcps/configs/{id}/approve-launch")],
        "",
    ),
    (
        "api/mcps.rs",
        "update_config",
        &[("PATCH", "/api/mcps/configs/{id}")],
        "",
    ),
    (
        "api/mcps.rs",
        "delete_config",
        &[("DELETE", "/api/mcps/configs/{id}")],
        "",
    ),
    (
        "api/mcps.rs",
        "set_config_projects",
        &[("PATCH", "/api/mcps/configs/{id}/projects")],
        "",
    ),
    (
        "api/mcps.rs",
        "refresh",
        &[("POST", "/api/mcps/refresh")],
        "",
    ),
    (
        "api/mcps.rs",
        "migrate_detected_to_registry",
        &[("POST", "/api/mcps/refresh")],
        "",
    ),
    (
        "api/mcps.rs",
        "dedup_configs",
        &[("POST", "/api/mcps/refresh")],
        "",
    ),
    (
        "api/mcps.rs",
        "unlink_rotated",
        &[("POST", "/api/mcps/refresh")],
        "",
    ),
    (
        "api/mcps.rs",
        "adopt_entry",
        &[("POST", "/api/mcps/host-discovery/adopt")],
        "",
    ),
    (
        "api/mcps.rs",
        "write_custom_spec",
        &[("PUT", "/api/mcps/custom/{server_id}")],
        "",
    ),
    (
        "api/mcps.rs",
        "cleanup_orphan_env",
        &[("POST", "/api/mcps/custom/{server_id}/cleanup-orphan-env")],
        "",
    ),
    (
        "api/mcps.rs",
        "import_custom_plugin_file",
        &[("POST", "/api/mcps/custom/import-file")],
        "",
    ),
    (
        "api/plugin_portability.rs",
        "import_payload",
        &[("POST", "/api/mcps/bundles/import")],
        "",
    ),
    (
        "api/plugin_portability.rs",
        "import_in",
        &[("POST", "/api/mcps/bundles/import")],
        "",
    ),
    (
        "api/plugin_portability.rs",
        "apply_late_consent",
        &[("POST", "/api/mcps/bundles/import")],
        "",
    ),
    (
        "api/plugin_portability.rs",
        "resolve_import_server",
        &[("POST", "/api/mcps/bundles/import")],
        "",
    ),
    (
        "api/bundle.rs",
        "insert_custom_servers",
        &[],
        "POST /api/workflows/bundle and /api/workflows/bundle/human insert custom API \
         servers under fresh ids, never replacing one: no config, secret, link or launch",
    ),
    (
        "db/projects.rs",
        "delete_project",
        &[("DELETE", "/api/projects/{id}")],
        "",
    ),
    (
        "core/mcp_scanner.rs",
        "prepare_plugins",
        &[],
        "startup of both binaries, before any route is served: the built-in catalogue's \
         servers, the hashes, and the launch approvals stored before KT-2355 sealed to the \
         launch each holds",
    ),
    (
        "core/mcp_scanner.rs",
        "host_synced_server",
        &[],
        TEST_SUPPORT,
    ),
    (
        "core/mcp_scanner.rs",
        "codex_github_sync_replaces_http_transport_with_stdio",
        &[],
        TEST_SUPPORT,
    ),
    (
        "core/mcp_scanner.rs",
        "codex_and_copilot_sync_never_remove_a_server_kronn_does_not_own",
        &[],
        TEST_SUPPORT,
    ),
    (
        "core/mcp_scanner.rs",
        "claude_keeps_an_unreadable_configs_own_entry_only",
        &[],
        TEST_SUPPORT,
    ),
    (
        "core/mcp_scanner.rs",
        "a_name_clash_keeps_an_unreadable_configs_entry_on_disk",
        &[],
        TEST_SUPPORT,
    ),
    (
        "core/mcp_scanner.rs",
        "an_unreadable_api_only_plugin_keeps_no_entry_on_disk",
        &[],
        TEST_SUPPORT,
    ),
    (
        "core/mcp_scanner.rs",
        "without_the_masked_command_check_no_command_is_looked_up",
        &[],
        TEST_SUPPORT,
    ),
    (
        "db/resource_identities.rs",
        "seed_plugin",
        &[],
        TEST_SUPPORT,
    ),
];

/// Items under `feature = "test-support"`, which only `[dev-dependencies]` enable.
const TEST_SUPPORT: &str = "test support: its feature is never on in the shipped binary";

/// The value of a `cfg` predicate with `test` off: `Some(false)` only when no
/// feature or target can make it true.
fn cfg_without_test(predicate: &str) -> Option<bool> {
    let predicate = predicate.trim();
    if predicate == "test" {
        return Some(false);
    }
    let inner = |name: &str| {
        predicate
            .strip_prefix(name)
            .and_then(|rest| rest.trim_start().strip_prefix('('))
            .and_then(|rest| rest.strip_suffix(')'))
    };
    let parts = |list: &str| -> Vec<Option<bool>> {
        let (mut depth, mut start, mut out) = (0usize, 0usize, Vec::new());
        for (at, c) in list.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    out.push(cfg_without_test(&list[start..at]));
                    start = at + 1;
                }
                _ => {}
            }
        }
        if !list[start..].trim().is_empty() {
            out.push(cfg_without_test(&list[start..]));
        }
        out
    };
    if let Some(list) = inner("not") {
        return cfg_without_test(list).map(|value| !value);
    }
    if let Some(list) = inner("all") {
        let values = parts(list);
        return if values.contains(&Some(false)) {
            Some(false)
        } else if values.iter().all(|value| *value == Some(true)) {
            Some(true)
        } else {
            None
        };
    }
    if let Some(list) = inner("any") {
        let values = parts(list);
        return if values.contains(&Some(true)) {
            Some(true)
        } else if values.iter().all(|value| *value == Some(false)) {
            Some(false)
        } else {
            None
        };
    }
    None
}

/// The byte after the raw string (`r"…"`, `r#"…"#`, `br"…"`) opening at `at`:
/// a `//` or a lone `"` inside it would derail the scan.
fn raw_string_end(source: &str, at: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    if bytes[at] != b'r' {
        return None;
    }
    let before = match at.checked_sub(1).map(|p| bytes[p]) {
        Some(b'b') => at.checked_sub(2).map(|p| bytes[p]),
        other => other,
    };
    if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return None;
    }
    let hashes = bytes[at + 1..].iter().take_while(|c| **c == b'#').count();
    if bytes.get(at + 1 + hashes) != Some(&b'"') {
        return None;
    }
    let close = format!("\"{}", "#".repeat(hashes));
    let body = at + 2 + hashes;
    Some(
        source[body..]
            .find(&close)
            .map_or(bytes.len(), |n| body + n + close.len()),
    )
}

/// The byte after the item that starts at `from`: its closing brace at depth
/// zero, or its `;` when it has no body. Strings, chars and comments are skipped.
fn item_end(source: &str, from: usize) -> usize {
    let bytes = source.as_bytes();
    let (mut at, mut depth, mut opened, mut nested) = (from, 0usize, false, 0usize);
    while at < bytes.len() {
        if let Some(end) = raw_string_end(source, at) {
            at = end;
            continue;
        }
        match bytes[at] {
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = source[at..].find('\n').map_or(bytes.len(), |n| at + n);
                continue;
            }
            b'"' => {
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'\'' if bytes.get(at + 2) == Some(&b'\'') => at += 2,
            b'\'' if bytes.get(at + 1) == Some(&b'\\') => {
                at = source[at + 2..]
                    .find('\'')
                    .map_or(bytes.len(), |n| at + 2 + n);
            }
            b'{' => {
                depth += 1;
                opened = true;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if opened && depth == 0 {
                    return at + 1;
                }
            }
            b'(' | b'[' => nested += 1,
            b')' | b']' => nested = nested.saturating_sub(1),
            b';' if !opened && nested == 0 => return at + 1,
            _ => {}
        }
        at += 1;
    }
    bytes.len()
}

/// The production part of a source: each item under a `cfg` that is false
/// whenever `test` is off is dropped, wherever it sits.
fn production_items(source: &str) -> String {
    let mut kept = String::with_capacity(source.len());
    let mut at = 0;
    while let Some(found) = source[at..].find("#[cfg(") {
        let start = at + found;
        let line_start = source[..start].rfind('\n').map_or(0, |n| n + 1);
        if !source[line_start..start].trim().is_empty() {
            kept.push_str(&source[at..start + 1]);
            at = start + 1;
            continue;
        }
        let predicate_start = start + "#[cfg(".len();
        let Some(close) = source[predicate_start..].find(")]") else {
            break;
        };
        let predicate = &source[predicate_start..predicate_start + close];
        let after = predicate_start + close + 2;
        if cfg_without_test(predicate) == Some(false) {
            kept.push_str(&source[at..start]);
            at = item_end(source, after);
        } else {
            kept.push_str(&source[at..after]);
            at = after;
        }
    }
    kept.push_str(&source[at..]);
    kept
}

/// The name of the function `at` sits in, empty at the top level.
fn enclosing_fn(body: &str, at: usize) -> String {
    let before = &body[..at];
    before
        .rmatch_indices("fn ")
        .map(|(start, _)| &before[start + 3..])
        .find_map(|rest| {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            (!name.is_empty() && rest[name.len()..].starts_with(['(', '<'])).then_some(name)
        })
        .unwrap_or_default()
}

/// Every `pub fn` of `db/mcps.rs` that writes a row, itself or through another
/// function of the file, minus the ones that change no scope, launch or secret.
fn plugin_writers(db_mcps: &str) -> std::collections::BTreeSet<String> {
    const BENIGN: &[&str] = &[
        // A favourite: no agent or file reads it.
        "set_config_pinned",
        // The hash only: no scope, launch or secret.
        "rehash_configs",
        "rehash_all_configs",
        // KT-2355: an approval carried to its same launch under a new key.
        "rekey_launch_approvals",
        // A call's diagnostics, in tables of their own: no scope, launch or secret.
        "upsert_probe_result",
        "record_token_check",
        "mark_good_call",
        "record_auth_failure",
        "clear_auth_failure",
    ];
    let body = production_items(db_mcps);
    let sql =
        regex_lite::Regex::new(r#"(?s)"[^"]*\b(INSERT|UPDATE|DELETE|REPLACE)\b[^"]*""#).unwrap();
    let definition =
        regex_lite::Regex::new(r"(?m)^[ \t]*(pub(\([^)]*\))?[ \t]+)?fn[ \t]+(\w+)").unwrap();
    let mut functions: Vec<(String, bool, String)> = Vec::new();
    let mut covered = 0;
    for found in definition.captures_iter(&body) {
        let start = found.get(0).unwrap().start();
        if start < covered {
            continue;
        }
        let end = item_end(&body, start);
        covered = end;
        functions.push((
            found[3].to_string(),
            found.get(1).is_some(),
            body[start..end].to_string(),
        ));
    }
    let mut writers: std::collections::BTreeSet<String> = functions
        .iter()
        .filter(|(_, _, text)| sql.is_match(text))
        .map(|(name, _, _)| name.clone())
        .collect();
    loop {
        let more: Vec<String> = functions
            .iter()
            .filter(|(name, _, text)| {
                !writers.contains(name) && writers.iter().any(|writer| calls(text, writer))
            })
            .map(|(name, _, _)| name.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        writers.extend(more);
    }
    functions
        .into_iter()
        .filter(|(name, public, _)| {
            *public && writers.contains(name) && !BENIGN.contains(&name.as_str())
        })
        .map(|(name, _, _)| name)
        .collect()
}

/// True when a call starts at `at`: not a method, a path or a definition.
fn bare_call_at(text: &str, at: usize) -> bool {
    let before = text[..at].chars().next_back();
    !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':')
        && !text[..at].ends_with("fn ")
}

/// True when `text` calls `name` bare.
fn calls(text: &str, name: &str) -> bool {
    text.match_indices(&format!("{name}("))
        .any(|(at, _)| bare_call_at(text, at))
}

/// The writers a file calls: through `mcps::`, or bare once `use`d (aliases
/// included), each with the function it sits in.
fn writer_calls_in(
    body: &str,
    writers: &std::collections::BTreeSet<String>,
) -> std::collections::BTreeSet<String> {
    let mut imported: Vec<(String, String)> = Vec::new();
    let uses =
        regex_lite::Regex::new(r"(?s)use\s+[\w:]*\bmcps::(\{[^}]*\}|[\w*]+(\s+as\s+\w+)?)\s*;")
            .unwrap();
    for capture in uses.captures_iter(body) {
        let list = capture[1].trim_start_matches('{').trim_end_matches('}');
        for item in list
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
        {
            let mut words = item.split_whitespace();
            let name = words.next().unwrap_or_default().to_string();
            let alias = match (words.next(), words.next()) {
                (Some("as"), Some(alias)) => alias.to_string(),
                _ => name.clone(),
            };
            if name == "*" {
                imported.extend(writers.iter().map(|w| (w.clone(), w.clone())));
            } else if writers.contains(&name) {
                imported.push((name, alias));
            }
        }
    }
    let mut callers = std::collections::BTreeSet::new();
    for writer in writers {
        for (at, _) in body.match_indices(&format!("mcps::{writer}(")) {
            callers.insert(enclosing_fn(body, at));
        }
    }
    for (_, alias) in &imported {
        for (at, _) in body.match_indices(&format!("{alias}(")) {
            if bare_call_at(body, at) {
                callers.insert(enclosing_fn(body, at));
            }
        }
    }
    callers
}

/// The functions of a file that write a plugin table in SQL of their own.
fn sql_writers_in(body: &str) -> std::collections::BTreeSet<String> {
    let sql = regex_lite::Regex::new(
        r"(?i)\b(INSERT(\s+OR\s+\w+)?\s+INTO|UPDATE|DELETE\s+FROM|REPLACE\s+INTO)\s+(mcp_configs|mcp_servers|mcp_config_projects)\b",
    )
    .unwrap();
    let without_comments: String = body
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("//") {
                ""
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    sql.find_iter(&without_comments)
        .map(|found| enclosing_fn(&without_comments, found.start()))
        .collect()
}

/// Each `(file, fn)` of the production sources that writes a plugin config,
/// its scope, its launch or a server, by a `db/mcps.rs` writer or its own SQL.
fn plugin_writer_callers() -> std::collections::BTreeSet<(String, String)> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                if stem != "uptests" && stem != "target" {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && stem != "tests"
                && !stem.ends_with("_test")
                && !stem.ends_with("_tests")
                && !stem.ends_with("_bench")
                && !stem.contains("_tests_")
            {
                out.push(path);
            }
        }
    }
    let src = std::path::Path::new(crate::BACKEND_DIR).join("src");
    let writers = plugin_writers(&std::fs::read_to_string(src.join("db/mcps.rs")).unwrap());
    let mut files = Vec::new();
    walk(&src, &mut files);
    let mut callers = std::collections::BTreeSet::new();
    for path in files {
        let relative = path
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if relative == "db/mcps.rs" {
            continue;
        }
        let body = production_items(&std::fs::read_to_string(&path).unwrap());
        for function in writer_calls_in(&body, &writers)
            .into_iter()
            .chain(sql_writers_in(&body))
        {
            callers.insert((relative.clone(), function));
        }
    }
    callers
}

fn callers_of(calls: &[&str], skip: &[&str]) -> std::collections::BTreeSet<(String, String)> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                if stem != "uptests" && stem != "target" {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && stem != "tests"
                && !stem.ends_with("_test")
                && !stem.ends_with("_tests")
                && !stem.ends_with("_bench")
                && !stem.contains("_tests_")
            {
                out.push(path);
            }
        }
    }
    let src = std::path::Path::new(crate::BACKEND_DIR).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    let mut callers = std::collections::BTreeSet::new();
    for path in files {
        let relative = path
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if skip.contains(&relative.as_str()) {
            continue;
        }
        let body = production_items(&std::fs::read_to_string(&path).unwrap());
        for call in calls {
            for (at, _) in body.match_indices(call) {
                let before = &body[..at];
                let name = before
                    .rmatch_indices("fn ")
                    .map(|(start, _)| &before[start + 3..])
                    .find_map(|rest| {
                        let name: String = rest
                            .chars()
                            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                            .collect();
                        (!name.is_empty() && rest[name.len()..].starts_with(['(', '<']))
                            .then_some(name)
                    })
                    .unwrap_or_default();
                callers.insert((relative.clone(), name));
            }
        }
    }
    callers
}

/// KT-2333 — a plugin config reaches a project's files only through a gated
/// route: every production writer call is listed in `PLUGIN_WRITERS`, and each
/// route listed there is registered and gated even with auth off.
#[test]
fn every_plugin_config_writer_sits_on_a_gated_route() {
    let found = plugin_writer_callers();
    assert!(found.len() > 10, "the scan found {found:?}");
    let listed: std::collections::BTreeSet<(String, String)> = PLUGIN_WRITERS
        .iter()
        .map(|(file, function, _, _)| (file.to_string(), function.to_string()))
        .collect();
    let unlisted: Vec<_> = found.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "classify in PLUGIN_WRITERS: {unlisted:#?}"
    );
    let stale: Vec<_> = listed.difference(&found).collect();
    assert!(stale.is_empty(), "no longer writers: {stale:#?}");
    let routes = registered_routes();
    for (file, function, reached_by, why_none) in PLUGIN_WRITERS {
        assert!(
            !reached_by.is_empty() || !why_none.is_empty(),
            "{file} {function}: name its routes or why none"
        );
        for (method, pattern) in *reached_by {
            assert!(
                routes.iter().any(|(m, p)| m == method && p == pattern),
                "{method} {pattern} is not a registered route"
            );
            let verb = method.parse::<axum::http::Method>().unwrap();
            assert!(
                crate::is_destructive(&verb, pattern),
                "{method} {pattern} reaches {function} ungated"
            );
        }
    }
}

/// The scan above cannot go blind: each rule it relies on, on planted code.
/// (a) Writers come from `db/mcps.rs` itself, through helpers too.
#[test]
fn the_plugin_writer_scan_derives_the_writers() {
    let db = "pub fn add(c: &C) { c.execute(\"INSERT INTO t VALUES (1)\", []); }\n\
              pub fn read(c: &C) { c.query(\"SELECT 1\"); }\n\
              pub fn wrap(c: &C, k: [u8; 2]) { add(c) }\n\
              fn private(c: &C) { c.execute(\"DELETE FROM t\", []); }\n\
              pub fn set_config_pinned(c: &C) { c.execute(\"UPDATE t SET p = 1\", []); }\n";
    let found = plugin_writers(db);
    assert_eq!(found, ["add", "wrap"].map(String::from).into());
    let real = plugin_writers(
        &std::fs::read_to_string(std::path::Path::new(crate::BACKEND_DIR).join("src/db/mcps.rs"))
            .unwrap(),
    );
    for writer in [
        "insert_config",
        "update_config",
        "set_config_projects",
        "insert_new_server",
    ] {
        assert!(real.contains(writer), "{writer} not derived: {real:?}");
    }
}

/// (b) SQL of its own on a plugin table, outside `db/mcps.rs`.
#[test]
fn the_plugin_writer_scan_reads_sql_of_its_own() {
    let own_sql = "fn sneaky(c: &C) {\n    c.execute(\n        \"UPDATE mcp_configs SET is_global = 1\",\n        [],\n    );\n}\nfn quiet() {\n    // DELETE FROM mcp_servers in a comment\n}\n";
    assert_eq!(sql_writers_in(own_sql), ["sneaky"].map(String::from).into());
}

/// (c) Only a cfg false without `test` hides an item; a nested one too.
#[test]
fn the_plugin_writer_scan_keeps_production_cfgs() {
    let cfgs = "#[cfg(any(test, feature = \"test-support\"))]\nfn helper() { mcps::insert_config(c); }\n\
                #[cfg(all(test, feature = \"full-tests\"))]\nmod t { fn f() { mcps::delete_config(c); } }\n\
                impl X {\n    #[cfg(test)]\n    fn g() { mcps::update_config(c); }\n    fn kept() { mcps::upsert_server(c); }\n}\n\
                #[cfg(not(test))]\nfn live() { mcps::link_config_project(c); }\n\
                #[cfg(not(any(test, feature = \"x\")))]\nfn shipped() { mcps::set_config_projects(c); }\n\
                #[cfg(any(windows, any(test, feature = \"x\")))]\nfn windows() { mcps::insert_config(c); }\n\
                /// See `#[cfg(test)]` below.\nfn documented() { mcps::unlink_config_project(c); }\n";
    let production = production_items(cfgs);
    for kept in ["helper", "kept", "live", "shipped", "windows", "documented"] {
        assert!(
            production.contains(&format!("fn {kept}(")),
            "{kept} dropped:\n{production}"
        );
    }
    for dropped in ["delete_config", "update_config"] {
        assert!(
            !production.contains(dropped),
            "{dropped} kept:\n{production}"
        );
    }
}

/// (d) A test module ends at its own brace, not at the next `}` line, and a
/// raw string holding `//` or a lone quote does not move that brace.
#[test]
fn the_plugin_writer_scan_ends_an_item_at_its_brace() {
    let one_line = "#[cfg(test)] mod t { fn f() { let s = \"}\"; } }\nfn after() { mcps::insert_config(c); }\n}\n";
    assert!(production_items(one_line).contains("fn after()"));
    let raw = "#[cfg(test)]\nmod t {\n    fn f() { let j = r#\"{\"u\": \"http://x\"}\"#; }\n    fn g() { mcps::delete_config(c); }\n}\nfn after() { mcps::insert_config(c); }\n";
    let production = production_items(raw);
    assert!(production.contains("fn after()"), "{production}");
    assert!(!production.contains("delete_config"), "{production}");
}

/// (e) A writer `use`d, then called bare or under an alias.
#[test]
fn the_plugin_writer_scan_sees_bare_and_aliased_calls() {
    let writers: std::collections::BTreeSet<String> =
        ["insert_config", "delete_config"].map(String::from).into();
    let bare = "use crate::db::mcps::{\n    insert_config,\n    list_configs,\n};\n\
                use crate::db::mcps::delete_config as drop_it;\n\
                fn bare(c: &C) { insert_config(c, &x); }\n\
                fn aliased(c: &C) { drop_it(c, \"id\"); }\n\
                fn method(c: &C) { c.insert_config(x); }\n";
    assert_eq!(
        writer_calls_in(bare, &writers),
        ["aliased", "bare"].map(String::from).into()
    );
}

/// KT-2369 — every production call that grants another Kronn access (a
/// pairing offer, a pairing, a share, rooms given back), with the routes that
/// reach it, or why none asks for the code. A new caller fails the scan below
/// until listed here. `claim_by_token` is not one: it joins a room already
/// shared with the calling contact and never widens a share (round 2), except
/// on an instance with no authenticator enrolled (see its row).
const CONTACT_GRANTS: &[PluginWriter] = &[
    (
        "api/contacts.rs",
        "pairing_offer_checked",
        &[("POST", "/api/contacts/pairing-offer")],
        "",
    ),
    (
        "api/contacts.rs",
        "add_checked",
        &[("POST", "/api/contacts")],
        "",
    ),
    (
        "api/contacts.rs",
        "give_back_checked",
        &[("POST", "/api/contacts/{id}/give-back")],
        "",
    ),
    (
        "api/discussions/crud.rs",
        "share",
        &[("POST", "/api/discussions/{id}/share")],
        "",
    ),
    (
        "api/contacts.rs",
        "pair",
        &[],
        "the peer's half of a pairing: it consumes an offer this side handed out through the gated pairing-offer route",
    ),
    (
        "api/discussions/crud.rs",
        "unshare",
        &[],
        "takes access back: the contact leaves the members",
    ),
    (
        "api/contacts.rs",
        "start_chat_checked",
        &[("POST", "/api/contacts/{id}/chat")],
        "",
    ),
    (
        "api/ws.rs",
        "handle_discussion_invite",
        &[],
        "an accepted host can reissue its own withdrawn mirror invitation only while the stored host matches and membership is empty. A deleted contact leaves a marker.",
    ),
    (
        "api/ws.rs",
        "ingest_authorized",
        &[],
        "ShareWithdrawn only removes membership from the authenticated host's mirror. It grants no access.",
    ),
    (
        "api/disc_invite.rs",
        "claim_by_token",
        &[],
        "the owner rule: with no authenticator enrolled there is no code to ask, and a join code shares the room with the contact that claims it, as in 0.15.3; with one enrolled it never widens a share",
    ),
];

#[test]
fn every_contact_grant_asks_for_the_code() {
    let found = callers_of(
        &[
            "contacts::create_pairing_offer(",
            "contacts::complete_outbound_pairing(",
            "contacts::accept_pairing(",
            "contacts::give_back_rooms(",
            "discussions::update_discussion_sharing(",
            "discussions::create_shared_chat(",
        ],
        &["db/contacts.rs", "db/discussions.rs"],
    );
    let listed: std::collections::BTreeSet<(String, String)> = CONTACT_GRANTS
        .iter()
        .map(|(file, function, _, _)| (file.to_string(), function.to_string()))
        .collect();
    let unlisted: Vec<_> = found.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "classify in CONTACT_GRANTS: {unlisted:#?}"
    );
    let stale: Vec<_> = listed.difference(&found).collect();
    assert!(stale.is_empty(), "no longer grants: {stale:#?}");
    let routes = registered_routes();
    for (file, function, reached_by, why_none) in CONTACT_GRANTS {
        assert!(
            !reached_by.is_empty() || !why_none.is_empty(),
            "{file} {function}: name its routes or why none"
        );
        for (method, pattern) in *reached_by {
            assert!(
                routes.iter().any(|(m, p)| m == method && p == pattern),
                "{method} {pattern} is not a registered route"
            );
            // The handler asks once the request is checked (KT-2342), and a
            // bridge token is refused before any code it carries is read.
            assert_eq!(
                protection(method, pattern),
                Protection::Conditional,
                "{method} {pattern} reaches {function} without the code"
            );
            assert!(
                crate::core::bridge_token::contact_grant_route(method, pattern),
                "{method} {pattern} is open to a bridge token's code"
            );
        }
    }
    assert_eq!(protection("POST", "/api/contacts/pair"), Protection::Open);
    assert_eq!(protection("DELETE", "/api/contacts/{id}"), Protection::Open);
    assert_eq!(
        protection("GET", "/api/contacts/{id}/ping"),
        Protection::Open
    );
}

/// The open list cannot rot: every entry is a real destructive route and is
/// really open.
#[test]
fn the_open_on_purpose_list_names_real_open_routes() {
    let routes = registered_routes();
    for (method, pattern) in OPEN_ON_PURPOSE {
        assert!(
            routes.iter().any(|(m, p)| m == method && p == pattern),
            "{method} {pattern} is not a registered route"
        );
        let verb = method.parse::<axum::http::Method>().unwrap();
        assert!(
            crate::is_destructive(&verb, pattern),
            "{method} {pattern} is not gated by is_destructive: nothing to classify"
        );
        assert_eq!(protection(method, pattern), Protection::Open);
    }
}

/// KT-2332 round 5 — a route that checks its own proof is open at the gate, so
/// the local-or-token gate is all that keeps a stranger's codes from it.
#[test]
fn every_route_with_its_own_proof_is_gated_by_is_destructive() {
    for (method, pattern) in OWN_PROOF {
        let verb = method.parse::<axum::http::Method>().unwrap();
        assert!(
            crate::is_destructive(&verb, pattern),
            "{method} {pattern} checks its own proof but is open to a stranger"
        );
    }
}

/// Every entry of the explicit lists is a registered route, so a rename of a
/// route cannot silently drop its protection.
#[test]
fn the_protected_lists_name_registered_routes() {
    let routes = registered_routes();
    let known = |method: &str, pattern: &str| {
        routes
            .iter()
            .any(|(m, p)| m.eq_ignore_ascii_case(method) && p == pattern)
    };
    for (method, pattern) in ALWAYS.iter().chain(CONDITIONAL).chain(OWN_PROOF) {
        assert!(known(method, pattern), "{method} {pattern}");
    }
    for pattern in SENSITIVE_DELETES {
        assert!(known("DELETE", pattern), "DELETE {pattern}");
    }
}

/// The owner's split, by name: a maintenance route is open and an instance
/// operation asks.
#[test]
fn a_maintenance_route_is_open_and_an_instance_operation_asks() {
    for (method, pattern) in OPEN_ON_PURPOSE {
        assert_eq!(protection(method, pattern), Protection::Open, "{pattern}");
    }
    for (method, pattern) in [
        ("POST", "/api/setup/reset"),
        ("POST", "/api/config/import"),
        ("POST", "/api/config/recovery/reencrypt"),
        ("PUT", "/api/projects/{id}/lane-seeds"),
        ("POST", "/api/agents/uninstall"),
        ("POST", "/api/pages/import"),
        // KT-2212: a human's activation of an agent's Quick Exec line.
        ("POST", "/api/quick-execs/{id}/activate"),
    ] {
        assert_eq!(protection(method, pattern), Protection::Always, "{pattern}");
    }
}

/// KT-1438: only the lane-seeds save is governed by the owner's setting, and a
/// GET of the same path is not that call.
#[test]
fn only_the_lane_seeds_save_is_waivable_by_the_setting() {
    assert!(is_lane_seeds_save("PUT", "/api/projects/{id}/lane-seeds"));
    assert!(is_lane_seeds_save("put", "/api/projects/{id}/lane-seeds"));
    assert!(!is_lane_seeds_save("GET", "/api/projects/{id}/lane-seeds"));
    assert!(!is_lane_seeds_save(
        "PUT",
        "/api/projects/{id}/lane-seeds/candidates"
    ));
    assert!(!is_lane_seeds_save(
        "PUT",
        "/api/projects/{id}/validations-access"
    ));
    assert_eq!(
        protection("PUT", "/api/projects/{id}/lane-seeds"),
        Protection::Always
    );
    assert_eq!(
        protection("GET", "/api/projects/{id}/lane-seeds"),
        Protection::Open
    );
}

/// KT-2342 — the routes the bridge gate closes before the strong gate spends a
/// code are those whose handler refuses a bridge token anyway (KT-2152 too).
#[test]
fn the_person_only_routes_are_protected() {
    for (method, pattern) in crate::core::bridge_token::PERSON_ONLY_ROUTES {
        assert_ne!(
            protection(method, pattern),
            Protection::Open,
            "{method} {pattern}"
        );
        assert!(crate::core::bridge_token::route_for(method, pattern).is_none());
    }
}
