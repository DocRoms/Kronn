use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::models::McpTransport;

const MCP_OWNERSHIP_STATE: &str = ".kronn/mcp-managed.json";
static MCP_PROJECT_CONFIG_SYNC_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_project_config_sync() -> std::sync::MutexGuard<'static, ()> {
    MCP_PROJECT_CONFIG_SYNC_LOCK
        .lock()
        .unwrap_or_else(|poisoned| {
            tracing::error!(
                "MCP project config sync lock was poisoned; recovering serialized access"
            );
            poisoned.into_inner()
        })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct McpOwnershipState {
    version: u8,
    #[serde(default)]
    files: BTreeMap<String, BTreeSet<String>>,
    /// Per file, a keyed digest of each owned entry as Kronn wrote it: a rescan
    /// tells Kronn's own entries from a user's edit (KT-2333).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    digests: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for McpOwnershipState {
    fn default() -> Self {
        Self {
            version: 1,
            files: BTreeMap::new(),
            digests: BTreeMap::new(),
        }
    }
}

fn refuse_symlink(path: &Path, label: &str) -> Result<(), String> {
    if std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(format!(
            "{label} {} is a symlink; refusing mutation",
            path.display()
        ));
    }
    Ok(())
}

fn refuse_project_symlink_chain(
    project_path: &str,
    target: &Path,
    label: &str,
) -> Result<(), String> {
    let resolved = resolve_host_path(project_path);
    let root = Path::new(&resolved);
    let relative = target.strip_prefix(root).map_err(|_| {
        format!(
            "{label} {} escapes project root {}; refusing mutation",
            target.display(),
            root.display()
        )
    })?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        refuse_symlink(&current, label)?;
    }
    Ok(())
}

fn ensure_safe_kronn_state_dir(project_path: &str) -> Result<PathBuf, String> {
    let resolved = resolve_host_path(project_path);
    let root = Path::new(&resolved);
    let state_dir = root.join(".kronn");
    refuse_symlink(&state_dir, "Kronn state directory")?;
    std::fs::create_dir_all(&state_dir).map_err(|e| {
        format!(
            "Failed to create Kronn state dir {}: {e}",
            state_dir.display()
        )
    })?;
    Ok(state_dir)
}

// ─── Codex config.toml format ────────────────────────────────────────────────

/// Codex config.toml — only the mcp_servers section.
/// We preserve everything else by doing a partial read/write.
#[derive(Clone, Serialize, Deserialize, Default)]
struct CodexMcpEntry {
    command: String,
    args: Vec<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    env: HashMap<String, String>,
    /// Parent-process variables Codex is allowed to forward to this stdio
    /// server. Values stay dynamic per Codex run and never enter config.toml.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    env_vars: Vec<String>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    enabled: bool,
    /// Codex default is 10s which is too short when many MCPs start in parallel.
    /// Always written explicitly so Codex reads it.
    #[serde(default = "default_startup_timeout")]
    startup_timeout_sec: u32,
    /// Kronn launches Codex with approval policy `never`: a tool left on
    /// `prompt` is refused outright, so Kronn's own server must say `approve`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_tools_approval_mode: Option<String>,
}

crate::debug_without_secrets!(CodexMcpEntry { command, args, env_vars, enabled, startup_timeout_sec, default_tools_approval_mode; masked: env });

pub fn default_startup_timeout() -> u32 {
    30
}

fn default_true() -> bool {
    true
}
fn is_true(v: &bool) -> bool {
    *v
}

// ─── Vibe config.toml format ─────────────────────────────────────────────────

/// Vibe config.toml `[[mcp_servers]]` entry
#[derive(Clone, Serialize, Deserialize)]
pub struct VibeMcpEntry {
    pub name: String,
    pub transport: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
}

crate::debug_without_secrets!(VibeMcpEntry { name, transport, command, args, url; masked: env });

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VibeConfig {
    #[serde(default)]
    pub mcp_servers: Vec<VibeMcpEntry>,
}

// ─── .mcp.json file format (Claude Code) ─────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpJsonFile {
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: HashMap<String, McpServerEntry>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct McpServerEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
}

/// Credential-flag markers checked against each `--flag` in an MCP server's
/// `args`, split on `-`/`_`/`=` and matched as a WHOLE part (never a
/// substring) so `--keyboard-shortcut` never false-positives on `key` while
/// `--api-key`, `--token`, `--auth-token` all do. Mirrors the wholesale-drop
/// policy already applied to a non-empty `env` map (KT-542 review): a project
/// can embed a credential directly in `args` (`["--token", "sk-…"]`) instead
/// of `env`, and the ACP no-secret promise must cover that shape too — fail
/// closed by dropping the WHOLE server rather than guessing which arg is the
/// secret value.
const MCP_ARG_SECRET_MARKERS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "apikey",
    "api-key",
    "api_key",
    "key",
    "credential",
    "credentials",
    "auth",
    "bearer",
];

/// True when any `--flag`-shaped entry in `args` names a credential by a
/// known marker. Deliberately over-inclusive (a flag name alone, not its
/// value, is enough to trip it) — fail-closed means a false positive costs
/// Kronn an MCP server it could have safely included, while a false negative
/// costs a leaked secret.
pub fn mcp_args_carry_secret(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let Some(flag) = arg.strip_prefix('-') else {
            return false;
        };
        flag.split(['-', '_', '='])
            .map(str::to_ascii_lowercase)
            .any(|part| MCP_ARG_SECRET_MARKERS.contains(&part.as_str()))
    })
}

/// A server is credential-bearing — and must never enter an ACP payload,
/// adapter argv, or client event — when its `env` holds a value OR any
/// `args` entry names a credential flag (KT-542 review: the no-secret
/// promise covers `args`, not only `env`). A Docker `${KRONN_MCP_…}`
/// reference is not a value: the agent's own environment resolves it.
pub fn mcp_entry_leaks_secret(entry: &McpServerEntry) -> bool {
    entry
        .env
        .values()
        .any(|value| !crate::core::mcp_secret_refs::is_reference(value))
        || entry.args.as_deref().is_some_and(mcp_args_carry_secret)
}

/// Custom Debug impl that masks env values (may contain secrets like API keys).
impl std::fmt::Debug for McpServerEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServerEntry")
            .field("command", &self.command)
            .field("args", &self.args)
            .field("url", &self.url)
            .field("env", &format!("[{} keys]", self.env.len()))
            .finish()
    }
}

// ─── Read .mcp.json ──────────────────────────────────────────────────────────

/// Read and parse the raw .mcp.json for a project path.
/// Returns the full file including secrets — NOT for API responses.
pub fn read_mcp_json(project_path: &str) -> Option<McpJsonFile> {
    let resolved = resolve_host_path(project_path);
    let file = Path::new(&resolved).join(".mcp.json");
    let content = std::fs::read_to_string(&file).ok()?;
    serde_json::from_str(&content).ok()
}

/// Write a McpJsonFile to the project's .mcp.json.
pub fn write_mcp_json(project_path: &str, data: &McpJsonFile) -> Result<(), String> {
    write_mcp_json_to_subpath(project_path, ".mcp.json", data)
}

const MISSING_BRIDGE_HINT: &str = "Kronn could not add kronn-internal. Mount \
    backend/scripts/disc-introspection-mcp.py at the same absolute path on the host and in \
    the backend container. Set KRONN_INTROSPECTION_PUBLIC_PATH to that file and sync again.";

/// Report the same condition that prevents writing the shared entry. Only
/// Docker needs the public mount. A native bundle uses its own executable.
pub fn internal_bridge_missing() -> bool {
    crate::core::env::is_docker()
        && crate::agents::runner::disc_introspection_mcp_path_for_shared_config().is_none()
}

/// Inject the `kronn-internal` MCP server entry into an existing
/// `McpJsonFile`. Idempotent: replaces an existing `kronn-internal`
/// entry, leaves all other entries untouched. The actual disc id is
/// passed via the agent process env (`KRONN_DISCUSSION_ID`) rather
/// than the MCP entry's own env, so a single .mcp.json works across
/// runs of different discussions in the same project workspace.
///
/// Returns `true` when an entry was injected (the caller can decide
/// whether to re-write the file). When the bridge script can't be
/// located at a path that's valid on **both sides** (Kronn-spawn
/// in-container AND host-CLI), returns `false` and removes any
/// previously-injected stale entry — better than leaving a broken
/// command that breaks every host CLI invocation with `Broken pipe`.
pub fn inject_kronn_internal(file: &mut McpJsonFile) -> bool {
    let launch = match crate::agents::runner::disc_introspection_mcp_command_for_shared_config() {
        Some(p) => p,
        None => {
            // Stale entry from a previous Kronn build that wrote the
            // container path? Clean it up so host CLIs stop choking.
            file.mcp_servers.remove("kronn-internal");
            return false;
        }
    };
    let entry = McpServerEntry {
        command: Some(launch.command),
        args: Some(launch.args),
        url: None,
        env: launch.env,
    };
    file.mcp_servers.insert("kronn-internal".into(), entry);
    true
}

/// Codex variant of `inject_kronn_internal` — same script, same
/// behaviour, but written into a `HashMap<String, CodexMcpEntry>`
/// (the shape Codex's `~/.codex/config.toml` `[mcp_servers]` uses).
///
/// `~/.codex/config.toml` lives in the user's home and is read by
/// **both** the Kronn-spawned-in-container Codex AND the user's
/// host `codex` CLI — same shared-path constraint as
/// [`inject_kronn_internal`].
fn inject_kronn_internal_codex(entries: &mut HashMap<String, CodexMcpEntry>) -> bool {
    let launch = match crate::agents::runner::disc_introspection_mcp_command_for_shared_config() {
        Some(p) => p,
        None => {
            entries.remove("kronn-internal");
            return false;
        }
    };
    entries.insert(
        "kronn-internal".into(),
        CodexMcpEntry {
            command: launch.command,
            args: launch.args,
            env: launch.env,
            env_vars: crate::agents::runner::KRONN_INTERNAL_CODEX_ENV_VARS
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            enabled: true,
            startup_timeout_sec: default_startup_timeout(),
            // Kronn authorizes these calls server-side; user servers keep Codex's default.
            default_tools_approval_mode: Some("approve".into()),
        },
    );
    true
}

/// Take back out of a repository the agent files Kronn wrote there, when its
/// project switches its agent files outside it (KT-971). Only the entries Kronn
/// recorded as its own are removed; a file or folder left empty goes too, and a
/// user's own MCP entries are never touched. Returns the paths it cleaned.
pub fn remove_kronn_agent_files(project_path: &str) -> Result<Vec<String>, String> {
    let _sync_guard = lock_project_config_sync();
    let resolved = resolve_host_path(project_path);
    let root = Path::new(&resolved);
    let mut cleaned = Vec::new();
    let empty = McpJsonFile {
        mcp_servers: HashMap::new(),
    };
    for subpath in [
        ".mcp.json",
        ".kiro/settings/mcp.json",
        ".ai/mcp/mcp.json",
        ".gemini/settings.json",
    ] {
        let file = root.join(subpath);
        if !file.is_file() {
            continue;
        }
        write_owned_mcp_json_to_subpath(project_path, subpath, &empty)?;
        let left_empty = std::fs::read_to_string(&file)
            .ok()
            .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
            .and_then(|value| value.as_object().cloned())
            .is_some_and(|object| {
                object.keys().all(|key| key == "mcpServers")
                    && object
                        .get("mcpServers")
                        .and_then(|servers| servers.as_object())
                        .is_none_or(|servers| servers.is_empty())
            });
        if left_empty {
            std::fs::remove_file(&file).map_err(|e| e.to_string())?;
        }
        cleaned.push(subpath.to_string());
    }

    let vibe_config = root.join(".vibe/config.toml");
    if vibe_config.is_file() {
        let mut state = load_mcp_ownership(project_path)?;
        let previous = state
            .files
            .get(".vibe/config.toml")
            .cloned()
            .unwrap_or_default();
        merge_vibe_config(project_path, &vibe_config, &[], &previous)?;
        state.files.remove(".vibe/config.toml");
        save_mcp_ownership(project_path, &state)?;
        let left_empty = std::fs::read_to_string(&vibe_config)
            .ok()
            .and_then(|content| content.parse::<toml::Table>().ok())
            .is_some_and(|table| {
                table.keys().all(|key| key == "mcp_servers")
                    && table
                        .get("mcp_servers")
                        .and_then(|servers| servers.as_array())
                        .is_none_or(|servers| servers.is_empty())
            });
        if left_empty {
            std::fs::remove_file(&vibe_config).map_err(|e| e.to_string())?;
        }
        cleaned.push(".vibe/config.toml".into());
    }

    // Folders Kronn created for those files, once nothing else is in them.
    for dir in [
        ".kiro/settings",
        ".kiro",
        ".ai/mcp",
        ".ai",
        ".gemini",
        ".vibe",
    ] {
        let _ = std::fs::remove_dir(root.join(dir));
    }
    Ok(cleaned)
}

/// The Kronn-owned directory that stands in for a project's repository when
/// its agent files go outside it (KT-971): one per project path, under
/// Kronn's data directory. Claude Code reads its `.mcp.json` there by path.
pub fn outside_agent_files_dir(project_path: &str) -> Option<PathBuf> {
    use sha2::Digest;
    let resolved = resolve_host_path(project_path);
    let digest = sha2::Sha256::digest(resolved.as_bytes());
    let key: String = digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some(
        crate::core::config::config_dir()
            .ok()?
            .join("project-agent-files")
            .join(key),
    )
}

/// Write `.mcp.json` (+ Kiro `.kiro/settings/mcp.json` & `.ai/mcp/mcp.json`,
/// Gemini `.gemini/settings.json`) containing ONLY the built-in `kronn-internal`
/// introspection bridge — for a project that has no user-linked MCPs.
///
/// Without this, `sync_project_mcps_to_disk` used to *delete* those files when a
/// project had no other MCPs, so project-bound discussions lost kronn-internal
/// entirely (reported 2026-06-26). Mirrors `write_general_mcp_json`.
///
/// Returns `None` when the bridge path can't be resolved (host-CLI safety, cf.
/// [`disc_introspection_mcp_path_for_shared_config`]); the caller then removes
/// any stale files instead. `Some(written)`: whether a file changed (KT-2261).
pub fn write_kronn_internal_only(project_path: &str) -> Result<Option<bool>, String> {
    write_kronn_internal_keeping(project_path, &BTreeSet::new())
}

/// As [`write_kronn_internal_only`], leaving the `kept` entries on disk as they are.
fn write_kronn_internal_keeping(
    project_path: &str,
    kept: &BTreeSet<String>,
) -> Result<Option<bool>, String> {
    let mut only_internal = McpJsonFile {
        mcp_servers: HashMap::new(),
    };
    if !inject_kronn_internal(&mut only_internal) {
        return Ok(None);
    }
    let (mut written, owned) =
        write_owned_mcp_json_owning(project_path, ".mcp.json", &only_internal, kept, "")?;
    ensure_local_exclude(project_path, ".mcp.json");
    let merged = read_mcp_json(project_path).unwrap_or_else(|| only_internal.clone());
    let kronn_owned = enrolled_whitelist_gate(owned);
    sync_claude_enabled_servers(project_path, &merged.mcp_servers, kronn_owned.as_ref());
    for (subpath, ignore, agent) in [
        (
            ".kiro/settings/mcp.json",
            ".kiro/settings/",
            AgentType::Kiro,
        ),
        (".ai/mcp/mcp.json", ".ai/mcp/", AgentType::Kiro),
        (".gemini/settings.json", ".gemini/", AgentType::GeminiCli),
    ] {
        // KT-971 — no file for a CLI this machine does not have.
        if !crate::agents::installed_or_unknown(&agent) {
            continue;
        }
        written |= write_owned_mcp_json_keeping(project_path, subpath, &only_internal, kept, "")?;
        ensure_local_exclude(project_path, ignore);
    }
    Ok(Some(written))
}

fn backup_before_refusal(project_path: &str, file: &Path) -> Result<(), String> {
    if !file.exists() {
        return Ok(());
    }
    refuse_project_symlink_chain(project_path, file, "MCP config path")?;
    let resolved = resolve_host_path(project_path);
    let root = Path::new(&resolved);
    let relative = file.strip_prefix(root).unwrap_or(file);
    let safe_name = relative.to_string_lossy().replace(['/', '\\'], "__");
    let state_dir = ensure_safe_kronn_state_dir(project_path)?;
    let backups_dir = state_dir.join("backups");
    refuse_symlink(&backups_dir, "MCP backup directory")?;
    std::fs::create_dir_all(&backups_dir)
        .map_err(|e| format!("Failed to create backup dir {}: {e}", backups_dir.display()))?;
    let configs_dir = backups_dir.join("mcp-configs");
    refuse_symlink(&configs_dir, "MCP backup directory")?;
    std::fs::create_dir_all(&configs_dir)
        .map_err(|e| format!("Failed to create backup dir {}: {e}", configs_dir.display()))?;
    let backup = configs_dir.join(format!("{safe_name}.backup"));
    refuse_symlink(&backup, "MCP backup file")?;
    if backup.exists() {
        // A backup taken before Kronn kept these values encrypted holds them.
        if crate::core::mcp_secret_refs::enabled() {
            let current = std::fs::read_to_string(&backup).ok();
            if let Some(redacted) = current
                .as_deref()
                .and_then(redact_mcp_env_values)
                .map(|redacted| format!("{redacted}\n"))
                .filter(|redacted| current.as_deref() != Some(redacted.as_str()))
            {
                std::fs::write(&backup, redacted)
                    .map_err(|e| format!("Failed to redact backup {}: {e}", backup.display()))?;
            }
        }
        return Ok(());
    }
    ensure_local_exclude(project_path, ".kronn/");
    let redacted = crate::core::mcp_secret_refs::enabled()
        .then(|| std::fs::read_to_string(file).ok())
        .flatten()
        .and_then(|content| redact_mcp_env_values(&content));
    match redacted {
        Some(content) => std::fs::write(&backup, format!("{content}\n")),
        None => std::fs::copy(file, &backup).map(|_| ()),
    }
    .map_err(|e| {
        format!(
            "Failed to back up {} to {}: {e}",
            file.display(),
            backup.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("Failed to secure backup {}: {e}", backup.display()))?;
    }
    Ok(())
}

/// Under Docker an entry Kronn did not write but that runs the very server of a
/// config it manages (same command and arguments, or same URL) was imported
/// from this file: Kronn owns it now, so its token values give way to
/// references. Left alone, a token written by hand or by the old `kronn mcp
/// sync` stayed readable by every agent of the container.
fn takes_over_under_docker(current: &serde_json::Value, wanted: &serde_json::Value) -> bool {
    if !crate::core::mcp_secret_refs::enabled() {
        return false;
    }
    let identity = |entry: &serde_json::Value| {
        (
            entry.get("command").cloned(),
            entry.get("args").cloned(),
            entry.get("url").cloned(),
        )
    };
    let (command, args, url) = identity(wanted);
    (command.is_some() || url.is_some()) && identity(current) == (command, args, url)
}

/// The backup of a config whose values Kronn now keeps encrypted, without
/// them: under Docker the backup sits in the repository, where every agent of
/// the container reads.
fn redact_mcp_env_values(content: &str) -> Option<String> {
    let mut root: serde_json::Value = serde_json::from_str(content).ok()?;
    let servers = root.get_mut("mcpServers")?.as_object_mut()?;
    for entry in servers.values_mut() {
        if let Some(env) = entry.get_mut("env").and_then(|env| env.as_object_mut()) {
            for value in env.values_mut() {
                *value = serde_json::Value::String("<kept encrypted by Kronn>".into());
            }
        }
    }
    serde_json::to_string_pretty(&root).ok()
}

fn secure_file_0600(file: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("Failed to secure MCP config {}: {e}", file.display()))?;
    }
    Ok(())
}

fn ownership_state_path(project_path: &str) -> PathBuf {
    let resolved = resolve_host_path(project_path);
    Path::new(&resolved).join(MCP_OWNERSHIP_STATE)
}

fn load_mcp_ownership(project_path: &str) -> Result<McpOwnershipState, String> {
    let path = ownership_state_path(project_path);
    refuse_project_symlink_chain(project_path, &path, "MCP ownership state")?;
    if !path.exists() {
        return Ok(McpOwnershipState::default());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read MCP ownership state {}: {e}", path.display()))?;
    match serde_json::from_str::<McpOwnershipState>(&raw) {
        Ok(state) if state.version == 1 => Ok(state),
        Ok(state) => {
            backup_before_refusal(project_path, &path)?;
            Err(format!(
                "Unsupported MCP ownership state version {} in {}; refusing config mutation",
                state.version,
                path.display()
            ))
        }
        Err(e) => {
            backup_before_refusal(project_path, &path)?;
            Err(format!(
                "Invalid MCP ownership state {}: {e}; refusing config mutation",
                path.display()
            ))
        }
    }
}

fn save_mcp_ownership(project_path: &str, state: &McpOwnershipState) -> Result<(), String> {
    let path = ownership_state_path(project_path);
    ensure_safe_kronn_state_dir(project_path)?;
    refuse_project_symlink_chain(project_path, &path, "MCP ownership state")?;
    ensure_local_exclude(project_path, ".kronn/");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Failed to create MCP ownership dir {}: {e}",
                parent.display()
            )
        })?;
    }
    let content = format!(
        "{}\n",
        serde_json::to_string_pretty(state)
            .map_err(|e| format!("Failed to serialize MCP ownership state: {e}"))?
    );
    if std::fs::read(&path).is_ok_and(|current| current == content.as_bytes()) {
        return secure_file_0600(&path);
    }
    atomic_write(&path, &content)?;
    secure_file_0600(&path)
}

/// KT-2261 — a merge that produced the bytes already on disk writes nothing: a
/// launch retried every few seconds must not rewrite every agent's config.
/// `Ok(false)` when nothing was written.
fn write_merged_config(
    file: &Path,
    content: &str,
    observed: Option<&[u8]>,
) -> Result<bool, String> {
    if observed == Some(content.as_bytes()) {
        return Ok(false);
    }
    atomic_write_if_unchanged(file, content, observed)?;
    Ok(true)
}

/// The entries Kronn now owns in `file`, and whether the file was written.
/// A `kept` name Kronn owned stays on disk as it is, still owned.
fn merge_mcp_json_file(
    project_path: &str,
    file: &Path,
    data: &McpJsonFile,
    previously_owned: &BTreeSet<String>,
    kept: &BTreeSet<String>,
) -> Result<(BTreeSet<String>, bool), String> {
    refuse_project_symlink_chain(project_path, file, "MCP JSON config path")?;
    let existed = file.exists();
    if !existed && data.mcp_servers.is_empty() {
        return Ok((BTreeSet::new(), false));
    }
    let observed_content;
    let mut root = if existed {
        let raw = std::fs::read_to_string(file)
            .map_err(|e| format!("Failed to read existing config {}: {e}", file.display()))?;
        observed_content = Some(raw.as_bytes().to_vec());
        match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(serde_json::Value::Object(object)) => object,
            Ok(_) => {
                backup_before_refusal(project_path, file)?;
                return Err(format!(
                    "Existing config {} is not a JSON object; refusing overwrite",
                    file.display()
                ));
            }
            Err(e) => {
                backup_before_refusal(project_path, file)?;
                return Err(format!(
                    "Invalid existing JSON config {}: {e}; refusing overwrite",
                    file.display()
                ));
            }
        }
    } else {
        observed_content = None;
        serde_json::Map::new()
    };

    let servers = root
        .entry("mcpServers".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let serde_json::Value::Object(existing) = servers else {
        backup_before_refusal(project_path, file)?;
        return Err(format!(
            "Existing config {} has a non-object mcpServers field; refusing overwrite",
            file.display()
        ));
    };

    let desired: BTreeMap<String, serde_json::Value> = data
        .mcp_servers
        .iter()
        .map(|(name, entry)| {
            serde_json::to_value(entry)
                .map(|value| (name.clone(), value))
                .map_err(|e| format!("Failed to serialize MCP entry {name}: {e}"))
        })
        .collect::<Result<_, _>>()?;

    for name in previously_owned {
        if !desired.contains_key(name) && !kept.contains(name) {
            existing.remove(name);
        }
    }

    let mut now_owned: BTreeSet<String> = previously_owned
        .iter()
        .filter(|name| kept.contains(*name) && existing.contains_key(*name))
        .filter(|name| !desired.contains_key(*name))
        .cloned()
        .collect();
    let mut collisions: Vec<String> = Vec::new();
    for (name, wanted) in desired {
        match existing.get(&name) {
            Some(current)
                if previously_owned.contains(&name)
                    || current == &wanted
                    || takes_over_under_docker(current, &wanted) =>
            {
                existing.insert(name.clone(), wanted);
                now_owned.insert(name);
            }
            Some(_) => {
                // Collected, not logged one by one. A sync walks every project
                // × every agent config file, so a handful of standing
                // collisions became 12 436 identical warnings in one report —
                // enough to bury the 712 real errors underneath them. One line
                // per file keeps the signal and drops the repetition.
                collisions.push(name.clone());
            }
            None => {
                existing.insert(name.clone(), wanted);
                now_owned.insert(name);
            }
        }
    }

    if !collisions.is_empty() {
        tracing::warn!(
            "MCP config: {} user-owned entr{} preserved in {} ({})",
            collisions.len(),
            if collisions.len() == 1 { "y" } else { "ies" },
            file.display(),
            collisions.join(", ")
        );
    }

    if existed {
        backup_before_refusal(project_path, file)?;
    }
    let content = serde_json::to_string_pretty(&serde_json::Value::Object(root))
        .map_err(|e| format!("JSON serialize error for {}: {e}", file.display()))?;
    let written = write_merged_config(file, &format!("{content}\n"), observed_content.as_deref())?;
    secure_file_0600(file)?;
    Ok((now_owned, written))
}

/// Merge an MCP section into an arbitrary project-local JSON config. Existing
/// top-level settings and colliding user-owned MCP entries are preserved.
pub fn write_mcp_json_to_subpath(
    project_path: &str,
    subpath: &str,
    data: &McpJsonFile,
) -> Result<(), String> {
    let resolved = resolve_host_path(project_path);
    let file = Path::new(&resolved).join(subpath);
    // Validate the complete chain before creating a missing nested parent.
    // Otherwise `create_dir_all(.kiro/settings)` would follow an existing
    // `.kiro` symlink and mutate a directory outside the project even though
    // the later merge correctly refuses the final file write.
    refuse_project_symlink_chain(project_path, &file, "MCP JSON config path")?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create dir {}: {}", parent.display(), e))?;
    }
    merge_mcp_json_file(
        project_path,
        &file,
        data,
        &BTreeSet::new(),
        &BTreeSet::new(),
    )
    .map(|_| ())
}

/// `Ok(false)` when the config file already held these bytes (KT-2261).
pub fn write_owned_mcp_json_to_subpath(
    project_path: &str,
    subpath: &str,
    data: &McpJsonFile,
) -> Result<bool, String> {
    write_owned_mcp_json_keeping(project_path, subpath, data, &BTreeSet::new(), "")
}

/// The names Kronn wrote into a project file, from its ownership state.
pub fn owned_mcp_names(project_path: &str, subpath: &str) -> Result<BTreeSet<String>, String> {
    Ok(load_mcp_ownership(project_path)?
        .files
        .remove(subpath)
        .unwrap_or_default())
}

/// The bytes an entry's digest reads: keys sorted, whatever the map order.
fn canonical_json(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        serde_json::Value::from(key.as_str()),
                        canonical_json(&map[key])
                    )
                })
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        serde_json::Value::Array(items) => {
            format!(
                "[{}]",
                items
                    .iter()
                    .map(canonical_json)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        other => other.to_string(),
    }
}

/// A digest of an entry under the instance key: the sidecar never holds an
/// offline oracle of the secrets in it. Empty with no valid key.
fn entry_digest(key: &str, entry: &serde_json::Value) -> String {
    crate::core::crypto::secret_keyed_digest(
        key,
        b"kronn-mcp-entry",
        canonical_json(entry).as_bytes(),
    )
}

/// How a rescan reads a name Kronn owns in a project file (KT-2333).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnedEntry {
    /// On disk as Kronn last wrote it: Kronn's own, whatever the DB holds now.
    AsWritten,
    /// Changed since Kronn wrote it: a new declaration of that name.
    Edited,
    /// Owned under a sidecar older than its digests: only the name is known.
    NameOnly,
}

/// The names Kronn owns in a project file, each compared with what it wrote.
pub fn owned_mcp_entries(
    project_path: &str,
    subpath: &str,
    key: &str,
) -> Result<BTreeMap<String, OwnedEntry>, String> {
    let mut state = load_mcp_ownership(project_path)?;
    let names = state.files.remove(subpath).unwrap_or_default();
    let digests = state.digests.remove(subpath).unwrap_or_default();
    let resolved = resolve_host_path(project_path);
    let on_disk: serde_json::Value = std::fs::read_to_string(Path::new(&resolved).join(subpath))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    Ok(names
        .into_iter()
        .map(|name| {
            let entry = on_disk
                .get("mcpServers")
                .and_then(|servers| servers.get(&name));
            let owned = match (digests.get(&name), entry) {
                (Some(digest), Some(entry))
                    if !digest.is_empty() && entry_digest(key, entry) == *digest =>
                {
                    OwnedEntry::AsWritten
                }
                (Some(_), _) => OwnedEntry::Edited,
                (None, _) => OwnedEntry::NameOnly,
            };
            (name, owned)
        })
        .collect())
}

/// As [`write_owned_mcp_json_to_subpath`], leaving the `kept` entries Kronn
/// wrote on disk as they are: their config's env cannot be decrypted (KT-2333).
/// `key` digests what it writes; a kept entry keeps the digest it had.
fn write_owned_mcp_json_keeping(
    project_path: &str,
    subpath: &str,
    data: &McpJsonFile,
    kept: &BTreeSet<String>,
    key: &str,
) -> Result<bool, String> {
    write_owned_mcp_json_owning(project_path, subpath, data, kept, key).map(|(written, _)| written)
}

/// [`write_owned_mcp_json_to_subpath`], with the names whose entry is exactly
/// Kronn's after the write: an entry another process put under a name stays
/// that process's, whatever fields it shares with Kronn's (KT-2355).
fn write_owned_mcp_json_owning(
    project_path: &str,
    subpath: &str,
    data: &McpJsonFile,
    kept: &BTreeSet<String>,
    key: &str,
) -> Result<(bool, BTreeSet<String>), String> {
    let mut state = load_mcp_ownership(project_path)?;
    let previous = state.files.get(subpath).cloned().unwrap_or_default();
    let previous_digests = state.digests.remove(subpath).unwrap_or_default();
    let resolved = resolve_host_path(project_path);
    let file = Path::new(&resolved).join(subpath);
    refuse_project_symlink_chain(project_path, &file, "MCP JSON config path")?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create dir {}: {e}", parent.display()))?;
    }
    let (now_owned, written) = merge_mcp_json_file(project_path, &file, data, &previous, kept)?;
    let digests: BTreeMap<String, String> = now_owned
        .iter()
        .filter_map(|name| {
            let digest = match data.mcp_servers.get(name) {
                Some(entry) => entry_digest(key, &serde_json::to_value(entry).ok()?),
                None => previous_digests.get(name)?.clone(),
            };
            (!digest.is_empty()).then(|| (name.clone(), digest))
        })
        .collect();
    if !digests.is_empty() {
        state.digests.insert(subpath.to_string(), digests);
    }
    if now_owned.is_empty() {
        state.files.remove(subpath);
    } else {
        state.files.insert(subpath.to_string(), now_owned.clone());
    }
    save_mcp_ownership(project_path, &state)?;
    Ok((written, now_owned))
}

#[cfg(any(windows, any(test, feature = "test-support")))]
pub use crate::core::atomic_file::atomic_write_if_unchanged_preserving_permissions;
pub use crate::core::atomic_file::{
    atomic_write, atomic_write_bytes, atomic_write_if_unchanged, write_atomic_temp,
};

/// File mtime as of `read_target_mtime` invocation. Returned as
/// `Option<SystemTime>` because the file may not exist yet (legitimate
/// for a first-time sync) — `None` means "no prior version to defend
/// against", and `atomic_write_checked` will not abort on absent files.
pub fn read_target_mtime(target: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(target)
        .ok()
        .and_then(|m| m.modified().ok())
}

/// Why an `atomic_write_checked` call failed.
#[derive(Debug)]
pub enum AtomicWriteCheckedError {
    /// Target was modified by a concurrent writer between the caller's
    /// read and our pre-rename re-check. Caller should NOT clobber —
    /// log a warning, drop the sync, and let the next tick retry.
    /// Real-world trigger: Claude Code itself rewriting `~/.claude.json`
    /// (cache, recents, mcpContextUris) while Kronn is mid-sync (cf.
    /// TD-20260427-host-sync-flock).
    ConcurrentWrite,
    /// Standard IO failure (permission, disk full, …).
    Io(String),
}

