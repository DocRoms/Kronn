//! RTK (Rust Token Killer) — activation and savings-readout endpoints.
//!
//! Detection lives in `core::rtk_detect` and flows through `AgentDetection`.
//! This module is the *mutating* and *external-read* surface: it spawns
//! `rtk init -g` to wire the user's agent configs, and reads `rtk gain
//! --format json` for the dashboard counter.
//!
//! RTK owns the agent config format. Kronn only normalizes the absolute
//! Codex companion path that RTK emits inside Docker so the bind-mounted
//! config remains valid from the host as well.

use axum::Json;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use ts_rs::TS;

use crate::models::{AgentType, ApiResponse};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RtkAgentActivation {
    pub agent_type: AgentType,
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RtkActivateResponse {
    /// Overall success — true if every RTK-supported agent invocation
    /// exited 0. A single failure flips this to false so the frontend can
    /// surface an error toast even when some agents succeeded.
    pub success: bool,
    /// Concatenated stdout of every per-agent invocation, prefixed with
    /// the agent name. Useful when the user wants to see what RTK did.
    pub stdout: String,
    /// Concatenated stderr. Empty when `success` is true.
    pub stderr: String,
    /// Per-agent outcomes — surfaces which agent failed when success is
    /// partial. Empty when nothing ran (no compatible agent installed).
    #[serde(default)]
    pub per_agent: Vec<RtkAgentActivation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RtkActivateRequest {
    /// Agents the frontend wants RTK hooks on. The backend filters this
    /// to only agents RTK supports before spawning.
    pub agents: Vec<AgentType>,
}

/// Returns the argv tail for `rtk init` that hooks the given agent, or
/// `None` if RTK doesn't support it.
///
/// Notes on the flag matrix (verified empirically against RTK 0.37.2 + its
/// own error messages):
///   - `--auto-patch` accepts the settings.json patch prompt non-interactively.
///     Claude takes it (always has). Gemini takes it as of RTK 0.37 —
///     without it, `rtk init -g --gemini` stalls on a `Patch settings.json
///     with RTK hook? [y/N]` prompt the backend can't answer, defaults to
///     N, and the hook entry is never written into `~/.gemini/settings.json`
///     (only the hook .sh + GEMINI.md companion land). The user's CTA looked
///     successful but the agent never picked up the hook. Codex still
///     rejects the combination: `rtk: --codex cannot be combined with
///     --auto-patch` — that flow only writes AGENTS.md, no settings.json
///     patch to authorize.
///   - `--hook-only` is **Claude-only** (skip the RTK.md companion). Passing
///     it with `--codex` or `--gemini` errors out with "cannot be combined".
///   - Net: per-agent matrix is one well-known shape per agent.
fn rtk_args_for(agent_type: &AgentType) -> Option<Vec<&'static str>> {
    match agent_type {
        AgentType::ClaudeCode => Some(vec!["init", "-g", "--auto-patch", "--hook-only"]),
        AgentType::Codex => Some(vec!["init", "-g", "--codex"]),
        AgentType::OpenCode => None,
        AgentType::GeminiCli => Some(vec!["init", "-g", "--gemini", "--auto-patch"]),
        // RTK's `--copilot` targets VS Code Copilot Chat (writes to the
        // editor's settings.json), not the @github/copilot standalone
        // CLI that Kronn detects as `CopilotCli`. Treating it as
        // unsupported avoids miswiring the wrong host.
        // Kiro (AWS), Vibe, Ollama, LiteLLM, Custom: not in RTK's upstream
        // list (the HTTP agents have no shell to hook at all).
        AgentType::CopilotCli
        | AgentType::Kiro
        | AgentType::Vibe
        | AgentType::Ollama
        | AgentType::LiteLlm
        | AgentType::Nvidia
        | AgentType::Custom => None,
    }
}

/// Sibling of `rtk_args_for` for the **uninstall** path. Same agent
/// flag, plus `--uninstall` which RTK accepts to remove the hook /
/// settings entry / RTK.md companion. Same combinability rules — keep
/// `--hook-only` Claude-only.
fn rtk_uninstall_args_for(agent_type: &AgentType) -> Option<Vec<&'static str>> {
    match agent_type {
        AgentType::ClaudeCode => Some(vec!["init", "-g", "--auto-patch", "--uninstall"]),
        AgentType::Codex => Some(vec!["init", "-g", "--codex", "--uninstall"]),
        AgentType::OpenCode => None,
        // `--auto-patch` mirrors install: avoids the settings.json prompt
        // that would otherwise leave the entry orphaned in the file.
        AgentType::GeminiCli => Some(vec![
            "init",
            "-g",
            "--gemini",
            "--auto-patch",
            "--uninstall",
        ]),
        AgentType::CopilotCli
        | AgentType::Kiro
        | AgentType::Vibe
        | AgentType::Ollama
        | AgentType::LiteLlm
        | AgentType::Nvidia
        | AgentType::Custom => None,
    }
}

