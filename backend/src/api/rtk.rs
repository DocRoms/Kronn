//! RTK (Rust Token Killer) — activation and savings-readout endpoints.
//!
//! Detection lives in `core::rtk_detect` and flows through `AgentDetection`.
//! This module is the *mutating* and *external-read* surface: it spawns
//! `rtk init -g` to wire the user's agent configs, and reads `rtk gain
//! --format json` for the dashboard counter.
//!
//! RTK owns the agent config format, except for Codex and Gemini: there RTK
//! runs in a throwaway HOME and Kronn copies back only what it manages (see
//! `activate_codex_instructions`, `activate_gemini_instructions`).

use axum::Json;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use ts_rs::TS;

use crate::models::{AgentType, ApiErrorCode, ApiResponse};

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
///     --auto-patch`. Up to RTK 0.49 that flow only wrote AGENTS.md; since
///     0.50 it also registers a hook, so Kronn runs it in a throwaway HOME
///     (see `activate_codex_instructions`).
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

/// RTK's instruction file for Codex, referenced from `AGENTS.md`.
const CODEX_RTK_MD: &str = "RTK.md";

/// KT-2584 — sha256 of the files RTK 0.39.0 wrote (Kronn 0.15.4's image), so an
/// activation made then is still recognised as RTK's own after the upgrade.
const CODEX_RTK_MD_0_39_SHA256: &str =
    "49c368c302c6f63d089f4c1085b242fc50fe22ce5bc34dada6478083000e7c6f";
const GEMINI_MD_0_39_SHA256: &str =
    "9fe007d9d7ca790f35b48bd12099e1b3a1dae05caf296dba3ddbe2621ddb02dc";

fn sha256_hex(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// One RTK run, whatever started it.
struct RtkRun {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// What a Codex or Gemini activation or removal reports.
struct FilesOutcome {
    success: bool,
    stdout: String,
    stderr: String,
}

/// A private folder under the temporary directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("kronn-rtk-codex-{}", uuid::Uuid::new_v4()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&dir)
            .map_err(|error| format!("create {}: {error}", dir.display()))?;
        // One spelling of the folder (macOS links /var to /private/var), so the
        // paths RTK writes are the ones Kronn replaces.
        #[cfg(unix)]
        let dir = std::fs::canonicalize(&dir)
            .map_err(|error| format!("resolve {}: {error}", dir.display()))?;
        let scratch = Self(dir);
        for agent_dir in [".codex", ".gemini"] {
            std::fs::create_dir(scratch.0.join(agent_dir))
                .map_err(|error| format!("create {}/{agent_dir}: {error}", scratch.0.display()))?;
        }
        Ok(scratch)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `rtk` with every home it reads pointed at `scratch`: it writes nowhere else.
fn rtk_in_scratch(scratch: &Path, args: &[&str]) -> std::process::Command {
    let mut cmd = crate::core::cmd::sync_tool_cmd("rtk");
    cmd.args(args)
        .current_dir(scratch)
        .env("HOME", scratch)
        .env("USERPROFILE", scratch)
        .env("CODEX_HOME", scratch.join(".codex"))
        .env("XDG_CONFIG_HOME", scratch.join(".config"))
        .env("XDG_DATA_HOME", scratch.join(".local/share"))
        .env("RTK_TELEMETRY_DISABLED", "1")
        .stdin(std::process::Stdio::null());
    cmd
}

fn run_rtk_in_scratch(scratch: &Path, args: &[&str]) -> Result<RtkRun, String> {
    rtk_in_scratch(scratch, args)
        .output()
        .map(|out| RtkRun {
            success: out.status.success(),
            stdout: out.stdout,
            stderr: out.stderr,
        })
        .map_err(|error| format!("Failed to spawn rtk for Codex: {error}"))
}

/// The home whose `.codex` and `.gemini` Kronn edits: `HOME`, or on Windows
/// `USERPROFILE` when `HOME` gives none. Only an absolute path counts: another
/// would aim the files at the folder Kronn runs in.
fn agent_home(
    home: Option<std::ffi::OsString>,
    windows_profile: Option<std::ffi::OsString>,
) -> Result<PathBuf, String> {
    [home, windows_profile]
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .find(|path| path.is_absolute())
        .map(|path| without_end_slash(&path))
        .ok_or_else(|| {
            "no home folder: HOME is missing, empty or not an absolute path. Nothing changed."
                .to_string()
        })
}

/// `/home/me/` as `/home/me`: hook commands are compared as text.
fn without_end_slash(path: &Path) -> PathBuf {
    path.components().collect()
}

fn agent_home_from_env() -> Result<PathBuf, String> {
    let profile = if cfg!(windows) {
        crate::core::child_env::var_os("USERPROFILE")
    } else {
        None
    };
    agent_home(crate::core::child_env::var_os("HOME"), profile)
}

fn codex_reference(home: &Path) -> String {
    format!("@{}", home.join(".codex").join(CODEX_RTK_MD).display())
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| format!("{} is not UTF-8 text", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // A link whose target is missing is the user's, not an absent file.
            if std::fs::symlink_metadata(path).is_ok() {
                return Err(format!(
                    "{} is a link to a missing file: left as it is, nothing changed",
                    path.display()
                ));
            }
            Ok(None)
        }
        Err(error) => Err(format!("read {}: {error}", path.display())),
    }
}

/// One activation or removal at a time: each reads, then writes, several files.
static AGENT_FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Write, remove or leave `path`, so it reads `content` (`None`: absent).
fn set_file(path: &Path, content: Option<&str>) -> Result<(), String> {
    match content {
        Some(text) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("create {}: {error}", parent.display()))?;
            }
            // A dotfile that is a link stays one: its target is written.
            let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            crate::core::atomic_file::atomic_write_shared(&target, text)
        }
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("remove {}: {error}", path.display()))
            }
            _ => Ok(()),
        },
    }
}

/// Refuse to write over a file someone changed since Kronn read it.
fn unchanged_since(path: &Path, read: &Option<String>) -> Result<(), String> {
    if read_optional(path)? == *read {
        Ok(())
    } else {
        Err(format!(
            "{} changed while Kronn prepared it: nothing written",
            path.display()
        ))
    }
}

/// `AGENTS.md` with the reference to RTK.md: rewritten in place when it is
/// there (an older form included, e.g. the container's path), otherwise added
/// at the end as `\n@…\n`, which [`without_codex_reference`] takes off exactly.
fn with_codex_reference(content: &str, reference: &str, older: &[String]) -> String {
    let mut seen = false;
    let mut out = String::with_capacity(content.len() + reference.len() + 2);
    for line in content.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare.trim() == reference || older.iter().any(|old| bare.trim() == old) {
            if !seen {
                seen = true;
                out.push_str(reference);
                out.push_str(&line[bare.len()..]);
            }
            continue;
        }
        out.push_str(line);
    }
    if !seen {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(reference);
        out.push('\n');
    }
    out
}

fn holds_codex_reference(content: &str, references: &[String]) -> bool {
    content
        .lines()
        .any(|line| references.iter().any(|reference| line.trim() == reference))
}

/// `AGENTS.md` without the reference: the text it was added to, byte for byte,
/// when it is still the last line; else every line holding it is dropped. An
/// empty result stays an empty file: the file itself is the user's.
fn without_codex_reference(content: &str, references: &[String]) -> String {
    let mut rest = content.to_string();
    if let Some(added) = references
        .iter()
        .find_map(|reference| rest.strip_suffix(&format!("\n{reference}\n")))
    {
        rest = added.to_string();
    }
    let kept: String = rest
        .split_inclusive('\n')
        .filter(|line| {
            let bare = line.trim_end_matches(['\n', '\r']).trim();
            !references.iter().any(|reference| bare == reference)
        })
        .collect();
    kept
}

/// RTK.md as this `rtk` writes it for Codex, from a run in a throwaway HOME,
/// with RTK's report. `None` when RTK failed: its report says why.
fn managed_rtk_md(
    home: &Path,
    run: impl FnOnce(&Path) -> Result<RtkRun, String>,
) -> Result<(FilesOutcome, Option<String>), String> {
    let scratch = Scratch::new()?;
    let scratch_path = scratch.0.display().to_string();
    let rtk = run(&scratch.0)?;
    let shown = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes).replace(&scratch_path, &home.display().to_string())
    };
    let outcome = FilesOutcome {
        success: rtk.success,
        stdout: shown(&rtk.stdout),
        stderr: shown(&rtk.stderr),
    };
    if !outcome.success {
        return Ok((outcome, None));
    }
    let rtk_md = read_optional(&scratch.0.join(".codex").join(CODEX_RTK_MD))?
        .ok_or_else(|| "rtk wrote no RTK.md for Codex: nothing written".to_string())?;
    if rtk_md.contains(&scratch_path) {
        return Err("RTK.md names the temporary folder RTK ran in: nothing written".to_string());
    }
    Ok((outcome, Some(rtk_md)))
}

/// KT-2584 — Codex runs RTK's hook (`rtk hook codex`, written since RTK 0.50)
/// with whichever `rtk` its own PATH finds, which Kronn cannot vouch for: in
/// Docker it is the host's, and one older than 0.50 exits 2, which Codex reads
/// as « block » for every shell call. So `rtk init --codex` runs only in a
/// throwaway HOME; Kronn copies back RTK.md and adds its reference to
/// AGENTS.md, as RTK 0.39 did, and never reads or writes the user's hooks.
/// An RTK.md already there and different is someone else's: left alone.
fn activate_codex_instructions(
    home: &Path,
    reference_home: &Path,
    run: impl FnOnce(&Path) -> Result<RtkRun, String>,
) -> Result<FilesOutcome, String> {
    let agents_path = home.join(".codex/AGENTS.md");
    let rtk_md_path = home.join(".codex").join(CODEX_RTK_MD);
    let agents_before = read_optional(&agents_path)?;
    let rtk_md_before = read_optional(&rtk_md_path)?;

    let (outcome, rtk_md) = managed_rtk_md(home, run)?;
    let Some(rtk_md) = rtk_md else {
        return Ok(outcome);
    };
    let reference = codex_reference(reference_home);
    let older: Vec<String> = [codex_reference(home)]
        .into_iter()
        .filter(|old| *old != reference)
        .collect();
    let all_forms: Vec<String> = std::iter::once(reference.clone())
        .chain(older.iter().cloned())
        .collect();
    // 0.39's text counts as RTK's only for the very file AGENTS.md names.
    let referenced = agents_before
        .as_deref()
        .is_some_and(|content| holds_codex_reference(content, &all_forms));
    let replaces_0_39 = referenced
        && rtk_md_before
            .as_deref()
            .is_some_and(|existing| sha256_hex(existing) == CODEX_RTK_MD_0_39_SHA256);
    if !replaces_0_39
        && rtk_md_before
            .as_ref()
            .is_some_and(|existing| *existing != rtk_md)
    {
        return Ok(FilesOutcome {
            success: false,
            stdout: String::new(),
            stderr: format!(
                "{} already exists and is not the RTK.md this rtk writes: left as it is, \
                 nothing changed. Move it aside, then activate again.",
                rtk_md_path.display()
            ),
        });
    }
    let agents = with_codex_reference(agents_before.as_deref().unwrap_or(""), &reference, &older);

    unchanged_since(&agents_path, &agents_before)?;
    unchanged_since(&rtk_md_path, &rtk_md_before)?;
    // RTK.md first: the reference never points at a missing file.
    if rtk_md_before.as_deref() != Some(rtk_md.as_str()) {
        set_file(&rtk_md_path, Some(&rtk_md))?;
    }
    if agents_before.as_deref() != Some(agents.as_str()) {
        if let Err(error) = set_file(&agents_path, Some(&agents)) {
            let _ = set_file(&rtk_md_path, rtk_md_before.as_deref());
            return Err(error);
        }
    }
    Ok(outcome)
}