impl std::fmt::Display for AtomicWriteCheckedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AtomicWriteCheckedError::ConcurrentWrite => f.write_str(
                "concurrent writer detected (mtime moved) — sync aborted to preserve external edits",
            ),
            AtomicWriteCheckedError::Io(s) => write!(f, "io: {}", s),
        }
    }
}

// ─── HostMcpSync trait (TD-20260427-host-sync-trait) ────────────────────────
//
// Each Kronn-supported host CLI (Claude Code, Codex, Copilot, Gemini)
// has its own MCP config file with a different format and merge rule.
// The 4 `sync_*_global_config` functions used to duplicate the common
// orchestration (mtime snapshot, parent-dir creation, atomic write,
// success log, post-write chmod). The trait below centralises that
// orchestration so each CLI only owns its config-specific bits
// (path resolution, format-specific build, optional post-write).
//
// Adding a 5th CLI = one struct + one trait impl + one call in
// `sync_affected_projects`. No more 4× drift on cross-cutting
// concerns (workflow-run gate, mtime guard, write helper, log shape).

/// Plan returned by a `HostMcpSync::prepare` call. Carries everything
/// the generic driver needs to commit the write.
pub struct HostSyncPlan {
    /// Absolute path of the host config file on disk.
    pub path: PathBuf,
    /// Serialised file content, ready for `atomic_write_checked`.
    pub content: String,
    /// One-shot success log line ("Synced Codex global config (3 MCP servers)").
    pub summary: String,
    /// Mtime captured BEFORE the impl read the existing file. Used by
    /// the driver's `atomic_write_checked` to abort on concurrent edits.
    pub pre_mtime: Option<std::time::SystemTime>,
    /// Optional state file committed after the host config. Gemini uses it
    /// to keep Kronn ownership outside Gemini's closed settings schema. The
    /// previous state remains a safe recovery point if this write fails.
    pub followup_write: Option<(PathBuf, String, Option<std::time::SystemTime>)>,
}

/// A Kronn-managed outbound sync to a host CLI's global MCP config file.
///
/// Implementations encapsulate the format (TOML for Codex,
/// scope-aware JSON for Claude, flat JSON for Copilot/Gemini). Each one
/// replaces only the entries Kronn owns and writes the rest back. The driver
/// `run_host_sync` handles the cross-cutting concerns.
pub trait HostMcpSync: Sync {
    /// Human-readable label for log lines and the workflow-run gate.
    fn label(&self) -> &'static str;

    /// Build the next file content from the current DB state and the
    /// existing on-disk config (which the impl loads itself).
    ///
    /// Returns `Some(plan)` when there is something to write.
    /// Returns `None` when:
    /// - there's nothing to sync (empty Kronn state + file absent);
    /// - the existing file is corrupt (already backed up + warn-logged
    ///   by the impl's loader).
    ///
    /// Impls log their own warn / error lines for parsing / serialisation
    /// failures — the driver doesn't try to second-guess them.
    fn prepare(&self, conn: &rusqlite::Connection, secret: &str) -> Option<HostSyncPlan>;

    /// Hook to run after a successful atomic write (e.g. `chmod 0600`).
    /// Default: no-op.
    fn post_write(&self, _path: &Path) {}
}

// KT-2434: keep the permission to write global configs private. The public
// project sync is called by tests, too, often with no KRONN_DATA_DIR.
#[derive(Clone)]
struct HostSyncScope {
    #[cfg(any(test, feature = "test-support"))]
    fixture: Option<PathBuf>,
}

// Only the router regression in a dedicated child process opts in to
// adapter writes. Neither HOME nor a sync environment flag can opt in.
#[cfg(any(test, feature = "test-support"))]
static ROUTER_FIXTURE: std::sync::OnceLock<HostSyncScope> = std::sync::OnceLock::new();

#[cfg(any(test, feature = "test-support"))]
pub fn register_host_sync_router_fixture(home: &Path) {
    assert!(crate::core::config::in_test_binary());
    assert!(ROUTER_FIXTURE.set(HostSyncScope::fixture(home)).is_ok());
}

impl HostSyncScope {
    fn current() -> Option<Self> {
        if crate::core::config::in_test_binary() {
            #[cfg(any(test, feature = "test-support"))]
            return ROUTER_FIXTURE.get().cloned();
            #[cfg(not(any(test, feature = "test-support")))]
            return None;
        }
        let bridge = crate::agents::runner::disc_introspection_mcp_path_for_shared_config();
        if [
            std::env::current_dir().ok(),
            std::env::current_exe().ok(),
            bridge.map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        .any(|path| in_linked_checkout(&path))
        {
            tracing::info!("MCP host sync skipped for a linked checkout");
            return None;
        }
        Some(Self {
            #[cfg(any(test, feature = "test-support"))]
            fixture: None,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    fn fixture(home: &Path) -> Self {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let resolved = home.canonicalize().unwrap();
        assert!(resolved != temp && resolved.starts_with(temp));
        Self {
            fixture: Some(home.to_owned()),
        }
    }
}

// Git stores a file pointing at the shared metadata in linked worktrees
// and submodules. Check the original and resolved paths for symlinked bridges.
fn in_linked_checkout(path: &Path) -> bool {
    let linked = |p: &Path| p.ancestors().any(|dir| dir.join(".git").is_file());
    linked(path) || path.canonicalize().is_ok_and(|p| linked(&p))
}

#[cfg(any(test, feature = "test-support"))]
pub fn run_host_sync_in_fixture(
    home: &Path,
    t: &dyn HostMcpSync,
    conn: &rusqlite::Connection,
    secret: &str,
) {
    run_host_sync(&HostSyncScope::fixture(home), t, conn, secret);
}

/// Generic orchestrator for `HostMcpSync` impls. Centralises:
/// 1. parent-dir creation
/// 2. mtime-checked atomic write (TD-host-sync-flock)
/// 3. standardised log shape (helped by `write_host_config_checked`)
/// 4. post-write hook on success
///
/// The workflow-run gate (TD-host-sync-workflow-race) is handled at
/// `sync_affected_projects` entry, OUT of this loop, so all four CLIs
/// back off in lockstep.
fn run_host_sync(
    _scope: &HostSyncScope,
    t: &dyn HostMcpSync,
    conn: &rusqlite::Connection,
    secret: &str,
) {
    let label = t.label();
    let plan = match t.prepare(conn, secret) {
        Some(p) => p,
        None => return,
    };
    #[cfg(any(test, feature = "test-support"))]
    if let Some(home) = &_scope.fixture {
        assert!(plan.path.starts_with(home));
        if let Some((path, ..)) = &plan.followup_write {
            assert!(path.starts_with(home));
        }
    }
    if let Some(parent) = plan.path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            tracing::error!(
                "{} sync: cannot create dir {}: {}",
                label,
                parent.display(),
                e
            );
            return;
        }
    }
    if !write_host_config_checked(
        &plan.path,
        &plan.content,
        plan.pre_mtime,
        label,
        &plan.summary,
    ) {
        return;
    }
    t.post_write(&plan.path);
    if let Some((path, content, pre_mtime)) = &plan.followup_write {
        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                tracing::error!(
                    "{} sync: cannot create state dir {}: {}",
                    label,
                    parent.display(),
                    e
                );
                return;
            }
        }
        write_host_config_checked(path, content, *pre_mtime, label, "Synced ownership state");
    }
}

/// One-shot helper that wraps `atomic_write_checked` with the
/// standardised log-line shape used by every host-sync function
/// (`sync_codex_global_config`, `sync_copilot_global_config`,
/// `sync_claude_global_config`, `sync_gemini_global_config`).
///
/// Centralising the post-write reporting means a future change (e.g.
/// adding `flock`, swapping to a metric counter, etc.) lives in one
/// place instead of four.
///
/// `success_msg` is logged at `info` on `Ok` — caller passes the
/// already-formatted line ("Synced Codex global config (3 MCP servers)").
/// `target_label` is used in the deferred / IO error lines so the
/// operator can tell which sync is whining.
///
/// Returns `true` iff the write actually committed — callers that need
/// to do post-success work (e.g. chmod 0600 the new file) can branch
/// without re-stating the file. A `false` return doesn't differentiate
/// concurrent-write from IO failure — the log line already did.
pub fn write_host_config_checked(
    target: &Path,
    content: &str,
    expected_mtime: Option<std::time::SystemTime>,
    target_label: &str,
    success_msg: &str,
) -> bool {
    match atomic_write_checked(target, content, expected_mtime) {
        Ok(()) => {
            tracing::info!("{}", success_msg);
            true
        }
        Err(AtomicWriteCheckedError::ConcurrentWrite) => {
            tracing::warn!(
                "{} sync aborted: {} was modified concurrently. Skipping this tick.",
                target_label,
                target.display()
            );
            false
        }
        Err(AtomicWriteCheckedError::Io(e)) => {
            tracing::error!(
                "{} sync: atomic_write {}: {}",
                target_label,
                target.display(),
                e
            );
            false
        }
    }
}

/// Atomic write with a CAS-style mtime guard.
///
/// `expected_mtime`:
/// - `None`         → no prior version (first install) → write unconditionally.
/// - `Some(stamp)`  → caller observed `stamp` BEFORE reading the file.
///   We re-stat the target right before the rename; if its mtime moved
///   past `stamp`, abort with `ConcurrentWrite`. The caller's pending
///   content is dropped — we'd rather miss a sync tick than overwrite
///   the user's running CLI state (cf. TD-20260427-host-sync-flock).
///
/// Pure mtime check (no `flock`): the documented threat is Claude Code /
/// Gemini CLI racing Kronn over their own config files. Both write via
/// rename, both bump mtime. mtime monotonicity is enough to catch the
/// race; flock would only help against concurrent *Kronn* writers,
/// which don't happen (sync is sequential).
pub fn atomic_write_checked(
    target: &Path,
    content: &str,
    expected_mtime: Option<std::time::SystemTime>,
) -> Result<(), AtomicWriteCheckedError> {
    if let Some(prev) = expected_mtime {
        if let Some(curr) = read_target_mtime(target) {
            // Strictly-greater on purpose: equality means "untouched";
            // some filesystems clamp mtime resolution to 1 s, so the
            // common "user touched it, then we read, then we'd rename
            // 100 ms later" still catches because curr > prev when
            // they actually edited.
            if curr > prev {
                return Err(AtomicWriteCheckedError::ConcurrentWrite);
            }
        }
        // Target disappeared since the read → unusual but not a clobber.
        // Treat as concurrent write: a deletion is also a state change
        // we should not paper over.
        else {
            return Err(AtomicWriteCheckedError::ConcurrentWrite);
        }
    }
    atomic_write(target, content).map_err(AtomicWriteCheckedError::Io)
}

/// Ensure Claude Code's settings.local.json has all MCP server names in enabledMcpjsonServers.
/// Claude Code uses this list as a whitelist — MCPs not listed are silently ignored,
/// even when enableAllProjectMcpServers is true (known bug #24657).
/// Sync `enabledMcpjsonServers` in `.claude/settings.local.json` to match
/// the fully merged `.mcp.json` keys exactly. Callers must pass the post-merge
/// file, including manual user MCPs; otherwise this whitelist would silently
/// disable entries that the safe config merge deliberately preserved.
/// This fixes the naming migration
/// issue (TD-20260403-mcp-naming-migration) where old keys (`server.name`)
/// stayed in the whitelist after we switched to `config.label` as the key.
///
/// Strategy: REPLACE the whitelist with exactly the current `.mcp.json` keys.
/// Old stale entries (from renamed MCPs, deleted configs, etc.) are removed.
/// Claude Code only loads MCPs that are BOTH in `.mcp.json` AND whitelisted,
/// so the whitelist must be a superset of `.mcp.json` keys.
///
/// KT-2355: with `kronn_owned` (an authenticator is enrolled) a name joins the
/// list only when this write left Kronn's own entry under it, an approved
/// launch; a name already listed stays while the file holds it. An entry
/// another process wrote into `.mcp.json` is approved through Kronn first,
/// never by this list.
pub fn sync_claude_enabled_servers(
    project_path: &str,
    mcp_servers: &HashMap<String, McpServerEntry>,
    kronn_owned: Option<&BTreeSet<String>>,
) {
    let resolved = resolve_host_path(project_path);
    let settings_dir = Path::new(&resolved).join(".claude");
    let settings_file = settings_dir.join("settings.local.json");

    if !settings_file.exists() {
        return; // No settings.local.json → Claude Code loads all MCPs by default
    }

    let content = match std::fs::read_to_string(&settings_file) {
        Ok(c) => c,
        Err(_) => return,
    };

    let mut settings: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(_) => return,
    };

    // Only act if enabledMcpjsonServers exists (don't create it if absent)
    if settings
        .get("enabledMcpjsonServers")
        .and_then(|v| v.as_array())
        .is_none()
    {
        return;
    }

    let old_enabled: Vec<String> = settings["enabledMcpjsonServers"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    // Build the new whitelist from the keys of the current .mcp.json: a stale
    // name leaves; once enrolled, a new one only as Kronn wrote it.
    let listed = |name: &String| {
        kronn_owned.is_none_or(|owned| old_enabled.contains(name) || owned.contains(name))
    };
    let new_set: std::collections::HashSet<&str> = mcp_servers
        .keys()
        .filter(|name| listed(name))
        .map(String::as_str)
        .collect();
    let mut new_enabled: Vec<&str> = new_set.iter().copied().collect();
    new_enabled.sort_unstable();
    settings["enabledMcpjsonServers"] = serde_json::Value::Array(
        new_enabled
            .into_iter()
            .map(|name| serde_json::Value::String(name.to_string()))
            .collect(),
    );

    // Log what changed for debugging
    let old_set: std::collections::HashSet<&str> = old_enabled.iter().map(|s| s.as_str()).collect();
    let added: Vec<&&str> = new_set.difference(&old_set).collect();
    let removed: Vec<&&str> = old_set.difference(&new_set).collect();

    if added.is_empty() && removed.is_empty() {
        return; // No changes needed
    }

    if let Ok(json) = serde_json::to_string_pretty(&settings) {
        let _ = atomic_write(&settings_file, &json);
        if !added.is_empty() {
            tracing::info!("Claude enabledMcpjsonServers: added {:?}", added);
        }
        if !removed.is_empty() {
            tracing::info!("Claude enabledMcpjsonServers: removed stale {:?}", removed);
        }
    }
}

/// KT-2355 — the names whose entry in `.mcp.json` is Kronn's own after this
/// write, once an authenticator is enrolled (or its record cannot be read):
/// the only ones Claude's whitelist may gain then. `None` without an
/// enrolment, as before.
fn enrolled_whitelist_gate(owned: BTreeSet<String>) -> Option<BTreeSet<String>> {
    crate::core::trust_proof::treat_as_enrolled(crate::core::config::config_dir().ok().as_deref())
        .then_some(owned)
}

/// One entry per name: a name two entries share is left out whole, since one
/// would replace the other and a revoked credential could come back. Every
/// other entry is kept, and the names left out are returned (KT-2333).
pub(crate) fn unique_entries<V>(
    entries: Vec<(String, V)>,
) -> (HashMap<String, V>, BTreeSet<String>) {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (name, _) in &entries {
        *counts.entry(name.as_str()).or_default() += 1;
    }
    let shared: BTreeSet<String> = counts
        .into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(name, _)| name.to_string())
        .collect();
    let kept = entries
        .into_iter()
        .filter(|(name, _)| !shared.contains(name))
        .collect();
    (kept, shared)
}

/// Every name the writers leave out, with where: each project's files, the
/// general ones and the local CLIs' (Codex keys by slug) (KT-2333).
pub fn name_clashes(
    configs: &[crate::models::McpConfig],
    server_map: &HashMap<String, &crate::models::McpServer>,
    projects: &[crate::models::Project],
) -> Vec<crate::models::McpNameClash> {
    let mut out: BTreeMap<String, crate::models::McpNameClash> = BTreeMap::new();
    let written = |config: &&crate::models::McpConfig| {
        server_map
            .get(&config.server_id)
            .is_some_and(|server| !matches!(server.transport, McpTransport::ApiOnly))
    };
    for project in projects {
        let reach: Vec<&crate::models::McpConfig> = configs
            .iter()
            .filter(|config| config.is_global || config.project_ids.contains(&project.id))
            .filter(written)
            .collect();
        for label in clashing_names(reach.iter().copied(), server_map, str::to_string) {
            clash_entry(&mut out, &label, &reach)
                .project_names
                .push(project.name.clone());
        }
    }
    let general: Vec<&crate::models::McpConfig> = configs
        .iter()
        .filter(|config| config.include_general)
        .filter(written)
        .collect();
    for label in clashing_names(general.iter().copied(), server_map, str::to_string) {
        clash_entry(&mut out, &label, &general).general = true;
    }
    let host: Vec<&crate::models::McpConfig> = configs
        .iter()
        .filter(|config| should_host_sync(config))
        .filter(written)
        .collect();
    for label in host_clashing_labels(configs, server_map) {
        clash_entry(&mut out, &label, &host).local_clis = true;
    }
    out.into_values().collect()
}

/// The clash of `label`, naming the configs of `members` that hold it.
fn clash_entry<'a>(
    out: &'a mut BTreeMap<String, crate::models::McpNameClash>,
    label: &str,
    members: &[&crate::models::McpConfig],
) -> &'a mut crate::models::McpNameClash {
    let entry = out
        .entry(label.to_string())
        .or_insert_with(|| crate::models::McpNameClash {
            label: label.to_string(),
            config_ids: Vec::new(),
            project_names: Vec::new(),
            general: false,
            local_clis: false,
        });
    for config in members.iter().filter(|config| config.label == label) {
        if !entry.config_ids.contains(&config.id) {
            entry.config_ids.push(config.id.clone());
        }
    }
    entry.config_ids.sort();
    entry
}

/// The names left out of every local CLI: held by two host-synced plugins, or
/// one Codex key among stdio ones. Each host sync drops them before any skip
/// of its own, so every CLI agrees with [`name_clashes`] (KT-2333).
fn host_clashing_labels(
    configs: &[crate::models::McpConfig],
    server_map: &HashMap<String, &crate::models::McpServer>,
) -> BTreeSet<String> {
    let host: Vec<&crate::models::McpConfig> = configs
        .iter()
        .filter(|config| should_host_sync(config))
        .filter(|config| {
            server_map
                .get(&config.server_id)
                .is_some_and(|server| !matches!(server.transport, McpTransport::ApiOnly))
        })
        .collect();
    let mut on_hosts = clashing_names(host.iter().copied(), server_map, str::to_string);
    let stdio = host.iter().copied().filter(|config| {
        server_map
            .get(&config.server_id)
            .is_some_and(|server| matches!(server.transport, McpTransport::Stdio { .. }))
    });
    let slugs = clashing_names(stdio, server_map, slugify_label);
    on_hosts.extend(
        host.iter()
            .filter(|config| slugs.contains(&slugify_label(&config.label)))
            .map(|config| config.label.clone()),
    );
    on_hosts
}

/// The names two or more of `configs` would write into one file, by `key`:
/// those configs are left out of it, whatever else a writer skips (KT-2333).
pub(crate) fn clashing_names<'a>(
    configs: impl IntoIterator<Item = &'a crate::models::McpConfig>,
    server_map: &HashMap<String, &crate::models::McpServer>,
    key: impl Fn(&str) -> String,
) -> BTreeSet<String> {
    let written = configs.into_iter().filter(|config| {
        server_map
            .get(&config.server_id)
            .is_some_and(|server| !matches!(server.transport, McpTransport::ApiOnly))
    });
    unique_entries(written.map(|config| (key(&config.label), ())).collect()).1
}

/// Write a .mcp.json to `target_dir` with all MCP configs that have `include_general` set.
/// Used for general discussions (no project) so agents still have access to global MCPs.
/// Decrypt a config's env for writing into an on-disk agent config file.
///
/// `Err` = the config EXPECTS secrets (`env_keys` non-empty) but decryption
/// failed: the caller keeps that entry on disk as it is and writes the rest
/// (KT-2333). Writing it with `env: {}` or dropping it would clobber good
/// secrets (the 2026-06-30 incident class). No expected keys: an empty map.
pub(crate) fn decrypt_env_strict(
    config: &crate::models::McpConfig,
    secret: &str,
) -> Result<HashMap<String, String>, String> {
    match crate::db::mcps::decrypt_env(&config.env_encrypted, secret) {
        Ok(e) => Ok(e),
        Err(_) if config.env_keys.is_empty() => Ok(HashMap::new()),
        Err(e) => {
            let msg = format!(
                "MCP '{}': {} env key(s) configured but decryption failed ({}) — ABORTING this \
                 config-file write so existing on-disk secrets are not clobbered. Fix the \
                 encryption key (Settings → Security) or re-enter the MCP's env values.",
                config.label,
                config.env_keys.len(),
                e
            );
            tracing::error!("{msg}");
            Err(msg)
        }
    }
}

/// Labels of the configs writing a file entry whose expected env cannot be
/// decrypted: the sync keeps those entries as they are, a rescan adopts none (KT-2333).
pub fn unreadable_labels(
    configs: &[crate::models::McpConfig],
    servers: &HashMap<String, &crate::models::McpServer>,
    secret: &str,
) -> BTreeSet<String> {
    configs
        .iter()
        .filter(|config| {
            !matches!(
                servers
                    .get(&config.server_id)
                    .map(|server| &server.transport),
                Some(McpTransport::ApiOnly)
            ) && !config.env_keys.is_empty()
                && crate::db::mcps::decrypt_env(&config.env_encrypted, secret).is_err()
        })
        .map(|config| config.label.clone())
        .collect()
}

/// KT-2355 — `configs` less the launches the one judge
/// ([`plugin_launch::approved`]) does not approve, on the env read first:
/// those reach no file. One whose env cannot be read and lists keys stays, for
/// the strict decrypt to abort the whole write on; one listing none is judged
/// as written, with no env.
pub fn approved_launches(
    conn: &rusqlite::Connection,
    configs: Vec<crate::models::McpConfig>,
    servers: &HashMap<String, &crate::models::McpServer>,
    secret: &str,
) -> Result<Vec<crate::models::McpConfig>, String> {
    use crate::core::plugin_launch;
    let marks = crate::db::mcps::launch_marks(conn).map_err(|e| e.to_string())?;
    Ok(configs
        .into_iter()
        .filter(|config| {
            let Some(server) = servers.get(&config.server_id) else {
                return true;
            };
            let args = config.args_override.as_ref();
            let synced = should_host_sync(config);
            let env = match crate::db::mcps::decrypt_env(&config.env_encrypted, secret) {
                Ok(env) => env,
                Err(_) if config.env_keys.is_empty() => HashMap::new(),
                Err(_) => return true,
            };
            let mark = marks.get(&config.id).map(String::as_str);
            let approved = plugin_launch::approved(
                server,
                args,
                &config.env_keys,
                Some(&env),
                mark,
                secret,
                synced,
            );
            if !approved {
                tracing::warn!(
                    "MCP '{}': its launch waits for a human's approval, written to no file",
                    config.label
                );
            }
            approved
        })
        .collect())
}

/// Availability of `command` for a HOST CLI. Codex/Copilot read their global
/// config on the host — natively the backend PATH IS the host PATH, but under
/// Docker it isn't: check the mounted host bins (KRONN_HOST_BIN), accepting
/// symlink entries (brew Cellar links dangle inside the container — see
/// rtk_detect). Absolute paths and an unset KRONN_HOST_BIN are unverifiable
/// from the container → keep the entry (a startup warning on the host beats
/// silently dropping a working MCP).
pub fn host_mcp_command_available(command: &str) -> bool {
    if !crate::core::env::is_docker() {
        return is_command_available(command);
    }
    if command.starts_with('/') || command.starts_with('.') {
        return true;
    }
    match crate::core::child_env::var("KRONN_HOST_BIN") {
        Ok(hb) => std::env::split_paths(&hb).any(|dir| {
            let p = dir.join(command);
            p.exists() || p.symlink_metadata().is_ok()
        }),
        Err(_) => true,
    }
}