fn normalize_codex_rtk_reference(home: &Path, host_home: Option<&Path>) -> Result<bool, String> {
    let Some(host_home) = host_home.filter(|path| path.is_absolute() && *path != home) else {
        return Ok(false);
    };

    let agents_path = home.join(".codex/AGENTS.md");
    let content = std::fs::read_to_string(&agents_path)
        .map_err(|error| format!("read {}: {error}", agents_path.display()))?;
    let container_reference = format!("@{}", home.join(".codex/RTK.md").display());
    let host_reference = format!("@{}", host_home.join(".codex/RTK.md").display());

    let mut changed = false;
    let mut host_reference_seen = false;
    let mut lines = Vec::new();
    for line in content.lines() {
        let normalized = if line.trim() == container_reference {
            changed = true;
            host_reference.as_str()
        } else {
            line
        };

        if normalized.trim() == host_reference {
            if host_reference_seen {
                changed = true;
                continue;
            }
            host_reference_seen = true;
        }
        lines.push(normalized);
    }

    if !changed {
        return Ok(false);
    }

    let mut updated = lines.join("\n");
    updated.push('\n');
    crate::core::mcp_scanner::atomic_write(&agents_path, &updated)
        .map_err(|error| format!("write {}: {error}", agents_path.display()))?;
    Ok(true)
}

