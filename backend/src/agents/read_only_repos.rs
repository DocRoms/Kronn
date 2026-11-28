use std::path::{Path, PathBuf};

use crate::models::AgentType;

/// Files and folders outside the root that Kronn (or the agent CLI it
/// launches) owns: root pointers, per-agent instruction and MCP config.
pub const KRONN_OWNED: &[&str] = &[
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    ".cursorrules",
    ".cursor",
    ".windsurfrules",
    ".clinerules",
    ".github/copilot-instructions.md",
    ".github/instructions",
    ".kiro",
    ".vibe",
    ".claude",
    ".codex",
    ".gemini",
    ".opencode",
    ".mcp.json",
    "opencode.json",
    "opencode.jsonc",
    ".kronn",
];

/// Invocation-local policy shared by the adapters and direct CLI route.
#[derive(Debug)]
pub struct ReadOnlyRepos {
    roots: Vec<PathBuf>,
    /// KT-1491 — checkouts a human granted `code` on: opened writable next to
    /// the working directory, their credential files kept out of reach.
    code_roots: Vec<PathBuf>,
    /// The secrets found in each room root at the launch (selected under the
    /// room-wide settings byte budget), scanned once in `resolve_room` so
    /// `args()` walks nothing.
    scanned: Vec<(PathBuf, Vec<String>)>,
    /// `core.hooksPath` of each code root when it points inside the checkout:
    /// a hook the agent edits runs later, outside its sandbox.
    code_hooks: Vec<PathBuf>,
    /// KT-1971 — granted projects this launch does not open: their directory
    /// is closed whole to the agent's shell.
    closed_roots: Vec<PathBuf>,
    /// A room's policy: the secrets of every opened checkout stay unreadable,
    /// whatever its level (`read`, `plan` or `code`).
    guard_secrets: bool,
    /// Use paths relative to the primary working directory when they are shorter.
    /// This is enabled only when the mandatory absolute-path policy would exceed
    /// the room-wide settings byte budget.
    compact_paths: bool,
    /// KT-1587 — the plain `dirs` Kronn granted this launch (a workflow step's
    /// run artifacts directory), canonical. The typed source of the run
    /// artifacts grant: nothing reads it back out of the arguments.
    granted_dirs: Vec<PathBuf>,
}

/// What stays out of the agent's reach inside a checkout it may edit: the
/// project's secrets and the MCP configs Kronn writes there (they carry another
/// project's tokens). A code grant opens the checkout's code, never these. They
/// are denied whether or not they exist yet: a file created during the turn (by
/// the agent's shell, or by Kronn writing an MCP config) is as closed as one
/// that was there.
const CODE_ROOT_CREDENTIAL_FILES: &[&str] = &[
    ".env",
    ".mcp.json",
    ".ai/mcp",
    ".kiro/settings/mcp.json",
    ".gemini/settings.json",
    ".vibe/config.toml",
    ".codex/config.toml",
    ".kronn",
];

/// What a later program runs or loads, so a write there is a write outside the
/// sandbox: a Git hook or config (`core.fsmonitor`, `core.sshCommand`), the
/// usual hook managers' files (husky, `.githooks`, lefthook), direnv, the
/// editor's settings. Added to the agent CLIs' own files
/// (`step_remit::KRONN_OWNED`: `.claude` hooks, `.cursor`, `.opencode`,
/// `opencode.json`, the instruction files). The common Git directory of a
/// linked worktree lies outside its checkout, so it is not in `allowWrite`
/// either, unless the granted project is a linked worktree of the room's own
/// repository: then it is `<work_dir>/.git`, writable with the working
/// directory. `core.hooksPath` is read at the launch for a hooks directory
/// elsewhere in the tree (`code_hooks`).
const CODE_ROOT_EXECUTABLE_PATHS: &[&str] = &[
    ".git",
    ".envrc",
    ".vscode",
    ".husky",
    ".githooks",
    "lefthook.yml",
    "lefthook.yaml",
    "lefthook-local.yml",
    ".lefthook",
    ".lefthook.yml",
];

/// File names that are secrets wherever they sit in a checkout (a monorepo's
/// `apps/api/.env`). Mirrors `acp::secret_files::is_secret_file`, as patterns:
/// a deny rule is matched on a name, so a file that does not exist yet is covered.
/// A versioned template (`.env.example`) is refused with the rest here: a deny
/// rule cannot carve out an exception.
const SECRET_FILE_GLOBS: &[&str] = &[
    ".env*",
    "*.env",
    "*.pem",
    "*.key",
    "id_rsa*",
    "id_ed25519*",
    "id_ecdsa*",
    "id_dsa*",
    "*.p12",
    "*.pfx",
    ".netrc",
    ".npmrc",
    ".pgpass",
    "credentials",
    "credentials.json",
    ".mcp.json",
    "encryption_key",
    "human-admin-secret",
    "trust-proof.json",
    "secrets.toml",
    "kronn.db*",
    // `app.env.production`: the name has `.env.` in the middle.
    "*.env.*",
];

/// Directories whose whole content is a secret, wherever they sit (a name, or
/// two names in a row: Kronn's backups).
const SECRET_DIR_NAMES: &[&str] = &[".ssh", ".aws", ".kronn/backups"];

/// Bounds of the scan for the secrets already in a checkout.
const SCAN_MAX_DEPTH: usize = 8;
const SCAN_MAX_ENTRIES: usize = 20_000;
const SCAN_SKIPPED_DIRS: &[&str] = &[".git", "node_modules", "target"];
/// What a settings document may weigh as a command-line argument. Linux limits
/// one argument to 128 KiB; a larger document is handed over as a file
/// (KT-1971). Optional scan literals a pattern already covers stay within it.
pub const SETTINGS_INLINE_MAX_BYTES: usize = 96 * 1024;

/// Bound of the whole settings document, the vault rules included. Every
/// granted project adds a fixed block of rules (about 5 KB read-only, 30 KB for
/// `code`). The CLI refuses a settings file above 2 MiB ("Settings file exceeds
/// the 2MiB limit", Claude Code 2.1.329) and was measured with a 1.9 MB
/// document of 27 000 rules; the bound keeps room for the rules a launch adds.
pub const ROOM_SETTINGS_MAX_BYTES: usize = 1920 * 1024;

/// What the CLI's own sandbox carries. Its `denyRead` and `denyWrite` paths
/// become one sandbox profile handed to every command the agent runs: on macOS
/// (Claude Code 2.1.329) a shell still starts with 1 397 paths of 124 KB in all,
/// and no longer with 1 669 paths of 149 KB (`sandbox_apply: Invalid argument`,
/// then `E2BIG`). A read-only project costs about 33 paths, one open for editing
/// about 125.
pub const SANDBOX_PATHS_MAX: usize = 1200;
/// Paths the hand-over itself adds once the rules are fitted: the directory of
/// the settings file, as named and as resolved.
const SANDBOX_PATHS_OF_THE_FILE: usize = 2;
pub const SANDBOX_PATH_BYTES_MAX: usize = 100 * 1024;
/// The share of it the projects' fixed rules may take, the rest being left to
/// the secrets a scan finds.
const SANDBOX_SHARE_OF_ROOTS: usize = 85;

/// Paths and bytes the document's sandbox would carry.
fn sandbox_weight(document: &str) -> (usize, usize) {
    // A document that does not parse holds nothing: it weighs beyond any bound.
    let Ok(settings) = serde_json::from_str::<serde_json::Value>(document) else {
        return (usize::MAX / 200, usize::MAX / 200);
    };
    ["denyRead", "denyWrite"]
        .into_iter()
        .filter_map(|list| settings["sandbox"]["filesystem"][list].as_array())
        .flatten()
        .filter_map(|path| path.as_str())
        .fold((0, 0), |(paths, bytes), path| {
            (paths + 1, bytes + path.len())
        })
}

fn sandbox_holds(document: &str, percent: usize) -> bool {
    let (paths, bytes) = sandbox_weight(document);
    (paths + SANDBOX_PATHS_OF_THE_FILE) * 100 <= SANDBOX_PATHS_MAX * percent
        && (bytes + SANDBOX_PATHS_OF_THE_FILE * 256) * 100 <= SANDBOX_PATH_BYTES_MAX * percent
}

/// What the CLI accepts as a settings file.
const CLAUDE_SETTINGS_FILE_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Where the settings documents too large for an argument are written.
const LAUNCH_SETTINGS_DIR: &str = "launch-settings";
/// A document no launch wrote again for this long is removed.
const LAUNCH_SETTINGS_KEPT: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);

fn launch_settings_dir() -> Result<PathBuf, String> {
    crate::core::config::config_dir()
        .map(|dir| dir.join(LAUNCH_SETTINGS_DIR))
        .map_err(|error| format!("no Kronn data directory for the launch settings: {error}"))
}

/// Hand a settings document over as a file when it is too large for an
/// argument: the `--settings` value becomes the path of a private file named
/// after its content, in a directory the document itself closes to the agent.
/// Only a document that enables the CLI's own sandbox, which only a Claude
/// launch carries: any other launch may be wrapped in Kronn's sandbox, which
/// hides the data directory from the process.
/// On failure the document stays inline with every rule: the launch then runs
/// as before, or is refused by the system's argument limit.
///
/// Called on the command line the process receives, at the spawn: everything
/// that reads the launch's settings before (its sandbox, the vault rules)
/// reads the document itself.
pub fn spill_large_settings(args: &mut [String]) {
    let Some(at) = args
        .windows(2)
        .position(|pair| pair[0] == "--settings" && pair[1].starts_with('{'))
        .map(|at| at + 1)
    else {
        return;
    };
    if args[at].len() <= SETTINGS_INLINE_MAX_BYTES {
        return;
    }
    // A launch without a sandbox of its own may be wrapped in Kronn's, which
    // hides the data directory from the process: its document stays inline.
    let own_sandbox = serde_json::from_str::<serde_json::Value>(&args[at])
        .is_ok_and(|settings| settings["sandbox"]["enabled"] == true);
    if !own_sandbox {
        return;
    }
    match write_launch_settings(&args[at]) {
        Ok(path) => args[at] = path.display().to_string(),
        Err(error) => tracing::error!(%error, "launch settings kept inline"),
    }
}