pub fn write_general_mcp_json(
    conn: &rusqlite::Connection,
    secret: &str,
    target_dir: &str,
) -> Result<(), String> {
    let _sync_guard = lock_project_config_sync();
    use crate::db;

    let configs = db::mcps::list_configs(conn).map_err(|e| e.to_string())?;
    let general_configs: Vec<_> = configs.into_iter().filter(|c| c.include_general).collect();
    let servers = db::mcps::list_servers(conn).map_err(|e| e.to_string())?;
    let server_map: HashMap<String, &crate::models::McpServer> =
        servers.iter().map(|s| (s.id.clone(), s)).collect();
    // KT-2355: a launch no human approved reaches no file.
    let general_configs = approved_launches(conn, general_configs, &server_map, secret)?;
    let clashes = clashing_names(&general_configs, &server_map, str::to_string);
    if !clashes.is_empty() {
        tracing::warn!(
            "Plugins sharing a name left out of the files of discussions without a project: {clashes:?}"
        );
    }
    let general_configs: Vec<_> = general_configs
        .into_iter()
        .filter(|config| !clashes.contains(&config.label))
        .collect();
    // Don't early-return on empty: even when no user-configured MCPs are
    // marked include_general, we still want to ship the kronn-internal
    // introspection bridge into the workspace. Pre-fix the .mcp.json was
    // never written for general discussions on a vanilla install, so the
    // agent had no path to disc_meta / disc_get_message / disc_summarize.

    let mut mcp_servers = HashMap::new();
    let secret_refs = crate::core::mcp_secret_refs::enabled();
    let mut reference_values: Vec<(String, String)> = Vec::new();
    let mut secret_bearing: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut kept: BTreeSet<String> = BTreeSet::new();
    for config in &general_configs {
        let server = match server_map.get(&config.server_id) {
            Some(s) => s,
            None => continue,
        };
        // Unreadable: its entries stay on disk as they are, the rest is written.
        let Ok(env) = decrypt_env_strict(config, secret) else {
            kept.insert(config.label.clone());
            continue;
        };
        let carries_secrets = secret_refs && !env.is_empty();
        let env = if carries_secrets {
            let (references, values) =
                crate::core::mcp_secret_refs::as_references(&config.id, &env);
            reference_values.extend(values);
            secret_bearing.insert(config.label.clone());
            references
        } else {
            env
        };

        let entry = match &server.transport {
            McpTransport::Stdio { command, args } => {
                if !is_command_available(command) {
                    continue;
                }
                let final_args = config.args_override.clone().unwrap_or_else(|| args.clone());
                McpServerEntry {
                    command: Some(command.clone()),
                    args: Some(final_args),
                    url: None,
                    env,
                }
            }
            McpTransport::Sse { url } | McpTransport::Streamable { url } => McpServerEntry {
                command: None,
                args: None,
                url: Some(url.clone()),
                env,
            },
            // API-only plugins never get written to .mcp.json — their
            // capability is surfaced to the agent via prompt injection in
            // `build_api_context_block` (see api_context.rs). Skip silently.
            McpTransport::ApiOnly => continue,
        };
        mcp_servers.insert(config.label.clone(), entry);
    }
    if secret_refs {
        crate::core::mcp_secret_refs::remember(target_dir, reference_values);
    }

    // Always write `.mcp.json` for general discussions, even when the
    // user has zero MCPs marked `include_general`. We still inject the
    // kronn-internal introspection bridge so the agent has access to
    // disc_meta / disc_get_message / disc_summarize.
    {
        // ── Claude Code: .mcp.json (stdio only) ──
        let stdio_only: HashMap<String, McpServerEntry> = mcp_servers
            .iter()
            .filter(|(_, e)| e.command.is_some())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut data = McpJsonFile {
            mcp_servers: stdio_only,
        };
        // Inject the kronn-internal server alongside the user's MCPs.
        // The disc id is forwarded via the agent process env, so a
        // single .mcp.json works for every discussion sharing this
        // workspace.
        inject_kronn_internal(&mut data);
        // With nothing to write and no file, nothing is created; a removal
        // still reaches an existing file.
        write_owned_mcp_json_keeping(target_dir, ".mcp.json", &data, &kept, secret)?;

        // Kiro, Gemini and Vibe get no secret-bearing MCP under Docker
        // (KT-964): only Claude Code resolves the references.
        mcp_servers.retain(|key, _| !secret_bearing.contains(key));

        // ── Kiro: .kiro/settings/mcp.json + .ai/mcp/mcp.json (filter incompatible) ──
        let kiro_servers: HashMap<String, McpServerEntry> = mcp_servers
            .iter()
            .filter(|(key, _)| {
                !general_configs.iter().any(|cfg| {
                    if let Some(srv) = server_map.get(&cfg.server_id) {
                        cfg.label.as_str() == key.as_str()
                            && check_incompatibility(srv, &AgentType::Kiro).is_some()
                    } else {
                        false
                    }
                })
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut kiro_data = McpJsonFile {
            mcp_servers: kiro_servers,
        };
        inject_kronn_internal(&mut kiro_data);
        write_owned_mcp_json_keeping(
            target_dir,
            ".kiro/settings/mcp.json",
            &kiro_data,
            &kept,
            secret,
        )?;
        write_owned_mcp_json_keeping(target_dir, ".ai/mcp/mcp.json", &kiro_data, &kept, secret)?;

        // ── Gemini: .gemini/settings.json (full, no localhost filter for desktop) ──
        let mut full_data = McpJsonFile {
            mcp_servers: mcp_servers.clone(),
        };
        inject_kronn_internal(&mut full_data);
        write_owned_mcp_json_keeping(
            target_dir,
            ".gemini/settings.json",
            &full_data,
            &kept,
            secret,
        )?;

        // ── Vibe: .vibe/config.toml ──
        let readable: Vec<_> = general_configs
            .iter()
            .filter(|config| !kept.contains(&config.label))
            .cloned()
            .collect();
        sync_vibe_project_config(target_dir, &readable, &server_map, secret, true, &kept)?;
    }
    Ok(())
}

// ─── Sync DB → disk ──────────────────────────────────────────────────────

/// Rebuild a project's .mcp.json from the DB state.
/// Collects all applicable MCP configs (direct + global), decrypts env,
/// and writes the result to disk.
/// Returns the names left out because two plugins share them.
pub fn sync_project_mcps_to_disk(
    conn: &rusqlite::Connection,
    project_id: &str,
    secret: &str,
) -> Result<BTreeSet<String>, String> {
    let _sync_guard = lock_project_config_sync();
    use crate::db;

    // Get project path
    let project = db::projects::list_projects(conn)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.id == project_id)
        .ok_or_else(|| format!("Project {} not found", project_id))?;

    // A project whose folder is gone (a removed worktree) is not recreated: writing its
    // agent files would rebuild a folder with no repository in it, which then looks like a
    // live checkout to every caller that only checks the path exists.
    if !Path::new(&resolve_host_path(&project.path)).is_dir() {
        return Err(format!("Project folder not found: {}", project.path));
    }

    // KT-971 — with `outside`, every agent file goes to a Kronn-owned stand-in
    // directory and the repository is not touched.
    let policy = db::projects::agent_files_policy(conn, project_id).map_err(|e| e.to_string())?;
    let target = match policy {
        crate::models::AgentFilesPolicy::Repo => project.path.clone(),
        crate::models::AgentFilesPolicy::Outside => {
            let dir = outside_agent_files_dir(&project.path)
                .ok_or("Kronn's data directory is unavailable for this project's agent files")?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir.to_string_lossy().into_owned()
        }
    };
    let in_repo = policy == crate::models::AgentFilesPolicy::Repo;

    // Get all configs for this project (direct + global)
    let configs = db::mcps::configs_for_project(conn, project_id).map_err(|e| e.to_string())?;

    // Get all servers
    let servers = db::mcps::list_servers(conn).map_err(|e| e.to_string())?;
    let server_map: HashMap<String, &crate::models::McpServer> =
        servers.iter().map(|s| (s.id.clone(), s)).collect();
    // KT-2355: a launch no human approved reaches no file.
    let configs = approved_launches(conn, configs, &server_map, secret)?;
    let clashes = clashing_names(&configs, &server_map, str::to_string);
    if !clashes.is_empty() {
        tracing::warn!(
            "Plugins sharing a name left out of {}'s MCP files: {clashes:?}",
            project.path
        );
    }
    // An env that cannot be decrypted keeps its entries on disk as they are,
    // under a clashing name too: dropping them would lose good secrets (KT-2333).
    let kept = unreadable_labels(&configs, &server_map, secret);
    let configs: Vec<_> = configs
        .into_iter()
        .filter(|config| !clashes.contains(&config.label))
        .collect();

    // Count configs per server to decide naming strategy:
    // - Single config for a server → use server.name (clean technical name)
    // - Multiple configs for same server → use config.label (to differentiate)
    // Pre-compute the set of config ids that are "incomplete" (env_keys
    // declared but values missing/empty, or cipher unreadable). We skip
    // these at write time so the agent doesn't choke on a broken MCP at
    // startup. The same list is exposed via `McpOverview` so the UI can
    // surface it as a warning to the operator.
    let incomplete_ids: std::collections::HashSet<String> =
        find_incomplete_configs(&configs, &server_map, secret)
            .into_iter()
            .map(|i| i.config_id)
            .collect();
    let writable: Vec<_> = configs
        .iter()
        .filter(|config| !incomplete_ids.contains(&config.id))
        .cloned()
        .collect();

    // Build the McpJsonFile
    let mut mcp_servers = HashMap::new();
    let mut synced_config_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    // KT-964 — under Docker, secret-bearing entries carry references only.
    let secret_refs = crate::core::mcp_secret_refs::enabled();
    let mut reference_values: Vec<(String, String)> = Vec::new();
    let mut secret_bearing: std::collections::HashSet<String> = std::collections::HashSet::new();
    for config in &configs {
        let server = match server_map.get(&config.server_id) {
            Some(s) => s,
            None => continue,
        };
        if incomplete_ids.contains(&config.id) {
            tracing::warn!(
                "MCP '{}' (server: {}) has incomplete env config — skipping write to project-level files. \
                 Operator can complete the values from the MCPs page.",
                config.label, server.name
            );
            continue;
        }

        // An unreadable env is incomplete, skipped above and kept on disk (KT-2333).
        let env = decrypt_env_strict(config, secret)?;
        let carries_secrets = secret_refs && !env.is_empty();
        let env = if carries_secrets {
            let (references, values) =
                crate::core::mcp_secret_refs::as_references(&config.id, &env);
            reference_values.extend(values);
            references
        } else {
            env
        };

        let entry = match &server.transport {
            McpTransport::Stdio { command, args } => {
                // Validate that the MCP command is available in PATH
                if !is_command_available(command) {
                    // Named, never its command: a command can hold a secret, and
                    // the debug log is a reader (KT-2343).
                    tracing::warn!(
                        "MCP server '{}': its command is not found in PATH — skipping",
                        server.name
                    );
                    continue;
                }
                let final_args = config.args_override.clone().unwrap_or_else(|| args.clone());
                McpServerEntry {
                    command: Some(command.clone()),
                    args: Some(final_args),
                    url: None,
                    env,
                }
            }
            McpTransport::Sse { url } | McpTransport::Streamable { url } => McpServerEntry {
                command: None,
                args: None,
                url: Some(url.clone()),
                env,
            },
            // API-only plugins are not written to `.mcp.json` — their
            // capability is surfaced to agents via prompt injection. Skip
            // silently so the rest of the sync (other MCPs on the same
            // project) continues normally.
            McpTransport::ApiOnly => continue,
        };

        // Always use config label as key — avoids case mismatch between
        // server.name (e.g. "Fastly") and lowercased variants ("fastly")
        let key = config.label.clone();
        if carries_secrets {
            secret_bearing.insert(key.clone());
        }
        mcp_servers.insert(key, entry);
        synced_config_ids.insert(config.id.clone());
    }
    if secret_refs {
        crate::core::mcp_secret_refs::remember(&project.path, reference_values);
    }

    if mcp_servers.is_empty() {
        // No user MCPs linked — but the built-in `kronn-internal` introspection
        // bridge must STILL be available to project-bound discussions. So we
        // don't blank the project: we write `.mcp.json` (+ Kiro/Gemini/.ai
        // variants) containing ONLY kronn-internal. Mirrors
        // `write_general_mcp_json` ("always write, even when only the injected
        // bridge is present"). Without this, a project with no other MCPs lost
        // kronn-internal entirely (the file was deleted) — reported 2026-06-26.
        if let Some(written) = write_kronn_internal_keeping(&target, &kept)? {
            if written {
                tracing::info!(
                    "Synced kronn-internal-only MCP configs for {} (no user MCPs)",
                    project.path
                );
            }
        } else {
            // Bridge path unresolved: remove only entries whose ownership was
            // previously recorded by Kronn. User settings and manual MCPs stay.
            let empty = McpJsonFile {
                mcp_servers: HashMap::new(),
            };
            for filename in &[
                ".mcp.json",
                ".kiro/settings/mcp.json",
                ".gemini/settings.json",
                ".ai/mcp/mcp.json",
            ] {
                write_owned_mcp_json_keeping(&target, filename, &empty, &kept, secret)?;
            }
        }
        // Vibe's host CLI supports stdio MCPs. The sync helper injects the
        // kronn-internal bridge even when the project has no user MCPs.
        if crate::agents::installed_or_unknown(&AgentType::Vibe) {
            sync_vibe_project_config(&target, &writable, &server_map, secret, true, &kept)?;
        }
    } else {
        // ── Claude Code: .mcp.json ──
        // Claude Code only supports stdio servers in .mcp.json.
        // SSE/Streamable entries (with only "url", no "command") break the schema
        // validation and cause Claude Code to reject the ENTIRE file → no MCPs at all.
        let stdio_only: HashMap<String, McpServerEntry> = mcp_servers
            .iter()
            .filter(|(_, entry)| entry.command.is_some())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut claude_data = McpJsonFile {
            mcp_servers: stdio_only,
        };
        // Inject kronn-internal so introspection tools are available
        // for project-bound discussions too. Disc id is forwarded via
        // the agent process env (KRONN_DISCUSSION_ID) — see runner.rs.
        inject_kronn_internal(&mut claude_data);
        let (written, owned) =
            write_owned_mcp_json_owning(&target, ".mcp.json", &claude_data, &kept, secret)?;
        if written {
            tracing::info!(
                "Synced .mcp.json for {} ({} stdio MCPs)",
                project.path,
                claude_data.mcp_servers.len()
            );
        }
        ensure_local_exclude(&target, ".mcp.json");

        // ── Claude Code settings.local.json: keep enabledMcpjsonServers in sync ──
        let merged_claude = read_mcp_json(&target).unwrap_or_else(|| claude_data.clone());
        let kronn_owned = enrolled_whitelist_gate(owned);
        sync_claude_enabled_servers(&target, &merged_claude.mcp_servers, kronn_owned.as_ref());

        // Full data — but filter out localhost SSE/Streamable (unreachable in Docker)
        let docker_safe: HashMap<String, McpServerEntry> = mcp_servers
            .into_iter()
            .filter(|(key, _)| {
                // Kiro and Gemini are not proven to resolve references, Vibe
                // does not: under Docker they get no secret-bearing MCP at all.
                let keep = !secret_bearing.contains(key);
                if !keep {
                    tracing::warn!(
                        "MCP '{key}' carries secrets: left out of Kiro/Gemini files under Docker \
                         (only Claude Code resolves the ${{KRONN_MCP_…}} references)"
                    );
                }
                keep
            })
            .filter(|(_, entry)| {
                if let Some(ref url) = entry.url {
                    !(url.contains("localhost")
                        || url.contains("127.0.0.1")
                        || url.contains("[::1]"))
                } else {
                    true
                }
            })
            .collect();
        let data = McpJsonFile {
            mcp_servers: docker_safe,
        };

        // ── Vibe: .vibe/config.toml ──
        if crate::agents::installed_or_unknown(&AgentType::Vibe) {
            sync_vibe_project_config(&target, &writable, &server_map, secret, true, &kept)?;
        }

        // ── Kiro: filter out incompatible servers ──
        let kiro_servers: HashMap<String, McpServerEntry> = {
            let mut filtered = data.mcp_servers.clone();
            let to_remove: Vec<String> = filtered
                .keys()
                .filter(|key| {
                    // Find matching server in server_map by checking config labels/names
                    configs.iter().any(|cfg| {
                        if let Some(srv) = server_map.get(&cfg.server_id) {
                            cfg.label.as_str() == key.as_str()
                                && check_incompatibility(srv, &AgentType::Kiro).is_some()
                        } else {
                            false
                        }
                    })
                })
                .cloned()
                .collect();
            for key in &to_remove {
                tracing::info!("Excluding '{}' from Kiro config (incompatible)", key);
                filtered.remove(key);
            }
            filtered
        };
        let mut kiro_data = McpJsonFile {
            mcp_servers: kiro_servers,
        };
        // Inject the introspection bridge so Kiro and the .ai/mcp variant
        // get the same kronn-internal entry as Claude Code's .mcp.json.
        let kiro_excluded_count = data.mcp_servers.len() - kiro_data.mcp_servers.len();
        inject_kronn_internal(&mut kiro_data);

        // ── Kiro: .kiro/settings/mcp.json ──
        // KT-2261 — a line only for a file that was written.
        let kiro = crate::agents::installed_or_unknown(&AgentType::Kiro);
        if kiro {
            if write_owned_mcp_json_keeping(
                &target,
                ".kiro/settings/mcp.json",
                &kiro_data,
                &kept,
                secret,
            )? {
                tracing::info!(
                    "Synced .kiro/settings/mcp.json for {} ({} servers, {} excluded)",
                    project.path,
                    kiro_data.mcp_servers.len(),
                    kiro_excluded_count
                );
            }
            ensure_local_exclude(&target, ".kiro/settings/");
        }

        // ── Gemini CLI: .gemini/settings.json (same JSON format as Claude) ──
        let mut gemini_data = data.clone();
        inject_kronn_internal(&mut gemini_data);
        if crate::agents::installed_or_unknown(&AgentType::GeminiCli) {
            if write_owned_mcp_json_keeping(
                &target,
                ".gemini/settings.json",
                &gemini_data,
                &kept,
                secret,
            )? {
                tracing::info!("Synced .gemini/settings.json for {}", project.path);
            }
            ensure_local_exclude(&target, ".gemini/");
        }

        // ── Kiro (new format): .ai/mcp/mcp.json ──
        if kiro {
            if write_owned_mcp_json_keeping(&target, ".ai/mcp/mcp.json", &kiro_data, &kept, secret)?
            {
                tracing::info!("Synced .ai/mcp/mcp.json for {}", project.path);
            }
            ensure_local_exclude(&target, ".ai/mcp/");
        }

        // NOTE: per-MCP usage-context files (`<docs>/operations/mcp-servers/<slug>.md`)
        // are NO LONGER auto-generated here. The plugin's usage knowledge already
        // reaches Kronn-launched agents via the injected `=== AVAILABLE APIs ===`
        // block (built from `api_spec`), so materialising the registry
        // `default_context` to disk was redundant — and the auto-files cluttered
        // project docs and drifted from the registry. The per-MCP context remains
        // MANUALLY editable via the McpPage drawer (read/write_mcp_context API);
        // we just stop seeding it automatically.
    }

    if !in_repo {
        // Skills and profiles still reach agents through their prompt.
        return Ok(clashes);
    }

    // ── Native skill & profile files (SKILL.md, agent files) ──
    // Full sync with cleanup: removes stale files from deselected skills/profiles.
    // Safe here because this runs at startup / project config change, not per-discussion.
    {
        let profile_ids: Vec<String> = project.default_profile_id.iter().cloned().collect();
        if let Err(e) = crate::core::native_files::sync_project_native_files_full(
            &project.path,
            &project.default_skill_ids,
            &profile_ids,
        ) {
            tracing::warn!("Failed to sync native files for {}: {}", project.path, e);
        }
    }

    // ── Ensure redirector files exist (auto-update for projects with ai/) ──
    ensure_redirectors(&project.path);

    Ok(clashes)
}

/// Public wrapper for tests.
pub fn ensure_redirectors_public(project_path: &str) {
    ensure_redirectors(project_path);
}

/// Ensure all agent redirector files exist in a project that has a
/// docs folder (post-pivot `docs/`, alt `doc/`, or legacy `ai/`).
/// Non-destructive: only creates missing files, never overwrites existing ones.
/// Called during MCP sync to keep redirectors up-to-date when Kronn adds new agent support.
fn ensure_redirectors(project_path: &str) {
    let resolved = resolve_host_path(project_path);
    let project_dir = Path::new(&resolved);

    // Only for projects that have ANY docs folder. Without a docs/
    // (or ai/) at all there's no point dropping CLAUDE.md redirectors.
    let docs_dir = crate::core::scanner::detect_docs_dir(project_dir);
    if !docs_dir.is_dir() {
        return;
    }
    // KT-841 — a redirector's whole purpose is to point at the canonical
    // entry file (`docs/AGENTS.md`, or the legacy `ai/index.md`); posting
    // one before that file exists (bootstrap-only `docs/` skeleton, audit
    // never ran) is a dead link, not a redirect. Wait for the real target.
    if !crate::core::scanner::detect_docs_entry(project_dir).is_file() {
        return;
    }

    let template_dir = crate::core::child_env::var("KRONN_TEMPLATES_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("templates"));

    if !template_dir.is_dir() {
        return;
    }

    let detected = crate::core::root_agent_files::detect_agent_adapters(project_dir);
    let report = crate::core::root_agent_files::install_detected_agent_files(
        project_dir,
        &template_dir,
        &detected,
    );
    for failure in report.failed {
        tracing::warn!("Agent instruction sync failed: {failure}");
    }
}

// ─── Vibe per-project sync ────────────────────────────────────────────────────

/// The entries Kronn now owns in `file`, and whether the file was written.
pub fn merge_vibe_config(
    project_path: &str,
    file: &Path,
    entries: &[VibeMcpEntry],
    previously_owned: &BTreeSet<String>,
) -> Result<(BTreeSet<String>, bool), String> {
    merge_vibe_config_keeping(
        project_path,
        file,
        entries,
        previously_owned,
        &BTreeSet::new(),
    )
}

/// Vibe normalizes ACP names before merging them into the TOML by name
/// (vibe.core.config.models.normalize_mcp_server_name). A raw spelling in
/// the file would then load twice and prevent session/new (KT-2052).
fn vibe_server_name(label: &str) -> String {
    let ascii: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    ascii.trim_matches(['_', '-']).chars().take(256).collect()
}

/// As [`merge_vibe_config`]; a `kept` name Kronn owned stays as it is, still owned.
fn merge_vibe_config_keeping(
    project_path: &str,
    file: &Path,
    entries: &[VibeMcpEntry],
    previously_owned: &BTreeSet<String>,
    kept: &BTreeSet<String>,
) -> Result<(BTreeSet<String>, bool), String> {
    refuse_project_symlink_chain(project_path, file, "Vibe config path")?;
    let existed = file.exists();
    if !existed && entries.is_empty() {
        return Ok((BTreeSet::new(), false));
    }
    let observed_content;
    let mut root = if existed {
        let raw = std::fs::read_to_string(file).map_err(|e| {
            format!(
                "Failed to read existing Vibe config {}: {e}",
                file.display()
            )
        })?;
        observed_content = Some(raw.as_bytes().to_vec());
        match toml::from_str::<toml::Table>(&raw) {
            Ok(table) => table,
            Err(e) => {
                backup_before_refusal(project_path, file)?;
                return Err(format!(
                    "Invalid existing Vibe config {}: {}; refusing overwrite",
                    file.display(),
                    crate::core::redact::toml_error_summary(&raw, &e)
                ));
            }
        }
    } else {
        observed_content = None;
        toml::Table::new()
    };

    let mut mcp_servers = entries.to_vec();
    mcp_servers.retain_mut(|entry| {
        let name = vibe_server_name(&entry.name);
        if name.is_empty() || (crate::acp::is_bridge_like(&name) && entry.name != "kronn-internal")
        {
            return false;
        }
        entry.name = name;
        true
    });
    let rendered = toml::Value::try_from(VibeConfig { mcp_servers })
        .map_err(|e| format!("Failed to serialize Vibe MCP entries: {e}"))?;
    let named: Vec<(String, toml::Value)> = rendered
        .get("mcp_servers")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| {
            value
                .get("name")
                .and_then(toml::Value::as_str)
                .map(|name| (name.to_string(), value.clone()))
        })
        .collect();
    let (desired, clashes) = unique_entries(named);
    if !clashes.is_empty() {
        tracing::warn!(
            "Plugins sharing a name left out of {}: {clashes:?}",
            file.display()
        );
    }
    let desired: BTreeMap<String, toml::Value> = desired.into_iter().collect();

    let servers = root
        .entry("mcp_servers".to_string())
        .or_insert_with(|| toml::Value::Array(Vec::new()));
    let Some(existing) = servers.as_array_mut() else {
        backup_before_refusal(project_path, file)?;
        return Err(format!(
            "Existing Vibe config {} has a non-array mcp_servers field; refusing overwrite",
            file.display()
        ));
    };

    // Ownership is recorded under the exact spelling previously written.
    // An unreadable config keeps its old entry under either spelling.
    let kept_names: BTreeSet<_> = kept.iter().map(|name| vibe_server_name(name)).collect();
    let mut now_owned = BTreeSet::new();
    existing.retain(|value| {
        let Some(name) = value.get("name").and_then(toml::Value::as_str) else {
            return true;
        };
        if !previously_owned.contains(name) {
            return true;
        }
        let keep = kept.contains(name) || kept_names.contains(name);
        if keep {
            now_owned.insert(name.to_string());
        }
        keep || desired.contains_key(name)
    });

    for (name, wanted) in desired {
        if kept_names.contains(&name) && name != "kronn-internal" {
            continue;
        }
        let found = existing.iter().position(|value| {
            value
                .get("name")
                .and_then(toml::Value::as_str)
                .is_some_and(|existing| vibe_server_name(existing) == name)
        });
        match found {
            Some(index)
                if (previously_owned.contains(&name)
                    && existing[index].get("name").and_then(toml::Value::as_str)
                        == Some(name.as_str()))
                    || existing[index] == wanted =>
            {
                existing[index] = wanted;
                now_owned.insert(name);
            }
            Some(_) => {
                tracing::warn!(
                    "Vibe MCP config collision in {} for '{}': preserving user-owned entry",
                    file.display(),
                    name
                );
            }
            None => {
                existing.push(wanted);
                now_owned.insert(name);
            }
        }
    }

    if existed {
        // TOML serialization cannot preserve comments/formatting. Keep the
        // exact first pre-merge file in ignored, mode-0600 Kronn state.
        backup_before_refusal(project_path, file)?;
    }
    let content = toml::to_string_pretty(&toml::Value::Table(root)).map_err(|e| {
        format!(
            "Failed to serialize merged Vibe config {}: {e}",
            file.display()
        )
    })?;
    let header =
        "# MCP section managed by Kronn; unrelated settings and manual MCPs are preserved.\n\n";
    let written = write_merged_config(
        file,
        &format!("{header}{content}"),
        observed_content.as_deref(),
    )?;
    secure_file_0600(file)?;
    Ok((now_owned, written))
}

/// Write .vibe/config.toml for a project with its MCP servers.
fn sync_vibe_project_config(
    project_path: &str,
    configs: &[crate::models::McpConfig],
    server_map: &HashMap<String, &crate::models::McpServer>,
    secret: &str,
    track_ownership: bool,
    kept: &BTreeSet<String>,
) -> Result<(), String> {
    let mut kept = kept.clone();
    let mut entries = Vec::new();
    // Vibe neither resolves `${VAR}` nor passes its environment to MCP servers
    // (probed 02/10): under Docker it gets no secret-bearing MCP (KT-964).
    let without_secrets = crate::core::mcp_secret_refs::enabled();

    for config in configs {
        // The bridge is a reserved, runtime-derived entry. Never copy a
        // detected/imported version from the DB: its script path may be stale
        // after an upgrade or reinstall. The canonical entry is appended
        // below from the currently resolvable shared path.
        if config.label.eq_ignore_ascii_case("kronn-internal") {
            continue;
        }
        let server = match server_map.get(&config.server_id) {
            Some(s) => s,
            None => continue,
        };

        // Unreadable: its entry stays as it is, the rest is written (KT-2333).
        let Ok(env) = decrypt_env_strict(config, secret) else {
            kept.insert(config.label.clone());
            continue;
        };
        if without_secrets && !env.is_empty() {
            tracing::warn!(
                "MCP '{}' carries secrets: left out of Vibe's config under Docker",
                config.label
            );
            continue;
        }

        let name = config.label.clone();

        let entry = match &server.transport {
            McpTransport::Stdio { command, args } => {
                let final_args = config.args_override.clone().unwrap_or_else(|| args.clone());
                VibeMcpEntry {
                    name,
                    transport: "stdio".into(),
                    command: Some(command.clone()),
                    args: Some(final_args),
                    url: None,
                    env,
                }
            }
            McpTransport::Sse { url } => VibeMcpEntry {
                name,
                transport: "http".into(),
                command: None,
                args: None,
                url: Some(url.clone()),
                env,
            },
            McpTransport::Streamable { url } => VibeMcpEntry {
                name,
                transport: "streamable-http".into(),
                command: None,
                args: None,
                url: Some(url.clone()),
                env,
            },
            // API-only plugins don't appear in Vibe's MCP config — they're
            // surfaced via agent prompt injection. Skip silently.
            McpTransport::ApiOnly => continue,
        };
        entries.push(entry);
    }

    if let Some(launch) = crate::agents::runner::disc_introspection_mcp_command_for_shared_config()
    {
        entries.push(VibeMcpEntry {
            name: "kronn-internal".into(),
            transport: "stdio".into(),
            command: Some(launch.command),
            args: Some(launch.args),
            url: None,
            env: launch.env,
        });
    }

    let resolved = resolve_host_path(project_path);
    let vibe_dir = Path::new(&resolved).join(".vibe");
    let vibe_config = vibe_dir.join("config.toml");

    let mut state = if track_ownership {
        load_mcp_ownership(project_path)?
    } else {
        McpOwnershipState::default()
    };
    let previous = state
        .files
        .get(".vibe/config.toml")
        .cloned()
        .unwrap_or_default();
    if entries.is_empty() && !vibe_config.exists() && previous.is_empty() {
        return Ok(());
    }
    refuse_project_symlink_chain(project_path, &vibe_config, "Vibe config path")?;
    std::fs::create_dir_all(&vibe_dir)
        .map_err(|e| format!("Failed to create .vibe dir at {}: {e}", vibe_dir.display()))?;
    let (now_owned, written) =
        merge_vibe_config_keeping(project_path, &vibe_config, &entries, &previous, &kept)?;
    if track_ownership {
        if now_owned.is_empty() {
            state.files.remove(".vibe/config.toml");
        } else {
            state
                .files
                .insert(".vibe/config.toml".to_string(), now_owned);
        }
        save_mcp_ownership(project_path, &state)?;
    }
    ensure_local_exclude(project_path, ".vibe/");
    if written {
        tracing::info!("Safely merged .vibe/config.toml for {}", project_path);
        warn_if_vibe_trust_blocks(&vibe_dir);
    }
    Ok(())
}

/// A written config is not a loaded config: Vibe silently drops the whole
/// layer when its trust store rejects the `.vibe` directory, taking every
/// Kronn-managed MCP server with it. Surface that here, at write time, rather
/// than leaving the user with an agent that reports no MCP and a file that
/// visibly contains them.
fn warn_if_vibe_trust_blocks(vibe_dir: &Path) {
    use crate::core::vibe_trust;

    if !vibe_trust::project_config_trust(vibe_dir.parent().unwrap_or(vibe_dir)).blocks_config_load()
    {
        return;
    }
    tracing::warn!(
        target: "kronn::host_sync",
        "Vibe config written to {} but its workspace trust is REVOKED — Vibe \
         will load zero MCP servers from it. {}",
        vibe_dir.display(),
        vibe_trust::remediation_hint(vibe_dir),
    );
}

// ─── Codex global sync ───────────────────────────────────────────────────────

/// Warn once if a host-native Codex config also exists in a different
/// directory than the one Kronn is about to write to.
///
/// Kronn syncs MCPs into a single `~/.codex/config.toml`. When run from
/// Docker / WSL the path is derived from `KRONN_HOST_HOME` or `HOME` inside
/// the container, while a host-native Codex install lives at `$USERPROFILE`
/// (Windows) or `$HOME` (Unix native). If the user installs Codex on the host
/// AND uses Kronn from Docker/WSL, the two configs diverge silently.
fn detect_codex_config_drift(active_dir: &Path) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WARNED: AtomicBool = AtomicBool::new(false);
    if WARNED.load(Ordering::Relaxed) {
        return;
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(host_home) = crate::core::child_env::var("KRONN_HOST_HOME") {
        candidates.push(PathBuf::from(format!("{}/.codex", host_home)));
    }
    if let Ok(home) = crate::core::child_env::var("HOME") {
        candidates.push(PathBuf::from(format!("{}/.codex", home)));
    }
    if let Ok(profile) = crate::core::child_env::var("USERPROFILE") {
        candidates.push(PathBuf::from(format!("{}/.codex", profile)));
    }

    let active_canon = active_dir.canonicalize().ok();
    for cand in &candidates {
        if !cand.join("config.toml").exists() {
            continue;
        }
        let cand_canon = cand.canonicalize().ok();
        let same = match (&active_canon, &cand_canon) {
            (Some(a), Some(b)) => a == b,
            _ => active_dir == cand,
        };
        if !same {
            tracing::warn!(
                "Codex config drift detected: Kronn writes to {} but another \
                 config also exists at {}. The two will diverge — pick a single \
                 source of truth (either run Codex inside Kronn's environment \
                 or set KRONN_HOST_HOME to point at the host install).",
                active_dir.display(),
                cand.display()
            );
            WARNED.store(true, Ordering::Relaxed);
            return;
        }
    }
}

/// Outcome of attempting to load an existing Codex `config.toml` for merge.
///
/// `Loaded(table)` — file parsed cleanly, returns the table to merge into.
/// `Empty`         — file does not exist or could not be read; start fresh.
/// `Aborted`       — file exists but is corrupt/non-table; the caller MUST
///                   abandon the sync without writing to avoid clobbering
///                   the user's existing provider config.
#[derive(Debug)]
pub enum CodexLoadOutcome {
    Loaded(toml::value::Table),
    Empty,
    Aborted,
}

/// Read an existing Codex `config.toml`, returning a parsed table or signalling
/// that the caller must abort. On parse failure we copy the file to
/// `config.toml.kronn-backup` so the user can recover their original.
///
/// Extracted from `sync_codex_global_config` so the data-preservation logic
/// is unit-testable in isolation.
pub fn load_codex_config_for_merge(codex_config: &Path) -> CodexLoadOutcome {
    if !codex_config.exists() {
        return CodexLoadOutcome::Empty;
    }
    let content = match std::fs::read_to_string(codex_config) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(
                "Cannot read Codex config {}: {} — starting fresh",
                codex_config.display(),
                e
            );
            return CodexLoadOutcome::Empty;
        }
    };
    // toml 1.x: `parse::<toml::Value>` was the 0.x idiom; the 1.x doc-
    // root is `toml::Table` which always represents a TOML document
    // (which by spec is always a table at root). Parse straight into
    // `Table` — equivalent to the old `Value::as_table().clone()` but
    // without the spurious "not a table" branch (impossible since
    // toml documents are tables by the TOML grammar).
    match content.parse::<toml::Table>() {
        Ok(t) => CodexLoadOutcome::Loaded(t),
        Err(e) => {
            let backup = rotate_backup(codex_config, BACKUP_ROTATION_SLOTS);
            tracing::error!(
                "Failed to parse Codex config {} ({}). Backed up to {} and aborting sync to preserve user data.",
                codex_config.display(),
                crate::core::redact::toml_error_summary(&content, &e),
                backup.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "<no-backup>".to_string())
            );
            CodexLoadOutcome::Aborted
        }
    }
}

/// Sidecar beside the Codex and Copilot configs, whose formats leave no room
/// for an ownership marker: the server keys Kronn wrote there last time.
const HOST_KRONN_STATE: &str = "kronn-mcp-state.json";

fn load_owned_host_keys(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|value| value.get("keys").and_then(|v| v.as_array()).cloned())
        .map(|keys| {
            keys.iter()
                .filter_map(|key| key.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn owned_host_keys_state<'a>(keys: impl Iterator<Item = &'a String>) -> Option<String> {
    let keys: BTreeSet<&String> = keys.collect();
    serde_json::to_string_pretty(&serde_json::json!({ "version": 1, "keys": keys })).ok()
}

/// The keys to drop before Kronn's entries go in: those it wrote last time and
/// its bridge. Every other entry belongs to the user and stays.
fn previously_owned_host_keys(state_path: &Path) -> BTreeSet<String> {
    let mut owned = load_owned_host_keys(state_path);
    owned.insert("kronn-internal".into());
    owned
}

/// Keep a copy of a host config the first time Kronn is about to rewrite it
/// (no ownership state yet), so a user's hand-written file can be recovered.
/// Best-effort: a failed copy is logged by `rotate_backup`, never blocks the sync.
fn backup_before_first_host_write(config_path: &Path, state_path: &Path) {
    if config_path.is_file() && !state_path.exists() {
        rotate_backup(config_path, BACKUP_ROTATION_SLOTS);
    }
}

/// Replace only the Kronn-owned keys of a `mcpServers` map: drop the keys in
/// `owned`, then insert `entries`. Never removes the file or any other key.
fn merge_owned_json_servers(
    servers: &mut serde_json::Map<String, serde_json::Value>,
    owned: &BTreeSet<String>,
    entries: &HashMap<String, McpServerEntry>,
) {
    for key in owned {
        servers.remove(key);
    }
    for (key, entry) in entries {
        match serde_json::to_value(entry) {
            Ok(value) => {
                servers.insert(key.clone(), value);
            }
            Err(e) => tracing::warn!("Failed to serialize MCP entry '{}': {}", key, e),
        }
    }
}

/// HostMcpSync impl for OpenAI Codex CLI. TOML format, stdio-only,
/// merges with the existing `[model_providers]` / `[profiles]` etc.
/// `~/.codex/config.toml` (single global file — no per-project support).
pub struct CodexSync;

impl HostMcpSync for CodexSync {
    fn label(&self) -> &'static str {
        "Codex"
    }

    fn prepare(&self, conn: &rusqlite::Connection, secret: &str) -> Option<HostSyncPlan> {
        use crate::db;

        let all_configs = match db::mcps::list_configs(conn) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Failed to list configs for Codex sync: {}", e);
                return None;
            }
        };
        let servers = match db::mcps::list_servers(conn) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("Failed to list servers for Codex sync: {}", e);
                return None;
            }
        };
        let server_map: HashMap<String, &crate::models::McpServer> =
            servers.iter().map(|s| (s.id.clone(), s)).collect();
        // KT-2355: a launch no human approved reaches no CLI file.
        let all_configs = approved_launches(conn, all_configs, &server_map, secret)
            .map_err(|e| tracing::warn!("Codex sync: launch approvals unreadable: {e}"))
            .ok()?;

        // Build MCP entries (Codex only supports stdio transport)
        let left_out = host_clashing_labels(&all_configs, &server_map);
        if !left_out.is_empty() {
            tracing::warn!(
                "Plugins sharing a name left out of {}: {left_out:?}",
                self.label()
            );
        }
        let mut kept: BTreeSet<String> = BTreeSet::new();
        let mut entries: Vec<(String, CodexMcpEntry)> = Vec::new();
        for config in &all_configs {
            if !should_host_sync(config) || left_out.contains(&config.label) {
                continue;
            }
            let server = match server_map.get(&config.server_id) {
                Some(s) => s,
                None => continue,
            };
            let (command, args) = match &server.transport {
                McpTransport::Stdio { command, args } => {
                    let final_args = config.args_override.clone().unwrap_or_else(|| args.clone());
                    (command.clone(), final_args)
                }
                _ => {
                    tracing::debug!(
                        "Skipping non-stdio MCP '{}' for Codex (unsupported)",
                        server.name
                    );
                    continue;
                }
            };
            // Parity with the .mcp.json writer: a dead entry fails Codex's
            // startup with "No such file or directory" on every spawn.
            // Host-aware: this file is read by the HOST CLI, not the backend.
            if !host_mcp_command_available(&command) {
                // Named, never its command (KT-2343).
                tracing::warn!(
                    "MCP '{}' skipped for Codex: its command is not installed on this host — install it (e.g. `brew install uv` for uvx) then resync",
                    config.label
                );
                continue;
            }
            // Unreadable: its entry stays as it is, the rest is written (KT-2333).
            let Ok(env) = decrypt_env_strict(config, secret) else {
                kept.insert(slugify_label(&config.label));
                continue;
            };
            if withheld_from_host_config(config, &env, "Codex") {
                continue;
            }
            // Codex requires names matching ^[a-zA-Z0-9_-]+$ — slugify
            let raw_key = config.label.clone();
            let key = slugify_label(&raw_key);
            // npx/uvx MCPs need longer timeout for initial package download (cold start)
            let timeout = if command == "npx" || command == "uvx" {
                60
            } else {
                30
            };
            let entry = CodexMcpEntry {
                command,
                args,
                env,
                env_vars: Vec::new(),
                enabled: true,
                startup_timeout_sec: timeout,
                default_tools_approval_mode: None,
            };
            entries.push((key, entry));
        }
        let (mut mcp_entries, clashes) = unique_entries(entries);
        if !clashes.is_empty() {
            tracing::warn!("Plugins sharing a name left out of Codex's config: {clashes:?}");
        }

        // Inject the kronn-internal introspection bridge into Codex's
        // global config so every Codex spawn sees the disc_meta /
        // disc_get_message / disc_summarize tools. Codex 0.121 only
        // reads `~/.codex/config.toml` (not project-local .mcp.json),
        // so the global path is the only way to wire it up. When the
        // env var KRONN_DISCUSSION_ID isn't set (Codex run outside
        // Kronn), the bridge returns a structured MCP error per call
        // — graceful, no crash. The label is already a valid Codex
        // identifier (^[a-zA-Z0-9_-]+$) so no slugification needed.
        inject_kronn_internal_codex(&mut mcp_entries);

        // Read existing config.toml and preserve non-MCP settings.
        let codex_dir = resolve_home_subpath(".codex");
        let codex_config = codex_dir.join("config.toml");

        // Drift detection: if both KRONN_HOST_HOME/.codex and the local user's
        // ~/.codex exist *and* point at different filesystems, the user is likely
        // alternating between Kronn (Docker / WSL) and a host-native Codex install.
        detect_codex_config_drift(&codex_dir);

        // Mtime snapshot BEFORE the read so atomic_write_checked can detect
        // a concurrent writer and abort — see TD-host-sync-flock.
        let pre_mtime = read_target_mtime(&codex_config);

        let mut doc: toml::value::Table = match load_codex_config_for_merge(&codex_config) {
            CodexLoadOutcome::Loaded(t) => t,
            CodexLoadOutcome::Empty => toml::value::Table::new(),
            CodexLoadOutcome::Aborted => return None,
        };

        let state_path = codex_dir.join(HOST_KRONN_STATE);
        if mcp_entries.is_empty() && !codex_config.exists() && !state_path.exists() {
            return None;
        }
        let mut servers = match doc.remove("mcp_servers") {
            None => toml::value::Table::new(),
            Some(toml::Value::Table(table)) => table,
            Some(_) => {
                tracing::error!(
                    "Codex config {}: mcp_servers is not a table — aborting sync to preserve it",
                    codex_config.display()
                );
                return None;
            }
        };
        let previous = previously_owned_host_keys(&state_path);
        let still_owned: Vec<String> = previous
            .iter()
            .filter(|key| kept.contains(*key) && servers.contains_key(*key))
            .cloned()
            .collect();
        for key in previous.iter().filter(|key| !kept.contains(*key)) {
            servers.remove(key);
        }
        for (key, entry) in &mcp_entries {
            match toml::Value::try_from(entry) {
                Ok(v) => {
                    servers.insert(key.clone(), v);
                }
                Err(e) => {
                    tracing::warn!("Failed to serialize Codex MCP entry '{}': {}", key, e)
                }
            }
        }
        if !servers.is_empty() {
            doc.insert("mcp_servers".into(), toml::Value::Table(servers));
        }

        let summary = format!(
            "Synced Codex global config ({} Kronn MCP servers)",
            mcp_entries.len()
        );
        let content = match toml::to_string_pretty(&doc) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Failed to serialize Codex config: {}", e);
                return None;
            }
        };
        backup_before_first_host_write(&codex_config, &state_path);
        Some(HostSyncPlan {
            path: codex_config,
            content,
            summary,
            pre_mtime,
            followup_write: Some((
                state_path.clone(),
                owned_host_keys_state(mcp_entries.keys().chain(&still_owned))?,
                read_target_mtime(&state_path),
            )),
        })
    }
}