/// The inverse of [`activate_codex_instructions`]: the reference leaves
/// AGENTS.md, and RTK.md goes only when it is exactly what this `rtk` writes
/// and AGENTS.md referenced it; otherwise it is kept and the answer says why.
/// RTK's own `--uninstall` never runs here: it would take the user's hooks too
/// and leaves AGENTS.md short of its last newline.
fn remove_codex_instructions(
    home: &Path,
    reference_home: &Path,
    run: impl FnOnce(&Path) -> Result<RtkRun, String>,
) -> Result<FilesOutcome, String> {
    let agents_path = home.join(".codex/AGENTS.md");
    let rtk_md_path = home.join(".codex").join(CODEX_RTK_MD);
    let agents_before = read_optional(&agents_path)?;
    let rtk_md_before = read_optional(&rtk_md_path)?;

    let mut references = vec![codex_reference(reference_home)];
    if codex_reference(home) != references[0] {
        references.push(codex_reference(home));
    }
    let referenced = agents_before
        .as_deref()
        .is_some_and(|content| holds_codex_reference(content, &references));
    let agents = agents_before
        .as_deref()
        .map(|content| without_codex_reference(content, &references));

    let mut kept = None;
    let mut remove_rtk_md = false;
    if let Some(existing) = &rtk_md_before {
        kept = if !referenced {
            Some("AGENTS.md does not reference it".to_string())
        } else if sha256_hex(existing) == CODEX_RTK_MD_0_39_SHA256 {
            remove_rtk_md = true;
            None
        } else {
            // Without RTK's own to compare, nothing goes: once the reference is
            // gone, a retry could no longer tell that RTK.md is RTK's.
            let expected = match managed_rtk_md(home, run) {
                Ok((_, Some(expected))) => expected,
                Ok((outcome, None)) => {
                    return Ok(FilesOutcome {
                        success: false,
                        stdout: outcome.stdout,
                        stderr: format!(
                            "rtk could not write its own RTK.md to compare, nothing removed: {}",
                            outcome.stderr.trim()
                        ),
                    })
                }
                Err(error) => return Err(error),
            };
            if expected == *existing {
                remove_rtk_md = true;
                None
            } else {
                Some("it is not the RTK.md this rtk writes".to_string())
            }
        };
    }

    unchanged_since(&agents_path, &agents_before)?;
    unchanged_since(&rtk_md_path, &rtk_md_before)?;
    // The reference first: it never points at a missing file.
    if agents != agents_before {
        set_file(&agents_path, agents.as_deref())?;
    }
    if remove_rtk_md {
        if let Err(error) = set_file(&rtk_md_path, None) {
            let _ = set_file(&agents_path, agents_before.as_deref());
            return Err(error);
        }
    }
    let mut stdout = format!(
        "RTK instructions removed for Codex: the reference in {}",
        agents_path.display()
    );
    match (&kept, remove_rtk_md) {
        (Some(why), _) => stdout.push_str(&format!("; {} kept: {why}", rtk_md_path.display())),
        (None, true) => stdout.push_str(&format!(", {}", rtk_md_path.display())),
        (None, false) => {}
    }
    stdout.push('\n');
    Ok(FilesOutcome {
        success: true,
        stdout,
        stderr: String::new(),
    })
}

/// The home the copied files name paths under: the host's inside Docker, where
/// `~/.codex` and `~/.gemini` are the host's folders, mounted (the entrypoint
/// links the host's home to the container's, so the path resolves in both).
fn codex_reference_home(home: &Path, host_home: Option<&Path>) -> PathBuf {
    host_home
        .filter(|path| path.is_absolute() && *path != home)
        .map_or_else(|| home.to_path_buf(), without_end_slash)
}

/// The files `rtk init -g --gemini` writes under `~/.gemini`.
const GEMINI_MD: &str = "GEMINI.md";
const GEMINI_HOOK: &str = "hooks/rtk-hook-gemini.sh";
const GEMINI_HOOK_SUM: &str = "hooks/.rtk-hook.sha256";
const GEMINI_SETTINGS: &str = "settings.json";

/// JSON in its own key order, for a file Kronn edits in place (Gemini's
/// settings.json): read through `serde_json::Value` its keys would be sorted.
#[derive(Debug, Clone, PartialEq)]
enum OrderedJson {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<OrderedJson>),
    Object(Vec<(String, OrderedJson)>),
}