fn write_launch_settings(document: &str) -> Result<PathBuf, String> {
    use sha2::Digest;
    let dir = launch_settings_dir()?;
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    // A link planted at that name would send the rules elsewhere.
    let is_dir = std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.file_type().is_dir());
    if !is_dir {
        return Err(format!("{} is not a directory", dir.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("cannot close {}: {error}", dir.display()))?;
    }
    let mut settings: serde_json::Value = serde_json::from_str(document)
        .map_err(|error| format!("settings are not JSON: {error}"))?;
    // The agent never rewrites the rules it runs under: the directory as
    // Kronn names it and as the system resolves it (a sandbox matches the
    // resolved path).
    let resolved = dir
        .canonicalize()
        .map_err(|error| format!("cannot resolve {}: {error}", dir.display()))?;
    let mut closed = vec![dir.display().to_string()];
    push_unique_string(&mut closed, resolved.display().to_string());
    let deny = settings["permissions"]["deny"]
        .as_array_mut()
        .ok_or("settings carry no deny list")?;
    for root in &closed {
        for tool in ["Edit", "Write"] {
            deny.push(rule(tool, root, "**").into());
        }
    }
    match settings["sandbox"]["filesystem"]["denyWrite"].as_array_mut() {
        Some(paths) => {
            for root in closed {
                if !paths.iter().any(|path| path == root.as_str()) {
                    paths.push(root.into());
                }
            }
        }
        None => return Err("sandboxed settings carry no denyWrite list".into()),
    }
    let document = settings.to_string();
    if document.len() > CLAUDE_SETTINGS_FILE_MAX_BYTES {
        return Err(format!(
            "the Claude settings need {} bytes, above the {CLAUDE_SETTINGS_FILE_MAX_BYTES}-byte limit of a settings file",
            document.len()
        ));
    }
    let name: String = sha2::Sha256::digest(document.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let path = resolved.join(format!("{name}.json"));
    // Always rewritten: a file of that name is never trusted for its content.
    crate::core::atomic_file::atomic_write(&path, &document)?;
    forget_old_launch_settings(&resolved, &path);
    Ok(path)
}

fn forget_old_launch_settings(dir: &Path, written: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let old = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > LAUNCH_SETTINGS_KEPT)
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Read again at the last moment: another launch may just have
        // rewritten it.
        if path != written && old(&path) && old(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Debug, Default)]
struct ScannedSecrets {
    /// Existing secrets no configured pattern names. They must never be dropped:
    /// when literals do not fit, their containing directories are denied.
    unnamed: Vec<PathBuf>,
    /// Existing secrets already protected by a name pattern. Literal paths add
    /// defence in depth only while the shared byte budget has room.
    named: Vec<PathBuf>,
}

/// A Claude permission rule for `tool` on `rel`, below `root`. Absolute roots
/// keep Claude's `//abs/path` spelling; compact roots are relative to the primary
/// working directory.
fn rule(tool: &str, root: &str, rel: &str) -> String {
    let path = if root.starts_with('/') {
        format!("/{root}/{rel}")
    } else {
        format!("{root}/{rel}")
    };
    format!("{tool}({path})")
}

/// Rules refusing `tools` on a name and, for a directory, its content: at the
/// top of the checkout and at any depth (`**/`).
fn rules_for_name(tools: &[&str], root: &str, name: &str, subtree: bool) -> Vec<String> {
    let mut rules = Vec::new();
    for tool in tools {
        for prefix in ["", "**/"] {
            rules.push(rule(tool, root, &format!("{prefix}{name}")));
            if subtree {
                rules.push(rule(tool, root, &format!("{prefix}{name}/**")));
            }
        }
    }
    rules
}

/// Claude permission rules refusing the secrets of a checkout to `tools`.
fn secret_rules(tools: &[&str], root: &str) -> Vec<String> {
    let mut rules = Vec::new();
    for tool in tools {
        for name in CODE_ROOT_CREDENTIAL_FILES {
            // `.env` is the pattern `.env*`: its variants too.
            let name = if *name == ".env" { ".env*" } else { name };
            rules.push(rule(tool, root, name));
            rules.push(rule(tool, root, &format!("{name}/**")));
        }
    }
    for name in SECRET_FILE_GLOBS {
        rules.extend(rules_for_name(tools, root, name, false));
    }
    for name in SECRET_DIR_NAMES {
        rules.extend(rules_for_name(tools, root, name, true));
    }
    rules
}

/// What a later program runs, at the top and at any depth.
fn executable_names() -> impl Iterator<Item = &'static &'static str> {
    CODE_ROOT_EXECUTABLE_PATHS.iter().chain(KRONN_OWNED)
}

/// Claude permission rules refusing writes to what a later program runs.
fn executable_rules(root: &Path, settings_root: &str, hooks: &[PathBuf]) -> Vec<String> {
    let mut rules = Vec::new();
    for name in executable_names() {
        rules.extend(rules_for_name(
            &["Edit", "Write"],
            settings_root,
            name,
            true,
        ));
    }
    for hooks in hooks.iter().filter(|hooks| hooks.starts_with(root)) {
        if let Ok(rel) = hooks.strip_prefix(root) {
            for tool in ["Edit", "Write"] {
                rules.push(rule(tool, settings_root, &rel.display().to_string()));
                rules.push(rule(tool, settings_root, &format!("{}/**", rel.display())));
            }
        }
    }
    rules
}

/// Claude permission patterns of a code root: the secrets refused to Read, Edit
/// and Write, what a later program runs refused to Edit and Write.
fn code_root_deny_rules(root: &Path, settings_root: &str, hooks: &[PathBuf]) -> Vec<String> {
    let mut rules = secret_rules(&["Read", "Edit", "Write"], settings_root);
    rules.extend(executable_rules(root, settings_root, hooks));
    rules
}

/// The secrets of a checkout for the OS sandbox (denyRead; denyWrite on a code
/// root): the fixed credential paths whether or not they exist (Seatbelt takes a
/// path that is not there yet), patterns for the names at any depth (honoured
/// where the sandbox supports them), and the secrets found now by a bounded scan,
/// as literal paths (`scanned`, selected under the room byte budget) that hold
/// wherever patterns do not.
fn secret_sandbox_paths(settings_root: &str, scanned: &[String]) -> Vec<String> {
    let mut paths: Vec<String> = CODE_ROOT_CREDENTIAL_FILES
        .iter()
        .map(|name| format!("{settings_root}/{name}"))
        .collect();
    for name in SECRET_FILE_GLOBS.iter().chain(SECRET_DIR_NAMES) {
        paths.push(format!("{settings_root}/**/{name}"));
    }
    paths.extend(scanned.iter().cloned());
    paths
}

/// What a code root's shell may not write besides its secrets.
fn executable_sandbox_paths(
    root: &Path,
    settings_root: &str,
    hooks: &[PathBuf],
    work_dir: &Path,
    compact: bool,
) -> Vec<String> {
    let mut paths: Vec<String> = hooks
        .iter()
        .filter(|hooks| hooks.starts_with(root))
        .map(|hooks| settings_path(hooks, work_dir, compact))
        .collect();
    for name in executable_names() {
        paths.push(format!("{settings_root}/{name}"));
        paths.push(format!("{settings_root}/**/{name}"));
    }
    paths
}

/// The secrets a checkout holds now: a breadth-first, bounded walk (depth, entry
/// count, no link followed, no dependency or Git directory entered). A dangling
/// link named like a secret is one. Shallowest first.
fn existing_secrets(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
    let mut seen = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN_MAX_ENTRIES {
                return found;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            if path.to_str().is_none() {
                continue;
            }
            if crate::acp::secret_files::is_secret_file(relative) {
                found.push(path);
                continue;
            }
            let skipped = entry
                .file_name()
                .to_str()
                .is_some_and(|name| SCAN_SKIPPED_DIRS.contains(&name));
            if kind.is_dir() && !skipped && depth < SCAN_MAX_DEPTH {
                queue.push_back((path, depth + 1));
            }
        }
    }
    found
}

/// `name` against a pattern with `*` only at its ends (`.env*`, `*.pem`,
/// `*.env.*`), case-sensitively, as the sandbox's own glob does.
fn name_matches(pattern: &str, name: &str) -> bool {
    let core = pattern.trim_matches('*');
    match (pattern.starts_with('*'), pattern.ends_with('*')) {
        (true, true) => name.contains(core),
        (true, false) => name.ends_with(core),
        (false, true) => name.starts_with(core),
        (false, false) => name == core,
    }
}

/// True when the `**/` patterns of [`SECRET_FILE_GLOBS`] / [`SECRET_DIR_NAMES`]
/// name this path (relative to its root) once the cap leaves it out of the
/// literal list. `is_secret_file` also matches what they do not: other letter
/// cases (`PROD.PEM`) and the like.
fn named_by_patterns(relative: &Path) -> bool {
    let names: Vec<&str> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let Some(last) = names.last() else {
        return false;
    };
    SECRET_FILE_GLOBS
        .iter()
        .any(|pattern| name_matches(pattern, last))
        || SECRET_DIR_NAMES.iter().any(|dir| {
            let wanted: Vec<&str> = dir.split('/').collect();
            names.windows(wanted.len()).any(|window| window == wanted)
        })
}