/// HostMcpSync impl for Copilot CLI (`~/.copilot/mcp-config.json`).
/// Top-level JSON, stdio-only; the user's own servers stay.
pub struct CopilotSync;

impl HostMcpSync for CopilotSync {
    fn label(&self) -> &'static str {
        "Copilot"
    }

    fn prepare(&self, conn: &rusqlite::Connection, secret: &str) -> Option<HostSyncPlan> {
        use crate::db;

        let all_configs = match db::mcps::list_configs(conn) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Failed to list configs for Copilot sync: {}", e);
                return None;
            }
        };
        let servers = match db::mcps::list_servers(conn) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("Failed to list servers for Copilot sync: {}", e);
                return None;
            }
        };
        let server_map: HashMap<String, &crate::models::McpServer> =
            servers.iter().map(|s| (s.id.clone(), s)).collect();
        // KT-2355: a launch no human approved reaches no CLI file.
        let all_configs = approved_launches(conn, all_configs, &server_map, secret)
            .map_err(|e| tracing::warn!("Copilot sync: launch approvals unreadable: {e}"))
            .ok()?;

        // Build mcpServers entries (stdio only — Copilot CLI doesn't support SSE)
        let left_out = host_clashing_labels(&all_configs, &server_map);
        if !left_out.is_empty() {
            tracing::warn!(
                "Plugins sharing a name left out of {}: {left_out:?}",
                self.label()
            );
        }
        let mut kept: BTreeSet<String> = BTreeSet::new();
        let mut entries: Vec<(String, McpServerEntry)> = Vec::new();
        for config in &all_configs {
            // Phase-3 host_sync filter (same as Codex above).
            if !should_host_sync(config) || left_out.contains(&config.label) {
                continue;
            }
            let server = match server_map.get(&config.server_id) {
                Some(s) => s,
                None => continue,
            };

            let (command, args) = match &server.transport {
                McpTransport::Stdio { command, args } => {
                    let final_args = config.args_override.clone().unwrap_or_else(|| args.clone());
                    (command.clone(), final_args)
                }
                _ => {
                    tracing::debug!(
                        "Skipping non-stdio MCP '{}' for Copilot (unsupported)",
                        server.name
                    );
                    continue;
                }
            };

            // Same host-aware availability parity as the Codex writer above.
            if !host_mcp_command_available(&command) {
                tracing::warn!(
                    "MCP '{}' skipped for Copilot: its command is not installed on this host — install it then resync",
                    config.label
                );
                continue;
            }
            // Unreadable: its entry stays as it is, the rest is written (KT-2333).
            let Ok(env) = decrypt_env_strict(config, secret) else {
                kept.insert(config.label.clone());
                continue;
            };
            if withheld_from_host_config(config, &env, "Copilot") {
                continue;
            }

            let entry = McpServerEntry {
                command: Some(command),
                args: Some(args),
                url: None,
                env,
            };
            entries.push((config.label.clone(), entry));
        }
        let (mcp_servers, clashes) = unique_entries(entries);
        if !clashes.is_empty() {
            tracing::warn!("Plugins sharing a name left out of Copilot's config: {clashes:?}");
        }

        // Inject the kronn-internal introspection bridge into Copilot's
        // global config (same rationale as the Codex global injection):
        // Copilot CLI reads `~/.copilot/mcp-config.json`, never project-
        // local. The bridge returns a structured MCP error when run
        // outside Kronn (no KRONN_DISCUSSION_ID), so global injection
        // is safe.
        let mut copilot_file = McpJsonFile { mcp_servers };
        inject_kronn_internal(&mut copilot_file);
        let mcp_servers = copilot_file.mcp_servers;

        let copilot_dir = resolve_home_subpath(".copilot");
        let config_path = copilot_dir.join("mcp-config.json");
        let state_path = copilot_dir.join(HOST_KRONN_STATE);
        if mcp_servers.is_empty() && !config_path.exists() && !state_path.exists() {
            return None;
        }

        // Mtime snapshot for the concurrent-writer guard (TD-host-sync-flock).
        let pre_mtime = read_target_mtime(&config_path);
        let mut existing = match load_json_config_for_merge(&config_path) {
            JsonLoadOutcome::Loaded(v) => v,
            JsonLoadOutcome::Empty => serde_json::json!({}),
            JsonLoadOutcome::Aborted => return None,
        };
        let Some(root) = existing.as_object_mut() else {
            tracing::error!(
                "Copilot config at {} is not a JSON object — aborting sync",
                config_path.display()
            );
            return None;
        };
        let servers = root
            .entry("mcpServers")
            .or_insert_with(|| serde_json::json!({}));
        let Some(servers) = servers.as_object_mut() else {
            tracing::error!(
                "Copilot config {}: mcpServers is not an object — aborting sync to preserve it",
                config_path.display()
            );
            return None;
        };
        let mut previous = previously_owned_host_keys(&state_path);
        let still_owned: Vec<String> = previous
            .iter()
            .filter(|key| kept.contains(*key) && servers.contains_key(*key))
            .cloned()
            .collect();
        previous.retain(|key| !kept.contains(key));
        merge_owned_json_servers(servers, &previous, &mcp_servers);

        let summary = format!(
            "Synced Copilot global config ({} Kronn MCP servers)",
            mcp_servers.len()
        );
        let content = match serde_json::to_string_pretty(&existing) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Failed to serialize Copilot MCP config: {}", e);
                return None;
            }
        };
        backup_before_first_host_write(&config_path, &state_path);
        Some(HostSyncPlan {
            path: config_path,
            content,
            summary,
            pre_mtime,
            followup_write: Some((
                state_path.clone(),
                owned_host_keys_state(mcp_servers.keys().chain(&still_owned))?,
                read_target_mtime(&state_path),
            )),
        })
    }
}

/// Sync .mcp.json for all projects that are affected by a config change.
/// Pass the config to determine which projects need updating.
///
/// Workflow-run gate (TD-20260427-host-sync-workflow-race) : if any run
/// is currently `Running` / `Pending`, we back off the host-config writes
/// rather than risk an agent already mid-spawn reading an inconsistent
/// `~/.claude.json` / `~/.gemini/settings.json`. The DB save still went
/// through (the caller already wrote it); the operator's next save (or
/// next sync trigger after the run completes) catches up the host side.
///
/// Test coverage: `db::workflows::has_running_run` is unit-tested (4
/// status combinations). The gate itself is a single conditional —
/// integration testing it would require standing up an `AppState`
/// plus a tempdir HOME and a `workflow_runs` row, roughly 30 lines for
/// one branch of behaviour. Skipped intentionally; code review owns the
/// wiring.
pub fn sync_affected_projects(conn: &rusqlite::Connection, project_ids: &[String], secret: &str) {
    if let Ok(true) = crate::db::workflows::has_running_run(conn) {
        tracing::warn!(
            "MCP host sync deferred: a workflow run is currently active. \
             DB state is up-to-date; host configs will be re-synced on the \
             next change or after the run finishes (re-save to force)."
        );
        return;
    }
    // Sync per-project configs (Claude Code .mcp.json + Vibe .vibe/config.toml)
    // with a durable, display-safe receipt for every requested project. A
    // discovered project outside the Docker rw perimeter is intentionally
    // skipped and explicitly reported instead of failing as a silent write.
    for pid in project_ids {
        sync_project_with_report(conn, pid, secret);
    }
    // One-shot host-binary check across all syncing configs. Surfaces
    // "uvx not in PATH" / "glab missing" issues at sync time instead
    // of "Failed to connect" at MCP-spawn time. See TD-20260429
    // recommendation 5 + `kronn doctor` for the user-facing version.
    warn_missing_host_binaries(conn);

    if let Some(scope) = HostSyncScope::current() {
        sync_global_cli_configs(&scope, conn, secret);
    }
}

fn sync_global_cli_configs(scope: &HostSyncScope, conn: &rusqlite::Connection, secret: &str) {
    // Sync global host-CLI configs (once, not per-project). Each function
    // filters by `host_sync ∈ {GlobalOnly, MirrorAll}` and merges with
    // existing entries to preserve user-managed (non-Kronn) MCPs.
    // Iterate through every registered HostMcpSync impl. Adding a 5th
    // CLI = one more entry in this slice; everything else (mtime guard,
    // workflow-run gate above, log shape) flows through `run_host_sync`.
    match current_host_sync_gate() {
        HostSyncGate::Enabled => {}
        HostSyncGate::SwitchedOff => {
            tracing::info!(
                "MCP host sync disabled by KRONN_HOST_MCP_SYNC; host CLI configs left untouched"
            );
            return;
        }
        HostSyncGate::IsolatedDataDir => {
            tracing::info!(
                "MCP host sync skipped: KRONN_DATA_DIR is not the default data directory, so the \
                 CLI configs in the home directory are left untouched (set KRONN_HOST_HOME to \
                 redirect them, or KRONN_HOST_MCP_SYNC=1 to write them anyway)"
            );
            return;
        }
    }
    let registry: &[&dyn HostMcpSync] = &[&CodexSync, &CopilotSync, &ClaudeSync, &GeminiSync];
    for sync in registry {
        run_host_sync(scope, *sync, conn, secret);
    }
}

/// Whether this instance writes the host CLIs' global MCP configs.
#[derive(Debug, PartialEq, Eq)]
enum HostSyncGate {
    Enabled,
    SwitchedOff,
    IsolatedDataDir,
}

/// The inputs of [`host_sync_gate`], read from the environment by
/// [`current_host_sync_gate`].
struct HostSyncEnv<'a> {
    switch: Option<&'a str>,
    data_dir: Option<&'a Path>,
    default_data_dir: Option<&'a Path>,
    host_home_set: bool,
    in_docker: bool,
}

/// A test or bench instance runs on its own `KRONN_DATA_DIR`; it must not
/// repoint the operator's CLIs at its bridge. The container (which sets
/// `KRONN_DATA_DIR` itself) and an explicit `KRONN_HOST_HOME` still sync.
fn host_sync_gate(env: &HostSyncEnv<'_>) -> HostSyncGate {
    match env.switch.map(|value| value.trim().to_ascii_lowercase()) {
        Some(value) if value == "0" || value == "false" => return HostSyncGate::SwitchedOff,
        Some(value) if value == "1" || value == "true" => return HostSyncGate::Enabled,
        _ => {}
    }
    let Some(data_dir) = env.data_dir else {
        return HostSyncGate::Enabled;
    };
    if env.in_docker || env.host_home_set {
        return HostSyncGate::Enabled;
    }
    let same_dir = |a: &Path, b: &Path| {
        a == b
            || matches!(
                (a.canonicalize(), b.canonicalize()),
                (Ok(a), Ok(b)) if a == b
            )
    };
    match env.default_data_dir {
        Some(default) if same_dir(data_dir, default) => HostSyncGate::Enabled,
        _ => HostSyncGate::IsolatedDataDir,
    }
}

fn current_host_sync_gate() -> HostSyncGate {
    host_sync_gate_from_env(|_| true)
}

/// Refusal shown when an isolated instance is asked to write an API key into
/// a home-directory CLI file.
pub const HOME_CREDENTIAL_WRITE_REFUSED: &str =
    "This Kronn instance runs on an isolated KRONN_DATA_DIR, so it does not write API keys \
     into the CLI files of the home directory. Set KRONN_HOST_HOME to the home to write into, \
     or KRONN_HOST_MCP_SYNC=1 to write into this home anyway.";

/// Same rule as the MCP host sync, but `KRONN_HOST_MCP_SYNC=0` switches off
/// MCP entries only: it must neither stop the default instance from syncing
/// keys nor let an isolated one skip the isolation check.
pub fn home_credential_write_refusal() -> Option<&'static str> {
    let opt_in = |value: &str| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true");
    match host_sync_gate_from_env(opt_in) {
        HostSyncGate::Enabled => None,
        HostSyncGate::SwitchedOff | HostSyncGate::IsolatedDataDir => {
            Some(HOME_CREDENTIAL_WRITE_REFUSED)
        }
    }
}

fn host_sync_gate_from_env(keep_switch: fn(&str) -> bool) -> HostSyncGate {
    let non_empty = |name: &str| {
        crate::core::child_env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let switch = crate::core::child_env::var("KRONN_HOST_MCP_SYNC")
        .ok()
        .filter(|value| keep_switch(value));
    let data_dir = non_empty("KRONN_DATA_DIR");
    let default_data_dir = crate::core::config::default_config_dir();
    host_sync_gate(&HostSyncEnv {
        switch: switch.as_deref(),
        data_dir: data_dir.as_deref(),
        default_data_dir: default_data_dir.as_deref(),
        host_home_set: non_empty("KRONN_HOST_HOME").is_some(),
        in_docker: crate::core::env::is_docker(),
    })
}

pub fn sync_project_with_report(conn: &rusqlite::Connection, project_id: &str, secret: &str) {
    use crate::models::ProjectWriteAccessStatus;

    let project = match crate::db::projects::get_project(conn, project_id) {
        Ok(Some(project)) => project,
        Ok(None) => {
            tracing::warn!(
                "MCP sync project {}: failed — project not found",
                project_id
            );
            return;
        }
        Err(error) => {
            tracing::warn!("MCP sync project {}: failed — {}", project_id, error);
            return;
        }
    };
    let access = crate::core::scanner::diagnose_project_write_access(&project.path);
    if matches!(access.status, ProjectWriteAccessStatus::ReadOnly) {
        let detail = "Outside Kronn's read-write repository perimeter";
        let _ =
            crate::db::projects::save_mcp_sync_report(conn, project_id, "read_only", Some(detail));
        tracing::warn!(
            "MCP sync {} ({}): skipped: read-only — add the directory to KRONN_EXTRA_REPOS and restart Kronn",
            project.name,
            project.path
        );
        return;
    }

    let before = project_mcp_fingerprint(&project.path);
    let incomplete = project_incomplete_configs(conn, project_id, secret);
    match sync_project_mcps_to_disk(conn, project_id, secret) {
        Ok(clashes) => {
            let after = project_mcp_fingerprint(&project.path);
            let (status, detail) = if !clashes.is_empty() {
                let names: Vec<String> = clashes.into_iter().collect();
                (
                    "name_clash",
                    Some(format!(
                        "Two plugins share each of these names, so neither was written: {}",
                        names.join(", ")
                    )),
                )
            } else if !incomplete.is_empty() {
                (
                    "missing_secrets",
                    Some(format!(
                        "Incomplete plugin credentials: {}",
                        incomplete.join(", ")
                    )),
                )
            } else if internal_bridge_missing() {
                ("missing_bridge", Some(MISSING_BRIDGE_HINT.into()))
            } else if before == after {
                (
                    "unchanged",
                    Some("Project MCP files were already current".into()),
                )
            } else {
                ("written", Some("Project MCP files updated".into()))
            };
            let _ = crate::db::projects::save_mcp_sync_report(
                conn,
                project_id,
                status,
                detail.as_deref(),
            );
            tracing::info!(
                "MCP sync {} ({}): {}{}",
                project.name,
                project.path,
                status,
                detail
                    .as_deref()
                    .map(|value| format!(" — {value}"))
                    .unwrap_or_default()
            );
        }
        Err(error) => {
            let status = if error.to_ascii_lowercase().contains("permission denied")
                || error.to_ascii_lowercase().contains("read-only file system")
            {
                "read_only"
            } else {
                "failed"
            };
            let detail = display_safe_sync_error(&error);
            let _ =
                crate::db::projects::save_mcp_sync_report(conn, project_id, status, Some(&detail));
            tracing::warn!(
                "MCP sync {} ({}): {} — {}",
                project.name,
                project.path,
                status,
                detail
            );
        }
    }
}

fn project_incomplete_configs(
    conn: &rusqlite::Connection,
    project_id: &str,
    secret: &str,
) -> Vec<String> {
    let configs = match crate::db::mcps::configs_for_project(conn, project_id) {
        Ok(configs) => configs,
        Err(_) => return Vec::new(),
    };
    let servers = match crate::db::mcps::list_servers(conn) {
        Ok(servers) => servers,
        Err(_) => return Vec::new(),
    };
    let server_map: HashMap<String, &crate::models::McpServer> = servers
        .iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    find_incomplete_configs(&configs, &server_map, secret)
        .into_iter()
        .map(|item| {
            if item.missing_keys.is_empty() {
                format!("{} (credentials unreadable)", item.label)
            } else {
                format!("{} ({})", item.label, item.missing_keys.join(", "))
            }
        })
        .collect()
}

fn project_mcp_fingerprint(project_path: &str) -> Vec<(String, Option<Vec<u8>>)> {
    let root = crate::core::scanner::resolve_host_path(project_path);
    [
        ".mcp.json",
        ".kiro/settings/mcp.json",
        ".gemini/settings.json",
        ".ai/mcp/mcp.json",
        ".vibe/config.toml",
        ".kronn/mcp-ownership.json",
    ]
    .into_iter()
    .map(|relative| {
        (
            relative.to_string(),
            std::fs::read(root.join(relative)).ok(),
        )
    })
    .collect()
}

fn display_safe_sync_error(error: &str) -> String {
    // Project sync errors should already contain paths/causes rather than
    // credentials. Still cap the persisted/UI value so a dependency cannot
    // accidentally turn an arbitrarily large diagnostic into project data.
    error.chars().take(500).collect()
}

/// Drops every event and claims no level. Registered once: no interest
/// rebuild per lookup, and a callsite first reached inside it keeps logging
/// outside it (inside `Dispatch::none()` it would be cached as never).
static UNLOGGED: std::sync::LazyLock<tracing::Dispatch> = std::sync::LazyLock::new(|| {
    use tracing_subscriber::layer::SubscriberExt;
    tracing::Dispatch::new(
        tracing_subscriber::registry().with(tracing_subscriber::filter::LevelFilter::OFF),
    )
});

/// Walk the host_sync-enabled configs and, for each Stdio command, check
/// whether the binary is reachable on the host's PATH. Logs one warn per
/// missing binary (deduped) so the operator sees "uvx not in host PATH"
/// at config-save time instead of "Failed to connect" at agent-spawn
/// time. Best-effort: a missing `find_binary` lookup is non-fatal.
///
/// Tracked under TD-20260429-uv-cache-uid-mismatch (item 5 of suggested
/// directions). See also `kronn doctor` for the operator-side check.
fn warn_missing_host_binaries(conn: &rusqlite::Connection) {
    use crate::db;

    let configs = match db::mcps::list_configs(conn) {
        Ok(c) => c,
        Err(_) => return,
    };
    let servers = match db::mcps::list_servers(conn) {
        Ok(s) => s,
        Err(_) => return,
    };
    let server_map: HashMap<String, &crate::models::McpServer> =
        servers.iter().map(|s| (s.id.clone(), s)).collect();

    // Each command once, logged by the first plugin that launches it: a
    // command can hold a secret, and the debug log is a reader (KT-2343).
    let mut commands_seen: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for config in &configs {
        if !should_host_sync(config) {
            continue;
        }
        let server = match server_map.get(&config.server_id) {
            Some(s) => *s,
            None => continue,
        };
        let cmd = match &server.transport {
            McpTransport::Stdio { command, .. } => command.clone(),
            _ => continue, // SSE / Streamable / ApiOnly don't fork a host binary
        };
        // Skip absolute paths — operator owns the path, we trust it.
        if cmd.starts_with('/') || cmd.starts_with('.') {
            continue;
        }
        commands_seen
            .entry(cmd)
            .or_insert_with(|| config.label.clone());
    }

    for (cmd, label) in commands_seen {
        // A command shown masked holds a secret, and a lookup may pass it to
        // another process (`wsl.exe` on Windows): it is not looked up, nor is
        // any when the check is not linked in (KT-2343).
        match crate::core::uplink::linked::<crate::core::uplink::MaskedCommand>()
            .map(|masked| (masked.0)(&cmd))
        {
            None => {
                tracing::warn!(
                    target: "kronn::host_sync",
                    "MCP host-sync writer: Kronn could not tell whether the command of '{}' \
                     holds a secret, so it did not look it up to check that the host CLI can \
                     find it. Run `kronn doctor` for a complete check.",
                    label
                );
                continue;
            }
            Some(true) => {
                tracing::warn!(
                    target: "kronn::host_sync",
                    "MCP host-sync writer: the command of '{}' is shown masked, so Kronn did not \
                     check that the host CLI can find it. Run `kronn doctor` for a complete check.",
                    label
                );
                continue;
            }
            Some(false) => {}
        }
        // The lookup logs the name it is given, so it runs unlogged: only
        // the plugin is named (KT-2343).
        let found =
            tracing::dispatcher::with_default(&UNLOGGED, || crate::agents::find_binary(&cmd));
        if found.is_none() {
            tracing::warn!(
                target: "kronn::host_sync",
                "MCP host-sync writer: the command of '{}' is not found on host PATH \
                 (binary missing in /host-bin/{{global,local,npm}}). \
                 The Kronn-managed entry will be written, but the host CLI \
                 will fail to launch this MCP until its command is installed. \
                 Run `kronn doctor` for a complete check.",
                label
            );
        }
    }
}

// ─── Phase-3 host-sync helpers ───────────────────────────────────────────────

/// Whether a config opts in to outbound host sync. Anything other than
/// `None` means Kronn should write it to the relevant CLI config file.
/// Under Docker the host CLIs' global configs are mounted read-write from the
/// user's home and read by every agent in the container, whatever its
/// project: an MCP that carries secrets stays out of them (KT-965), like the
/// project files of CLIs that cannot resolve references (KT-964).
fn withheld_from_host_config(
    config: &crate::models::McpConfig,
    env: &HashMap<String, String>,
    cli: &str,
) -> bool {
    if !crate::core::mcp_secret_refs::enabled() || env.is_empty() {
        return false;
    }
    tracing::warn!(
        "MCP '{}' carries secrets: left out of {cli}'s global config under Docker",
        config.label
    );
    true
}

pub fn should_host_sync(config: &crate::models::McpConfig) -> bool {
    crate::core::plugin_launch::host_synced(&config.host_sync)
}

/// Best-effort `chmod 0600` on Unix. Silent no-op on Windows.
/// Claude/Gemini home files contain user secrets — match their default
/// permissions so a successful sync doesn't downgrade security.
fn ensure_user_only_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
            tracing::debug!("chmod 0600 failed on {}: {} (ignored)", path.display(), e);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path; // silence unused-var warning
    }
}

/// Resolve a path under the home that holds the agent's own folder.
fn resolve_home_subpath(subpath: &str) -> PathBuf {
    let folder = subpath.split('/').next().unwrap_or(subpath);
    crate::core::env::agent_home(folder).map_or_else(
        || {
            tracing::warn!("Cannot determine home directory — using /tmp/{}", subpath);
            PathBuf::from("/tmp").join(subpath)
        },
        |home| home.join(subpath),
    )
}

/// Build a JSON entry for a config + decrypted env, with the `_kronn`
/// marker. Returns `None` when the transport is `ApiOnly` (skipped).
fn build_kronn_managed_json_entry(
    config: &crate::models::McpConfig,
    server: &crate::models::McpServer,
    secret: &str,
    use_http_url_for_streamable: bool,
    include_ownership_marker: bool,
) -> Result<Option<serde_json::Value>, String> {
    use crate::models::McpTransport;
    // Err = decrypt failure with expected keys: the caller keeps that entry
    // as it is (see decrypt_env_strict).
    let env = decrypt_env_strict(config, secret)?;
    let cli = if use_http_url_for_streamable {
        "Gemini"
    } else {
        "Claude Code"
    };
    if withheld_from_host_config(config, &env, cli) {
        return Ok(None);
    }

    let mut obj = serde_json::Map::new();
    match &server.transport {
        McpTransport::Stdio { command, args } => {
            let final_args = config.args_override.clone().unwrap_or_else(|| args.clone());
            obj.insert("command".into(), serde_json::Value::String(command.clone()));
            obj.insert(
                "args".into(),
                serde_json::Value::Array(
                    final_args
                        .into_iter()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            );
            if !env.is_empty() {
                let env_obj: serde_json::Map<String, serde_json::Value> = env
                    .into_iter()
                    .map(|(k, v)| (k, serde_json::Value::String(v)))
                    .collect();
                obj.insert("env".into(), serde_json::Value::Object(env_obj));
            }
        }
        McpTransport::Sse { url } => {
            obj.insert("type".into(), serde_json::Value::String("sse".into()));
            obj.insert("url".into(), serde_json::Value::String(url.clone()));
        }
        McpTransport::Streamable { url } => {
            // Gemini prefers `httpUrl`; Claude uses `type: "http" + url`.
            // Caller picks the convention via use_http_url_for_streamable.
            if use_http_url_for_streamable {
                obj.insert("httpUrl".into(), serde_json::Value::String(url.clone()));
            } else {
                obj.insert("type".into(), serde_json::Value::String("http".into()));
                obj.insert("url".into(), serde_json::Value::String(url.clone()));
            }
        }
        McpTransport::ApiOnly => return Ok(None),
    }

    if include_ownership_marker {
        let mut marker = serde_json::Map::new();
        marker.insert("managed".into(), serde_json::Value::Bool(true));
        marker.insert(
            "config_id".into(),
            serde_json::Value::String(config.id.clone()),
        );
        obj.insert("_kronn".into(), serde_json::Value::Object(marker));
    }

    Ok(Some(serde_json::Value::Object(obj)))
}

/// Outcome of attempting to load+merge a JSON host config (Claude/Gemini/Copilot).
/// Mirrors `CodexLoadOutcome` for the TOML-based Codex flow.
#[derive(Debug)]
enum JsonLoadOutcome {
    Loaded(serde_json::Value),
    Empty,
    Aborted,
}

/// Read a JSON host config file. Backs up corrupt files (rotation N=5)
/// before returning `Aborted` so we never overwrite user data we couldn't parse.
fn load_json_config_for_merge(path: &Path) -> JsonLoadOutcome {
    if !path.exists() {
        return JsonLoadOutcome::Empty;
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("Cannot read {}: {} — starting fresh", path.display(), e);
            return JsonLoadOutcome::Empty;
        }
    };
    if raw.trim().is_empty() {
        return JsonLoadOutcome::Empty;
    }
    match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(v) => JsonLoadOutcome::Loaded(v),
        Err(e) => {
            let backup = rotate_backup(path, BACKUP_ROTATION_SLOTS);
            tracing::error!(
                "Failed to parse {} ({}). Backed up to {} and aborting sync to preserve user data.",
                path.display(),
                e,
                backup
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "<no-backup>".to_string())
            );
            JsonLoadOutcome::Aborted
        }
    }
}

/// Number of `.kronn-backup.N` slots kept for each host config file.
/// Rotation: `.1` is the most recent, `.5` the oldest. On a fresh corruption,
/// `.5` is dropped, `.1..=.4` shift up by one, and the corrupt file lands at
/// `.1`. Five slots match common log-rotation defaults; bumping it requires
/// no migration (extra files are simply not written until the limit is hit).
const BACKUP_ROTATION_SLOTS: usize = 5;

/// Rotate the `.kronn-backup.N` files for `path` and copy the current file
/// to slot `.1` (the most recent). Returns the path of the new backup, or
/// `None` if the copy failed (we still return `None` rather than panic — the
/// caller has already decided to abort the sync, the backup is best-effort).
///
/// **Why rotation matters** — before 0.6.0 we kept a single `.kronn-backup`
/// slot which got overwritten on every parse failure. Two consecutive
/// corruptions = first backup lost. Rotation gives the user a recovery
/// window of N corruption events instead of one. See
/// `TD-20260427-host-sync-backup-rotation` (now resolved).
pub(crate) fn rotate_backup(path: &Path, max_n: usize) -> Option<PathBuf> {
    if max_n == 0 {
        return None;
    }
    // Build the suffix carrying the original extension so the backups are
    // self-documenting (e.g. `.claude.json.kronn-backup.1`, not
    // `.claude.kronn-backup.1`).
    let ext_with_suffix = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!("{}.kronn-backup", s))
        .unwrap_or_else(|| "kronn-backup".to_string());
    let backup_n = |n: usize| path.with_extension(format!("{}.{}", ext_with_suffix, n));

    // 1. Drop the oldest slot (silent if absent).
    let _ = std::fs::remove_file(backup_n(max_n));

    // 2. Shift .max_n-1 → .max_n, ..., .1 → .2 (work from oldest to newest
    //    so we never overwrite a slot we haven't moved yet).
    for n in (1..max_n).rev() {
        let from = backup_n(n);
        if from.exists() {
            let _ = std::fs::rename(&from, backup_n(n + 1));
        }
    }

    // 3. Copy the current (corrupt) file to slot `.1`.
    let dest = backup_n(1);
    match std::fs::copy(path, &dest) {
        Ok(_) => Some(dest),
        Err(e) => {
            tracing::error!(
                "Failed to back up corrupt config {} → {}: {}",
                path.display(),
                dest.display(),
                e
            );
            None
        }
    }
}