/// POST /api/rtk/activate
/// Body: `{ agents: [AgentType, ...] }` — usually the full detected list;
/// the backend filters to agents RTK actually supports before spawning.
///
/// For each compatible agent, we spawn a dedicated `rtk init -g ... --auto-patch --hook-only`
/// invocation — the single `rtk init -g` doesn't wire Codex/Gemini, and
/// without `--auto-patch` the command waits on an interactive prompt the
/// backend can't answer (the previous iteration's "RTK activated but
/// nothing changed" symptom).
///
/// HOME handling — subtle. In Docker, `HOME=/home/kronn` inside the
/// container already points at the right place: `~/.claude`, `~/.codex`,
/// `~/.gemini` are bind-mounted **read-write** from the user's real
/// host home. Overriding HOME with `KRONN_HOST_HOME` (the *host* path,
/// e.g. `/home/priol`) is actively wrong: that path doesn't exist inside
/// the container. In Tauri the backend is native, `HOME` is already
/// correct. Either way, we pass env through untouched.
pub async fn activate(
    Json(req): Json<RtkActivateRequest>,
) -> Json<ApiResponse<RtkActivateResponse>> {
    if !crate::core::rtk_detect::rtk_binary_available() {
        return Json(ApiResponse::err(
            "rtk binary not found on PATH. Install RTK first.".to_string(),
        ));
    }
    let home = crate::core::child_env::var("HOME").unwrap_or_else(|_| "<unset>".into());
    let host_home = crate::core::child_env::var_os("KRONN_HOST_HOME").map(PathBuf::from);

    // Pre-create `$HOME/.config/rtk` — RTK uses this for its own state
    // (config.toml, telemetry). If the dir chain has to be created and
    // crosses a uid boundary it errors with "Permission denied". Owning
    // it ourselves sidesteps that.
    let rtk_config_dir = format!("{home}/.config/rtk");
    if let Err(e) = std::fs::create_dir_all(&rtk_config_dir) {
        tracing::warn!(
            "Failed to pre-create {rtk_config_dir}: {e}. Continuing — rtk may handle it."
        );
    }

    let mut per_agent: Vec<RtkAgentActivation> = Vec::new();
    let mut combined_stdout = String::new();
    let mut combined_stderr = String::new();
    let mut any_failure = false;
    let mut any_ran = false;

    for agent in &req.agents {
        let Some(args) = rtk_args_for(agent) else {
            continue;
        };
        any_ran = true;

        tracing::info!("Spawning: rtk {:?} (agent={:?}, HOME={home})", args, agent);

        match crate::core::cmd::tool_cmd("rtk").args(&args).output().await {
            Ok(out) => {
                let mut success = out.status.success();
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let mut stderr = String::from_utf8_lossy(&out.stderr).to_string();

                if success && *agent == AgentType::Codex {
                    if let Err(error) =
                        normalize_codex_rtk_reference(Path::new(&home), host_home.as_deref())
                    {
                        success = false;
                        if !stderr.is_empty() && !stderr.ends_with('\n') {
                            stderr.push('\n');
                        }
                        stderr.push_str(&format!(
                            "RTK activated, but Kronn could not make its Codex instructions host-compatible: {error}"
                        ));
                    }
                }

                if success {
                    tracing::info!("rtk hook activated for {:?}", agent);
                } else {
                    tracing::warn!(
                        "rtk hook activation failed for {:?} (status={:?}): {}",
                        agent,
                        out.status.code(),
                        stderr.trim()
                    );
                    any_failure = true;
                }

                if !stdout.trim().is_empty() {
                    combined_stdout.push_str(&format!("[{:?}] {}\n", agent, stdout.trim()));
                }
                if !stderr.trim().is_empty() {
                    combined_stderr.push_str(&format!("[{:?}] {}\n", agent, stderr.trim()));
                }

                per_agent.push(RtkAgentActivation {
                    agent_type: agent.clone(),
                    success,
                    stdout,
                    stderr,
                });
            }
            Err(e) => {
                let msg = format!("Failed to spawn rtk for {:?}: {e}", agent);
                tracing::error!("{msg}");
                any_failure = true;
                combined_stderr.push_str(&format!("{msg}\n"));
                per_agent.push(RtkAgentActivation {
                    agent_type: agent.clone(),
                    success: false,
                    stdout: String::new(),
                    stderr: msg,
                });
            }
        }
    }

    if !any_ran {
        return Json(ApiResponse::ok(RtkActivateResponse {
            success: false,
            stdout: String::new(),
            stderr:
                "No RTK-supported agent in the request. Supported: Claude Code, Codex, Gemini CLI."
                    .into(),
            per_agent,
        }));
    }

    Json(ApiResponse::ok(RtkActivateResponse {
        success: !any_failure,
        stdout: combined_stdout,
        stderr: combined_stderr,
        per_agent,
    }))
}