impl<'de> Deserialize<'de> for OrderedJson {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = OrderedJson;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<OrderedJson, E> {
                Ok(OrderedJson::Null)
            }
            fn visit_bool<E>(self, value: bool) -> Result<OrderedJson, E> {
                Ok(OrderedJson::Bool(value))
            }
            fn visit_i64<E>(self, value: i64) -> Result<OrderedJson, E> {
                Ok(OrderedJson::Number(value.into()))
            }
            fn visit_u64<E>(self, value: u64) -> Result<OrderedJson, E> {
                Ok(OrderedJson::Number(value.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<OrderedJson, E> {
                serde_json::Number::from_f64(value)
                    .map(OrderedJson::Number)
                    .ok_or_else(|| E::custom("a number JSON cannot hold"))
            }
            fn visit_str<E>(self, value: &str) -> Result<OrderedJson, E> {
                Ok(OrderedJson::String(value.to_string()))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<OrderedJson, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(OrderedJson::Array(items))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<OrderedJson, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry::<String, OrderedJson>()? {
                    entries.push(entry);
                }
                Ok(OrderedJson::Object(entries))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

impl OrderedJson {
    /// The layout Gemini CLI and RTK write (two-space indent), so a file in
    /// that layout reads back byte for byte once Kronn's entry is gone again.
    fn pretty(&self) -> String {
        let mut out = String::new();
        self.write_pretty(&mut out, 0);
        out
    }

    fn write_pretty(&self, out: &mut String, depth: usize) {
        let pad = |out: &mut String, depth: usize| out.push_str(&"  ".repeat(depth));
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Self::Number(value) => out.push_str(&value.to_string()),
            Self::String(value) => {
                out.push_str(&serde_json::Value::from(value.as_str()).to_string())
            }
            Self::Array(items) if items.is_empty() => out.push_str("[]"),
            Self::Object(entries) if entries.is_empty() => out.push_str("{}"),
            Self::Array(items) => {
                out.push_str("[\n");
                for (index, item) in items.iter().enumerate() {
                    pad(out, depth + 1);
                    item.write_pretty(out, depth + 1);
                    out.push_str(if index + 1 < items.len() { ",\n" } else { "\n" });
                }
                pad(out, depth);
                out.push(']');
            }
            Self::Object(entries) => {
                out.push_str("{\n");
                for (index, (key, value)) in entries.iter().enumerate() {
                    pad(out, depth + 1);
                    out.push_str(&serde_json::Value::from(key.as_str()).to_string());
                    out.push_str(": ");
                    value.write_pretty(out, depth + 1);
                    out.push_str(if index + 1 < entries.len() {
                        ",\n"
                    } else {
                        "\n"
                    });
                }
                pad(out, depth);
                out.push('}');
            }
        }
    }

    fn to_value(&self) -> serde_json::Value {
        match self {
            Self::Null => serde_json::Value::Null,
            Self::Bool(value) => serde_json::Value::Bool(*value),
            Self::Number(value) => serde_json::Value::Number(value.clone()),
            Self::String(value) => serde_json::Value::String(value.clone()),
            Self::Array(items) => items.iter().map(Self::to_value).collect(),
            Self::Object(entries) => serde_json::Value::Object(
                entries
                    .iter()
                    .map(|(key, value)| (key.clone(), value.to_value()))
                    .collect(),
            ),
        }
    }

    /// The hook entries of a hook group (its `hooks` list); none otherwise.
    fn hook_entries(&self) -> &[OrderedJson] {
        match self {
            Self::Object(entries) => match entries.iter().find(|(name, _)| name == "hooks") {
                Some((_, Self::Array(items))) => items,
                _ => &[],
            },
            _ => &[],
        }
    }

    /// The command of a hook entry.
    fn command(&self) -> Option<&str> {
        match self {
            Self::Object(fields) => fields.iter().find_map(|(name, value)| match value {
                Self::String(command) if name == "command" => Some(command.as_str()),
                _ => None,
            }),
            _ => None,
        }
    }

    /// True when both are one hook group but for their entries: same matcher,
    /// same other fields. RTK's entry is told by its command inside such a
    /// group, whatever else the user set on it (a timeout, say).
    fn same_group(&self, group: &OrderedJson) -> bool {
        !group.hook_entries().is_empty() && self.without_hooks() == group.without_hooks()
    }

    /// True when this hook group already runs every command of `group`.
    fn runs_commands_of(&self, group: &OrderedJson) -> bool {
        self.same_group(group)
            && group.hook_entries().iter().all(|wanted| {
                wanted.command().is_some()
                    && self
                        .hook_entries()
                        .iter()
                        .any(|held| held.command() == wanted.command())
            })
    }

    fn without_hooks(&self) -> serde_json::Value {
        let mut value = self.to_value();
        if let serde_json::Value::Object(fields) = &mut value {
            fields.remove("hooks");
        }
        value
    }

    fn field_mut(&mut self, key: &str) -> Option<&mut OrderedJson> {
        match self {
            Self::Object(entries) => entries
                .iter_mut()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// The field `key`, added last when missing.
    fn field_or_insert(&mut self, key: &str, empty: OrderedJson) -> Option<&mut OrderedJson> {
        let Self::Object(entries) = self else {
            return None;
        };
        if !entries.iter().any(|(name, _)| name == key) {
            entries.push((key.to_string(), empty));
        }
        self.field_mut(key)
    }

    fn remove_field(&mut self, key: &str) {
        if let Self::Object(entries) = self {
            entries.retain(|(name, _)| name != key);
        }
    }

    fn replace_in_strings(&mut self, from: &str, to: &str) {
        match self {
            Self::String(value) => *value = value.replace(from, to),
            Self::Array(items) => items
                .iter_mut()
                .for_each(|item| item.replace_in_strings(from, to)),
            Self::Object(entries) => entries
                .iter_mut()
                .for_each(|(_, value)| value.replace_in_strings(from, to)),
            _ => {}
        }
    }
}

fn parse_ordered(text: &str, path: &Path) -> Result<OrderedJson, String> {
    serde_json::from_str(text).map_err(|error| format!("{} is not JSON: {error}", path.display()))
}

/// The JSON text of `value`, ending like `like` did (with or without `\n`).
fn ordered_text(value: &OrderedJson, like: Option<&str>) -> String {
    let mut text = value.pretty();
    if like.is_some_and(|old| old.ends_with('\n')) {
        text.push('\n');
    }
    text
}

/// RTK's hook groups, event by event, out of the settings.json it wrote in
/// `scratch`, naming the hook script under `home` instead.
fn gemini_groups(settings: &OrderedJson, scratch: &str, home: &str) -> Vec<(String, OrderedJson)> {
    let mut settings = settings.clone();
    settings.replace_in_strings(scratch, home);
    let Some(OrderedJson::Object(events)) = settings.field_mut("hooks").cloned() else {
        return Vec::new();
    };
    events
        .into_iter()
        .flat_map(|(event, groups)| match groups {
            OrderedJson::Array(groups) => groups
                .into_iter()
                .map(|group| (event.clone(), group))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect()
}

/// `settings` with RTK's groups. RTK's group counts even with a hook or an
/// option the user added to it; in an older form of it (the container's path)
/// RTK's commands are replaced where they stand; a missing group is added last.
/// False when nothing changed.
fn with_gemini_groups(
    settings: &mut OrderedJson,
    groups: &[(String, OrderedJson)],
    older: &[(String, OrderedJson)],
) -> Result<bool, String> {
    let Some(hooks) = settings.field_or_insert("hooks", OrderedJson::Object(Vec::new())) else {
        return Err("Gemini's settings.json is not a JSON object".to_string());
    };
    let mut changed = false;
    for (index, (event, group)) in groups.iter().enumerate() {
        let Some(OrderedJson::Array(list)) =
            hooks.field_or_insert(event, OrderedJson::Array(Vec::new()))
        else {
            return Err(format!(
                "Gemini's settings.json `hooks.{event}` is not a list"
            ));
        };
        if list.iter().any(|item| item.runs_commands_of(group)) {
            continue;
        }
        changed = true;
        let old = older.get(index).map(|(_, old)| old);
        let moved = old.and_then(|old| {
            list.iter()
                .position(|item| item.runs_commands_of(old))
                .map(|position| (old, position))
        });
        let Some((old, position)) = moved else {
            list.push(group.clone());
            continue;
        };
        // Only the command changes: the user's options and hooks stay.
        for (from, to) in old.hook_entries().iter().zip(group.hook_entries()) {
            let (Some(from), Some(to)) = (from.command(), to.command()) else {
                continue;
            };
            let Some(OrderedJson::Array(items)) = list[position].field_mut("hooks") else {
                continue;
            };
            for item in items.iter_mut().filter(|item| item.command() == Some(from)) {
                if let Some(command) = item.field_mut("command") {
                    *command = OrderedJson::String(to.to_string());
                }
            }
        }
    }
    // Any other older form would run the hook a second time. A command without
    // a path reads the same in both forms: it is the current one.
    let outdated: Vec<_> = older
        .iter()
        .filter(|(event, old)| {
            !groups
                .iter()
                .any(|(name, group)| name == event && group.runs_commands_of(old))
        })
        .cloned()
        .collect();
    changed |= without_gemini_groups(settings, &outdated);
    if !changed {
        // Nothing to add: leave no empty container behind either.
        drop_empty_hooks(settings, groups);
    }
    Ok(changed)
}

/// `settings` without RTK's groups, in any of their forms. From RTK's group
/// the user added a hook to, only RTK's entries leave; a group with another
/// matcher is the user's and stays as it is. A list or `hooks` emptied by
/// that goes too. False when there was nothing to take.
fn without_gemini_groups(settings: &mut OrderedJson, groups: &[(String, OrderedJson)]) -> bool {
    let Some(hooks) = settings.field_mut("hooks") else {
        return false;
    };
    let mut changed = false;
    for (event, group) in groups {
        let rtks = |entry: &OrderedJson| {
            entry.command().is_some()
                && group
                    .hook_entries()
                    .iter()
                    .any(|rtk| rtk.command() == entry.command())
        };
        if let Some(OrderedJson::Array(list)) = hooks.field_mut(event) {
            list.retain_mut(|item| {
                if !item.same_group(group) {
                    return true;
                }
                let Some(OrderedJson::Array(held)) = item.field_mut("hooks") else {
                    return true;
                };
                let before = held.len();
                held.retain(|entry| !rtks(entry));
                changed |= held.len() != before;
                held.len() == before || !held.is_empty()
            });
        }
    }
    if changed {
        drop_empty_hooks(settings, groups);
    }
    changed
}

fn drop_empty_hooks(settings: &mut OrderedJson, groups: &[(String, OrderedJson)]) {
    let Some(hooks) = settings.field_mut("hooks") else {
        return;
    };
    for (event, _) in groups {
        if matches!(hooks.field_mut(event), Some(OrderedJson::Array(list)) if list.is_empty()) {
            hooks.remove_field(event);
        }
    }
    if matches!(hooks, OrderedJson::Object(entries) if entries.is_empty()) {
        settings.remove_field("hooks");
    }
}

/// A file as RTK wrote it in the throwaway HOME: its text and its mode.
struct WrittenByRtk {
    text: String,
    mode: Option<u32>,
}

fn written_by_rtk(path: &Path, scratch: &str) -> Result<WrittenByRtk, String> {
    let text = read_optional(path)?
        .ok_or_else(|| format!("rtk wrote no {}: nothing written", path.display()))?;
    if text.contains(scratch) {
        return Err(format!(
            "{} names the temporary folder RTK ran in: nothing written",
            path.display()
        ));
    }
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .ok()
            .map(|meta| meta.permissions().mode() & 0o777)
    };
    #[cfg(not(unix))]
    let mode = None;
    Ok(WrittenByRtk { text, mode })
}

/// Write `file` at `path` with RTK's mode (the hook script must stay executable).
fn put_written(path: &Path, file: &WrittenByRtk) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    set_file(path, Some(&file.text))?;
    #[cfg(unix)]
    if let Some(mode) = file.mode {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|error| format!("set the mode of {}: {error}", path.display()))?;
    }
    Ok(())
}

/// What RTK writes for Gemini, from a run in a throwaway HOME, with its hook
/// groups named under `home` and, when it differs, under `older_home`.
struct GeminiByRtk {
    gemini_md: WrittenByRtk,
    hook: WrittenByRtk,
    hook_sum: WrittenByRtk,
    groups: Vec<(String, OrderedJson)>,
    older_groups: Vec<(String, OrderedJson)>,
}

fn gemini_by_rtk(
    home: &Path,
    reference_home: &Path,
    run: impl FnOnce(&Path) -> Result<RtkRun, String>,
) -> Result<(FilesOutcome, Option<GeminiByRtk>), String> {
    let scratch = Scratch::new()?;
    let scratch_path = scratch.0.display().to_string();
    let rtk = run(&scratch.0)?;
    let shown = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes).replace(&scratch_path, &home.display().to_string())
    };
    let outcome = FilesOutcome {
        success: rtk.success,
        stdout: shown(&rtk.stdout),
        stderr: shown(&rtk.stderr),
    };
    if !outcome.success {
        return Ok((outcome, None));
    }
    let dir = scratch.0.join(".gemini");
    let settings_path = dir.join(GEMINI_SETTINGS);
    let settings = parse_ordered(
        &read_optional(&settings_path)?.unwrap_or_else(|| "{}".to_string()),
        &settings_path,
    )?;
    let reference = reference_home.display().to_string();
    let groups = gemini_groups(&settings, &scratch_path, &reference);
    let older_groups = if reference_home == home {
        Vec::new()
    } else {
        gemini_groups(&settings, &scratch_path, &home.display().to_string())
    };
    if groups.is_empty() {
        return Err("rtk registered no Gemini hook: nothing written".to_string());
    }
    let folder = scratch.0.file_name().unwrap_or_default().to_string_lossy();
    if groups
        .iter()
        .chain(&older_groups)
        .any(|(_, group)| group.pretty().contains(folder.as_ref()))
    {
        return Err(
            "rtk's Gemini hook names the temporary folder RTK ran in: nothing written".to_string(),
        );
    }
    let by_rtk = GeminiByRtk {
        gemini_md: written_by_rtk(&dir.join(GEMINI_MD), &scratch_path)?,
        hook: written_by_rtk(&dir.join(GEMINI_HOOK), &scratch_path)?,
        hook_sum: written_by_rtk(&dir.join(GEMINI_HOOK_SUM), &scratch_path)?,
        groups,
        older_groups,
    };
    Ok((outcome, Some(by_rtk)))
}

/// A file as it was before Kronn changed it: its text, its mode and, when it
/// was a link, what it pointed to.
struct Was {
    path: PathBuf,
    link: Option<PathBuf>,
    text: Option<String>,
    mode: Option<u32>,
}

impl Was {
    fn new(path: &Path, text: &Option<String>) -> Self {
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::symlink_metadata(path)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|meta| meta.permissions().mode() & 0o777)
        };
        #[cfg(not(unix))]
        let mode = None;
        Self {
            path: path.to_path_buf(),
            link: std::fs::read_link(path).ok(),
            text: text.clone(),
            mode,
        }
    }
}

/// Restore every file in `written` to what it was before, newest first. A
/// removed file gets its mode back: the hook script must stay executable.
fn roll_back(written: &[Was]) {
    for was in written.iter().rev() {
        // A removed link comes back as one; its target was never touched.
        #[cfg(unix)]
        if let Some(target) = &was.link {
            if std::os::unix::fs::symlink(target, &was.path).is_ok() {
                continue;
            }
        }
        let restored = set_file(&was.path, was.text.as_deref());
        #[cfg(unix)]
        if let (Ok(()), Some(_), Some(mode)) = (restored, &was.text, was.mode) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&was.path, std::fs::Permissions::from_mode(mode));
        }
        #[cfg(not(unix))]
        let _ = (restored, was.mode, &was.link);
    }
}

/// Apply each `(path, before, after)` in order with `set`; the first failure
/// puts back every file already touched.
fn set_files_or_roll_back(
    changes: &[(&PathBuf, &Option<String>, Option<String>)],
    mut set: impl FnMut(&Path, Option<&str>) -> Result<(), String>,
) -> Result<(), String> {
    let mut written = Vec::new();
    for (path, before, after) in changes {
        written.push(Was::new(path, before));
        if let Err(error) = set(path, after.as_deref()) {
            roll_back(&written);
            return Err(error);
        }
    }
    Ok(())
}