/// Merge logic shared by Claude and Gemini: replace the `mcpServers` map
/// in `existing` with a 3-way merge:
///   - `_kronn`-managed entries with config_id matching a current Kronn
///     config → REPLACED (Kronn data wins)
///   - `_kronn`-managed entries with no matching current config → REMOVED
///     (orphan cleanup — config was deleted from Kronn)
///   - entries WITHOUT `_kronn` marker → PRESERVED as-is (user-managed)
///   - new Kronn configs → ADDED
#[cfg(any(test, feature = "test-support"))]
fn merge_kronn_entries(
    existing: &mut serde_json::Value,
    kronn_entries: HashMap<String, serde_json::Value>,
    kronn_config_ids: &std::collections::HashSet<String>,
) {
    let root = match existing.as_object_mut() {
        Some(o) => o,
        None => return, // not a JSON object — caller should have guarded
    };

    // Get or create the mcpServers section
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let servers_obj = match servers.as_object_mut() {
        Some(o) => o,
        None => {
            tracing::warn!("Existing mcpServers is not an object — replacing");
            *servers = serde_json::Value::Object(serde_json::Map::new());
            servers.as_object_mut().unwrap()
        }
    };

    // Walk existing entries, keep user ones, drop orphan Kronn ones
    let to_remove: Vec<String> = servers_obj
        .iter()
        .filter_map(|(name, value)| {
            value
                .as_object()
                .and_then(|o| o.get("_kronn"))
                .and_then(|m| m.as_object())
                .and_then(|m| m.get("config_id"))
                .and_then(|v| v.as_str())
                .filter(|cid| !kronn_config_ids.contains(*cid))
                .map(|_| name.clone())
        })
        .collect();
    for name in to_remove {
        servers_obj.remove(&name);
        tracing::info!("host_sync: removed orphan Kronn entry '{}'", name);
    }

    // Replace/insert Kronn entries
    for (name, entry) in kronn_entries {
        servers_obj.insert(name, entry);
    }
}

/// HostMcpSync impl for Claude Code. Scope-aware JSON: routes Kronn
/// entries between top-level `mcpServers` (Claude `user` scope) and
/// `projects[<host-path>].mcpServers` (`local` scope) based on each
/// config's `is_global` / `project_ids`. Preserves user-managed
/// entries (no `_kronn` marker) and unrelated keys (cache, recents,
/// onboarding state).
pub struct ClaudeSync;

impl HostMcpSync for ClaudeSync {
    fn label(&self) -> &'static str {
        "Claude"
    }

    fn prepare(&self, conn: &rusqlite::Connection, secret: &str) -> Option<HostSyncPlan> {
        use crate::db;

        let path = resolve_home_subpath(".claude.json");
        // Compose mounts this one read-only: projects keep their `.mcp.json`.
        let host_home = crate::core::child_env::var("KRONN_HOST_HOME");
        if crate::core::env::is_docker() && host_home.is_ok_and(|home| !path.starts_with(home)) {
            return None;
        }

        let all_configs = match db::mcps::list_configs(conn) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Claude sync: list_configs failed: {}", e);
                return None;
            }
        };
        let servers = match db::mcps::list_servers(conn) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("Claude sync: list_servers failed: {}", e);
                return None;
            }
        };
        let server_map: HashMap<String, &crate::models::McpServer> =
            servers.iter().map(|s| (s.id.clone(), s)).collect();
        // KT-2355: a launch no human approved reaches no CLI file.
        let all_configs = approved_launches(conn, all_configs, &server_map, secret)
            .map_err(|e| tracing::warn!("Claude sync: launch approvals unreadable: {e}"))
            .ok()?;

        let projects = match db::projects::list_projects(conn) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("Claude sync: list_projects failed: {}", e);
                return None;
            }
        };
        let project_path_by_id: HashMap<String, String> = projects
            .iter()
            .map(|p| (p.id.clone(), p.path.clone()))
            .collect();

        // Bucket Kronn-managed entries by their target scope.
        let mut top_entries: Vec<(String, serde_json::Value)> = Vec::new();
        let mut project_entries: HashMap<
            String, /* abs project path */
            Vec<(String, serde_json::Value)>,
        > = HashMap::new();
        let mut all_managed_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let left_out = host_clashing_labels(&all_configs, &server_map);
        if !left_out.is_empty() {
            tracing::warn!(
                "Plugins sharing a name left out of {}: {left_out:?}",
                self.label()
            );
        }
        // Unreadable: (project path, or none for top-level, label, config id) kept as they are.
        let mut kept: Vec<(Option<String>, String, String)> = Vec::new();

        for config in &all_configs {
            if !should_host_sync(config) || left_out.contains(&config.label) {
                continue;
            }
            let server = match server_map.get(&config.server_id) {
                Some(s) => s,
                None => continue,
            };
            let goes_top_level = config.is_global || config.project_ids.is_empty();
            let entry = match build_kronn_managed_json_entry(config, server, secret, false, true) {
                Ok(Some(e)) => e,
                Ok(None) => continue, // ApiOnly, or withheld under Docker
                Err(_) if goes_top_level => {
                    kept.push((None, config.label.clone(), config.id.clone()));
                    continue;
                }
                Err(_) => {
                    kept.extend(
                        config
                            .project_ids
                            .iter()
                            .filter_map(|pid| project_path_by_id.get(pid))
                            .map(|path| {
                                (Some(path.clone()), config.label.clone(), config.id.clone())
                            }),
                    );
                    continue;
                }
            };
            all_managed_ids.insert(config.id.clone());

            if goes_top_level {
                top_entries.push((config.label.clone(), entry));
            } else {
                for path in config
                    .project_ids
                    .iter()
                    .filter_map(|pid| project_path_by_id.get(pid))
                {
                    project_entries
                        .entry(path.clone())
                        .or_default()
                        .push((config.label.clone(), entry.clone()));
                }
            }
        }
        let (mut top_level, mut clashes) = unique_entries(top_entries);
        let mut by_project: HashMap<String, HashMap<String, serde_json::Value>> = HashMap::new();
        for (path, entries) in project_entries {
            let (kept, shared) = unique_entries(entries);
            clashes.extend(shared);
            by_project.insert(path, kept);
        }
        if !clashes.is_empty() {
            tracing::warn!("Plugins sharing a name left out of ~/.claude.json: {clashes:?}");
        }

        if top_level.is_empty() && by_project.is_empty() && !path.exists() {
            return None;
        }

        // Mtime snapshot — Claude Code rewrites this file (cache, recents,
        // mcpContextUris, onboarding state) on every session. The guard
        // prevents Kronn's read-modify-write from clobbering those edits.
        let pre_mtime = read_target_mtime(&path);

        let mut existing = match load_json_config_for_merge(&path) {
            JsonLoadOutcome::Loaded(v) => v,
            JsonLoadOutcome::Empty => serde_json::Value::Object(serde_json::Map::new()),
            JsonLoadOutcome::Aborted => return None,
        };

        if !existing.is_object() {
            tracing::error!(
                "Claude config at {} is not a JSON object — aborting sync",
                path.display()
            );
            return None;
        }

        let prev_count = count_kronn_entries_recursive(&existing);
        for (project_path, label, config_id) in kept {
            let servers = match &project_path {
                None => existing.get("mcpServers"),
                Some(path) => existing
                    .get("projects")
                    .and_then(|projects| projects.get(path))
                    .and_then(|project| project.get("mcpServers")),
            };
            let Some(entry) = servers
                .and_then(|servers| servers.get(&label))
                .filter(|entry| is_kronn_managed(entry))
                .filter(|entry| entry["_kronn"]["config_id"].as_str() == Some(config_id.as_str()))
                .cloned()
            else {
                continue;
            };
            match project_path {
                None => top_level.insert(label, entry),
                Some(path) => by_project.entry(path).or_default().insert(label, entry),
            };
        }

        // Tree-wide cleanup of Kronn entries: top-level + every projects[*]
        // map. Anything Kronn-managed (marker `_kronn.managed=true`) is removed
        // before we re-insert at the correct current scope. This handles
        // scope migration (top-level ↔ per-project) for free.
        drop_all_kronn_entries(&mut existing);

        // Re-insert at the correct scope.
        if !top_level.is_empty() {
            merge_into_mcp_servers(
                &mut existing,
                top_level,
                &all_managed_ids,
                /*track_scope=*/ None,
            );
        }
        for (project_path, entries) in by_project {
            merge_into_project_mcp_servers(&mut existing, &project_path, entries, &all_managed_ids);
        }

        // Cleanup empty mcpServers maps left over from removed Kronn entries.
        prune_empty_mcp_servers(&mut existing);

        let new_count = count_kronn_entries_recursive(&existing);
        let summary = format!(
            "Synced Claude global config: {} Kronn entries (was {}) — top-level={}, per-project={} maps",
            new_count,
            prev_count,
            count_at_top_level(&existing),
            count_project_scopes(&existing)
        );
        let content = match serde_json::to_string_pretty(&existing) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("Claude sync: serialize: {}", e);
                return None;
            }
        };
        Some(HostSyncPlan {
            path,
            content,
            summary,
            pre_mtime,
            followup_write: None,
        })
    }

    fn post_write(&self, path: &Path) {
        // chmod 0600 only on successful write — keep existing file's
        // perms untouched on a concurrent-write abort.
        ensure_user_only_perms(path);
    }
}

/// Walk the entire JSON tree (top-level mcpServers + each projects[*]
/// mcpServers) and remove any entry that carries the `_kronn` marker.
fn drop_all_kronn_entries(existing: &mut serde_json::Value) {
    let root = match existing.as_object_mut() {
        Some(o) => o,
        None => return,
    };

    // Top-level mcpServers
    if let Some(map) = root.get_mut("mcpServers").and_then(|v| v.as_object_mut()) {
        let drop_keys: Vec<String> = map
            .iter()
            .filter(|(_, v)| is_kronn_managed(v))
            .map(|(k, _)| k.clone())
            .collect();
        for k in drop_keys {
            map.remove(&k);
        }
    }

    // projects[*].mcpServers
    if let Some(projects) = root.get_mut("projects").and_then(|v| v.as_object_mut()) {
        for (_path, project_obj) in projects.iter_mut() {
            if let Some(map) = project_obj
                .get_mut("mcpServers")
                .and_then(|v| v.as_object_mut())
            {
                let drop_keys: Vec<String> = map
                    .iter()
                    .filter(|(_, v)| is_kronn_managed(v))
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in drop_keys {
                    map.remove(&k);
                }
            }
        }
    }
}

/// True iff the value is a JSON object with `_kronn.managed = true`.
fn is_kronn_managed(value: &serde_json::Value) -> bool {
    value
        .as_object()
        .and_then(|o| o.get("_kronn"))
        .and_then(|m| m.as_object())
        .and_then(|m| m.get("managed"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Insert/replace Kronn-managed entries into top-level `mcpServers`.
/// `_managed_ids` is unused here because cleanup already happened
/// upstream; the parameter is kept for symmetry with the project variant.
fn merge_into_mcp_servers(
    existing: &mut serde_json::Value,
    kronn_entries: HashMap<String, serde_json::Value>,
    _managed_ids: &std::collections::HashSet<String>,
    _track_scope: Option<&str>,
) {
    let root = match existing.as_object_mut() {
        Some(o) => o,
        None => return,
    };
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let map = match servers.as_object_mut() {
        Some(m) => m,
        None => {
            *servers = serde_json::Value::Object(serde_json::Map::new());
            servers.as_object_mut().unwrap()
        }
    };
    for (k, v) in kronn_entries {
        map.insert(k, v);
    }
}

/// Insert/replace Kronn-managed entries into `projects[<project_path>].mcpServers`.
/// Creates the `projects` key + the project entry if absent.
fn merge_into_project_mcp_servers(
    existing: &mut serde_json::Value,
    project_path: &str,
    kronn_entries: HashMap<String, serde_json::Value>,
    _managed_ids: &std::collections::HashSet<String>,
) {
    let root = match existing.as_object_mut() {
        Some(o) => o,
        None => return,
    };
    let projects = root
        .entry("projects")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let projects_map = match projects.as_object_mut() {
        Some(m) => m,
        None => {
            *projects = serde_json::Value::Object(serde_json::Map::new());
            projects.as_object_mut().unwrap()
        }
    };
    let project = projects_map
        .entry(project_path.to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let project_obj = match project.as_object_mut() {
        Some(o) => o,
        None => {
            *project = serde_json::Value::Object(serde_json::Map::new());
            project.as_object_mut().unwrap()
        }
    };
    let servers = project_obj
        .entry("mcpServers".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let map = match servers.as_object_mut() {
        Some(m) => m,
        None => {
            *servers = serde_json::Value::Object(serde_json::Map::new());
            servers.as_object_mut().unwrap()
        }
    };
    for (k, v) in kronn_entries {
        map.insert(k, v);
    }
}

/// Remove `mcpServers` keys that became empty after Kronn cleanup, so the
/// file doesn't accumulate `"mcpServers": {}` clutter for projects whose
/// only entries were Kronn-managed.
fn prune_empty_mcp_servers(existing: &mut serde_json::Value) {
    let root = match existing.as_object_mut() {
        Some(o) => o,
        None => return,
    };

    // Top-level
    let top_level_empty = root
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .map(|m| m.is_empty())
        .unwrap_or(false);
    if top_level_empty {
        root.remove("mcpServers");
    }

    // projects[*]
    if let Some(projects) = root.get_mut("projects").and_then(|v| v.as_object_mut()) {
        for (_path, proj) in projects.iter_mut() {
            if let Some(proj_obj) = proj.as_object_mut() {
                let empty = proj_obj
                    .get("mcpServers")
                    .and_then(|v| v.as_object())
                    .map(|m| m.is_empty())
                    .unwrap_or(false);
                if empty {
                    proj_obj.remove("mcpServers");
                }
            }
        }
    }
}

fn count_kronn_entries_recursive(existing: &serde_json::Value) -> usize {
    let mut total = 0;
    if let Some(map) = existing.get("mcpServers").and_then(|v| v.as_object()) {
        total += map.values().filter(|v| is_kronn_managed(v)).count();
    }
    if let Some(projects) = existing.get("projects").and_then(|v| v.as_object()) {
        for (_, proj) in projects {
            if let Some(map) = proj.get("mcpServers").and_then(|v| v.as_object()) {
                total += map.values().filter(|v| is_kronn_managed(v)).count();
            }
        }
    }
    total
}

fn count_at_top_level(existing: &serde_json::Value) -> usize {
    existing
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .map(|m| m.values().filter(|v| is_kronn_managed(v)).count())
        .unwrap_or(0)
}

fn count_project_scopes(existing: &serde_json::Value) -> usize {
    existing
        .get("projects")
        .and_then(|v| v.as_object())
        .map(|projects| {
            projects
                .values()
                .filter(|p| {
                    p.get("mcpServers")
                        .and_then(|v| v.as_object())
                        .map(|m| m.values().any(is_kronn_managed))
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}

/// HostMcpSync impl for Gemini CLI (`~/.gemini/settings.json`).
/// Top-level JSON; uses `httpUrl` for Streamable HTTP transport
/// (Gemini convention — Claude calls the same field `url`).
pub struct GeminiSync;

const GEMINI_KRONN_STATE: &str = ".gemini/kronn-mcp-state.json";

fn load_gemini_ownership(path: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|value| value.get("entries").and_then(|v| v.as_object()).cloned())
        .map(|entries| {
            entries
                .into_iter()
                .filter_map(|(id, label)| label.as_str().map(|label| (id, label.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn merge_gemini_entries(
    existing: &mut serde_json::Value,
    previous_ownership: &HashMap<String, String>,
    kronn_entries: HashMap<String, serde_json::Value>,
) {
    let Some(root) = existing.as_object_mut() else {
        return;
    };
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    if !servers.is_object() {
        *servers = serde_json::json!({});
    }
    let servers = servers.as_object_mut().expect("object assigned above");
    for label in previous_ownership.values() {
        servers.remove(label);
    }
    // Migrate entries written by older Kronn versions that used an invalid
    // in-schema marker. Ownership is persisted in the sidecar from now on.
    servers.retain(|_, entry| !is_kronn_managed(entry));
    servers.extend(kronn_entries);
}

impl HostMcpSync for GeminiSync {
    fn label(&self) -> &'static str {
        "Gemini"
    }

    fn prepare(&self, conn: &rusqlite::Connection, secret: &str) -> Option<HostSyncPlan> {
        use crate::db;

        let all_configs = match db::mcps::list_configs(conn) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Gemini sync: list_configs failed: {}", e);
                return None;
            }
        };
        let servers = match db::mcps::list_servers(conn) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("Gemini sync: list_servers failed: {}", e);
                return None;
            }
        };
        let server_map: HashMap<String, &crate::models::McpServer> =
            servers.iter().map(|s| (s.id.clone(), s)).collect();
        // KT-2355: a launch no human approved reaches no CLI file.
        let all_configs = approved_launches(conn, all_configs, &server_map, secret)
            .map_err(|e| tracing::warn!("Gemini sync: launch approvals unreadable: {e}"))
            .ok()?;

        // Build Kronn-managed entries (filtered by host_sync ≠ None, ApiOnly skipped)
        let left_out = host_clashing_labels(&all_configs, &server_map);
        if !left_out.is_empty() {
            tracing::warn!(
                "Plugins sharing a name left out of {}: {left_out:?}",
                self.label()
            );
        }
        let mut kept: Vec<(String, String)> = Vec::new();
        let mut entries: Vec<(String, serde_json::Value)> = Vec::new();
        let mut owners: Vec<(String, String)> = Vec::new();
        for config in &all_configs {
            if !should_host_sync(config) || left_out.contains(&config.label) {
                continue;
            }
            let server = match server_map.get(&config.server_id) {
                Some(s) => s,
                None => continue,
            };
            // Gemini: use `httpUrl` for Streamable HTTP.
            match build_kronn_managed_json_entry(config, server, secret, true, false) {
                Ok(Some(entry)) => {
                    entries.push((config.label.clone(), entry));
                    owners.push((config.id.clone(), config.label.clone()));
                }
                Ok(None) => {} // ApiOnly, or withheld under Docker
                // Unreadable: its entry stays as it is, the rest is written (KT-2333).
                Err(_) => kept.push((config.id.clone(), config.label.clone())),
            }
        }
        let (mut kronn_entries, clashes) = unique_entries(entries);
        if !clashes.is_empty() {
            tracing::warn!("Plugins sharing a name left out of Gemini's settings: {clashes:?}");
        }
        let mut ownership: serde_json::Map<String, serde_json::Value> = owners
            .into_iter()
            .filter(|(_, label)| !clashes.contains(label))
            .map(|(id, label)| (id, serde_json::Value::String(label)))
            .collect();

        let path = resolve_home_subpath(".gemini/settings.json");
        let state_path = resolve_home_subpath(GEMINI_KRONN_STATE);

        // Empty case: if Kronn has nothing to sync AND the file doesn't exist, skip.
        // If the file exists, we still want to walk it to remove orphan Kronn entries.
        if kronn_entries.is_empty() && !path.exists() && !state_path.exists() {
            return None;
        }

        // Mtime snapshot for the concurrent-writer guard (TD-host-sync-flock).
        let pre_mtime = read_target_mtime(&path);

        // Load existing (with backup-on-parse-fail safety)
        let mut existing = match load_json_config_for_merge(&path) {
            JsonLoadOutcome::Loaded(v) => v,
            JsonLoadOutcome::Empty => serde_json::Value::Object(serde_json::Map::new()),
            JsonLoadOutcome::Aborted => return None,
        };

        if !existing.is_object() {
            tracing::error!(
                "Gemini config at {} is not a JSON object — aborting sync",
                path.display()
            );
            return None;
        }

        let previous_ownership = load_gemini_ownership(&state_path);
        let prev_kronn_count = previous_ownership.len();
        for (id, label) in kept {
            let entry = existing
                .get("mcpServers")
                .and_then(|servers| servers.get(&label))
                .filter(|_| previous_ownership.get(&id) == Some(&label))
                .cloned();
            if let Some(entry) = entry {
                kronn_entries.insert(label.clone(), entry);
                ownership.insert(id, serde_json::Value::String(label));
            }
        }
        merge_gemini_entries(&mut existing, &previous_ownership, kronn_entries);
        let new_kronn_count = ownership.len();

        let summary = format!(
            "Synced Gemini global config: {} Kronn entries (was {})",
            new_kronn_count, prev_kronn_count
        );
        let content = match serde_json::to_string_pretty(&existing) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("Gemini sync: serialize: {}", e);
                return None;
            }
        };
        Some(HostSyncPlan {
            path,
            content,
            summary,
            pre_mtime,
            followup_write: Some((
                state_path.clone(),
                serde_json::to_string_pretty(&serde_json::json!({
                    "version": 1,
                    "entries": ownership,
                }))
                .ok()?,
                read_target_mtime(&state_path),
            )),
        })
    }

    fn post_write(&self, path: &Path) {
        ensure_user_only_perms(path);
    }
}

#[cfg(any(test, feature = "test-support"))]
fn count_kronn_entries(value: &serde_json::Value) -> usize {
    value
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .map(|servers| {
            servers
                .values()
                .filter(|entry| is_kronn_managed(entry))
                .count()
        })
        .unwrap_or(0)
}

/// Sync ALL projects (used when global flag changes)
/// KT-2355 — the plugin steps of a start, and of a key back at runtime, in
/// order: the catalogue rows (each approval carried to a moved launch), the
/// hashes, the seal of the launches stored before approvals (with no
/// authenticator enrolled, of every launch with no mark), then the CLI files.
/// Without a key only the catalogue rows move, never a launch.
pub fn prepare_plugins(conn: &rusqlite::Connection, secret: Option<&str>) {
    // A fresh Docker install has no project sync receipt yet (KT-1981).
    if internal_bridge_missing() {
        tracing::warn!(target: "kronn::plugins", "{MISSING_BRIDGE_HINT}");
    }
    let registry = crate::core::registry::builtin_registry();
    let enrolled = crate::core::trust_proof::treat_as_enrolled(
        crate::core::config::config_dir().ok().as_deref(),
    );
    match crate::db::mcps::sync_registry_servers_to_db(conn, &registry, secret, enrolled) {
        Ok(n) => tracing::info!("Registry sync: refreshed {n} MCP server row(s)"),
        Err(e) => tracing::warn!("Registry sync failed: {e:#}"),
    }
    let Some(secret) = secret else {
        tracing::debug!("No encryption secret: plugin launches are sealed once a key is back");
        return;
    };
    // KT-2333: hashes stored in an older format would miss the identical-config
    // lookups of discovery and import.
    match crate::db::mcps::rehash_all_configs(conn, secret) {
        Ok(0) => {}
        Ok(n) => tracing::info!("Rehashed {n} MCP config(s)"),
        Err(e) => tracing::warn!("MCP config rehash failed: {e:#}"),
    }
    match crate::db::mcps::seal_grandfathered_launches(conn, secret, enrolled) {
        Ok(0) => {}
        Ok(n) => tracing::info!("Sealed {n} plugin launch approval(s)"),
        Err(e) => tracing::warn!("Plugin launch approvals not sealed: {e:#}"),
    }
    sync_all_projects(conn, secret);
}

/// [`prepare_plugins`] on `db`'s connection: what both binaries run before
/// the router serves, and what a restored key runs.
pub async fn prepare_plugins_in(db: &crate::db::Database, secret: Option<String>) {
    if let Err(e) = db
        .with_conn(move |conn| {
            prepare_plugins(conn, secret.as_deref());
            Ok(())
        })
        .await
    {
        tracing::warn!("Plugin startup steps failed: {e:#}");
    }
}

pub fn sync_all_projects(conn: &rusqlite::Connection, secret: &str) {
    match crate::db::projects::list_projects(conn) {
        Ok(projects) => {
            let ids: Vec<String> = projects.iter().map(|p| p.id.clone()).collect();
            // sync_affected_projects already handles Codex global sync
            sync_affected_projects(conn, &ids, secret);
        }
        Err(e) => tracing::warn!("Failed to list projects for sync: {}", e),
    }
}

// ─── local exclude (never the operator's .gitignore) ────────────────────────

pub use crate::core::worktree::ensure_local_exclude;

// ─── MCP context files ──────────────────────────────────────────────────────

/// Sub-path of the project's docs folder where per-MCP usage context lives.
/// The leading folder (`docs`/`doc`/`ai`) is resolved at call time via
/// `detect_docs_dir` — pre-fix this was hardcoded to `ai/...` which
/// silently dropped files into a non-canonical `<project>/ai/` even on
/// fresh post-0.7.1 projects whose docs live under `docs/`. Use
/// `mcp_context_dir(project_path)` to get the resolved absolute path.
const MCP_CONTEXT_SUBPATH: &str = "operations/mcp-servers";

/// Resolve the MCP context directory for a project, respecting whichever
/// docs convention (`docs/`/`doc/`/`ai/`) the project actually uses.
/// `resolved_project_path` is a host-resolved string path (the local
/// `resolve_host_path` returns String for legacy reasons).
fn mcp_context_dir(resolved_project_path: &str) -> PathBuf {
    crate::core::scanner::detect_docs_dir(Path::new(resolved_project_path))
        .join(MCP_CONTEXT_SUBPATH)
}

/// Sanitize an MCP label into a filename-safe slug.
pub fn slugify_label(label: &str) -> String {
    label
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Check if a context file content is the default template (not customized).
pub fn is_default_mcp_context(content: &str) -> bool {
    // Default template contains "<!-- Examples:" and no real custom rules
    if !content.contains("<!-- Examples:") {
        return false; // No default marker → user wrote from scratch → customized
    }
    // Check if there's any content beyond the template boilerplate
    !content.lines().any(|l| {
        let trimmed = l.trim();
        !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with('>')
            && !trimmed.starts_with("<!--")
            && !trimmed.starts_with("-->")
            && !trimmed.starts_with("**")
            && !trimmed.starts_with('-')
    })
}

/// Whether a per-MCP context file is REAL user/agent-written guidance, as
/// opposed to untouched scaffolding. Filters out (a) the scaffolding file
/// itself (`TEMPLATE.md`), (b) any file still carrying `{{...}}` placeholders,
/// and (c) the legacy `<!-- Examples: -->` boilerplate.
///
/// Since 0.13.0 agent prompts carry only a server listing, so this no longer
/// gates prompt injection — it answers "has someone actually written this?".
pub fn should_inject_mcp_context(file_name: &str, content: &str) -> bool {
    if file_name.eq_ignore_ascii_case("TEMPLATE.md") {
        return false;
    }
    if content.contains("{{") {
        return false;
    }
    !is_default_mcp_context(content)
}

/// Build the MCP block injected into a CLI agent's prompt: which servers exist,
/// how their tools are named, and where to read a server's own instructions.
///
/// It used to concatenate every `docs/operations/mcp-servers/*.md` in full —
/// 69 196 bytes on the Kronn project, 45 465 of them for `kronn-internal.md`
/// alone, on every single spawn regardless of what the discussion was about.
/// That cost no measurable latency (4.40 s against 4.44 s bare) but roughly
/// 17 000 tokens per turn, forever, for documentation most turns never opened.
///
/// Only CLI agents receive this block — the HTTP path takes another branch —
/// and CLI agents have a filesystem. So point at the file instead of pasting
/// it: the agent reads it when it decides to use that server, and pays nothing
/// otherwise. `kronn-internal` gets `tool_manual`, which already serves exactly
/// this on demand.
pub fn build_mcp_server_listing(project_path: &str) -> String {
    let mcp_json = read_mcp_json(project_path);
    let mut server_names: Vec<String> = mcp_json
        .as_ref()
        .map(|f| f.mcp_servers.keys().cloned().collect())
        .unwrap_or_default();
    server_names.sort();

    if server_names.is_empty() {
        return String::new();
    }

    let mut result = String::from("## MCP Servers available\n\n");
    result
        .push_str("You have access to external tools via MCP (Model Context Protocol) servers.\n");
    result.push_str(
        "Each server exposes tools with the naming convention `mcp__<server>__<tool>`.\n",
    );
    result.push_str("Use these tools instead of Bash workarounds when a matching tool exists.\n\n");
    result.push_str("Available servers:\n");
    for name in &server_names {
        result.push_str(&format!("- **{}** — tools: `mcp__{}__*`\n", name, name));
    }
    result.push('\n');

    if server_names.iter().any(|name| name == "kronn-internal") {
        result.push_str(
            "Call `tool_manual({tool: \"<name>\"})` for the full contract of a \
             `kronn-internal` tool, when you are about to use one.\n",
        );
    }
    // Relative path, not the folder name: a configured `packages/x/docs` must
    // not read as `docs` (KT-263).
    let root = resolve_host_path(project_path);
    let doc_dir = format!(
        "{}/{}",
        crate::core::docs_location::resolution(Path::new(&root))
            .relative(Path::new(&root))
            .unwrap_or_else(|| "docs".to_string()),
        MCP_CONTEXT_SUBPATH
    );
    result.push_str(&format!(
        "Project-specific notes for a server, when it has any, live in \
         `{doc_dir}/<server>.md` — read that file if you are going to use that \
         server, not before.\n"
    ));

    result
}

/// Substitute `{ENV_KEY}` placeholders in a template with values from the
/// config's env map. Used by:
/// - `ApiSpec.base_url` for path-style interpolation (Adobe's `.../api/{ADOBE_COMPANY_ID}/reports`)
/// - `OAuth2ExtraHeader.value_template` for headers like `x-api-key: {ADOBE_CLIENT_ID}`
///
/// Missing keys render as `<NOT_CONFIGURED>` so the agent sees the gap
/// rather than sending a half-composed URL.
fn interpolate_env_template(
    template: &str,
    env: &std::collections::HashMap<String, String>,
) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('}') {
            let key = &after[..end];
            match env.get(key) {
                Some(v) => out.push_str(v),
                None => {
                    out.push_str("<NOT_CONFIGURED:");
                    out.push_str(key);
                    out.push('>');
                }
            }
            rest = &after[end + 1..];
        } else {
            // Unclosed `{` — keep verbatim to avoid silent data loss.
            out.push('{');
            out.push_str(after);
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Build the `=== AVAILABLE APIs ===` section from active API plugins.
///
/// This is how API-only plugins (and the API side of hybrid plugins) reach
/// the agent — they aren't in `.mcp.json`, so the MCP context block above
/// can't surface them. Credentials are deliberately NEVER rendered here:
/// authenticated calls must go through the `api_call` broker, which injects
/// them server-side without exposing them to the model, argv or logs.
///
/// `plugins_with_env` is decrypted by the caller so declared non-secret
/// config can be interpolated. Auth values may be present in that map but
/// this pure renderer must never read or emit them.
pub fn build_api_context_block(plugins_with_env: &[ActiveApiPlugin]) -> String {
    build_api_context_block_with_policies(plugins_with_env, &[])
}

/// [`build_api_context_block`], with each plugin's access policy (KT-1026)
/// shown so an agent it excludes says so instead of trying.
pub fn build_api_context_block_with_policies(
    plugins_with_env: &[ActiveApiPlugin],
    policies: &[crate::models::ApiAccessPolicyEntry],
) -> String {
    use crate::models::{ApiAuthKind, ApiSpec};

    // Filter to plugins that actually have an ApiSpec — a hybrid plugin's
    // MCP side stays in .mcp.json (handled elsewhere), but its API side
    // surfaces here. Pure MCP plugins (api_spec = None) get skipped.
    let api_plugins: Vec<(
        &crate::models::McpServer,
        &std::collections::HashMap<String, String>,
        &ApiSpec,
    )> = plugins_with_env
        .iter()
        .filter_map(|(s, _config_id, env)| s.api_spec.as_ref().map(|spec| (s, env, spec)))
        .collect();

    if api_plugins.is_empty() {
        return String::new();
    }

    let mut out = String::from("## REST APIs available through Kronn\n\n");
    out.push_str("The following are configured REST APIs, NOT vendor MCP servers. Do not search for, install, or invent an Adobe/SpeedCurve/etc. MCP. Use Kronn's `api_call` tool directly — it is exposed as a native tool to HTTP agents and through `kronn-internal` to CLI agents. Kronn injects auth server-side and already knows each API's endpoints. The legacy-named `mcp_list` tool lists these API plugins. One plugin's paths come from `api_endpoints` for an HTTP agent, from `mcp_list({server_id})` for a CLI agent. Prefer `qa_list`/`qa_run` when a saved Quick API already matches. Never reconstruct authenticated `curl` commands or ask for credentials: secret values are intentionally absent from this prompt.\n\n");

    for (server, env, spec) in api_plugins {
        out.push_str(&format!("### {}\n", server.name));
        // Base URLs may contain NON-SECRET config placeholders (tenant id,
        // workspace slug, …). Interpolate only keys explicitly declared as
        // `config_keys`: using the whole decrypted env here could leak an
        // auth value if a malformed plugin referenced it from the URL.
        let mut auth_env_keys: std::collections::HashSet<&str> = std::collections::HashSet::new();
        match &spec.auth {
            ApiAuthKind::ApiKeyQuery { env_key, .. }
            | ApiAuthKind::ApiKeyHeader { env_key, .. }
            | ApiAuthKind::Bearer { env_key }
            | ApiAuthKind::BasicApiKey { env_key } => {
                auth_env_keys.insert(env_key.as_str());
            }
            ApiAuthKind::Basic {
                user_env,
                password_env,
            } => {
                auth_env_keys.insert(user_env.as_str());
                auth_env_keys.insert(password_env.as_str());
            }
            ApiAuthKind::OAuth2ClientCredentials {
                client_id_env,
                client_secret_env,
                ..
            } => {
                auth_env_keys.insert(client_id_env.as_str());
                auth_env_keys.insert(client_secret_env.as_str());
            }
            ApiAuthKind::TokenExchange { creds_env_keys, .. } => {
                auth_env_keys.extend(creds_env_keys.iter().map(String::as_str));
            }
            ApiAuthKind::CliToken { .. } => {}
            ApiAuthKind::None => {}
        }
        let public_env: std::collections::HashMap<String, String> = spec
            .config_keys
            .iter()
            .filter(|key| !auth_env_keys.contains(key.env_key.as_str()))
            .filter_map(|key| {
                env.get(&key.env_key)
                    .map(|value| (key.env_key.clone(), value.clone()))
            })
            .collect();
        let resolved_base = interpolate_env_template(&spec.base_url, &public_env);
        out.push_str(&format!("Base URL: `{}`\n", resolved_base));

        // Auth — describe only the injection SHAPE. Literal credentials,
        // exchanged tokens and templated secret headers must never cross the
        // broker boundary into model context (or its command-line argv).
        match &spec.auth {
            ApiAuthKind::ApiKeyQuery { param_name, .. } => {
                out.push_str(&format!(
                    "Auth: injected server-side by `api_call` as query parameter `{param_name}`.\n"
                ));
            }
            ApiAuthKind::ApiKeyHeader { header_name, .. } => {
                out.push_str(&format!(
                    "Auth: injected server-side by `api_call` as header `{header_name}`.\n"
                ));
            }
            ApiAuthKind::Bearer { .. } => {
                out.push_str("Auth: Bearer token injected server-side by `api_call`.\n");
            }
            ApiAuthKind::Basic { .. } => {
                out.push_str("Auth: HTTP Basic credentials injected server-side by `api_call`.\n");
            }
            ApiAuthKind::BasicApiKey { .. } => {
                out.push_str("Auth: Basic API key injected server-side by `api_call`.\n");
            }
            ApiAuthKind::OAuth2ClientCredentials { extra_headers, .. } => {
                out.push_str(
                    "Auth: OAuth2 token injected and refreshed server-side by `api_call`.\n",
                );
                if !extra_headers.is_empty() {
                    let names = extra_headers
                        .iter()
                        .map(|h| format!("`{}`", h.name))
                        .collect::<Vec<_>>()
                        .join(", ");
                    out.push_str(&format!(
                        "Additional auth headers injected server-side: {names}.\n"
                    ));
                }
            }
            ApiAuthKind::TokenExchange { inject, .. } => {
                let location = match inject {
                    crate::models::TokenInjection::BearerHeader => "Bearer header".to_string(),
                    crate::models::TokenInjection::CustomHeader { name } => {
                        format!("header `{name}`")
                    }
                    crate::models::TokenInjection::QueryParam { name } => {
                        format!("query parameter `{name}`")
                    }
                };
                out.push_str(&format!(
                    "Auth: exchanged token injected server-side by `api_call` as {location}.\n"
                ));
            }
            ApiAuthKind::CliToken { inject, .. } => {
                let location = match inject {
                    crate::models::TokenInjection::BearerHeader => "Bearer header".to_string(),
                    crate::models::TokenInjection::CustomHeader { name } => {
                        format!("header `{name}`")
                    }
                    crate::models::TokenInjection::QueryParam { name } => {
                        format!("query parameter `{name}`")
                    }
                };
                out.push_str(&format!(
                    "Auth: local CLI credential injected server-side by `api_call` as {location}.\n"
                ));
            }
            ApiAuthKind::None => {
                out.push_str("Auth: none (public endpoints).\n");
            }
        }

        // Names only: a header value may resolve a config secret.
        if !spec.default_headers.is_empty() {
            let names = spec
                .default_headers
                .iter()
                .map(|h| format!("`{}`", h.name))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "Headers sent automatically by `api_call` (do not pass them): {names}.\n"
            ));
        }

        // Non-secret config keys (e.g. Chartbeat's host, Adobe's company_id).
        // Two ways to use them: (a) query param by convention for simple
        // plugins, (b) interpolation into `base_url` when the plugin spec
        // opts in via `{ENV_KEY}` placeholders in the URL. The display
        // message adapts so the agent knows which it is. Keys consumed by
        // the auth or a default header are already sent and stay unlisted.
        let header_uses = |env_key: &str| {
            let reference = format!("${{ENV.{env_key}}}");
            spec.default_headers
                .iter()
                .any(|h| h.value.to_ascii_uppercase().contains(&reference))
        };
        let listed_keys: Vec<_> = spec
            .config_keys
            .iter()
            .filter(|k| !auth_env_keys.contains(k.env_key.as_str()) && !header_uses(&k.env_key))
            .collect();
        if !listed_keys.is_empty() {
            let is_in_url = spec.base_url.contains('{');
            if is_in_url {
                out.push_str("Config (already interpolated into Base URL above):\n");
            } else {
                out.push_str("Config (pass as query params):\n");
            }
            for k in listed_keys {
                out.push_str(&format!(
                    "- `${{ENV.{}}}`  ({})\n",
                    k.env_key, k.description
                ));
            }
        }

        // 2026-06-24 — LEAN endpoint summary. We used to dump EVERY endpoint
        // (+ a curl example) of EVERY active plugin into EVERY agent prompt
        // (all of Chartbeat / Adobe / JIRA / customs, on every run, even when
        // the agent never touches an API) — tens of KB of redundant context
        // per run. The `api_call` MCP broker already knows the endpoints and
        // injects auth server-side, and `mcp_list` lists them on demand. So we
        // surface only the COUNT + the FIRST endpoint as a shape example, and
        // point at those tools for the rest — not the whole catalogue.
        let n = spec.endpoints.len();
        out.push_str(&format!(
            "{} endpoint{} listed — invoke via Kronn's `api_call` tool (Kronn injects auth), \
             or list the exact paths on demand as said above.\n",
            n,
            if n == 1 { "" } else { "s" },
        ));
        if let Some(ep) = spec.endpoints.first() {
            out.push_str(&format!(
                "e.g. `{} {}` — {}\n",
                ep.method, ep.path, ep.description
            ));
        }
        // The listed endpoints are INDICATIVE, not an allow-list: the broker
        // forwards ANY path on this API (auth injected), so other endpoints
        // from the API's own docs work too — consult them for the full +
        // CURRENT surface (APIs add/change endpoints over time). ⚠ A path NOT
        // in the list defaults to GET, so for a WRITE on an undeclared path
        // you MUST pass `api_method` explicitly (e.g. POST).
        match policies.iter().find(|entry| entry.server_id == server.id) {
            Some(entry) => {
                out.push_str(&crate::core::api_access_text::describe_policy(&entry.policy))
            }
            None => out.push_str(
                "The list is INDICATIVE (common calls), NOT exhaustive — any valid path on this API \
                 works via `api_call`; check the API's own docs for the rest (and for updates). \
                 For a non-GET on an UNLISTED path, set `api_method` explicitly (unlisted paths default to GET).\n",
            ),
        }

        if let Some(docs) = &spec.docs_url {
            out.push_str(&format!("Full reference: {}\n", docs));
        }
        out.push('\n');
    }

    out
}

/// Collect active API-capable plugins for a project + decrypt their env.
///
/// Returns `(server, decrypted_env)` pairs ready for
/// [`build_api_context_block`]. A "hybrid" plugin (MCP + API) appears here
/// as well — the MCP side is handled by `sync_project_mcps_to_disk`
/// separately. On a decryption failure for one config, that entry is
/// dropped (logged) — we don't want one broken config to suppress the
/// whole block for the project.
/// One active API plugin: (server, config_id, decrypted env). Exported as a
/// named alias so the signature of [`collect_active_api_plugins`] and the
/// matching `build_api_context_block` input both stay readable (and keep
/// clippy's `type_complexity` lint quiet on the return type).
///
/// The config id rides along (2026-06-10) so callers can disambiguate
/// MULTIPLE configs of the same server on one project. Pre-fix it was
/// dropped, and both the ApiCall executor (`matches_config` stub `true`)
/// and the streaming OAuth2 cache-key re-derive silently picked the FIRST
/// matching config — i.e. potentially the wrong credential.
pub type ActiveApiPlugin = (
    crate::models::McpServer,
    String,
    std::collections::HashMap<String, String>,
);

pub type ActivePluginPreference = (
    crate::models::McpServer,
    String,
    crate::models::PluginInterface,
);

pub fn collect_active_plugin_preferences(
    conn: &rusqlite::Connection,
    project_id: Option<&str>,
) -> Result<Vec<ActivePluginPreference>, anyhow::Error> {
    let servers = crate::db::mcps::list_servers(conn)?;
    let configs = crate::db::mcps::list_configs(conn)?;
    let preferences = crate::db::mcps::list_config_preferences(conn)?;
    let server_map: std::collections::HashMap<&str, &crate::models::McpServer> = servers
        .iter()
        .map(|server| (server.id.as_str(), server))
        .collect();

    let mut active = Vec::new();
    for config in configs {
        let enabled = match project_id {
            Some(project_id) => {
                config.is_global || config.project_ids.iter().any(|id| id == project_id)
            }
            None => config.include_general,
        };
        if !enabled {
            continue;
        }
        let Some(server) = server_map.get(config.server_id.as_str()) else {
            continue;
        };
        let preference = preferences.get(&config.id).copied().unwrap_or_default();
        active.push(((*server).clone(), config.label, preference));
    }
    Ok(active)
}

pub fn build_plugin_invocation_preferences(plugins: &[ActivePluginPreference]) -> String {
    use crate::models::PluginInterface;

    let mut rules = Vec::new();
    for (server, label, preference) in plugins {
        let available = crate::core::registry::available_plugin_interfaces(server);
        if available.len() < 2 {
            continue;
        }
        let preference = if available.contains(preference) {
            *preference
        } else {
            available[0]
        };
        let fallbacks = available
            .iter()
            .copied()
            .filter(|interface| *interface != preference)
            .map(|interface| match interface {
                PluginInterface::Api => "API for deterministic declared calls",
                PluginInterface::Mcp => "MCP for exploration",
                PluginInterface::Cli => "CLI as fallback",
            })
            .collect::<Vec<_>>();
        let preferred = match preference {
            PluginInterface::Api => "API first via `api_call`",
            PluginInterface::Mcp => "MCP tools first",
            PluginInterface::Cli => "CLI first",
        };
        let suffix = if fallbacks.is_empty() {
            String::new()
        } else {
            format!("; {}", fallbacks.join("; "))
        };
        rules.push(format!("- {label}: {preferred}{suffix}."));
    }

    if rules.is_empty() {
        String::new()
    } else {
        format!("## Plugin invocation preferences\n\n{}\n", rules.join("\n"))
    }
}

pub fn collect_active_api_plugins(
    conn: &rusqlite::Connection,
    project_id: &str,
    secret: &str,
) -> Result<Vec<ActiveApiPlugin>, anyhow::Error> {
    collect_active_api_plugins_for_scope(conn, Some(project_id), secret)
}

/// Collect the API configurations visible to one discussion scope.
/// Project discussions get project-linked + global configs. General
/// discussions get global configs and the legacy `include_general` opt-in.
/// Keeping this decision here prevents the prompt catalogue from advertising
/// APIs the broker will later refuse, while ensuring a global imported API is
/// visible even before the discussion is attached to a project.
pub fn collect_active_api_plugins_for_scope(
    conn: &rusqlite::Connection,
    project_id: Option<&str>,
    secret: &str,
) -> Result<Vec<ActiveApiPlugin>, anyhow::Error> {
    let servers = crate::db::mcps::list_servers(conn)?;
    let configs = crate::db::mcps::list_configs(conn)?;
    let server_map: std::collections::HashMap<&str, &crate::models::McpServer> =
        servers.iter().map(|s| (s.id.as_str(), s)).collect();

    let mut out: Vec<ActiveApiPlugin> = Vec::new();
    for config in &configs {
        let enabled = match project_id {
            Some(project_id) => {
                config.is_global || config.project_ids.iter().any(|pid| pid == project_id)
            }
            None => config.is_global || config.include_general,
        };
        if !enabled {
            continue;
        }
        let Some(server) = server_map.get(config.server_id.as_str()) else {
            continue;
        };
        if server.api_spec.is_none() {
            continue;
        }
        let env = match crate::db::mcps::decrypt_env(&config.env_encrypted, secret) {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!(
                    "API plugin '{}' config {} decrypt failed ({}), skipping",
                    server.name,
                    config.id,
                    e
                );
                continue;
            }
        };
        out.push(((*server).clone(), config.id.clone(), env));
    }
    Ok(out)
}

/// Only a missing file lets the editor start from a blank template (KT-2377).
pub fn read_mcp_context(project_path: &str, slug: &str) -> std::io::Result<String> {
    let resolved = resolve_host_path(project_path);
    let file = mcp_context_dir(&resolved).join(format!("{}.md", slug));
    std::fs::read_to_string(file)
}

/// Write a single MCP context file.
pub fn write_mcp_context(project_path: &str, slug: &str, content: &str) -> Result<(), String> {
    let resolved = resolve_host_path(project_path);
    let ctx_dir = mcp_context_dir(&resolved);
    std::fs::create_dir_all(&ctx_dir).map_err(|e| format!("Failed to create dir: {}", e))?;
    let file = ctx_dir.join(format!("{}.md", slug));
    std::fs::write(&file, content).map_err(|e| format!("Failed to write {}: {}", file.display(), e))
}

/// List available MCP context files for a project.
/// Returns (slug, label_from_filename) pairs.
pub fn list_mcp_context_files(project_path: &str) -> Vec<(String, String)> {
    let resolved = resolve_host_path(project_path);
    let ctx_dir = mcp_context_dir(&resolved);
    if !ctx_dir.is_dir() {
        return Vec::new();
    }

    let mut result = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&ctx_dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "md") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    result.push((stem.to_string(), stem.replace('-', " ")));
                }
            }
        }
    }
    result.sort();
    result
}

// ─── Agent compatibility ─────────────────────────────────────────────────────

use crate::models::{AgentType, McpIncompatibility};

/// Known incompatibilities between MCP servers and specific agents.
/// Servers listed here will be excluded from that agent's config file during sync.
///
/// Format: (npx_package_substring, agent, reason)
/// Matching is done on the server's command args (npx package name).
const KNOWN_INCOMPATIBILITIES: &[(&str, AgentType, &str)] = &[
    // GitLab MCP server returns empty tool schemas (no `type`, no `properties`).
    // AWS Bedrock (used by Kiro) rejects these as ValidationException.
    // Claude Code / Codex / Gemini are more tolerant and accept partial schemas.
    ("server-gitlab", AgentType::Kiro, "GitLab MCP returns empty tool schemas — incompatible with AWS Bedrock (ValidationException)"),
];

/// Check if a server is incompatible with a specific agent.
/// Returns the reason string if incompatible, None otherwise.
fn check_incompatibility(
    server: &crate::models::McpServer,
    agent: &AgentType,
) -> Option<&'static str> {
    // Localhost SSE/Streamable servers are unreachable inside Docker → exclude from all agents
    if is_localhost_remote(server) {
        return Some("Localhost SSE/Streamable server — unreachable inside Docker");
    }

    let args_str = match &server.transport {
        McpTransport::Stdio { args, .. } => args.join(" "),
        _ => String::new(),
    };

    for (pkg_substr, incomp_agent, reason) in KNOWN_INCOMPATIBILITIES {
        if agent == incomp_agent && args_str.contains(pkg_substr) {
            return Some(reason);
        }
    }
    None
}

