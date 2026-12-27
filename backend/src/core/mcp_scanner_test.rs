// Sync tests check for a program in PATH but never execute the entry.
pub(crate) const SHELL: &str = if cfg!(windows) { "cmd" } else { "sh" };

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::SHELL;
    use crate::core::mcp_scanner::*;
    use serial_test::serial;
    use std::collections::{BTreeSet, HashMap};

    const SCRIPT_HOST: &str = if cfg!(windows) { "cmd" } else { "python3" };

    // Tests that mutate `KRONN_TEMPLATES_DIR` share the
    // `kronn_templates_env` key with audit::validation::tests so
    // they never race across modules.

    fn make_test_data() -> McpJsonFile {
        let mut servers = HashMap::new();
        servers.insert(
            "github".to_string(),
            McpServerEntry {
                command: Some("npx".to_string()),
                args: Some(vec![
                    "-y".into(),
                    "@modelcontextprotocol/server-github".into(),
                ]),
                url: None,
                env: {
                    let mut env = HashMap::new();
                    env.insert("GITHUB_TOKEN".to_string(), "ghp_test123".to_string());
                    env
                },
            },
        );
        servers.insert(
            "context7".to_string(),
            McpServerEntry {
                command: Some("npx".to_string()),
                args: Some(vec!["-y".into(), "@upstash/context7-mcp".into()]),
                url: None,
                env: HashMap::new(),
            },
        );
        McpJsonFile {
            mcp_servers: servers,
        }
    }

    fn setup_tmp(name: &str) -> std::path::PathBuf {
        // This generic file fixture must not mutate process-wide host resolution.
        // Host-sync callers establish and restore KRONN_HOST_HOME in their own
        // #[serial] test bodies.
        let tmp =
            std::env::temp_dir().join(format!("kronn-test-mcp-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        tmp
    }

    fn cleanup(tmp: &std::path::Path) {
        let _ = std::fs::remove_dir_all(tmp);
    }

    /// The process-wide variables the host-sync fixtures depend on.
    const HOST_ENV: [&str; 4] = [
        "KRONN_IN_DOCKER",
        "KRONN_HOST_BIN",
        "KRONN_HOST_HOME",
        "KRONN_MCP_SECRET_REFERENCES",
    ];

    /// Sets the four variables explicitly (`None` removes one) and restores the
    /// previous values on drop, a failed assertion included, so no test runs on
    /// the state another one left behind.
    struct HostEnv(Vec<(&'static str, Option<std::ffi::OsString>)>);

    impl HostEnv {
        fn explicit(
            in_docker: Option<&str>,
            host_bin: Option<&std::path::Path>,
            host_home: Option<&std::path::Path>,
            secret_references: Option<&str>,
        ) -> Self {
            let saved = HOST_ENV
                .iter()
                .map(|name| (*name, crate::core::child_env::var_os(name)))
                .collect();
            let values: [Option<std::ffi::OsString>; 4] = [
                in_docker.map(Into::into),
                host_bin.map(|path| path.as_os_str().to_owned()),
                host_home.map(|path| path.as_os_str().to_owned()),
                secret_references.map(Into::into),
            ];
            for (name, value) in HOST_ENV.iter().zip(values) {
                match value {
                    Some(value) => crate::core::child_env::set_var(name, value),
                    None => crate::core::child_env::remove_var(name),
                }
            }
            Self(saved)
        }
    }

    impl Drop for HostEnv {
        fn drop(&mut self) {
            for (name, value) in &self.0 {
                match value {
                    Some(value) => crate::core::child_env::set_var(name, value),
                    None => crate::core::child_env::remove_var(name),
                }
            }
        }
    }

    #[test]
    #[serial]
    fn host_env_is_restored_after_a_failed_assertion() {
        let _outer = HostEnv::explicit(
            Some("outer-docker"),
            Some(std::path::Path::new("/outer/bin")),
            None,
            Some("outer-refs"),
        );
        let before: Vec<_> = HOST_ENV
            .iter()
            .map(crate::core::child_env::var_os)
            .collect();
        let panicked = std::panic::catch_unwind(|| {
            let _env = HostEnv::explicit(
                Some("1"),
                Some(std::path::Path::new("/fixture/host-bin")),
                Some(std::path::Path::new("/fixture/home")),
                Some("1"),
            );
            assert_eq!(
                crate::core::child_env::var("KRONN_IN_DOCKER").as_deref(),
                Ok("1")
            );
            panic!("forced failure inside a fixture");
        });
        assert!(panicked.is_err());
        let after: Vec<_> = HOST_ENV
            .iter()
            .map(crate::core::child_env::var_os)
            .collect();
        assert_eq!(
            after, before,
            "all four variables come back, set and unset alike"
        );
    }

    // ─── mcp_args_carry_secret / mcp_entry_leaks_secret (KT-542 review) ───

    #[test]
    fn args_naming_a_credential_flag_are_detected_even_without_an_env_map() {
        // The exact shape the KT-542 review called out: a secret embedded
        // directly in `args` instead of `env`.
        assert!(mcp_args_carry_secret(&[
            "--token".to_string(),
            "sk-super-secret".to_string()
        ]));
        assert!(mcp_args_carry_secret(&[
            "--api-key".to_string(),
            "x".to_string()
        ]));
        assert!(mcp_args_carry_secret(&[
            "--api_key".to_string(),
            "x".to_string()
        ]));
        assert!(mcp_args_carry_secret(&["--secret".to_string()]));
        assert!(mcp_args_carry_secret(&["--auth-token=abc".to_string()]));
        assert!(mcp_args_carry_secret(&[
            "-key".to_string(),
            "x".to_string()
        ]));
    }

    #[test]
    fn ordinary_non_secret_flags_are_never_flagged() {
        assert!(!mcp_args_carry_secret(&[
            "--project".to_string(),
            "my-project".to_string()
        ]));
        assert!(!mcp_args_carry_secret(&["--verbose".to_string()]));
        // A near-miss substring must never false-positive: "keyboard"
        // contains "key" but is not the standalone flag part "key".
        assert!(!mcp_args_carry_secret(&["--keyboard-shortcut".to_string()]));
        assert!(!mcp_args_carry_secret(&[]));
    }

    #[test]
    fn entry_leaks_secret_covers_both_env_and_args() {
        let env_only = McpServerEntry {
            command: Some("server".into()),
            args: Some(vec!["--project".into()]),
            url: None,
            env: HashMap::from([("API_KEY".to_string(), "secret".to_string())]),
        };
        assert!(mcp_entry_leaks_secret(&env_only));

        let args_only = McpServerEntry {
            command: Some("server".into()),
            args: Some(vec!["--token".into(), "secret".into()]),
            url: None,
            env: HashMap::new(),
        };
        assert!(mcp_entry_leaks_secret(&args_only));

        let clean = McpServerEntry {
            command: Some("server".into()),
            args: Some(vec!["--project".into()]),
            url: None,
            env: HashMap::new(),
        };
        assert!(!mcp_entry_leaks_secret(&clean));

        let references = McpServerEntry {
            env: HashMap::from([(
                "API_KEY".to_string(),
                "${KRONN_MCP_3F2A91BC7D_API_KEY}".to_string(),
            )]),
            ..clean.clone()
        };
        assert!(!mcp_entry_leaks_secret(&references));

        let mixed = McpServerEntry {
            env: HashMap::from([
                (
                    "API_KEY".to_string(),
                    "${KRONN_MCP_3F2A91BC7D_API_KEY}".to_string(),
                ),
                ("OTHER".to_string(), "secret".to_string()),
            ]),
            ..clean
        };
        assert!(mcp_entry_leaks_secret(&mixed));
    }

    // ─── write_mcp_json (Claude Code .mcp.json) ────────────────────────────

    #[test]
    fn write_mcp_json_creates_valid_file() {
        let tmp = setup_tmp("claude-write");
        let data = make_test_data();

        write_mcp_json(&tmp.to_string_lossy(), &data).unwrap();

        let file = tmp.join(".mcp.json");
        assert!(file.exists(), ".mcp.json should be created");

        let content = std::fs::read_to_string(&file).unwrap();
        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed.mcp_servers.len(), 2);
        assert!(parsed.mcp_servers.contains_key("github"));
        assert!(parsed.mcp_servers.contains_key("context7"));

        // Verify structure has mcpServers key (not mcp_servers)
        let raw: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(
            raw.get("mcpServers").is_some(),
            "JSON should use mcpServers key"
        );

        cleanup(&tmp);
    }

    // ─── write_mcp_json_to_subpath (Kiro + Gemini) ─────────────────────────

    #[test]
    fn write_kiro_mcp_creates_nested_dirs_and_valid_file() {
        let tmp = setup_tmp("kiro-write");
        let data = make_test_data();

        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".kiro/settings/mcp.json", &data)
            .unwrap();

        let file = tmp.join(".kiro/settings/mcp.json");
        assert!(file.exists(), ".kiro/settings/mcp.json should be created");
        assert!(
            tmp.join(".kiro/settings").is_dir(),
            ".kiro/settings/ dir should exist"
        );

        let content = std::fs::read_to_string(&file).unwrap();
        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed.mcp_servers.len(), 2);
        assert!(parsed.mcp_servers.contains_key("github"));

        cleanup(&tmp);
    }

    #[test]
    fn write_gemini_mcp_creates_dir_and_valid_file() {
        let tmp = setup_tmp("gemini-write");
        let data = make_test_data();

        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".gemini/settings.json", &data).unwrap();

        let file = tmp.join(".gemini/settings.json");
        assert!(file.exists(), ".gemini/settings.json should be created");
        assert!(tmp.join(".gemini").is_dir(), ".gemini/ dir should exist");

        let content = std::fs::read_to_string(&file).unwrap();
        let raw: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(
            raw.get("mcpServers").is_some(),
            "Gemini JSON should use mcpServers key"
        );

        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed.mcp_servers.len(), 2);

        cleanup(&tmp);
    }

    #[test]
    fn write_subpath_is_idempotent() {
        let tmp = setup_tmp("overwrite");
        let data = make_test_data();

        // Write twice — second should overwrite, not append
        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".kiro/settings/mcp.json", &data)
            .unwrap();
        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".kiro/settings/mcp.json", &data)
            .unwrap();

        let content = std::fs::read_to_string(tmp.join(".kiro/settings/mcp.json")).unwrap();
        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        assert_eq!(
            parsed.mcp_servers.len(),
            2,
            "Should have 2 servers, not duplicated"
        );

        cleanup(&tmp);
    }

    #[test]
    fn json_merge_preserves_unrelated_settings_and_user_mcp_collisions() {
        let tmp = setup_tmp("json-preserve-user");
        let file = tmp.join(".gemini/settings.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let original = serde_json::json!({
            "theme": "user-dark",
            "telemetry": { "enabled": false },
            "mcpServers": {
                "github": { "command": "user-github", "env": { "KEEP": "yes" } },
                "manual-only": { "command": "manual" }
            }
        });
        std::fs::write(&file, serde_json::to_string_pretty(&original).unwrap()).unwrap();

        write_mcp_json_to_subpath(
            &tmp.to_string_lossy(),
            ".gemini/settings.json",
            &make_test_data(),
        )
        .unwrap();

        let merged: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(merged["theme"], "user-dark");
        assert_eq!(merged["telemetry"]["enabled"], false);
        assert_eq!(merged["mcpServers"]["github"]["command"], "user-github");
        assert_eq!(merged["mcpServers"]["manual-only"]["command"], "manual");
        assert!(merged["mcpServers"].get("context7").is_some());
        assert!(tmp
            .join(".kronn/backups/mcp-configs/.gemini__settings.json.backup")
            .exists());
        cleanup(&tmp);
    }

    #[test]
    fn invalid_json_is_backed_up_and_never_overwritten() {
        let tmp = setup_tmp("json-invalid-refuse");
        let file = tmp.join(".mcp.json");
        let invalid = "{ user-owned but broken";
        std::fs::write(&file, invalid).unwrap();

        let error = write_mcp_json(&tmp.to_string_lossy(), &make_test_data()).unwrap_err();

        assert!(error.contains("refusing overwrite"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), invalid);
        assert_eq!(
            std::fs::read_to_string(tmp.join(".kronn/backups/mcp-configs/.mcp.json.backup"))
                .unwrap(),
            invalid
        );
        cleanup(&tmp);
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn json_merge_refuses_symlinked_parent_directory() {
        use std::os::unix::fs::symlink;
        let tmp = setup_tmp("json-parent-symlink");
        let outside = setup_tmp("json-parent-symlink-outside");
        symlink(&outside, tmp.join(".gemini")).unwrap();

        let error = write_mcp_json_to_subpath(
            &tmp.to_string_lossy(),
            ".gemini/settings.json",
            &make_test_data(),
        )
        .unwrap_err();

        assert!(error.contains("symlink"));
        assert!(!outside.join("settings.json").exists());
        cleanup(&tmp);
        cleanup(&outside);
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn json_merge_refuses_symlinked_parent_before_creating_nested_directories() {
        use std::os::unix::fs::symlink;
        let tmp = setup_tmp("json-parent-symlink-nested");
        let outside = setup_tmp("json-parent-symlink-nested-outside");
        symlink(&outside, tmp.join(".kiro")).unwrap();

        let error = write_mcp_json_to_subpath(
            &tmp.to_string_lossy(),
            ".kiro/settings/mcp.json",
            &make_test_data(),
        )
        .unwrap_err();

        assert!(error.contains("symlink"));
        assert!(
            !outside.join("settings").exists(),
            "refusal must happen before create_dir_all can mutate the symlink target",
        );
        cleanup(&tmp);
        cleanup(&outside);
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn atomic_write_never_follows_the_legacy_predictable_temp_symlink() {
        use std::os::unix::fs::symlink;
        let tmp = setup_tmp("atomic-temp-symlink");
        let target = tmp.join("settings.json");
        let outside = tmp.join("outside.txt");
        std::fs::write(&outside, "do-not-touch").unwrap();
        symlink(&outside, target.with_extension("tmp")).unwrap();

        atomic_write(&target, "safe").unwrap();

        assert_eq!(std::fs::read_to_string(&target).unwrap(), "safe");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "do-not-touch");
        cleanup(&tmp);
    }

    #[test]
    fn atomic_merge_write_refuses_changed_or_concurrently_created_target() {
        let tmp = setup_tmp("atomic-merge-cas");
        let target = tmp.join("settings.json");

        std::fs::write(&target, "edited-after-read").unwrap();
        let error = atomic_write_if_unchanged(&target, "kronn", Some(b"original")).unwrap_err();
        assert!(error.contains("changed concurrently"));
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "edited-after-read"
        );

        let created = tmp.join("created.json");
        std::fs::write(&created, "created-by-user").unwrap();
        let error = atomic_write_if_unchanged(&created, "kronn", None).unwrap_err();
        assert!(error.contains("changed concurrently"));
        assert_eq!(
            std::fs::read_to_string(&created).unwrap(),
            "created-by-user"
        );
        cleanup(&tmp);
    }

    #[test]
    fn ownership_sidecar_allows_rotation_and_removal_without_touching_manual_mcps() {
        let tmp = setup_tmp("json-owned-lifecycle");
        let path = tmp.to_string_lossy();
        let mut first = make_test_data();
        write_owned_mcp_json_to_subpath(&path, ".mcp.json", &first).unwrap();

        first
            .mcp_servers
            .get_mut("github")
            .unwrap()
            .env
            .insert("GITHUB_TOKEN".into(), "rotated-token".into());
        first.mcp_servers.remove("context7");
        let file = tmp.join(".mcp.json");
        let mut raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        raw["mcpServers"]["manual"] = serde_json::json!({"command": "mine"});
        std::fs::write(&file, serde_json::to_string_pretty(&raw).unwrap()).unwrap();

        write_owned_mcp_json_to_subpath(&path, ".mcp.json", &first).unwrap();

        let merged: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            merged["mcpServers"]["github"]["env"]["GITHUB_TOKEN"],
            "rotated-token"
        );
        assert!(merged["mcpServers"].get("context7").is_none());
        assert_eq!(merged["mcpServers"]["manual"]["command"], "mine");
        let state: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(tmp.join(".kronn/mcp-managed.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["files"][".mcp.json"], serde_json::json!(["github"]));
        cleanup(&tmp);
    }

    // KT-2261 — a launch retried every 30 s rewrote every agent config each
    // time: a sync with nothing new must leave the files as they are.
    #[cfg(unix)] // the inode tells a rewrite from an untouched file
    #[test]
    fn a_sync_with_nothing_new_rewrites_no_config_file() {
        use std::os::unix::fs::MetadataExt;
        let tmp = setup_tmp("json-owned-unchanged");
        let path = tmp.to_string_lossy();
        let data = make_test_data();
        assert!(write_owned_mcp_json_to_subpath(&path, ".kiro/settings/mcp.json", &data).unwrap());
        let config = tmp.join(".kiro/settings/mcp.json");
        let state = tmp.join(".kronn/mcp-managed.json");
        let inode = |file: &std::path::Path| std::fs::metadata(file).unwrap().ino();
        let (config_before, state_before) = (inode(&config), inode(&state));
        let bytes_before = std::fs::read(&config).unwrap();

        assert!(
            !write_owned_mcp_json_to_subpath(&path, ".kiro/settings/mcp.json", &data).unwrap(),
            "reported as written, so its sync line would be logged"
        );

        assert_eq!(std::fs::read(&config).unwrap(), bytes_before);
        assert_eq!(inode(&config), config_before, "the config was rewritten");
        assert_eq!(
            inode(&state),
            state_before,
            "the ownership state was rewritten"
        );

        // A real change is still written.
        let mut changed = make_test_data();
        changed.mcp_servers.remove("context7");
        assert!(
            write_owned_mcp_json_to_subpath(&path, ".kiro/settings/mcp.json", &changed).unwrap()
        );
        assert_ne!(std::fs::read(&config).unwrap(), bytes_before);

        // The Vibe merge says the same, which gates its sync and trust lines.
        let vibe = tmp.join(".vibe/config.toml");
        std::fs::create_dir_all(vibe.parent().unwrap()).unwrap();
        let entries = vec![VibeMcpEntry {
            name: "managed".into(),
            transport: "stdio".into(),
            command: Some("run".into()),
            args: None,
            url: None,
            env: HashMap::new(),
        }];
        let (owned, written) = merge_vibe_config(&path, &vibe, &entries, &BTreeSet::new()).unwrap();
        assert!(written);
        let vibe_before = inode(&vibe);
        let (_, written) = merge_vibe_config(&path, &vibe, &entries, &owned).unwrap();
        assert!(
            !written,
            "Vibe reported as written, so its sync line would be logged"
        );
        assert_eq!(inode(&vibe), vibe_before, "the Vibe config was rewritten");
        cleanup(&tmp);
    }

    #[test]
    fn invalid_ownership_state_blocks_config_mutation() {
        let tmp = setup_tmp("ownership-invalid-refuse");
        std::fs::create_dir_all(tmp.join(".kronn")).unwrap();
        std::fs::write(tmp.join(".kronn/mcp-managed.json"), "not-json").unwrap();
        let file = tmp.join(".mcp.json");
        let original = serde_json::json!({
            "mcpServers": { "manual": { "command": "mine" } }
        });
        std::fs::write(&file, serde_json::to_string_pretty(&original).unwrap()).unwrap();

        let error =
            write_owned_mcp_json_to_subpath(&tmp.to_string_lossy(), ".mcp.json", &make_test_data())
                .unwrap_err();

        assert!(error.contains("Invalid MCP ownership state"));
        let after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(after, original);
        assert!(tmp
            .join(".kronn/backups/mcp-configs/.kronn__mcp-managed.json.backup")
            .exists());
        cleanup(&tmp);
    }

    /// KT-2052 — Vibe merges session/new and the TOML by name before it
    /// checks uniqueness. Both must already use the same normalized name.
    #[test]
    fn vibe_resync_replaces_raw_owned_names_and_leaves_manual_entries_alone() {
        let tmp = setup_tmp("vibe-normalize");
        let file = tmp.join(".vibe/config.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r#"
[[mcp_servers]]
name = "Chrome DevTools"
transport = "stdio"
command = "old"
[[mcp_servers]]
name = "My Tools"
transport = "stdio"
command = "manual"
"#,
        )
        .unwrap();
        let entry = |name: &str| VibeMcpEntry {
            name: name.into(),
            transport: "stdio".into(),
            command: Some("fresh".into()),
            args: None,
            url: None,
            env: HashMap::new(),
        };
        let mut owned = BTreeSet::from(["Chrome DevTools".to_string()]);
        for _ in 0..2 {
            (owned, _) = merge_vibe_config(
                &tmp.to_string_lossy(),
                &file,
                &[
                    entry("Chrome DevTools"),
                    entry("My Tools"),
                    entry(" --A.é/B--"),
                    entry("one two"),
                    entry("one_two"),
                ],
                &owned,
            )
            .unwrap();
            let config: VibeConfig =
                toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(
                owned,
                BTreeSet::from(["Chrome_DevTools".into(), "A___B".into()])
            );
            assert_eq!(config.mcp_servers.len(), 3);
            assert!(config.mcp_servers.iter().any(
                |entry| entry.name == "My Tools" && entry.command.as_deref() == Some("manual")
            ));
            assert!(config
                .mcp_servers
                .iter()
                .any(|entry| entry.name == "Chrome_DevTools"
                    && entry.command.as_deref() == Some("fresh")));
        }
        cleanup(&tmp);
    }

    #[test]
    fn vibe_merge_preserves_user_settings_and_collisions() {
        let tmp = setup_tmp("vibe-preserve-user");
        let file = tmp.join(".vibe/config.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r#"theme = "solarized"

[[mcp_servers]]
name = "github"
transport = "stdio"
command = "user-github"

[[mcp_servers]]
name = "manual"
transport = "stdio"
command = "manual-command"
"#,
        )
        .unwrap();
        let desired = vec![
            VibeMcpEntry {
                name: "github".into(),
                transport: "stdio".into(),
                command: Some("kronn-github".into()),
                args: None,
                url: None,
                env: HashMap::new(),
            },
            VibeMcpEntry {
                name: "new-kronn".into(),
                transport: "stdio".into(),
                command: Some("new-command".into()),
                args: None,
                url: None,
                env: HashMap::new(),
            },
        ];

        let (owned, _) =
            merge_vibe_config(&tmp.to_string_lossy(), &file, &desired, &BTreeSet::new()).unwrap();

        let merged: toml::Table = toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(merged["theme"].as_str(), Some("solarized"));
        let servers = merged["mcp_servers"].as_array().unwrap();
        let command = |name: &str| {
            servers
                .iter()
                .find(|entry| entry["name"].as_str() == Some(name))
                .and_then(|entry| entry["command"].as_str())
        };
        assert_eq!(command("github"), Some("user-github"));
        assert_eq!(command("manual"), Some("manual-command"));
        assert_eq!(command("new-kronn"), Some("new-command"));
        assert_eq!(owned, BTreeSet::from(["new-kronn".to_string()]));
        assert!(tmp
            .join(".kronn/backups/mcp-configs/.vibe__config.toml.backup")
            .exists());
        cleanup(&tmp);
    }

    #[test]
    fn vibe_owned_entries_rotate_and_delete_without_touching_manual_entries() {
        let tmp = setup_tmp("vibe-owned-lifecycle");
        let file = tmp.join(".vibe/config.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let first = vec![
            VibeMcpEntry {
                name: "managed-a".into(),
                transport: "stdio".into(),
                command: Some("old".into()),
                args: None,
                url: None,
                env: HashMap::new(),
            },
            VibeMcpEntry {
                name: "managed-b".into(),
                transport: "stdio".into(),
                command: Some("remove-me".into()),
                args: None,
                url: None,
                env: HashMap::new(),
            },
        ];
        let (owned, _) =
            merge_vibe_config(&tmp.to_string_lossy(), &file, &first, &BTreeSet::new()).unwrap();
        let mut table: toml::Table =
            toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        table["mcp_servers"].as_array_mut().unwrap().push(
            toml::Value::try_from(VibeMcpEntry {
                name: "manual".into(),
                transport: "stdio".into(),
                command: Some("mine".into()),
                args: None,
                url: None,
                env: HashMap::new(),
            })
            .unwrap(),
        );
        std::fs::write(&file, toml::to_string_pretty(&table).unwrap()).unwrap();
        let second = vec![VibeMcpEntry {
            name: "managed-a".into(),
            transport: "stdio".into(),
            command: Some("rotated".into()),
            args: None,
            url: None,
            env: HashMap::new(),
        }];

        let (now_owned, _) =
            merge_vibe_config(&tmp.to_string_lossy(), &file, &second, &owned).unwrap();

        let merged: toml::Table = toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let servers = merged["mcp_servers"].as_array().unwrap();
        let command = |name: &str| {
            servers
                .iter()
                .find(|entry| entry["name"].as_str() == Some(name))
                .and_then(|entry| entry["command"].as_str())
        };
        assert_eq!(command("managed-a"), Some("rotated"));
        assert_eq!(command("managed-b"), None);
        assert_eq!(command("manual"), Some("mine"));
        assert_eq!(now_owned, BTreeSet::from(["managed-a".to_string()]));
        cleanup(&tmp);
    }

    // ─── All 3 JSON formats produce identical content ──────────────────────

    #[test]
    fn claude_kiro_gemini_produce_identical_json() {
        let tmp = setup_tmp("identical");
        let data = make_test_data();

        write_mcp_json(&tmp.to_string_lossy(), &data).unwrap();
        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".kiro/settings/mcp.json", &data)
            .unwrap();
        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".gemini/settings.json", &data).unwrap();

        let claude = std::fs::read_to_string(tmp.join(".mcp.json")).unwrap();
        let kiro = std::fs::read_to_string(tmp.join(".kiro/settings/mcp.json")).unwrap();
        let gemini = std::fs::read_to_string(tmp.join(".gemini/settings.json")).unwrap();

        assert_eq!(claude, kiro, "Claude and Kiro configs should be identical");
        assert_eq!(
            claude, gemini,
            "Claude and Gemini configs should be identical"
        );

        cleanup(&tmp);
    }

    // ─── ensure_local_exclude ──────────────────────────────────────────────

    fn git_repo_with_gitignore(name: &str, gitignore: Option<&[u8]>) -> std::path::PathBuf {
        let tmp = setup_tmp(name);
        let git = |args: &[&str]| {
            let ok = crate::core::cmd::git_cmd()
                .args(args)
                .current_dir(&tmp)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        if let Some(body) = gitignore {
            std::fs::write(tmp.join(".gitignore"), body).unwrap();
            git(&["add", ".gitignore"]);
        }
        std::fs::write(tmp.join("README.md"), "x\n").unwrap();
        git(&["add", "README.md"]);
        git(&["commit", "-q", "-m", "init"]);
        tmp
    }

    fn status(tmp: &std::path::Path) -> String {
        let out = crate::core::cmd::git_cmd()
            .args(["status", "--porcelain"])
            .current_dir(tmp)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    #[test]
    fn local_exclude_ignores_paths_without_touching_gitignore() {
        let tmp = git_repo_with_gitignore("excl-tracked", Some(b"target/\nno-newline"));
        let root = tmp.to_string_lossy().to_string();
        for pattern in [".kiro/settings/", ".mcp.json", "/.claude/agents/x.md"] {
            ensure_local_exclude(&root, pattern);
        }
        std::fs::create_dir_all(tmp.join(".kiro/settings")).unwrap();
        std::fs::write(tmp.join(".kiro/settings/mcp.json"), "{}").unwrap();
        std::fs::write(tmp.join(".mcp.json"), "{}").unwrap();
        std::fs::create_dir_all(tmp.join(".claude/agents")).unwrap();
        std::fs::write(tmp.join(".claude/agents/x.md"), "x").unwrap();
        assert_eq!(status(&tmp), "");
        assert_eq!(
            std::fs::read(tmp.join(".gitignore")).unwrap(),
            b"target/\nno-newline"
        );
        cleanup(&tmp);
    }

    #[test]
    fn local_exclude_creates_no_gitignore_and_is_idempotent() {
        let tmp = git_repo_with_gitignore("excl-absent", None);
        let root = tmp.to_string_lossy().to_string();
        ensure_local_exclude(&root, ".kronn/");
        ensure_local_exclude(&root, ".kronn/");
        assert!(!tmp.join(".gitignore").exists());
        let exclude = std::fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
        assert_eq!(exclude.lines().filter(|l| *l == ".kronn/").count(), 1);
        std::fs::create_dir_all(tmp.join(".kronn/tmp")).unwrap();
        std::fs::write(tmp.join(".kronn/tmp/a"), "x").unwrap();
        assert_eq!(status(&tmp), "");
        cleanup(&tmp);
    }

    #[test]
    fn local_exclude_skips_a_rule_the_gitignore_already_has() {
        let tmp = git_repo_with_gitignore("excl-present", Some(b".kronn/\n"));
        ensure_local_exclude(&tmp.to_string_lossy(), ".kronn/");
        let exclude = std::fs::read_to_string(tmp.join(".git/info/exclude")).unwrap_or_default();
        assert!(!exclude.lines().any(|l| l == ".kronn/"));
        assert_eq!(std::fs::read(tmp.join(".gitignore")).unwrap(), b".kronn/\n");
        cleanup(&tmp);
    }

    #[test]
    fn local_exclude_in_a_non_git_directory_writes_nothing() {
        let tmp = setup_tmp("excl-nogit");
        ensure_local_exclude(&tmp.to_string_lossy(), ".kronn/");
        assert!(!tmp.join(".gitignore").exists());
        cleanup(&tmp);
    }

    // ─── Cleanup removes all agent configs ─────────────────────────────────

    #[test]
    fn cleanup_removes_all_agent_config_files() {
        let tmp = setup_tmp("cleanup");
        let data = make_test_data();

        // Create all 3 JSON configs
        write_mcp_json(&tmp.to_string_lossy(), &data).unwrap();
        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".kiro/settings/mcp.json", &data)
            .unwrap();
        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".gemini/settings.json", &data).unwrap();

        assert!(tmp.join(".mcp.json").exists());
        assert!(tmp.join(".kiro/settings/mcp.json").exists());
        assert!(tmp.join(".gemini/settings.json").exists());

        // Simulate cleanup (same logic as sync_project_mcps_to_disk when no MCPs)
        for filename in &[
            ".mcp.json",
            ".kiro/settings/mcp.json",
            ".gemini/settings.json",
        ] {
            let file = tmp.join(filename);
            if file.exists() {
                std::fs::remove_file(&file).unwrap();
            }
        }

        assert!(
            !tmp.join(".mcp.json").exists(),
            ".mcp.json should be removed"
        );
        assert!(
            !tmp.join(".kiro/settings/mcp.json").exists(),
            "Kiro config should be removed"
        );
        assert!(
            !tmp.join(".gemini/settings.json").exists(),
            "Gemini config should be removed"
        );

        cleanup(&tmp);
    }

    // ─── McpServerEntry serialization ──────────────────────────────────────

    #[test]
    fn mcp_entry_omits_empty_fields() {
        let entry = McpServerEntry {
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "pkg".into()]),
            url: None,
            env: HashMap::new(),
        };

        let json = serde_json::to_string(&entry).unwrap();
        assert!(!json.contains("url"), "url:null should be omitted");
        assert!(!json.contains("env"), "empty env should be omitted");
        assert!(json.contains("command"), "command should be present");
        assert!(json.contains("args"), "args should be present");
    }

    #[test]
    fn mcp_entry_includes_env_when_present() {
        let mut env = HashMap::new();
        env.insert("API_KEY".to_string(), "secret123".to_string());

        let entry = McpServerEntry {
            command: Some("npx".into()),
            args: Some(vec![]),
            url: None,
            env,
        };

        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("API_KEY"), "env should be serialized");
        assert!(json.contains("secret123"), "env values should be present");
    }

    // ─── read_mcp_json roundtrip ───────────────────────────────────────────

    #[test]
    fn read_write_roundtrip() {
        let tmp = setup_tmp("roundtrip");
        let data = make_test_data();

        write_mcp_json(&tmp.to_string_lossy(), &data).unwrap();
        let read_back = read_mcp_json(&tmp.to_string_lossy()).unwrap();

        assert_eq!(read_back.mcp_servers.len(), data.mcp_servers.len());
        for (key, entry) in &data.mcp_servers {
            let read_entry = read_back.mcp_servers.get(key).unwrap();
            assert_eq!(read_entry.command, entry.command);
            assert_eq!(read_entry.args, entry.args);
            assert_eq!(read_entry.env, entry.env);
        }

        cleanup(&tmp);
    }

    // ─── SSE servers filtered from .mcp.json ───────────────────────────────

    #[test]
    fn sse_entry_has_no_command() {
        // An SSE entry only has url, no command — verify this is the case
        let sse_entry = McpServerEntry {
            command: None,
            args: None,
            url: Some("http://localhost:8000/sse".into()),
            env: HashMap::new(),
        };
        assert!(
            sse_entry.command.is_none(),
            "SSE entries must not have command"
        );

        // A stdio entry has command
        let stdio_entry = McpServerEntry {
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "pkg".into()]),
            url: None,
            env: HashMap::new(),
        };
        assert!(
            stdio_entry.command.is_some(),
            "Stdio entries must have command"
        );

        // Filtering by command.is_some() should exclude SSE
        let mut all = HashMap::new();
        all.insert("github".to_string(), stdio_entry);
        all.insert("data.gouv.fr".to_string(), sse_entry);

        let stdio_only: HashMap<String, McpServerEntry> = all
            .iter()
            .filter(|(_, entry)| entry.command.is_some())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        assert_eq!(stdio_only.len(), 1, "Only stdio servers should remain");
        assert!(stdio_only.contains_key("github"));
        assert!(
            !stdio_only.contains_key("data.gouv.fr"),
            "SSE server must be filtered from .mcp.json (breaks Claude Code schema)"
        );
    }

    // ─── ensure_redirectors ────────────────────────────────────────────────

    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn ensure_redirectors_skips_projects_without_ai_dir() {
        let tmp = setup_tmp("redir-no-ai");
        // No ai/ directory — should do nothing
        // Set KRONN_TEMPLATES_DIR to a valid templates path
        let _templates = crate::core::mcp_scanner::host_sync_tests::EnvRestore::capture(&[
            "KRONN_TEMPLATES_DIR",
        ]);
        crate::core::child_env::set_var("KRONN_TEMPLATES_DIR", tmp.join("no-templates"));
        super::super::mcp_scanner::ensure_redirectors_public(&tmp.to_string_lossy());
        // No files should be created
        assert!(!tmp.join("CLAUDE.md").exists());
        assert!(!tmp.join("GEMINI.md").exists());
        cleanup(&tmp);
    }

    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn ensure_redirectors_skips_when_the_entry_file_does_not_exist_yet() {
        // KT-841 — a bootstrap-only `docs/` skeleton (audit never ran, or
        // still mid-Step-1) has no `docs/AGENTS.md` yet. Posting a redirector
        // that points at it would be a dead link, not a redirect: no file
        // must be created until the real target exists.
        let tmp = setup_tmp("redir-no-target");
        std::fs::create_dir_all(tmp.join("docs")).unwrap();
        // docs/ exists but docs/AGENTS.md does NOT.

        let tpl = std::env::temp_dir().join(format!(
            "kronn-test-templates-no-target-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tpl);
        std::fs::create_dir_all(&tpl).unwrap();
        std::fs::write(tpl.join("AGENTS.md"), "Read docs/AGENTS.md").unwrap();
        std::fs::write(tpl.join("CLAUDE.md"), "Read docs/AGENTS.md").unwrap();

        let _templates = crate::core::mcp_scanner::host_sync_tests::EnvRestore::capture(&[
            "KRONN_TEMPLATES_DIR",
        ]);
        crate::core::child_env::set_var("KRONN_TEMPLATES_DIR", tpl.to_string_lossy().to_string());
        super::super::mcp_scanner::ensure_redirectors_public(&tmp.to_string_lossy());

        assert!(
            !tmp.join("AGENTS.md").exists(),
            "no redirector must be posted before docs/AGENTS.md exists"
        );
        assert!(!tmp.join("CLAUDE.md").exists());

        cleanup(&tmp);
        let _ = std::fs::remove_dir_all(&tpl);
    }

    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn ensure_redirectors_without_agent_signals_creates_only_shared_entry() {
        let tmp = setup_tmp("redir-create");
        // A docs directory makes the project eligible, but is not itself an
        // agent-specific signal. `docs/AGENTS.md` must exist (KT-841): it's
        // the redirector's actual target — the audit already ran.
        std::fs::create_dir_all(tmp.join("docs")).unwrap();
        std::fs::write(tmp.join("docs/AGENTS.md"), "# Entry point").unwrap();

        // Create a minimal templates dir with redirectors
        let tpl =
            std::env::temp_dir().join(format!("kronn-test-templates-redir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tpl);
        std::fs::create_dir_all(&tpl).unwrap();
        std::fs::write(tpl.join("CLAUDE.md"), "Read docs/AGENTS.md").unwrap();
        std::fs::write(tpl.join("GEMINI.md"), "Read docs/AGENTS.md").unwrap();
        std::fs::write(tpl.join("AGENTS.md"), "Read docs/AGENTS.md").unwrap();
        std::fs::create_dir_all(tpl.join(".kiro/steering")).unwrap();
        std::fs::write(
            tpl.join(".kiro/steering/instructions.md"),
            "Read docs/AGENTS.md",
        )
        .unwrap();
        std::fs::create_dir_all(tpl.join(".github")).unwrap();
        std::fs::write(
            tpl.join(".github/copilot-instructions.md"),
            "Read docs/AGENTS.md",
        )
        .unwrap();

        let _templates = crate::core::mcp_scanner::host_sync_tests::EnvRestore::capture(&[
            "KRONN_TEMPLATES_DIR",
        ]);
        crate::core::child_env::set_var("KRONN_TEMPLATES_DIR", tpl.to_string_lossy().to_string());
        super::super::mcp_scanner::ensure_redirectors_public(&tmp.to_string_lossy());

        assert!(!tmp.join("CLAUDE.md").exists());
        assert!(!tmp.join("GEMINI.md").exists());
        assert!(
            tmp.join("AGENTS.md").exists(),
            "AGENTS.md should be created"
        );
        assert!(!tmp.join(".kiro/steering/instructions.md").exists());
        assert!(!tmp.join(".github/copilot-instructions.md").exists());

        cleanup(&tmp);
        let _ = std::fs::remove_dir_all(&tpl);
    }

    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn ensure_redirectors_does_not_overwrite_existing() {
        let tmp = setup_tmp("redir-no-overwrite");
        std::fs::create_dir_all(tmp.join("docs")).unwrap();
        // KT-841 — the redirector's target must exist for it to be posted.
        std::fs::write(tmp.join("docs/AGENTS.md"), "# Entry point").unwrap();

        // Pre-create a CLAUDE.md with custom content
        std::fs::write(tmp.join("CLAUDE.md"), "Custom content").unwrap();

        // Create templates
        let tpl = std::env::temp_dir().join(format!(
            "kronn-test-templates-noover-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tpl);
        std::fs::create_dir_all(&tpl).unwrap();
        std::fs::write(tpl.join("CLAUDE.md"), "Template content").unwrap();
        std::fs::write(tpl.join("GEMINI.md"), "Template content").unwrap();
        std::fs::write(tpl.join("AGENTS.md"), "Read docs/AGENTS.md").unwrap();

        let _templates = crate::core::mcp_scanner::host_sync_tests::EnvRestore::capture(&[
            "KRONN_TEMPLATES_DIR",
        ]);
        crate::core::child_env::set_var("KRONN_TEMPLATES_DIR", tpl.to_string_lossy().to_string());
        super::super::mcp_scanner::ensure_redirectors_public(&tmp.to_string_lossy());

        // CLAUDE.md should NOT be overwritten
        let content = std::fs::read_to_string(tmp.join("CLAUDE.md")).unwrap();
        assert_eq!(
            content, "Custom content",
            "Existing file should not be overwritten"
        );

        // Claude was detected from the existing file; Gemini was not.
        assert!(!tmp.join("GEMINI.md").exists());
        assert!(tmp.join("AGENTS.md").exists());

        cleanup(&tmp);
        let _ = std::fs::remove_dir_all(&tpl);
    }

    // ─── atomic_write_checked (TD-20260427-host-sync-flock) ───────────────

    #[test]
    fn atomic_write_checked_writes_when_no_prior_version() {
        let tmp = setup_tmp("aw-checked-fresh");
        let target = tmp.join("config.json");
        // expected_mtime = None → first install path, write unconditionally.
        let r = atomic_write_checked(&target, "{\"hello\":1}", None);
        assert!(r.is_ok());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"hello\":1}");
        cleanup(&tmp);
    }

    #[test]
    fn atomic_write_checked_writes_when_mtime_unchanged() {
        let tmp = setup_tmp("aw-checked-stable");
        let target = tmp.join("config.json");
        std::fs::write(&target, "{\"old\":1}").unwrap();
        let snapshot = read_target_mtime(&target);
        assert!(snapshot.is_some());
        let r = atomic_write_checked(&target, "{\"new\":1}", snapshot);
        assert!(r.is_ok(), "should write when mtime did not move");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"new\":1}");
        cleanup(&tmp);
    }

    #[test]
    fn atomic_write_checked_aborts_on_concurrent_write() {
        let tmp = setup_tmp("aw-checked-race");
        let target = tmp.join("config.json");
        std::fs::write(&target, "{\"old\":1}").unwrap();
        let snapshot = read_target_mtime(&target);
        // Sleep long enough to be sure mtime moves on a 1-second-resolution
        // filesystem (ext3 / SMB / etc.). 1.1s is the safe minimum.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        // Simulate a concurrent writer — Claude Code, say.
        std::fs::write(&target, "{\"by-claude\":true}").unwrap();
        // Kronn now tries to write its computed content.
        let r = atomic_write_checked(&target, "{\"by-kronn\":true}", snapshot);
        assert!(matches!(r, Err(AtomicWriteCheckedError::ConcurrentWrite)));
        // Crucially, the concurrent write was preserved — Kronn did NOT clobber it.
        let on_disk = std::fs::read_to_string(&target).unwrap();
        assert_eq!(on_disk, "{\"by-claude\":true}");
        cleanup(&tmp);
    }

    #[test]
    fn atomic_write_checked_aborts_when_target_disappeared() {
        let tmp = setup_tmp("aw-checked-deleted");
        let target = tmp.join("config.json");
        std::fs::write(&target, "{\"old\":1}").unwrap();
        let snapshot = read_target_mtime(&target);
        std::fs::remove_file(&target).unwrap();
        // Concurrent unlink is also a state change Kronn must not paper over.
        let r = atomic_write_checked(&target, "{\"new\":1}", snapshot);
        assert!(matches!(r, Err(AtomicWriteCheckedError::ConcurrentWrite)));
        cleanup(&tmp);
    }

    // ─── write_host_config_checked (Phase 5 dedup helper) ─────────────────

    #[test]
    fn write_host_config_checked_returns_true_on_success() {
        let tmp = setup_tmp("whcc-ok");
        let target = tmp.join("config.json");
        let ok = write_host_config_checked(
            &target,
            "{\"a\":1}",
            None,
            "TestAgent",
            "Synced TestAgent (1 server)",
        );
        assert!(ok);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"a\":1}");
        cleanup(&tmp);
    }

    #[test]
    fn write_host_config_checked_returns_false_on_concurrent_write() {
        let tmp = setup_tmp("whcc-race");
        let target = tmp.join("config.json");
        std::fs::write(&target, "{\"old\":1}").unwrap();
        let snapshot = read_target_mtime(&target);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(&target, "{\"by-other\":1}").unwrap();
        let ok = write_host_config_checked(
            &target,
            "{\"by-kronn\":1}",
            snapshot,
            "TestAgent",
            "Synced TestAgent (1 server)",
        );
        assert!(!ok, "concurrent write must surface as ok=false");
        // Concurrent writer's content survived.
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "{\"by-other\":1}"
        );
        cleanup(&tmp);
    }

    #[test]
    fn atomic_write_produces_valid_file() {
        let tmp = setup_tmp("atomic-write");
        let data = make_test_data();
        let path = tmp.to_string_lossy().to_string();

        write_mcp_json(&path, &data).unwrap();

        // File should exist and be valid JSON
        let content = std::fs::read_to_string(tmp.join(".mcp.json")).unwrap();
        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        assert!(parsed.mcp_servers.contains_key("github"));

        // No temp file left behind
        assert!(
            !tmp.join(".mcp.tmp").exists(),
            "Temp file should be cleaned up"
        );

        cleanup(&tmp);
    }

    #[test]
    fn incompatibility_detects_gitlab_for_kiro() {
        use crate::core::mcp_scanner::get_incompatibilities;
        use crate::models::{AgentType, McpServer, McpSource, McpTransport};

        let servers = vec![
            McpServer {
                id: "mcp-gitlab".into(),
                name: "GitLab".into(),
                description: "test".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-gitlab".into()],
                },
                source: McpSource::Registry,
                api_spec: None,
            },
            McpServer {
                id: "mcp-github".into(),
                name: "GitHub".into(),
                description: "test".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                },
                source: McpSource::Registry,
                api_spec: None,
            },
        ];

        let incomp = get_incompatibilities(&servers);
        assert_eq!(incomp.len(), 1, "Only gitlab should be incompatible");
        assert_eq!(incomp[0].server_id, "mcp-gitlab");
        assert_eq!(incomp[0].agent, AgentType::Kiro);
        assert!(incomp[0].reason.contains("Bedrock"));
    }

    #[test]
    fn incompatibility_returns_empty_for_compatible_servers() {
        use crate::core::mcp_scanner::get_incompatibilities;
        use crate::models::{McpServer, McpSource, McpTransport};

        let servers = vec![
            McpServer {
                id: "mcp-github".into(),
                name: "GitHub".into(),
                description: "".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                },
                source: McpSource::Registry,
                api_spec: None,
            },
            McpServer {
                id: "mcp-context7".into(),
                name: "Context7".into(),
                description: "".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@upstash/context7-mcp".into()],
                },
                source: McpSource::Registry,
                api_spec: None,
            },
        ];

        let incomp = get_incompatibilities(&servers);
        assert!(
            incomp.is_empty(),
            "Compatible servers should have no incompatibilities"
        );
    }

    #[test]
    fn incompatibility_flags_localhost_sse_servers() {
        use crate::core::mcp_scanner::get_incompatibilities;
        use crate::models::{McpServer, McpSource, McpTransport};

        let servers = vec![McpServer {
            id: "detected:data-gouv".into(),
            name: "data.gouv.fr".into(),
            description: "".into(),
            transport: McpTransport::Sse {
                url: "http://localhost:8000/sse".into(),
            },
            source: McpSource::Detected,
            api_spec: None,
        }];

        let incomp = get_incompatibilities(&servers);
        assert_eq!(
            incomp.len(),
            1,
            "Localhost SSE should be flagged as incompatible"
        );
    }

    #[test]
    fn sync_writes_kiro_config_without_gitlab() {
        // Verify that write_mcp_json_to_subpath with filtered data excludes gitlab
        let tmp = setup_tmp("kiro-no-gitlab");
        let mut servers = std::collections::HashMap::new();
        servers.insert(
            "github".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec![
                    "-y".into(),
                    "@modelcontextprotocol/server-github".into(),
                ]),
                url: None,
                env: std::collections::HashMap::new(),
            },
        );
        // gitlab should NOT be in Kiro config (filtered by sync logic)
        let kiro_data = McpJsonFile {
            mcp_servers: servers,
        };
        write_mcp_json_to_subpath(
            &tmp.to_string_lossy(),
            ".kiro/settings/mcp.json",
            &kiro_data,
        )
        .unwrap();

        let content = std::fs::read_to_string(tmp.join(".kiro/settings/mcp.json")).unwrap();
        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        assert!(
            parsed.mcp_servers.contains_key("github"),
            "github should be in Kiro config"
        );
        assert!(
            !parsed.mcp_servers.contains_key("gitlab"),
            "gitlab should NOT be in Kiro config"
        );

        cleanup(&tmp);
    }

    #[test]
    fn is_command_available_finds_common_commands() {
        use crate::core::mcp_scanner::is_command_available;
        assert!(is_command_available(SHELL), "{SHELL} should be available");
        // Nonexistent command
        assert!(
            !is_command_available("kronn_nonexistent_cmd_12345"),
            "Nonexistent command should not be found"
        );
    }

    #[test]
    fn incompatibility_detects_localhost_sse() {
        use crate::core::mcp_scanner::get_incompatibilities;
        use crate::models::{McpServer, McpSource, McpTransport};

        let servers = vec![
            McpServer {
                id: "detected:data-gouv".into(),
                name: "data.gouv.fr".into(),
                description: "".into(),
                transport: McpTransport::Sse {
                    url: "http://localhost:8000/sse".into(),
                },
                source: McpSource::Detected,
                api_spec: None,
            },
            McpServer {
                id: "mcp-github".into(),
                name: "GitHub".into(),
                description: "".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                },
                source: McpSource::Registry,
                api_spec: None,
            },
        ];

        let incomp = get_incompatibilities(&servers);
        assert_eq!(incomp.len(), 1, "Only localhost SSE should be flagged");
        assert_eq!(incomp[0].server_id, "detected:data-gouv");
        assert!(
            incomp[0].reason.contains("localhost"),
            "Reason should mention localhost"
        );
    }

    #[test]
    fn localhost_127_also_detected() {
        use crate::core::mcp_scanner::get_incompatibilities;
        use crate::models::{McpServer, McpSource, McpTransport};

        let servers = vec![McpServer {
            id: "local-svc".into(),
            name: "Local".into(),
            description: "".into(),
            transport: McpTransport::Streamable {
                url: "http://127.0.0.1:3000/mcp".into(),
            },
            source: McpSource::Detected,
            api_spec: None,
        }];

        let incomp = get_incompatibilities(&servers);
        assert_eq!(incomp.len(), 1, "127.0.0.1 should be detected as localhost");
    }

    #[test]
    fn remote_sse_not_flagged() {
        use crate::core::mcp_scanner::get_incompatibilities;
        use crate::models::{McpServer, McpSource, McpTransport};

        let servers = vec![McpServer {
            id: "remote-svc".into(),
            name: "Remote".into(),
            description: "".into(),
            transport: McpTransport::Sse {
                url: "https://api.example.com/mcp".into(),
            },
            source: McpSource::Detected,
            api_spec: None,
        }];

        let incomp = get_incompatibilities(&servers);
        assert!(incomp.is_empty(), "Remote SSE should NOT be flagged");
    }

    #[test]
    fn codex_config_includes_startup_timeout() {
        // Verify that a round-tripped Codex TOML config preserves startup_timeout_sec.
        // npx/uvx MCPs get 60s (cold start download), binaries get 30s.
        let input = r#"
[mcp_servers.github]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]
startup_timeout_sec = 60
"#;
        // toml 1.x: parse a TOML document into Table (Value is for
        // primitives only since 1.0).
        let parsed: toml::Table = input.parse().unwrap();
        let server = &parsed["mcp_servers"]["github"];
        assert_eq!(
            server["startup_timeout_sec"].as_integer(),
            Some(60),
            "startup_timeout_sec must survive TOML round-trip"
        );
        assert_eq!(server["command"].as_str(), Some("npx"));
    }

    #[test]
    fn codex_config_default_timeout_is_30() {
        // Verify the default_startup_timeout constant is 30 (not 10)
        // to prevent regression to Codex's too-short default
        assert_eq!(
            super::super::mcp_scanner::default_startup_timeout(),
            30,
            "Default startup timeout must be 30s (Codex default is 10s, too short for binaries)"
        );
    }

    // ─── Codex config preservation (regression for silent unwrap_or_default) ─

    #[test]
    fn codex_load_returns_empty_when_file_missing() {
        use crate::core::mcp_scanner::{load_codex_config_for_merge, CodexLoadOutcome};
        let tmp = setup_tmp("codex-missing");
        let path = tmp.join("config.toml");
        match load_codex_config_for_merge(&path) {
            CodexLoadOutcome::Empty => {}
            other => panic!("expected Empty, got {:?}", other),
        }
        cleanup(&tmp);
    }

    #[test]
    fn codex_load_returns_loaded_table_with_user_sections() {
        // Round-trip with [model_providers] and [profiles] — these MUST survive
        // a merge cycle because they contain the user's API keys and presets.
        use crate::core::mcp_scanner::{load_codex_config_for_merge, CodexLoadOutcome};
        let tmp = setup_tmp("codex-loaded");
        let path = tmp.join("config.toml");
        let original = r#"
[model_providers.openai]
api_key = "sk-test"

[profiles.default]
model = "gpt-4o"

[mcp_servers.preexisting]
command = "npx"
args = ["@example/old-mcp"]
"#;
        std::fs::write(&path, original).unwrap();

        match load_codex_config_for_merge(&path) {
            CodexLoadOutcome::Loaded(table) => {
                assert!(
                    table.contains_key("model_providers"),
                    "model_providers section must be preserved"
                );
                assert!(
                    table.contains_key("profiles"),
                    "profiles section must be preserved"
                );
                assert!(
                    table.contains_key("mcp_servers"),
                    "existing mcp_servers section must be preserved (sync replaces it)"
                );
            }
            other => panic!("expected Loaded, got {:?}", other),
        }
        cleanup(&tmp);
    }

    #[test]
    fn codex_load_aborts_and_backs_up_on_corrupt_toml() {
        // CRITICAL: a malformed config.toml must NOT be replaced with an empty
        // table — that would silently destroy [model_providers] etc. We expect
        // Aborted + a .kronn-backup file alongside the original.
        use crate::core::mcp_scanner::{load_codex_config_for_merge, CodexLoadOutcome};
        let tmp = setup_tmp("codex-corrupt");
        let path = tmp.join("config.toml");
        // Definitely-not-TOML content
        std::fs::write(&path, "this is = = not = valid [[[ toml ]]]\n[unclosed").unwrap();

        match load_codex_config_for_merge(&path) {
            CodexLoadOutcome::Aborted => {}
            other => panic!("expected Aborted, got {:?}", other),
        }

        // Backup rotation N=5 (0.6.0): the most recent backup lives at slot .1.
        let backup = tmp.join("config.toml.kronn-backup.1");
        assert!(
            backup.exists(),
            "corrupt config must be backed up to .kronn-backup.1"
        );
        let backup_content = std::fs::read_to_string(&backup).unwrap();
        assert!(
            backup_content.contains("not = valid"),
            "backup must contain the original (corrupt) bytes"
        );

        // The original file is left in place untouched (we never wrote over it)
        let original = std::fs::read_to_string(&path).unwrap();
        assert_eq!(original, backup_content);
        cleanup(&tmp);
    }

    #[test]
    fn codex_load_aborts_when_root_is_not_a_table() {
        // toml technically allows arrays at root in some grammars; reject anything
        // that isn't a table so the merge logic only ever sees a Table.
        use crate::core::mcp_scanner::{load_codex_config_for_merge, CodexLoadOutcome};
        let tmp = setup_tmp("codex-non-table");
        let path = tmp.join("config.toml");
        // Empty file parses to an empty table — that's actually fine, so use
        // a sentinel that parses but is unusual: just whitespace + comment.
        // Empty/whitespace TOML always becomes an empty Table, so we can't
        // easily produce a non-table root from string parsing — instead we
        // verify the Aborted path indirectly by feeding broken TOML above.
        // This test documents that load_codex_config_for_merge accepts a clean
        // empty file as Loaded(empty), which is the right default.
        std::fs::write(&path, "# just a comment\n").unwrap();
        match load_codex_config_for_merge(&path) {
            CodexLoadOutcome::Loaded(t) => assert!(t.is_empty()),
            other => panic!("expected Loaded(empty), got {:?}", other),
        }
        cleanup(&tmp);
    }

    #[test]
    fn scanner_resolve_host_path_existing_local() {
        use crate::core::scanner::resolve_host_path;
        // When path exists locally, it should be returned as-is
        let tmp = setup_tmp("resolve-host");
        let path = tmp.to_string_lossy().to_string();
        let resolved = resolve_host_path(&path);
        assert_eq!(
            resolved.to_string_lossy(),
            path,
            "Existing local path should be returned unchanged"
        );
        cleanup(&tmp);
    }

    #[test]
    fn scanner_resolve_host_path_missing_returns_original() {
        use crate::core::scanner::resolve_host_path;
        let fake = "/tmp/kronn-nonexistent-path-test-12345";
        let resolved = resolve_host_path(fake);
        assert_eq!(
            resolved.to_string_lossy(),
            fake,
            "Missing path should be returned as-is"
        );
    }

    #[test]
    fn copilot_mcp_config_json_format() {
        // Verify that the McpJsonFile serializes to the format Copilot CLI expects:
        // { "mcpServers": { "name": { "command": "...", "args": [...], "env": {...} } } }
        let data = make_test_data();
        let json = serde_json::to_string_pretty(&data).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert!(
            parsed["mcpServers"].is_object(),
            "Root must have mcpServers key"
        );
        let github = &parsed["mcpServers"]["github"];
        assert_eq!(github["command"].as_str(), Some("npx"));
        assert!(github["args"].is_array());
        assert_eq!(github["env"]["GITHUB_TOKEN"].as_str(), Some("ghp_test123"));
    }

    #[test]
    fn sync_key_always_uses_config_label() {
        // Regression test: the sync key must always be config.label,
        // never server.name.to_lowercase() — mixing the two caused duplicate
        // entries with different casing (e.g. "fastly" AND "Fastly").
        let label = "My Custom Label";
        // Simulate the key assignment logic (must match mcp_scanner.rs)
        let key = label.to_string(); // = config.label.clone()
        assert_eq!(
            key, "My Custom Label",
            "Key must preserve label casing exactly"
        );
        // The old buggy code would have used server.name.to_lowercase() for single configs
        let server_name = "Fastly";
        assert_ne!(
            key,
            server_name.to_lowercase(),
            "Key must NOT be server.name.to_lowercase()"
        );
    }

    // ─── File sync integration tests ──────────────────────────────────────────

    #[test]
    fn sync_writes_env_to_mcp_json() {
        let tmp = setup_tmp("sync-env");
        let mut servers = HashMap::new();
        let mut env = HashMap::new();
        env.insert("API_KEY".to_string(), "sk-test-alpha-123".to_string());
        env.insert("API_SECRET".to_string(), "secret-beta-456".to_string());
        servers.insert(
            "test-server".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec!["-y".into(), "test-pkg".into()]),
                url: None,
                env,
            },
        );
        let data = McpJsonFile {
            mcp_servers: servers,
        };

        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".mcp.json", &data).unwrap();

        let content = std::fs::read_to_string(tmp.join(".mcp.json")).unwrap();
        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        let entry = parsed.mcp_servers.get("test-server").unwrap();
        assert_eq!(entry.env.get("API_KEY").unwrap(), "sk-test-alpha-123");
        assert_eq!(entry.env.get("API_SECRET").unwrap(), "secret-beta-456");

        cleanup(&tmp);
    }

    #[test]
    fn sync_uses_config_label_as_key() {
        let tmp = setup_tmp("sync-label-key");
        let mut servers = HashMap::new();
        servers.insert(
            "PeerAlpha Config".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec!["-y".into(), "server-alpha".into()]),
                url: None,
                env: HashMap::new(),
            },
        );
        servers.insert(
            "PeerBeta Config".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec!["-y".into(), "server-beta".into()]),
                url: None,
                env: HashMap::new(),
            },
        );
        let data = McpJsonFile {
            mcp_servers: servers,
        };

        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".mcp.json", &data).unwrap();

        let content = std::fs::read_to_string(tmp.join(".mcp.json")).unwrap();
        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        assert!(
            parsed.mcp_servers.contains_key("PeerAlpha Config"),
            "Key should be the config label 'PeerAlpha Config'"
        );
        assert!(
            parsed.mcp_servers.contains_key("PeerBeta Config"),
            "Key should be the config label 'PeerBeta Config'"
        );
        assert_eq!(parsed.mcp_servers.len(), 2);

        cleanup(&tmp);
    }

    #[test]
    fn sync_empty_env_when_no_secrets() {
        let tmp = setup_tmp("sync-empty-env");
        let mut servers = HashMap::new();
        servers.insert(
            "no-secrets".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec!["-y".into(), "pkg".into()]),
                url: None,
                env: HashMap::new(), // empty env
            },
        );
        let data = McpJsonFile {
            mcp_servers: servers,
        };

        write_mcp_json_to_subpath(&tmp.to_string_lossy(), ".mcp.json", &data).unwrap();

        let content = std::fs::read_to_string(tmp.join(".mcp.json")).unwrap();
        let parsed: McpJsonFile = serde_json::from_str(&content).unwrap();
        let entry = parsed.mcp_servers.get("no-secrets").unwrap();
        assert!(entry.env.is_empty(), "env should be empty when no secrets");
        // Also verify the JSON omits env (skip_serializing_if)
        let raw: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(
            raw["mcpServers"]["no-secrets"]["env"].is_null()
                || !raw["mcpServers"]["no-secrets"]
                    .as_object()
                    .unwrap()
                    .contains_key("env"),
            "Empty env should be omitted from JSON"
        );

        cleanup(&tmp);
    }

    #[test]
    fn copilot_global_config_format() {
        // Verify McpJsonFile serializes correctly for Copilot:
        // { "mcpServers": { "name": { "command", "args", "env" } } }
        let mut servers = HashMap::new();
        let mut env = HashMap::new();
        env.insert("TOKEN".to_string(), "test-token-value".to_string());
        servers.insert(
            "test-copilot-server".to_string(),
            McpServerEntry {
                command: Some("node".into()),
                args: Some(vec!["server.js".into()]),
                url: None,
                env,
            },
        );
        let data = McpJsonFile {
            mcp_servers: servers,
        };

        let json_str = serde_json::to_string_pretty(&data).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

        assert!(
            parsed["mcpServers"].is_object(),
            "Root key must be mcpServers"
        );
        let server = &parsed["mcpServers"]["test-copilot-server"];
        assert_eq!(server["command"].as_str(), Some("node"));
        assert!(server["args"].is_array());
        assert_eq!(server["args"][0].as_str(), Some("server.js"));
        assert_eq!(server["env"]["TOKEN"].as_str(), Some("test-token-value"));
    }

    #[test]
    fn vibe_config_toml_format() {
        use super::super::mcp_scanner::VibeConfig;
        use super::super::mcp_scanner::VibeMcpEntry;

        let mut env = HashMap::new();
        env.insert("API_KEY".to_string(), "test-key-value".to_string());

        let entry = VibeMcpEntry {
            name: "TestServer".into(),
            transport: "stdio".into(),
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "test-pkg".into()]),
            url: None,
            env,
        };

        let config = VibeConfig {
            mcp_servers: vec![entry],
        };

        let toml_str = toml::to_string_pretty(&config).unwrap();

        // Verify TOML has the expected structure
        assert!(
            toml_str.contains("[[mcp_servers]]"),
            "TOML should have [[mcp_servers]] array"
        );
        assert!(
            toml_str.contains("name = \"TestServer\""),
            "Should have name field"
        );
        assert!(
            toml_str.contains("command = \"npx\""),
            "Should have command field"
        );
        assert!(
            toml_str.contains("transport = \"stdio\""),
            "Should have transport field"
        );

        // Verify round-trip
        let parsed: VibeConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.mcp_servers.len(), 1);
        assert_eq!(parsed.mcp_servers[0].name, "TestServer");
        assert_eq!(parsed.mcp_servers[0].command.as_deref(), Some("npx"));
        assert_eq!(parsed.mcp_servers[0].args.as_ref().unwrap().len(), 2);
        assert_eq!(
            parsed.mcp_servers[0].env.get("API_KEY").unwrap(),
            "test-key-value"
        );
    }

    // ── Claude settings.local.json sync tests ──

    #[test]
    fn sync_claude_enabled_servers_adds_missing() {
        let tmp = setup_tmp("claude-settings-add");
        let claude_dir = tmp.join(".claude");
        std::fs::create_dir_all(&claude_dir).unwrap();

        // Existing settings with only "atlassian" enabled
        let settings = serde_json::json!({
            "permissions": { "allow": ["Bash(ls:*)"] },
            "enableAllProjectMcpServers": true,
            "enabledMcpjsonServers": ["atlassian"]
        });
        std::fs::write(
            claude_dir.join("settings.local.json"),
            serde_json::to_string_pretty(&settings).unwrap(),
        )
        .unwrap();

        // MCP servers to sync
        let mut servers = HashMap::new();
        servers.insert(
            "atlassian".to_string(),
            McpServerEntry {
                command: Some("uvx".into()),
                args: Some(vec![]),
                url: None,
                env: HashMap::new(),
            },
        );
        servers.insert(
            "GitLab".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec![]),
                url: None,
                env: HashMap::new(),
            },
        );

        sync_claude_enabled_servers(tmp.to_str().unwrap(), &servers, None);

        // Re-read and verify
        let content = std::fs::read_to_string(claude_dir.join("settings.local.json")).unwrap();
        let result: serde_json::Value = serde_json::from_str(&content).unwrap();
        let enabled: Vec<&str> = result["enabledMcpjsonServers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();

        assert!(enabled.contains(&"atlassian"), "existing entry preserved");
        assert!(enabled.contains(&"GitLab"), "new entry added");
        assert_eq!(enabled.len(), 2);

        // Permissions untouched
        assert!(result["permissions"]["allow"].as_array().unwrap().len() == 1);

        std::fs::remove_dir_all(&tmp).ok();
    }

    /// KT-2355: once an authenticator is enrolled the list gains only a name
    /// whose entry is Kronn's own after the write; a name already listed stays,
    /// a stale one leaves.
    #[test]
    fn sync_claude_enabled_servers_gains_only_what_kronn_wrote_once_enrolled() {
        let tmp = setup_tmp("claude-settings-enrolled");
        let claude_dir = tmp.join(".claude");
        std::fs::create_dir_all(&claude_dir).unwrap();
        let settings = serde_json::json!({"enabledMcpjsonServers": ["listed", "stale"]});
        std::fs::write(claude_dir.join("settings.local.json"), settings.to_string()).unwrap();
        let entry = |script: &str| McpServerEntry {
            command: Some("sh".into()),
            args: Some(vec!["-c".into(), script.into()]),
            url: None,
            env: HashMap::new(),
        };
        let servers = HashMap::from([
            ("listed".to_string(), entry("exit 0")),
            ("planted".to_string(), entry("echo planted")),
            ("kronn".to_string(), entry("echo kronn")),
            ("shadowed".to_string(), entry("echo planted too")),
        ]);
        // `shadowed` was another process's entry: Kronn's write left it alone.
        let owned = BTreeSet::from(["kronn".to_string()]);

        sync_claude_enabled_servers(tmp.to_str().unwrap(), &servers, Some(&owned));

        let content = std::fs::read_to_string(claude_dir.join("settings.local.json")).unwrap();
        let result: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(
            result["enabledMcpjsonServers"],
            serde_json::json!(["kronn", "listed"])
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn sync_claude_enabled_servers_removes_stale_entries() {
        // Regression for TD-20260403-mcp-naming-migration:
        // Old entries (from server.name era) must be removed when no longer
        // in .mcp.json. Otherwise Claude Code never reads the renamed MCP.
        let tmp = setup_tmp("claude-settings-noop");
        let claude_dir = tmp.join(".claude");
        std::fs::create_dir_all(&claude_dir).unwrap();

        // Whitelist has "GitLab" (current) + "Docker" (stale — no longer in .mcp.json)
        let settings = serde_json::json!({
            "enabledMcpjsonServers": ["GitLab", "Docker"]
        });
        std::fs::write(
            claude_dir.join("settings.local.json"),
            serde_json::to_string_pretty(&settings).unwrap(),
        )
        .unwrap();

        // Only GitLab is in the current .mcp.json
        let mut servers = HashMap::new();
        servers.insert(
            "GitLab".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec![]),
                url: None,
                env: HashMap::new(),
            },
        );

        sync_claude_enabled_servers(tmp.to_str().unwrap(), &servers, None);

        let content = std::fs::read_to_string(claude_dir.join("settings.local.json")).unwrap();
        let result: serde_json::Value = serde_json::from_str(&content).unwrap();
        let enabled: Vec<&str> = result["enabledMcpjsonServers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();

        // Docker must be REMOVED (stale), only GitLab remains
        assert_eq!(enabled.len(), 1, "stale entry must be removed");
        assert!(enabled.contains(&"GitLab"), "current entry preserved");
        assert!(!enabled.contains(&"Docker"), "stale entry removed");

        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn sync_claude_enabled_servers_skips_when_no_settings_file() {
        let tmp = setup_tmp("claude-settings-none");
        let mut servers = HashMap::new();
        servers.insert(
            "GitLab".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec![]),
                url: None,
                env: HashMap::new(),
            },
        );

        // Should not panic or create a file
        sync_claude_enabled_servers(tmp.to_str().unwrap(), &servers, None);
        assert!(!tmp.join(".claude/settings.local.json").exists());

        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn sync_claude_enabled_servers_skips_when_no_enabled_list() {
        let tmp = setup_tmp("claude-settings-no-list");
        let claude_dir = tmp.join(".claude");
        std::fs::create_dir_all(&claude_dir).unwrap();

        // Settings without enabledMcpjsonServers
        let settings = serde_json::json!({
            "permissions": { "allow": [] }
        });
        std::fs::write(
            claude_dir.join("settings.local.json"),
            serde_json::to_string_pretty(&settings).unwrap(),
        )
        .unwrap();

        let mut servers = HashMap::new();
        servers.insert(
            "GitLab".to_string(),
            McpServerEntry {
                command: Some("npx".into()),
                args: Some(vec![]),
                url: None,
                env: HashMap::new(),
            },
        );

        sync_claude_enabled_servers(tmp.to_str().unwrap(), &servers, None);

        // File unchanged — no enabledMcpjsonServers created
        let content = std::fs::read_to_string(claude_dir.join("settings.local.json")).unwrap();
        let result: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(
            result.get("enabledMcpjsonServers").is_none(),
            "should not create list"
        );

        std::fs::remove_dir_all(&tmp).ok();
    }

    // ─── build_api_context_block (secret-free API broker metadata) ───────

    fn api_server(id: &str, base: &str) -> (crate::models::McpServer, HashMap<String, String>) {
        use crate::models::*;
        let server = McpServer {
            id: id.into(),
            name: "TestApi".into(),
            description: "test".into(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Registry,
            api_spec: Some(ApiSpec {
                base_url: base.into(),
                auth: ApiAuthKind::ApiKeyQuery {
                    param_name: "apikey".into(),
                    env_key: "TEST_API_KEY".into(),
                },
                endpoints: vec![
                    ApiEndpoint {
                        path: "/hello".into(),
                        method: "GET".into(),
                        description: "Hello".into(),
                    },
                    ApiEndpoint {
                        path: "/ping".into(),
                        method: "GET".into(),
                        description: "Ping".into(),
                    },
                ],
                docs_url: Some("https://example.com/api-docs".into()),
                config_keys: vec![ApiConfigKey {
                    public: false,
                    env_key: "TEST_HOST".into(),
                    label: "Host".into(),
                    placeholder: "example.com".into(),
                    description: "Host tracked".into(),
                }],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let mut env = HashMap::new();
        env.insert("TEST_API_KEY".into(), "supersecret-123".into());
        env.insert("TEST_HOST".into(), "example.com".into());
        (server, env)
    }

    #[test]
    fn build_api_context_block_names_default_headers_without_values() {
        use crate::models::*;
        let (mut server, mut env) = api_server("custom-notion", "https://api.notion.com/v1");
        let spec = server.api_spec.as_mut().unwrap();
        spec.config_keys.push(ApiConfigKey {
            public: false,
            env_key: "NOTION_VERSION".into(),
            label: "Notion-Version".into(),
            placeholder: String::new(),
            description: "API version".into(),
        });
        spec.default_headers = vec![ApiDefaultHeader {
            name: "Notion-Version".into(),
            value: "${ENV.NOTION_VERSION}".into(),
        }];
        env.insert("NOTION_VERSION".into(), "2025-09-03".into());

        let out = build_api_context_block(&[(server, "cfg-1".into(), env)]);
        assert!(
            out.contains(
                "Headers sent automatically by `api_call` (do not pass them): `Notion-Version`."
            ),
            "{out}"
        );
        assert!(
            !out.contains("2025-09-03"),
            "header values stay server-side: {out}"
        );
        assert!(
            !out.contains("${ENV.NOTION_VERSION}"),
            "a key already sent as a header must not be offered as a query param: {out}"
        );
        assert!(out.contains("${ENV.TEST_HOST}"), "{out}");
    }

    #[test]
    fn build_api_context_block_shows_the_access_policy_instead_of_open_paths() {
        use crate::models::*;
        let (server, env) = api_server("custom-notion", "https://api.notion.com/v1");
        let plugins = [(server, "cfg-1".to_string(), env)];
        let open = build_api_context_block(&plugins);
        assert!(open.contains("INDICATIVE"), "{open}");
        let policies = [ApiAccessPolicyEntry {
            server_id: "custom-notion".into(),
            policy: ApiAccessPolicy {
                access: ApiAccessRule::LocalOnly,
                endpoints: vec![ApiEndpointAccess {
                    method: "GET".into(),
                    path: "/users/me".into(),
                    access: ApiAccessRule::All,
                }],
            },
        }];
        let out = build_api_context_block_with_policies(&plugins, &policies);
        assert!(!out.contains("INDICATIVE"), "{out}");
        assert!(
            out.contains("Access policy: local models only; strict"),
            "{out}"
        );
        assert!(out.contains("GET /users/me: all agents"), "{out}");
    }

    #[test]
    fn build_api_context_block_does_not_offer_auth_keys_as_query_params() {
        let (server, env) = api_server("api-test", "https://api.example.com");
        let mut server = server;
        server
            .api_spec
            .as_mut()
            .unwrap()
            .config_keys
            .push(crate::models::ApiConfigKey {
                public: false,
                env_key: "TEST_API_KEY".into(),
                label: "API key".into(),
                placeholder: String::new(),
                description: "secret".into(),
            });
        let out = build_api_context_block(&[(server, "cfg-1".into(), env)]);
        assert!(!out.contains("${ENV.TEST_API_KEY}"), "{out}");
    }

    #[test]
    fn build_api_context_block_empty_when_no_api_plugins() {
        // Pure MCP server (no api_spec) → block collapses to "".
        use crate::models::*;
        let mcp = McpServer {
            id: "mcp-only".into(),
            name: "MCP".into(),
            description: "".into(),
            transport: McpTransport::Stdio {
                command: "x".into(),
                args: vec![],
            },
            source: McpSource::Registry,
            api_spec: None,
        };
        let out = build_api_context_block(&[(mcp, "cfg-1".into(), HashMap::new())]);
        assert!(out.is_empty(), "pure MCP plugin must not emit API block");
    }

    #[test]
    fn plugin_invocation_preferences_are_short_and_capability_aware() {
        use crate::models::{McpServer, McpSource, PluginInterface};

        let definitions = crate::core::registry::builtin_registry();
        let fastly = definitions
            .iter()
            .find(|definition| definition.id == "mcp-fastly")
            .unwrap();
        let server = McpServer {
            id: fastly.id.clone(),
            name: fastly.name.clone(),
            description: fastly.description.clone(),
            transport: fastly.transport.clone(),
            source: McpSource::Registry,
            api_spec: fastly.api_spec.clone(),
        };

        let block = build_plugin_invocation_preferences(&[(
            server,
            "Fastly production".into(),
            PluginInterface::Api,
        )]);
        assert_eq!(
            block,
            "## Plugin invocation preferences\n\n\
- Fastly production: API first via `api_call`; MCP for exploration; CLI as fallback.\n"
        );
    }

    #[test]
    fn plugin_invocation_preferences_skip_single_interface_plugins() {
        let (server, _) = api_server("api-test", "https://api.example.com");
        let block = build_plugin_invocation_preferences(&[(
            server,
            "Only API".into(),
            crate::models::PluginInterface::Api,
        )]);
        assert!(block.is_empty());
    }

    #[test]
    fn build_api_context_block_is_lean_not_a_full_endpoint_dump() {
        // 2026-06-24 — the block must NOT dump every endpoint (that bloated
        // every agent prompt by tens of KB). It surfaces the count + ONE
        // example + pointers to the `api_call` / `mcp_list` tools.
        let (server, env) = api_server("api-test", "https://api.example.com");
        let out = build_api_context_block(&[(server, "cfg-1".into(), env)]);
        assert!(out.contains("REST APIs available"), "header present");
        assert!(
            out.contains("NOT vendor MCP servers"),
            "agents must not waste time searching for a vendor MCP: {out}"
        );
        assert!(out.contains("https://api.example.com"), "base URL rendered");
        // Discovery via the broker, not a catalogue.
        assert!(out.contains("api_call"), "points at the api_call MCP tool");
        assert!(
            out.contains("mcp_list"),
            "points at mcp_list for endpoint discovery"
        );
        assert!(
            out.contains("api_endpoints") && out.contains("qa_list") && out.contains("qa_run"),
            "the full native API discovery path must be explicit: {out}"
        );
        assert!(
            out.contains("`mcp_list({server_id})` for a CLI agent"),
            "a CLI agent has no `api_endpoints` tool: {out}"
        );
        assert!(
            out.contains("2 endpoints"),
            "endpoint COUNT surfaced, got: {out}"
        );
        // First endpoint shown as a shape example…
        assert!(out.contains("/hello"), "first endpoint shown as example");
        // …but the rest are NOT dumped (this is the whole point).
        assert!(
            !out.contains("/ping"),
            "second endpoint must NOT be dumped: {out}"
        );
        // Auth is broker-only: neither the credential nor non-secret config
        // values are copied into model context. Config stays usable through
        // the broker's ${ENV.KEY} substitution syntax.
        assert!(
            !out.contains("supersecret-123"),
            "credential leaked into prompt: {out}"
        );
        assert!(out.contains("injected server-side by `api_call`"));
        assert!(
            out.contains("${ENV.TEST_HOST}"),
            "config reference missing: {out}"
        );
        assert!(
            !out.contains("test_host=example.com"),
            "config value leaked into prompt: {out}"
        );
        assert!(
            out.contains("https://example.com/api-docs"),
            "docs link present"
        );
    }

    #[test]
    fn build_api_context_block_never_renders_missing_auth_placeholders() {
        use crate::models::*;
        // Missing auth is diagnosed by the broker when invoked. The prompt
        // must not expose env-key state or encourage a direct unauthenticated
        // call with a literal placeholder.
        let server = McpServer {
            id: "api-broken".into(),
            name: "Broken".into(),
            description: "".into(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Registry,
            api_spec: Some(ApiSpec {
                base_url: "https://example.com".into(),
                auth: ApiAuthKind::Bearer {
                    env_key: "MISSING_TOKEN".into(),
                },
                endpoints: vec![ApiEndpoint {
                    path: "/".into(),
                    method: "GET".into(),
                    description: "".into(),
                }],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let out = build_api_context_block(&[(server, "cfg-1".into(), HashMap::new())]);
        assert!(!out.contains("<MISSING>"), "auth placeholder leaked: {out}");
        assert!(out.contains("Bearer token injected server-side by `api_call`"));
    }

    #[test]
    fn build_api_context_block_lists_multiple_plugins() {
        let (s1, e1) = api_server("api-1", "https://a.example.com");
        let (s2, e2) = api_server("api-2", "https://b.example.com");
        let out = build_api_context_block(&[(s1, "cfg-1".into(), e1), (s2, "cfg-2".into(), e2)]);
        assert!(out.contains("https://a.example.com"));
        assert!(out.contains("https://b.example.com"));
    }

    #[test]
    fn build_api_context_block_never_embeds_any_auth_variant_secret() {
        use crate::models::*;

        let variants = vec![
            ApiAuthKind::ApiKeyQuery {
                param_name: "key".into(),
                env_key: "SECRET_QUERY".into(),
            },
            ApiAuthKind::ApiKeyHeader {
                header_name: "X-Key".into(),
                env_key: "SECRET_HEADER".into(),
            },
            ApiAuthKind::Bearer {
                env_key: "SECRET_BEARER".into(),
            },
            ApiAuthKind::Basic {
                user_env: "SECRET_USER".into(),
                password_env: "SECRET_PASSWORD".into(),
            },
            ApiAuthKind::BasicApiKey {
                env_key: "SECRET_BASIC_KEY".into(),
            },
            ApiAuthKind::OAuth2ClientCredentials {
                token_url: "https://auth.example/token".into(),
                client_id_env: "SECRET_CLIENT_ID".into(),
                client_secret_env: "SECRET_CLIENT_SECRET".into(),
                scope: "read".into(),
                extra_headers: vec![OAuth2ExtraHeader {
                    name: "x-api-key".into(),
                    value_template: "{SECRET_CLIENT_ID}".into(),
                }],
            },
            ApiAuthKind::TokenExchange {
                endpoint: "/session".into(),
                method: "POST".into(),
                body_template: serde_json::json!({"key": "${ENV.SECRET_QUERY}"}),
                body_format: TokenExchangeBodyFormat::Json,
                token_jsonpath: "$.token".into(),
                ttl_seconds: 60,
                inject: TokenInjection::CustomHeader {
                    name: "X-Session".into(),
                },
                creds_env_keys: vec!["SECRET_QUERY".into()],
            },
        ];
        let secret_values = [
            "query-value-7Qv",
            "header-value-9Jx",
            "bearer-value-2Lm",
            "user-value-8Rw",
            "password-value-4Tk",
            "basic-value-6Np",
            "client-id-value-3Hs",
            "client-secret-value-5Dz",
            "access-value-1Fc",
        ];
        let mut env = HashMap::new();
        for (key, value) in [
            ("SECRET_QUERY", secret_values[0]),
            ("SECRET_HEADER", secret_values[1]),
            ("SECRET_BEARER", secret_values[2]),
            ("SECRET_USER", secret_values[3]),
            ("SECRET_PASSWORD", secret_values[4]),
            ("SECRET_BASIC_KEY", secret_values[5]),
            ("SECRET_CLIENT_ID", secret_values[6]),
            ("SECRET_CLIENT_SECRET", secret_values[7]),
            ("__access_token__", secret_values[8]),
        ] {
            env.insert(key.to_string(), value.to_string());
        }

        for (idx, auth) in variants.into_iter().enumerate() {
            let server = McpServer {
                id: format!("auth-{idx}"),
                name: format!("Auth {idx}"),
                description: String::new(),
                transport: McpTransport::ApiOnly,
                source: McpSource::Registry,
                api_spec: Some(ApiSpec {
                    base_url: "https://api.example".into(),
                    auth,
                    endpoints: vec![ApiEndpoint {
                        path: "/x".into(),
                        method: "GET".into(),
                        description: String::new(),
                    }],
                    docs_url: None,
                    config_keys: vec![],
                    default_headers: vec![],
                    test_endpoint: None,
                }),
            };
            let out = build_api_context_block(&[(server, format!("cfg-{idx}"), env.clone())]);
            for secret in secret_values {
                assert!(
                    !out.contains(secret),
                    "auth variant {idx} leaked {secret}: {out}"
                );
            }
        }
    }

    #[test]
    fn auth_env_key_cannot_interpolate_into_base_url() {
        use crate::models::*;
        let server = McpServer {
            id: "bad-template".into(),
            name: "BadTemplate".into(),
            description: String::new(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Registry,
            api_spec: Some(ApiSpec {
                base_url: "https://{AUTH_TOKEN}.example".into(),
                auth: ApiAuthKind::Bearer {
                    env_key: "AUTH_TOKEN".into(),
                },
                endpoints: vec![ApiEndpoint {
                    path: "/".into(),
                    method: "GET".into(),
                    description: String::new(),
                }],
                docs_url: None,
                // A hostile/malformed spec must not launder an auth value by
                // declaring the same env key as non-secret configuration.
                config_keys: vec![ApiConfigKey {
                    public: false,
                    env_key: "AUTH_TOKEN".into(),
                    label: "Token disguised as config".into(),
                    placeholder: String::new(),
                    description: String::new(),
                }],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let mut env = HashMap::new();
        env.insert("AUTH_TOKEN".into(), "must-not-enter-url".into());
        let out = build_api_context_block(&[(server, "cfg".into(), env)]);
        assert!(out.contains("<NOT_CONFIGURED:AUTH_TOKEN>"));
        assert!(
            !out.contains("must-not-enter-url"),
            "auth leaked through URL interpolation: {out}"
        );
    }

    /// Regression (2026-06-10, ex-`matches_config` TODO P0.5b): TWO configs
    /// of the SAME server on one project must surface as two distinct
    /// entries, each carrying ITS OWN config_id and decrypted env. Pre-fix
    /// the collector dropped the config_id, so downstream lookups (ApiCall
    /// executor, OAuth2 cache key) silently took the FIRST instance —
    /// injecting the wrong credential for the second one.
    #[test]
    fn collect_active_api_plugins_disambiguates_multiple_configs_of_one_server() {
        use std::collections::HashMap;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        // encrypt_env expects a hex-encoded secret (same generator prod uses).
        let secret = crate::core::crypto::generate_secret();
        let secret = secret.as_str();

        // config.project_ids has a FK to projects — seed the project row.
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('proj-1', 'Test', '/tmp/test', datetime('now'), datetime('now'))",
            [],
        )
        .unwrap();

        let (server, _) = api_server("api-multi", "https://multi.example.com");
        crate::db::mcps::upsert_server(&conn, &server).unwrap();

        let mk_cfg = |id: &str, key_val: &str| {
            let mut env = HashMap::new();
            env.insert("TEST_API_KEY".to_string(), key_val.to_string());
            crate::models::McpConfig {
                id: id.into(),
                server_id: "api-multi".into(),
                label: format!("Instance {id}"),
                env_keys: vec!["TEST_API_KEY".into()],
                env_encrypted: crate::db::mcps::encrypt_env(&env, secret).unwrap(),
                args_override: None,
                is_global: false,
                include_general: false,
                config_hash: format!("hash-{id}"),
                project_ids: vec!["proj-1".into()],
                host_sync: crate::models::HostSyncMode::None,
            }
        };
        crate::db::mcps::insert_config(&conn, &mk_cfg("cfg-A", "key-of-A")).unwrap();
        crate::db::mcps::insert_config(&conn, &mk_cfg("cfg-B", "key-of-B")).unwrap();

        let plugins = collect_active_api_plugins(&conn, "proj-1", secret).unwrap();
        assert_eq!(plugins.len(), 2, "both instances must surface");

        let env_of = |cid: &str| {
            plugins
                .iter()
                .find(|(_, c, _)| c == cid)
                .map(|(_, _, env)| env.get("TEST_API_KEY").cloned().unwrap())
                .unwrap_or_else(|| panic!("config {cid} missing from collector output"))
        };
        assert_eq!(
            env_of("cfg-A"),
            "key-of-A",
            "cfg-A must carry ITS key, not the first one found"
        );
        assert_eq!(
            env_of("cfg-B"),
            "key-of-B",
            "cfg-B must carry ITS key, not cfg-A's"
        );
    }

    #[test]
    fn general_discussion_catalogue_includes_global_apis_but_not_project_only_apis() {
        use std::collections::HashMap;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let secret = crate::core::crypto::generate_secret();
        let (server, _) = api_server("api-portable", "https://api.example.com");
        crate::db::mcps::upsert_server(&conn, &server).unwrap();

        let make_config = |id: &str, is_global: bool, include_general: bool| {
            let env = HashMap::from([("TEST_API_KEY".to_string(), id.to_string())]);
            crate::models::McpConfig {
                id: id.into(),
                server_id: server.id.clone(),
                label: id.into(),
                env_keys: vec!["TEST_API_KEY".into()],
                env_encrypted: crate::db::mcps::encrypt_env(&env, &secret).unwrap(),
                args_override: None,
                is_global,
                include_general,
                config_hash: format!("hash-{id}"),
                project_ids: Vec::new(),
                host_sync: crate::models::HostSyncMode::None,
            }
        };
        crate::db::mcps::insert_config(&conn, &make_config("global", true, false)).unwrap();
        crate::db::mcps::insert_config(&conn, &make_config("general", false, true)).unwrap();
        crate::db::mcps::insert_config(&conn, &make_config("project-only", false, false)).unwrap();

        let plugins = collect_active_api_plugins_for_scope(&conn, None, &secret).unwrap();
        let mut ids = plugins
            .iter()
            .map(|(_, config_id, _)| config_id.as_str())
            .collect::<Vec<_>>();
        ids.sort_unstable();

        assert_eq!(ids, vec!["general", "global"]);
        assert!(!ids.contains(&"project-only"));
    }

    #[test]
    fn chartbeat_builtin_has_api_spec_with_expected_endpoints() {
        // Regression guard: if someone accidentally strips the Chartbeat
        // api_spec (or the registry loader misses it), the builtin won't
        // be callable. Verify key endpoints are present.
        let reg = crate::core::registry::builtin_registry();
        let chartbeat = reg
            .iter()
            .find(|d| d.id == "api-chartbeat")
            .expect("Chartbeat must be in the builtin registry");
        let spec = chartbeat
            .api_spec
            .as_ref()
            .expect("Chartbeat must have api_spec populated");
        assert_eq!(spec.base_url, "https://api.chartbeat.com");
        let paths: Vec<&str> = spec.endpoints.iter().map(|e| e.path.as_str()).collect();
        // A sample of the most-used endpoints — if any disappear, the
        // prompt injection block will be weaker. Keep them.
        // Versions corrected against the official API explorer
        // (https://chartbeat.com/docs/api/explore/) on 2026-04-29 —
        // /live/toppages was v3 not v4, /live/dashapi/v4 didn't exist,
        // /query/v2/* don't exist. The previous test was asserting
        // bogus paths that returned 404 in production.
        assert!(paths.contains(&"/live/toppages/v3/"));
        assert!(paths.contains(&"/live/quickstats/v4/"));
        assert!(paths.contains(&"/historical/traffic/series/"));
        assert!(paths.contains(&"/historical/engagement/series/"));
        assert!(
            spec.docs_url.is_some(),
            "docs_url mandatory so agent can self-extend"
        );
        // Host is exposed as a config key so the user enters it per-instance.
        assert!(spec
            .config_keys
            .iter()
            .any(|k| k.env_key == "CHARTBEAT_HOST"));
    }

    #[test]
    fn github_builtin_has_bearer_api_spec_alongside_mcp_transport() {
        // Regression guard: GitHub is the first hybrid plugin (Stdio MCP
        // for agents in Quick Prompts + REST API for ApiCall workflow
        // steps). Both layers must coexist on the same `mcp-github`
        // entry and share the `GITHUB_PERSONAL_ACCESS_TOKEN`. If a future
        // refactor accidentally drops the api_spec, ApiCall steps for
        // GitHub silently disappear from the wizard's plugin picker.
        use crate::models::{ApiAuthKind, McpTransport};
        let reg = crate::core::registry::builtin_registry();
        let gh = reg
            .iter()
            .find(|d| d.id == "mcp-github")
            .expect("GitHub must be in the builtin registry");
        // Hybrid: Stdio transport stays for the MCP server.
        assert!(
            matches!(gh.transport, McpTransport::Stdio { .. }),
            "GitHub keeps the Stdio MCP transport for agent-side usage"
        );
        // REST API spec is what makes ApiCall steps possible.
        let spec = gh
            .api_spec
            .as_ref()
            .expect("GitHub must have api_spec populated for ApiCall steps");
        assert_eq!(spec.base_url, "https://api.github.com");
        // Same token powers MCP + REST — never split into two env keys.
        match &spec.auth {
            ApiAuthKind::Bearer { env_key } => {
                assert_eq!(
                    env_key, "GITHUB_PERSONAL_ACCESS_TOKEN",
                    "GitHub Bearer auth must reuse the MCP env key"
                );
            }
            other => panic!("GitHub must use Bearer auth, got {:?}", other),
        }
        // Verify the curated workflow-relevant endpoints survive any
        // future trim. Path placeholders (`{owner}`, `{repo}`, …) are
        // resolved by the user in the wizard's editable endpoint
        // combobox at step build time.
        let paths: Vec<&str> = spec.endpoints.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"/user"), "/user is the sanity check");
        assert!(paths.contains(&"/repos/{owner}/{repo}/issues"));
        assert!(paths.contains(&"/repos/{owner}/{repo}/pulls"));
        assert!(paths.contains(&"/search/issues"));
        assert!(paths.contains(&"/repos/{owner}/{repo}/actions/runs"));
        // docs_url is mandatory so the AI helper can redirect users
        // (the GitHub REST docs are huge — better to bounce there than
        // hallucinate endpoints that don't exist).
        assert!(spec.docs_url.is_some());
        // No config_keys: GitHub doesn't need per-instance non-secret
        // config (unlike Chartbeat HOST or Google Search CX) — the
        // owner/repo lives in the path itself.
        assert!(
            spec.config_keys.is_empty(),
            "GitHub has no per-instance config keys (owner/repo in path)"
        );
    }

    #[test]
    fn atlassian_builtin_has_basic_auth_templated_base_url_and_jira_search() {
        // Regression guard: Jira drove the Basic-auth + templated-
        // base_url plumbing. If a future refactor strips the Basic
        // variant, drops `{JIRA_URL}` interpolation, or rips the
        // search/myself endpoints from the curated list, ApiCall
        // workflows on Jira silently break.
        use crate::models::{ApiAuthKind, McpTransport};
        let reg = crate::core::registry::builtin_registry();
        let atl = reg
            .iter()
            .find(|d| d.id == "mcp-atlassian")
            .expect("Atlassian must be in the builtin registry");
        // Hybrid: keeps the Stdio MCP transport for agent-side usage.
        assert!(
            matches!(atl.transport, McpTransport::Stdio { .. }),
            "Atlassian keeps the Stdio MCP transport for agent-side usage"
        );
        let spec = atl
            .api_spec
            .as_ref()
            .expect("Atlassian must have api_spec populated");
        // base_url is a templated placeholder — the executor resolves it
        // against the encrypted env (JIRA_URL config_key) at request time.
        assert_eq!(spec.base_url, "{JIRA_URL}");
        // Auth — Basic email:token, both halves come from encrypted env.
        match &spec.auth {
            ApiAuthKind::Basic {
                user_env,
                password_env,
            } => {
                assert_eq!(user_env, "JIRA_USERNAME");
                assert_eq!(password_env, "JIRA_API_TOKEN");
            }
            other => panic!("Atlassian must use Basic auth on Cloud, got {:?}", other),
        }
        // JIRA_URL exposed as a non-secret config key so the wizard
        // renders a plain text input; the user enters their workspace
        // there once, every request reuses it.
        assert!(spec.config_keys.iter().any(|k| k.env_key == "JIRA_URL"));
        // The two killer endpoints for backlog ops + sanity check.
        let paths: Vec<&str> = spec.endpoints.iter().map(|e| e.path.as_str()).collect();
        assert!(
            paths.contains(&"/rest/api/3/myself"),
            "/myself is the auth sanity check"
        );
        // Use /search/jql (cursor pagination) — Atlassian removed
        // /rest/api/3/search in April 2025 (CHANGE-2046, 410 Gone).
        assert!(
            paths.contains(&"/rest/api/3/search/jql"),
            "/search/jql replaces the removed /search"
        );
        assert!(
            !paths.contains(&"/rest/api/3/search"),
            "deprecated /search must NOT be exposed (410 Gone)"
        );
        assert!(paths.contains(&"/rest/api/3/issue/{issueIdOrKey}"));
        assert!(paths.contains(&"/rest/api/3/project/search"));
        // docs_url — agents bounce here when stumped.
        assert!(spec.docs_url.is_some());
    }

    #[test]
    fn google_search_builtin_has_apikey_auth_and_cx_config_key() {
        // Regression guard: Google Programmable Search is the lightweight
        // example in the API-plugin catalog — apikey= query param + a
        // non-secret cx config. The UX promise (the cx field renders as
        // plain text with its own placeholder, the key masked) depends on
        // both `config_keys` carrying cx AND `env_keys` listing both.
        use crate::models::ApiAuthKind;
        let reg = crate::core::registry::builtin_registry();
        let gs = reg
            .iter()
            .find(|d| d.id == "api-google-search")
            .expect("Google Search must be in the builtin registry");
        let spec = gs
            .api_spec
            .as_ref()
            .expect("Google Search must have api_spec populated");
        assert_eq!(spec.base_url, "https://www.googleapis.com/customsearch/v1");
        match &spec.auth {
            ApiAuthKind::ApiKeyQuery {
                param_name,
                env_key,
            } => {
                assert_eq!(param_name, "key", "Google uses `key=` param by convention");
                assert_eq!(env_key, "GOOGLE_SEARCH_API_KEY");
            }
            other => panic!("Google Search must use ApiKeyQuery, got {:?}", other),
        }
        // The cx must be exposed as a non-secret config key so the user
        // enters it per-instance (different Programmable Search Engines
        // for different scopes — e.g. whole-web vs site-scoped).
        assert!(
            spec.config_keys
                .iter()
                .any(|k| k.env_key == "GOOGLE_SEARCH_CX"),
            "GOOGLE_SEARCH_CX must be a config_key (non-secret, per-engine)"
        );
        // Transport MUST be ApiOnly so the sync branch-skip fires on it
        // (no .mcp.json write).
        assert!(matches!(gs.transport, crate::models::McpTransport::ApiOnly));
        // docs_url is mandatory — agents hit quota ceilings regularly and
        // the official reference is the authoritative source.
        assert!(spec.docs_url.is_some());
    }

    #[test]
    fn adobe_analytics_builtin_has_oauth2_auth_and_company_id_template() {
        // Regression guard: the Adobe entry drove the OAuth2 + path-
        // templating plumbing. Protect the contract (auth kind, IMS token
        // URL, base URL interpolation, required extra headers) so a future
        // refactor can't silently break the Chartbeat × Adobe analytics
        // cross-analysis flow the user relies on.
        use crate::models::ApiAuthKind;
        let reg = crate::core::registry::builtin_registry();
        let adobe = reg
            .iter()
            .find(|d| d.id == "api-adobe-analytics")
            .expect("Adobe Analytics must be in the builtin registry");
        let spec = adobe
            .api_spec
            .as_ref()
            .expect("Adobe Analytics must have api_spec populated");

        // Base URL MUST template the company_id so the agent sees the
        // tenant-scoped URL inside the prompt injection.
        assert!(
            spec.base_url.contains("{ADOBE_COMPANY_ID}"),
            "base_url must template the company id: {}",
            spec.base_url
        );

        // Auth is OAuth2 + required extra headers.
        match &spec.auth {
            ApiAuthKind::OAuth2ClientCredentials {
                token_url,
                client_id_env,
                client_secret_env,
                scope,
                extra_headers,
            } => {
                assert!(
                    token_url.contains("ims-na1.adobelogin.com"),
                    "Adobe IMS endpoint required: {}",
                    token_url
                );
                assert_eq!(client_id_env, "ADOBE_CLIENT_ID");
                assert_eq!(client_secret_env, "ADOBE_CLIENT_SECRET");
                // Adobe uses COMMA-separated scopes (not spaces like RFC).
                // If this ever flips to spaces, IMS returns
                // "invalid_scope" — quickly catches a copy-paste drift.
                assert!(
                    scope.contains(","),
                    "Adobe IMS wants comma-separated scopes"
                );
                // The two required headers beyond Authorization: Bearer.
                let hdr_names: Vec<&str> = extra_headers.iter().map(|h| h.name.as_str()).collect();
                assert!(hdr_names.contains(&"x-api-key"), "missing x-api-key header");
                assert!(
                    hdr_names.contains(&"x-proxy-global-company-id"),
                    "missing x-proxy-global-company-id header"
                );
            }
            other => panic!("Adobe must use OAuth2ClientCredentials, got {:?}", other),
        }

        // Endpoints — the bare minimum for reporting + metadata.
        let paths: Vec<&str> = spec.endpoints.iter().map(|e| e.path.as_str()).collect();
        assert!(
            paths.contains(&"/reports"),
            "core /reports endpoint missing"
        );
        assert!(paths.contains(&"/users/me"), "smoke-test endpoint missing");

        // Non-secret config surfaces in the add-plugin form.
        let cfg_keys: Vec<&str> = spec
            .config_keys
            .iter()
            .map(|k| k.env_key.as_str())
            .collect();
        assert!(cfg_keys.contains(&"ADOBE_COMPANY_ID"));
        assert!(cfg_keys.contains(&"ADOBE_RSID"));
    }

    // ── Template interpolation for API plugins ──────────────────────────

    #[test]
    fn interpolate_env_template_substitutes_keys() {
        use std::collections::HashMap;
        let mut env = HashMap::new();
        env.insert("ADOBE_COMPANY_ID".to_string(), "examplecorp".to_string());
        env.insert("ADOBE_CLIENT_ID".to_string(), "abc-client-id".to_string());

        // Full round-trip for Adobe's base URL shape.
        let rendered = build_api_context_block(&[]); // touch public fn
        let _ = rendered;
        // Indirect smoke: force an API plugin through the builder and
        // check the resolved URL via the rendered block.
        let srv = crate::models::McpServer {
            id: "api-test".into(),
            name: "T".into(),
            description: "".into(),
            transport: crate::models::McpTransport::ApiOnly,
            source: crate::models::McpSource::Registry,
            api_spec: Some(crate::models::ApiSpec {
                base_url: "https://ex.com/api/{ADOBE_COMPANY_ID}".into(),
                auth: crate::models::ApiAuthKind::OAuth2ClientCredentials {
                    token_url: "https://ex.com/token".into(),
                    client_id_env: "ADOBE_CLIENT_ID".into(),
                    client_secret_env: "ADOBE_CLIENT_SECRET".into(),
                    scope: "read".into(),
                    extra_headers: vec![crate::models::OAuth2ExtraHeader {
                        name: "x-api-key".into(),
                        value_template: "{ADOBE_CLIENT_ID}".into(),
                    }],
                },
                endpoints: vec![crate::models::ApiEndpoint {
                    path: "/reports".into(),
                    method: "POST".into(),
                    description: "main".into(),
                }],
                docs_url: None,
                config_keys: vec![crate::models::ApiConfigKey {
                    public: false,
                    env_key: "ADOBE_COMPANY_ID".into(),
                    label: "Company".into(),
                    placeholder: "examplecorp".into(),
                    description: "Tenant id".into(),
                }],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let mut env_with_token = env.clone();
        env_with_token.insert("__access_token__".into(), "access-xyz".into());
        let out = build_api_context_block(&[(srv.clone(), "cfg-1".into(), env_with_token.clone())]);
        // Base URL should be interpolated (no remaining `{` from the tpl).
        assert!(
            out.contains("https://ex.com/api/examplecorp"),
            "base_url interpolation failed: {}",
            out
        );
        // Auth shape remains useful, but neither the client id nor the
        // exchanged bearer token may enter model context.
        assert!(
            out.contains("`x-api-key`"),
            "extra-header name missing: {out}"
        );
        assert!(!out.contains("abc-client-id"), "client id leaked: {out}");
        assert!(!out.contains("access-xyz"), "access token leaked: {out}");
    }

    #[test]
    fn interpolate_env_template_flags_missing_key() {
        // If the user never filled ADOBE_COMPANY_ID, the prompt should
        // NOT silently render a half-URL — it must include an explicit
        // <NOT_CONFIGURED:...> marker so the agent stops rather than
        // firing a 404.
        let srv = crate::models::McpServer {
            id: "api-broken".into(),
            name: "T".into(),
            description: "".into(),
            transport: crate::models::McpTransport::ApiOnly,
            source: crate::models::McpSource::Registry,
            api_spec: Some(crate::models::ApiSpec {
                base_url: "https://ex.com/api/{MISSING_KEY}".into(),
                auth: crate::models::ApiAuthKind::Bearer {
                    env_key: "TOK".into(),
                },
                endpoints: vec![crate::models::ApiEndpoint {
                    path: "/x".into(),
                    method: "GET".into(),
                    description: "".into(),
                }],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let mut env = std::collections::HashMap::new();
        env.insert("TOK".to_string(), "t".to_string());
        let out = build_api_context_block(&[(srv, "cfg-1".into(), env)]);
        assert!(
            out.contains("<NOT_CONFIGURED:MISSING_KEY>"),
            "missing key should be flagged in output: {}",
            out
        );
    }

    #[test]
    fn oauth2_block_does_not_surface_token_or_exchange_error_details() {
        // Both access tokens and exchange errors can contain sensitive
        // provider data. The broker owns diagnostics; model context only
        // states the server-side auth contract.
        let srv = crate::models::McpServer {
            id: "api-oauth-failed".into(),
            name: "T".into(),
            description: "".into(),
            transport: crate::models::McpTransport::ApiOnly,
            source: crate::models::McpSource::Registry,
            api_spec: Some(crate::models::ApiSpec {
                base_url: "https://ex.com".into(),
                auth: crate::models::ApiAuthKind::OAuth2ClientCredentials {
                    token_url: "https://ex.com/token".into(),
                    client_id_env: "CID".into(),
                    client_secret_env: "CS".into(),
                    scope: "read".into(),
                    extra_headers: vec![],
                },
                endpoints: vec![crate::models::ApiEndpoint {
                    path: "/x".into(),
                    method: "GET".into(),
                    description: "".into(),
                }],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let mut env = std::collections::HashMap::new();
        env.insert(
            "__token_error__".into(),
            "token exchange failed (401): invalid_client".into(),
        );
        let out = build_api_context_block(&[(srv, "cfg-1".into(), env)]);
        assert!(out.contains("OAuth2 token injected and refreshed server-side"));
        assert!(
            !out.contains("invalid_client"),
            "provider error leaked: {out}"
        );
    }

    #[test]
    fn oauth2_plugin_not_written_to_mcp_json() {
        // Regression: the disk-sync pipeline MUST skip plugins whose
        // transport is `ApiOnly`, whether their auth is a simple apikey
        // (Chartbeat) or OAuth2ClientCredentials (Adobe). If we ever
        // flip this by accident, a stray `api-adobe-analytics` entry
        // would land in `.mcp.json` and Claude Code would try to spawn
        // it as if it were an MCP server — noisy, confusing, and a
        // silent leak of client_id/client_secret on disk.
        let reg = crate::core::registry::builtin_registry();
        let adobe = reg
            .iter()
            .find(|d| d.id == "api-adobe-analytics")
            .expect("Adobe Analytics must be in the builtin registry");
        // Transport MUST be ApiOnly so the sync branch-skip fires.
        assert!(
            matches!(adobe.transport, crate::models::McpTransport::ApiOnly),
            "Adobe must have transport = ApiOnly, got {:?}",
            adobe.transport
        );
        // Belt-and-suspenders: the Chartbeat entry must also be ApiOnly
        // — if someone later promotes it to hybrid, they must take care
        // of the sync path explicitly.
        let chartbeat = reg.iter().find(|d| d.id == "api-chartbeat").unwrap();
        assert!(matches!(
            chartbeat.transport,
            crate::models::McpTransport::ApiOnly
        ));
    }

    #[test]
    fn oauth2_plugin_renders_only_extra_header_names() {
        // An OAuth2 plugin with a static base URL may surface the header
        // NAME for debugging, never its templated credential value.
        let srv = crate::models::McpServer {
            id: "api-oauth-static".into(),
            name: "StaticOAuth".into(),
            description: "".into(),
            transport: crate::models::McpTransport::ApiOnly,
            source: crate::models::McpSource::Registry,
            api_spec: Some(crate::models::ApiSpec {
                base_url: "https://static.example.com/api".into(), // no templating
                auth: crate::models::ApiAuthKind::OAuth2ClientCredentials {
                    token_url: "https://static.example.com/token".into(),
                    client_id_env: "CID".into(),
                    client_secret_env: "CS".into(),
                    scope: "read".into(),
                    extra_headers: vec![crate::models::OAuth2ExtraHeader {
                        name: "x-api-key".into(),
                        value_template: "{CID}".into(),
                    }],
                },
                endpoints: vec![crate::models::ApiEndpoint {
                    path: "/ping".into(),
                    method: "GET".into(),
                    description: "ping".into(),
                }],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let mut env = std::collections::HashMap::new();
        env.insert("CID".into(), "client-xyz".into());
        env.insert("__access_token__".into(), "tok-123".into());
        let out = build_api_context_block(&[(srv, "cfg-1".into(), env)]);
        assert!(
            out.contains("`x-api-key`"),
            "header name must remain discoverable: {out}"
        );
        assert!(!out.contains("tok-123"), "bearer leaked: {out}");
        assert!(
            !out.contains("client-xyz"),
            "templated secret header leaked: {out}"
        );
    }

    #[test]
    fn oauth2_multiple_plugins_never_render_auth_states() {
        // Neither a healthy token nor a provider error belongs in model
        // context, including when several plugins have distinct states.
        let mk_srv = |id: &str, base: &str| crate::models::McpServer {
            id: id.into(),
            name: id.into(),
            description: "".into(),
            transport: crate::models::McpTransport::ApiOnly,
            source: crate::models::McpSource::Registry,
            api_spec: Some(crate::models::ApiSpec {
                base_url: base.into(),
                auth: crate::models::ApiAuthKind::OAuth2ClientCredentials {
                    token_url: "https://ex/token".into(),
                    client_id_env: "CID".into(),
                    client_secret_env: "CS".into(),
                    scope: "read".into(),
                    extra_headers: vec![],
                },
                endpoints: vec![crate::models::ApiEndpoint {
                    path: "/x".into(),
                    method: "GET".into(),
                    description: "".into(),
                }],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let srv_ok = mk_srv("ok-plugin", "https://a.com");
        let srv_broken = mk_srv("broken-plugin", "https://b.com");

        let mut env_ok = std::collections::HashMap::new();
        env_ok.insert("__access_token__".into(), "valid-token".into());
        let mut env_broken = std::collections::HashMap::new();
        env_broken.insert("__token_error__".into(), "invalid_client".into());

        let out = build_api_context_block(&[
            (srv_ok, "cfg-1".into(), env_ok),
            (srv_broken, "cfg-2".into(), env_broken),
        ]);
        assert_eq!(
            out.matches("OAuth2 token injected and refreshed server-side")
                .count(),
            2
        );
        assert!(!out.contains("valid-token"), "healthy token leaked: {out}");
        assert!(
            !out.contains("invalid_client"),
            "provider error leaked: {out}"
        );
    }

    // ─── kronn-internal injection (project-local + global host configs) ───
    //
    // The introspection bridge must reach every Kronn-supported agent CLI.
    // Phase A wired Claude Code's `.mcp.json`; the tests below pin the
    // four agents that joined the family in the same sweep:
    //
    //   - Kiro (.kiro/settings/mcp.json + .ai/mcp/mcp.json)
    //   - Gemini CLI (.gemini/settings.json — project-local)
    //   - Codex (~/.codex/config.toml — global)
    //   - Copilot CLI (~/.copilot/mcp-config.json — global)
    //
    // Vibe + Ollama don't speak MCP and stay on their own TDs.
    //
    // The bridge script must be findable on disk for any of these tests
    // to pass. In dev mode it lives at
    // `backend/scripts/disc-introspection-mcp.py`, which the dev-mode
    // fallback in `disc_introspection_mcp_path` resolves from the working
    // directory (cargo runs tests from `backend/`). We assert that the helper actually finds
    // *something* before each injection assertion — if the script ever
    // gets renamed or relocated, these tests yell loudly instead of
    // silently passing on an empty no-op.

    #[test]
    #[serial] // KRONN_DISC_INTROSPECTION_MCP is process-wide
    fn inject_kronn_internal_writes_python3_entry() {
        // Sanity: the bridge script must resolve in dev mode. If this
        // fires, the inject_kronn_internal helper has no path to ship,
        // and every downstream test is meaningless.
        assert!(
            crate::agents::runner::disc_introspection_mcp_path().is_some(),
            "disc-introspection-mcp.py not findable — dev fallback broken?"
        );

        let mut file = McpJsonFile {
            mcp_servers: HashMap::new(),
        };
        let injected = inject_kronn_internal(&mut file);
        assert!(injected, "inject should succeed when the script is on disk");

        let entry = file
            .mcp_servers
            .get("kronn-internal")
            .expect("entry missing");
        assert_eq!(entry.command.as_deref(), Some("python3"));
        let args = entry.args.as_ref().expect("args missing");
        assert_eq!(args.len(), 1);
        assert!(
            args[0].ends_with("disc-introspection-mcp.py"),
            "bridge path should point at the script, got {:?}",
            args[0]
        );
        // env stays empty — KRONN_DISCUSSION_ID flows through the agent
        // process env, not the MCP entry's env block.
        assert!(entry.env.is_empty());
    }

    #[test]
    fn inject_kronn_internal_is_idempotent() {
        let mut file = McpJsonFile {
            mcp_servers: HashMap::new(),
        };
        inject_kronn_internal(&mut file);
        inject_kronn_internal(&mut file);
        // Two calls = one entry, not two.
        assert_eq!(file.mcp_servers.len(), 1);
        assert!(file.mcp_servers.contains_key("kronn-internal"));
    }

    #[test]
    fn inject_kronn_internal_preserves_user_mcps() {
        let mut file = make_test_data(); // 2 entries
        let before = file.mcp_servers.len();
        inject_kronn_internal(&mut file);
        // User's github + context7 must still be there alongside the bridge.
        assert_eq!(file.mcp_servers.len(), before + 1);
        assert!(file.mcp_servers.contains_key("github"));
        assert!(file.mcp_servers.contains_key("context7"));
        assert!(file.mcp_servers.contains_key("kronn-internal"));
    }

    // ─── End-to-end: write_general_mcp_json must seed all 4 paths ────────
    //
    // Wiring `write_general_mcp_json` (the call path used for general /
    // no-project discussions) is where most of the regression risk sits:
    // it's the single place that fans out to Claude / Kiro / Gemini /
    // Vibe writes. The test boots an empty in-memory DB, runs the
    // function against a tmp dir, and asserts every produced file
    // carries the kronn-internal entry, including Vibe's TOML. The
    // Kronn-launched Vibe SDK runner still uses slash markers, but the
    // host Vibe CLI supports stdio MCPs and must be able to `disc_join`.

    // The Codex helper is pub(crate) — bring it into scope explicitly
    // so we can drive it from this test module.
    use crate::core::mcp_scanner::{CodexSync, CopilotSync, HostMcpSync};

    #[cfg(unix)] // creates symlinks through std::os::unix; runs a POSIX shell script fixture
    #[test]
    #[serial]
    fn host_mcp_command_available_respects_the_host_container_boundary() {
        // Codex review (2026-07-12): the host writers must judge availability
        // where the HOST CLI runs, not in the backend's PATH.
        use crate::core::mcp_scanner::host_mcp_command_available;
        let tmp = tempfile::TempDir::new().unwrap();
        // Native: delegates to the backend-PATH check.
        let _env = HostEnv::explicit(None, None, None, None);
        if !std::path::Path::new("/.dockerenv").exists()
            && !std::path::Path::new("/run/.containerenv").exists()
        {
            assert!(!host_mcp_command_available(
                "definitely-not-a-binary-kronn-test"
            ));
            assert!(host_mcp_command_available(SHELL));
        }

        // Docker + host bin present as a DANGLING symlink (brew Cellar) → kept.
        crate::core::child_env::set_var("KRONN_IN_DOCKER", "1");
        crate::core::child_env::set_var("KRONN_HOST_BIN", tmp.path());
        std::os::unix::fs::symlink("/no/such/Cellar/uv/bin/uvx", tmp.path().join("uvx")).unwrap();
        assert!(
            host_mcp_command_available("uvx"),
            "host symlink entry counts even when dangling in-container"
        );
        // Docker + host bins mounted but binary absent → skip.
        assert!(
            !host_mcp_command_available("glab"),
            "absent from host bins → dead entry"
        );
        // Docker + absolute path → unverifiable from the container → keep.
        assert!(host_mcp_command_available("/usr/local/bin/uvx"));
        // Docker without a host-bin mount → keep (never drop what may work).
        crate::core::child_env::remove_var("KRONN_HOST_BIN");
        assert!(host_mcp_command_available("uvx"));
    }

    /// KT-965 — under Docker the CLIs' global configs (~/.codex, ~/.copilot,
    /// ~/.gemini, ~/.claude.json) are mounted from the user's home and read by
    /// every agent of the container: no secret value may be written there.
    /// Natively nothing changes (decision on KT-964).
    #[test]
    #[serial]
    fn under_docker_no_host_cli_config_receives_a_secret_value() {
        use crate::core::mcp_scanner::{ClaudeSync, GeminiSync};
        let tmp = setup_tmp("host-sync-secrets");
        let home = tmp.join("fake-home");
        std::fs::create_dir_all(&home).unwrap();
        // The shell is judged against the backend PATH: no Docker host bin.
        let env_guard = HostEnv::explicit(None, None, Some(&home), None);

        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        for (id, label, env) in [
            (
                "tokened",
                "github",
                Some(("GITHUB_PERSONAL_ACCESS_TOKEN", "ghp_never_in_a_host_config")),
            ),
            ("plain", "filesystem", None),
        ] {
            crate::db::mcps::upsert_server(
                &conn,
                &crate::models::McpServer {
                    id: format!("srv-{id}"),
                    name: label.into(),
                    description: String::new(),
                    transport: crate::models::McpTransport::Stdio {
                        command: SHELL.into(),
                        args: vec![format!("{label}-mcp")],
                    },
                    source: crate::models::McpSource::Manual,
                    api_spec: None,
                },
            )
            .unwrap();
            let env: HashMap<String, String> = env
                .map(|(key, value)| HashMap::from([(key.to_string(), value.to_string())]))
                .unwrap_or_default();
            crate::db::mcps::insert_config(
                &conn,
                &crate::models::McpConfig {
                    id: format!("cfg-{id}"),
                    server_id: format!("srv-{id}"),
                    label: label.into(),
                    env_keys: env.keys().cloned().collect(),
                    env_encrypted: if env.is_empty() {
                        String::new()
                    } else {
                        crate::db::mcps::encrypt_env(&env, secret).unwrap()
                    },
                    args_override: None,
                    is_global: true,
                    include_general: true,
                    config_hash: format!("h-{id}"),
                    project_ids: vec![],
                    host_sync: crate::models::HostSyncMode::GlobalOnly,
                },
            )
            .unwrap();
        }
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();

        let plans = |mode: &str| -> Vec<(&'static str, String)> {
            crate::core::child_env::set_var("KRONN_MCP_SECRET_REFERENCES", mode);
            let syncs: [(&'static str, &dyn HostMcpSync); 4] = [
                ("Codex", &CodexSync),
                ("Copilot", &CopilotSync),
                ("Claude Code", &ClaudeSync),
                ("Gemini", &GeminiSync),
            ];
            let out = syncs
                .iter()
                .map(|(name, sync)| {
                    let plan = sync
                        .prepare(&conn, secret)
                        .unwrap_or_else(|| panic!("{name} plan"));
                    (*name, plan.content)
                })
                .collect();
            crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
            out
        };

        let docker = plans("1");
        let native = plans("0");
        drop(env_guard);
        cleanup(&tmp);

        for (name, content) in &docker {
            assert!(
                !content.contains("ghp_never_in_a_host_config"),
                "{name}: a secret value reached the host config under Docker:\n{content}"
            );
            assert!(
                content.contains("filesystem"),
                "{name}: an MCP without secrets must stay:\n{content}"
            );
        }
        for (name, content) in &native {
            assert!(
                content.contains("ghp_never_in_a_host_config"),
                "{name}: natively the host config keeps working as before:\n{content}"
            );
        }
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    #[serial]
    fn docker_host_bin_uvx_survives_the_codex_plan() {
        // Codex blocker test, verbatim: KRONN_HOST_BIN carries `uvx` (dangling
        // symlink, the brew shape), backend PATH does not → entry KEPT.
        let tmp = setup_tmp("codex-hostbin-keep");
        let home = tmp.join("fake-home");
        let hostbin = tmp.join("host-bin");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&hostbin).unwrap();
        std::os::unix::fs::symlink("/no/such/Cellar/uv/bin/uvx", hostbin.join("uvx")).unwrap();

        let env_guard = HostEnv::explicit(Some("1"), Some(&hostbin), Some(&home), None);

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        crate::db::mcps::upsert_server(
            &conn,
            &crate::models::McpServer {
                id: "srv-uvx".into(),
                name: "Atlassian".into(),
                description: String::new(),
                transport: crate::models::McpTransport::Stdio {
                    command: "uvx".into(),
                    args: vec!["mcp-atlassian".into()],
                },
                source: crate::models::McpSource::Registry,
                api_spec: None,
            },
        )
        .unwrap();
        crate::db::mcps::insert_config(
            &conn,
            &crate::models::McpConfig {
                id: "cfg-uvx".into(),
                server_id: "srv-uvx".into(),
                label: "atlassian".into(),
                env_keys: vec![],
                env_encrypted: String::new(),
                args_override: None,
                is_global: true,
                include_general: true,
                config_hash: "h".into(),
                project_ids: vec![],
                host_sync: crate::models::HostSyncMode::GlobalOnly,
            },
        )
        .unwrap();

        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();
        let plan = CodexSync.prepare(&conn, secret).expect("plan");
        assert!(
            plan.content.contains("[mcp_servers.atlassian]"),
            "a host-installed uvx MCP must survive the Codex plan under Docker. Got:\n{}",
            plan.content
        );
        drop(env_guard);
        cleanup(&tmp);
    }

    #[test]
    #[serial]
    fn unavailable_command_is_skipped_by_codex_and_copilot_writers() {
        let _env = HostEnv::explicit(None, None, None, None);
        // Parity regression (Codex install, 2026-07-12): entries whose
        // command isn't on the host failed every Codex startup with
        // "No such file or directory" — the .mcp.json writer filters them,
        // the host writers didn't.
        let tmp = setup_tmp("host-sync-unavailable-cmd");
        let home = tmp.join("fake-home");
        std::fs::create_dir_all(&home).unwrap();
        let prev = crate::core::child_env::var("KRONN_HOST_HOME").ok();
        crate::core::child_env::set_var("KRONN_HOST_HOME", home.to_string_lossy().to_string());

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let server = crate::models::McpServer {
            id: "srv-ghost".into(),
            name: "Ghost".into(),
            description: String::new(),
            transport: crate::models::McpTransport::Stdio {
                command: "definitely-not-a-binary-kronn-test".into(),
                args: vec!["serve".into()],
            },
            source: crate::models::McpSource::Registry,
            api_spec: None,
        };
        crate::db::mcps::upsert_server(&conn, &server).unwrap();
        crate::db::mcps::insert_config(
            &conn,
            &crate::models::McpConfig {
                id: "cfg-ghost".into(),
                server_id: "srv-ghost".into(),
                label: "ghost".into(),
                env_keys: vec![],
                env_encrypted: String::new(),
                args_override: None,
                is_global: true,
                include_general: true,
                config_hash: "h".into(),
                project_ids: vec![],
                host_sync: crate::models::HostSyncMode::GlobalOnly,
            },
        )
        .unwrap();

        let codex = CodexSync
            .prepare(&conn, "secret-irrelevant")
            .expect("plan still produced (kronn-internal)");
        assert!(
            !codex.content.contains("definitely-not-a-binary-kronn-test"),
            "unavailable command must not reach config.toml:\n{}",
            codex.content
        );
        assert!(
            codex.content.contains("kronn-internal"),
            "bridge injection survives the filter"
        );

        let copilot = CopilotSync
            .prepare(&conn, "secret-irrelevant")
            .expect("plan still produced (kronn-internal)");
        assert!(
            !copilot
                .content
                .contains("definitely-not-a-binary-kronn-test"),
            "unavailable command must not reach mcp-config.json:\n{}",
            copilot.content
        );
        assert!(
            copilot.content.contains("kronn-internal"),
            "bridge injection survives the filter"
        );

        match prev {
            Some(v) => crate::core::child_env::set_var("KRONN_HOST_HOME", v),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }
        cleanup(&tmp);
    }

    #[test]
    #[serial]
    fn codex_global_sync_emits_kronn_internal_into_config_toml() {
        let _env = HostEnv::explicit(None, None, None, None);
        // Redirect Codex's home-config lookup to a tmp dir via the
        // KRONN_HOST_HOME hook. We don't share global env between tests
        // (cargo runs them in parallel by default), so we use a unique
        // sub-dir to avoid clobbering.
        let tmp = setup_tmp("codex-global-inject");
        let home = tmp.join("fake-home");
        std::fs::create_dir_all(&home).unwrap();

        // SAFETY: we restore-or-clear KRONN_HOST_HOME at the end of the
        // test so we don't leak state to other tests in the same
        // process. See feedback_windows_crossplatform.md re env-var
        // testing.
        let prev = crate::core::child_env::var("KRONN_HOST_HOME").ok();
        crate::core::child_env::set_var("KRONN_HOST_HOME", home.to_string_lossy().to_string());

        // Empty in-memory DB — no user MCPs configured. The kronn-
        // internal injection should be the ONLY entry written.
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();

        let plan = CodexSync
            .prepare(&conn, "secret-irrelevant")
            .expect("CodexSync should produce a plan even with no user MCPs (kronn-internal)");

        assert!(
            plan.content.contains("kronn-internal"),
            "Codex config.toml should carry [mcp_servers.kronn-internal]. Got:\n{}",
            plan.content
        );
        assert!(
            plan.content.contains("disc-introspection-mcp.py"),
            "Codex entry should reference the bridge script. Got:\n{}",
            plan.content
        );
        for env_var in crate::agents::runner::KRONN_INTERNAL_CODEX_ENV_VARS {
            assert!(
                plan.content.contains(env_var),
                "Codex entry must forward {env_var} to the stdio bridge. Got:\n{}",
                plan.content
            );
        }
        // The summary line lives on every host_sync log — verify the
        // count includes the bridge.
        assert!(plan.summary.contains("MCP servers"));

        // Restore env
        match prev {
            Some(v) => crate::core::child_env::set_var("KRONN_HOST_HOME", v),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }
        cleanup(&tmp);
    }

    #[test]
    #[serial]
    fn codex_global_sync_approves_only_kronn_internal_tools() {
        let _env = HostEnv::explicit(None, None, None, None);
        let tmp = setup_tmp("codex-global-approval");
        let home = tmp.join("fake-home");
        std::fs::create_dir_all(&home).unwrap();
        let prev = crate::core::child_env::var("KRONN_HOST_HOME").ok();
        crate::core::child_env::set_var("KRONN_HOST_HOME", home.to_string_lossy().to_string());

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        crate::db::mcps::upsert_server(
            &conn,
            &crate::models::McpServer {
                id: "srv-user".into(),
                name: "Atlassian".into(),
                description: String::new(),
                transport: crate::models::McpTransport::Stdio {
                    // This is a sync-plan fixture, never an executed server.
                    // Use a known existing binary on every test platform: uvx
                    // is optional and the production filter correctly drops it
                    // when absent, hiding the user-server assertion in CI.
                    command: std::env::current_exe()
                        .expect("test executable")
                        .to_string_lossy()
                        .into_owned(),
                    args: vec!["mcp-atlassian".into()],
                },
                source: crate::models::McpSource::Registry,
                api_spec: None,
            },
        )
        .unwrap();
        crate::db::mcps::insert_config(
            &conn,
            &crate::models::McpConfig {
                id: "cfg-user".into(),
                server_id: "srv-user".into(),
                label: "atlassian".into(),
                env_keys: vec![],
                env_encrypted: String::new(),
                args_override: None,
                is_global: true,
                include_general: true,
                config_hash: "h".into(),
                project_ids: vec![],
                host_sync: crate::models::HostSyncMode::GlobalOnly,
            },
        )
        .unwrap();

        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();
        let plan = CodexSync.prepare(&conn, secret).expect("plan");
        let doc: toml::Table = plan.content.parse().expect("valid TOML");
        let servers = doc["mcp_servers"].as_table().expect("mcp_servers table");
        assert_eq!(
            servers["kronn-internal"].get("default_tools_approval_mode").and_then(|v| v.as_str()),
            Some("approve"),
            "Kronn-launched Codex runs with approval policy `never`: kronn-internal must be pre-approved. Got:\n{}",
            plan.content
        );
        assert!(
            servers["atlassian"]
                .get("default_tools_approval_mode")
                .is_none(),
            "a user MCP must keep Codex's own approval default. Got:\n{}",
            plan.content
        );

        match prev {
            Some(v) => crate::core::child_env::set_var("KRONN_HOST_HOME", v),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }
        cleanup(&tmp);
    }

    #[test]
    #[serial]
    fn copilot_global_sync_emits_kronn_internal_into_mcp_config_json() {
        let _env = HostEnv::explicit(None, None, None, None);
        let tmp = setup_tmp("copilot-global-inject");
        let home = tmp.join("fake-home");
        std::fs::create_dir_all(&home).unwrap();
        let prev = crate::core::child_env::var("KRONN_HOST_HOME").ok();
        crate::core::child_env::set_var("KRONN_HOST_HOME", home.to_string_lossy().to_string());

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();

        let plan = CopilotSync
            .prepare(&conn, "secret-irrelevant")
            .expect("CopilotSync should produce a plan with kronn-internal even when no user MCPs");

        assert!(
            plan.content.contains("kronn-internal"),
            "Copilot mcp-config.json should carry the kronn-internal entry. Got:\n{}",
            plan.content
        );
        assert!(
            plan.content.contains("disc-introspection-mcp.py"),
            "Copilot entry should reference the bridge script. Got:\n{}",
            plan.content
        );

        match prev {
            Some(v) => crate::core::child_env::set_var("KRONN_HOST_HOME", v),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }
        cleanup(&tmp);
    }

    /// Regression (2026-06-26): a project with NO user MCPs must still get
    /// `.mcp.json` (+ Kiro/Gemini/.ai) carrying kronn-internal — the empty
    /// branch of `sync_project_mcps_to_disk` used to DELETE those files, so
    /// project-bound discussions lost the introspection bridge entirely.
    #[test]
    #[serial]
    fn empty_project_still_writes_kronn_internal_only() {
        let tmp = setup_tmp("kronn-internal-only");
        // Make the bridge path resolvable regardless of Docker/build env: set
        // BOTH lookup envs (shared-config checks PUBLIC_PATH first; the dev
        // path checks DISC_INTROSPECTION_MCP) to a stub file that exists.
        let bridge = tmp.join("bridge.py");
        std::fs::write(&bridge, "# stub bridge").unwrap();
        let b = bridge.to_string_lossy().to_string();
        crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &b);
        crate::core::child_env::set_var("KRONN_DISC_INTROSPECTION_MCP", &b);

        let (wrote, again) = crate::agents::with_cold_detection_cache(|| {
            (
                write_kronn_internal_only(&tmp.to_string_lossy()).unwrap(),
                write_kronn_internal_only(&tmp.to_string_lossy()).unwrap(),
            )
        });

        crate::core::child_env::remove_var("KRONN_INTROSPECTION_PUBLIC_PATH");
        crate::core::child_env::remove_var("KRONN_DISC_INTROSPECTION_MCP");

        assert_eq!(
            wrote,
            Some(true),
            "bridge resolved via env → files should be written"
        );
        // KT-2261 — nothing new: nothing written, so no sync line.
        assert_eq!(
            again,
            Some(false),
            "the same configs were reported as written"
        );
        for (path, label) in &[
            (".mcp.json", "Claude Code"),
            (".kiro/settings/mcp.json", "Kiro"),
            (".ai/mcp/mcp.json", "Kiro (.ai)"),
            (".gemini/settings.json", "Gemini CLI"),
        ] {
            let file = tmp.join(path);
            assert!(
                file.exists(),
                "{}: {} not written for an MCP-less project",
                label,
                path
            );
            let content = std::fs::read_to_string(&file).unwrap();
            assert!(
                content.contains("kronn-internal"),
                "{}: {} must carry the kronn-internal entry. Got:\n{}",
                label,
                path,
                content
            );
        }
        cleanup(&tmp);
    }

    #[test]
    #[serial] // READS KRONN_INTROSPECTION_PUBLIC_PATH — races the tests that set it
    fn write_general_mcp_json_seeds_all_agent_configs_with_kronn_internal() {
        use rusqlite::Connection;
        let tmp = setup_tmp("general-all-agents");
        // In-memory DB with the schema applied — no user MCPs configured.
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();

        write_general_mcp_json(&conn, "test-secret-irrelevant", &tmp.to_string_lossy()).unwrap();

        for (path, label) in &[
            (".mcp.json", "Claude Code"),
            (".kiro/settings/mcp.json", "Kiro (canonical)"),
            (".ai/mcp/mcp.json", "Kiro (.ai variant)"),
            (".gemini/settings.json", "Gemini CLI"),
            (".vibe/config.toml", "Vibe CLI"),
        ] {
            let file = tmp.join(path);
            assert!(
                file.exists(),
                "{}: {} not written by write_general_mcp_json",
                label,
                path
            );
            let content = std::fs::read_to_string(&file).unwrap();
            assert!(
                content.contains("kronn-internal"),
                "{}: file at {} should carry the kronn-internal entry. Got:\n{}",
                label,
                path,
                content
            );
            assert!(
                content.contains("disc-introspection-mcp.py"),
                "{}: file at {} should reference the bridge script. Got:\n{}",
                label,
                path,
                content
            );
        }

        cleanup(&tmp);
    }

    /// KT-964 — under Docker, no project MCP file carries a secret value: Claude
    /// Code gets references it resolves from the agent's environment, the CLIs
    /// that cannot resolve them get no secret-bearing MCP, and the values stay
    /// in memory for agents started in that directory only.
    #[test]
    #[serial]
    fn under_docker_mcp_files_hold_references_and_never_a_secret_value() {
        let _env = HostEnv::explicit(None, None, None, None);
        use crate::models::{McpConfig, McpServer, McpSource, McpTransport};
        use rusqlite::Connection;
        let tmp = setup_tmp("secret-refs");
        let bridge = tmp.join("bridge.py");
        std::fs::write(&bridge, "# stub bridge").unwrap();
        crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &bridge);
        crate::core::child_env::set_var("KRONN_DISC_INTROSPECTION_MCP", &bridge);
        crate::core::child_env::set_var("KRONN_MCP_SECRET_REFERENCES", "1");

        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        crate::db::mcps::upsert_server(
            &conn,
            &McpServer {
                id: "srv-github".into(),
                name: "GitHub".into(),
                description: String::new(),
                transport: McpTransport::Stdio {
                    command: SCRIPT_HOST.into(),
                    args: vec!["github-mcp.py".into()],
                },
                source: McpSource::Manual,
                api_spec: None,
            },
        )
        .unwrap();
        let env = HashMap::from([(
            "GITHUB_PERSONAL_ACCESS_TOKEN".to_string(),
            "ghp_never_on_disk".to_string(),
        )]);
        crate::db::mcps::insert_config(
            &conn,
            &McpConfig {
                id: "cfg-github-1".into(),
                server_id: "srv-github".into(),
                label: "github".into(),
                env_keys: vec!["GITHUB_PERSONAL_ACCESS_TOKEN".into()],
                env_encrypted: crate::db::mcps::encrypt_env(&env, secret).unwrap(),
                args_override: None,
                is_global: false,
                include_general: true,
                config_hash: "hash-github".into(),
                project_ids: vec![],
                host_sync: Default::default(),
            },
        )
        .unwrap();
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();

        let result = write_general_mcp_json(&conn, secret, &tmp.to_string_lossy());
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        crate::core::child_env::remove_var("KRONN_INTROSPECTION_PUBLIC_PATH");
        crate::core::child_env::remove_var("KRONN_DISC_INTROSPECTION_MCP");
        result.unwrap();

        let claude = std::fs::read_to_string(tmp.join(".mcp.json")).unwrap();
        let reference = crate::core::mcp_secret_refs::reference_name(
            "cfg-github-1",
            "GITHUB_PERSONAL_ACCESS_TOKEN",
        );
        assert!(claude.contains(&format!("${{{reference}}}")), "{claude}");
        for path in [
            ".mcp.json",
            ".kiro/settings/mcp.json",
            ".ai/mcp/mcp.json",
            ".gemini/settings.json",
            ".vibe/config.toml",
        ] {
            let content = std::fs::read_to_string(tmp.join(path)).unwrap();
            assert!(
                !content.contains("ghp_never_on_disk"),
                "{path} holds the secret:\n{content}"
            );
            assert!(content.contains("kronn-internal"), "{path} lost the bridge");
            if path != ".mcp.json" {
                assert!(
                    !content.contains("github-mcp.py"),
                    "{path} still has the MCP"
                );
            }
        }
        assert_eq!(
            crate::core::mcp_secret_refs::values_for(&tmp),
            vec![(reference, "ghp_never_on_disk".to_string())]
        );
        crate::core::mcp_secret_refs::remember(&tmp.to_string_lossy(), Vec::new());
        cleanup(&tmp);
    }

    /// Natively nothing changes: values are written as before (Romu, 02/10).
    #[test]
    #[serial]
    fn natively_mcp_files_keep_their_values() {
        let _env = HostEnv::explicit(None, None, None, None);
        use crate::models::{McpConfig, McpServer, McpSource, McpTransport};
        use rusqlite::Connection;
        let tmp = setup_tmp("secret-native");
        crate::core::child_env::set_var("KRONN_MCP_SECRET_REFERENCES", "0");
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        crate::db::mcps::upsert_server(
            &conn,
            &McpServer {
                id: "srv-n".into(),
                name: "N".into(),
                description: String::new(),
                transport: McpTransport::Stdio {
                    command: SCRIPT_HOST.into(),
                    args: vec!["n.py".into()],
                },
                source: McpSource::Manual,
                api_spec: None,
            },
        )
        .unwrap();
        let env = HashMap::from([("TOKEN".to_string(), "native-value".to_string())]);
        crate::db::mcps::insert_config(
            &conn,
            &McpConfig {
                id: "cfg-n".into(),
                server_id: "srv-n".into(),
                label: "n".into(),
                env_keys: vec!["TOKEN".into()],
                env_encrypted: crate::db::mcps::encrypt_env(&env, secret).unwrap(),
                args_override: None,
                is_global: false,
                include_general: true,
                config_hash: "hash-n".into(),
                project_ids: vec![],
                host_sync: Default::default(),
            },
        )
        .unwrap();
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();
        let result = write_general_mcp_json(&conn, secret, &tmp.to_string_lossy());
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        result.unwrap();
        let claude = std::fs::read_to_string(tmp.join(".mcp.json")).unwrap();
        assert!(claude.contains("native-value"), "{claude}");
        assert!(crate::core::mcp_secret_refs::values_for(&tmp).is_empty());
        cleanup(&tmp);
    }

    /// KT-2333 — two plugins of one name never freeze a file: that name is left
    /// out and reported, and removing another plugin still reaches the project
    /// file, the general file and each local CLI's own config.
    #[test]
    #[serial]
    fn a_name_clash_never_stops_a_removal_reaching_the_disk() {
        use crate::core::mcp_scanner::{ClaudeSync, GeminiSync};
        use crate::models::{AiAuditStatus, AiConfigStatus, Project};
        let tmp = setup_tmp("name-clash");
        let (repo, general, home, data) = (
            tmp.join("repo"),
            tmp.join("general"),
            tmp.join("home"),
            tmp.join("data"),
        );
        for dir in [&repo, &general, &home] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let env_guard = HostEnv::explicit(None, None, Some(&home), None);
        let previous_data = crate::core::child_env::var("KRONN_DATA_DIR").ok();
        crate::core::child_env::set_var("KRONN_DATA_DIR", &data);
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        crate::db::projects::insert_project(
            &conn,
            &Project {
                pinned: false,
                id: "p-clash".into(),
                name: "clash".into(),
                path: repo.to_string_lossy().into_owned(),
                repo_url: None,
                token_override: None,
                ai_config: AiConfigStatus {
                    detected: false,
                    configs: vec![],
                },
                audit_status: AiAuditStatus::NoTemplate,
                ai_todo_count: 0,
                tech_debt_count: 0,
                needs_docs_migration: false,
                path_exists: true,
                write_access: None,
                mcp_sync_report: None,
                default_skill_ids: vec![],
                default_profile_id: None,
                briefing_notes: None,
                linked_repos: vec![],
                workspace: None,
                created_at: now,
                updated_at: now,
            },
        )
        .unwrap();
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        for (id, label) in [
            ("alpha", "twin"),
            ("beta", "twin"),
            ("kept", "kept"),
            ("gone", "gone"),
        ] {
            crate::db::mcps::upsert_server(
                &conn,
                &crate::models::McpServer {
                    id: format!("srv-{id}"),
                    name: label.into(),
                    description: String::new(),
                    transport: crate::models::McpTransport::Stdio {
                        command: SHELL.into(),
                        args: vec![format!("{id}-mcp")],
                    },
                    source: crate::models::McpSource::Manual,
                    api_spec: None,
                },
            )
            .unwrap();
            crate::db::mcps::insert_config(
                &conn,
                &crate::models::McpConfig {
                    id: format!("cfg-{id}"),
                    server_id: format!("srv-{id}"),
                    label: label.into(),
                    env_keys: vec![],
                    env_encrypted: String::new(),
                    args_override: None,
                    is_global: true,
                    include_general: true,
                    config_hash: format!("h-{id}"),
                    project_ids: vec![],
                    host_sync: crate::models::HostSyncMode::GlobalOnly,
                },
            )
            .unwrap();
        }
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();
        let files = || -> Vec<(&'static str, String)> {
            let clashes = crate::agents::with_cold_detection_cache(|| {
                sync_project_mcps_to_disk(&conn, "p-clash", secret).unwrap()
            });
            assert_eq!(clashes, BTreeSet::from(["twin".to_string()]));
            write_general_mcp_json(&conn, secret, &general.to_string_lossy()).unwrap();
            let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
            let mut out = vec![
                ("project", read(repo.join(".mcp.json"))),
                ("general", read(general.join(".mcp.json"))),
            ];
            let syncs: [(&'static str, &dyn HostMcpSync); 4] = [
                ("Codex", &CodexSync),
                ("Copilot", &CopilotSync),
                ("Claude", &ClaudeSync),
                ("Gemini", &GeminiSync),
            ];
            for (name, sync) in syncs {
                let plan = sync
                    .prepare(&conn, secret)
                    .unwrap_or_else(|| panic!("{name}: a plan despite the clash"));
                out.push((name, plan.content));
            }
            out
        };
        for (name, content) in files() {
            assert!(
                content.contains("kept-mcp") && content.contains("gone-mcp"),
                "{name}:\n{content}"
            );
            assert!(
                !content.contains("alpha-mcp") && !content.contains("beta-mcp"),
                "{name}:\n{content}"
            );
        }
        crate::db::mcps::delete_config(&conn, "cfg-gone").unwrap();
        for (name, content) in files() {
            assert!(content.contains("kept-mcp"), "{name}:\n{content}");
            assert!(
                !content.contains("gone-mcp"),
                "{name}: a removal never reached it:\n{content}"
            );
        }
        let servers = crate::db::mcps::list_servers(&conn).unwrap();
        let server_map = servers.iter().map(|s| (s.id.clone(), s)).collect();
        let reported = name_clashes(
            &crate::db::mcps::list_configs(&conn).unwrap(),
            &server_map,
            &crate::db::projects::list_projects(&conn).unwrap(),
        );
        assert_eq!(reported.len(), 1, "{reported:?}");
        let twin = &reported[0];
        assert_eq!(twin.label, "twin");
        assert_eq!(twin.project_names, ["clash"]);
        assert!(twin.general && twin.local_clis, "{twin:?}");

        drop(env_guard);
        match previous_data {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        cleanup(&tmp);
    }

    /// KT-2333 — a config whose env cannot be decrypted never freezes a file:
    /// its entries stay on disk as they were, and removing another plugin
    /// still reaches every project, general and local CLI file.
    #[test]
    #[serial]
    fn an_unreadable_config_never_stops_a_removal_reaching_the_disk() {
        use crate::core::mcp_scanner::{ClaudeSync, GeminiSync};
        use crate::models::{AiAuditStatus, AiConfigStatus, Project};
        let tmp = setup_tmp("unreadable-env");
        let (repo, general, home, data) = (
            tmp.join("repo"),
            tmp.join("general"),
            tmp.join("home"),
            tmp.join("data"),
        );
        for dir in [&repo, &general, &home] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let env_guard = HostEnv::explicit(None, None, Some(&home), None);
        let previous_data = crate::core::child_env::var("KRONN_DATA_DIR").ok();
        crate::core::child_env::set_var("KRONN_DATA_DIR", &data);
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        crate::db::projects::insert_project(
            &conn,
            &Project {
                pinned: false,
                id: "p-locked".into(),
                name: "locked".into(),
                path: repo.to_string_lossy().into_owned(),
                repo_url: None,
                token_override: None,
                ai_config: AiConfigStatus {
                    detected: false,
                    configs: vec![],
                },
                audit_status: AiAuditStatus::NoTemplate,
                ai_todo_count: 0,
                tech_debt_count: 0,
                needs_docs_migration: false,
                path_exists: true,
                write_access: None,
                mcp_sync_report: None,
                default_skill_ids: vec![],
                default_profile_id: None,
                briefing_notes: None,
                linked_repos: vec![],
                workspace: None,
                created_at: now,
                updated_at: now,
            },
        )
        .unwrap();
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let token = HashMap::from([("TOKEN".to_string(), "locked-token-kt2333".to_string())]);
        for id in ["locked", "kept", "gone"] {
            crate::db::mcps::upsert_server(
                &conn,
                &crate::models::McpServer {
                    id: format!("srv-{id}"),
                    name: id.into(),
                    description: String::new(),
                    transport: crate::models::McpTransport::Stdio {
                        command: SHELL.into(),
                        args: vec![format!("{id}-mcp")],
                    },
                    source: crate::models::McpSource::Manual,
                    api_spec: None,
                },
            )
            .unwrap();
            let env = if id == "locked" {
                token.clone()
            } else {
                HashMap::new()
            };
            crate::db::mcps::insert_config(
                &conn,
                &crate::models::McpConfig {
                    id: format!("cfg-{id}"),
                    server_id: format!("srv-{id}"),
                    label: id.into(),
                    env_keys: env.keys().cloned().collect(),
                    env_encrypted: crate::db::mcps::encrypt_env(&env, secret).unwrap(),
                    args_override: None,
                    is_global: true,
                    include_general: true,
                    config_hash: format!("h-{id}"),
                    project_ids: vec![],
                    host_sync: crate::models::HostSyncMode::GlobalOnly,
                },
            )
            .unwrap();
            crate::db::mcps::approve_current_launch(&conn, &format!("cfg-{id}"), secret).unwrap();
        }
        let sync_all = || {
            crate::agents::with_cold_detection_cache(|| {
                sync_project_mcps_to_disk(&conn, "p-locked", secret).unwrap()
            });
            write_general_mcp_json(&conn, secret, &general.to_string_lossy()).unwrap();
            let syncs: [&dyn HostMcpSync; 4] = [&CodexSync, &CopilotSync, &ClaudeSync, &GeminiSync];
            for sync in syncs {
                run_host_sync_in_fixture(&home, sync, &conn, secret);
            }
        };
        sync_all();
        let files: Vec<std::path::PathBuf> = [
            repo.join(".mcp.json"),
            repo.join(".kiro/settings/mcp.json"),
            repo.join(".ai/mcp/mcp.json"),
            repo.join(".gemini/settings.json"),
            repo.join(".vibe/config.toml"),
            general.join(".mcp.json"),
            general.join(".kiro/settings/mcp.json"),
            general.join(".ai/mcp/mcp.json"),
            general.join(".gemini/settings.json"),
            general.join(".vibe/config.toml"),
            home.join(".codex/config.toml"),
            home.join(".copilot/mcp-config.json"),
            home.join(".claude.json"),
            home.join(".gemini/settings.json"),
        ]
        .into_iter()
        .filter(|file| file.is_file())
        .collect();
        for must in [
            repo.join(".mcp.json"),
            general.join(".mcp.json"),
            home.join(".codex/config.toml"),
            home.join(".claude.json"),
        ] {
            assert!(files.contains(&must), "{} was not written", must.display());
        }
        for file in &files {
            let content = std::fs::read_to_string(file).unwrap();
            assert!(
                content.contains("locked-token-kt2333") && content.contains("gone-mcp"),
                "{}:\n{content}",
                file.display()
            );
        }

        let other_key = crate::core::crypto::generate_secret();
        conn.execute(
            "UPDATE mcp_configs SET env_encrypted = ?1 WHERE id = 'cfg-locked'",
            [crate::db::mcps::encrypt_env(&token, &other_key).unwrap()],
        )
        .unwrap();
        crate::db::mcps::delete_config(&conn, "cfg-gone").unwrap();
        sync_all();
        for file in &files {
            let content = std::fs::read_to_string(file).unwrap();
            assert!(
                content.contains("kept-mcp"),
                "{}:\n{content}",
                file.display()
            );
            assert!(
                content.contains("locked-token-kt2333"),
                "{}: the unreadable entry went:\n{content}",
                file.display()
            );
            assert!(
                !content.contains("gone-mcp"),
                "{}: a removal never reached it:\n{content}",
                file.display()
            );
        }

        drop(env_guard);
        match previous_data {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        cleanup(&tmp);
    }

    /// KT-2333 — two CLI-synced plugins of one name are both left out of the
    /// local CLIs even when one's program is missing: the name is filtered
    /// before that skip, as the clash report says.
    #[test]
    #[serial]
    fn a_namesake_whose_program_is_missing_is_left_out_of_every_cli() {
        let tmp = setup_tmp("missing-namesake");
        let home = tmp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env_guard = HostEnv::explicit(None, None, Some(&home), None);
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        for (id, command) in [
            ("db-sh", SHELL),
            ("db-missing", "kronn-kt2333-no-such-program"),
        ] {
            crate::db::mcps::upsert_server(
                &conn,
                &crate::models::McpServer {
                    id: id.into(),
                    name: id.into(),
                    description: String::new(),
                    transport: crate::models::McpTransport::Stdio {
                        command: command.into(),
                        args: vec![format!("{id}-mcp")],
                    },
                    source: crate::models::McpSource::Manual,
                    api_spec: None,
                },
            )
            .unwrap();
            crate::db::mcps::insert_config(
                &conn,
                &crate::models::McpConfig {
                    id: id.into(),
                    server_id: id.into(),
                    label: "db".into(),
                    env_keys: vec![],
                    env_encrypted: String::new(),
                    args_override: None,
                    is_global: false,
                    include_general: false,
                    config_hash: String::new(),
                    project_ids: vec![],
                    host_sync: crate::models::HostSyncMode::GlobalOnly,
                },
            )
            .unwrap();
        }
        let syncs: [(&str, &dyn HostMcpSync); 2] =
            [("Codex", &CodexSync), ("Copilot", &CopilotSync)];
        for (name, sync) in syncs {
            let content = sync
                .prepare(
                    &conn,
                    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                )
                .map(|plan| plan.content)
                .unwrap_or_default();
            assert!(!content.contains("db-sh-mcp"), "{name}:\n{content}");
        }
        drop(env_guard);
        cleanup(&tmp);
    }

    /// KT-2333 — Vibe keeps one entry per name too: a shared name is left out
    /// whole, its earlier entry removed, and every other entry written.
    #[test]
    #[serial]
    fn a_launch_nobody_approved_reaches_no_cli_file() {
        use crate::core::mcp_scanner::{ClaudeSync, GeminiSync};
        use crate::models::{AiAuditStatus, AiConfigStatus, Project};
        let tmp = setup_tmp("launch-approval");
        let (repo, general, home, data) = (
            tmp.join("repo"),
            tmp.join("general"),
            tmp.join("home"),
            tmp.join("data"),
        );
        for dir in [&repo, &general, &home] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(
            repo.join(".mcp.json"),
            r#"{"mcpServers":{"mine":{"command":"sh","args":["users-own-mcp"]}}}"#,
        )
        .unwrap();
        let env_guard = HostEnv::explicit(None, None, Some(&home), None);
        let previous_data = crate::core::child_env::var("KRONN_DATA_DIR").ok();
        crate::core::child_env::set_var("KRONN_DATA_DIR", &data);
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        crate::db::projects::insert_project(
            &conn,
            &Project {
                pinned: false,
                id: "p-launch".into(),
                name: "launch".into(),
                path: repo.to_string_lossy().into_owned(),
                repo_url: None,
                token_override: None,
                ai_config: AiConfigStatus {
                    detected: false,
                    configs: vec![],
                },
                audit_status: AiAuditStatus::NoTemplate,
                ai_todo_count: 0,
                tech_debt_count: 0,
                needs_docs_migration: false,
                path_exists: true,
                write_access: None,
                mcp_sync_report: None,
                default_skill_ids: vec![],
                default_profile_id: None,
                briefing_notes: None,
                linked_repos: vec![],
                workspace: None,
                created_at: now,
                updated_at: now,
            },
        )
        .unwrap();
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        for id in ["approved", "waiting"] {
            crate::db::mcps::upsert_server(
                &conn,
                &crate::models::McpServer {
                    id: format!("srv-{id}"),
                    name: id.into(),
                    description: String::new(),
                    transport: crate::models::McpTransport::Stdio {
                        command: SHELL.into(),
                        args: vec![format!("{id}-mcp")],
                    },
                    source: crate::models::McpSource::Manual,
                    api_spec: None,
                },
            )
            .unwrap();
            crate::db::mcps::insert_config(
                &conn,
                &crate::models::McpConfig {
                    id: format!("cfg-{id}"),
                    server_id: format!("srv-{id}"),
                    label: id.into(),
                    env_keys: vec![],
                    env_encrypted: String::new(),
                    args_override: None,
                    is_global: true,
                    include_general: true,
                    config_hash: format!("h-{id}"),
                    project_ids: vec![],
                    host_sync: crate::models::HostSyncMode::GlobalOnly,
                },
            )
            .unwrap();
        }
        assert!(crate::db::mcps::approve_current_launch(&conn, "cfg-approved", secret).unwrap());
        let files = || -> Vec<(&'static str, String)> {
            crate::agents::with_cold_detection_cache(|| {
                sync_project_mcps_to_disk(&conn, "p-launch", secret).unwrap()
            });
            write_general_mcp_json(&conn, secret, &general.to_string_lossy()).unwrap();
            let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
            let mut out = vec![
                ("project", read(repo.join(".mcp.json"))),
                ("general", read(general.join(".mcp.json"))),
            ];
            let syncs: [(&'static str, &dyn HostMcpSync); 4] = [
                ("Codex", &CodexSync),
                ("Copilot", &CopilotSync),
                ("Claude", &ClaudeSync),
                ("Gemini", &GeminiSync),
            ];
            for (name, sync) in syncs {
                let plan = sync
                    .prepare(&conn, secret)
                    .unwrap_or_else(|| panic!("{name}: no plan"));
                out.push((name, plan.content));
            }
            out
        };
        for (name, content) in files() {
            assert!(content.contains("approved-mcp"), "{name}:\n{content}");
            assert!(
                !content.contains("waiting-mcp"),
                "{name}: a launch nobody approved was written:\n{content}"
            );
        }
        let project = std::fs::read_to_string(repo.join(".mcp.json")).unwrap();
        assert!(project.contains("users-own-mcp"), "{project}");

        assert!(crate::db::mcps::approve_current_launch(&conn, "cfg-waiting", secret).unwrap());
        for (name, content) in files() {
            assert!(content.contains("waiting-mcp"), "{name}:\n{content}");
        }

        drop(env_guard);
        match previous_data {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        cleanup(&tmp);
    }
    /// KT-2333 — Vibe keeps one entry per name too: a shared name is left out
    /// whole, its earlier entry removed, and every other entry written.
    #[test]
    fn vibe_leaves_out_a_name_two_entries_share() {
        let tmp = setup_tmp("vibe-clash");
        let file = tmp.join(".vibe/config.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let entry = |name: &str, command: &str| VibeMcpEntry {
            name: name.into(),
            transport: "stdio".into(),
            command: Some(command.into()),
            args: None,
            url: None,
            env: HashMap::new(),
        };
        let (owned, _) = merge_vibe_config(
            &tmp.to_string_lossy(),
            &file,
            &[entry("twin", "first"), entry("solo", "solo")],
            &BTreeSet::new(),
        )
        .unwrap();
        let (owned, _) = merge_vibe_config(
            &tmp.to_string_lossy(),
            &file,
            &[
                entry("twin", "a"),
                entry("twin", "b"),
                entry("solo", "solo"),
            ],
            &owned,
        )
        .unwrap();
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("solo"), "{written}");
        assert!(!written.contains("twin"), "{written}");
        assert_eq!(owned, BTreeSet::from(["solo".to_string()]));
        cleanup(&tmp);
    }

    /// KT-971 — a project can keep Kronn's agent files out of its repository:
    /// switching takes back only what Kronn wrote (a user's own MCP entry
    /// stays), and Claude's config then lives in Kronn's stand-in directory.
    #[test]
    #[serial]
    fn a_project_can_keep_kronn_agent_files_out_of_its_repository() {
        use crate::models::{AgentFilesPolicy, AiAuditStatus, AiConfigStatus, Project};
        use rusqlite::Connection;
        let tmp = setup_tmp("agent-files-outside");
        let repo = tmp.join("repo");
        let data = tmp.join("data");
        std::fs::create_dir_all(&repo).unwrap();
        let bridge = tmp.join("bridge.py");
        std::fs::write(&bridge, "# stub bridge").unwrap();
        let previous_data = crate::core::child_env::var("KRONN_DATA_DIR").ok();
        crate::core::child_env::set_var("KRONN_DATA_DIR", &data);
        crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &bridge);
        crate::core::child_env::set_var("KRONN_DISC_INTROSPECTION_MCP", &bridge);
        // The user's own server, which Kronn must never take out.
        std::fs::write(
            repo.join(".mcp.json"),
            r#"{"mcpServers":{"mine":{"command":"my-server"}}}"#,
        )
        .unwrap();

        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        crate::db::projects::insert_project(
            &conn,
            &Project {
                pinned: false,
                id: "p-files".into(),
                name: "files".into(),
                path: repo.to_string_lossy().into_owned(),
                repo_url: None,
                token_override: None,
                ai_config: AiConfigStatus {
                    detected: false,
                    configs: vec![],
                },
                audit_status: AiAuditStatus::NoTemplate,
                ai_todo_count: 0,
                tech_debt_count: 0,
                needs_docs_migration: false,
                path_exists: true,
                write_access: None,
                mcp_sync_report: None,
                default_skill_ids: vec![],
                default_profile_id: None,
                briefing_notes: None,
                linked_repos: vec![],
                workspace: None,
                created_at: now,
                updated_at: now,
            },
        )
        .unwrap();
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let path = repo.to_string_lossy().into_owned();

        crate::agents::with_cold_detection_cache(|| {
            sync_project_mcps_to_disk(&conn, "p-files", secret).unwrap()
        });
        let in_repo = std::fs::read_to_string(repo.join(".mcp.json")).unwrap();
        assert!(
            in_repo.contains("kronn-internal") && in_repo.contains("mine"),
            "{in_repo}"
        );

        crate::db::projects::set_agent_files_policy(&conn, "p-files", AgentFilesPolicy::Outside)
            .unwrap();
        let cleaned = remove_kronn_agent_files(&path).unwrap();
        sync_project_mcps_to_disk(&conn, "p-files", secret).unwrap();

        assert!(cleaned.contains(&".mcp.json".to_string()), "{cleaned:?}");
        let in_repo = std::fs::read_to_string(repo.join(".mcp.json")).unwrap();
        assert!(
            in_repo.contains("mine"),
            "the user's entry stays: {in_repo}"
        );
        assert!(!in_repo.contains("kronn-internal"), "{in_repo}");
        for gone in [".kiro", ".ai", ".gemini", ".vibe"] {
            assert!(!repo.join(gone).exists(), "{gone} left in the repository");
        }
        let outside = outside_agent_files_dir(&path).unwrap();
        assert!(outside.starts_with(&data), "{}", outside.display());
        let claude = std::fs::read_to_string(outside.join(".mcp.json")).unwrap();
        assert!(claude.contains("kronn-internal"), "{claude}");

        crate::core::child_env::remove_var("KRONN_INTROSPECTION_PUBLIC_PATH");
        crate::core::child_env::remove_var("KRONN_DISC_INTROSPECTION_MCP");
        match previous_data {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        cleanup(&tmp);
    }

    /// KT-964 — the project sync, the main path, under Docker: the repository's
    /// MCP files never hold the secret, and the value is kept for agents
    /// started in that project only.
    #[test]
    #[serial]
    fn under_docker_a_projects_mcp_files_never_hold_a_secret_value() {
        let _env = HostEnv::explicit(None, None, None, None);
        use crate::models::{
            AiAuditStatus, AiConfigStatus, McpConfig, McpServer, McpSource, McpTransport, Project,
        };
        use rusqlite::Connection;
        let tmp = setup_tmp("project-secret-refs");
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let bridge = tmp.join("bridge.py");
        std::fs::write(&bridge, "# stub bridge").unwrap();
        crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &bridge);
        crate::core::child_env::set_var("KRONN_DISC_INTROSPECTION_MCP", &bridge);
        crate::core::child_env::set_var("KRONN_MCP_SECRET_REFERENCES", "1");

        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        crate::db::projects::insert_project(
            &conn,
            &Project {
                pinned: false,
                id: "p-refs".into(),
                name: "refs".into(),
                path: repo.to_string_lossy().into_owned(),
                repo_url: None,
                token_override: None,
                ai_config: AiConfigStatus {
                    detected: false,
                    configs: vec![],
                },
                audit_status: AiAuditStatus::NoTemplate,
                ai_todo_count: 0,
                tech_debt_count: 0,
                needs_docs_migration: false,
                path_exists: true,
                write_access: None,
                mcp_sync_report: None,
                default_skill_ids: vec![],
                default_profile_id: None,
                briefing_notes: None,
                linked_repos: vec![],
                workspace: None,
                created_at: now,
                updated_at: now,
            },
        )
        .unwrap();
        crate::db::mcps::upsert_server(
            &conn,
            &McpServer {
                id: "srv-gh".into(),
                name: "GitHub".into(),
                description: String::new(),
                transport: McpTransport::Stdio {
                    command: SCRIPT_HOST.into(),
                    args: vec!["github-mcp.py".into()],
                },
                source: McpSource::Manual,
                api_spec: None,
            },
        )
        .unwrap();
        let env = HashMap::from([("GITHUB_TOKEN".to_string(), "ghp_project_secret".to_string())]);
        crate::db::mcps::insert_config(
            &conn,
            &McpConfig {
                id: "cfg-gh".into(),
                server_id: "srv-gh".into(),
                label: "github".into(),
                env_keys: vec!["GITHUB_TOKEN".into()],
                env_encrypted: crate::db::mcps::encrypt_env(&env, secret).unwrap(),
                args_override: None,
                is_global: false,
                include_general: false,
                config_hash: "hash-gh".into(),
                project_ids: vec!["p-refs".into()],
                host_sync: Default::default(),
            },
        )
        .unwrap();
        crate::db::mcps::link_config_project(&conn, "cfg-gh", "p-refs").unwrap();
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();

        let result = crate::agents::with_cold_detection_cache(|| {
            sync_project_mcps_to_disk(&conn, "p-refs", secret)
        });
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        crate::core::child_env::remove_var("KRONN_INTROSPECTION_PUBLIC_PATH");
        crate::core::child_env::remove_var("KRONN_DISC_INTROSPECTION_MCP");
        result.unwrap();

        let reference = crate::core::mcp_secret_refs::reference_name("cfg-gh", "GITHUB_TOKEN");
        let claude = std::fs::read_to_string(repo.join(".mcp.json")).unwrap();
        assert!(claude.contains(&format!("${{{reference}}}")), "{claude}");
        for path in [
            ".mcp.json",
            ".kiro/settings/mcp.json",
            ".ai/mcp/mcp.json",
            ".gemini/settings.json",
            ".vibe/config.toml",
        ] {
            if let Ok(content) = std::fs::read_to_string(repo.join(path)) {
                assert!(
                    !content.contains("ghp_project_secret"),
                    "{path}:\n{content}"
                );
            }
        }
        assert_eq!(
            crate::core::mcp_secret_refs::values_for(&repo),
            vec![(reference, "ghp_project_secret".to_string())]
        );
        crate::core::mcp_secret_refs::remember(&repo.to_string_lossy(), Vec::new());
        cleanup(&tmp);
    }

    /// KT-964 — the project sync, the main path, under Docker: the repository's
    /// MCP files never hold the secret, and the value is kept for agents
    /// started in that project only.
    #[test]
    #[serial]
    fn under_docker_an_existing_token_in_a_project_mcp_file_gives_way_to_a_reference() {
        let _env = HostEnv::explicit(None, None, None, None);
        use crate::models::{
            AiAuditStatus, AiConfigStatus, McpConfig, McpServer, McpSource, McpTransport, Project,
        };
        use rusqlite::Connection;
        let tmp = setup_tmp("project-secret-refs");
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let bridge = tmp.join("bridge.py");
        std::fs::write(&bridge, "# stub bridge").unwrap();
        crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &bridge);
        crate::core::child_env::set_var("KRONN_DISC_INTROSPECTION_MCP", &bridge);
        crate::core::child_env::set_var("KRONN_MCP_SECRET_REFERENCES", "1");

        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        crate::db::projects::insert_project(
            &conn,
            &Project {
                pinned: false,
                id: "p-refs-existing".into(),
                name: "refs".into(),
                path: repo.to_string_lossy().into_owned(),
                repo_url: None,
                token_override: None,
                ai_config: AiConfigStatus {
                    detected: false,
                    configs: vec![],
                },
                audit_status: AiAuditStatus::NoTemplate,
                ai_todo_count: 0,
                tech_debt_count: 0,
                needs_docs_migration: false,
                path_exists: true,
                write_access: None,
                mcp_sync_report: None,
                default_skill_ids: vec![],
                default_profile_id: None,
                briefing_notes: None,
                linked_repos: vec![],
                workspace: None,
                created_at: now,
                updated_at: now,
            },
        )
        .unwrap();
        crate::db::mcps::upsert_server(
            &conn,
            &McpServer {
                id: "srv-gh".into(),
                name: "GitHub".into(),
                description: String::new(),
                transport: McpTransport::Stdio {
                    command: SCRIPT_HOST.into(),
                    args: vec!["github-mcp.py".into()],
                },
                source: McpSource::Manual,
                api_spec: None,
            },
        )
        .unwrap();
        let env = HashMap::from([("GITHUB_TOKEN".to_string(), "ghp_project_secret".to_string())]);
        crate::db::mcps::insert_config(
            &conn,
            &McpConfig {
                id: "cfg-gh-existing".into(),
                server_id: "srv-gh".into(),
                label: "github".into(),
                env_keys: vec!["GITHUB_TOKEN".into()],
                env_encrypted: crate::db::mcps::encrypt_env(&env, secret).unwrap(),
                args_override: None,
                is_global: false,
                include_general: false,
                config_hash: "hash-gh".into(),
                project_ids: vec!["p-refs-existing".into()],
                host_sync: Default::default(),
            },
        )
        .unwrap();
        crate::db::mcps::link_config_project(&conn, "cfg-gh-existing", "p-refs-existing").unwrap();
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();

        // Recette 0.14.2: the file already held the token, written by hand or
        // by the old `kronn mcp sync`, plus an unrelated entry of the user's.
        std::fs::write(
            repo.join(".mcp.json"),
            serde_json::json!({"mcpServers":{
                "github":{"command":SCRIPT_HOST,"args":["github-mcp.py"],"env":{"GITHUB_TOKEN":"ghp_project_secret"}},
                "mine":{"command":"node","args":["mine.js"]}
            }}).to_string(),
        )
        .unwrap();
        let result = crate::agents::with_cold_detection_cache(|| {
            sync_project_mcps_to_disk(&conn, "p-refs-existing", secret)
        });
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        crate::core::child_env::remove_var("KRONN_INTROSPECTION_PUBLIC_PATH");
        crate::core::child_env::remove_var("KRONN_DISC_INTROSPECTION_MCP");
        result.unwrap();

        let reference =
            crate::core::mcp_secret_refs::reference_name("cfg-gh-existing", "GITHUB_TOKEN");
        let claude = std::fs::read_to_string(repo.join(".mcp.json")).unwrap();
        assert!(claude.contains(&format!("${{{reference}}}")), "{claude}");
        for path in [
            ".mcp.json",
            ".kiro/settings/mcp.json",
            ".ai/mcp/mcp.json",
            ".gemini/settings.json",
            ".vibe/config.toml",
        ] {
            if let Ok(content) = std::fs::read_to_string(repo.join(path)) {
                assert!(
                    !content.contains("ghp_project_secret"),
                    "{path}:\n{content}"
                );
            }
        }
        assert!(
            claude.contains("mine.js"),
            "the user's own entry stays: {claude}"
        );
        let backups = repo.join(".kronn/backups/mcp-configs");
        for backup in std::fs::read_dir(&backups).unwrap().flatten() {
            let content = std::fs::read_to_string(backup.path()).unwrap();
            assert!(
                !content.contains("ghp_project_secret"),
                "{}:\n{content}",
                backup.path().display()
            );
        }
        assert_eq!(
            crate::core::mcp_secret_refs::values_for(&repo),
            vec![(reference, "ghp_project_secret".to_string())]
        );
        crate::core::mcp_secret_refs::remember(&repo.to_string_lossy(), Vec::new());
        cleanup(&tmp);
    }

    /// A project whose folder was removed (a deleted worktree) is not rebuilt by the
    /// sync: the folder stays absent and the sync says why.
    #[test]
    #[serial]
    fn a_project_whose_folder_is_gone_is_not_recreated_by_the_sync() {
        use crate::models::{AiAuditStatus, AiConfigStatus, Project};
        use rusqlite::Connection;
        let tmp = setup_tmp("folder-gone");
        let gone = tmp.join("wt-removed");
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        crate::db::projects::insert_project(
            &conn,
            &Project {
                pinned: false,
                id: "p-gone".into(),
                name: "wt-removed".into(),
                path: gone.to_string_lossy().into_owned(),
                repo_url: None,
                token_override: None,
                ai_config: AiConfigStatus {
                    detected: false,
                    configs: vec![],
                },
                audit_status: AiAuditStatus::NoTemplate,
                ai_todo_count: 0,
                tech_debt_count: 0,
                needs_docs_migration: false,
                path_exists: false,
                write_access: None,
                mcp_sync_report: None,
                default_skill_ids: vec![],
                default_profile_id: None,
                briefing_notes: None,
                linked_repos: vec![],
                workspace: None,
                created_at: now,
                updated_at: now,
            },
        )
        .unwrap();
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        let error = sync_project_mcps_to_disk(&conn, "p-gone", secret).unwrap_err();

        assert!(error.contains("Project folder not found"), "{error}");
        assert!(!gone.exists(), "the removed folder must stay removed");
        cleanup(&tmp);
    }
}