/// POST /api/rtk/deactivate
/// Mirror of [`activate`] for `rtk init -g --<agent> --uninstall`. The
/// per-agent matrix is the same; we just append `--uninstall`. Output
/// shape is identical to ease frontend wiring.
pub async fn deactivate(
    Json(req): Json<RtkActivateRequest>,
) -> Json<ApiResponse<RtkActivateResponse>> {
    if !crate::core::rtk_detect::rtk_binary_available() {
        return Json(ApiResponse::err(
            "rtk binary not found on PATH.".to_string(),
        ));
    }
    let home = crate::core::child_env::var("HOME").unwrap_or_else(|_| "<unset>".into());

    let mut per_agent: Vec<RtkAgentActivation> = Vec::new();
    let mut combined_stdout = String::new();
    let mut combined_stderr = String::new();
    let mut any_failure = false;
    let mut any_ran = false;

    for agent in &req.agents {
        let Some(args) = rtk_uninstall_args_for(agent) else {
            continue;
        };
        any_ran = true;

        tracing::info!(
            "Spawning: rtk {:?} (agent={:?}, HOME={home}, mode=uninstall)",
            args,
            agent
        );

        match crate::core::cmd::tool_cmd("rtk").args(&args).output().await {
            Ok(out) => {
                let success = out.status.success();
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                if success {
                    tracing::info!("rtk hook uninstalled for {:?}", agent);
                } else {
                    tracing::warn!(
                        "rtk uninstall failed for {:?} (status={:?}): {}",
                        agent,
                        out.status.code(),
                        stderr.trim()
                    );
                    any_failure = true;
                }
                if !stdout.trim().is_empty() {
                    combined_stdout.push_str(&format!("[{:?}] {}\n", agent, stdout.trim()));
                }
                if !stderr.trim().is_empty() {
                    combined_stderr.push_str(&format!("[{:?}] {}\n", agent, stderr.trim()));
                }
                per_agent.push(RtkAgentActivation {
                    agent_type: agent.clone(),
                    success,
                    stdout,
                    stderr,
                });
            }
            Err(e) => {
                let msg = format!("Failed to spawn rtk for {:?}: {e}", agent);
                tracing::error!("{msg}");
                any_failure = true;
                combined_stderr.push_str(&format!("{msg}\n"));
                per_agent.push(RtkAgentActivation {
                    agent_type: agent.clone(),
                    success: false,
                    stdout: String::new(),
                    stderr: msg,
                });
            }
        }
    }

    if !any_ran {
        return Json(ApiResponse::ok(RtkActivateResponse {
            success: false,
            stdout: String::new(),
            stderr: "No RTK-supported agent in the request.".into(),
            per_agent,
        }));
    }

    Json(ApiResponse::ok(RtkActivateResponse {
        success: !any_failure,
        stdout: combined_stdout,
        stderr: combined_stderr,
        per_agent,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RtkVersionInfo {
    /// `true` when `rtk --version` ran and we got a numeric prefix back.
    /// Hides the freshness pill cleanly when RTK is absent.
    pub available: bool,
    /// Numeric prefix of `rtk --version`'s stdout, e.g. "0.37.2". `None`
    /// when the call failed or the output couldn't be parsed.
    pub installed: Option<String>,
    /// Latest stable version from the official release source.
    pub latest_known: Option<String>,
    pub checked_at: Option<String>,
    pub check_error: Option<String>,
    /// True iff `installed < latest_known` under lenient semver. The
    /// frontend renders the "update available" pill from this flag only —
    /// keeps the freshness logic centralised in one Rust comparator.
    pub update_available: bool,
    /// The upgrade for the install that resolves, `None` for an install RTK
    /// documents no upgrade for (a cargo build, KT-1956).
    pub update_command: Option<String>,
    /// ccusage is invoked by Kronn's usage and RTK economics integrations.
    /// Its installed and available versions remain distinct from RTK's.
    pub ccusage: CliReleaseInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CliReleaseInfo {
    pub installed: Option<String>,
    pub latest: Option<String>,
    pub checked_at: Option<String>,
    pub check_error: Option<String>,
    pub update_available: bool,
    /// The upgrade for the install that resolves, `None` when Kronn cannot
    /// tell how ccusage was installed (KT-1956).
    pub update_command: Option<String>,
}

/// GET /api/rtk/version
/// Returns `rtk --version` output (parsed) alongside our latest-known
/// version and a precomputed `update_available` flag. Frontend uses
/// this to surface an "update available" pill in the RTK section
/// without re-implementing semver compare in TypeScript.
pub async fn version() -> Json<ApiResponse<RtkVersionInfo>> {
    crate::core::versions::refresh_if_stale_and_wait().await;
    let release = crate::core::versions::rtk_status();
    let ccusage_release = crate::core::versions::ccusage_status();
    let ccusage_installed = crate::core::usage::installed_ccusage_version().await;
    let ccusage_update_command =
        crate::core::usage::resolve_ccusage_program()
            .ok()
            .and_then(|program| {
                crate::core::update_commands::ccusage_update_command(
                    &program,
                    ccusage_release.latest.as_deref(),
                )
            });
    let ccusage = CliReleaseInfo {
        update_command: ccusage_update_command,
        update_available: ccusage_installed
            .as_deref()
            .zip(ccusage_release.latest.as_deref())
            .map(|(installed, latest)| crate::core::versions::update_available(installed, latest))
            .unwrap_or(false),
        installed: ccusage_installed,
        latest: ccusage_release.latest,
        checked_at: ccusage_release.checked_at,
        check_error: ccusage_release.error,
    };
    let latest_known = release.latest;
    let update_command = crate::core::update_commands::rtk_update_command(
        crate::core::rtk_detect::rtk_executable().as_deref(),
    );
    let empty = RtkVersionInfo {
        available: false,
        installed: None,
        latest_known: latest_known.clone(),
        checked_at: release.checked_at.clone(),
        check_error: release.error.clone(),
        update_available: false,
        update_command: update_command.clone(),
        ccusage: ccusage.clone(),
    };
    if !crate::core::rtk_detect::rtk_binary_available() {
        return Json(ApiResponse::ok(empty));
    }
    let installed = crate::core::versions::installed_version(Path::new("rtk")).await;
    let update_available = installed
        .as_deref()
        .zip(latest_known.as_deref())
        .map(|(installed, latest)| crate::core::versions::update_available(installed, latest))
        .unwrap_or(false);
    Json(ApiResponse::ok(RtkVersionInfo {
        available: installed.is_some(),
        installed,
        latest_known,
        checked_at: release.checked_at,
        check_error: release.error,
        update_available,
        update_command,
        ccusage,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RtkSavings {
    /// `true` when we got a readable response from RTK. Frontend uses this
    /// flag to decide whether to render the counter at all — when RTK is
    /// absent or the CLI output shape changes, we degrade silently rather
    /// than showing a zero that would look like "RTK saved nothing".
    pub available: bool,
    /// Best-effort sum of tokens RTK reports as saved. 0 when `available`
    /// is false.
    pub total_tokens_saved: u64,
    /// Rough compression ratio in [0, 100]. 0 when `available` is false.
    pub ratio_percent: f32,
    /// Number of compression samples RTK has on record.
    pub sample_count: u64,
}

/// GET /api/rtk/savings
/// Reads `rtk gain --format json` and extracts the high-level counters.
/// Tolerant on purpose: any parse/exec failure returns `available: false`
/// so the frontend can hide the panel cleanly without surfacing a 500.
pub async fn savings() -> Json<ApiResponse<RtkSavings>> {
    let empty = RtkSavings {
        available: false,
        total_tokens_saved: 0,
        ratio_percent: 0.0,
        sample_count: 0,
    };

    if !crate::core::rtk_detect::rtk_binary_available() {
        return Json(ApiResponse::ok(empty));
    }

    let output = match crate::core::cmd::tool_cmd("rtk")
        .args(["gain", "--all", "--format", "json"])
        .output()
        .await
    {
        Ok(o) if o.status.success() => o,
        _ => return Json(ApiResponse::ok(empty)),
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value = match serde_json::from_str(&stdout) {
        Ok(v) => v,
        Err(_) => return Json(ApiResponse::ok(empty)),
    };

    Json(ApiResponse::ok(savings_from(&json)))
}

/// The counters of a parsed `rtk gain --all --format json`.
fn savings_from(json: &serde_json::Value) -> RtkSavings {
    // RTK 0.37 shape (validated against a real `rtk gain --all --format json`):
    //   { "summary": { "total_commands": N, "total_saved": N,
    //                  "avg_savings_pct": N.NN, ... },
    //     "daily": [...], "weekly": [...], "monthly": [...] }
    // We navigate to `summary.*` but keep the top-level fallbacks as a
    // safety net if RTK reshapes the JSON (we caught the wrong-keys case
    // once already — defensive parsing keeps the section from silently
    // showing a false zero).
    let summary = json.get("summary");
    let total_tokens_saved = summary
        .and_then(|s| s.get("total_saved").and_then(|v| v.as_u64()))
        .unwrap_or_else(|| {
            pick_u64(
                json,
                &["tokens_saved", "total_tokens_saved", "savings", "gain"],
            )
        });
    let sample_count = summary
        .and_then(|s| s.get("total_commands").and_then(|v| v.as_u64()))
        .unwrap_or_else(|| pick_u64(json, &["sample_count", "samples", "n", "count"]));
    let ratio_percent = summary
        .and_then(|s| s.get("avg_savings_pct").and_then(|v| v.as_f64()))
        .map(|r| r as f32)
        .or_else(|| pick_f32(json, &["ratio_percent", "ratio", "compression_ratio"]))
        .map(|r| if r <= 1.0 { r * 100.0 } else { r })
        .unwrap_or(0.0);

    RtkSavings {
        available: true,
        total_tokens_saved,
        ratio_percent,
        sample_count,
    }
}

fn pick_u64(json: &serde_json::Value, keys: &[&str]) -> u64 {
    for k in keys {
        if let Some(n) = json.get(k).and_then(|v| v.as_u64()) {
            return n;
        }
    }
    0
}

fn pick_f32(json: &serde_json::Value, keys: &[&str]) -> Option<f32> {
    for k in keys {
        if let Some(f) = json.get(k).and_then(|v| v.as_f64()) {
            return Some(f as f32);
        }
    }
    None
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    // ─── RTK matrix (rtk_args_for / rtk_uninstall_args_for) ─────────
    //
    // These tests are the contract that prevents the user-reported
    // `--codex cannot be combined with --auto-patch` regression. RTK's
    // own error messages are the ground truth: any combination it
    // rejects, the matrix MUST avoid. If a future contributor adds
    // `--auto-patch` back to the Codex/Gemini flow, these tests fail.

    #[test]
    fn rtk_args_claude_uses_auto_patch_and_hook_only() {
        let args = rtk_args_for(&AgentType::ClaudeCode).expect("Claude is supported");
        assert_eq!(args, vec!["init", "-g", "--auto-patch", "--hook-only"]);
    }

    #[test]
    fn rtk_args_codex_no_auto_patch_no_hook_only() {
        // `--codex` still rejects `--auto-patch` and `--hook-only` (verified
        // against rtk 0.37.2 — errors with `--codex cannot be combined with
        // --auto-patch`). Codex flow only writes AGENTS.md, no settings.json
        // patch to authorize.
        let args = rtk_args_for(&AgentType::Codex).expect("Codex is supported");
        assert_eq!(args, vec!["init", "-g", "--codex"]);
        assert!(
            !args.contains(&"--auto-patch"),
            "Codex flow must not pass --auto-patch"
        );
        assert!(
            !args.contains(&"--hook-only"),
            "Codex flow must not pass --hook-only"
        );
    }

    #[test]
    fn rtk_args_gemini_uses_auto_patch() {
        // Regression: without `--auto-patch`, `rtk init -g --gemini` stalls
        // on a `Patch settings.json with RTK hook? [y/N]` prompt. Backend
        // has no stdin → defaults to N → settings.json never gets the hook
        // entry → detection returns false → "RTK — hook not configured"
        // even though the success toast fired. RTK ≥ 0.37 accepts the
        // combination (older versions errored — this is the rtk-0.37 matrix).
        let args = rtk_args_for(&AgentType::GeminiCli).expect("Gemini is supported");
        assert_eq!(args, vec!["init", "-g", "--gemini", "--auto-patch"]);
        assert!(
            !args.contains(&"--hook-only"),
            "Gemini flow must not pass --hook-only"
        );
    }

    #[test]
    fn rtk_args_unsupported_agents_return_none() {
        // RTK's `--copilot` targets VS Code Copilot Chat, not the
        // standalone `@github/copilot` CLI — treating it as
        // unsupported avoids miswiring. Kiro / Vibe / Ollama / Custom
        // aren't in RTK's upstream list either.
        for agent in [
            AgentType::CopilotCli,
            AgentType::Kiro,
            AgentType::Vibe,
            AgentType::Ollama,
            AgentType::Custom,
        ] {
            assert!(
                rtk_args_for(&agent).is_none(),
                "{:?} must be unsupported by RTK",
                agent
            );
        }
    }

    #[test]
    fn rtk_uninstall_args_mirror_install_with_uninstall_flag() {
        // Uninstall path: same agent flag, append `--uninstall`. Same
        // combinability rules — `--hook-only` Claude-only, no
        // `--auto-patch` on Codex/Gemini. The `rtk init -g … --uninstall`
        // form is documented at github.com/rtk-ai/rtk; if RTK changes
        // the syntax this test will catch the drift on next refresh.
        assert_eq!(
            rtk_uninstall_args_for(&AgentType::ClaudeCode).unwrap(),
            vec!["init", "-g", "--auto-patch", "--uninstall"],
        );
        assert_eq!(
            rtk_uninstall_args_for(&AgentType::Codex).unwrap(),
            vec!["init", "-g", "--codex", "--uninstall"],
        );
        assert_eq!(
            rtk_uninstall_args_for(&AgentType::GeminiCli).unwrap(),
            vec!["init", "-g", "--gemini", "--auto-patch", "--uninstall"],
        );
        // Must mirror the install matrix's "unsupported" set.
        assert!(rtk_uninstall_args_for(&AgentType::Kiro).is_none());
    }

    #[test]
    fn codex_rtk_reference_uses_host_home_after_docker_activation() {
        let container_home = tempfile::tempdir().unwrap();
        let host_home = tempfile::tempdir().unwrap();
        let codex_dir = container_home.path().join(".codex");
        std::fs::create_dir_all(&codex_dir).unwrap();
        let agents_path = codex_dir.join("AGENTS.md");
        std::fs::write(
            &agents_path,
            format!(
                "@{}\n",
                container_home.path().join(".codex/RTK.md").display()
            ),
        )
        .unwrap();

        assert!(
            normalize_codex_rtk_reference(container_home.path(), Some(host_home.path())).unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(agents_path).unwrap(),
            format!("@{}\n", host_home.path().join(".codex/RTK.md").display())
        );
    }

    #[test]
    fn codex_rtk_reference_deduplicates_a_previous_host_entry() {
        let container_home = tempfile::tempdir().unwrap();
        let host_home = tempfile::tempdir().unwrap();
        let codex_dir = container_home.path().join(".codex");
        std::fs::create_dir_all(&codex_dir).unwrap();
        let agents_path = codex_dir.join("AGENTS.md");
        let host_reference = format!("@{}", host_home.path().join(".codex/RTK.md").display());
        std::fs::write(
            &agents_path,
            format!(
                "@{}\n{host_reference}\n",
                container_home.path().join(".codex/RTK.md").display()
            ),
        )
        .unwrap();

        assert!(
            normalize_codex_rtk_reference(container_home.path(), Some(host_home.path())).unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(agents_path).unwrap(),
            format!("{host_reference}\n")
        );
    }

    #[test]
    fn pick_u64_finds_first_matching_key() {
        let v = serde_json::json!({"total_tokens_saved": 42});
        assert_eq!(pick_u64(&v, &["tokens_saved", "total_tokens_saved"]), 42);
    }

    #[test]
    fn pick_u64_returns_zero_when_no_key_matches() {
        let v = serde_json::json!({"unrelated": "string"});
        assert_eq!(pick_u64(&v, &["tokens_saved"]), 0);
    }

    #[test]
    fn pick_f32_returns_some_when_found() {
        let v = serde_json::json!({"ratio": 0.89});
        let got = pick_f32(&v, &["ratio_percent", "ratio"]).unwrap();
        assert!((got - 0.89).abs() < 1e-6);
    }

    #[test]
    fn pick_f32_returns_none_on_missing() {
        let v = serde_json::json!({});
        assert!(pick_f32(&v, &["ratio"]).is_none());
    }

    #[test]
    fn parses_real_rtk_gain_shape() {
        // Regression: real-world `rtk gain --all --format json` output
        // reported by a user. Top-level keys `summary | daily | weekly |
        // monthly`, savings in `summary.total_saved`, ratio in
        // `summary.avg_savings_pct`, count in `summary.total_commands`.
        // An earlier parser looked at `tokens_saved` at the root and
        // systematically returned zero, hiding the counter in the UI.
        let raw = r#"{
          "summary": {
            "total_commands": 203,
            "total_input": 714434,
            "total_output": 26192,
            "total_saved": 689089,
            "avg_savings_pct": 96.45243647418796,
            "total_time_ms": 3709215,
            "avg_time_ms": 18271
          },
          "daily": [],
          "weekly": [],
          "monthly": []
        }"#;
        let json: serde_json::Value = serde_json::from_str(raw).unwrap();
        let savings = savings_from(&json);

        assert_eq!(savings.total_tokens_saved, 689_089);
        assert_eq!(savings.sample_count, 203);
        assert!((savings.ratio_percent - 96.452_44).abs() < 0.01);
    }

    // KT-2584 — verbatim `rtk gain --all --format json` of rtk-oss 1.4.0 (the
    // image's), five commands in a scratch HOME. 1.x excludes oversized outputs
    // from the rate, so only this run's own figures are compared.
    #[test]
    fn reads_the_rtk_1_4_gain_shape() {
        let raw = r#"{
          "summary": {
            "total_commands": 5,
            "total_input": 789,
            "total_output": 425,
            "total_saved": 364,
            "avg_savings_pct": 46.134347275031686,
            "total_time_ms": 352,
            "avg_time_ms": 70,
            "oversized_excluded": 0
          },
          "daily": [{"date": "2026-12-21", "commands": 5, "input_tokens": 789, "output_tokens": 425, "saved_tokens": 364, "savings_pct": 46.134347275031686, "total_time_ms": 352, "avg_time_ms": 70}],
          "weekly": [{"week_start": "2026-12-21", "week_end": "2026-12-27", "commands": 5, "input_tokens": 789, "output_tokens": 425, "saved_tokens": 364, "savings_pct": 46.134347275031686, "total_time_ms": 352, "avg_time_ms": 70}],
          "monthly": [{"month": "2026-12", "commands": 5, "input_tokens": 789, "output_tokens": 425, "saved_tokens": 364, "savings_pct": 46.134347275031686, "total_time_ms": 352, "avg_time_ms": 70}]
        }"#;
        let savings = savings_from(&serde_json::from_str(raw).unwrap());

        assert!(savings.available);
        assert_eq!(savings.total_tokens_saved, 364);
        assert_eq!(savings.sample_count, 5);
        assert!((savings.ratio_percent - 46.134_35).abs() < 0.01);
    }
}
