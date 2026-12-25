//! KT-2342 — whether a plugin save reaches further than the stored row. With
//! an authenticator enrolled a widening asks for its code; a save proven to
//! narrow, or to change nothing, does not. A change these rules cannot order
//! counts as a widening.

use crate::models::{
    ApiAccessPolicy, ApiAccessRule, ApiAccessSubject, ApiEndpoint, ApiEndpointAccess, HostSyncMode,
    McpConfig, UpdateMcpConfigRequest,
};

/// Each step writes the credential to more places: the host CLI files, then
/// every project.
fn host_sync_rank(mode: &HostSyncMode) -> u8 {
    match mode {
        HostSyncMode::None => 0,
        HostSyncMode::GlobalOnly => 1,
        HostSyncMode::MirrorAll => 2,
    }
}

/// Whether Claude's host sync writes `config` at the top level of
/// `~/.claude.json`, which every Claude session reads (`mcp_scanner`).
fn claude_top_level(config: &McpConfig) -> bool {
    crate::core::mcp_scanner::should_host_sync(config)
        && (config.is_global || config.project_ids.is_empty())
}

/// Whether `after` takes the plugin where `before` did not: a flag turned on,
/// the host sync raised, a project added, or Claude's host sync then writing it
/// for every Claude session.
pub(crate) fn reach_widens(before: &McpConfig, after: &McpConfig) -> bool {
    let turned_on = |after: bool, before: bool| after && !before;
    turned_on(after.is_global, before.is_global)
        || turned_on(after.include_general, before.include_general)
        || host_sync_rank(&after.host_sync) > host_sync_rank(&before.host_sync)
        || after
            .project_ids
            .iter()
            .any(|id| !before.project_ids.contains(id))
        || turned_on(claude_top_level(after), claude_top_level(before))
}

/// `PATCH /api/mcps/configs/{id}`, its links included. The label, the pin, the
/// interface, the env and the arguments take the plugin to no new place.
pub(crate) fn config_widens(stored: &McpConfig, requested: &UpdateMcpConfigRequest) -> bool {
    let mut after = stored.clone();
    after.is_global = requested.is_global.unwrap_or(stored.is_global);
    after.include_general = requested.include_general.unwrap_or(stored.include_general);
    if let Some(mode) = &requested.host_sync {
        after.host_sync = mode.clone();
    }
    if let Some(ids) = &requested.project_ids {
        after.project_ids = ids.clone();
    }
    widens_as_written(stored, after)
}

/// `PATCH /api/mcps/configs/{id}/projects`, judged on the whole stored row.
pub(crate) fn links_widen(stored: &McpConfig, requested: &[String]) -> bool {
    let after = McpConfig {
        project_ids: requested.to_vec(),
        ..stored.clone()
    };
    widens_as_written(stored, after)
}

/// Judges `after` as `db::mcps::set_config_projects` writes it: a plugin that
/// is not global and loses its last project stops its host sync, so it reaches
/// no Claude session's top level.
fn widens_as_written(stored: &McpConfig, mut after: McpConfig) -> bool {
    if !stored.project_ids.is_empty() && after.project_ids.is_empty() && !after.is_global {
        after.host_sync = HostSyncMode::None;
    }
    reach_widens(stored, &after)
}

/// `PUT /api/mcps/custom/{server_id}` under a stored access policy: the broker
/// calls only declared endpoints, so one the stored spec lacked opens a path.
pub(crate) fn spec_widens(stored: &[ApiEndpoint], requested: &[ApiEndpoint]) -> bool {
    requested.iter().any(|endpoint| {
        !stored.iter().any(|before| {
            before
                .method
                .trim()
                .eq_ignore_ascii_case(endpoint.method.trim())
                && before.path.trim() == endpoint.path.trim()
        })
    })
}

/// A subject's model pin; none, or an empty one, admits every model
/// (`subject_matches` of `core::api_access`).
fn pinned_model(subject: &ApiAccessSubject) -> Option<&str> {
    subject
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
}

/// Whether every caller `subject` admits, `by` admits too.
fn covered(subject: &ApiAccessSubject, by: &ApiAccessSubject) -> bool {
    let model = pinned_model;
    subject.agent == by.agent
        && match (model(by), model(subject)) {
            (None, _) => true,
            (Some(by), Some(subject)) => by.eq_ignore_ascii_case(subject),
            (Some(_), None) => false,
        }
}