/// A lexical path from `base` to `path`. Both inputs are canonical directories or
/// descendants, so no symlink is resolved here.
fn relative_path(path: &Path, base: &Path) -> Option<PathBuf> {
    let path: Vec<_> = path.components().collect();
    let base: Vec<_> = base.components().collect();
    let common = path
        .iter()
        .zip(&base)
        .take_while(|(left, right)| left == right)
        .count();
    if common == 0 {
        return None;
    }
    let mut relative = PathBuf::new();
    for _ in common..base.len() {
        relative.push("..");
    }
    for component in &path[common..] {
        relative.push(component.as_os_str());
    }
    (!relative.as_os_str().is_empty()).then_some(relative)
}

/// The path placed in Claude settings. Absolute paths preserve the existing
/// policy. Under pressure, a shorter lexical path is safe because Claude anchors
/// relative permission and sandbox paths at the primary working directory.
fn settings_path(path: &Path, work_dir: &Path, compact: bool) -> String {
    let absolute = path.display().to_string();
    if !compact {
        return absolute;
    }
    if path == work_dir {
        return ".".into();
    }
    relative_path(path, work_dir)
        .map(|path| path.display().to_string())
        .filter(|relative| relative.len() < absolute.len())
        .unwrap_or(absolute)
}

/// Replace paths by their directories, or directories by their parents, one
/// level at a time. The checkout root is the last resort.
fn collapse_once(root: &Path, paths: &[PathBuf]) -> Vec<PathBuf> {
    let parent_of = |path: &PathBuf| {
        path.parent()
            .filter(|parent| parent.starts_with(root))
            .unwrap_or(root)
            .to_path_buf()
    };
    let mut current: Vec<PathBuf> = Vec::new();
    for path in paths {
        let dir = parent_of(path);
        if !current.contains(&dir) {
            current.push(dir);
        }
    }
    current
}

/// The existing secrets of a room root, partitioned by whether a mandatory name
/// pattern already protects them. The shared byte budget is assigned only after
/// every root has been scanned.
fn scan_secrets(root: &Path) -> ScannedSecrets {
    let (named, unnamed) = existing_secrets(root)
        .into_iter()
        .partition(|path| path.strip_prefix(root).is_ok_and(named_by_patterns));
    ScannedSecrets { unnamed, named }
}

/// Where a checkout's `core.hooksPath` leads.
#[derive(Debug, PartialEq, Eq)]
enum HooksPath {
    /// Unset, or a directory outside the checkout (not in `allowWrite`).
    Elsewhere,
    /// Inside the checkout: every path an agent could replace to plant a hook
    /// (the configured path, where it really lies, and each link on the way).
    Inside(Vec<PathBuf>),
    /// The checkout itself: every file would be a hook.
    Root,
}

/// `core.hooksPath` of a checkout. Read with plain `git config` (it runs nothing).
fn hooks_path(root: &Path) -> Result<HooksPath, String> {
    let output = crate::core::cmd::git_cmd()
        .arg("-C")
        .arg(root)
        .args(["config", "--type=path", "--get", "core.hooksPath"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .output()
        .map_err(|error| format!("Cannot read the checkout's hooks setting: {error}"))?;
    let configured = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() || configured.is_empty() {
        return Ok(HooksPath::Elsewhere);
    }
    let mut resolved = PathBuf::new();
    for component in root.join(&configured).components() {
        match component {
            std::path::Component::ParentDir => {
                resolved.pop();
            }
            std::path::Component::CurDir => {}
            other => resolved.push(other),
        }
    }
    let real = resolved.canonicalize().unwrap_or_else(|_| resolved.clone());
    if real == root || resolved == root {
        return Ok(HooksPath::Root);
    }
    let mut paths = Vec::new();
    // A link on the way (`hooks -> .config/hooks`, or `tools -> scripts` for
    // `tools/hooks`) is as editable as the directory: the agent replaces the
    // link by a real directory of its own. Each one is closed, root first.
    if let Ok(relative) = resolved.strip_prefix(root) {
        let mut walked = root.to_path_buf();
        for component in relative.components() {
            walked.push(component);
            let is_link = std::fs::symlink_metadata(&walked)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false);
            if is_link && walked != resolved {
                paths.push(walked.clone());
            }
        }
        paths.push(resolved.clone());
    }
    if real.starts_with(root) {
        paths.push(real);
    }
    paths.dedup();
    Ok(if paths.is_empty() {
        HooksPath::Elsewhere
    } else {
        HooksPath::Inside(paths)
    })
}

/// A code root may not contain, or be inside, the Kronn data directory (or the
/// backup directory): its shell would write the vault from there.
fn refuse_protected_overlap(root: &Path) -> Result<(), String> {
    for protected in crate::core::trust_sandbox::protected_dirs() {
        if root.starts_with(&protected) || protected.starts_with(root) {
            return Err(format!(
                "the project checkout {} overlaps the Kronn data directory ({}): it is not opened for editing",
                root.display(),
                protected.display()
            ));
        }
    }
    Ok(())
}

fn push_unique_string(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

/// A registered project's Git checkout that passed validation: the canonical
/// root and the identity (device, inode, birth time) it had then. The launch opens this
/// root, never the path the project was registered under, and refuses it if
/// the directory behind it is no longer the one that was validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedCheckout {
    root: PathBuf,
    device: u64,
    inode: u64,
    /// Linux reuses a freed inode at once, so a checkout replaced at the same
    /// path keeps (device, inode); its creation time does not.
    born: Option<std::time::SystemTime>,
    /// KT-1491 — opened for the agent to edit (a `code` grant), not read-only.
    writable: bool,
    /// KT-1971 — granted, but beyond what the launch's sandbox carries: not
    /// opened, and its whole directory closed to the agent's shell.
    closed: bool,
}

impl VerifiedCheckout {
    /// Validate a registered project path as an openable checkout: a path
    /// that is, or passes through, a symbolic link is refused (it could lead
    /// to another project's checkout), as is anything that is not the root of
    /// a Git checkout or overlaps the working directory.
    pub fn verify(agent: &AgentType, work_dir: &Path, location: &str) -> Result<Self, String> {
        check_platform(agent)?;
        let work_dir = canonical_directory(work_dir)?;
        let path = crate::core::scanner::resolve_host_path(location);
        if !path.is_absolute() || location.trim().is_empty() {
            return Err(format!(
                "a project checkout needs an absolute local path: {location:?}"
            ));
        }
        refuse_redirection(&path)?;
        let root = canonical_directory(&path)?;
        refuse_overlap(&root, &work_dir)?;
        let output = crate::core::cmd::project_git_cmd()
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "--path-format=absolute", "--show-toplevel"])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .output()
            .map_err(|error| format!("Cannot inspect the checkout's Git metadata: {error}"))?;
        let toplevel = String::from_utf8(output.stdout)
            .map_err(|_| "a project checkout's Git paths must be UTF-8".to_string())?;
        if !output.status.success()
            || canonical_directory(Path::new(toplevel.trim()))
                .ok()
                .as_ref()
                != Some(&root)
        {
            return Err(format!(
                "a project checkout must be the root of a Git checkout: {}",
                root.display()
            ));
        }
        let (device, inode, born) = identity(&root)?;
        Ok(Self {
            root,
            device,
            inode,
            born,
            writable: false,
            closed: false,
        })
    }

    /// The same validated checkout, opened for editing (a `code` grant): refused
    /// when it overlaps the Kronn data directory.
    pub fn writable(mut self) -> Result<Self, String> {
        refuse_protected_overlap(&self.root)?;
        self.writable = true;
        Ok(self)
    }

    /// The checkout sets `core.hooksPath` to its own root, so every file in it
    /// would be a hook: a `code` grant cannot open it for editing. The room gets
    /// it read-only and is told why.
    /// A granted project whose path is no openable checkout (a link, a plain
    /// directory, …), closed where it resolves: the launch denies the directory
    /// the path leads to. `None` when it leads to none.
    pub fn closed_at(location: &str) -> Option<Self> {
        // The same hosts as an opened checkout (`check_platform`).
        if cfg!(windows) {
            return None;
        }
        let path = crate::core::scanner::resolve_host_path(location);
        if !path.is_absolute() || location.trim().is_empty() {
            return None;
        }
        // A sandbox path is no permission rule: parentheses are plain there.
        // Only what a sandbox would read as a pattern cannot be named.
        let root = path.canonicalize().ok()?;
        if !root.is_dir()
            || root
                .to_str()?
                .contains(['*', '?', '[', ']', '{', '}', '\\', '\n', '\r'])
        {
            return None;
        }
        let (device, inode, born) = identity(&root).ok()?;
        Some(Self {
            root,
            device,
            inode,
            born,
            writable: false,
            closed: true,
        })
    }

    /// Whether the launch can deny this directory whole: not when it holds
    /// what the agent itself needs, nor when it lies in the working directory.
    pub fn closable(&self, needs: &LaunchNeeds) -> bool {
        needs.allow_closing(&self.root)
    }

    /// The same checkout left out of a launch: nothing in it is read or written.
    pub fn closed(mut self) -> Self {
        self.writable = false;
        self.closed = true;
        self
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn hooks_at_root(&self) -> bool {
        matches!(hooks_path(&self.root), Ok(HooksPath::Root))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn is_writable(&self) -> bool {
        self.writable
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory behind the validated root is still the validated one.
    fn still_holds(&self) -> Result<(), String> {
        refuse_redirection(&self.root)?;
        let again = canonical_directory(&self.root)?;
        if again != self.root || identity(&again)? != (self.device, self.inode, self.born) {
            return Err(format!(
                "the project checkout {} changed since it was validated; it is not opened",
                self.root.display()
            ));
        }
        Ok(())
    }
}

fn check_platform(agent: &AgentType) -> Result<(), String> {
    if !matches!(agent, AgentType::ClaudeCode | AgentType::Codex) {
        return Err("read_only_repos requires Claude Code or Codex".into());
    }
    if cfg!(windows) {
        return Err("read_only_repos requires a native macOS or Linux runner".into());
    }
    Ok(())
}

/// What a launch reads and writes whatever it is granted, as resolved paths:
/// its working directory and the Git directory behind it (a linked worktree
/// keeps its history in the main checkout), the home directory (the CLI's own
/// state), the Kronn data directory (the settings handed over as a file) and
/// the temporary directory. Denying a directory denies all it holds.
/// System directories a launch cannot lose: a folder that is, or holds, one
/// of them is never closed, were it registered as a project.
const SYSTEM_DIRS: &[&str] = &[
    "/etc",
    "/var",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/usr/lib",
    "/usr/share",
    "/usr/libexec",
    "/opt",
    "/dev",
    "/proc",
    "/sys",
    "/run",
    "/nix",
    "/System",
    "/Library",
];

/// The Git directory a linked worktree keeps outside its checkout.
fn git_common_dir(checkout: &Path) -> Option<PathBuf> {
    // lane-git-allow: a read in the registered checkout or the room's own directory
    crate::core::cmd::project_git_cmd()
        .arg("-C")
        .arg(checkout)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|path| PathBuf::from(path.trim()))
        .filter(|path| path.is_absolute())
        .map(|path| path.canonicalize().unwrap_or(path))
}

#[derive(Debug, Clone)]
pub struct LaunchNeeds {
    work_dir: PathBuf,
    held: Vec<PathBuf>,
}

impl LaunchNeeds {
    pub fn of(work_dir: &Path) -> Self {
        let resolved = |path: PathBuf| path.canonicalize().unwrap_or(path);
        let work_dir = resolved(work_dir.to_path_buf());
        let git_dir = git_common_dir(&work_dir);
        let held = [
            git_dir,
            crate::core::child_env::var_os("HOME").map(PathBuf::from),
            crate::core::config::config_dir().ok(),
            Some(std::env::temp_dir()),
            std::env::current_exe().ok(),
        ]
        .into_iter()
        .flatten()
        // Where the commands the agent runs live.
        .chain(
            crate::core::child_env::var_os("PATH")
                .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
                .unwrap_or_default(),
        )
        // What every program reads, on macOS and on Linux.
        .chain(SYSTEM_DIRS.iter().map(PathBuf::from))
        .map(resolved)
        .collect();
        Self { work_dir, held }
    }

    /// An opened linked worktree reads its history in its main checkout,
    /// which the launch therefore cannot close either.
    pub fn with_worktrees<'a>(mut self, opened: impl IntoIterator<Item = &'a Path>) -> Self {
        self.held.extend(
            opened
                .into_iter()
                .filter(|root| root.join(".git").is_file())
                .filter_map(git_common_dir),
        );
        self
    }

    /// Whether the directory can be denied whole.
    pub fn allow_closing(&self, root: &Path) -> bool {
        // `/usr`, `/opt`, a volume: never a project to close whole.
        root.components().count() > 2
            && !self.work_dir.starts_with(root)
            && !root.starts_with(&self.work_dir)
            && !self.held.iter().any(|needed| needed.starts_with(root))
    }
}