/// KT-2584 — RTK (0.39 and 1.4 alike) replaces `~/.gemini/GEMINI.md` on
/// install and deletes it on removal, the user's own one included. So `rtk
/// init --gemini` runs in a throwaway HOME too. Kronn brings back RTK's hook
/// (`rtk hook gemini`, the same script 0.39 wrote, named under the host's home
/// inside Docker), merges its entry into settings.json and writes GEMINI.md
/// only when it is absent or RTK's own (this version's or 0.39's): a GEMINI.md
/// of the user's is kept, and the hook alone is installed.
fn activate_gemini_instructions(
    home: &Path,
    reference_home: &Path,
    run: impl FnOnce(&Path) -> Result<RtkRun, String>,
) -> Result<FilesOutcome, String> {
    let dir = home.join(".gemini");
    let paths = [GEMINI_HOOK, GEMINI_HOOK_SUM, GEMINI_MD, GEMINI_SETTINGS].map(|rel| dir.join(rel));
    let before = paths
        .iter()
        .map(|path| read_optional(path))
        .collect::<Result<Vec<_>, _>>()?;
    let [hook_path, sum_path, md_path, settings_path] = &paths;
    let [hook_before, sum_before, md_before, settings_before] = &before[..] else {
        unreachable!("four paths, four reads");
    };

    let (mut outcome, by_rtk) = gemini_by_rtk(home, reference_home, run)?;
    let Some(by_rtk) = by_rtk else {
        return Ok(outcome);
    };
    for (path, existing, rtk) in [
        (hook_path, hook_before, &by_rtk.hook),
        (sum_path, sum_before, &by_rtk.hook_sum),
    ] {
        if existing.as_ref().is_some_and(|text| *text != rtk.text) {
            return Ok(FilesOutcome {
                success: false,
                stdout: String::new(),
                stderr: format!(
                    "{} already exists and is not the one this rtk writes: left as it is, \
                     nothing changed. Move it aside, then activate again.",
                    path.display()
                ),
            });
        }
    }
    let md_is_rtks = md_before.as_deref().is_none_or(|text| {
        *text == by_rtk.gemini_md.text || sha256_hex(text) == GEMINI_MD_0_39_SHA256
    });
    let mut settings = parse_ordered(settings_before.as_deref().unwrap_or("{}"), settings_path)?;
    let settings_changed = with_gemini_groups(&mut settings, &by_rtk.groups, &by_rtk.older_groups)?;

    for (path, read) in paths.iter().zip(&before) {
        unchanged_since(path, read)?;
    }
    // The hook script before the entry naming it.
    let mut written = Vec::new();
    let mut plan: Vec<(&PathBuf, Option<&WrittenByRtk>, Option<String>)> = Vec::new();
    // A script linked elsewhere is the user's file: said, never re-moded.
    #[cfg(unix)]
    if std::fs::read_link(hook_path).is_ok() {
        use std::os::unix::fs::PermissionsExt;
        let runs = std::fs::metadata(hook_path)
            .is_ok_and(|target| target.permissions().mode() & 0o111 != 0);
        if !runs {
            return Err(format!(
                "{} is a link to a file that is not executable: nothing changed. \
                 Make that file executable, then activate again.",
                hook_path.display()
            ));
        }
    }
    // RTK's script, there but not executable, runs nothing: written again.
    let hook_not_executable = Was::new(hook_path, hook_before)
        .mode
        .is_some_and(|mode| mode & 0o111 == 0);
    if hook_before.is_none() || hook_not_executable {
        plan.push((hook_path, Some(&by_rtk.hook), None));
    }
    if sum_before.is_none() {
        plan.push((sum_path, Some(&by_rtk.hook_sum), None));
    }
    if md_is_rtks && md_before.as_deref() != Some(by_rtk.gemini_md.text.as_str()) {
        plan.push((md_path, Some(&by_rtk.gemini_md), None));
    }
    if settings_changed {
        plan.push((
            settings_path,
            None,
            Some(ordered_text(&settings, settings_before.as_deref())),
        ));
    }
    for (path, file, text) in plan {
        let index = paths.iter().position(|known| known == path).unwrap_or(0);
        written.push(Was::new(path, &before[index]));
        let result = match (file, text) {
            (Some(file), _) => put_written(path, file),
            (None, Some(text)) => set_file(path, Some(&text)),
            (None, None) => Ok(()),
        };
        if let Err(error) = result {
            roll_back(&written);
            return Err(error);
        }
    }
    if !md_is_rtks {
        outcome.stdout.push_str(&format!(
            "\n{} is the user's own: kept as it is, RTK's instructions not added (hook only).\n",
            md_path.display()
        ));
    }
    Ok(outcome)
}