/// Check if a server uses a localhost URL (SSE/Streamable).
/// These servers are local dev servers that can't be reached from inside Docker.
fn is_localhost_remote(server: &crate::models::McpServer) -> bool {
    match &server.transport {
        McpTransport::Sse { url } | McpTransport::Streamable { url } => {
            url.contains("localhost") || url.contains("127.0.0.1") || url.contains("[::1]")
        }
        McpTransport::Stdio { .. } => false,
        // API-only plugins don't expose a local URL; nothing to check.
        McpTransport::ApiOnly => false,
    }
}

/// Return all known incompatibilities for a set of servers.
/// Walk all configs for a project (or global) and return the ones whose
/// declared `env_keys` aren't all populated — those would fail handshake
/// at agent boot and slow down the whole MCP startup. Used both at
/// sync-to-disk time (skip writing them) and by the API (surface to UI).
///
/// Decryption errors are surfaced separately with `missing_keys=[]` and
/// a "secrets unreadable" reason so the UI can suggest re-entering the
/// values rather than guessing which keys broke.
pub fn find_incomplete_configs(
    configs: &[crate::models::McpConfig],
    servers: &HashMap<String, &crate::models::McpServer>,
    secret: &str,
) -> Vec<crate::models::McpIncompleteConfig> {
    let mut out = Vec::new();
    for config in configs {
        // Configs with no declared env_keys can't be incomplete.
        if config.env_keys.is_empty() {
            continue;
        }
        let server_name = servers
            .get(&config.server_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "(unknown server)".to_string());

        let env = match crate::db::mcps::decrypt_env(&config.env_encrypted, secret) {
            Ok(e) => e,
            Err(e) => {
                // Cipher unreadable — likely a key rotation or DB
                // corruption. Mark as incomplete with empty
                // missing_keys so the UI shows the generic recovery
                // hint.
                out.push(crate::models::McpIncompleteConfig {
                    config_id: config.id.clone(),
                    label: config.label.clone(),
                    server_name,
                    missing_keys: Vec::new(),
                    reason: format!("Secrets unreadable: {e}"),
                });
                continue;
            }
        };
        // KT-2355: a name no launch may carry may be a pasted `TOKEN=value`.
        let missing: Vec<String> = config
            .env_keys
            .iter()
            .filter(|k| {
                env.get(k.as_str())
                    .map(|v| v.trim().is_empty())
                    .unwrap_or(true)
            })
            .map(|k| crate::core::plugin_launch::listed_env_name(k))
            .collect();
        if !missing.is_empty() {
            out.push(crate::models::McpIncompleteConfig {
                config_id: config.id.clone(),
                label: config.label.clone(),
                server_name,
                reason: format!(
                    "{} clé(s) requise(s) manquante(s) ou vide(s)",
                    missing.len()
                ),
                missing_keys: missing,
            });
        }
    }
    out
}

/// Used by the API to display warnings in the UI.
pub fn get_incompatibilities(servers: &[crate::models::McpServer]) -> Vec<McpIncompatibility> {
    let mut result = Vec::new();
    for server in servers {
        // Localhost SSE/Streamable → incompatible with all agents
        if is_localhost_remote(server) {
            result.push(McpIncompatibility {
                server_id: server.id.clone(),
                agent: AgentType::ClaudeCode, // Representative — affects all
                reason: "Serveur SSE/Streamable localhost — inaccessible depuis Docker".to_string(),
            });
            continue;
        }

        // Agent-specific incompatibilities
        let args_str = match &server.transport {
            McpTransport::Stdio { args, .. } => args.join(" "),
            _ => String::new(),
        };
        for (pkg_substr, agent, reason) in KNOWN_INCOMPATIBILITIES {
            if args_str.contains(pkg_substr) {
                result.push(McpIncompatibility {
                    server_id: server.id.clone(),
                    agent: agent.clone(),
                    reason: reason.to_string(),
                });
            }
        }
    }
    result
}

// ─── Command validation ─────────────────────────────────────────────────────

/// Check if a command binary is available in PATH (or is an absolute path that exists).
/// Used to warn about missing MCP server commands before writing configs.
pub fn is_command_available(command: &str) -> bool {
    let path = crate::core::child_env::var_os("PATH");
    command_available_in(command, path.as_deref(), cfg!(windows))
}

fn command_available_in(command: &str, path: Option<&std::ffi::OsStr>, windows: bool) -> bool {
    let named = Path::new(command);
    if named.file_name().is_none() {
        return false;
    }
    let available = |candidate: &Path| {
        candidate.is_file()
            || (windows
                && ["exe", "com", "cmd", "bat"]
                    .iter()
                    .any(|ext| candidate.with_added_extension(ext).is_file()))
    };
    if named.is_absolute() {
        return available(named);
    }
    path.is_some_and(|list| std::env::split_paths(list).any(|dir| available(&dir.join(named))))
}

#[cfg(all(test, feature = "full-tests"))]
mod command_availability_tests {
    use super::command_available_in;

    #[test]
    fn mcp_command_search_uses_native_path_lists_and_windows_launchers() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin with spaces");
        std::fs::create_dir_all(bin.join("folder")).unwrap();
        let path = std::env::join_paths([root.path(), &bin]).unwrap();
        let found = |name: &str, windows| command_available_in(name, Some(&path), windows);
        assert!(!found("", true));
        assert!(!found("folder", true));
        assert!(!found("missing", true));
        for ext in ["exe", "cmd", "bat", "com"] {
            let name = format!("launcher-{ext}");
            let file = bin.join(&name).with_extension(ext);
            std::fs::write(&file, "").unwrap();
            assert!(found(&name, true));
            assert!(!found(&name, false));
            assert!(found(file.file_name().unwrap().to_str().unwrap(), true));
            assert!(command_available_in(file.to_str().unwrap(), None, true));
        }
        std::fs::write(bin.join("plain"), "").unwrap();
        assert!(found("plain", false));
        assert!(!found("plain.exe", true));
        std::fs::write(bin.join("python3.exe"), "").unwrap();
        assert!(!found("python3.11", true));
        std::fs::write(bin.join("python3.11.exe"), "").unwrap();
        assert!(found("python3.11", true));
    }
}

// ─── Path resolution ─────────────────────────────────────────────────────────

/// Re-export from scanner — single source of truth for host path resolution.
fn resolve_host_path(path: &str) -> String {
    crate::core::scanner::resolve_host_path(path)
        .to_string_lossy()
        .to_string()
}

// ─── Tests for Phase-3 host_sync (merge logic) ───────────────────────────────

/// KT-2043 — a Codex MCP entry holds the server's env values in clear.
#[cfg(all(test, feature = "full-tests"))]
mod codex_entry_debug_tests {
    #[test]
    fn a_codex_entry_does_not_print_its_env_values_debug_without_secrets() {
        let entry: super::CodexMcpEntry = toml::from_str(
            "command = \"npx\"\nargs = []\n[env]\nGITHUB_TOKEN = \"Fake2043EnvValue\"\n",
        )
        .unwrap();
        for printed in [format!("{entry:?}"), format!("{entry:#?}")] {
            assert!(!printed.contains("Fake2043"), "{printed}");
            assert!(printed.contains("GITHUB_TOKEN"), "{printed}");
            assert!(printed.contains("npx"), "{printed}");
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod inject_context_tests {
    use super::should_inject_mcp_context;

    #[test]
    fn scaffolding_and_unfilled_templates_are_never_injected() {
        // The scaffolding file itself, whatever the casing.
        assert!(!should_inject_mcp_context(
            "TEMPLATE.md",
            "# Real content, no placeholder"
        ));
        assert!(!should_inject_mcp_context("template.md", "# Real content"));
        // Unfilled placeholders — `# {{MCP_NAME}} — Context` reached live
        // audit prompts verbatim.
        assert!(!should_inject_mcp_context(
            "github.md",
            "# {{MCP_NAME}} — Context\n{{TOOL_1}}"
        ));
        // Legacy default boilerplate.
        assert!(!should_inject_mcp_context(
            "jira.md",
            "<!-- Examples: -->\n# Title\n> quote"
        ));
        // Real user-written guidance passes.
        assert!(should_inject_mcp_context(
            "github.md",
            "# GitHub — Context\nUse repo DocRoms/Kronn."
        ));
    }
}

#[cfg(any(all(test, feature = "full-tests"), feature = "test-support"))]
pub mod host_sync_tests {
    use super::*;
    use serial_test::serial;
    use std::collections::{HashMap, HashSet};
    use std::path::Path;

    #[test]
    fn host_sync_gate_skips_an_isolated_data_dir_only() {
        let default = Path::new("/home/op/.config/kronn");
        let isolated = Path::new("/scratch/kronn-bench");
        let gate = |switch, data_dir, host_home_set, in_docker| {
            host_sync_gate(&HostSyncEnv {
                switch,
                data_dir,
                default_data_dir: Some(default),
                host_home_set,
                in_docker,
            })
        };
        // Desktop / `kronn start`: no KRONN_DATA_DIR.
        assert_eq!(gate(None, None, false, false), HostSyncGate::Enabled);
        assert_eq!(
            gate(None, Some(default), false, false),
            HostSyncGate::Enabled
        );
        assert_eq!(
            gate(
                None,
                Some(Path::new("/home/op/.config/kronn/")),
                false,
                false
            ),
            HostSyncGate::Enabled
        );
        assert_eq!(
            gate(None, Some(isolated), false, false),
            HostSyncGate::IsolatedDataDir
        );
        assert_eq!(
            gate(Some(""), Some(isolated), false, false),
            HostSyncGate::IsolatedDataDir
        );
        assert_eq!(
            gate(Some("no"), Some(isolated), false, false),
            HostSyncGate::IsolatedDataDir
        );
        // The container sets KRONN_DATA_DIR=/data and syncs into KRONN_HOST_HOME.
        assert_eq!(
            gate(None, Some(isolated), false, true),
            HostSyncGate::Enabled
        );
        assert_eq!(
            gate(None, Some(isolated), true, false),
            HostSyncGate::Enabled
        );
        assert_eq!(
            gate(Some(" TRUE "), Some(isolated), false, false),
            HostSyncGate::Enabled
        );
        assert_eq!(
            gate(Some("1"), Some(isolated), false, false),
            HostSyncGate::Enabled
        );
        assert_eq!(
            gate(Some("0"), None, false, false),
            HostSyncGate::SwitchedOff
        );
        assert_eq!(
            gate(Some(" FALSE "), Some(isolated), true, true),
            HostSyncGate::SwitchedOff
        );
        let no_default = host_sync_gate(&HostSyncEnv {
            switch: None,
            data_dir: Some(isolated),
            default_data_dir: None,
            host_home_set: false,
            in_docker: false,
        });
        assert_eq!(no_default, HostSyncGate::IsolatedDataDir);
    }

    /// Restores the test process environment even if an assertion panics.
    /// Callers are `#[serial]` because Rust process environments are global.
    pub struct EnvRestore(Vec<(&'static str, Option<std::ffi::OsString>)>);

    impl EnvRestore {
        pub fn capture(names: &[&'static str]) -> Self {
            Self(
                names
                    .iter()
                    .map(|name| (*name, crate::core::child_env::var_os(name)))
                    .collect(),
            )
        }
    }

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            for (name, value) in self.0.drain(..) {
                match value {
                    Some(value) => crate::core::child_env::set_var(name, value),
                    None => crate::core::child_env::remove_var(name),
                }
            }
        }
    }

    fn kronn_entry(config_id: &str, command: &str) -> serde_json::Value {
        serde_json::json!({
            "command": command,
            "args": [],
            "_kronn": { "managed": true, "config_id": config_id }
        })
    }

    #[test]
    fn merge_preserves_user_managed_entries() {
        let mut existing = serde_json::json!({
            "mcpServers": {
                "user-fav": { "command": "user-cmd", "args": ["x"] }
            },
            "otherKey": "preserved"
        });

        let mut kronn = HashMap::new();
        kronn.insert("kronn-one".to_string(), kronn_entry("uuid-1", "npx"));
        let mut ids = HashSet::new();
        ids.insert("uuid-1".to_string());

        merge_kronn_entries(&mut existing, kronn, &ids);

        let servers = existing.get("mcpServers").unwrap().as_object().unwrap();
        assert!(servers.contains_key("user-fav"), "user entry preserved");
        assert!(servers.contains_key("kronn-one"), "kronn entry added");
        assert_eq!(
            existing.get("otherKey").unwrap().as_str(),
            Some("preserved")
        );
    }

    #[test]
    fn merge_replaces_kronn_managed_entries() {
        let mut existing = serde_json::json!({
            "mcpServers": {
                "linear": {
                    "command": "old-cmd",
                    "_kronn": { "managed": true, "config_id": "uuid-1" }
                }
            }
        });

        let mut kronn = HashMap::new();
        kronn.insert("linear".to_string(), kronn_entry("uuid-1", "new-cmd"));
        let mut ids = HashSet::new();
        ids.insert("uuid-1".to_string());

        merge_kronn_entries(&mut existing, kronn, &ids);

        let entry = existing.get("mcpServers").unwrap().get("linear").unwrap();
        assert_eq!(
            entry.get("command").unwrap().as_str(),
            Some("new-cmd"),
            "Kronn entry replaced with current data"
        );
    }

    #[test]
    fn merge_orphan_cleanup_removes_stale_kronn_entries() {
        let mut existing = serde_json::json!({
            "mcpServers": {
                "deleted-from-kronn": {
                    "command": "x",
                    "_kronn": { "managed": true, "config_id": "uuid-gone" }
                },
                "still-managed": {
                    "command": "y",
                    "_kronn": { "managed": true, "config_id": "uuid-alive" }
                }
            }
        });

        let mut kronn = HashMap::new();
        kronn.insert("still-managed".to_string(), kronn_entry("uuid-alive", "y"));
        let mut ids = HashSet::new();
        ids.insert("uuid-alive".to_string());
        // "uuid-gone" intentionally NOT in ids → should be removed

        merge_kronn_entries(&mut existing, kronn, &ids);

        let servers = existing.get("mcpServers").unwrap().as_object().unwrap();
        assert!(
            !servers.contains_key("deleted-from-kronn"),
            "orphan removed"
        );
        assert!(
            servers.contains_key("still-managed"),
            "current Kronn entry kept"
        );
    }

    #[test]
    fn merge_creates_mcpservers_when_absent() {
        let mut existing = serde_json::json!({ "theme": "dark" });

        let mut kronn = HashMap::new();
        kronn.insert("new".to_string(), kronn_entry("uuid-1", "npx"));
        let mut ids = HashSet::new();
        ids.insert("uuid-1".to_string());

        merge_kronn_entries(&mut existing, kronn, &ids);

        let servers = existing.get("mcpServers").unwrap().as_object().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(existing.get("theme").unwrap().as_str(), Some("dark"));
    }

    #[test]
    fn merge_handles_corrupted_mcpservers_gracefully() {
        // mcpServers is a string by mistake — we replace it rather than crash
        let mut existing = serde_json::json!({
            "mcpServers": "this is wrong"
        });

        let mut kronn = HashMap::new();
        kronn.insert("x".to_string(), kronn_entry("uuid-1", "npx"));
        let mut ids = HashSet::new();
        ids.insert("uuid-1".to_string());

        merge_kronn_entries(&mut existing, kronn, &ids);
        let servers = existing.get("mcpServers").unwrap().as_object().unwrap();
        assert_eq!(servers.len(), 1);
    }

    #[test]
    fn count_kronn_entries_skips_user_entries() {
        let v = serde_json::json!({
            "mcpServers": {
                "kronn-1": { "_kronn": { "managed": true, "config_id": "u1" } },
                "user-1": { "command": "x" },
                "kronn-2": { "_kronn": { "managed": true, "config_id": "u2" } }
            }
        });
        assert_eq!(count_kronn_entries(&v), 2);
    }

    #[test]
    fn load_json_aborted_on_parse_failure() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(tmp.path(), "{ this is not valid").unwrap();
        match load_json_config_for_merge(tmp.path()) {
            JsonLoadOutcome::Aborted => {}
            other => panic!("Expected Aborted, got {:?}", other),
        }
        // Backup file should now exist at slot .1 (rotation N=5).
        let backup = tmp.path().with_extension(
            tmp.path()
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| format!("{}.kronn-backup.1", s))
                .unwrap_or_else(|| "kronn-backup.1".to_string()),
        );
        assert!(backup.exists(), "backup created at {}", backup.display());
        let _ = std::fs::remove_file(&backup); // cleanup
    }

    #[test]
    fn the_prompt_block_lists_servers_and_points_at_docs_without_pasting_them() {
        let project = tempfile::TempDir::new().unwrap();
        std::fs::write(
            project.path().join(".mcp.json"),
            r#"{"mcpServers":{"kronn-internal":{"command":"python3"},"github":{"command":"npx"}}}"#,
        )
        .unwrap();

        // A server doc big enough that pasting it would be unmistakable.
        let docs = project.path().join("docs/operations/mcp-servers");
        std::fs::create_dir_all(&docs).unwrap();
        let bulky = format!("# github\n\n{}", "Detailed usage rules.\n".repeat(500));
        std::fs::write(docs.join("github.md"), &bulky).unwrap();

        let block = build_mcp_server_listing(project.path().to_str().unwrap());

        // The listing: what exists and how its tools are named.
        assert!(block.contains("- **github** — tools: `mcp__github__*`"));
        assert!(block.contains("- **kronn-internal** — tools: `mcp__kronn-internal__*`"));
        // The pointers: where to look, and the on-demand manual.
        assert!(block.contains("tool_manual"), "got: {block}");
        assert!(
            block.contains("docs/operations/mcp-servers/<server>.md"),
            "the block must say where a server's notes live, got: {block}"
        );

        // But never the documentation itself — that was 69 KB per spawn.
        assert!(
            !block.contains("Detailed usage rules."),
            "server documentation must not be pasted into the prompt"
        );
        assert!(
            block.len() < 1_000,
            "the block must stay small, got {} bytes",
            block.len()
        );
    }

    #[test]
    fn a_project_without_mcp_servers_contributes_nothing() {
        let project = tempfile::TempDir::new().unwrap();
        assert!(build_mcp_server_listing(project.path().to_str().unwrap()).is_empty());
    }

    #[test]
    fn rotate_backup_keeps_at_most_n_slots() {
        // Use a TempDir + a config file inside (NamedTempFile would unlink
        // the source between iterations; we want a stable path).
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("config.json");

        // Simulate 7 corruptions in a row. With N=5, we should end up with
        // exactly slots .1..=.5 populated (no .6, no .7).
        for i in 0..7 {
            std::fs::write(&path, format!("{{ corrupt #{}", i)).unwrap();
            let result = rotate_backup(&path, 5);
            assert!(result.is_some(), "rotation #{} should succeed", i);
        }

        for n in 1..=5 {
            let p = path.with_extension(format!("json.kronn-backup.{}", n));
            assert!(p.exists(), "slot .{} must exist after 7 corruptions", n);
        }
        let p6 = path.with_extension("json.kronn-backup.6");
        assert!(!p6.exists(), "slot .6 must NOT exist (rotation cap)");
        let p7 = path.with_extension("json.kronn-backup.7");
        assert!(!p7.exists(), "slot .7 must NOT exist (rotation cap)");
    }

    #[test]
    fn rotate_backup_slot1_holds_most_recent() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("config.json");

        // First corruption — content "v1"
        std::fs::write(&path, "v1").unwrap();
        rotate_backup(&path, 3);
        // Second — content "v2" → v1 should shift to .2, v2 land at .1
        std::fs::write(&path, "v2").unwrap();
        rotate_backup(&path, 3);

        let slot1 = path.with_extension("json.kronn-backup.1");
        let slot2 = path.with_extension("json.kronn-backup.2");
        assert_eq!(std::fs::read_to_string(&slot1).unwrap(), "v2");
        assert_eq!(std::fs::read_to_string(&slot2).unwrap(), "v1");
    }

    #[test]
    fn rotate_backup_handles_no_extension() {
        // Path without an extension (rare but possible — defensive).
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("rcfile");
        std::fs::write(&path, "junk").unwrap();
        let backup = rotate_backup(&path, 5);
        assert!(backup.is_some(), "must handle ext-less paths");
        assert!(backup.unwrap().exists());
    }

    #[test]
    fn load_json_empty_for_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.json");
        match load_json_config_for_merge(&path) {
            JsonLoadOutcome::Empty => {}
            other => panic!("Expected Empty, got {:?}", other),
        }
    }