fn refuse_overlap(root: &Path, work_dir: &Path) -> Result<(), String> {
    // Denying writes on an ancestor would also deny the worktree.
    if work_dir.starts_with(root) || root.starts_with(work_dir) {
        return Err(format!(
            "read_only_repos path {} overlaps the writable working directory {}",
            root.display(),
            work_dir.display()
        ));
    }
    Ok(())
}

/// No component of `path`, itself included, may be a symbolic link, nor a
/// `.`/`..` step: resolving one of them is how a registered project path ends
/// up naming another project's checkout.
fn refuse_redirection(path: &Path) -> Result<(), String> {
    let mut walked = PathBuf::new();
    for component in path.components() {
        if matches!(
            component,
            std::path::Component::CurDir | std::path::Component::ParentDir
        ) {
            return Err(format!(
                "a project checkout path cannot contain `.` or `..`: {}",
                path.display()
            ));
        }
        walked.push(component);
        let metadata = std::fs::symlink_metadata(&walked).map_err(|error| {
            format!(
                "Cannot inspect the project checkout path {}: {error}",
                walked.display()
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "the project checkout path {} goes through a symbolic link ({}); it is not opened",
                path.display(),
                walked.display()
            ));
        }
    }
    Ok(())
}

type Identity = (u64, u64, Option<std::time::SystemTime>);

#[cfg(unix)]
fn identity(path: &Path) -> Result<Identity, String> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("Cannot inspect {}: {error}", path.display()))?;
    Ok((metadata.dev(), metadata.ino(), metadata.created().ok()))
}

#[cfg(not(unix))]
fn identity(_path: &Path) -> Result<Identity, String> {
    Err("read_only_repos requires a native macOS or Linux runner".into())
}

impl ReadOnlyRepos {
    #[cfg(any(test, feature = "test-support"))]
    pub fn resolve(
        agent: &AgentType,
        work_dir: &Path,
        declared: &[String],
    ) -> Result<Option<Self>, String> {
        Self::resolve_with_dirs(agent, work_dir, declared, &[])
    }

    /// `declared` Git checkouts plus plain `dirs` (no Git metadata, e.g. the
    /// run's artifacts directory), all read-only under one policy.
    pub fn resolve_with_dirs(
        agent: &AgentType,
        work_dir: &Path,
        declared: &[String],
        dirs: &[String],
    ) -> Result<Option<Self>, String> {
        if declared.is_empty() && dirs.is_empty() {
            return Ok(None);
        }
        check_platform(agent)?;
        let work_dir = canonical_directory(work_dir)?;
        let mut roots = Vec::new();
        let mut granted_dirs = Vec::new();
        for location in dirs {
            let path = Path::new(location);
            if !path.is_absolute() {
                return Err(format!(
                    "read-only directory must be absolute: {location:?}"
                ));
            }
            // KT-1587 — a path under the run artifacts root is vetted as given,
            // before `canonicalize` could turn a `..` or a leaf link into a
            // plain run directory. One that fails is no grant at all: it is in
            // neither the roots (so no `--add-dir`, no read entry) nor the
            // typed grant, and the launch runs without it.
            let (root, own_run) = match crate::core::artifacts_reach::vet_run_dir(path) {
                crate::core::artifacts_reach::RunDir::Refused => {
                    tracing::warn!(
                        path = %path.display(),
                        "run artifacts directory refused: not granted to this launch"
                    );
                    continue;
                }
                crate::core::artifacts_reach::RunDir::Own(own) => {
                    (canonical_directory(&own)?, true)
                }
                crate::core::artifacts_reach::RunDir::Elsewhere => {
                    (canonical_directory(path)?, false)
                }
            };
            if work_dir.starts_with(&root) || root.starts_with(&work_dir) {
                return Err(format!(
                    "read-only directory {} overlaps the writable working directory {}",
                    root.display(),
                    work_dir.display()
                ));
            }
            if own_run {
                push_unique(&mut granted_dirs, root.clone());
            }
            push_unique(&mut roots, root);
        }
        for location in declared {
            let path = crate::core::scanner::resolve_host_path(location);
            if !path.is_absolute() || location.trim().is_empty() {
                return Err(format!(
                    "read_only_repos requires an absolute local path: {location:?}"
                ));
            }
            let root = canonical_directory(&path)?;
            // Denying writes on an ancestor would also deny the worktree.
            if work_dir.starts_with(&root) || root.starts_with(&work_dir) {
                return Err(format!(
                    "read_only_repos path {} overlaps the writable working directory {}",
                    root.display(),
                    work_dir.display()
                ));
            }
            push_unique(&mut roots, root.clone());
            // A linked Git worktree stores its history outside its checkout.
            let output = crate::core::cmd::project_git_cmd()
                .arg("-C")
                .arg(&root)
                .args([
                    "rev-parse",
                    "--path-format=absolute",
                    "--show-toplevel",
                    "--git-dir",
                    "--git-common-dir",
                ])
                .env("GIT_OPTIONAL_LOCKS", "0")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_COMMON_DIR")
                .output()
                .map_err(|error| format!("Cannot inspect read_only_repos Git metadata: {error}"))?;
            if !output.status.success() {
                return Err(format!(
                    "read_only_repos path is not a Git repository: {}",
                    root.display()
                ));
            }
            let metadata = String::from_utf8(output.stdout)
                .map_err(|_| "read_only_repos Git paths must be UTF-8".to_string())?;
            let mut paths = metadata.lines();
            let toplevel = paths
                .next()
                .ok_or("read_only_repos Git checkout root is missing")?;
            if canonical_directory(Path::new(toplevel))? != root {
                return Err(format!(
                    "read_only_repos must name a Git checkout root: {}",
                    root.display()
                ));
            }
            for line in paths {
                let path = canonical_directory(Path::new(line))?;
                if work_dir.starts_with(&path) || path.starts_with(&work_dir) {
                    return Err(
                        "read_only_repos Git metadata overlaps the writable working directory"
                            .into(),
                    );
                }
                if !path.starts_with(&root) {
                    push_unique(&mut roots, path);
                }
            }
        }
        Ok(Some(Self {
            roots,
            code_roots: Vec::new(),
            scanned: Vec::new(),
            code_hooks: Vec::new(),
            guard_secrets: false,
            compact_paths: false,
            closed_roots: Vec::new(),
            granted_dirs,
        }))
    }

    /// KT-1406 — the policy of a discussion's native Claude Code agent: the
    /// granted projects' validated checkouts as read-only roots, and (KT-1491)
    /// the ones granted `code` as writable roots. Each
    /// checkout is checked again here, at the launch: one whose directory is
    /// no longer the validated one is refused. Codex keeps its default
    /// sandbox (its read isolation is a separate work item), so it never gets
    /// a room policy.
    pub fn resolve_room(
        agent: &AgentType,
        work_dir: &Path,
        checkouts: &[VerifiedCheckout],
    ) -> Result<Option<Self>, String> {
        Self::resolve_room_within(agent, work_dir, checkouts, ROOM_SETTINGS_MAX_BYTES)
    }