/// The inverse of [`activate_gemini_instructions`]: RTK's entry leaves
/// settings.json, and each file of RTK's goes only when it is exactly what
/// this `rtk` writes (or, for GEMINI.md, what 0.39 wrote); otherwise it is
/// kept and the answer says why. RTK's own `--uninstall` never runs.
fn remove_gemini_instructions(
    home: &Path,
    reference_home: &Path,
    run: impl FnOnce(&Path) -> Result<RtkRun, String>,
) -> Result<FilesOutcome, String> {
    let dir = home.join(".gemini");
    let paths = [GEMINI_SETTINGS, GEMINI_HOOK, GEMINI_HOOK_SUM, GEMINI_MD].map(|rel| dir.join(rel));
    let before = paths
        .iter()
        .map(|path| read_optional(path))
        .collect::<Result<Vec<_>, _>>()?;

    let (outcome, by_rtk) = gemini_by_rtk(home, reference_home, run)?;
    let Some(by_rtk) = by_rtk else {
        return Ok(FilesOutcome {
            success: false,
            stdout: outcome.stdout,
            stderr: format!(
                "rtk could not write its own files to compare, nothing removed: {}",
                outcome.stderr.trim()
            ),
        });
    };
    let mut kept = Vec::new();
    let mut still_named = Vec::new();
    let mut changes: Vec<(usize, Option<String>)> = Vec::new();
    let mut settings_after = before[0].clone();
    if let Some(text) = &before[0] {
        let mut settings = parse_ordered(text, &paths[0])?;
        let all_forms: Vec<_> = by_rtk
            .groups
            .iter()
            .chain(&by_rtk.older_groups)
            .cloned()
            .collect();
        if without_gemini_groups(&mut settings, &all_forms) {
            let after = ordered_text(&settings, Some(text));
            changes.push((0, Some(after.clone())));
            settings_after = Some(after);
        }
    }
    // An entry Kronn did not recognise as RTK's still names the script: the
    // script and its sum stay, so no hook points to a missing file.
    let script_name = Path::new(GEMINI_HOOK)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let script_named = settings_after
        .as_deref()
        .is_some_and(|text| text.contains(&script_name));
    for (index, rtk) in [
        (1, &by_rtk.hook),
        (2, &by_rtk.hook_sum),
        (3, &by_rtk.gemini_md),
    ] {
        let Some(existing) = &before[index] else {
            continue;
        };
        if script_named && index != 3 {
            still_named.push(paths[index].display().to_string());
            continue;
        }
        let is_rtks =
            *existing == rtk.text || (index == 3 && sha256_hex(existing) == GEMINI_MD_0_39_SHA256);
        if is_rtks {
            changes.push((index, None));
        } else {
            kept.push(paths[index].display().to_string());
        }
    }

    for (path, read) in paths.iter().zip(&before) {
        unchanged_since(path, read)?;
    }
    // The entry first: it never names a missing script.
    let changes: Vec<_> = changes
        .into_iter()
        .map(|(index, after)| (&paths[index], &before[index], after))
        .collect();
    set_files_or_roll_back(&changes, set_file)?;
    // The folder RTK made for its script, when nothing else is in it.
    let _ = std::fs::remove_dir(dir.join("hooks"));
    let mut stdout = format!(
        "RTK removed for Gemini: its entry in {}",
        paths[0].display()
    );
    if !kept.is_empty() {
        stdout.push_str(&format!("; kept, not RTK's own: {}", kept.join(", ")));
    }
    if !still_named.is_empty() {
        stdout.push_str(&format!(
            "; kept, {} still names the hook script in an entry that is not RTK's own: {}",
            paths[0].display(),
            still_named.join(", ")
        ));
    }
    stdout.push('\n');
    Ok(FilesOutcome {
        success: true,
        stdout,
        stderr: String::new(),
    })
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
        return Json(ApiResponse::err_coded(
            ApiErrorCode::RtkMissing,
            "rtk binary not found on PATH. Install RTK first.".to_string(),
        ));
    }
    let home = agent_home_from_env();
    let host_home = crate::core::child_env::var_os("KRONN_HOST_HOME").map(PathBuf::from);

    // Pre-create `$HOME/.config/rtk` — RTK uses this for its own state
    // (config.toml, telemetry). If the dir chain has to be created and
    // crosses a uid boundary it errors with "Permission denied". Owning
    // it ourselves sidesteps that.
    if let Ok(home) = &home {
        let rtk_config_dir = home.join(".config").join("rtk");
        if let Err(e) = std::fs::create_dir_all(&rtk_config_dir) {
            tracing::warn!(
                "Failed to pre-create {}: {e}. Continuing — rtk may handle it.",
                rtk_config_dir.display()
            );
        }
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

        tracing::info!(
            "Spawning: rtk {:?} (agent={:?}, HOME={home:?})",
            args,
            agent
        );

        if matches!(agent, AgentType::Codex | AgentType::GeminiCli) {
            let home_path = match &home {
                Ok(home) => home.clone(),
                Err(error) => {
                    record_files(
                        agent,
                        Err(error.clone()),
                        &mut per_agent,
                        &mut combined_stdout,
                        &mut combined_stderr,
                        &mut any_failure,
                    );
                    continue;
                }
            };
            let reference_home = codex_reference_home(&home_path, host_home.as_deref());
            let gemini = *agent == AgentType::GeminiCli;
            let outcome = tokio::task::spawn_blocking(move || {
                let _one = AGENT_FILES
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let run = |scratch: &Path| run_rtk_in_scratch(scratch, &args);
                if gemini {
                    activate_gemini_instructions(&home_path, &reference_home, run)
                } else {
                    activate_codex_instructions(&home_path, &reference_home, run)
                }
            })
            .await
            .unwrap_or_else(|error| Err(format!("RTK activation stopped: {error}")));
            record_files(
                agent,
                outcome,
                &mut per_agent,
                &mut combined_stdout,
                &mut combined_stderr,
                &mut any_failure,
            );
            continue;
        }

        match crate::core::cmd::tool_cmd("rtk").args(&args).output().await {
            Ok(out) => {
                let success = out.status.success();
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();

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
        return Json(ApiResponse::err_coded(
            ApiErrorCode::RtkMissing,
            "rtk binary not found on PATH.".to_string(),
        ));
    }
    let home = agent_home_from_env();
    let host_home = crate::core::child_env::var_os("KRONN_HOST_HOME").map(PathBuf::from);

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

        if matches!(agent, AgentType::Codex | AgentType::GeminiCli) {
            let home_path = match &home {
                Ok(home) => home.clone(),
                Err(error) => {
                    record_files(
                        agent,
                        Err(error.clone()),
                        &mut per_agent,
                        &mut combined_stdout,
                        &mut combined_stderr,
                        &mut any_failure,
                    );
                    continue;
                }
            };
            let reference_home = codex_reference_home(&home_path, host_home.as_deref());
            let init = rtk_args_for(agent).unwrap_or_default();
            let gemini = *agent == AgentType::GeminiCli;
            let outcome = tokio::task::spawn_blocking(move || {
                let _one = AGENT_FILES
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let run = |scratch: &Path| run_rtk_in_scratch(scratch, &init);
                if gemini {
                    remove_gemini_instructions(&home_path, &reference_home, run)
                } else {
                    remove_codex_instructions(&home_path, &reference_home, run)
                }
            })
            .await
            .unwrap_or_else(|error| Err(format!("RTK removal stopped: {error}")));
            record_files(
                agent,
                outcome,
                &mut per_agent,
                &mut combined_stdout,
                &mut combined_stderr,
                &mut any_failure,
            );
            continue;
        }

        tracing::info!(
            "Spawning: rtk {:?} (agent={:?}, HOME={home:?}, mode=uninstall)",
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

/// Fold a Codex activation or removal into the per-agent answer.
fn record_files(
    agent: &AgentType,
    outcome: Result<FilesOutcome, String>,
    per_agent: &mut Vec<RtkAgentActivation>,
    combined_stdout: &mut String,
    combined_stderr: &mut String,
    any_failure: &mut bool,
) {
    let outcome = outcome.unwrap_or_else(|error| FilesOutcome {
        success: false,
        stdout: String::new(),
        stderr: error,
    });
    if !outcome.success {
        tracing::warn!("rtk for {:?} failed: {}", agent, outcome.stderr.trim());
        *any_failure = true;
    }
    if !outcome.stdout.trim().is_empty() {
        combined_stdout.push_str(&format!("[{:?}] {}\n", agent, outcome.stdout.trim()));
    }
    if !outcome.stderr.trim().is_empty() {
        combined_stderr.push_str(&format!("[{:?}] {}\n", agent, outcome.stderr.trim()));
    }
    per_agent.push(RtkAgentActivation {
        agent_type: agent.clone(),
        success: outcome.success,
        stdout: outcome.stdout,
        stderr: outcome.stderr,
    });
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
    /// The host's RTK beside the image's, `None` outside Docker (KT-2613).
    pub host: Option<HostRtk>,
    /// ccusage is invoked by Kronn's usage and RTK economics integrations.
    /// Its installed and available versions remain distinct from RTK's.
    pub ccusage: CliReleaseInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HostRtkState {
    Older,
    Matching,
    Newer,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HostRtk {
    pub state: HostRtkState,
    pub version: Option<String>,
}

/// Compare the RTK `make start` found on the host with the image's. An agent
/// started on the host runs the former, with instructions the latter wrote.
fn host_rtk(found: Option<&str>, image: Option<&str>) -> HostRtk {
    use crate::core::versions::update_available;
    let found = found.unwrap_or_default().trim();
    let version = (found.contains('.') && found.split('.').all(|part| part.parse::<u64>().is_ok()))
        .then(|| found.to_string());
    let state = match (&version, image) {
        _ if found == "missing" => HostRtkState::Missing,
        (Some(host), Some(image)) if update_available(host, image) => HostRtkState::Older,
        (Some(host), Some(image)) if update_available(image, host) => HostRtkState::Newer,
        (Some(_), Some(_)) => HostRtkState::Matching,
        _ => HostRtkState::Unknown,
    };
    HostRtk { state, version }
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
    let host = |image: Option<&str>| {
        crate::core::env::is_docker().then(|| {
            host_rtk(
                crate::core::child_env::var("KRONN_HOST_RTK")
                    .ok()
                    .as_deref(),
                image,
            )
        })
    };
    let empty = RtkVersionInfo {
        host: host(None),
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
        host: host(installed.as_deref()),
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

    #[test]
    fn the_host_rtk_is_compared_with_the_image() {
        use HostRtkState::*;
        for (found, image, state, version) in [
            (Some("0.42.4"), Some("1.4.0"), Older, Some("0.42.4")),
            (Some("1.4"), Some("1.4.0"), Matching, Some("1.4")),
            (Some("1.10.0"), Some("1.4.0"), Newer, Some("1.10.0")),
            (Some("missing"), Some("1.4.0"), Missing, None),
            (Some("unknown"), Some("1.4.0"), Unknown, None),
            (Some("1.4.0 oops"), Some("1.4.0"), Unknown, None),
            (Some("0.42.4"), None, Unknown, Some("0.42.4")),
            (None, Some("1.4.0"), Unknown, None),
        ] {
            let host = host_rtk(found, image);
            assert_eq!(
                (host.state, host.version.as_deref()),
                (state, version),
                "{found:?} against {image:?}"
            );
        }
    }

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

    // ── Codex: RTK in a throwaway HOME (KT-2584) ──────────────────────

    const USER_AGENTS: &str = "# Mine\n\nAlways answer in French.\n";
    // A user's own hooks, one of them the very command RTK writes, another on
    // another event: Kronn must leave this file alone.
    const USER_HOOKS: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"rtk hook codex"}]}],"SessionStart":[{"hooks":[{"type":"command","command":"echo hello"}]}]}}"#;
    const RTK_MD: &str = "<!-- rtk-owned: written by `rtk init --codex` -->\n\n# Command output\n";

    fn seed(home: &Path, rel: &str, content: &str) {
        let path = home.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn read_rel(home: &Path, rel: &str) -> Option<String> {
        std::fs::read_to_string(home.join(rel)).ok()
    }

    /// What `rtk init -g --codex` 1.4 leaves in its HOME: RTK.md, the
    /// reference in AGENTS.md and its hook. Kronn takes only RTK.md from it.
    fn fake_rtk_init(scratch: &Path) -> Result<RtkRun, String> {
        let codex = scratch.join(".codex");
        std::fs::write(codex.join("RTK.md"), RTK_MD).unwrap();
        std::fs::write(
            codex.join("AGENTS.md"),
            format!("@{}\n", codex.join("RTK.md").display()),
        )
        .unwrap();
        std::fs::write(
            codex.join("hooks.json"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"rtk hook codex"}]}]}}"#,
        )
        .unwrap();
        Ok(RtkRun {
            success: true,
            stdout: format!(
                "RTK configured for Codex CLI.\n  RTK.md: {}\n",
                codex.join("RTK.md").display()
            )
            .into_bytes(),
            stderr: Vec::new(),
        })
    }

    #[test]
    fn a_codex_activation_never_touches_the_users_hooks() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".codex/hooks.json", USER_HOOKS);
        seed(home.path(), ".codex/AGENTS.md", USER_AGENTS);

        let outcome = activate_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();

        assert!(outcome.success, "{}", outcome.stderr);
        assert_eq!(
            read_rel(home.path(), ".codex/hooks.json").unwrap(),
            USER_HOOKS
        );
        assert_eq!(read_rel(home.path(), ".codex/RTK.md").unwrap(), RTK_MD);
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            format!("{USER_AGENTS}\n{}\n", codex_reference(home.path()))
        );
        // RTK's report names the real folder, not the one it ran in.
        assert!(outcome.stdout.contains(&home.path().display().to_string()));
        assert!(!outcome.stdout.contains("kronn-rtk-codex-"));
    }

    #[test]
    fn activating_twice_then_removing_restores_the_files_byte_for_byte() {
        for agents in [Some(USER_AGENTS), Some("# Mine\n\nNo last newline"), None] {
            let home = tempfile::tempdir().unwrap();
            seed(home.path(), ".codex/hooks.json", USER_HOOKS);
            if let Some(agents) = agents {
                seed(home.path(), ".codex/AGENTS.md", agents);
            }

            for _ in 0..2 {
                activate_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
            }
            let reference = codex_reference(home.path());
            let active = read_rel(home.path(), ".codex/AGENTS.md").unwrap();
            assert_eq!(active.matches(&reference).count(), 1, "{active}");
            remove_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();

            // Absent before: Kronn cannot tell it created the file, which stays, empty.
            assert_eq!(
                read_rel(home.path(), ".codex/AGENTS.md").as_deref(),
                Some(agents.unwrap_or(""))
            );
            assert_eq!(
                read_rel(home.path(), ".codex/hooks.json").unwrap(),
                USER_HOOKS
            );
            assert_eq!(read_rel(home.path(), ".codex/RTK.md"), None);
        }
    }

    #[test]
    fn an_rtk_failure_after_writing_leaves_the_real_home_as_it_was() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".codex/hooks.json", USER_HOOKS);
        seed(home.path(), ".codex/AGENTS.md", USER_AGENTS);

        let outcome = activate_codex_instructions(home.path(), home.path(), |scratch| {
            fake_rtk_init(scratch)?;
            Ok(RtkRun {
                success: false,
                stdout: Vec::new(),
                stderr: b"rtk: failed after writing".to_vec(),
            })
        })
        .unwrap();

        assert!(!outcome.success);
        assert_eq!(
            read_rel(home.path(), ".codex/hooks.json").unwrap(),
            USER_HOOKS
        );
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            USER_AGENTS
        );
        assert_eq!(read_rel(home.path(), ".codex/RTK.md"), None);
    }

    #[test]
    fn instructions_naming_the_temporary_folder_are_not_copied() {
        let home = tempfile::tempdir().unwrap();
        let error = activate_codex_instructions(home.path(), home.path(), |scratch| {
            let run = fake_rtk_init(scratch)?;
            std::fs::write(
                scratch.join(".codex/RTK.md"),
                format!("Logs go to {}/.local/share/rtk\n", scratch.display()),
            )
            .unwrap();
            Ok(run)
        })
        .err()
        .expect("refused");

        assert!(error.contains("temporary folder"), "{error}");
        assert_eq!(read_rel(home.path(), ".codex/RTK.md"), None);
        assert_eq!(read_rel(home.path(), ".codex/AGENTS.md"), None);
    }

    #[test]
    fn a_file_changed_while_rtk_ran_is_not_written_over() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".codex/AGENTS.md", USER_AGENTS);
        let real = home.path().to_path_buf();

        let error = activate_codex_instructions(home.path(), home.path(), |scratch| {
            seed(&real, ".codex/AGENTS.md", "# Edited meanwhile\n");
            fake_rtk_init(scratch)
        })
        .err()
        .expect("refused");

        assert!(error.contains("changed while Kronn prepared it"), "{error}");
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            "# Edited meanwhile\n"
        );
        assert_eq!(read_rel(home.path(), ".codex/RTK.md"), None);
    }

    #[test]
    fn inside_docker_agents_md_names_the_host_path_and_removal_takes_every_form() {
        let container = tempfile::tempdir().unwrap();
        let host = tempfile::tempdir().unwrap();
        // An activation made before Kronn wrote the host path.
        seed(
            container.path(),
            ".codex/AGENTS.md",
            &format!("{USER_AGENTS}\n{}\n", codex_reference(container.path())),
        );

        activate_codex_instructions(container.path(), host.path(), fake_rtk_init).unwrap();
        assert_eq!(
            read_rel(container.path(), ".codex/AGENTS.md").unwrap(),
            format!("{USER_AGENTS}\n{}\n", codex_reference(host.path()))
        );

        remove_codex_instructions(container.path(), host.path(), fake_rtk_init).unwrap();
        assert_eq!(
            read_rel(container.path(), ".codex/AGENTS.md").unwrap(),
            USER_AGENTS
        );
    }

    #[test]
    fn a_different_rtk_md_survives_activation_and_removal() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".codex/RTK.md", "# My own notes\n");
        seed(home.path(), ".codex/AGENTS.md", USER_AGENTS);

        let outcome = activate_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
        assert!(!outcome.success);
        assert!(
            outcome.stderr.contains("left as it is"),
            "{}",
            outcome.stderr
        );
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            USER_AGENTS
        );

        remove_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
        assert_eq!(
            read_rel(home.path(), ".codex/RTK.md").unwrap(),
            "# My own notes\n"
        );
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            USER_AGENTS
        );
    }

    #[test]
    fn a_removal_with_no_reference_keeps_rtk_md() {
        let home = tempfile::tempdir().unwrap();
        // RTK's very text, but nothing points at it: not Kronn's to take.
        seed(home.path(), ".codex/RTK.md", RTK_MD);
        seed(home.path(), ".codex/AGENTS.md", USER_AGENTS);

        let outcome = remove_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();

        assert!(
            outcome.stdout.contains("does not reference it"),
            "{}",
            outcome.stdout
        );
        assert_eq!(read_rel(home.path(), ".codex/RTK.md").unwrap(), RTK_MD);
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            USER_AGENTS
        );
    }

    #[test]
    fn an_empty_agents_md_stays_an_empty_file() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".codex/AGENTS.md", "");

        activate_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
        remove_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();

        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").as_deref(),
            Some("")
        );
        assert_eq!(read_rel(home.path(), ".codex/RTK.md"), None);
    }

    #[test]
    fn an_edited_rtk_md_is_kept_and_the_answer_says_why() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".codex/AGENTS.md", USER_AGENTS);
        activate_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
        seed(
            home.path(),
            ".codex/RTK.md",
            "# Command output\n\nMy rule too.\n",
        );

        let outcome = remove_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();

        assert!(
            outcome.stdout.contains("is not the RTK.md this rtk writes"),
            "{}",
            outcome.stdout
        );
        assert_eq!(
            read_rel(home.path(), ".codex/RTK.md").unwrap(),
            "# Command output\n\nMy rule too.\n"
        );
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            USER_AGENTS
        );
    }

    #[test]
    fn the_reference_helpers_invert_each_other() {
        let reference = "@/h/.codex/RTK.md".to_string();
        for content in ["", "x", "x\n", "a\n\nb\n"] {
            let added = with_codex_reference(content, &reference, &[]);
            assert_eq!(with_codex_reference(&added, &reference, &[]), added);
            assert_eq!(
                without_codex_reference(&added, std::slice::from_ref(&reference)),
                content
            );
        }
    }

    // ── Codex: what RTK 0.39 wrote is RTK's, for the file AGENTS.md names ──

    const CODEX_RTK_MD_0_39: &str = include_str!("fixtures/rtk-0.39.0-codex-RTK.md");
    const GEMINI_MD_0_39: &str = include_str!("fixtures/rtk-0.39.0-GEMINI.md");

    #[test]
    fn the_0_39_fixtures_are_the_hashed_ones() {
        assert_eq!(sha256_hex(CODEX_RTK_MD_0_39), CODEX_RTK_MD_0_39_SHA256);
        assert_eq!(sha256_hex(GEMINI_MD_0_39), GEMINI_MD_0_39_SHA256);
    }

    #[test]
    fn a_referenced_0_39_rtk_md_is_replaced_then_removed() {
        let home = tempfile::tempdir().unwrap();
        // As Kronn 0.15.4 left it: 0.39's RTK.md, referenced from AGENTS.md.
        seed(home.path(), ".codex/RTK.md", CODEX_RTK_MD_0_39);
        seed(
            home.path(),
            ".codex/AGENTS.md",
            &format!("{USER_AGENTS}\n{}\n", codex_reference(home.path())),
        );

        let outcome = activate_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
        assert!(outcome.success, "{}", outcome.stderr);
        assert_eq!(read_rel(home.path(), ".codex/RTK.md").unwrap(), RTK_MD);

        seed(home.path(), ".codex/RTK.md", CODEX_RTK_MD_0_39);
        remove_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
        assert_eq!(read_rel(home.path(), ".codex/RTK.md"), None);
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            USER_AGENTS
        );
    }

    #[test]
    fn an_unreferenced_0_39_rtk_md_is_neither_replaced_nor_removed() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".codex/RTK.md", CODEX_RTK_MD_0_39);
        seed(home.path(), ".codex/AGENTS.md", USER_AGENTS);

        let outcome = activate_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
        assert!(!outcome.success);
        remove_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();

        assert_eq!(
            read_rel(home.path(), ".codex/RTK.md").unwrap(),
            CODEX_RTK_MD_0_39
        );
        assert_eq!(
            read_rel(home.path(), ".codex/AGENTS.md").unwrap(),
            USER_AGENTS
        );
    }

    // ── Gemini: RTK in a throwaway HOME too (KT-2584) ──────────────────

    const RTK_GEMINI_MD: &str = "# Command output\n\nRe-run as `rtk bypass <cmd>`.\n";
    const RTK_GEMINI_HOOK: &str = "#!/bin/bash\nexec rtk hook gemini\n";
    const RTK_GEMINI_SUM: &str =
        "e401666129b4fce7d2abb287944dd0b14b4559597c8cceffc007de73487bdad0  rtk-hook-gemini.sh\n";
    // Two-space layout, the user's own key order, a hook of the user's on the
    // very event RTK uses and one on another event.
    const USER_GEMINI_SETTINGS: &str = r#"{
  "theme": "Dracula",
  "hooks": {
    "AfterTool": [
      {
        "matcher": "x",
        "hooks": [
          {
            "type": "command",
            "command": "echo mine"
          }
        ]
      }
    ],
    "BeforeTool": [
      {
        "matcher": "read_file",
        "hooks": [
          {
            "type": "command",
            "command": "echo before"
          }
        ]
      }
    ]
  },
  "a": 1
}"#;

    /// What `rtk init -g --gemini --auto-patch` 1.4 leaves in its HOME
    /// (captured from the real binary): the hook script, its sum, GEMINI.md
    /// and a settings.json naming the script by its absolute path.
    fn fake_rtk_gemini(scratch: &Path) -> Result<RtkRun, String> {
        let dir = scratch.join(".gemini");
        std::fs::create_dir_all(dir.join("hooks")).unwrap();
        std::fs::write(dir.join("GEMINI.md"), RTK_GEMINI_MD).unwrap();
        // The serialized command must use the same relative spelling as
        // existing settings, including the separators after the home folder.
        let script = scratch.join(".gemini/hooks/rtk-hook-gemini.sh");
        std::fs::write(&script, RTK_GEMINI_HOOK).unwrap();
        std::fs::write(dir.join("hooks/.rtk-hook.sha256"), RTK_GEMINI_SUM).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: PathBuf, mode| {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
            };
            mode(script.clone(), 0o755);
            mode(dir.join("hooks/.rtk-hook.sha256"), 0o444);
        }
        std::fs::write(
            dir.join("settings.json"),
            serde_json::json!({"hooks": {"BeforeTool": [{
                "matcher": "run_shell_command",
                "hooks": [{"type": "command", "command": script}],
            }]}})
            .to_string(),
        )
        .unwrap();
        Ok(RtkRun {
            success: true,
            stdout: format!(
                "Gemini CLI hook installed (global).\n  Hook: {}\n",
                script.display()
            )
            .into_bytes(),
            stderr: Vec::new(),
        })
    }

    #[test]
    fn fake_gemini_settings_round_trip_the_hook_path() {
        let home = tempfile::tempdir().unwrap();
        // On Unix the backslash is literal. On Windows the path uses native separators.
        let scratch = home.path().join(r"nested\profile with spaces");
        fake_rtk_gemini(&scratch).unwrap();
        let file = std::fs::read(scratch.join(".gemini/settings.json")).unwrap();
        let settings: serde_json::Value = serde_json::from_slice(&file).unwrap();
        assert_eq!(settings["hooks"]["BeforeTool"][0], gemini_entry(&scratch));
    }

    fn gemini_entry(home: &Path) -> serde_json::Value {
        serde_json::json!({"matcher": "run_shell_command", "hooks": [{"type": "command",
            "command": home.join(".gemini/hooks/rtk-hook-gemini.sh").display().to_string()}]})
    }

    #[test]
    fn the_ordered_json_reads_back_the_two_space_layout_byte_for_byte() {
        let path = Path::new("settings.json");
        assert_eq!(
            parse_ordered(USER_GEMINI_SETTINGS, path).unwrap().pretty(),
            USER_GEMINI_SETTINGS
        );
        assert_eq!(parse_ordered("{}", path).unwrap().pretty(), "{}");
    }

    #[test]
    fn a_users_gemini_md_and_settings_survive_activation_and_removal() {
        let home = tempfile::tempdir().unwrap();
        seed(
            home.path(),
            ".gemini/GEMINI.md",
            "# Mine\n\nKeep diffs small.\n",
        );
        seed(home.path(), ".gemini/settings.json", USER_GEMINI_SETTINGS);

        let outcome =
            activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        assert!(outcome.success, "{}", outcome.stderr);
        assert!(outcome.stdout.contains("hook only"), "{}", outcome.stdout);
        assert_eq!(
            read_rel(home.path(), ".gemini/GEMINI.md").unwrap(),
            "# Mine\n\nKeep diffs small.\n"
        );
        let settings: serde_json::Value =
            serde_json::from_str(&read_rel(home.path(), ".gemini/settings.json").unwrap()).unwrap();
        assert_eq!(settings["theme"], "Dracula");
        assert_eq!(
            settings["hooks"]["AfterTool"][0]["hooks"][0]["command"],
            "echo mine"
        );
        assert_eq!(settings["hooks"]["BeforeTool"][0]["matcher"], "read_file");
        assert_eq!(
            settings["hooks"]["BeforeTool"][1],
            gemini_entry(home.path())
        );
        assert_eq!(
            read_rel(home.path(), ".gemini/hooks/rtk-hook-gemini.sh").unwrap(),
            RTK_GEMINI_HOOK
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let script = std::fs::metadata(home.path().join(".gemini/hooks/rtk-hook-gemini.sh"));
            assert_eq!(script.unwrap().permissions().mode() & 0o777, 0o755);
        }

        remove_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        assert_eq!(
            read_rel(home.path(), ".gemini/GEMINI.md").unwrap(),
            "# Mine\n\nKeep diffs small.\n"
        );
        assert_eq!(
            read_rel(home.path(), ".gemini/settings.json").unwrap(),
            USER_GEMINI_SETTINGS
        );
        assert_eq!(
            read_rel(home.path(), ".gemini/hooks/rtk-hook-gemini.sh"),
            None
        );
        assert_eq!(
            read_rel(home.path(), ".gemini/hooks/.rtk-hook.sha256"),
            None
        );
    }

    #[test]
    fn an_empty_gemini_md_stays_an_empty_file() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".gemini/GEMINI.md", "");

        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        remove_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();

        assert_eq!(
            read_rel(home.path(), ".gemini/GEMINI.md").as_deref(),
            Some("")
        );
    }

    #[test]
    fn gemini_activating_twice_then_removing_gives_back_identical_files() {
        for settings in [
            Some(USER_GEMINI_SETTINGS),
            Some("{\n  \"theme\": \"Dracula\"\n}\n"),
            None,
        ] {
            let home = tempfile::tempdir().unwrap();
            if let Some(settings) = settings {
                seed(home.path(), ".gemini/settings.json", settings);
            }

            for _ in 0..2 {
                let outcome =
                    activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini)
                        .unwrap();
                assert!(outcome.success, "{}", outcome.stderr);
            }
            let active = read_rel(home.path(), ".gemini/settings.json").unwrap();
            assert_eq!(active.matches("rtk-hook-gemini.sh").count(), 1, "{active}");
            assert_eq!(
                read_rel(home.path(), ".gemini/GEMINI.md").unwrap(),
                RTK_GEMINI_MD
            );
            remove_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();

            let left = read_rel(home.path(), ".gemini/settings.json");
            match settings {
                Some(settings) => assert_eq!(left.as_deref(), Some(settings)),
                // Created by the activation: an empty object is what remains.
                None => assert_eq!(left.as_deref(), Some("{}")),
            }
            assert_eq!(read_rel(home.path(), ".gemini/GEMINI.md"), None);
            assert_eq!(
                read_rel(home.path(), ".gemini/hooks/rtk-hook-gemini.sh"),
                None
            );
        }
    }

    #[test]
    fn a_gemini_failure_after_rtk_wrote_leaves_the_real_home_as_it_was() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".gemini/GEMINI.md", "# Mine\n");
        seed(home.path(), ".gemini/settings.json", USER_GEMINI_SETTINGS);

        let outcome = activate_gemini_instructions(home.path(), home.path(), |scratch| {
            fake_rtk_gemini(scratch)?;
            Ok(RtkRun {
                success: false,
                stdout: Vec::new(),
                stderr: b"rtk: failed after writing".to_vec(),
            })
        })
        .unwrap();

        assert!(!outcome.success);
        assert_eq!(
            read_rel(home.path(), ".gemini/GEMINI.md").unwrap(),
            "# Mine\n"
        );
        assert_eq!(
            read_rel(home.path(), ".gemini/settings.json").unwrap(),
            USER_GEMINI_SETTINGS
        );
        assert!(!home.path().join(".gemini/hooks").exists());
    }

    #[test]
    fn a_0_39_gemini_md_is_replaced_then_removed() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".gemini/GEMINI.md", GEMINI_MD_0_39);

        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        assert_eq!(
            read_rel(home.path(), ".gemini/GEMINI.md").unwrap(),
            RTK_GEMINI_MD
        );

        seed(home.path(), ".gemini/GEMINI.md", GEMINI_MD_0_39);
        remove_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        assert_eq!(read_rel(home.path(), ".gemini/GEMINI.md"), None);
    }

    #[test]
    fn a_hook_script_that_is_not_rtks_stops_the_activation() {
        let home = tempfile::tempdir().unwrap();
        seed(
            home.path(),
            ".gemini/hooks/rtk-hook-gemini.sh",
            "#!/bin/sh\necho mine\n",
        );
        seed(home.path(), ".gemini/settings.json", USER_GEMINI_SETTINGS);

        let outcome =
            activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();

        assert!(!outcome.success);
        assert!(
            outcome.stderr.contains("left as it is"),
            "{}",
            outcome.stderr
        );
        assert_eq!(
            read_rel(home.path(), ".gemini/settings.json").unwrap(),
            USER_GEMINI_SETTINGS
        );
        assert_eq!(read_rel(home.path(), ".gemini/GEMINI.md"), None);
    }

    fn gemini_settings(home: &Path) -> serde_json::Value {
        serde_json::from_str(&read_rel(home, ".gemini/settings.json").unwrap()).unwrap()
    }

    #[test]
    fn a_hook_the_user_added_to_rtks_group_survives_removal_and_reactivation() {
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), ".gemini/settings.json", USER_GEMINI_SETTINGS);
        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        let mine = serde_json::json!({"type": "command", "command": "echo also"});
        let mut settings = gemini_settings(home.path());
        settings["hooks"]["BeforeTool"][1]["hooks"]
            .as_array_mut()
            .unwrap()
            .push(mine.clone());
        let mixed = serde_json::to_string_pretty(&settings).unwrap();
        seed(home.path(), ".gemini/settings.json", &mixed);

        // RTK's entry already runs in that group: nothing added, nothing doubled.
        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        assert_eq!(
            read_rel(home.path(), ".gemini/settings.json").unwrap(),
            mixed
        );

        remove_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        let settings = gemini_settings(home.path());
        assert_eq!(
            settings["hooks"]["BeforeTool"][1],
            serde_json::json!({"matcher": "run_shell_command", "hooks": [mine]})
        );
        assert!(!settings.to_string().contains("rtk-hook-gemini.sh"));
        assert_eq!(
            read_rel(home.path(), ".gemini/hooks/rtk-hook-gemini.sh"),
            None
        );

        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        let active = read_rel(home.path(), ".gemini/settings.json").unwrap();
        assert_eq!(active.matches("rtk-hook-gemini.sh").count(), 1, "{active}");
        assert_eq!(
            read_rel(home.path(), ".gemini/hooks/rtk-hook-gemini.sh").unwrap(),
            RTK_GEMINI_HOOK
        );
    }

    #[test]
    fn inside_docker_a_mixed_group_gets_the_host_path_in_place() {
        let container = tempfile::tempdir().unwrap();
        let host = tempfile::tempdir().unwrap();
        let mine = serde_json::json!({"type": "command", "command": "echo also"});
        let mut legacy = gemini_entry(container.path());
        legacy["hooks"].as_array_mut().unwrap().push(mine.clone());
        seed(
            container.path(),
            ".gemini/settings.json",
            &serde_json::json!({"hooks": {"BeforeTool": [legacy]}}).to_string(),
        );

        activate_gemini_instructions(container.path(), host.path(), fake_rtk_gemini).unwrap();
        let mut expected = gemini_entry(host.path());
        expected["hooks"].as_array_mut().unwrap().push(mine);
        assert_eq!(
            gemini_settings(container.path())["hooks"]["BeforeTool"],
            serde_json::json!([expected])
        );
    }

    #[test]
    fn a_hook_script_another_entry_still_names_is_kept_on_removal() {
        let home = tempfile::tempdir().unwrap();
        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        let script = home.path().join(".gemini/hooks/rtk-hook-gemini.sh");
        let mut settings = gemini_settings(home.path());
        settings["hooks"]["AfterTool"] = serde_json::json!([{"hooks": [{"type": "command",
            "command": format!("{} --verbose", script.display())}]}]);
        seed(
            home.path(),
            ".gemini/settings.json",
            &serde_json::to_string_pretty(&settings).unwrap(),
        );

        let outcome =
            remove_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();

        assert!(outcome.success, "{}", outcome.stderr);
        assert!(
            outcome.stdout.contains("still names the hook script"),
            "{}",
            outcome.stdout
        );
        let settings = gemini_settings(home.path());
        assert!(settings["hooks"].get("BeforeTool").is_none(), "{settings}");
        assert_eq!(
            read_rel(home.path(), ".gemini/hooks/rtk-hook-gemini.sh").unwrap(),
            RTK_GEMINI_HOOK
        );
        assert_eq!(
            read_rel(home.path(), ".gemini/hooks/.rtk-hook.sha256").unwrap(),
            RTK_GEMINI_SUM
        );
        assert_eq!(read_rel(home.path(), ".gemini/GEMINI.md"), None);
    }

    #[test]
    fn only_an_absolute_path_is_the_agents_home() {
        let absolute = std::env::temp_dir();
        let some = |path: &str| Some(std::ffi::OsString::from(path));
        let own = Some(absolute.clone().into_os_string());
        assert_eq!(agent_home(own.clone(), None).unwrap(), absolute);
        for unusable in [None, some(""), some("home/me"), some("<unset>")] {
            assert!(agent_home(unusable.clone(), None).is_err(), "{unusable:?}");
            assert_eq!(agent_home(unusable, own.clone()).unwrap(), absolute);
        }
    }

    #[test]
    #[cfg(unix)] // sets file modes with chmod
    fn a_failed_gemini_removal_gives_the_script_its_mode_back() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let paths = ["settings.json", "hook.sh", "hook.sum"].map(|name| home.path().join(name));
        let before = ["{\"hook\": 1}", "#!/bin/sh\n", "sum\n"].map(|text| Some(text.to_string()));
        for (path, text) in paths.iter().zip(&before) {
            std::fs::write(path, text.as_deref().unwrap()).unwrap();
        }
        std::fs::set_permissions(&paths[1], std::fs::Permissions::from_mode(0o750)).unwrap();
        let changes = [
            (&paths[0], &before[0], Some("{}".to_string())),
            (&paths[1], &before[1], None),
            (&paths[2], &before[2], None),
        ];

        let error = set_files_or_roll_back(&changes, |path, text| {
            if path == paths[2] {
                assert!(!paths[1].exists());
                return Err("disk error".to_string());
            }
            set_file(path, text)
        })
        .unwrap_err();

        assert_eq!(error, "disk error");
        for (path, text) in paths.iter().zip(&before) {
            assert_eq!(std::fs::read_to_string(path).ok(), *text);
        }
        let mode = std::fs::metadata(&paths[1]).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
    }

    #[test]
    fn a_timeout_the_user_set_on_rtks_hook_does_not_make_it_run_twice() {
        let home = tempfile::tempdir().unwrap();
        let mut entry = gemini_entry(home.path());
        entry["hooks"][0]["timeout"] = serde_json::json!(5000);
        let settings =
            serde_json::to_string_pretty(&serde_json::json!({"hooks": {"BeforeTool": [entry]}}))
                .unwrap();
        seed(home.path(), ".gemini/settings.json", &settings);

        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        assert_eq!(
            read_rel(home.path(), ".gemini/settings.json").unwrap(),
            settings
        );
    }

    #[test]
    fn inside_docker_only_the_command_of_a_tuned_hook_moves_to_the_host_path() {
        let container = tempfile::tempdir().unwrap();
        let host = tempfile::tempdir().unwrap();
        let tuned = |home: &Path| {
            let mut entry = gemini_entry(home);
            entry["hooks"][0]["timeout"] = serde_json::json!(5000);
            let mine = serde_json::json!({"type": "command", "command": "echo mine"});
            entry["hooks"].as_array_mut().unwrap().push(mine);
            entry
        };
        let settings = serde_json::json!({"hooks": {"BeforeTool": [tuned(container.path())]}});
        seed(
            container.path(),
            ".gemini/settings.json",
            &settings.to_string(),
        );

        for host_form in [host.path().to_path_buf(), host.path().join("")] {
            let reference = codex_reference_home(container.path(), Some(&host_form));
            activate_gemini_instructions(container.path(), &reference, fake_rtk_gemini).unwrap();
            assert_eq!(
                gemini_settings(container.path())["hooks"]["BeforeTool"],
                serde_json::json!([tuned(host.path())])
            );
        }

        remove_gemini_instructions(container.path(), host.path(), fake_rtk_gemini).unwrap();
        let mut left = tuned(host.path());
        left["hooks"].as_array_mut().unwrap().remove(0);
        assert_eq!(
            gemini_settings(container.path())["hooks"]["BeforeTool"],
            serde_json::json!([left])
        );
        let script = ".gemini/hooks/rtk-hook-gemini.sh";
        assert_eq!(read_rel(container.path(), script), None);
    }

    #[test]
    #[cfg(unix)] // creates symlinks and sets modes with chmod
    fn a_script_linked_to_a_file_that_does_not_run_is_said_and_left() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), "mine.sh", RTK_GEMINI_HOOK);
        let target = home.path().join("mine.sh");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        let script = home.path().join(".gemini/hooks/rtk-hook-gemini.sh");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &script).unwrap();

        let error = activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini)
            .err()
            .unwrap();

        assert!(error.contains("not executable"), "{error}");
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
        assert_eq!(read_rel(home.path(), ".gemini/settings.json"), None);
    }

    #[test]
    fn inside_docker_the_container_form_goes_when_the_host_form_is_there() {
        let container = tempfile::tempdir().unwrap();
        let host = tempfile::tempdir().unwrap();
        let both = serde_json::json!({"hooks": {"BeforeTool": [
            gemini_entry(container.path()), gemini_entry(host.path()), gemini_entry(container.path())
        ]}});
        seed(container.path(), ".gemini/settings.json", &both.to_string());

        activate_gemini_instructions(container.path(), host.path(), fake_rtk_gemini).unwrap();
        assert_eq!(
            gemini_settings(container.path())["hooks"]["BeforeTool"],
            serde_json::json!([gemini_entry(host.path())])
        );
    }

    #[test]
    #[cfg(unix)] // creates symlinks and sets modes with chmod
    fn a_linked_dotfile_stays_a_link_and_a_dead_script_is_repaired() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        seed(home.path(), "dotfiles/settings.json", USER_GEMINI_SETTINGS);
        seed(
            home.path(),
            ".gemini/hooks/rtk-hook-gemini.sh",
            RTK_GEMINI_HOOK,
        );
        let link = home.path().join(".gemini/settings.json");
        std::os::unix::fs::symlink(home.path().join("dotfiles/settings.json"), &link).unwrap();
        let script = home.path().join(".gemini/hooks/rtk-hook-gemini.sh");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o644)).unwrap();

        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();

        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        let target = read_rel(home.path(), "dotfiles/settings.json").unwrap();
        assert!(target.contains("rtk-hook-gemini.sh"), "{target}");
        let mode = std::fs::metadata(&script).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    #[cfg(unix)] // creates symlinks through std::os::unix
    fn a_removal_keeps_the_users_links_and_puts_a_removed_one_back() {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir().unwrap();
        let at = |rel: &str| home.path().join(rel);
        let is_link = |rel: &str| at(rel).symlink_metadata().unwrap().file_type().is_symlink();
        seed(home.path(), "dotfiles/settings.json", USER_GEMINI_SETTINGS);
        seed(home.path(), "dotfiles/AGENTS.md", USER_AGENTS);
        for dir in [".gemini", ".codex"] {
            std::fs::create_dir_all(at(dir)).unwrap();
        }
        symlink(at("dotfiles/settings.json"), at(".gemini/settings.json")).unwrap();
        symlink(at("dotfiles/AGENTS.md"), at(".codex/AGENTS.md")).unwrap();

        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        remove_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        activate_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();
        remove_codex_instructions(home.path(), home.path(), fake_rtk_init).unwrap();

        assert!(is_link(".gemini/settings.json") && is_link(".codex/AGENTS.md"));
        let settings = read_rel(home.path(), "dotfiles/settings.json").unwrap();
        assert_eq!(settings, USER_GEMINI_SETTINGS);
        let agents = read_rel(home.path(), "dotfiles/AGENTS.md").unwrap();
        assert_eq!(agents, USER_AGENTS);

        // A link removed, then a failure: the link is back, its target intact.
        use std::os::unix::fs::MetadataExt;
        let target_inode = || at("dotfiles/AGENTS.md").metadata().unwrap().ino();
        let inode = target_inode();
        let (link, other) = (at(".codex/AGENTS.md"), at("other"));
        let (text, absent) = (Some(agents.clone()), None);
        let changes = [(&link, &text, None), (&other, &absent, None)];
        set_files_or_roll_back(&changes, |path, text| {
            if path == other {
                return Err("disk error".to_string());
            }
            set_file(path, text)
        })
        .unwrap_err();
        assert!(is_link(".codex/AGENTS.md"));
        assert_eq!(read_rel(home.path(), ".codex/AGENTS.md").unwrap(), agents);
        assert_eq!(target_inode(), inode, "the target was not written again");
    }

    #[test]
    fn a_hook_command_without_a_path_is_added_inside_docker_too() {
        let group = r#"{"matcher":"m","hooks":[{"type":"command","command":"rtk hook gemini"}]}"#;
        let group: OrderedJson = serde_json::from_str(group).unwrap();
        let groups = [("BeforeTool".to_string(), group)];
        let mut settings: OrderedJson = serde_json::from_str("{}").unwrap();
        assert!(with_gemini_groups(&mut settings, &groups, &groups).unwrap());
        assert!(settings.pretty().contains("rtk hook gemini"));
    }

    #[test]
    #[cfg(unix)] // creates symlinks through std::os::unix
    fn a_broken_link_is_left_as_it_is() {
        let home = tempfile::tempdir().unwrap();
        for rel in [".gemini/settings.json", ".codex/AGENTS.md"] {
            let link = home.path().join(rel);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink("missing", &link).unwrap();
        }
        let home = home.path();
        for outcome in [
            activate_gemini_instructions(home, home, fake_rtk_gemini),
            remove_gemini_instructions(home, home, fake_rtk_gemini),
            activate_codex_instructions(home, home, fake_rtk_init),
            remove_codex_instructions(home, home, fake_rtk_init),
        ] {
            assert!(outcome.err().unwrap().contains("link to a missing file"));
        }
        for rel in [".gemini/settings.json", ".codex/AGENTS.md"] {
            let link = home.join(rel);
            assert_eq!(std::fs::read_link(link).unwrap(), Path::new("missing"));
        }
        assert!(!home.join(".gemini/hooks").exists() && !home.join(".codex/RTK.md").exists());
    }

    #[test]
    fn a_codex_removal_rtk_cannot_compare_changes_nothing_and_fails() {
        let home = tempfile::tempdir().unwrap();
        let agents = format!("{USER_AGENTS}\n{}\n", codex_reference(home.path()));
        seed(home.path(), ".codex/AGENTS.md", &agents);
        seed(home.path(), ".codex/RTK.md", "# Another version\n");

        let outcome = remove_codex_instructions(home.path(), home.path(), |_| {
            Ok(RtkRun {
                success: false,
                stdout: Vec::new(),
                stderr: b"rtk: broken".to_vec(),
            })
        })
        .unwrap();

        assert!(!outcome.success);
        assert_eq!(read_rel(home.path(), ".codex/AGENTS.md").unwrap(), agents);
        assert_eq!(
            read_rel(home.path(), ".codex/RTK.md").unwrap(),
            "# Another version\n"
        );
    }

    #[test]
    fn rtks_entry_under_another_matcher_is_the_users_group() {
        let home = tempfile::tempdir().unwrap();
        let mut custom = gemini_entry(home.path());
        custom["matcher"] = serde_json::json!("read_file");
        let user_settings = serde_json::to_string_pretty(
            &serde_json::json!({"hooks": {"BeforeTool": [custom.clone()]}}),
        )
        .unwrap();
        seed(home.path(), ".gemini/settings.json", &user_settings);

        activate_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        assert_eq!(
            gemini_settings(home.path())["hooks"]["BeforeTool"],
            serde_json::json!([custom, gemini_entry(home.path())])
        );

        let outcome =
            remove_gemini_instructions(home.path(), home.path(), fake_rtk_gemini).unwrap();
        assert_eq!(
            read_rel(home.path(), ".gemini/settings.json").unwrap(),
            user_settings
        );
        assert!(
            outcome.stdout.contains("still names the hook script"),
            "{}",
            outcome.stdout
        );
        assert_eq!(
            read_rel(home.path(), ".gemini/hooks/rtk-hook-gemini.sh").unwrap(),
            RTK_GEMINI_HOOK
        );
    }

    #[test]
    fn inside_docker_the_gemini_hook_is_named_by_the_host_path() {
        let container = tempfile::tempdir().unwrap();
        let host = tempfile::tempdir().unwrap();
        // As RTK left it when it ran in the container: the container's path.
        let legacy = serde_json::json!({"hooks": {"BeforeTool": [gemini_entry(container.path())]}});
        seed(
            container.path(),
            ".gemini/settings.json",
            &serde_json::to_string_pretty(&legacy).unwrap(),
        );

        activate_gemini_instructions(container.path(), host.path(), fake_rtk_gemini).unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(&read_rel(container.path(), ".gemini/settings.json").unwrap())
                .unwrap();
        assert_eq!(
            settings["hooks"]["BeforeTool"],
            serde_json::json!([gemini_entry(host.path())])
        );

        remove_gemini_instructions(container.path(), host.path(), fake_rtk_gemini).unwrap();
        assert_eq!(
            read_rel(container.path(), ".gemini/settings.json").unwrap(),
            "{}"
        );
    }

    // KT-2584 — the real `rtk` driven through Kronn's own handlers, in a
    // throwaway HOME: activating twice then removing leaves every third-party
    // hook and instruction in place, byte for byte for Codex and Gemini. Run it at each
    // RTK bump: `KRONN_RTK_PROOF_HOME=<empty dir> HOME=<same dir>
    // PATH=<dir of the rtk under test>:$PATH cargo nextest run --run-ignored only
    // -E 'test(activating_twice_then_removing_keeps_third_party_entries)'`.
    #[tokio::test]
    #[ignore = "needs a real rtk on PATH and HOME set to a throwaway folder"]
    async fn activating_twice_then_removing_keeps_third_party_entries() {
        let home = PathBuf::from(std::env::var("KRONN_RTK_PROOF_HOME").expect("proof HOME"));
        // An empty HOME would send rtk to the real home folder.
        assert!(
            home.is_absolute() && home.is_dir(),
            "a real, absolute folder"
        );
        assert_eq!(std::env::var("HOME").unwrap(), home.to_str().unwrap());
        let entries = std::fs::read_dir(&home).unwrap().count();
        assert_eq!(entries, 0, "a folder nothing else uses");
        let read = |rel: &str| read_rel(&home, rel).unwrap_or_default();
        let json = |rel: &str| serde_json::from_str::<serde_json::Value>(&read(rel)).unwrap();
        let user_hook = serde_json::json!({"type": "command", "command": "echo user-hook"});
        seed(
            &home,
            ".claude/settings.json",
            r#"{"permissions":{"allow":["Bash(ls:*)"]},"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo user-hook"}]}]}}"#,
        );
        seed(&home, ".codex/hooks.json", USER_HOOKS);
        seed(&home, ".codex/AGENTS.md", USER_AGENTS);
        seed(&home, ".gemini/settings.json", USER_GEMINI_SETTINGS);
        seed(&home, ".gemini/GEMINI.md", "# Mine\n\nKeep diffs small.\n");
        let agents = vec![
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::GeminiCli,
        ];
        let mentions = |text: &str, needle: &str| text.matches(needle).count();

        for _ in 0..2 {
            let response = activate(Json(RtkActivateRequest {
                agents: agents.clone(),
            }))
            .await
            .0
            .data
            .expect("activation answer");
            assert!(response.success, "{}", response.stderr);
        }
        let claude = read(".claude/settings.json");
        assert_eq!(mentions(&claude, "rtk hook claude"), 1, "{claude}");
        assert_eq!(mentions(&claude, "echo user-hook"), 1, "{claude}");
        assert_eq!(read(".codex/hooks.json"), USER_HOOKS);
        let agents_md = read(".codex/AGENTS.md");
        assert!(agents_md.starts_with(USER_AGENTS), "{agents_md}");
        assert_eq!(mentions(&agents_md, "RTK.md"), 1, "{agents_md}");
        assert!(!read(".codex/RTK.md").is_empty());
        let gemini = json(".gemini/settings.json");
        assert_eq!(gemini["theme"], "Dracula");
        assert_eq!(
            gemini["hooks"]["AfterTool"][0]["hooks"][0]["command"],
            "echo mine"
        );
        assert_eq!(gemini["hooks"]["BeforeTool"][1], gemini_entry(&home));
        assert_eq!(read(".gemini/GEMINI.md"), "# Mine\n\nKeep diffs small.\n");
        assert!(!read(".gemini/hooks/rtk-hook-gemini.sh").is_empty());

        let response = deactivate(Json(RtkActivateRequest { agents }))
            .await
            .0
            .data
            .expect("removal answer");
        assert!(response.success, "{}", response.stderr);
        let claude = json(".claude/settings.json");
        assert_eq!(claude["permissions"]["allow"][0], "Bash(ls:*)");
        assert_eq!(claude["hooks"]["PreToolUse"][0]["hooks"][0], user_hook);
        assert!(!read(".claude/settings.json").contains("rtk"));
        assert_eq!(read(".codex/hooks.json"), USER_HOOKS);
        assert_eq!(read(".codex/AGENTS.md"), USER_AGENTS);
        assert_eq!(read_rel(&home, ".codex/RTK.md"), None);
        assert_eq!(read(".gemini/settings.json"), USER_GEMINI_SETTINGS);
        assert_eq!(read(".gemini/GEMINI.md"), "# Mine\n\nKeep diffs small.\n");
        assert_eq!(read_rel(&home, ".gemini/hooks/rtk-hook-gemini.sh"), None);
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
