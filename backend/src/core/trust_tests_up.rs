/// KT-2103 — every trust write the router serves that hands back no secret
/// is a route a bridge token reaches with a code, and nowhere else: a new
/// write left out of `TRUST_CONFIRM_ROUTES` fails here.
#[test]
fn every_trust_write_of_the_router_is_a_trust_confirm_route() {
    // They hand back the seed or the recovery codes; the grant is minted
    // by its own gate (`api::strong_confirm`). An agent has no code window to
    // close (KT-2152).
    const NOT_TO_AN_AGENT: [&str; 5] = [
        "/api/trust/proof/enroll",
        "/api/trust/proof/confirm",
        "/api/trust/proof/recovery-codes",
        "/api/trust/grants",
        "/api/trust/code-window",
    ];
    let router = crate::core::test_mode::repository_source("src/lib.rs");
    let mut writes = Vec::new();
    let mut rest = router;
    while let Some(at) = rest.find(".route(") {
        rest = &rest[at + ".route(".len()..];
        let Some(open) = rest.find('"') else { break };
        let after = &rest[open + 1..];
        let Some(close) = after.find('"') else { break };
        let pattern = &after[..close];
        let end = after.find(".route(").unwrap_or(after.len());
        let handlers = &after[close..end];
        if !(pattern == "/api/trust" || pattern.starts_with("/api/trust/"))
            || NOT_TO_AN_AGENT.contains(&pattern)
        {
            continue;
        }
        for (method, call) in [("PUT", "put("), ("DELETE", "delete("), ("POST", "post(")] {
            if handlers.contains(call) {
                writes.push((method, pattern.to_owned()));
            }
        }
    }
    assert!(
        writes.len() >= 12,
        "the router's trust writes were not found: {writes:?}"
    );
    for (method, pattern) in writes {
        assert!(
            crate::core::bridge_token::trust_confirm_route(method, &pattern),
            "{method} {pattern} is missing from TRUST_CONFIRM_ROUTES"
        );
    }
}

/// Autoreview 🔴 1 / 🟡 4: every secret Kronn keeps lives in the directory the
/// sandbox hides from what a level approves. Moving one out of it, or
/// dropping the data directory from the hidden set, fails here.
#[test]
#[serial_test::serial]
fn every_secret_kronn_keeps_is_inside_what_the_sandbox_hides() {
    let backups = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_BACKUP_DIR", backups.path());
    let hidden = crate::core::trust_sandbox::protected_dirs();
    crate::core::child_env::remove_var("KRONN_BACKUP_DIR");
    let data = crate::core::config::config_dir().unwrap();
    let covered = |path: &std::path::Path| hidden.iter().any(|dir| path.starts_with(dir));
    for name in [
        crate::core::keyvault::SIDECAR_FILENAME,
        crate::core::recovery::RECOVERY_FILENAME,
        "config.toml",
        "kronn.db",
        "kronn.db-wal",
        "kronn.db.backup",
        "backups/kronn.db.bak",
        crate::core::trust_proof::FILE,
        crate::core::trust_proof::LOCK_FILE,
    ] {
        assert!(covered(&data.join(name)), "{name} is reachable");
    }
    assert!(
        covered(&crate::core::operator_secret::secret_path().unwrap()),
        "human-admin-secret is reachable"
    );
    assert!(
        covered(&backups.path().join("kronn.db.bak")),
        "a backup directory kept elsewhere is reachable"
    );
}