    /// [`Self::resolve_room`] under a given bound of the settings document.
    pub fn resolve_room_within(
        agent: &AgentType,
        work_dir: &Path,
        checkouts: &[VerifiedCheckout],
        max_bytes: usize,
    ) -> Result<Option<Self>, String> {
        if checkouts.is_empty() {
            return Ok(None);
        }
        let work_dir = canonical_directory(work_dir)?;
        let mut policy = Self::room_rules(agent, &work_dir, checkouts)?;
        // The walk happens here, once, at the launch. Selection happens only
        // after every root has contributed to the same settings byte budget.
        let scans = policy
            .roots
            .iter()
            .chain(&policy.code_roots)
            .map(|root| (root.clone(), scan_secrets(root)))
            .collect::<Vec<_>>();
        policy.fit_scanned_to_room_budget(&work_dir, &scans, max_bytes, true)?;
        Ok(Some(policy))
    }

    /// How many of `checkouts`, in their order, a launch can open: the rules
    /// of each are fixed, and the CLI's sandbox carries only so many
    /// ([`SANDBOX_PATHS_MAX`]). The rest stay closed for that launch instead of
    /// refusing it (KT-1971).
    pub fn checkouts_that_fit(
        agent: &AgentType,
        work_dir: &Path,
        checkouts: &[VerifiedCheckout],
        closed: &[VerifiedCheckout],
    ) -> usize {
        // A small room fits whatever its paths: no Git read to learn it.
        let writable = checkouts
            .iter()
            .filter(|checkout| checkout.writable)
            .count();
        if writable * 150 + (checkouts.len() - writable) * 40 + closed.len() * 2
            <= SANDBOX_PATHS_MAX / 3
        {
            return checkouts.len();
        }
        let fits = |count: usize| {
            count == 0
                || canonical_directory(work_dir)
                    .and_then(|work_dir| {
                        // What is not opened is closed, at two paths a project.
                        let launch: Vec<VerifiedCheckout> = checkouts[..count]
                            .iter()
                            .cloned()
                            .chain(
                                checkouts[count..]
                                    .iter()
                                    .cloned()
                                    .map(VerifiedCheckout::closed),
                            )
                            .chain(closed.iter().cloned())
                            .collect();
                        let policy = Self::room_rules(agent, &work_dir, &launch)?;
                        let args = policy.args(&AgentType::ClaudeCode, &work_dir);
                        let document = policy.settings_document(&args);
                        Ok(document.len() <= ROOM_SETTINGS_MAX_BYTES
                            && sandbox_holds(document, SANDBOX_SHARE_OF_ROOTS))
                    })
                    // What cannot be opened at all is the launch's to refuse.
                    .unwrap_or(true)
        };
        if fits(checkouts.len()) {
            return checkouts.len();
        }
        // The largest prefix that fits: the weight only grows with a project.
        let (mut held, mut over) = (0, checkouts.len());
        while over - held > 1 {
            let middle = held + (over - held) / 2;
            if fits(middle) {
                held = middle;
            } else {
                over = middle;
            }
        }
        held
    }

    /// The roots of a room's checkouts and their fixed rules, no scan made.
    fn room_rules(
        agent: &AgentType,
        work_dir: &Path,
        checkouts: &[VerifiedCheckout],
    ) -> Result<Self, String> {
        if !matches!(agent, AgentType::ClaudeCode) {
            return Err("room checkouts are only opened for Claude Code".into());
        }
        check_platform(agent)?;
        let mut roots = Vec::new();
        let mut code_roots = Vec::new();
        let mut code_hooks = Vec::new();
        let mut closed = Vec::new();
        for checkout in checkouts {
            if checkout.closed {
                push_unique(&mut closed, checkout.root.clone());
                continue;
            }
            checkout.still_holds()?;
            refuse_overlap(&checkout.root, work_dir)?;
            if checkout.writable {
                refuse_protected_overlap(&checkout.root)?;
                // `core.hooksPath` may have changed since the plan: a checkout
                // whose hooks directory is its own root is opened read-only.
                match hooks_path(&checkout.root)? {
                    HooksPath::Root => push_unique(&mut roots, checkout.root.clone()),
                    HooksPath::Inside(paths) => {
                        for path in paths {
                            push_unique(&mut code_hooks, path);
                        }
                        push_unique(&mut code_roots, checkout.root.clone());
                    }
                    HooksPath::Elsewhere => push_unique(&mut code_roots, checkout.root.clone()),
                }
            } else {
                push_unique(&mut roots, checkout.root.clone());
            }
        }
        // A project granted both ways is read-only: the narrower wins.
        code_roots.retain(|root| !roots.contains(root));
        // Closing a directory closes all it holds. One that holds what the
        // agent needs cannot be closed: the plan opens those first, and one
        // still here is left as a directory nobody granted.
        let needs = LaunchNeeds::of(work_dir)
            .with_worktrees(roots.iter().chain(&code_roots).map(PathBuf::as_path));
        // The same project granted twice, one of the two opened: it is opened.
        closed.retain(|root| !roots.contains(root) && !code_roots.contains(root));
        closed.retain(|root| {
            let closable = needs.allow_closing(root);
            if !closable {
                tracing::warn!(
                    "a granted project left out of this launch holds a directory the agent \
                     needs and stays unclosed: {}",
                    root.display()
                );
            }
            closable
        });
        // A project inside one that is left out is closed with it: the
        // narrower wins, as for a project granted both ways.
        roots.retain(|open| !closed.iter().any(|closed| open.starts_with(closed)));
        code_roots.retain(|open| !closed.iter().any(|closed| open.starts_with(closed)));
        // One inside an opened project stays closed: it was left out, and
        // the launch says so. One inside another closed one is already denied.
        let outer = closed.clone();
        closed.retain(|root| {
            !outer
                .iter()
                .any(|other| other != root && root.starts_with(other))
        });
        Ok(Self {
            roots,
            code_roots,
            closed_roots: closed,
            scanned: Vec::new(),
            code_hooks,
            guard_secrets: true,
            compact_paths: false,
            granted_dirs: Vec::new(),
        })
    }

    fn settings_root(&self, root: &Path, work_dir: &Path) -> String {
        settings_path(root, work_dir, self.compact_paths)
    }