    #[test]
    fn build_entry_skips_api_only() {
        use crate::models::{HostSyncMode, McpConfig, McpServer, McpSource, McpTransport};
        let config = McpConfig {
            id: "u1".into(),
            server_id: "s1".into(),
            label: "test".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
        };
        let server = McpServer {
            id: "s1".into(),
            name: "S".into(),
            description: String::new(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Registry,
            api_spec: None,
        };
        assert!(
            build_kronn_managed_json_entry(&config, &server, "secret-not-used", false, true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn decrypt_env_strict_errs_when_an_expected_env_cannot_be_read() {
        use crate::models::{HostSyncMode, McpConfig};
        // Secrets EXPECTED + garbage ciphertext → Err: the caller keeps the
        // entry on disk instead of clobbering its secrets (2026-06-30
        // incident class — the old code wrote env:{} silently).
        let mut config = McpConfig {
            id: "u1".into(),
            server_id: "s1".into(),
            label: "linear".into(),
            env_keys: vec!["API_TOKEN".into()],
            env_encrypted: "not-base64-not-ciphertext".into(),
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
        };
        assert!(decrypt_env_strict(&config, "0123456789abcdef0123456789abcdef").is_err());
        // No expected keys → same garbage degrades to an empty map (nothing to lose).
        config.env_keys = vec![];
        assert_eq!(
            decrypt_env_strict(&config, "0123456789abcdef0123456789abcdef").unwrap(),
            HashMap::new()
        );
        // The entry builder errs too, so its caller keeps that entry on disk.
        config.env_keys = vec!["API_TOKEN".into()];
        let server = crate::models::McpServer {
            id: "s1".into(),
            name: "Linear".into(),
            description: String::new(),
            transport: crate::models::McpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
            },
            source: crate::models::McpSource::Registry,
            api_spec: None,
        };
        assert!(build_kronn_managed_json_entry(
            &config,
            &server,
            "0123456789abcdef0123456789abcdef",
            false,
            true
        )
        .is_err());
    }

    #[test]
    fn build_entry_marks_kronn_with_config_id() {
        use crate::models::{HostSyncMode, McpConfig, McpServer, McpSource, McpTransport};
        let config = McpConfig {
            id: "uuid-marker".into(),
            server_id: "s1".into(),
            label: "linear".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
        };
        let server = McpServer {
            id: "s1".into(),
            name: "Linear".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
            },
            source: McpSource::Registry,
            api_spec: None,
        };
        let entry = build_kronn_managed_json_entry(&config, &server, "secret", false, true)
            .unwrap()
            .unwrap();
        let marker = entry.get("_kronn").unwrap();
        assert_eq!(marker.get("managed").unwrap().as_bool(), Some(true));
        assert_eq!(
            marker.get("config_id").unwrap().as_str(),
            Some("uuid-marker")
        );
    }

    // ─── Phase-3 refactor: Claude scope-aware writes ────────────────────────

    #[test]
    fn drop_all_kronn_entries_clears_top_level_and_per_project() {
        let mut v = serde_json::json!({
            "mcpServers": {
                "k1": { "_kronn": { "managed": true, "config_id": "u1" } },
                "user-a": { "command": "x" }
            },
            "projects": {
                "/p1": {
                    "mcpServers": {
                        "k2": { "_kronn": { "managed": true, "config_id": "u2" } },
                        "user-b": { "command": "y" }
                    }
                }
            }
        });
        drop_all_kronn_entries(&mut v);
        let top = v.get("mcpServers").unwrap().as_object().unwrap();
        assert!(!top.contains_key("k1"));
        assert!(top.contains_key("user-a"));
        let p1 = v
            .pointer("/projects/~1p1/mcpServers")
            .unwrap()
            .as_object()
            .unwrap();
        assert!(!p1.contains_key("k2"));
        assert!(p1.contains_key("user-b"));
    }

    #[test]
    fn merge_into_project_creates_path_when_missing() {
        let mut v = serde_json::json!({});
        let mut entries = HashMap::new();
        entries.insert("linear".to_string(), serde_json::json!({"command": "x"}));
        let ids: HashSet<String> = ["u1".to_string()].into_iter().collect();
        merge_into_project_mcp_servers(&mut v, "/repo/abc", entries, &ids);
        let entry = v
            .pointer("/projects/~1repo~1abc/mcpServers/linear")
            .unwrap();
        assert_eq!(entry.get("command").unwrap().as_str(), Some("x"));
    }

    #[test]
    fn count_kronn_entries_recursive_walks_both_scopes() {
        let v = serde_json::json!({
            "mcpServers": {
                "kronn-1": { "_kronn": { "managed": true, "config_id": "u1" } },
                "user-1": { "command": "x" }
            },
            "projects": {
                "/p1": {
                    "mcpServers": {
                        "kronn-2": { "_kronn": { "managed": true, "config_id": "u2" } }
                    }
                },
                "/p2": {
                    "mcpServers": {
                        "kronn-3": { "_kronn": { "managed": true, "config_id": "u3" } },
                        "kronn-4": { "_kronn": { "managed": true, "config_id": "u4" } }
                    }
                }
            }
        });
        assert_eq!(count_kronn_entries_recursive(&v), 4);
    }

    #[test]
    fn prune_empty_mcp_servers_removes_top_level_and_projects() {
        let mut v = serde_json::json!({
            "mcpServers": {},
            "theme": "dark",
            "projects": {
                "/p1": { "mcpServers": {} },
                "/p2": { "mcpServers": { "kept": { "command": "x" } } }
            }
        });
        prune_empty_mcp_servers(&mut v);
        assert!(v.get("mcpServers").is_none(), "top-level pruned");
        assert!(
            v.pointer("/projects/~1p1/mcpServers").is_none(),
            "p1 pruned"
        );
        assert!(
            v.pointer("/projects/~1p2/mcpServers/kept").is_some(),
            "p2 kept"
        );
        assert_eq!(
            v.get("theme").unwrap().as_str(),
            Some("dark"),
            "non-mcp keys preserved"
        );
    }

    #[test]
    fn merge_into_top_level_inserts_and_replaces() {
        let mut v = serde_json::json!({
            "mcpServers": { "user-a": { "command": "user" } }
        });
        let mut entries = HashMap::new();
        entries.insert("kronn-1".to_string(), serde_json::json!({"command": "k"}));
        let ids = HashSet::new();
        merge_into_mcp_servers(&mut v, entries, &ids, None);
        let map = v.get("mcpServers").unwrap().as_object().unwrap();
        assert_eq!(map.len(), 2);
        assert!(map.contains_key("user-a"));
        assert!(map.contains_key("kronn-1"));
    }

    #[test]
    fn is_kronn_managed_detects_marker() {
        assert!(is_kronn_managed(&serde_json::json!({
            "command": "x",
            "_kronn": { "managed": true, "config_id": "u1" }
        })));
        assert!(!is_kronn_managed(&serde_json::json!({
            "command": "x"
        })));
        assert!(!is_kronn_managed(&serde_json::json!({
            "command": "x",
            "_kronn": { "managed": false }
        })));
        // Non-object values
        assert!(!is_kronn_managed(&serde_json::json!("string")));
    }

    #[test]
    #[serial]
    fn inject_kronn_internal_path_resolution() {
        // Pin the user-reported bug 2026-05-10: with KRONN_INTROSPECTION_PUBLIC_PATH
        // unset AND running in Docker (= `/app/scripts/...` only), Kronn used to
        // write a container-only path into project files. Host CLIs (kiro-cli,
        // claude on host) couldn't reach it and threw `Broken pipe (os error 32)`.
        //
        // Combined into a single test to avoid env-var race conditions when
        // cargo test runs unit tests in parallel.
        //
        // 1. Public-path env wins over Docker / dev fallbacks.
        let tmp = std::env::temp_dir().join(format!("kronn-pub-{}.py", std::process::id()));
        std::fs::write(&tmp, "#!/usr/bin/env python3\n").expect("write test fixture");
        // SAFETY: the env-var set/remove pair brackets the inject call we
        // care about; no other thread should see the set value because the
        // following remove_var happens before the next test in this function
        // observes it. Nested tests in the same suite are still in different
        // threads — this is a known limitation of std::env, accepted because
        // the alternative (serial_test crate) would balloon dev-only deps.
        {
            crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &tmp);
        }
        let mut file = McpJsonFile {
            mcp_servers: HashMap::new(),
        };
        let injected = inject_kronn_internal(&mut file);
        {
            crate::core::child_env::remove_var("KRONN_INTROSPECTION_PUBLIC_PATH");
        }
        let _ = std::fs::remove_file(&tmp);
        assert!(
            injected,
            "injection must succeed when public env path exists"
        );
        let entry = file
            .mcp_servers
            .get("kronn-internal")
            .expect("entry written");
        let path = entry.args.as_ref().unwrap().first().unwrap();
        assert_eq!(path, &tmp.to_string_lossy().to_string());

        // 2. Stale entry removal — a prior Kronn build wrote `/app/scripts/...`.
        // When the public env is unset AND we're not in Docker (`.dockerenv`
        // absent on the test host), the native fallback returns the dev
        // `CARGO_MANIFEST_DIR/scripts/...` path — which IS valid on this fs
        // since cargo runs the suite from the source tree. Injection should
        // succeed; the path must point at an existing file.
        let mut file = McpJsonFile {
            mcp_servers: HashMap::new(),
        };
        file.mcp_servers.insert(
            "kronn-internal".into(),
            McpServerEntry {
                command: Some("python3".into()),
                args: Some(vec!["/app/scripts/disc-introspection-mcp.py".into()]),
                url: None,
                env: HashMap::new(),
            },
        );
        let injected = inject_kronn_internal(&mut file);
        if injected {
            // Native Kronn — script reachable on the host, entry rewritten.
            let entry = file
                .mcp_servers
                .get("kronn-internal")
                .expect("entry written");
            let path = entry.args.as_ref().unwrap().first().expect("path arg");
            assert!(
                std::path::Path::new(path).exists(),
                "written path must exist on this fs"
            );
            assert_ne!(
                path, "/app/scripts/disc-introspection-mcp.py",
                "stale Docker-only path should have been replaced with a host-valid path"
            );
        } else {
            // Docker-only Kronn (the user's bug case) — injection skipped,
            // stale entry pruned so host CLIs stop choking on it.
            assert!(
                !file.mcp_servers.contains_key("kronn-internal"),
                "stale `kronn-internal` entry should be removed when no shared path resolves"
            );
        }
    }

    #[test]
    fn find_incomplete_configs_flags_missing_keys() {
        // Pin user-reported behaviour 2026-05-10: MCPs whose `env_keys`
        // are declared but values are empty/missing should be flagged
        // so the scanner can skip them at sync time and the UI can
        // surface a warning. Without this, every Kronn-spawned agent
        // tries to handshake with the broken MCP at boot, which slows
        // down the whole startup (Connection closed, OAuth invalid_client).
        use crate::models::{HostSyncMode, McpConfig, McpServer, McpSource, McpTransport};
        // 32 bytes hex-encoded (64 hex chars) — what `crypto::parse_secret` expects.
        let secret = &"a".repeat(64);
        // Config A: declares one env key, value provided → complete.
        let mut env_a = std::collections::HashMap::new();
        env_a.insert("FOO_TOKEN".to_string(), "real-value".to_string());
        let env_a_enc = crate::db::mcps::encrypt_env(&env_a, secret).unwrap();
        let cfg_a = McpConfig {
            id: "cfg-a".into(),
            server_id: "srv".into(),
            label: "Complete".into(),
            env_keys: vec!["FOO_TOKEN".into()],
            env_encrypted: env_a_enc,
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        // Config B: declares one env key, value EMPTY → incomplete.
        let mut env_b = std::collections::HashMap::new();
        env_b.insert("BAR_TOKEN".to_string(), "".to_string());
        let env_b_enc = crate::db::mcps::encrypt_env(&env_b, secret).unwrap();
        let cfg_b = McpConfig {
            id: "cfg-b".into(),
            server_id: "srv".into(),
            label: "Empty value".into(),
            env_keys: vec!["BAR_TOKEN".into()],
            env_encrypted: env_b_enc,
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        // Config C: declares two keys, only ONE provided → incomplete (1 missing).
        let mut env_c = std::collections::HashMap::new();
        env_c.insert("KEY1".to_string(), "val".to_string());
        let env_c_enc = crate::db::mcps::encrypt_env(&env_c, secret).unwrap();
        let cfg_c = McpConfig {
            id: "cfg-c".into(),
            server_id: "srv".into(),
            label: "Half".into(),
            env_keys: vec!["KEY1".into(), "KEY2".into()],
            env_encrypted: env_c_enc,
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        // Config D: no env_keys declared → never incomplete.
        let cfg_d = McpConfig {
            id: "cfg-d".into(),
            server_id: "srv".into(),
            label: "Open".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        let server = McpServer {
            id: "srv".into(),
            name: "TestServer".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "echo".into(),
                args: vec![],
            },
            source: McpSource::Registry,
            api_spec: None,
        };
        let mut server_map: HashMap<String, &McpServer> = HashMap::new();
        server_map.insert("srv".into(), &server);

        let configs = vec![cfg_a, cfg_b, cfg_c, cfg_d];
        let incomplete = find_incomplete_configs(&configs, &server_map, secret);

        // Only cfg-b and cfg-c should be flagged.
        assert_eq!(
            incomplete.len(),
            2,
            "expected 2 incomplete configs, got: {:?}",
            incomplete.iter().map(|i| &i.config_id).collect::<Vec<_>>()
        );
        let ids: HashSet<_> = incomplete.iter().map(|i| i.config_id.clone()).collect();
        assert!(ids.contains("cfg-b"));
        assert!(ids.contains("cfg-c"));
        // cfg-c lists KEY2 specifically as missing (KEY1 is fine).
        let cfg_c = incomplete.iter().find(|i| i.config_id == "cfg-c").unwrap();
        assert_eq!(cfg_c.missing_keys, vec!["KEY2".to_string()]);
        assert_eq!(cfg_c.server_name, "TestServer");
    }

    #[test]
    fn find_incomplete_configs_flags_decrypt_failure() {
        // Cipher unreadable (e.g. after key rotation) → flagged with
        // empty missing_keys + a "secrets unreadable" reason. The UI
        // should suggest re-entering values rather than guessing keys.
        use crate::models::{HostSyncMode, McpConfig, McpServer, McpSource, McpTransport};
        let cfg = McpConfig {
            id: "broken".into(),
            server_id: "srv".into(),
            label: "Broken".into(),
            env_keys: vec!["TOKEN".into()],
            env_encrypted: "definitely-not-valid-base64-or-cipher".into(),
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        let server = McpServer {
            id: "srv".into(),
            name: "S".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "echo".into(),
                args: vec![],
            },
            source: McpSource::Registry,
            api_spec: None,
        };
        let mut server_map: HashMap<String, &McpServer> = HashMap::new();
        server_map.insert("srv".into(), &server);
        let incomplete = find_incomplete_configs(&[cfg], &server_map, "any-secret");
        assert_eq!(incomplete.len(), 1);
        assert!(incomplete[0].missing_keys.is_empty());
        assert!(
            incomplete[0].reason.starts_with("Secrets unreadable"),
            "got: {}",
            incomplete[0].reason
        );
    }

    #[test]
    fn build_entry_streamable_uses_httpurl_for_gemini() {
        use crate::models::{HostSyncMode, McpConfig, McpServer, McpSource, McpTransport};
        let config = McpConfig {
            id: "u1".into(),
            server_id: "s1".into(),
            label: "remote".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            include_general: true,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
        };
        let server = McpServer {
            id: "s1".into(),
            name: "Remote".into(),
            description: String::new(),
            transport: McpTransport::Streamable {
                url: "https://example.com/mcp".into(),
            },
            source: McpSource::Registry,
            api_spec: None,
        };
        // Gemini convention
        let gemini_entry = build_kronn_managed_json_entry(&config, &server, "s", true, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            gemini_entry.get("httpUrl").unwrap().as_str(),
            Some("https://example.com/mcp")
        );
        assert!(gemini_entry.get("type").is_none());
        assert!(
            gemini_entry.get("_kronn").is_none(),
            "Gemini's schema rejects unknown per-server keys"
        );

        // Claude convention (type:"http" + url)
        let claude_entry = build_kronn_managed_json_entry(&config, &server, "s", false, true)
            .unwrap()
            .unwrap();
        assert_eq!(claude_entry.get("type").unwrap().as_str(), Some("http"));
        assert_eq!(
            claude_entry.get("url").unwrap().as_str(),
            Some("https://example.com/mcp")
        );
        assert!(claude_entry.get("_kronn").is_some());
    }

    #[test]
    fn gemini_sync_entries_are_schema_clean_for_eleven_servers() {
        use crate::models::{HostSyncMode, McpConfig, McpServer, McpSource, McpTransport};
        let server = McpServer {
            id: "server".into(),
            name: "Server".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "npx".into(),
                args: vec!["server".into()],
            },
            source: McpSource::Registry,
            api_spec: None,
        };
        let entries = (0..11)
            .map(|index| {
                let config = McpConfig {
                    id: format!("config-{index}"),
                    server_id: "server".into(),
                    label: format!("server-{index}"),
                    env_keys: vec![],
                    env_encrypted: String::new(),
                    args_override: None,
                    is_global: true,
                    include_general: true,
                    config_hash: String::new(),
                    project_ids: vec![],
                    host_sync: HostSyncMode::GlobalOnly,
                };
                let entry = build_kronn_managed_json_entry(&config, &server, "unused", true, false)
                    .unwrap()
                    .unwrap();
                (config.label, entry)
            })
            .collect::<HashMap<_, _>>();

        assert_eq!(entries.len(), 11);
        assert!(entries.values().all(|entry| entry.get("_kronn").is_none()));
    }

    #[test]
    fn gemini_marker_free_ownership_survives_rename_delete_and_second_sync() {
        let mut settings = serde_json::json!({
            "mcpServers": { "user-owned": { "command": "user-command" } }
        });
        let first_entries = (0..11)
            .map(|index| {
                (
                    format!("server-{index}"),
                    serde_json::json!({"command": "npx", "args": [index.to_string()]}),
                )
            })
            .collect::<HashMap<_, _>>();
        merge_gemini_entries(&mut settings, &HashMap::new(), first_entries);

        let first_ownership = (0..11)
            .map(|index| (format!("config-{index}"), format!("server-{index}")))
            .collect::<HashMap<_, _>>();
        let mut second_entries = (0..10)
            .map(|index| {
                let label = if index == 0 {
                    "renamed-server".to_string()
                } else {
                    format!("server-{index}")
                };
                (label, serde_json::json!({"command": "npx"}))
            })
            .collect::<HashMap<_, _>>();
        // Config 10 was deleted; config 0 was renamed.
        merge_gemini_entries(
            &mut settings,
            &first_ownership,
            std::mem::take(&mut second_entries),
        );

        let servers = settings["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 11, "10 Kronn entries plus one user entry");
        assert!(servers.contains_key("renamed-server"));
        assert!(!servers.contains_key("server-0"));
        assert!(!servers.contains_key("server-10"));
        assert_eq!(servers["user-owned"]["command"], "user-command");
        assert!(servers.values().all(|entry| entry.get("_kronn").is_none()));
    }

    #[test]
    fn gemini_sync_recovers_when_ownership_write_fails_after_settings() {
        let temp = tempfile::tempdir().unwrap();
        let settings_path = temp.path().join("settings.json");
        let state_path = temp.path().join("state.json");
        let old_ownership = HashMap::from([("config-a".to_string(), "server-a".to_string())]);
        let mut settings = serde_json::json!({
            "mcpServers": {
                "server-a": {"command": "old"},
                "user-owned": {"command": "user-command"}
            }
        });
        merge_gemini_entries(
            &mut settings,
            &old_ownership,
            HashMap::from([(
                "server-b".to_string(),
                serde_json::json!({"command": "new"}),
            )]),
        );

        atomic_write_checked(&settings_path, &settings.to_string(), None).unwrap();
        std::fs::write(&state_path, r#"{"entries":{"config-a":"server-a"}}"#).unwrap();
        assert!(matches!(
            atomic_write_checked(
                &state_path,
                r#"{"entries":{"config-b":"server-b"}}"#,
                Some(std::time::SystemTime::UNIX_EPOCH)
            ),
            Err(AtomicWriteCheckedError::ConcurrentWrite)
        ));
        assert_eq!(
            std::fs::read_to_string(&state_path).unwrap(),
            r#"{"entries":{"config-a":"server-a"}}"#
        );

        let mut recovered: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        merge_gemini_entries(
            &mut recovered,
            &old_ownership,
            HashMap::from([(
                "server-b".to_string(),
                serde_json::json!({"command": "new"}),
            )]),
        );

        let servers = recovered["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers["server-b"]["command"], "new");
        assert_eq!(servers["user-owned"]["command"], "user-command");
        assert!(!servers.contains_key("server-a"));
    }

    #[test]
    fn slugify_label_simple() {
        assert_eq!(slugify_label("MyServer"), "myserver");
        assert_eq!(slugify_label("Hello World"), "hello-world");
    }

    #[test]
    fn slugify_label_collapses_adjacent_separators() {
        // Multiple non-alnum chars in a row collapse into a single dash.
        assert_eq!(slugify_label("Foo   Bar"), "foo-bar");
        assert_eq!(slugify_label("Foo!!Bar"), "foo-bar");
        assert_eq!(slugify_label("Foo / Bar / Baz"), "foo-bar-baz");
    }

    #[test]
    fn slugify_label_strips_leading_and_trailing_separators() {
        // Empty segments before/after the meaningful content are filtered out.
        assert_eq!(slugify_label("   trim me   "), "trim-me");
        assert_eq!(slugify_label("--foo--"), "foo");
        assert_eq!(slugify_label("!@#bar!@#"), "bar");
    }

    #[test]
    fn slugify_label_keeps_alnum_only() {
        // Punctuation, accents (non-ASCII alnum), digits all handled.
        assert_eq!(slugify_label("Bug-Report-2025"), "bug-report-2025");
        assert_eq!(slugify_label("API_v3.5"), "api-v3-5");
    }

    #[test]
    fn slugify_label_empty_input_yields_empty() {
        assert_eq!(slugify_label(""), "");
        assert_eq!(slugify_label("   "), "");
        assert_eq!(slugify_label("!!!"), "");
    }

    #[test]
    fn is_default_mcp_context_recognises_unedited_template() {
        // The default template contains "<!-- Examples:" marker + only
        // comment/heading lines outside it.
        let template = r#"# foo — Usage Context

> Instructions for AI agents using **foo** in this project.

**Server:** test

## Rules

<!-- Examples:
- Always use sender address: contact@example.com
-->
"#;
        assert!(is_default_mcp_context(template));
    }

    #[test]
    fn is_default_mcp_context_detects_user_edit() {
        // A real rule outside the <!-- Examples: block flips the result.
        let edited = r#"# foo — Usage Context

> Instructions for AI agents using **foo** in this project.

**Server:** test

## Rules

Always send emails from contact@example.com

<!-- Examples:
- Always use sender address: contact@example.com
-->
"#;
        assert!(
            !is_default_mcp_context(edited),
            "rule line outside the examples block must flip result"
        );
    }

    #[test]
    fn is_default_mcp_context_no_marker_means_custom() {
        // No "<!-- Examples:" marker at all → user wrote from scratch → customized.
        assert!(!is_default_mcp_context("# entirely custom\nDo X always"));
        assert!(!is_default_mcp_context(""));
    }

    #[test]
    fn is_default_mcp_context_tolerates_bullet_only_lines() {
        // Bullet lines (starting with '-') are considered structure, not custom rules.
        let bullet_only = r#"# Title

<!-- Examples:
- bullet one
- bullet two
-->
"#;
        assert!(
            is_default_mcp_context(bullet_only),
            "bare bullets inside Examples block are template structure"
        );
    }

    fn project_sync_test_db(project_path: &Path) -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('sync-project', 'Sync project', ?1, ?2, ?2)",
            rusqlite::params![project_path.to_string_lossy(), now],
        )
        .unwrap();
        conn
    }

    #[test]
    #[serial]
    fn host_mcp_sync_switch_leaves_every_host_cli_config_untouched() {
        let _restore = EnvRestore::capture(&["KRONN_HOST_HOME", "KRONN_HOST_MCP_SYNC"]);
        let root = tempfile::tempdir().unwrap();
        crate::core::child_env::set_var("KRONN_HOST_HOME", root.path());
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let written = |root: &Path| {
            [
                ".copilot/mcp-config.json",
                ".codex/config.toml",
                ".claude.json",
                ".gemini/settings.json",
            ]
            .into_iter()
            .filter(|path| root.join(path).exists())
            .collect::<Vec<_>>()
        };

        crate::core::child_env::set_var("KRONN_HOST_MCP_SYNC", "0");
        sync_global_cli_configs(&HostSyncScope::fixture(root.path()), &conn, "test-secret");
        assert!(
            written(root.path()).is_empty(),
            "{:?}",
            written(root.path())
        );

        // Control: without the switch the same call does write the bridge entry.
        crate::core::child_env::remove_var("KRONN_HOST_MCP_SYNC");
        sync_global_cli_configs(&HostSyncScope::fixture(root.path()), &conn, "test-secret");
        assert!(written(root.path()).contains(&".copilot/mcp-config.json"));
    }

    #[test]
    #[serial]
    fn host_sync_env_restore_returns_the_prior_override() {
        let before = crate::core::child_env::var_os("KRONN_HOST_HOME");
        {
            let _restore = EnvRestore::capture(&["KRONN_HOST_HOME"]);
            crate::core::child_env::set_var("KRONN_HOST_HOME", "/synthetic/host-sync-fixture");
            assert_eq!(
                crate::core::child_env::var_os("KRONN_HOST_HOME"),
                Some("/synthetic/host-sync-fixture".into())
            );
        }
        assert_eq!(crate::core::child_env::var_os("KRONN_HOST_HOME"), before);
    }

    /// #1212: in Docker, Codex and Copilot got no Kronn tools at all.
    #[test]
    #[serial]
    fn codex_and_copilot_are_synced_in_the_folders_compose_mounts() {
        let _restore = EnvRestore::capture(&[
            "KRONN_IN_DOCKER",
            "KRONN_HOST_HOME",
            "HOME",
            "KRONN_INTROSPECTION_PUBLIC_PATH",
        ]);
        let root = tempfile::tempdir().unwrap();
        let own = root.path().join("own");
        std::fs::create_dir_all(own.join(".codex")).unwrap();
        std::fs::create_dir_all(own.join(".copilot")).unwrap();
        crate::core::child_env::set_var("KRONN_IN_DOCKER", "1");
        crate::core::child_env::set_var("KRONN_HOST_HOME", root.path().join("absent"));
        crate::core::child_env::set_var("HOME", &own);
        let bridge = root.path().join("disc-introspection-mcp.py");
        std::fs::write(&bridge, "").unwrap();
        crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &bridge);

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        run_host_sync_in_fixture(&own, &CodexSync, &conn, "test-secret");
        run_host_sync_in_fixture(&own, &CopilotSync, &conn, "test-secret");
        for file in [".codex/config.toml", ".copilot/mcp-config.json"] {
            let text = std::fs::read_to_string(own.join(file)).unwrap();
            assert!(text.contains("kronn-internal"), "{file}: {text}");
        }
        let claude = own.join(".claude.json");
        std::fs::write(&claude, r#"{"mcpServers":{}}"#).unwrap();
        assert!(ClaudeSync.prepare(&conn, "test-secret").is_none());
        assert!(!root.path().join("absent").exists());
    }

    #[test]
    #[serial]
    fn project_sync_receipt_distinguishes_written_unchanged_and_read_only() {
        let _restore = EnvRestore::capture(&[
            "KRONN_IN_DOCKER",
            "KRONN_REPOS_DIR",
            "KRONN_EXTRA_REPOS",
            "KRONN_HOST_HOME",
        ]);
        let root = tempfile::tempdir().unwrap();
        let writable_root = root.path().join("repos");
        let writable_project = writable_root.join("project");
        let host_home = root.path().join("host-home");
        std::fs::create_dir_all(&writable_project).unwrap();
        std::fs::create_dir_all(&host_home).unwrap();

        crate::core::child_env::set_var("KRONN_IN_DOCKER", "1");
        crate::core::child_env::set_var("KRONN_REPOS_DIR", &writable_root);
        crate::core::child_env::remove_var("KRONN_EXTRA_REPOS");
        crate::core::child_env::set_var("KRONN_HOST_HOME", &host_home);

        let _bridge_env = EnvRestore::capture(&["KRONN_INTROSPECTION_PUBLIC_PATH"]);
        let bridge = root.path().join("disc-introspection-mcp.py");
        crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &bridge);
        let writable_db = project_sync_test_db(&writable_project);
        for _ in 0..2 {
            sync_project_with_report(&writable_db, "sync-project", "test-secret");
            let report = crate::db::projects::get_project(&writable_db, "sync-project")
                .unwrap()
                .unwrap()
                .mcp_sync_report
                .unwrap();
            assert_eq!(
                report.status,
                crate::models::ProjectMcpSyncStatus::MissingBridge
            );
            let detail = report.detail.unwrap();
            assert!(
                detail.contains("KRONN_INTROSPECTION_PUBLIC_PATH"),
                "{detail}"
            );
            assert!(detail.contains("disc-introspection-mcp.py"), "{detail}");
        }
        // Mounting the bridge clears the warning on the very next sync.
        std::fs::write(&bridge, "").unwrap();
        sync_project_with_report(&writable_db, "sync-project", "test-secret");
        let first = crate::db::projects::get_project(&writable_db, "sync-project")
            .unwrap()
            .unwrap()
            .mcp_sync_report
            .expect("first sync receipt");
        assert_eq!(first.status, crate::models::ProjectMcpSyncStatus::Written);

        sync_project_with_report(&writable_db, "sync-project", "test-secret");
        let second = crate::db::projects::get_project(&writable_db, "sync-project")
            .unwrap()
            .unwrap()
            .mcp_sync_report
            .expect("second sync receipt");
        assert_eq!(
            second.status,
            crate::models::ProjectMcpSyncStatus::Unchanged
        );

        let outside_project = root.path().join("outside/project");
        std::fs::create_dir_all(&outside_project).unwrap();
        let read_only_db = project_sync_test_db(&outside_project);
        sync_project_with_report(&read_only_db, "sync-project", "test-secret");
        let read_only = crate::db::projects::get_project(&read_only_db, "sync-project")
            .unwrap()
            .unwrap()
            .mcp_sync_report
            .expect("read-only sync receipt");
        assert_eq!(
            read_only.status,
            crate::models::ProjectMcpSyncStatus::ReadOnly
        );
        assert!(!outside_project.join(".mcp.json").exists());
        assert!(
            !host_home.join(".codex/config.toml").exists(),
            "project-only receipt sync must not reach the owned host fixture"
        );
    }

    const HOME_HOST_CONFIGS: [(&str, &str); 5] = [
        (
            ".copilot/mcp-config.json",
            "{\"mcpServers\":{\"user-copilot\":{\"command\":\"user-cmd\"}}}\n",
        ),
        (
            ".codex/config.toml",
            "model = \"o4\"\n\n[mcp_servers.user-codex]\ncommand = \"user-cmd\"\n",
        ),
        (
            ".claude.json",
            "{\"mcpServers\":{\"user-claude\":{\"command\":\"user-cmd\"}}}\n",
        ),
        (
            ".gemini/settings.json",
            "{\"mcpServers\":{\"user-gemini\":{\"command\":\"user-cmd\"}}}\n",
        ),
        (".vibe/config.toml", "active_model = \"user\"\n"),
    ];

    /// A scratch HOME holding a user's own CLI configs.
    fn fake_home_with_user_configs(root: &Path) -> std::path::PathBuf {
        let home = root.join("home");
        for (path, content) in HOME_HOST_CONFIGS {
            let file = home.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        }
        home
    }

    pub fn tree_digest(dir: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
        use sha2::Digest;
        let mut out = std::collections::BTreeMap::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(current) = stack.pop() {
            for entry in std::fs::read_dir(&current).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let digest = sha2::Sha256::digest(std::fs::read(&path).unwrap()).to_vec();
                    out.insert(path.strip_prefix(dir).unwrap().to_path_buf(), digest);
                }
            }
        }
        out
    }

    const HOST_SYNC_ENV: [&str; 6] = [
        "HOME",
        "KRONN_DATA_DIR",
        "KRONN_HOST_HOME",
        "KRONN_HOST_MCP_SYNC",
        "KRONN_IN_DOCKER",
        "KRONN_MCP_SECRET_REFERENCES",
    ];

    const ISOLATED_HOME_CHILD_ENV: &str = "KRONN_TEST_ISOLATED_HOME_CHILD";

    /// Runs in a child process: HOME is process-wide, and parallel tests that
    /// spawn real CLIs would otherwise write into the fake home meanwhile.
    #[test]
    fn an_isolated_data_dir_leaves_every_home_cli_config_byte_identical() {
        if std::env::var_os(ISOLATED_HOME_CHILD_ENV).is_some() {
            isolated_data_dir_leaves_home_untouched();
            return;
        }
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "core::mcp_scanner::host_sync_tests::an_isolated_data_dir_leaves_every_home_cli_config_byte_identical",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ISOLATED_HOME_CHILD_ENV, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "isolated-home child failed:\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&child.stderr),
        );
    }