/// Whether `new` admits a caller `old` refused: Blocked < LocalOnly < All and
/// Blocked < Agents < All. LocalOnly and Agents cannot be ordered: a move
/// between them widens.
fn rule_widens(old: &ApiAccessRule, new: &ApiAccessRule) -> bool {
    use ApiAccessRule::{Agents, All, Blocked, LocalOnly};
    match (old, new) {
        (_, Blocked) | (All, _) | (LocalOnly, LocalOnly) => false,
        (Agents { agents: old }, Agents { agents: new }) => new
            .iter()
            .any(|subject| !old.iter().any(|by| covered(subject, by))),
        _ => true,
    }
}

fn same_endpoint(a: &ApiEndpointAccess, b: &ApiEndpointAccess) -> bool {
    a.method == b.method && a.path == b.path
}

/// `PUT /api/mcps/servers/{server_id}/access-policy`. No policy lets every
/// agent call any path, so removing one widens and setting one narrows.
/// Between two normalised policies it widens when the plugin's rule or an
/// endpoint's rule admits more, when an endpoint is added with any rule but
/// `Blocked` (it declares its paths), or when one is removed whose rule was not
/// `All` (its paths fall back to the plugin's rule).
pub(crate) fn policy_widens(
    stored: Option<&ApiAccessPolicy>,
    requested: Option<&ApiAccessPolicy>,
) -> bool {
    let (old, new) = match (stored, requested) {
        (None, _) => return false,
        (Some(_), None) => return true,
        (Some(old), Some(new)) => (old, new),
    };
    // A stored rule Kronn can no longer compare refuses every call
    // (`api_access::decide`): any other policy opens something.
    if old.endpoints.iter().any(|endpoint| {
        crate::core::api_access::normalize_endpoint(&endpoint.method, &endpoint.path).is_err()
    }) {
        return old != new;
    }
    rule_widens(&old.access, &new.access)
        || new.endpoints.iter().any(|endpoint| {
            match old
                .endpoints
                .iter()
                .find(|before| same_endpoint(before, endpoint))
            {
                Some(before) => rule_widens(&before.access, &endpoint.access),
                None => endpoint.access != ApiAccessRule::Blocked,
            }
        })
        || old.endpoints.iter().any(|before| {
            before.access != ApiAccessRule::All
                && !new
                    .endpoints
                    .iter()
                    .any(|after| same_endpoint(before, after))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AgentType;

    fn config(is_global: bool, include_general: bool, host_sync: HostSyncMode) -> McpConfig {
        McpConfig {
            id: "c1".into(),
            server_id: "s1".into(),
            label: "Notion".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global,
            include_general,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync,
        }
    }

    fn update(body: serde_json::Value) -> UpdateMcpConfigRequest {
        serde_json::from_value(body).unwrap()
    }

    #[test]
    fn a_config_widens_when_a_flag_turns_on_or_the_host_sync_rises() {
        use HostSyncMode::{GlobalOnly, MirrorAll, None as Off};
        let narrow = config(false, false, Off);
        for body in [
            serde_json::json!({ "is_global": true }),
            serde_json::json!({ "include_general": true }),
            serde_json::json!({ "host_sync": "GlobalOnly" }),
            serde_json::json!({ "host_sync": "MirrorAll" }),
        ] {
            assert!(config_widens(&narrow, &update(body.clone())), "{body}");
        }
        assert!(config_widens(
            &config(false, false, GlobalOnly),
            &update(serde_json::json!({ "host_sync": "MirrorAll" }))
        ));
        // Mixed: one flag turns off while the other turns on.
        assert!(config_widens(
            &config(true, false, Off),
            &update(serde_json::json!({ "is_global": false, "include_general": true }))
        ));

        let wide = config(true, true, MirrorAll);
        for body in [
            serde_json::json!({ "is_global": false }),
            serde_json::json!({ "include_general": false, "host_sync": "None" }),
            serde_json::json!({ "host_sync": "GlobalOnly" }),
            serde_json::json!({ "is_global": true, "include_general": true, "host_sync": "MirrorAll" }),
            // Fields that take the plugin to no new place.
            serde_json::json!({ "label": "x", "pinned": true, "env": { "K": "v" },
                                "args_override": ["--x"], "preferred_interface": "api" }),
        ] {
            assert!(!config_widens(&wide, &update(body.clone())), "{body}");
        }
        assert!(!config_widens(
            &config(false, false, Off),
            &update(serde_json::json!({ "is_global": false, "host_sync": "None" }))
        ));
    }

    fn linked(ids: &[&str], host_sync: HostSyncMode) -> McpConfig {
        McpConfig {
            project_ids: ids.iter().map(|id| id.to_string()).collect(),
            ..config(false, false, host_sync)
        }
    }

    #[test]
    fn links_widen_only_with_a_project_the_stored_links_lack() {
        let stored = linked(&["p1", "p2"], HostSyncMode::None);
        assert!(!links_widen(&stored, &["p2".into()]));
        assert!(!links_widen(&stored, &[]));
        assert!(!links_widen(&stored, &["p2".into(), "p1".into()]));
        // As many projects as stored, one of them new.
        assert!(links_widen(&stored, &["p1".into(), "p3".into()]));
        assert!(links_widen(
            &linked(&[], HostSyncMode::None),
            &["p1".into()]
        ));
        // The same rules when the links travel with the other fields.
        let links = |ids: &[&str]| update(serde_json::json!({ "project_ids": ids }));
        assert!(config_widens(&stored, &links(&["p1", "p3"])));
        assert!(!config_widens(&stored, &links(&["p1"])));
    }

    /// A plugin that is not global and loses its last project stops its host
    /// sync as it is written (`db::mcps::set_config_projects`): it ends
    /// narrower, never at the top level of `~/.claude.json`.
    #[test]
    fn removing_the_last_project_narrows_as_the_host_sync_stops() {
        use HostSyncMode::{GlobalOnly, MirrorAll, None as Off};
        let none = update(serde_json::json!({ "project_ids": [] }));
        for mode in [GlobalOnly, MirrorAll] {
            let stored = linked(&["p1"], mode.clone());
            // Judged without the write's rule, it would reach every session.
            assert!(
                reach_widens(&stored, &linked(&[], mode.clone())),
                "{mode:?}"
            );
            assert!(!links_widen(&stored, &[]), "{mode:?}");
            assert!(!config_widens(&stored, &none), "{mode:?}");
            // The host sync raised in the same save is stopped all the same.
            assert!(!config_widens(
                &stored,
                &update(serde_json::json!({ "project_ids": [], "host_sync": "MirrorAll" }))
            ));
            assert!(!links_widen(
                &linked(&["p1", "p2"], mode.clone()),
                &["p2".into()]
            ));
            // Global, the plugin keeps its host sync: turning that on asks.
            assert!(config_widens(
                &stored,
                &update(serde_json::json!({ "project_ids": [], "is_global": true }))
            ));
            let global = McpConfig {
                is_global: true,
                ..stored.clone()
            };
            assert!(!links_widen(&global, &[]), "{mode:?}");
        }
        assert!(!links_widen(&linked(&["p1"], Off), &[]));
        assert!(!config_widens(&linked(&["p1"], Off), &none));
        assert!(!config_widens(
            &linked(&["p1"], Off),
            &update(serde_json::json!({ "project_ids": [], "host_sync": "GlobalOnly" }))
        ));
        // With no project stored, the host sync turned on still asks.
        assert!(config_widens(
            &linked(&[], Off),
            &update(serde_json::json!({ "project_ids": [], "host_sync": "GlobalOnly" }))
        ));
    }

    #[test]
    fn a_spec_widens_with_an_endpoint_the_stored_one_lacked() {
        let endpoint = |method: &str, path: &str| ApiEndpoint {
            method: method.into(),
            path: path.into(),
            description: String::new(),
        };
        let stored = [endpoint("GET", "/users/me")];
        assert!(!spec_widens(&stored, &[endpoint("get", " /users/me")]));
        assert!(!spec_widens(&stored, &[]));
        assert!(spec_widens(&stored, &[endpoint("POST", "/users/me")]));
        assert!(spec_widens(
            &stored,
            &[endpoint("GET", "/users/me"), endpoint("GET", "/admin")]
        ));
    }

    fn agents(subjects: &[(AgentType, Option<&str>)]) -> ApiAccessRule {
        ApiAccessRule::Agents {
            agents: subjects
                .iter()
                .map(|(agent, model)| ApiAccessSubject {
                    agent: agent.clone(),
                    model: model.map(str::to_owned),
                })
                .collect(),
        }
    }

    fn policy(access: ApiAccessRule, endpoints: &[(&str, ApiAccessRule)]) -> ApiAccessPolicy {
        ApiAccessPolicy {
            access,
            endpoints: endpoints
                .iter()
                .map(|(path, access)| ApiEndpointAccess {
                    method: "GET".into(),
                    path: (*path).into(),
                    access: access.clone(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_rule_widens_when_it_admits_a_caller_the_stored_one_refused() {
        use AgentType::{ClaudeCode, Codex};
        use ApiAccessRule::{All, Blocked, LocalOnly};
        let claude = agents(&[(ClaudeCode, None)]);
        let opus = agents(&[(ClaudeCode, Some("opus"))]);
        for (old, new) in [
            (&Blocked, &LocalOnly),
            (&Blocked, &claude),
            (&Blocked, &All),
            (&LocalOnly, &All),
            (&claude, &All),
            (&claude, &agents(&[(ClaudeCode, None), (Codex, None)])),
            // A model pin removed, or changed.
            (&opus, &claude),
            (&opus, &agents(&[(ClaudeCode, Some("sonnet"))])),
            (&agents(&[]), &claude),
            // Cannot be ordered.
            (&LocalOnly, &claude),
            (&claude, &LocalOnly),
            (&LocalOnly, &agents(&[])),
        ] {
            assert!(rule_widens(old, new), "{old:?} -> {new:?}");
        }
        for (old, new) in [
            (&All, &All),
            (&All, &LocalOnly),
            (&All, &claude),
            (&LocalOnly, &LocalOnly),
            (&LocalOnly, &Blocked),
            (&claude, &Blocked),
            (&claude, &opus),
            (&claude, &claude),
            (&opus, &agents(&[(ClaudeCode, Some(" OPUS "))])),
            (
                &agents(&[(ClaudeCode, None), (Codex, None)]),
                &agents(&[(Codex, None)]),
            ),
            (&agents(&[(ClaudeCode, Some(""))]), &opus),
        ] {
            assert!(!rule_widens(old, new), "{old:?} -> {new:?}");
        }
    }

    #[test]
    fn a_policy_widens_when_more_callers_or_paths_get_through() {
        use AgentType::ClaudeCode;
        use ApiAccessRule::{All, Blocked, LocalOnly};
        let claude = agents(&[(ClaudeCode, None)]);
        let stored = policy(claude.clone(), &[("/a", LocalOnly), ("/b", All)]);

        // No policy lets every agent call every path.
        assert!(policy_widens(Some(&stored), None));
        assert!(!policy_widens(None, Some(&stored)));
        assert!(!policy_widens(None, None));
        assert!(!policy_widens(Some(&stored), Some(&stored)));

        for (requested, why) in [
            (
                policy(All, &[("/a", LocalOnly), ("/b", All)]),
                "the plugin's rule",
            ),
            (
                policy(claude.clone(), &[("/a", All), ("/b", All)]),
                "an endpoint's rule",
            ),
            (
                policy(
                    claude.clone(),
                    &[("/a", LocalOnly), ("/b", All), ("/c", LocalOnly)],
                ),
                "an endpoint added",
            ),
            (
                policy(claude.clone(), &[("/b", All)]),
                "a restricted endpoint removed",
            ),
        ] {
            assert!(policy_widens(Some(&stored), Some(&requested)), "{why}");
        }
        for (requested, why) in [
            (
                policy(Blocked, &[("/a", LocalOnly), ("/b", All)]),
                "the plugin blocked",
            ),
            (
                policy(claude.clone(), &[("/a", Blocked), ("/b", LocalOnly)]),
                "endpoints narrowed",
            ),
            (
                policy(
                    claude.clone(),
                    &[("/a", LocalOnly), ("/b", All), ("/c", Blocked)],
                ),
                "a blocked endpoint added",
            ),
            (
                policy(claude.clone(), &[("/a", LocalOnly)]),
                "an open endpoint removed",
            ),
        ] {
            assert!(!policy_widens(Some(&stored), Some(&requested)), "{why}");
        }
    }

    #[test]
    fn a_stored_rule_kronn_cannot_compare_makes_any_change_a_widening() {
        let stored = policy(ApiAccessRule::All, &[("/a\u{1}", ApiAccessRule::All)]);
        assert!(!policy_widens(Some(&stored), Some(&stored)));
        let dropped = policy(ApiAccessRule::All, &[]);
        assert!(policy_widens(Some(&stored), Some(&dropped)));
    }
}