    fn settings_document<'a>(&self, args: &'a [String]) -> &'a str {
        let at = args
            .iter()
            .position(|arg| arg == "--settings")
            .expect("Claude room policy has a settings document");
        &args[at + 1]
    }

    /// Select the launch-time scan paths under one byte budget shared by every
    /// room root. Mandatory tool rules, sandbox patterns and vault paths come
    /// first. Existing secrets no pattern names are then kept literally or
    /// collapsed to directories. Pattern-covered literals use only what remains.
    fn fit_scanned_to_room_budget(
        &mut self,
        work_dir: &Path,
        scans: &[(PathBuf, ScannedSecrets)],
        max_bytes: usize,
        may_compact: bool,
    ) -> Result<(), String> {
        self.compact_paths = false;
        self.scanned.clear();
        let absolute = self.args(&AgentType::ClaudeCode, work_dir);
        if may_compact && self.settings_document(&absolute).len() > SETTINGS_INLINE_MAX_BYTES {
            // Paths relative to the working directory only where they keep
            // the document an argument: a file carries absolute paths.
            self.compact_paths = true;
            let compact = self.args(&AgentType::ClaudeCode, work_dir);
            self.compact_paths =
                self.settings_document(&compact).len() <= SETTINGS_INLINE_MAX_BYTES;
        }
        let required = self.args(&AgentType::ClaudeCode, work_dir);
        let mandatory_len = self.settings_document(&required).len();
        if mandatory_len > max_bytes || !sandbox_holds(self.settings_document(&required), 100) {
            return Err(format!(
                "this room is granted too many projects for Claude Code ({} opened, {} for editing): \
                 their protection rules need {mandatory_len} bytes and {} sandbox paths, above \
                 what the agent's sandbox carries ({max_bytes} bytes, {SANDBOX_PATHS_MAX} paths). \
                 Grant fewer projects to the room, or grant them read-only",
                self.roots.len() + self.code_roots.len(),
                self.code_roots.len(),
                sandbox_weight(self.settings_document(&required)).0,
            ));
        }

        // Unnamed secrets may never disappear merely because the room has many
        // roots. Collapse every root one level at a time until all of them fit.
        let mut unnamed: Vec<(PathBuf, Vec<PathBuf>)> = scans
            .iter()
            .map(|(root, scan)| (root.clone(), scan.unnamed.clone()))
            .collect();
        loop {
            self.scanned = unnamed
                .iter()
                .map(|(root, paths)| {
                    (
                        root.clone(),
                        paths
                            .iter()
                            .map(|path| settings_path(path, work_dir, self.compact_paths))
                            .collect(),
                    )
                })
                .collect();
            let args = self.args(&AgentType::ClaudeCode, work_dir);
            let document = self.settings_document(&args);
            if document.len() <= max_bytes && sandbox_holds(document, 100) {
                break;
            }
            let mut changed = false;
            for (root, paths) in &mut unnamed {
                let collapsed = collapse_once(root, paths);
                if collapsed != *paths {
                    *paths = collapsed;
                    changed = true;
                }
            }
            if !changed {
                return Err(format!(
                    "the room's secret paths cannot fit the {}-byte Claude settings limit",
                    max_bytes
                ));
            }
        }

        // Model the exact JSON growth of a string appended to a non-empty array.
        // Both arrays are already non-empty because every guarded root contributes
        // fixed paths and patterns.
        let current = self.args(&AgentType::ClaudeCode, work_dir);
        let settings: serde_json::Value =
            serde_json::from_str(self.settings_document(&current)).expect("settings are JSON");
        let mut deny_read: std::collections::HashSet<String> = settings["sandbox"]["filesystem"]
            ["denyRead"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect();
        let mut deny_write: std::collections::HashSet<String> = settings["sandbox"]["filesystem"]
            ["denyWrite"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect();
        let mut bytes = self.settings_document(&current).len();
        // Paths a pattern already closes: never what makes a file of an
        // argument, nor what fills the sandbox.
        let (mut sandbox_paths, mut sandbox_bytes) =
            sandbox_weight(self.settings_document(&current));
        // A document that is a file anyway keeps them up to the sandbox bound:
        // they are what holds where a sandbox honours no pattern.
        let named_bytes_max = if bytes > SETTINGS_INLINE_MAX_BYTES {
            max_bytes
        } else {
            SETTINGS_INLINE_MAX_BYTES
        };
        for (root, scan) in scans {
            let code = self.code_roots.contains(root);
            for path in &scan.named {
                let path = settings_path(path, work_dir, self.compact_paths);
                let encoded = serde_json::to_string(&path).expect("validated UTF-8 path");
                let read_bytes = usize::from(!deny_read.contains(&path)) * (encoded.len() + 1);
                let write_bytes =
                    usize::from(code && !deny_write.contains(&path)) * (encoded.len() + 1);
                let added = usize::from(read_bytes > 0) + usize::from(write_bytes > 0);
                if bytes + read_bytes + write_bytes > named_bytes_max
                    || sandbox_paths + added + SANDBOX_PATHS_OF_THE_FILE > SANDBOX_PATHS_MAX
                    || sandbox_bytes + added * path.len() + SANDBOX_PATHS_OF_THE_FILE * 256
                        > SANDBOX_PATH_BYTES_MAX
                {
                    continue;
                }
                bytes += read_bytes + write_bytes;
                sandbox_paths += added;
                sandbox_bytes += added * path.len();
                deny_read.insert(path.clone());
                if code {
                    deny_write.insert(path.clone());
                }
                let selected = self
                    .scanned
                    .iter_mut()
                    .find(|(selected_root, _)| selected_root == root)
                    .expect("every scanned root has a selection");
                push_unique_string(&mut selected.1, path);
            }
        }
        let final_args = self.args(&AgentType::ClaudeCode, work_dir);
        let final_len = self.settings_document(&final_args).len();
        if final_len > max_bytes || !sandbox_holds(self.settings_document(&final_args), 100) {
            return Err(format!(
                "the room's Claude settings grew to {final_len} bytes and {} sandbox paths, above \
                 what the agent's sandbox carries ({max_bytes} bytes, {SANDBOX_PATHS_MAX} paths)",
                sandbox_weight(self.settings_document(&final_args)).0
            ));
        }
        // The secrets no pattern names grew it past an argument: a file
        // carries absolute paths, so the selection is made again with them.
        if self.compact_paths && final_len > SETTINGS_INLINE_MAX_BYTES {
            return self.fit_scanned_to_room_budget(work_dir, scans, max_bytes, false);
        }
        Ok(())
    }

    pub fn apply(&self, agent: &AgentType, work_dir: &Path, args: &mut Vec<String>) {
        let prompt = args.pop().expect("command builder ends with a prompt");
        args.retain(|arg| {
            arg != "--dangerously-skip-permissions" && !arg.starts_with("--sandbox=")
        });
        args.extend(self.args(agent, work_dir));
        // KT-1495 — one `--settings` document: the vault rules join the policy's.
        crate::core::vault_guard::fold_vault_into_claude_settings(args, &self.granted_dirs);
        args.push(prompt);
    }

    /// KT-1587 — the directories this launch was granted besides its
    /// checkouts: the typed grant of the run artifacts directory.
    pub fn granted_dirs(&self) -> &[PathBuf] {
        &self.granted_dirs
    }

    fn scanned_for(&self, root: &Path) -> &[String] {
        self.scanned
            .iter()
            .find(|(scanned, _)| scanned == root)
            .map_or(&[], |(_, paths)| paths.as_slice())
    }

    pub fn args(&self, agent: &AgentType, work_dir: &Path) -> Vec<String> {
        match agent {
            AgentType::ClaudeCode => {
                let mut deny: Vec<String> = self
                    .roots
                    .iter()
                    .map(|path| rule("Edit", &self.settings_root(path, work_dir), "**"))
                    .collect();
                let mut allow_write = vec![settings_path(work_dir, work_dir, self.compact_paths)];
                allow_write.extend(
                    self.code_roots
                        .iter()
                        .map(|root| self.settings_root(root, work_dir)),
                );
                let mut deny_write: Vec<String> = self
                    .roots
                    .iter()
                    .map(|root| self.settings_root(root, work_dir))
                    .collect();
                let mut deny_read: Vec<String> = Vec::new();
                // KT-2100 — a linked worktree's `.git` pointer names the repository Kronn and
                // the owner's git trust there: read, never written (as for a task worker).
                if git_pointer_file(work_dir) {
                    let root = self.settings_root(work_dir, work_dir);
                    // The file tools match the name as written: every case of it, for the
                    // case-insensitive file systems of macOS and Windows.
                    for name in git_name_cases() {
                        for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
                            deny.push(rule(tool, &root, &name));
                        }
                    }
                    deny_write.push(format!("{root}/.git"));
                }
                // A granted project the launch does not open has no rule of its
                // own: its directory is closed whole, secrets included.
                for closed in &self.closed_roots {
                    let root = self.settings_root(closed, work_dir);
                    // Inside an opened project the file tools reach it too. A
                    // name with parentheses cannot be written in a rule: the
                    // sandbox paths alone hold then, on the shell.
                    if !root.contains(['(', ')'])
                        && self
                            .roots
                            .iter()
                            .chain(&self.code_roots)
                            .any(|open| closed.starts_with(open))
                    {
                        deny.push(rule("Read", &root, "**"));
                        deny.push(rule("Edit", &root, "**"));
                    }
                    push_unique_string(&mut deny_read, root.clone());
                    push_unique_string(&mut deny_write, root);
                }
                // A room's read-only checkouts keep their secrets closed too: a
                // lower level never reads what `code` cannot.
                if self.guard_secrets {
                    for root in &self.roots {
                        let settings_root = self.settings_root(root, work_dir);
                        deny.extend(secret_rules(&["Read"], &settings_root));
                        for path in secret_sandbox_paths(&settings_root, self.scanned_for(root)) {
                            push_unique_string(&mut deny_read, path);
                        }
                    }
                }
                for root in &self.code_roots {
                    let settings_root = self.settings_root(root, work_dir);
                    deny.extend(code_root_deny_rules(root, &settings_root, &self.code_hooks));
                    for path in secret_sandbox_paths(&settings_root, self.scanned_for(root)) {
                        push_unique_string(&mut deny_read, path.clone());
                        push_unique_string(&mut deny_write, path);
                    }
                    for path in executable_sandbox_paths(
                        root,
                        &settings_root,
                        &self.code_hooks,
                        work_dir,
                        self.compact_paths,
                    ) {
                        push_unique_string(&mut deny_write, path);
                    }
                }
                let mut settings = serde_json::json!({
                    "permissions": {
                        "blockReadsOutsideWorkingDirectories": true,
                        "deny": deny
                    },
                    "sandbox": {
                        "enabled": true,
                        "failIfUnavailable": true,
                        "autoAllowBashIfSandboxed": true,
                        "allowUnsandboxedCommands": false,
                        "excludedCommands": [],
                        "filesystem": {
                            "disabled": false,
                            "allowWrite": allow_write,
                            "denyWrite": deny_write
                        }
                    }
                });
                if !deny_read.is_empty() {
                    settings["sandbox"]["filesystem"]["denyRead"] = serde_json::json!(deny_read);
                }
                let mut args = vec![
                    "--setting-sources".into(),
                    String::new(),
                    "--settings".into(),
                    settings.to_string(),
                    "--permission-mode".into(),
                    "acceptEdits".into(),
                ];
                if self.guard_secrets {
                    // Budget the document the process receives, including vault
                    // paths. `apply` folds again only to remove the standalone
                    // vault flag built before this policy; the merge is idempotent.
                    crate::core::vault_guard::fold_vault_into_claude_settings(
                        &mut args,
                        &self.granted_dirs,
                    );
                }
                for root in self.roots.iter().chain(&self.code_roots) {
                    args.extend(["--add-dir".into(), root.display().to_string()]);
                }
                args
            }
            AgentType::Codex => {
                // --add-dir is a WRITE grant in Codex. Explicit read entries
                // also protect repositories located below /tmp or TMPDIR.
                let mut args = vec![
                    "--ignore-user-config".into(),
                    "--ignore-rules".into(),
                    "--strict-config".into(),
                ];
                for setting in [
                    "approval_policy=\"never\"",
                    "default_permissions=\"kronn_read_only_repos\"",
                ] {
                    args.extend(["-c".into(), setting.into()]);
                }
                let mut filesystem = vec!["\":root\"=\"read\"".to_string()];
                for root in &self.roots {
                    filesystem.push(format!(
                        "{}=\"read\"",
                        serde_json::to_string(root).expect("validated UTF-8 path")
                    ));
                }
                // KT-2100 — the worktree's `.git` pointer is read only, as for Claude.
                if git_pointer_file(work_dir) {
                    let dir = work_dir
                        .canonicalize()
                        .unwrap_or_else(|_| work_dir.to_path_buf());
                    filesystem.push(format!(
                        "{}=\"read\"",
                        serde_json::to_string(&dir.join(".git")).expect("UTF-8 path")
                    ));
                }
                args.extend(["-c".into(), format!(
                    "permissions={{kronn_read_only_repos={{extends=\":workspace\",workspace_roots={{}},filesystem={{{}}}}}}}",
                    filesystem.join(",")
                )]);
                args
            }
            _ => unreachable!("provider checked at resolution"),
        }
    }
}

/// Whether `work_dir` is a linked worktree: its `.git` is a pointer file (or a link), whose
/// content names the repository Kronn and the owner's git trust there (KT-2100).
fn git_pointer_file(work_dir: &Path) -> bool {
    work_dir
        .join(".git")
        .symlink_metadata()
        .is_ok_and(|meta| !meta.is_dir())
}