    fn isolated_data_dir_leaves_home_untouched() {
        let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
        let root = tempfile::tempdir().unwrap();
        let home = fake_home_with_user_configs(root.path());
        let before = tree_digest(&home);
        assert_eq!(before.len(), HOME_HOST_CONFIGS.len());
        crate::core::child_env::set_var("HOME", &home);
        crate::core::child_env::set_var("KRONN_DATA_DIR", root.path().join("data"));
        for name in &HOST_SYNC_ENV[2..] {
            crate::core::child_env::remove_var(name);
        }
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();

        sync_global_cli_configs(&HostSyncScope::fixture(&home), &conn, "test-secret");
        sync_all_projects(&conn, "test-secret");

        assert_eq!(
            tree_digest(&home),
            before,
            "no file under HOME may change or appear"
        );
    }

    #[test]
    fn a_test_process_cannot_repoint_global_cli_configs_without_an_isolated_data_dir() {
        crate::core::test_mode::in_own_process(
            module_path!(),
            "a_test_process_cannot_repoint_global_cli_configs_without_an_isolated_data_dir",
            || {
                let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
                let root = tempfile::tempdir().unwrap();
                let home = fake_home_with_user_configs(root.path());
                let before = tree_digest(&home);
                crate::core::child_env::set_var("HOME", &home);
                for name in &HOST_SYNC_ENV[1..] {
                    crate::core::child_env::remove_var(name);
                }
                let conn = rusqlite::Connection::open_in_memory().unwrap();
                crate::db::migrations::run(&conn).unwrap();
                sync_all_projects(&conn, "test-secret");
                assert!(
                    tree_digest(&home) == before,
                    "global CLI files changed under test"
                );
                crate::core::child_env::set_var("KRONN_HOST_MCP_SYNC", "1");
                sync_affected_projects(&conn, &[], "test-secret");
                assert!(
                    tree_digest(&home) == before,
                    "an inherited switch enabled a test write"
                );
            },
        );
    }

    #[test]
    #[serial]
    fn the_default_instance_still_writes_and_keeps_the_user_servers() {
        let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
        let root = tempfile::tempdir().unwrap();
        let home = fake_home_with_user_configs(root.path());
        crate::core::child_env::set_var("HOME", &home);
        for name in &HOST_SYNC_ENV[1..] {
            crate::core::child_env::remove_var(name);
        }
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let read = |path: &str| std::fs::read_to_string(home.join(path)).unwrap();

        sync_global_cli_configs(&HostSyncScope::fixture(&home), &conn, "test-secret");
        let copilot: serde_json::Value =
            serde_json::from_str(&read(".copilot/mcp-config.json")).unwrap();
        assert!(
            copilot["mcpServers"].get("kronn-internal").is_some(),
            "{copilot}"
        );
        assert_eq!(copilot["mcpServers"]["user-copilot"]["command"], "user-cmd");
        let codex: toml::Table = read(".codex/config.toml").parse().unwrap();
        assert!(
            codex["mcp_servers"].get("kronn-internal").is_some(),
            "{codex}"
        );
        assert_eq!(
            codex["mcp_servers"]["user-codex"]["command"].as_str(),
            Some("user-cmd")
        );
        assert_eq!(codex["model"].as_str(), Some("o4"));

        // KRONN_DATA_DIR naming the platform default is the same instance.
        let default_dir = crate::core::config::default_config_dir().unwrap();
        crate::core::child_env::set_var("KRONN_DATA_DIR", &default_dir);
        std::fs::remove_file(home.join(".copilot/mcp-config.json")).unwrap();
        sync_global_cli_configs(&HostSyncScope::fixture(&home), &conn, "test-secret");
        assert!(read(".copilot/mcp-config.json").contains("kronn-internal"));
    }

    #[test]
    fn linked_checkout_cannot_supply_a_global_bridge() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(".git");
        let scripts = root.path().join("backend/scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let bridge = scripts.join("disc-introspection-mcp.py");
        std::fs::write(&bridge, "").unwrap();
        std::fs::create_dir(&marker).unwrap();
        assert!(!in_linked_checkout(&bridge));
        std::fs::remove_dir(&marker).unwrap();
        std::fs::write(marker, "gitdir: ../main/.git/worktrees/kt2355").unwrap();
        assert!(in_linked_checkout(&bridge));
        assert!(in_linked_checkout(&scripts));
    }

    #[test]
    #[serial]
    fn codex_github_sync_replaces_http_transport_with_stdio() {
        let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
        let root = tempfile::tempdir().unwrap();
        let home = fake_home_with_user_configs(root.path());
        crate::core::child_env::set_var("KRONN_HOST_HOME", &home);
        crate::core::child_env::remove_var("KRONN_IN_DOCKER");
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        let path = home.join(".codex/config.toml");
        std::fs::write(
            &path,
            r#"[mcp_servers.github]
url = "https://example.invalid/mcp"
bearer_token_env_var = "FAKE_TOKEN"
"#,
        )
        .unwrap();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        host_synced_server(&conn, "github");
        let secret = crate::core::crypto::generate_secret();
        crate::db::mcps::approve_every_launch(&conn, &secret).unwrap();
        run_host_sync_in_fixture(&home, &CodexSync, &conn, &secret);
        let doc: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
        let github = &doc["mcp_servers"]["github"];
        assert_eq!(
            github["command"].as_str(),
            std::env::current_exe().unwrap().to_str()
        );
        for key in ["url", "bearer_token_env_var", "type", "http_headers"] {
            assert!(
                github.get(key).is_none(),
                "unexpected transport field {key}"
            );
        }
    }

    fn host_synced_server(conn: &rusqlite::Connection, label: &str) {
        crate::db::mcps::upsert_server(
            conn,
            &crate::models::McpServer {
                id: format!("srv-{label}"),
                name: label.into(),
                description: String::new(),
                transport: crate::models::McpTransport::Stdio {
                    // Any binary present on the host; the sync only checks it exists.
                    command: std::env::current_exe()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    args: vec![],
                },
                source: crate::models::McpSource::Registry,
                api_spec: None,
            },
        )
        .unwrap();
        crate::db::mcps::insert_config(
            conn,
            &crate::models::McpConfig {
                id: format!("cfg-{label}"),
                server_id: format!("srv-{label}"),
                label: label.into(),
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
    }

    #[test]
    #[serial]
    fn codex_and_copilot_sync_never_remove_a_server_kronn_does_not_own() {
        let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
        let root = tempfile::tempdir().unwrap();
        let home = fake_home_with_user_configs(root.path());
        crate::core::child_env::set_var("KRONN_HOST_HOME", &home);
        crate::core::child_env::remove_var("KRONN_IN_DOCKER");
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        host_synced_server(&conn, "kronn-owned");
        // A valid key: the launch is approved under it.
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        crate::db::mcps::approve_every_launch(&conn, secret).unwrap();
        let codex_keys = || -> BTreeSet<String> {
            let doc: toml::Table = std::fs::read_to_string(home.join(".codex/config.toml"))
                .unwrap()
                .parse()
                .unwrap();
            doc["mcp_servers"]
                .as_table()
                .unwrap()
                .keys()
                .cloned()
                .collect()
        };
        let copilot_keys = || -> BTreeSet<String> {
            let doc: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(home.join(".copilot/mcp-config.json")).unwrap(),
            )
            .unwrap();
            doc["mcpServers"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect()
        };
        let set = |keys: &[&str]| keys.iter().map(|k| k.to_string()).collect::<BTreeSet<_>>();

        run_host_sync_in_fixture(&home, &CodexSync, &conn, secret);
        run_host_sync_in_fixture(&home, &CopilotSync, &conn, secret);
        assert_eq!(
            codex_keys(),
            set(&["kronn-internal", "kronn-owned", "user-codex"])
        );
        assert_eq!(
            copilot_keys(),
            set(&["kronn-internal", "kronn-owned", "user-copilot"])
        );

        // A user adds a server after the first sync; Kronn's own one is deleted.
        let codex_path = home.join(".codex/config.toml");
        let mut codex = std::fs::read_to_string(&codex_path).unwrap();
        codex.push_str("\n[mcp_servers.added-later]\ncommand = \"user-cmd\"\n");
        std::fs::write(&codex_path, codex).unwrap();
        let copilot_path = home.join(".copilot/mcp-config.json");
        let mut copilot: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&copilot_path).unwrap()).unwrap();
        copilot["mcpServers"]["added-later"] = serde_json::json!({"command": "user-cmd"});
        std::fs::write(&copilot_path, copilot.to_string()).unwrap();
        conn.execute("DELETE FROM mcp_configs WHERE id = 'cfg-kronn-owned'", [])
            .unwrap();

        run_host_sync_in_fixture(&home, &CodexSync, &conn, secret);
        run_host_sync_in_fixture(&home, &CopilotSync, &conn, secret);
        assert_eq!(
            codex_keys(),
            set(&["added-later", "kronn-internal", "user-codex"])
        );
        assert_eq!(
            copilot_keys(),
            set(&["added-later", "kronn-internal", "user-copilot"])
        );
        assert!(std::fs::read_to_string(&codex_path)
            .unwrap()
            .contains("model = \"o4\""));
    }

    #[test]
    fn merging_kronn_servers_keeps_hand_written_entries_with_or_without_kronn_mcps() {
        let hand = serde_json::json!({"command": "user-cmd"});
        let entry = McpServerEntry {
            command: Some("kronn-cmd".into()),
            args: Some(vec![]),
            url: None,
            env: HashMap::new(),
        };
        let owned: BTreeSet<String> =
            ["kronn-owned".to_string(), "kronn-internal".to_string()].into();
        let fresh_servers = || {
            let mut m = serde_json::Map::new();
            m.insert("user-copilot".into(), hand.clone());
            m.insert("kronn-owned".into(), serde_json::json!({"command": "old"}));
            m.insert(
                "kronn-internal".into(),
                serde_json::json!({"command": "old"}),
            );
            m
        };

        // With a Kronn MCP: the owned key is replaced, the hand-written one stays.
        let mut with = fresh_servers();
        let entries = HashMap::from([("kronn-owned".to_string(), entry)]);
        merge_owned_json_servers(&mut with, &owned, &entries);
        assert_eq!(with["user-copilot"], hand);
        assert_eq!(with["kronn-owned"]["command"], "kronn-cmd");
        assert!(!with.contains_key("kronn-internal"));

        // Without any Kronn MCP: owned keys vanish alone, the rest stays.
        let mut without = fresh_servers();
        merge_owned_json_servers(&mut without, &owned, &HashMap::new());
        assert_eq!(without.len(), 1);
        assert_eq!(without["user-copilot"], hand);
    }

    #[test]
    #[serial]
    fn host_sync_backs_up_the_user_file_once_and_never_deletes_it() {
        let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
        let root = tempfile::tempdir().unwrap();
        let home = fake_home_with_user_configs(root.path());
        crate::core::child_env::set_var("KRONN_HOST_HOME", &home);
        crate::core::child_env::remove_var("KRONN_IN_DOCKER");
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let originals = [
            (
                home.join(".copilot/mcp-config.json"),
                home.join(".copilot/mcp-config.json.kronn-backup.1"),
            ),
            (
                home.join(".codex/config.toml"),
                home.join(".codex/config.toml.kronn-backup.1"),
            ),
        ];
        let before: Vec<String> = originals
            .iter()
            .map(|(config, _)| std::fs::read_to_string(config).unwrap())
            .collect();

        run_host_sync_in_fixture(&home, &CopilotSync, &conn, "test-secret");
        run_host_sync_in_fixture(&home, &CodexSync, &conn, "test-secret");
        for ((config, backup), original) in originals.iter().zip(&before) {
            assert!(config.exists());
            assert_eq!(&std::fs::read_to_string(backup).unwrap(), original);
        }

        // Second sync: ownership state exists, so no further backup slot.
        run_host_sync_in_fixture(&home, &CopilotSync, &conn, "test-secret");
        run_host_sync_in_fixture(&home, &CodexSync, &conn, "test-secret");
        for (config, backup) in &originals {
            assert!(config.exists());
            assert!(!backup.with_extension("2").exists());
        }
    }

    fn db_entry(token: &str) -> McpJsonFile {
        McpJsonFile {
            mcp_servers: HashMap::from([(
                "db".to_string(),
                McpServerEntry {
                    command: Some("sh".into()),
                    args: Some(vec!["db-kt2333-mcp".into()]),
                    url: None,
                    env: HashMap::from([("TOKEN".to_string(), token.to_string())]),
                },
            )]),
        }
    }

    fn owned_db(dir: &Path, key: &str) -> Option<OwnedEntry> {
        owned_mcp_entries(&dir.to_string_lossy(), ".mcp.json", key)
            .unwrap()
            .get("db")
            .copied()
    }

    fn write_db(dir: &Path, token: &str, key: &str) {
        let path = dir.to_string_lossy();
        write_owned_mcp_json_keeping(&path, ".mcp.json", &db_entry(token), &BTreeSet::new(), key)
            .unwrap();
    }

    /// KT-2333 — an owned entry is Kronn's own only while it is on disk as
    /// Kronn wrote it, whatever the key order; any change is the user's.
    #[test]
    fn an_owned_entry_is_kronns_own_only_as_written() {
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        write_db(dir.path(), "T1-kt2333", &key);
        assert_eq!(owned_db(dir.path(), &key), Some(OwnedEntry::AsWritten));
        let file = dir.path().join(".mcp.json");
        let reordered = r#"{"mcpServers":{"db":{"env":{"TOKEN":"T1-kt2333"},"args":["db-kt2333-mcp"],"command":"sh"}}}"#;
        std::fs::write(&file, reordered).unwrap();
        assert_eq!(owned_db(dir.path(), &key), Some(OwnedEntry::AsWritten));
        std::fs::write(&file, reordered.replace("T1-kt2333", "T2-kt2333")).unwrap();
        assert_eq!(owned_db(dir.path(), &key), Some(OwnedEntry::Edited));
    }

    /// KT-2333 — the digest is keyed: another key never vouches for an entry,
    /// and the sidecar never holds a secret.
    #[test]
    fn an_entry_digest_vouches_only_under_its_own_key() {
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        write_db(dir.path(), "T1-kt2333", &key);
        let other = crate::core::crypto::generate_secret();
        assert_eq!(owned_db(dir.path(), &other), Some(OwnedEntry::Edited));
        let sidecar = std::fs::read_to_string(dir.path().join(MCP_OWNERSHIP_STATE)).unwrap();
        assert!(!sidecar.contains("T1-kt2333"), "{sidecar}");
    }

    /// KT-2333 — a sidecar older than its digests knows the name only; the
    /// next write records the digest.
    #[test]
    fn a_names_only_sidecar_reads_by_name_until_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        write_db(dir.path(), "T1-kt2333", &key);
        std::fs::write(
            dir.path().join(MCP_OWNERSHIP_STATE),
            r#"{"version":1,"files":{".mcp.json":["db"]}}"#,
        )
        .unwrap();
        assert_eq!(owned_db(dir.path(), &key), Some(OwnedEntry::NameOnly));
        write_db(dir.path(), "T1-kt2333", &key);
        assert_eq!(owned_db(dir.path(), &key), Some(OwnedEntry::AsWritten));
    }

    /// KT-2333 — an empty digest vouches for nothing, even under a key that
    /// does not parse (whose digest is empty too).
    #[test]
    fn an_empty_digest_never_vouches() {
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        write_db(dir.path(), "F2-kt2333", &key);
        std::fs::write(
            dir.path().join(MCP_OWNERSHIP_STATE),
            r#"{"version":1,"files":{".mcp.json":["db"]},"digests":{".mcp.json":{"db":""}}}"#,
        )
        .unwrap();
        assert_eq!(owned_db(dir.path(), &key), Some(OwnedEntry::Edited));
        assert_eq!(owned_db(dir.path(), "not-a-key"), Some(OwnedEntry::Edited));
    }

    /// KT-2333 — a plugin no CLI file holds (API only) never joins a name
    /// clash of the CLI files.
    #[test]
    fn an_api_only_plugin_never_joins_a_cli_name_clash() {
        use crate::models::{HostSyncMode, McpConfig, McpServer, McpSource};
        let server = |id: &str, transport: McpTransport| McpServer {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            transport,
            source: McpSource::Manual,
            api_spec: None,
        };
        let servers = [
            server(
                "stdio",
                McpTransport::Stdio {
                    command: "sh".into(),
                    args: vec![],
                },
            ),
            server("api", McpTransport::ApiOnly),
        ];
        let server_map: HashMap<String, &McpServer> =
            servers.iter().map(|s| (s.id.clone(), s)).collect();
        let config = |label: &str, server_id: &str| McpConfig {
            id: label.into(),
            server_id: server_id.into(),
            label: label.into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: true,
            include_general: false,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
        };
        let configs = [
            config("a b", "stdio"),
            config("a-b", "stdio"),
            config("A_B", "api"),
        ];
        assert_eq!(
            host_clashing_labels(&configs, &server_map),
            BTreeSet::from(["a b".to_string(), "a-b".to_string()])
        );
    }

    /// KT-2333 — an unreadable config keeps the Claude entry written for it,
    /// never another config's entry under its name.
    #[test]
    #[serial]
    fn claude_keeps_an_unreadable_configs_own_entry_only() {
        let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        crate::core::child_env::set_var("KRONN_HOST_HOME", &home);
        crate::core::child_env::remove_var("KRONN_IN_DOCKER");
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        host_synced_server(&conn, "db");
        let token = HashMap::from([("TOKEN".to_string(), "sealed-kt2333".to_string())]);
        let other_key = crate::core::crypto::generate_secret();
        conn.execute(
            "UPDATE mcp_configs SET env_keys_json = ?1, env_encrypted = ?2 WHERE id = 'cfg-db'",
            rusqlite::params![
                serde_json::to_string(&["TOKEN"]).unwrap(),
                crate::db::mcps::encrypt_env(&token, &other_key).unwrap()
            ],
        )
        .unwrap();
        let claude = home.join(".claude.json");
        let written_for = |config_id: &str| {
            let entry = serde_json::json!({
                "command": "sh",
                "env": { "TOKEN": format!("{config_id}-token") },
                "_kronn": { "managed": true, "config_id": config_id },
            });
            std::fs::write(
                &claude,
                serde_json::json!({ "mcpServers": { "db": entry } }).to_string(),
            )
            .unwrap();
        };
        let entry_after_sync = || {
            run_host_sync_in_fixture(
                &home,
                &ClaudeSync,
                &conn,
                &crate::core::crypto::generate_secret(),
            );
            let doc: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&claude).unwrap()).unwrap();
            doc["mcpServers"].get("db").cloned()
        };

        written_for("cfg-db");
        let kept = entry_after_sync().expect("its own entry is kept");
        assert_eq!(kept["env"]["TOKEN"], "cfg-db-token");
        written_for("cfg-gone");
        assert_eq!(entry_after_sync(), None, "another config's entry was kept");
    }

    /// KT-2333 — a name two plugins share is left out of the project file,
    /// yet the entry of the one whose env cannot be decrypted stays on disk.
    #[test]
    #[serial]
    fn a_name_clash_keeps_an_unreadable_configs_entry_on_disk() {
        let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
        crate::core::child_env::remove_var("KRONN_IN_DOCKER");
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        let dir = tempfile::tempdir().unwrap();
        let conn = project_sync_test_db(dir.path());
        let plugin = |id: &str, env_keys: Vec<String>, env_encrypted: String| {
            crate::db::mcps::upsert_server(
                &conn,
                &crate::models::McpServer {
                    id: format!("srv-{id}"),
                    name: id.into(),
                    description: String::new(),
                    transport: McpTransport::Stdio {
                        command: std::env::current_exe()
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                        args: vec![id.into()],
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
                    label: "db".into(),
                    env_keys,
                    env_encrypted,
                    args_override: None,
                    is_global: false,
                    include_general: false,
                    config_hash: format!("h-{id}"),
                    project_ids: vec!["sync-project".into()],
                    host_sync: crate::models::HostSyncMode::None,
                },
            )
            .unwrap();
        };
        let token = || {
            let doc: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap(),
            )
            .unwrap();
            doc["mcpServers"]["db"]["env"]["TOKEN"].clone()
        };
        let key = crate::core::crypto::generate_secret();
        let env = HashMap::from([("TOKEN".to_string(), "sealed-kt2333".to_string())]);
        plugin(
            "one",
            vec!["TOKEN".into()],
            crate::db::mcps::encrypt_env(&env, &key).unwrap(),
        );
        crate::db::mcps::approve_current_launch(&conn, "cfg-one", &key).unwrap();
        sync_project_mcps_to_disk(&conn, "sync-project", &key).unwrap();
        assert_eq!(token(), "sealed-kt2333");

        // Under another key `one` is unreadable; `two` shares its name.
        plugin("two", vec![], String::new());
        let other = crate::core::crypto::generate_secret();
        crate::db::mcps::approve_current_launch(&conn, "cfg-two", &other).unwrap();
        let clashes = sync_project_mcps_to_disk(&conn, "sync-project", &other).unwrap();
        assert_eq!(clashes, BTreeSet::from(["db".to_string()]));
        assert_eq!(
            token(),
            "sealed-kt2333",
            "a clash removed an unreadable config's entry"
        );
    }

    /// KT-2333 — an API-only plugin writes no file entry, so even unreadable
    /// it keeps none: a namesake's entry leaves with that namesake.
    #[test]
    #[serial]
    fn an_unreadable_api_only_plugin_keeps_no_entry_on_disk() {
        let _restore = EnvRestore::capture(&HOST_SYNC_ENV);
        crate::core::child_env::remove_var("KRONN_IN_DOCKER");
        crate::core::child_env::remove_var("KRONN_MCP_SECRET_REFERENCES");
        let dir = tempfile::tempdir().unwrap();
        let conn = project_sync_test_db(dir.path());
        let plugin = |id: &str, transport: McpTransport, env_keys: Vec<String>, env: String| {
            crate::db::mcps::upsert_server(
                &conn,
                &crate::models::McpServer {
                    id: format!("srv-{id}"),
                    name: id.into(),
                    description: String::new(),
                    transport,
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
                    label: "db".into(),
                    env_keys,
                    env_encrypted: env,
                    args_override: None,
                    is_global: false,
                    include_general: false,
                    config_hash: format!("h-{id}"),
                    project_ids: vec!["sync-project".into()],
                    host_sync: crate::models::HostSyncMode::None,
                },
            )
            .unwrap();
        };
        let entry = || {
            let doc: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap(),
            )
            .unwrap();
            doc["mcpServers"].get("db").cloned()
        };
        let key = crate::core::crypto::generate_secret();
        let command = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        plugin(
            "stdio",
            McpTransport::Stdio {
                command,
                args: vec!["stdio".into()],
            },
            vec![],
            String::new(),
        );
        crate::db::mcps::approve_current_launch(&conn, "cfg-stdio", &key).unwrap();
        sync_project_mcps_to_disk(&conn, "sync-project", &key).unwrap();
        assert!(entry().is_some());

        crate::db::mcps::unlink_config_project(&conn, "cfg-stdio", "sync-project").unwrap();
        let env = HashMap::from([("TOKEN".to_string(), "api-kt2333".to_string())]);
        let other = crate::core::crypto::generate_secret();
        plugin(
            "api",
            McpTransport::ApiOnly,
            vec!["TOKEN".into()],
            crate::db::mcps::encrypt_env(&env, &other).unwrap(),
        );
        sync_project_mcps_to_disk(&conn, "sync-project", &key).unwrap();
        assert_eq!(entry(), None, "an API-only plugin kept a removed entry");
    }

    /// Captured log output.
    #[derive(Clone, Default)]
    struct LogSink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for LogSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogSink {
        type Writer = LogSink;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// KT-1981 — a fresh install has no encryption key or project to report a
    /// failed sync on. The startup log must explain the missing Docker mount.
    #[test]
    #[serial]
    fn plugin_startup_warns_about_a_missing_docker_bridge_before_the_first_project() {
        let _restore = EnvRestore::capture(&["KRONN_IN_DOCKER", "KRONN_INTROSPECTION_PUBLIC_PATH"]);
        let dir = tempfile::tempdir().unwrap();
        let bridge = dir.path().join("disc-introspection-mcp.py");
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        crate::core::child_env::set_var("KRONN_IN_DOCKER", "1");
        crate::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &bridge);
        let warnings = || {
            let sink = LogSink::default();
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::WARN)
                .with_ansi(false)
                .with_writer(sink.clone())
                .finish();
            tracing::subscriber::with_default(subscriber, || prepare_plugins(&conn, None));
            let bytes = sink.0.lock().unwrap();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let log = warnings();
        assert!(log.contains("KRONN_INTROSPECTION_PUBLIC_PATH"), "{log}");
        assert!(log.contains("disc-introspection-mcp.py"), "{log}");
        assert!(!log.contains(dir.path().to_string_lossy().as_ref()));
        std::fs::write(&bridge, "").unwrap();
        assert!(!warnings().contains("KRONN_INTROSPECTION_PUBLIC_PATH"));
    }

    /// KT-2343 — the masked-command check is not linked into this crate's
    /// tests: host sync then looks no command up, and warns naming the plugin.
    #[test]
    fn without_the_masked_command_check_no_command_is_looked_up() {
        assert!(crate::core::uplink::linked::<crate::core::uplink::MaskedCommand>().is_none());
        let dir = tempfile::tempdir().unwrap();
        let conn = project_sync_test_db(dir.path());
        let command = "kronn-kt2343-unlinked-check";
        crate::db::mcps::upsert_server(
            &conn,
            &crate::models::McpServer {
                id: "srv-unlinked".into(),
                name: "unlinked".into(),
                description: String::new(),
                transport: McpTransport::Stdio {
                    command: command.into(),
                    args: vec![],
                },
                source: crate::models::McpSource::Manual,
                api_spec: None,
            },
        )
        .unwrap();
        crate::db::mcps::insert_config(
            &conn,
            &crate::models::McpConfig {
                id: "cfg-unlinked".into(),
                server_id: "srv-unlinked".into(),
                label: "unlinked".into(),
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
        let sink = LogSink::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(sink.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || warn_missing_host_binaries(&conn));
        let log = String::from_utf8_lossy(&sink.0.lock().unwrap()).into_owned();
        assert!(
            log.lines().any(|line| line.contains("WARN")
                && line.contains(
                    "Kronn could not tell whether the command of 'unlinked' holds a secret, \
                     so it did not look it up"
                )),
            "{log}"
        );
        assert!(!log.contains("not found on host PATH"), "looked up: {log}");
        assert!(!log.contains(command), "{log}");
    }
}

/// Identify the *same* stdio launch on both sides of host sync. Codex merges
/// per-turn overrides into its host config. Return only keys, never env values.
/// A stale entry, an ambiguous slug or a user-managed server is not a match.
pub(crate) fn synced_codex_project_keys(
    project: &str,
    file: &McpJsonFile,
) -> HashMap<String, String> {
    let owned_path = ownership_state_path(project);
    if refuse_project_symlink_chain(project, &owned_path, "MCP ownership state").is_err() {
        return HashMap::new();
    }
    let Some(owned) = std::fs::read(owned_path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<McpOwnershipState>(&raw).ok())
        .filter(|s| s.version == 1)
        .and_then(|mut s| s.files.remove(".mcp.json"))
    else {
        return HashMap::new();
    };
    let Some(home) = crate::core::child_env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| crate::core::child_env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")))
        .filter(|p| p.is_absolute())
    else {
        return HashMap::new();
    };
    let synced = load_owned_host_keys(&home.join(HOST_KRONN_STATE));
    if synced.is_empty() {
        return HashMap::new();
    }
    let Some(mut servers) = std::fs::read_to_string(home.join("config.toml"))
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
        .and_then(|mut t| t.remove("mcp_servers"))
    else {
        return HashMap::new();
    };
    let Some(servers) = servers.as_table_mut() else {
        return HashMap::new();
    };
    let mut keys = HashMap::new();
    let mut seen = BTreeSet::new();
    let mut clashes = BTreeSet::new();
    for label in file.mcp_servers.keys() {
        let key = slugify_label(label);
        if !seen.insert(key.clone()) {
            clashes.insert(key);
        }
    }
    for (label, entry) in &file.mcp_servers {
        let key = slugify_label(label);
        if key.is_empty()
            || key == "kronn-internal"
            || clashes.contains(&key)
            || !owned.contains(label)
            || !synced.contains(&key)
            || entry.url.is_some()
        {
            continue;
        }
        let Some(value) = servers.remove(&key) else {
            continue;
        };
        // Refuse additional host execution settings (e.g. a different cwd)
        // and preserve any manual tool policy.
        if !value.as_table().is_some_and(|t| {
            t.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "command" | "args" | "env" | "startup_timeout_sec" | "enabled"
                )
            })
        }) {
            continue;
        }
        let Ok(host) = value.try_into::<CodexMcpEntry>() else {
            continue;
        };
        if host.enabled
            && Some(&host.command) == entry.command.as_ref()
            && host.args == entry.args.as_deref().unwrap_or_default()
            && host.env == entry.env
        {
            keys.insert(label.clone(), key);
        }
    }
    keys
}