/// `.git` in each of its eight cases.
fn git_name_cases() -> Vec<String> {
    (0..8u8)
        .map(|mask| {
            let letters = ['g', 'i', 't']
                .iter()
                .enumerate()
                .map(|(at, c)| {
                    if mask & (1 << at) != 0 {
                        c.to_ascii_uppercase()
                    } else {
                        *c
                    }
                })
                .collect::<String>();
            format!(".{letters}")
        })
        .collect()
}

fn canonical_directory(path: &Path) -> Result<PathBuf, String> {
    let canonical = path.canonicalize().map_err(|error| {
        format!(
            "Cannot resolve read_only_repos path {}: {error}",
            path.display()
        )
    })?;
    if !canonical.is_dir() || canonical.to_str().is_none() {
        return Err(format!(
            "read_only_repos requires a UTF-8 directory: {}",
            path.display()
        ));
    }
    // Claude permission paths are patterns. Refuse ambiguous literal names.
    if canonical
        .to_string_lossy()
        .contains(['*', '?', '[', ']', '(', ')', '\n', '\r', '\\'])
    {
        return Err(format!(
            "read_only_repos path contains permission-pattern characters: {}",
            path.display()
        ));
    }
    Ok(canonical)
}

fn push_unique(roots: &mut Vec<PathBuf>, path: PathBuf) {
    if !roots.contains(&path) {
        roots.push(path);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[cfg(unix)] // used only by tests that call ReadOnlyRepos::resolve*, see above
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let work = temp.path().join("work");
        let repo = temp.path().join("API équipe");
        std::fs::create_dir(&work).unwrap();
        std::fs::create_dir(&repo).unwrap();
        let output = crate::core::cmd::git_cmd()
            .arg("init")
            .arg(&repo)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        (
            temp,
            work.canonicalize().unwrap(),
            repo.canonicalize().unwrap(),
        )
    }

    // A document that cannot be weighed is never taken as light.
    #[test]
    fn a_settings_document_that_does_not_parse_fits_no_sandbox() {
        assert!(!sandbox_holds("{ not json", 100));
        assert!(sandbox_holds("{}", 100));
    }

    #[test]
    fn read_only_repos_empty_preserves_legacy_providers() {
        assert!(
            ReadOnlyRepos::resolve(&AgentType::Ollama, Path::new("missing"), &[])
                .unwrap()
                .is_none()
        );
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn read_only_repos_rejects_missing_relative_non_git_and_overlapping_paths() {
        let (temp, work, repo) = fixture();
        let plain = temp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        for path in [
            "relative".into(),
            "https://example.com/repo".into(),
            String::new(),
            temp.path().join("missing").display().to_string(),
            plain.display().to_string(),
            work.display().to_string(),
            temp.path().display().to_string(),
        ] {
            assert!(
                ReadOnlyRepos::resolve(&AgentType::ClaudeCode, &work, std::slice::from_ref(&path))
                    .is_err(),
                "{path}"
            );
        }
        assert!(
            ReadOnlyRepos::resolve(&AgentType::Ollama, &work, &[repo.display().to_string()])
                .is_err()
        );
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&work, &alias).unwrap();
        assert!(
            ReadOnlyRepos::resolve(&AgentType::Codex, &work, &[alias.display().to_string()])
                .is_err()
        );
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn read_only_repos_canonicalizes_aliases_and_deduplicates() {
        let (temp, work, repo) = fixture();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&repo, &alias).unwrap();
        let policy = ReadOnlyRepos::resolve(
            &AgentType::ClaudeCode,
            &work,
            &[repo.display().to_string(), alias.display().to_string()],
        )
        .unwrap()
        .unwrap();
        assert_eq!(policy.roots, vec![repo]);
    }

    /// KT-2100 — a discussion agent in a linked worktree cannot rewrite its `.git` pointer,
    /// neither through its shell nor its file tools; a checkout's own `.git` directory stays
    /// as it was.
    #[cfg(unix)] // ReadOnlyRepos::resolve* refuses Windows in check_platform
    #[test]
    fn a_worktree_agent_cannot_write_its_git_pointer() {
        let settings_for = |work: &Path, repo: &Path| -> serde_json::Value {
            let policy =
                ReadOnlyRepos::resolve(&AgentType::ClaudeCode, work, &[repo.display().to_string()])
                    .unwrap()
                    .unwrap();
            let mut args = vec!["prompt".into()];
            policy.apply(&AgentType::ClaudeCode, work, &mut args);
            serde_json::from_str(&args[args.iter().position(|a| a == "--settings").unwrap() + 1])
                .unwrap()
        };
        let (_temp, work, repo) = fixture();
        std::fs::write(work.join(".git"), "gitdir: /elsewhere\n").unwrap();
        let settings = settings_for(&work, &repo);
        let pointer = work.join(".git").display().to_string();
        let deny_write = settings["sandbox"]["filesystem"]["denyWrite"]
            .as_array()
            .unwrap();
        assert!(
            deny_write.iter().any(|p| p == pointer.as_str()),
            "{deny_write:?}"
        );
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
            for name in [".git", ".GIT", ".Git", ".gIT"] {
                let wanted = format!("{tool}(/{}/{name})", work.display());
                assert!(deny.iter().any(|r| r == wanted.as_str()), "{wanted}");
            }
        }

        let (_temp, work, repo) = fixture();
        std::fs::create_dir(work.join(".git")).unwrap();
        let settings = settings_for(&work, &repo);
        let pointer = work.join(".git").display().to_string();
        assert!(!settings["sandbox"]["filesystem"]["denyWrite"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == pointer.as_str()));
    }

    /// KT-2100 — a Codex room agent cannot change its worktree's `.git` pointer: written,
    /// in another case, renamed or hard-linked, through Codex's own sandbox with the policy's
    /// real profile. Runs where a `codex` is installed.
    #[cfg(target_os = "macos")] // `codex sandbox` is the macOS Seatbelt sandbox-exec
    #[test]
    fn a_codex_room_agent_cannot_write_its_git_pointer() {
        let (_temp, work, repo) = fixture();
        std::fs::write(work.join(".git"), "gitdir: /elsewhere\n").unwrap();
        let policy =
            ReadOnlyRepos::resolve(&AgentType::Codex, &work, &[repo.display().to_string()])
                .unwrap()
                .unwrap();
        let args = policy.args(&AgentType::Codex, &work);
        let pointer = serde_json::to_string(&work.canonicalize().unwrap().join(".git")).unwrap();
        assert!(
            args.iter()
                .any(|arg| arg.contains(&format!("{pointer}=\"read\""))),
            "{args:?}"
        );
        let Ok(codex) = which::which("codex") else {
            eprintln!("no codex installed: the sandbox itself is not exercised");
            return;
        };
        let mut sandbox = std::process::Command::new(codex);
        sandbox.arg("sandbox");
        for pair in args.windows(2).filter(|pair| pair[0] == "-c") {
            sandbox.args(["-c", &pair[1]]);
        }
        let probe = "echo x > .git; echo x > .GIT; ln .git hard; mv .git moved; echo x > ok.txt";
        let output = sandbox
            .args(["--", "sh", "-c", probe])
            .current_dir(&work)
            .output()
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(work.join(".git")).unwrap(),
            "gitdir: /elsewhere\n",
            "{output:?}"
        );
        assert!(!work.join("hard").exists() && !work.join("moved").exists());
        assert!(
            work.join("ok.txt").exists(),
            "the sandbox wrote nothing: {output:?}"
        );
    }

    #[cfg(unix)] // ReadOnlyRepos::resolve* refuses Windows in check_platform
    #[test]
    fn read_only_repos_claude_blocks_tools_and_subprocess_writes_without_disabling_read_block() {
        let (_temp, work, repo) = fixture();
        let policy =
            ReadOnlyRepos::resolve(&AgentType::ClaudeCode, &work, &[repo.display().to_string()])
                .unwrap()
                .unwrap();
        let mut args = vec!["--dangerously-skip-permissions".into(), "prompt".into()];
        policy.apply(&AgentType::ClaudeCode, &work, &mut args);
        assert!(!args.iter().any(|a| a == "--dangerously-skip-permissions"));
        assert_eq!(args.last().unwrap(), "prompt");
        assert!(args
            .windows(2)
            .any(|p| p[0] == "--add-dir" && p[1] == repo.to_str().unwrap()));
        let settings: serde_json::Value =
            serde_json::from_str(&args[args.iter().position(|a| a == "--settings").unwrap() + 1])
                .unwrap();
        assert_eq!(
            settings["permissions"]["blockReadsOutsideWorkingDirectories"],
            true
        );
        // The read-only rule first, then the Kronn data-dir rules (KT-1495) in
        // the same document.
        let mut deny = vec![format!("Edit(/{}/**)", repo.display())];
        deny.extend(crate::core::vault_guard::claude_permission_deny());
        assert_eq!(settings["permissions"]["deny"], serde_json::json!(deny));
        assert_eq!(
            settings["sandbox"]["filesystem"]["denyRead"],
            serde_json::json!(crate::core::vault_guard::claude_sandbox_deny_read())
        );
        assert_eq!(
            settings["sandbox"]["filesystem"]["denyWrite"],
            serde_json::json!(std::iter::once(repo.display().to_string())
                .chain(crate::core::vault_guard::claude_sandbox_deny_read())
                .collect::<Vec<_>>())
        );
        assert_eq!(
            settings["sandbox"]["filesystem"]["allowWrite"],
            serde_json::json!([work])
        );
        assert_eq!(settings["sandbox"]["failIfUnavailable"], true);
        assert_eq!(settings["sandbox"]["allowUnsandboxedCommands"], false);
        assert_eq!(
            settings["sandbox"]["excludedCommands"],
            serde_json::json!([])
        );
    }

    #[cfg(unix)] // ReadOnlyRepos::resolve* refuses Windows in check_platform
    #[test]
    fn read_only_repos_codex_uses_read_entries_even_under_writable_temporary_roots() {
        let (_temp, work, repo) = fixture();
        let policy =
            ReadOnlyRepos::resolve(&AgentType::Codex, &work, &[repo.display().to_string()])
                .unwrap()
                .unwrap();
        let mut args = vec![
            "exec".into(),
            "--sandbox=danger-full-access".into(),
            "prompt".into(),
        ];
        policy.apply(&AgentType::Codex, &work, &mut args);
        assert!(!args
            .iter()
            .any(|arg| arg.starts_with("--sandbox") || arg == "--add-dir"));
        assert!(args.contains(&"approval_policy=\"never\"".into()));
        assert!(args.contains(&"--ignore-user-config".into()));
        assert!(args.contains(&"--strict-config".into()));
        let permissions: toml::Value = toml::from_str(
            args.iter()
                .find(|arg| arg.starts_with("permissions="))
                .unwrap(),
        )
        .unwrap();
        let profile = &permissions["permissions"]["kronn_read_only_repos"];
        assert_eq!(profile["extends"].as_str(), Some(":workspace"));
        // KT-1406: the Codex policy is the workflow one, unchanged.
        assert_eq!(profile["filesystem"][":root"].as_str(), Some("read"));
        assert_eq!(profile["filesystem"].as_table().unwrap().len(), 2);
        assert_eq!(
            profile["filesystem"][repo.to_str().unwrap()].as_str(),
            Some("read")
        );
        assert!(profile["workspace_roots"].as_table().unwrap().is_empty());
    }

    #[cfg(unix)] // ReadOnlyRepos::resolve* refuses Windows in check_platform
    #[test]
    fn read_only_repos_includes_external_git_history_for_a_linked_worktree() {
        let (temp, work, repo) = fixture();
        let output = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(&repo)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let linked = temp.path().join("linked");
        let output = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(&repo)
            .args(["worktree", "add", "--detach"])
            .arg(&linked)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let policy = ReadOnlyRepos::resolve(
            &AgentType::ClaudeCode,
            &work,
            &[linked.display().to_string()],
        )
        .unwrap()
        .unwrap();
        assert!(policy.roots.contains(&linked.canonicalize().unwrap()));
        assert!(policy
            .roots
            .contains(&repo.join(".git").canonicalize().unwrap()));
    }

    #[cfg(unix)] // ReadOnlyRepos::resolve* refuses Windows in check_platform
    #[test]
    fn a_plain_directory_is_readable_and_never_writable() {
        let (temp, work, _repo) = fixture();
        let artifacts = temp.path().join("run artifacts");
        std::fs::create_dir(&artifacts).unwrap();
        std::fs::write(artifacts.join("shot.png"), [0x89, b'P', b'N', b'G']).unwrap();
        let artifacts = artifacts.canonicalize().unwrap();
        let dirs = [artifacts.display().to_string()];
        let policy = ReadOnlyRepos::resolve_with_dirs(&AgentType::ClaudeCode, &work, &[], &dirs)
            .unwrap()
            .expect("a directory alone needs the policy");
        let args = policy.args(&AgentType::ClaudeCode, &work);
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "--add-dir" && pair[1] == artifacts.to_str().unwrap()));
        let settings: serde_json::Value =
            serde_json::from_str(&args[args.iter().position(|a| a == "--settings").unwrap() + 1])
                .unwrap();
        assert_eq!(
            settings["permissions"]["deny"],
            serde_json::json!([format!("Edit(/{}/**)", artifacts.display())])
        );
        assert_eq!(
            settings["sandbox"]["filesystem"]["denyWrite"],
            serde_json::json!([artifacts])
        );
        assert_eq!(
            settings["sandbox"]["filesystem"]["allowWrite"],
            serde_json::json!([work])
        );
        let codex = policy.args(&AgentType::Codex, &work).join(" ");
        assert!(
            codex.contains(&format!(
                "{}=\"read\"",
                serde_json::to_string(&artifacts).unwrap()
            )),
            "{codex}"
        );
        assert!(
            !codex.contains("--add-dir"),
            "--add-dir is a write grant in Codex"
        );

        for bad in [
            "relative/dir".to_string(),
            work.display().to_string(),
            temp.path().display().to_string(),
        ] {
            assert!(
                ReadOnlyRepos::resolve_with_dirs(
                    &AgentType::ClaudeCode,
                    &work,
                    &[],
                    std::slice::from_ref(&bad)
                )
                .is_err(),
                "{bad}"
            );
        }
    }

    const OWN_RUN: &str = "3e7f4d85-af84-4c3b-8a0d-4a5b6c7d8e9f";
    const OTHER_RUN: &str = "4f805e96-b095-4d4c-9b1e-5b6c7d8e9fa0";
    const LINKED_RUN: &str = "5a916fa7-c1a6-4e5d-8c2f-6c7d8e9fa0b1";

    fn run_dir(run: &str) -> PathBuf {
        crate::workflows::run_artifacts::ensure(run)
            .unwrap()
            .canonicalize()
            .unwrap()
    }

    /// The arguments the launch of `agent` gets, the way the adapters build them.
    fn launch_args(agent: &AgentType, work: &Path, policy: &ReadOnlyRepos) -> Vec<String> {
        crate::agents::runner::adapter_policy_args(agent, work, policy)
    }

    /// KT-1587 — a directory under the run artifacts root is vetted as it was
    /// given. One that fails is no grant: not in the typed grant, no
    /// `--add-dir` (Claude), no read entry (Codex).
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    #[serial_test::serial]
    fn a_run_artifacts_path_that_fails_vetting_reaches_no_argument() {
        let (temp, work, _repo) = fixture();
        let own = run_dir(OWN_RUN);
        let other = run_dir(OTHER_RUN);
        let root = own.parent().unwrap().to_path_buf();
        let inside = root.join(LINKED_RUN);
        std::os::unix::fs::symlink(&other, &inside).unwrap();
        let outside = temp.path().join("link-to-own");
        std::os::unix::fs::symlink(&own, &outside).unwrap();
        let refused = [
            root.join(OTHER_RUN).join("..").join(OWN_RUN),
            root.join("a").join("..").join(OWN_RUN),
            inside.clone(),
            outside,
            root.clone(),
        ];
        for bad in refused {
            let dirs = [bad.display().to_string()];
            let policy =
                ReadOnlyRepos::resolve_with_dirs(&AgentType::ClaudeCode, &work, &[], &dirs)
                    .unwrap()
                    .expect("a refused directory still leaves the policy in force");
            assert!(policy.granted_dirs().is_empty(), "{bad:?}");
            assert!(policy.roots.is_empty(), "{bad:?}");
            for agent in [AgentType::ClaudeCode, AgentType::Codex] {
                let args = launch_args(&agent, &work, &policy);
                let text = args.join("\n");
                assert!(
                    !args.iter().any(|arg| arg == "--add-dir"),
                    "{bad:?}: {text}"
                );
                for run in [&own, &other] {
                    assert!(!text.contains(run.to_str().unwrap()), "{bad:?}: {text}");
                }
            }
        }
        let _ = std::fs::remove_file(&inside);

        // The vetted own run is granted, in both agents' arguments.
        let dirs = [own.display().to_string()];
        let policy = ReadOnlyRepos::resolve_with_dirs(&AgentType::ClaudeCode, &work, &[], &dirs)
            .unwrap()
            .unwrap();
        assert_eq!(policy.granted_dirs(), std::slice::from_ref(&own));
        let claude = launch_args(&AgentType::ClaudeCode, &work, &policy);
        assert!(claude
            .windows(2)
            .any(|pair| pair[0] == "--add-dir" && pair[1] == own.to_str().unwrap()));
        let codex = launch_args(&AgentType::Codex, &work, &policy).join(" ");
        assert!(codex.contains(&format!(
            "{}=\"read\"",
            serde_json::to_string(&own).unwrap()
        )));
        assert!(!codex.contains(other.to_str().unwrap()), "{codex}");
        crate::workflows::run_artifacts::remove(OWN_RUN);
        crate::workflows::run_artifacts::remove(OTHER_RUN);
    }

    /// KT-1587 — a root with more run directories than the Read rules can name
    /// leaves a Claude launch without its grant: the rules deny the root whole,
    /// and the arguments agree (no `--add-dir <own>` to re-open it).
    #[test]
    #[serial_test::serial]
    #[cfg(unix)] // ReadOnlyRepos::resolve* refuses Windows in check_platform
    fn a_claude_launch_past_the_rule_cap_has_no_add_dir_for_its_run() {
        let (_temp, work, _repo) = fixture();
        let own = run_dir(OWN_RUN);
        let crowd: Vec<String> = (0..300)
            .map(|_| uuid::Uuid::new_v4().hyphenated().to_string())
            .collect();
        for id in &crowd {
            run_dir(id);
        }
        let dirs = [own.display().to_string()];
        let policy = ReadOnlyRepos::resolve_with_dirs(&AgentType::ClaudeCode, &work, &[], &dirs)
            .unwrap()
            .unwrap();
        let args = launch_args(&AgentType::ClaudeCode, &work, &policy);
        for id in &crowd {
            crate::workflows::run_artifacts::remove(id);
        }
        crate::workflows::run_artifacts::remove(OWN_RUN);

        assert!(
            !args.iter().any(|arg| arg == "--add-dir"),
            "the withheld grant is not opened by the arguments: {args:?}"
        );
        let settings: serde_json::Value =
            serde_json::from_str(&args[args.iter().position(|a| a == "--settings").unwrap() + 1])
                .unwrap();
        let root_rule = format!("Read(/{}/**)", own.parent().unwrap().display());
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        assert!(
            deny.iter().any(|rule| rule.as_str() == Some(&root_rule)),
            "{root_rule} not in {deny:?}"
        );
        assert!(settings["sandbox"]["filesystem"]["allowRead"].is_null());
    }
}
