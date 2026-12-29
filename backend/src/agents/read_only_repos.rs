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
    /// KT-1587 — the plain `dirs` Kronn granted this launch (a workflow step's
    /// run artifacts directory), canonical. The typed source of the run
    /// artifacts grant: nothing reads it back out of the arguments.
    granted_dirs: Vec<PathBuf>,
    /// KT-2103 — the room's own repository, writable with the working
    /// directory: it keeps what a code root keeps, except `.git` as a whole.
    own: Option<OwnRoot>,
    /// KT-2103 (N8) — registered projects the launch does not open: no rule of
    /// their own, only the secrets the scan finds there, denied to read.
    hidden_roots: Vec<PathBuf>,
}

/// The working directory of a room policy and what stays out of its reach.
#[derive(Debug)]
struct OwnRoot {
    /// `core.hooksPath` inside the repository (a hook the agent edits runs later).
    hooks: Vec<PathBuf>,
    /// `core.hooksPath` is the repository itself: nothing in it may be written.
    read_only: bool,
    /// What Git may and may not write for this repository, decided once.
    git: GitPolicy,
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
    // Kiro's `.ai/mcp`, closed with its parent: a folder holding a closed name
    // could be renamed away with it.
    ".ai",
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

/// KT-2103 (N8) — where the sandbox matches a pattern (Seatbelt), the secret names
/// are hidden across the whole disk: a registered project the room does not
/// open, a folder reached through a link, `node_modules` and `target`. What stays
/// readable: a template, the CA bundles a toolchain reads (`certifi/cacert.pem`),
/// and the system and package-manager trees (`/etc/ssl/cert.pem`).
const DISK_SECRET_KEPT_TREES: &[&str] = &[
    "/System",
    "/usr",
    "/bin",
    "/sbin",
    "/Library",
    "/Applications",
    "/opt/homebrew",
    "/private/etc",
    "/etc",
    "/nix",
];
const DISK_SECRET_KEPT_NAMES: &[&str] = &["cacert.pem", "ca-bundle*.pem", "ca-certificates*.pem"];
const DISK_SECRET_TEMPLATES: &[&str] = &[".env*", "*.env", "*.env.*"];

/// A name glob (`*` only) as a regex, every letter in both cases: the disk is
/// case-insensitive, the sandbox's match is not.
fn name_regex(glob: &str) -> String {
    let mut out = String::new();
    for c in glob.chars() {
        match c {
            '*' => out.push_str("[^/]*"),
            '/' => out.push('/'),
            c if c.is_ascii_alphabetic() => out.push_str(&format!(
                "[{}{}]",
                c.to_ascii_lowercase(),
                c.to_ascii_uppercase()
            )),
            c if ".^$+?()[]{}|\\\"".contains(c) => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// A name glob as one Claude sandbox glob, every letter in both cases
/// (`.[eE][nN][vV]*`): the CLI's converter turns a bracket set into a regex
/// class (KT-2103, F5; see the vault protection doc).
fn name_glob(glob: &str) -> String {
    glob.chars()
        .map(|c| {
            if c.is_ascii_alphabetic() {
                format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase())
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// The Seatbelt rules of [`DISK_SECRET_KEPT_TREES`]'s policy, placed before the
/// rules that hide Kronn's data (the last match wins: those stay hidden).
pub(crate) fn disk_secret_seatbelt_rules() -> String {
    let secrets: Vec<String> = SECRET_FILE_GLOBS
        .iter()
        .chain(SECRET_DIR_NAMES)
        .map(|glob| name_regex(glob))
        .collect();
    let templates: Vec<String> = DISK_SECRET_TEMPLATES
        .iter()
        .map(|glob| name_regex(glob))
        .collect();
    let suffixes: Vec<String> = crate::acp::secret_files::TEMPLATE_SUFFIXES
        .iter()
        .map(|suffix| name_regex(suffix))
        .collect();
    let kept: Vec<String> = DISK_SECRET_KEPT_NAMES
        .iter()
        .map(|glob| name_regex(glob))
        .collect();
    let trees: Vec<String> = DISK_SECRET_KEPT_TREES
        .iter()
        .map(|tree| {
            crate::core::task_worker_sandbox::seatbelt_regex_escape_text(tree)
                .expect("a constant tree holds no control character")
        })
        .collect();
    let dirs: Vec<String> = SECRET_DIR_NAMES
        .iter()
        .map(|glob| name_regex(glob))
        .collect();
    // A template or a CA bundle inside a secret directory stays closed.
    format!(
        "(deny file-read* (regex #\"^/(.*/)?({})(/.*)?$\"))\n\
         (allow file-read* (regex #\"^/(.*/)?({})\\.({})$\"))\n\
         (allow file-read* (regex #\"/({})$\"))\n\
         (deny file-read* (regex #\"^/(.*/)?({})/\"))\n\
         (allow file-read* (regex #\"^({})/\"))\n",
        secrets.join("|"),
        templates.join("|"),
        suffixes.join("|"),
        kept.join("|"),
        dirs.join("|"),
        trees.join("|"),
    )
}

/// The same policy as Claude sandbox globs, for macOS only: `denyRead` patterns
/// anchored at the root, and the `allowRead` ones that keep toolchains
/// readable. The CLI's `allowRead` wins over any `denyRead` (its schema says
/// so), so no template is re-opened: it would be re-opened inside a closed
/// root too. On Linux the CLI expands globs at the launch: the scan's literal
/// paths hold alone there.
fn disk_secret_claude_globs() -> (Vec<String>, Vec<String>) {
    let deny = SECRET_FILE_GLOBS
        .iter()
        .chain(SECRET_DIR_NAMES)
        .map(|glob| format!("/**/{}", name_glob(glob)))
        .collect();
    let mut allow: Vec<String> = DISK_SECRET_KEPT_NAMES
        .iter()
        .map(|name| format!("/**/{}", name_glob(name)))
        .collect();
    allow.extend(
        DISK_SECRET_KEPT_TREES
            .iter()
            .map(|tree| format!("{tree}/**")),
    );
    (deny, allow)
}

/// The first literal `denyRead` path of a Claude settings document that lies
/// under a tree `allowRead` keeps open: the CLI would re-open it (F6).
fn denied_under_kept_tree(document: &str, work_dir: &Path) -> Option<String> {
    let settings: serde_json::Value = serde_json::from_str(document).ok()?;
    let denied = settings["sandbox"]["filesystem"]["denyRead"].as_array()?;
    denied
        .iter()
        .filter_map(|value| match value.as_str() {
            Some(path) => (!path.contains(['*', '?', '['])).then_some(path),
            None => entry_path(value),
        })
        .find(|path| {
            let path = work_dir.join(path);
            DISK_SECRET_KEPT_TREES
                .iter()
                .any(|tree| path.starts_with(tree))
        })
        .map(str::to_owned)
}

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

use crate::core::vault_guard::{claude_sandbox_entries, ClaudeSandboxPath};

/// KT-2103 — whether a literal path can be written in a Claude permission rule.
/// A rule has no literal form: a pattern character, a parenthesis or a brace
/// would be read as syntax, so such a path is never spelled as a rule. Nor is
/// one that is not UTF-8 (KT-2273): its lossy text, U+FFFD, names another path.
fn rule_spells(path: &str) -> bool {
    !path.contains([
        '*', '?', '[', ']', '(', ')', '{', '}', '\\', '\n', '\r', '\u{FFFD}',
    ]) && !path.chars().any(char::is_control)
}

/// KT-2273 — the one text of `path` in a Claude rule or sandbox list: absolute,
/// UTF-8, no pattern syntax (`* ? [ ] ( ) { } \`) and no control character.
pub fn claude_rule_text(path: &Path) -> Result<std::borrow::Cow<'_, str>, String> {
    claude_rule_text_on(cfg!(windows), path)
}

/// [`claude_rule_text`] as Windows (`windows`) or Unix spells it. On Windows
/// `\` separates components, and the text is the POSIX form Claude Code
/// matches: `C:\Users\a` is `/c/Users/a` (code.claude.com/docs/en/permissions).
/// A network path has no documented form there, so it is refused.
fn claude_rule_text_on(windows: bool, path: &Path) -> Result<std::borrow::Cow<'_, str>, String> {
    let text = crate::core::task_worker_sandbox::sandbox_text(path)?;
    if windows && windows_network_path(text) {
        return Err(format!(
            "{} cannot be written in a Claude Code rule: it is a network path (a share, a \
             mapped drive or a device), for which Claude Code's rules have no documented \
             form. Kronn cannot close it to the agent, so the launch is refused. Move it to \
             a local drive, or point the setting that names it elsewhere",
            shown(path)
        ));
    }
    let (spelled, parts) = if windows {
        let local = text.strip_prefix(r"\\?\").unwrap_or(text);
        (windows_rule_text(local), local.split(['\\', '/']).collect())
    } else {
        // The text, not `Path::is_absolute`, which follows the host and not `windows`.
        (
            text.starts_with('/')
                .then_some(std::borrow::Cow::Borrowed(text)),
            vec![text],
        )
    };
    let absolute = spelled.is_some();
    if let Some(spelled) = spelled.filter(|_| parts.iter().all(|part| rule_spells(part))) {
        return Ok(spelled);
    }
    Err(format!(
        "{} cannot be written in a Claude Code rule: {}. Kronn cannot close it to the \
         agent, so the launch is refused. Rename the folder or ref, or point the setting \
         that names it elsewhere",
        shown(path),
        if absolute {
            "its name holds a wildcard, a bracket, a parenthesis, a brace, a backslash or \
             a control character, which a rule reads as syntax"
        } else {
            "it is not an absolute path"
        }
    ))
}

/// KT-2273 — a Windows path on a share, a mapped drive (`Z:` resolves to
/// `\\?\UNC\…`) or a device: every `\\` or `//` text but a verbatim drive path.
fn windows_network_path(text: &str) -> bool {
    let drive = |local: &str| {
        let bytes = local.as_bytes();
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1..3] == *b":\\"
    };
    (text.starts_with(r"\\") || text.starts_with("//"))
        && !text.strip_prefix(r"\\?\").is_some_and(drive)
}

/// A local Windows path (its `\\?\` prefix dropped) in the POSIX form of Claude
/// Code's rules: `C:\a` is `/c/a`. `None` for a path without a drive.
fn windows_rule_text(local: &str) -> Option<std::borrow::Cow<'_, str>> {
    let mut chars = local.chars();
    let (drive, colon, separator) = (chars.next()?, chars.next()?, chars.next()?);
    if !drive.is_ascii_alphabetic() || colon != ':' || !matches!(separator, '\\' | '/') {
        return None;
    }
    let mut posix = format!("/{}", drive.to_ascii_lowercase());
    for part in local[3..]
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
    {
        posix.push('/');
        posix.push_str(part);
    }
    Some(std::borrow::Cow::Owned(posix))
}

/// KT-2103 (round 10) — a project left out of a launch that lies inside an
/// opened project is reached by the file tools there too: only a Read/Edit deny
/// rule closes it to them. A name no rule can spell has none, so the launch is
/// refused rather than started with that project closed to the shell alone.
/// (One inside the work directory is never closed: `LaunchNeeds::allow_closing`.)
fn refuse_unspellable_closed_inside<'a>(
    closed: &[PathBuf],
    opened: impl Iterator<Item = &'a PathBuf>,
) -> Result<(), String> {
    let opened: Vec<&PathBuf> = opened.collect();
    for root in closed {
        let Some(open) = opened.iter().find(|open| root.starts_with(open)) else {
            continue;
        };
        if claude_rule_text(root).is_err() {
            return Err(format!(
                "the project {} is left out of this launch but lies inside {}, which the \
                 agent works in; its name holds characters (a bracket, a parenthesis, a \
                 brace, a wildcard, bytes that are not UTF-8) that a Claude Code permission \
                 rule cannot spell, so its files could not be closed to the agent's file \
                 tools: the launch is refused. Rename it, or open it or remove it from the room",
                shown(root),
                shown(open)
            ));
        }
    }
    Ok(())
}

/// KT-2103 (C-Y5) — adds a sandbox path once per (kind, path): a literal found on
/// disk (`/repo/**/.envrc`, a directory named `**`) never merges with Kronn's glob
/// of the same spelling.
fn push_entry(list: &mut Vec<ClaudeSandboxPath>, entry: ClaudeSandboxPath) {
    if !list.contains(&entry) {
        list.push(entry);
    }
}

/// The path of a sandbox entry: a string, or a literal `{path}` object.
fn entry_path(entry: &serde_json::Value) -> Option<&str> {
    entry.as_str().or_else(|| entry["path"].as_str())
}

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
        .filter_map(entry_path)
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
    crate::core::data_dir::config_dir()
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
        Ok(path) => args[at] = path,
        Err(error) => tracing::error!(%error, "launch settings kept inline"),
    }
}

fn write_launch_settings(document: &str) -> Result<String, String> {
    write_launch_settings_in(launch_settings_dir()?, document)
}

fn write_launch_settings_in(dir: PathBuf, document: &str) -> Result<String, String> {
    use sha2::Digest;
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
    // KT-2273: written in rules, so spelled as themselves or not handed over.
    let mut closed = vec![claude_rule_text(&dir)?.to_string()];
    push_unique_string(&mut closed, claude_rule_text(&resolved)?.to_string());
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
    crate::core::task_worker_sandbox::sandbox_text(&path).map(str::to_string)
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
    /// The walk stopped at its bounds: what lies beyond is named by the
    /// patterns only (N8).
    truncated: bool,
}

/// A Claude permission rule for `tool` on `rel`, below `root`. Absolute roots
/// keep Claude's `//abs/path` spelling.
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

/// What Git reads from a `.git` directory to find its configuration, hooks,
/// another Git directory or commands to replay: closed in the room's own
/// repository whether or not it exists yet, at any depth.
const OWN_GIT_PATHS: &[&str] = &[
    ".git/hooks",
    ".git/config",
    ".git/config.lock",
    ".git/config.worktree",
    ".git/info",
    ".git/modules",
    ".git/commondir",
    ".git/gitdir",
    ".git/worktrees",
    ".git/rebase-merge",
    ".git/rebase-apply",
    ".git/sequencer",
    ".git/packed-refs",
    ".git/packed-refs.lock",
    ".git/objects/info",
    ".git/shallow",
    ".git/branches",
    ".git/remotes",
    ".git/refs/replace",
    ".git/refs/tags",
    ".git/refs/remotes",
];

/// Entries of a main checkout's `.git` a commit on its current branch writes,
/// besides `logs/HEAD` and that branch's ref and reflog (B1 allow-list). A commit
/// takes `HEAD.lock` to log through HEAD but never rewrites HEAD: HEAD names the
/// branch the next launch opens, so it stays closed as in a linked worktree.
const COMMIT_FILES: &[&str] = &[
    "objects",
    "index",
    "index.lock",
    "HEAD.lock",
    "ORIG_HEAD",
    "COMMIT_EDITMSG",
    "MERGE_MSG",
];

fn with_lock(file: &Path) -> [PathBuf; 2] {
    let mut lock = file.as_os_str().to_owned();
    lock.push(".lock");
    [file.to_path_buf(), PathBuf::from(lock)]
}

/// The branch a main checkout's HEAD names, if its name is safe as a path.
pub(crate) fn current_branch(root: &Path) -> Option<String> {
    let git = root.join(".git");
    if !std::fs::symlink_metadata(&git).is_ok_and(|meta| meta.is_dir()) {
        return None;
    }
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .filter(|name| plain_branch_name(name))
        .map(str::to_owned)
}

/// Exactly what a commit on `branch` writes in the main checkout's `git` directory.
fn commit_paths(git: &Path, branch: Option<&str>) -> Vec<PathBuf> {
    let mut open: Vec<PathBuf> = COMMIT_FILES.iter().map(|name| git.join(name)).collect();
    open.push(git.join("logs/HEAD"));
    if let Some(branch) = branch {
        for base in ["refs/heads", "logs/refs/heads"] {
            open.extend(with_lock(&git.join(base).join(branch)));
        }
    }
    open
}

/// KT-2273 — every name, one that is not UTF-8 included: it is closed (and so
/// refused by the rules that cannot spell it), never left out.
fn sorted_entries(dir: &Path) -> Vec<std::ffi::OsString> {
    let mut names: Vec<std::ffi::OsString> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    names.sort();
    names
}

/// The existing entries of `dir` beside the path `parts` (a branch's ref, split on
/// `/`) and its lock: a sandbox that cannot allow inside a deny closes them by name.
fn close_beside(dir: &Path, parts: &[&str], closed: &mut Vec<PathBuf>) {
    for name in sorted_entries(dir) {
        match parts.split_first() {
            Some((first, rest)) if name == *first => {
                if !rest.is_empty() {
                    close_beside(&dir.join(&name), rest, closed);
                }
            }
            Some((first, [])) if name == *format!("{first}.lock") => {}
            _ => closed.push(dir.join(name)),
        }
    }
}

/// What exists now in a main checkout's `.git` outside what a commit on `branch`
/// writes. Claude's sandbox and `bwrap` cannot reopen a path below a closed one,
/// so they close these by name; Kronn's Seatbelt profile closes `.git` whole.
fn git_dir_beside_commit(git: &Path, branch: Option<&str>) -> Vec<PathBuf> {
    let parts: Vec<&str> = branch.map(|b| b.split('/').collect()).unwrap_or_default();
    let refs = |dir: &Path, closed: &mut Vec<PathBuf>| {
        for name in sorted_entries(dir) {
            if name == "heads" {
                close_beside(&dir.join("heads"), &parts, closed);
            } else {
                closed.push(dir.join(name));
            }
        }
    };
    let mut closed = Vec::new();
    for name in sorted_entries(git) {
        match name.to_str() {
            Some("refs") => refs(&git.join("refs"), &mut closed),
            Some("logs") => {
                for inner in sorted_entries(&git.join("logs")) {
                    match inner.to_str() {
                        Some("HEAD") => {}
                        Some("refs") => refs(&git.join("logs/refs"), &mut closed),
                        _ => closed.push(git.join("logs").join(inner)),
                    }
                }
            }
            Some(other) if COMMIT_FILES.contains(&other) => {}
            _ => closed.push(git.join(name)),
        }
    }
    closed
}

/// Whether `inside` (the names below a main checkout's `.git`) is a path a commit
/// on `branch` writes: the allow-list of the broker and the HTTP tools.
fn commit_writes(inside: &[&std::ffi::OsStr], branch: Option<&str>) -> bool {
    let is = |at: usize, want: &str| {
        inside
            .get(at)
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(want))
    };
    if inside.is_empty() {
        return false;
    }
    if is(0, "objects") {
        return !is(1, "info");
    }
    if inside.len() == 1 {
        return COMMIT_FILES.iter().any(|name| is(0, name));
    }
    let joined = inside
        .iter()
        .map(|name| name.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    if joined.eq_ignore_ascii_case("logs/HEAD") {
        return true;
    }
    branch.is_some_and(|branch| {
        ["refs/heads", "logs/refs/heads"].iter().any(|base| {
            let file = format!("{base}/{branch}");
            joined == file || joined == format!("{file}.lock")
        })
    })
}

/// What a later program runs, at the top and at any depth. The room's own
/// repository leaves `.git` itself writable (objects, its branch's ref, index)
/// and closes what Git reads its configuration or commands from.
fn executable_names(own: bool) -> Vec<&'static str> {
    if own {
        CODE_ROOT_EXECUTABLE_PATHS
            .iter()
            .filter(|name| **name != ".git")
            .chain(KRONN_OWNED)
            .chain(OWN_GIT_PATHS)
            .copied()
            .collect()
    } else {
        CODE_ROOT_EXECUTABLE_PATHS
            .iter()
            .chain(KRONN_OWNED)
            .copied()
            .collect()
    }
}

/// Claude permission rules refusing writes to what a later program runs.
fn executable_rules(
    root: &Path,
    settings_root: &str,
    hooks: &[PathBuf],
    own: bool,
) -> Result<Vec<String>, String> {
    let mut rules = Vec::new();
    for name in executable_names(own) {
        rules.extend(rules_for_name(
            &["Edit", "Write"],
            settings_root,
            name,
            true,
        ));
    }
    if own {
        // A nested repository's `.git` (a submodule's pointer) is closed whole.
        for tool in ["Edit", "Write"] {
            for nested in NESTED_GIT {
                rules.push(rule(tool, settings_root, nested));
                rules.push(rule(tool, settings_root, &format!("{nested}/**")));
            }
        }
    }
    for hooks in hooks.iter().filter(|hooks| hooks.starts_with(root)) {
        // The rule text of each, so the part below the root is spelled as a rule spells it.
        let (full, base) = (claude_rule_text(hooks)?, claude_rule_text(root)?);
        let Some(rel) = full.strip_prefix(base.as_ref()) else {
            return Err(format!(
                "the hooks path {} lies in {} but is not spelled below it in a Claude Code \
                 rule, so Kronn cannot close it to the agent: the launch is refused",
                shown(hooks),
                shown(root)
            ));
        };
        let rel = rel.trim_start_matches('/');
        for tool in ["Edit", "Write"] {
            rules.push(rule(tool, settings_root, rel));
            rules.push(rule(tool, settings_root, &format!("{rel}/**")));
        }
    }
    Ok(rules)
}

/// Claude permission patterns of a code root: the secrets refused to Read, Edit
/// and Write, what a later program runs refused to Edit and Write.
fn code_root_deny_rules(
    root: &Path,
    settings_root: &str,
    hooks: &[PathBuf],
    own: bool,
) -> Result<Vec<String>, String> {
    let mut rules = secret_rules(&["Read", "Edit", "Write"], settings_root);
    rules.extend(executable_rules(root, settings_root, hooks, own)?);
    Ok(rules)
}

/// The secrets of a checkout for the OS sandbox (denyRead; denyWrite on a code
/// root): the fixed credential paths whether or not they exist (Seatbelt takes a
/// path that is not there yet), patterns for the names at any depth (honoured
/// where the sandbox supports them), and the secrets found now by a bounded scan,
/// as literal paths (`scanned`, selected under the room byte budget) that hold
/// wherever patterns do not.
fn secret_sandbox_paths(settings_root: &str, scanned: &[String]) -> Vec<ClaudeSandboxPath> {
    let mut paths: Vec<ClaudeSandboxPath> = CODE_ROOT_CREDENTIAL_FILES
        .iter()
        .map(|name| ClaudeSandboxPath::Literal(format!("{settings_root}/{name}")))
        .collect();
    for name in SECRET_FILE_GLOBS.iter().chain(SECRET_DIR_NAMES) {
        paths.push(ClaudeSandboxPath::Glob(format!(
            "{settings_root}/**/{name}"
        )));
    }
    paths.extend(scanned.iter().cloned().map(ClaudeSandboxPath::Literal));
    paths
}

/// What a code root's shell may not write besides its secrets.
fn executable_sandbox_paths(
    root: &Path,
    settings_root: &str,
    hooks: &[PathBuf],
    own: bool,
) -> Result<Vec<ClaudeSandboxPath>, String> {
    let mut paths: Vec<ClaudeSandboxPath> = hooks
        .iter()
        .filter(|hooks| hooks.starts_with(root))
        .map(|hooks| {
            // KT-2273 — written in a sandbox list: spelled as itself, or refused.
            // Both texts come from the same components; only a Windows path spells them apart, and rooms refuse Windows.
            claude_rule_text(hooks)?;
            settings_path(hooks).map(ClaudeSandboxPath::Literal)
        })
        .collect::<Result<_, _>>()?;
    for name in executable_names(own) {
        paths.push(ClaudeSandboxPath::Literal(format!(
            "{settings_root}/{name}"
        )));
        paths.push(ClaudeSandboxPath::Glob(format!(
            "{settings_root}/**/{name}"
        )));
    }
    if own {
        for nested in NESTED_GIT {
            paths.push(ClaudeSandboxPath::Glob(format!("{settings_root}/{nested}")));
        }
    }
    Ok(paths)
}

/// Any `.git` below the top of a checkout: one directory down, then any depth
/// (the first spelled out, not left to how a sandbox reads `**`).
const NESTED_GIT: [&str; 2] = ["*/.git", "*/**/.git"];

/// Whether a scan enters `path` (a directory, or a link to one) named `name`:
/// a linked directory is walked where it leads, once, so its secrets are hidden as
/// read through the link (KT-2103, N8). Never a Git directory, nor a dependency
/// or build tree: Seatbelt's patterns cover their names across the disk, and
/// `bwrap` hides them whole ([`hidden_whole`]).
fn scan_enters(
    path: &Path,
    name: &str,
    kind: std::fs::FileType,
    visited: &mut std::collections::HashSet<PathBuf>,
) -> bool {
    if SCAN_SKIPPED_DIRS.contains(&name) {
        return false;
    }
    let real = if kind.is_dir() {
        path.to_path_buf()
    } else if kind.is_symlink() {
        match path.canonicalize() {
            Ok(real) if real.is_dir() => real,
            _ => return false,
        }
    } else {
        return false;
    };
    visited.insert(real.canonicalize().unwrap_or(real))
}

/// A dependency or build tree a scan does not walk, hidden whole where no name
/// pattern holds (`linux`: `bwrap`), so its secrets need no walk (KT-2103, F3).
fn hidden_whole(linux: bool, name: &str, kind: std::fs::FileType) -> bool {
    linux && (kind.is_dir() || kind.is_symlink()) && matches!(name, "node_modules" | "target")
}

/// KT-2246 — a generated tree the Codex walk does not enter and the launch hides
/// whole instead (no read, no write): Kronn's own task lanes (`.kronn/worktrees`,
/// each a full checkout) and a pnpm content store (`.pnpm-store`). Hiding the
/// whole directory covers whatever it holds, so it needs no walk. A link inside
/// it is not followed any more, and reading through it stays blocked; but its
/// target, which the walk used to hide by the link's secret name (`.env`,
/// `.ssh`), is now hidden only if a walked root or a macOS name rule hides it by
/// its own name (owner-accepted exception, docs/architecture/agent-vault-protection.md).
/// A plain directory only: a link is walked where it leads.
/// Matched by name, in any letter case: a project folder that merely bears one
/// of these names is hidden too, never left readable.
fn skipped_whole(relative: &Path, kind: std::fs::FileType) -> bool {
    if !kind.is_dir() {
        return false;
    }
    let names: Vec<&std::ffi::OsStr> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    match names.as_slice() {
        [.., kronn, lanes]
            if kronn.eq_ignore_ascii_case(".kronn") && lanes.eq_ignore_ascii_case("worktrees") =>
        {
            true
        }
        [.., last] => last.eq_ignore_ascii_case(".pnpm-store"),
        [] => false,
    }
}

/// Where a Codex walk stopped before the end.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WalkCut {
    /// More entries than [`SCAN_MAX_ENTRIES`]: the directory that held most of
    /// those the walk counted.
    Entries(PathBuf),
    /// A directory deeper than [`CODEX_SCAN_MAX_DEPTH`].
    Depth(PathBuf),
}

/// KT-2246 — the directory that made a walk too large: the deepest one holding
/// at least half of the entries counted (`listed`: entries per listed
/// directory), or else the root's heaviest child, so the refusal names
/// something the owner can act on.
fn heaviest_dir(root: &Path, listed: &std::collections::HashMap<PathBuf, usize>) -> PathBuf {
    let mut total: std::collections::HashMap<&Path, usize> = std::collections::HashMap::new();
    for (dir, count) in listed {
        for above in dir.ancestors().take_while(|above| above.starts_with(root)) {
            *total.entry(above).or_default() += count;
        }
    }
    let all = total.get(root).copied().unwrap_or(0);
    let deepest = total
        .iter()
        .filter(|(dir, count)| **dir != root && **count * 2 >= all)
        .max_by(|(a, a_count), (b, b_count)| {
            (a.components().count(), *a_count, std::cmp::Reverse(*a)).cmp(&(
                b.components().count(),
                *b_count,
                std::cmp::Reverse(*b),
            ))
        })
        .map(|(dir, _)| dir.to_path_buf());
    deepest
        .or_else(|| {
            total
                .iter()
                .filter(|(dir, _)| dir.parent() == Some(root))
                .max_by(|(a, a_count), (b, b_count)| {
                    (*a_count, std::cmp::Reverse(*a)).cmp(&(*b_count, std::cmp::Reverse(*b)))
                })
                .map(|(dir, _)| dir.to_path_buf())
        })
        .unwrap_or_else(|| root.to_path_buf())
}

/// A path as a refusal prints it: escaped, since a name can carry a newline, an
/// ANSI escape or a bidi override, and each byte that is not UTF-8 as `\xNN`.
pub fn shown(path: &Path) -> String {
    let mut text = String::new();
    for chunk in path.as_os_str().as_encoded_bytes().utf8_chunks() {
        text.extend(chunk.valid().escape_debug());
        for byte in chunk.invalid() {
            text.push_str(&format!("\\x{byte:02x}"));
        }
    }
    text
}

/// KT-2273 — why a Codex launch that must close `odd` (not UTF-8) does not start.
pub(crate) fn not_utf8_refusal(odd: &Path) -> String {
    format!(
        "{} has a name that is not UTF-8: Kronn cannot hide or close it in an agent's \
         sandbox or rules. Rename it",
        shown(odd)
    )
}

/// KT-2246 — why a Codex launch whose walk was cut short does not start. Claude
/// Code is offered only off Linux: on Linux its room refuses such a walk too.
fn walk_cut_refusal(linux: bool, root: &Path, cut: &WalkCut) -> String {
    let instead = if linux { "" } else { ", or use Claude Code" };
    match cut {
        WalkCut::Entries(dir) => format!(
            "{} holds more files than Kronn scans for secrets ({SCAN_MAX_ENTRIES}), most of \
             them in {}: Codex cannot be confined with its secrets hidden. Move that \
             directory out of the project{instead}",
            shown(root),
            shown(dir)
        ),
        WalkCut::Depth(dir) => format!(
            "{} lies deeper in {} than Kronn scans for secrets ({CODEX_SCAN_MAX_DEPTH} \
             levels): Codex cannot be confined with its secrets hidden. Move that \
             directory out of the project{instead}",
            shown(dir),
            shown(root)
        ),
    }
}

/// The secrets a checkout holds now: a breadth-first, bounded walk (depth, entry
/// count, a linked directory entered once where it leads, see [`scan_enters`]).
/// A dangling link named like a secret is one. Shallowest first, and whether the
/// walk stopped at its bounds.
fn existing_secrets(root: &Path) -> (Vec<PathBuf>, bool) {
    let mut found = Vec::new();
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
    let mut visited = std::collections::HashSet::from([root
        .canonicalize()
        .unwrap_or_else(|_| root.to_path_buf())]);
    let (mut seen, mut truncated) = (0usize, false);
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN_MAX_ENTRIES {
                return (found, true);
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            // KT-2273 — as the Codex walk: a name that is not UTF-8 is judged
            // lossily and walked, and the room refuses the path it finds.
            let name = entry.file_name().to_string_lossy().into_owned();
            let judged = relative.to_string_lossy();
            if crate::acp::secret_files::is_secret_file(Path::new(judged.as_ref())) {
                found.push(path);
                continue;
            }
            if hidden_whole(cfg!(target_os = "linux"), &name, kind) {
                found.push(path);
                continue;
            }
            if scan_enters(&path, &name, kind, &mut visited) {
                if depth < SCAN_MAX_DEPTH {
                    queue.push_back((path, depth + 1));
                } else {
                    truncated = true;
                }
            }
        }
    }
    (found, truncated)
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

/// The path placed in Claude settings, always absolute: Claude Code 2.1.353
/// ignores a rule such as `Edit(../other/**)`, so a relative spelling would
/// leave a read-only project editable. A document too large for an argument is
/// handed over as a file (`spill_large_settings`).
///
/// KT-2273 (R8) — the text is the path's own (UTF-8), never a lossy rendering.
/// A control character is refused: the CLI writes these lists into a Seatbelt
/// profile (R9). Pattern characters stay, a literal entry is not a pattern.
fn settings_path(path: &Path) -> Result<String, String> {
    let absolute = crate::core::task_worker_sandbox::sandbox_text(path)?.to_string();
    if absolute.chars().any(char::is_control) {
        return Err(format!(
            "{} holds a control character: Kronn cannot write it in Claude Code's sandbox \
             lists, so the launch is refused. Rename it",
            shown(path)
        ));
    }
    if !path.is_absolute() {
        return Err(format!(
            "{} is not an absolute path: Claude Code ignores a relative rule, so the launch is refused",
            shown(path)
        ));
    }
    Ok(absolute)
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
    let (found, truncated) = existing_secrets(root);
    let (mut named, mut unnamed): (Vec<PathBuf>, Vec<PathBuf>) = found
        .into_iter()
        .partition(|path| path.strip_prefix(root).is_ok_and(named_by_patterns));
    // A secret reached through a link is also denied where it really lies: the
    // sandbox matches the resolved path (YELLOW-NEW-4), whose name no pattern
    // may spell, so that literal is never dropped (RED-R4-3).
    let real: Vec<PathBuf> = named
        .iter()
        .chain(&unnamed)
        .filter_map(|path| path.canonicalize().ok().filter(|real| real != path))
        .collect();
    for path in real {
        named.retain(|kept| kept != &path);
        push_unique(&mut unnamed, path);
    }
    ScannedSecrets {
        unnamed,
        named,
        truncated,
    }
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
    if !output.status.success() {
        return Ok(HooksPath::Elsewhere);
    }
    // KT-2273 (R3) — decoded strictly: a lossy `hooks\u{FFFD}` would close a
    // decoy and leave the real hooks directory writable.
    let configured = String::from_utf8(output.stdout)
        .map_err(|_| {
            format!(
                "the core.hooksPath setting of {} is not UTF-8: Kronn cannot close the hooks \
                 it names to the agent. Change the setting",
                shown(root)
            )
        })?
        .trim()
        .to_string();
    if configured.is_empty() {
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

/// The room's own repository as a confined launch edits it.
fn own_root(work_dir: &Path) -> OwnRoot {
    let git = git_policy(work_dir, true);
    match hooks_path(work_dir) {
        Ok(HooksPath::Inside(hooks)) => OwnRoot {
            hooks,
            read_only: false,
            git,
        },
        Ok(HooksPath::Elsewhere) => OwnRoot {
            hooks: Vec::new(),
            read_only: false,
            git,
        },
        // Unreadable settings fail closed like a hooks path at the root.
        Ok(HooksPath::Root) | Err(_) => OwnRoot {
            hooks: Vec::new(),
            read_only: true,
            git,
        },
    }
}

/// KT-2103 — most paths a Codex room profile carries (Seatbelt rules, `bwrap`
/// mounts). A room above it is refused, not partly protected.
const CODEX_ROOM_PATHS_MAX: usize = 4000;

/// What a root's Git directory keeps closed, and what a linked worktree opens
/// outside its tree. One place for the Git policy of both engines.
#[derive(Debug, Default, PartialEq, Eq)]
struct GitPolicy {
    closed: Vec<PathBuf>,
    /// Outside the root: exactly what a commit on the worktree's own branch writes.
    writable: Vec<PathBuf>,
    /// A main checkout's `.git`, closed whole where the sandbox can reopen a path
    /// below a deny (Kronn's Seatbelt profile)...
    sealed: Vec<PathBuf>,
    /// ...and what a commit on the current branch writes, reopened below it.
    reopened: Vec<PathBuf>,
}

/// A linked worktree of the room's own repository, as its `.git` file names it.
struct LinkedWorktree {
    gitdir: PathBuf,
    common: PathBuf,
    /// `None` on a detached HEAD: no branch ref is opened.
    branch: Option<String>,
}

/// A branch name safe to turn into file paths: nothing that climbs, hides or
/// collides with a lock file.
fn plain_branch_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\0', '\\', '\n', '*', '?', '[', '~', '^', ':', ' '])
        && !name.ends_with(".lock")
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

fn linked_worktree(root: &Path) -> Option<LinkedWorktree> {
    let pointer = std::fs::read_to_string(root.join(".git")).ok()?;
    let target = pointer.trim().strip_prefix("gitdir:")?.trim();
    let gitdir = root.join(target).canonicalize().ok()?;
    let worktrees = gitdir.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    let common = worktrees.parent()?.to_path_buf();
    let declared = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    if gitdir.join(declared.trim()).canonicalize().ok()? != common
        || overlaps_protected_dir(&common)
    {
        return None;
    }
    let head = std::fs::read_to_string(gitdir.join("HEAD")).ok()?;
    let branch = head
        .trim()
        .strip_prefix("ref: refs/heads/")
        .filter(|name| plain_branch_name(name))
        .map(str::to_owned);
    Some(LinkedWorktree {
        gitdir,
        common,
        branch,
    })
}

/// The Git policy of a root. The room's own repository opens in `.git` only what
/// a commit on its current branch writes (objects, that branch's ref and reflog,
/// index); an opened project closes `.git` whole. A `.git` that is a file is
/// closed in both: it names the Git directory the next `git` reads. A linked
/// worktree of the room's own repository opens, outside its tree, only what a
/// commit on its own branch writes.
fn git_policy(root: &Path, own: bool) -> GitPolicy {
    let mut policy = GitPolicy {
        closed: git_closed(root, own),
        ..GitPolicy::default()
    };
    let git = root.join(".git");
    if own && std::fs::symlink_metadata(&git).is_ok_and(|meta| meta.file_type().is_dir()) {
        policy.reopened = commit_paths(&git, current_branch(root).as_deref());
        policy.sealed.push(git);
        return policy;
    }
    let is_file = std::fs::symlink_metadata(&git).is_ok_and(|meta| meta.file_type().is_file());
    let Some(worktree) = own
        .then(|| linked_worktree(root))
        .flatten()
        .filter(|_| is_file)
    else {
        return policy;
    };
    let LinkedWorktree {
        gitdir,
        common,
        branch,
    } = worktree;
    // The pointer files decide where the next `git` reads its config and hooks;
    // a rebase or sequencer state is replayed (its `exec` lines run) later.
    for name in [
        "config.worktree",
        "commondir",
        "gitdir",
        "hooks",
        "info",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        policy.closed.push(gitdir.join(name));
    }
    policy.closed.push(common.join("objects").join("info"));
    policy.writable.push(common.join("objects"));
    // HEAD names the branch the next launch opens: never the agent's to rewrite.
    // A commit on a branch moves its ref only; a detached HEAD cannot commit.
    policy.closed.push(gitdir.join("HEAD"));
    policy.writable.push(gitdir);
    if let Some(branch) = branch {
        for base in ["refs/heads", "logs/refs/heads"] {
            let file = common.join(base).join(&branch);
            let mut lock = file.clone().into_os_string();
            lock.push(".lock");
            policy.writable.push(file);
            policy.writable.push(PathBuf::from(lock));
        }
    }
    policy
}

/// A root's Git paths closed without a worktree decision: an opened project, a
/// plain checkout, or a nested repository.
fn git_closed(root: &Path, own: bool) -> Vec<PathBuf> {
    let git = root.join(".git");
    let is_dir = std::fs::symlink_metadata(&git).is_ok_and(|meta| meta.file_type().is_dir());
    if !own || !is_dir {
        return vec![git];
    }
    let mut closed: Vec<PathBuf> = OWN_GIT_PATHS.iter().map(|name| root.join(name)).collect();
    for path in git_dir_beside_commit(&git, current_branch(root).as_deref()) {
        if !closed.contains(&path) {
            closed.push(path);
        }
    }
    closed
}

/// What a Codex room profile closes inside one writable root: the Git policy,
/// the names a later program runs or loads, the credential files (so none is
/// created), at the top and, found by a bounded walk, at any depth.
struct RootFindings {
    read_only: Vec<PathBuf>,
    hidden: Vec<PathBuf>,
    /// Git paths a linked worktree opens outside its tree.
    writable: Vec<PathBuf>,
    sealed: Vec<PathBuf>,
    reopened: Vec<PathBuf>,
    /// KT-2246 — generated trees the walk did not enter ([`skipped_whole`]):
    /// hidden whole by the launch, or around a launch root they hold.
    skipped: Vec<PathBuf>,
    /// The walk stopped before the end: a secret past it would stay readable.
    truncated: Option<WalkCut>,
}

/// Deepest directory the Codex walk enters: Codex has no name pattern to fall
/// back on, so a deeper one is a truncated walk, refused rather than half-hidden.
const CODEX_SCAN_MAX_DEPTH: usize = 64;

/// KT-2246 — whether a walk enters the [`skipped_whole`] trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GeneratedDirs {
    /// The Claude room's link check: it hides none of them whole.
    Walk,
    /// The Codex launch: it hides each of them whole instead.
    Skip,
}

/// The bounded walk of `root`; `generated` says whether it enters the trees a
/// Codex launch hides whole.
fn guard_root(
    linux: bool,
    root: &Path,
    own: bool,
    hooks: &[PathBuf],
    generated: GeneratedDirs,
) -> RootFindings {
    let git = git_policy(root, own);
    let mut read_only: Vec<PathBuf> = git.closed;
    read_only.extend(
        hooks
            .iter()
            .filter(|hooks| hooks.starts_with(root))
            .cloned(),
    );
    let (plain, nested): (Vec<&str>, Vec<&str>) = CODE_ROOT_EXECUTABLE_PATHS
        .iter()
        .chain(KRONN_OWNED)
        .chain(CODE_ROOT_CREDENTIAL_FILES)
        .copied()
        .filter(|name| *name != ".git")
        .partition(|name| !name.contains('/'));
    for name in plain.iter().chain(&nested) {
        read_only.push(root.join(name));
    }
    let mut hidden = Vec::new();
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
    let mut visited = std::collections::HashSet::from([root
        .canonicalize()
        .unwrap_or_else(|_| root.to_path_buf())]);
    let mut seen = 0usize;
    let mut truncated = None;
    let mut skipped = Vec::new();
    // Entries counted per listed directory: what names a walk cut short.
    let mut listed: std::collections::HashMap<PathBuf, usize> = std::collections::HashMap::new();
    'walk: while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN_MAX_ENTRIES {
                truncated = Some(WalkCut::Entries(heaviest_dir(root, &listed)));
                break 'walk;
            }
            *listed.entry(dir.clone()).or_default() += 1;
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            // KT-2273 — a name that is not UTF-8 is walked and judged lossily:
            // no rule name holds U+FFFD, and skipping it left its secrets readable.
            let name = entry.file_name().to_string_lossy().into_owned();
            let judged = relative.to_string_lossy();
            if crate::acp::secret_files::is_secret_file(Path::new(judged.as_ref())) {
                hidden.push(path.clone());
                if kind.is_dir() {
                    continue;
                }
            }
            if hidden_whole(linux, &name, kind) {
                hidden.push(path.clone());
                continue;
            }
            if generated == GeneratedDirs::Skip && skipped_whole(relative, kind) {
                skipped.push(path.clone());
                continue;
            }
            if name == ".git" {
                // A nested repository's `.git` (a submodule's pointer included) is
                // closed whole, as the broker closes it.
                if depth > 0 {
                    read_only.extend(git_closed(&dir, false));
                }
                continue;
            }
            if depth > 0 {
                if plain.contains(&name.as_str()) {
                    read_only.push(path.clone());
                }
                for slashed in &nested {
                    if let Some((first, rest)) = slashed.split_once('/') {
                        if first == name {
                            read_only.push(path.join(rest));
                        }
                    }
                }
            }
            if scan_enters(&path, &name, kind, &mut visited) {
                if depth < CODEX_SCAN_MAX_DEPTH {
                    queue.push_back((path, depth + 1));
                } else if truncated.is_none() {
                    truncated = Some(WalkCut::Depth(path));
                }
            }
        }
    }
    RootFindings {
        truncated,
        skipped,
        read_only,
        hidden,
        writable: git.writable,
        sealed: git.sealed,
        reopened: git.reopened,
    }
}

/// The registered projects' directories a launch hides the secrets of: each a
/// directory, neither the work directory, inside it, nor one it opens, and
/// never Kronn's data (hidden whole anyway). Taken literally, whatever its
/// name holds (C-RED-1); one gone from the disk has nothing left to hide.
fn hidden_roots<'a>(
    registered: &[PathBuf],
    work_dir: &Path,
    opened: impl Iterator<Item = &'a PathBuf>,
) -> Result<Vec<PathBuf>, String> {
    let opened: Vec<&PathBuf> = opened.collect();
    // KT-2451 — a temp root as work directory is scratch: nothing under it is walked with it.
    let scratch = crate::core::vault_guard::is_scratch_dir(work_dir);
    let mut roots = Vec::new();
    for path in registered {
        if !path.canonicalize().is_ok_and(|real| real.is_dir()) {
            continue;
        }
        let root = literal_directory(path)?;
        // One inside an opened root is walked with it.
        if root == work_dir
            || (root.starts_with(work_dir) && !scratch)
            || opened.iter().any(|open| root.starts_with(open))
            || overlaps_protected_dir(&root)
            || is_shared_directory(&root)
        {
            continue;
        }
        push_unique(&mut roots, root);
    }
    Ok(roots)
}

/// KT-2451 — the registered projects gone from the disk that a launch in
/// `work_dir` does not own: closed to writes, so none is made again where one was.
pub(crate) fn missing_registered(
    registered: &[PathBuf],
    work_dir: &Path,
    opened: &[&PathBuf],
) -> Vec<PathBuf> {
    let scratch = crate::core::vault_guard::is_scratch_dir(work_dir);
    let own = crate::core::task_worker_sandbox::real_path(work_dir);
    registered
        .iter()
        .filter(|path| !path.exists())
        .map(|path| crate::core::task_worker_sandbox::real_path(path))
        .filter(|root| {
            *root != own
                && (scratch || !root.starts_with(&own))
                && !opened.iter().any(|open| root.starts_with(open))
        })
        .collect()
}

/// Where no name pattern holds (`linux`: `bwrap`), a registered project the
/// launch does not open is hidden whole rather than walked (KT-2103, F3);
/// one holding the work directory or an opened root is hidden around them
/// ([`masked_around`]).
fn masked_whole(linux: bool, root: &Path, work_dir: &Path, opened: &[&PathBuf]) -> bool {
    linux && !work_dir.starts_with(root) && !opened.iter().any(|open| open.starts_with(root))
}

/// KT-2103 (RED-R4-2) — where no name pattern holds (`bwrap`), a registered
/// project holding the work directory or an opened root is hidden around them:
/// each entry on the way that leads to none of them is hidden whole, so no walk
/// is left to be cut short. What stays: the work directory, the opened roots,
/// and their Git directories (a linked worktree's common one lies here).
fn masked_around(
    root: &Path,
    work_dir: &Path,
    opened: &[&PathBuf],
) -> Result<Vec<PathBuf>, String> {
    let kept: Vec<&Path> = std::iter::once(work_dir)
        .chain(opened.iter().map(|open| open.as_path()))
        .collect();
    hidden_around(root, &kept)
}

/// What hides `root` but the `kept` paths inside it (and their Git
/// directories): each entry on the way that leads to none of them, whole.
/// A link is hidden where it leads (A-RED-2: `bwrap` mounts over the target),
/// unless that is a system tree, a shared directory, or holds or lies in what
/// is kept.
pub(crate) fn hidden_around(root: &Path, kept: &[&Path]) -> Result<Vec<PathBuf>, String> {
    // A launch root that is the root itself keeps it whole (C-Y7, equal case).
    if kept.contains(&root) {
        return Ok(Vec::new());
    }
    let mut keep: Vec<PathBuf> = kept
        .iter()
        .filter(|kept| kept.starts_with(root))
        .flat_map(|kept| std::iter::once(kept.to_path_buf()).chain(git_common_dir(kept)))
        .collect();
    keep.sort();
    keep.dedup();
    let mut hidden = Vec::new();
    let mut queue = vec![root.to_path_buf()];
    while let Some(dir) = queue.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|error| {
            format!(
                "{} cannot be listed ({error}): the registered project holding this launch's \
                 directory cannot be hidden around it, so the launch does not start",
                shown(&dir)
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("{}: {error}", shown(&dir)))?;
            let path = entry.path();
            if keep.contains(&path) {
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
                // A dangling link leads to nothing to read.
                if let Ok(real) = path.canonicalize() {
                    let near = |kept: &Path| kept.starts_with(&real) || real.starts_with(kept);
                    let near_kept =
                        keep.iter().any(|kept| near(kept)) || kept.iter().any(|kept| near(kept));
                    if !near_kept && !system_tree(&real) {
                        hidden.push(real);
                    }
                }
                continue;
            }
            if keep.iter().any(|kept| kept.starts_with(&path)) {
                queue.push(path);
            } else {
                hidden.push(path);
            }
        }
    }
    hidden.sort();
    Ok(hidden)
}

/// KT-2103 (F8) — what a Codex launch outside a room hides of the `registered`
/// projects where no name pattern holds (`bwrap`): each one it does not open
/// whole, one holding the work directory or an opened root around them, like a
/// room launch.
pub fn registered_hidden_outside_room(
    work_dir: &Path,
    opened: &[PathBuf],
    registered: &[PathBuf],
) -> Result<Vec<PathBuf>, String> {
    // `bwrap` takes these paths literally: no pattern check (C-RED-1).
    let work_dir = literal_directory(work_dir)?;
    let opened: Vec<PathBuf> = opened
        .iter()
        .filter_map(|open| literal_directory(open).ok())
        .collect();
    let opened: Vec<&PathBuf> = opened.iter().collect();
    let mut hidden = Vec::new();
    for root in hidden_roots(registered, &work_dir, opened.iter().copied())? {
        if masked_whole(true, &root, &work_dir, &opened) {
            hidden.push(root);
        } else {
            hidden.extend(masked_around(&root, &work_dir, &opened)?);
        }
    }
    hidden.sort();
    hidden.dedup();
    Ok(hidden)
}

/// KT-2103 — the profile of a Codex room launch: the working directory (the
/// room's own repository) and the projects opened for editing are writable, and
/// what a later program runs or loads, and what holds a secret, is not. Built
/// once at the launch from the validated checkouts, like the Claude policy.
pub fn codex_room_launch(
    work_dir: &Path,
    checkouts: &[VerifiedCheckout],
) -> Result<crate::core::vault_guard::CodexRoomLaunch, String> {
    codex_room_launch_hiding(work_dir, checkouts, &[])
}

/// [`codex_room_launch`] that also hides the secrets of the `registered`
/// projects' directories the launch does not open (N8).
pub fn codex_room_launch_hiding(
    work_dir: &Path,
    checkouts: &[VerifiedCheckout],
    registered: &[PathBuf],
) -> Result<crate::core::vault_guard::CodexRoomLaunch, String> {
    codex_room_launch_on(cfg!(target_os = "linux"), work_dir, checkouts, registered)
}

/// [`codex_room_launch_hiding`] where no name pattern holds (`linux`: `bwrap`) or
/// where one does.
fn codex_room_launch_on(
    linux: bool,
    work_dir: &Path,
    checkouts: &[VerifiedCheckout],
    registered: &[PathBuf],
) -> Result<crate::core::vault_guard::CodexRoomLaunch, String> {
    check_platform(&AgentType::Codex)?;
    let work_dir = canonical_directory(work_dir)?;
    refuse_protected_overlap(&work_dir)?;
    if is_shared_directory(&work_dir) {
        return Err(format!(
            "{} is a shared directory, not a project repository: it is not opened for editing",
            shown(&work_dir)
        ));
    }
    // The roots and their checks are the Claude room's: same checkouts, same rules.
    let rules = ReadOnlyRepos::room_rules(&AgentType::ClaudeCode, &work_dir, checkouts)?;
    let own = own_root(&work_dir);
    if !own.read_only {
        place_closed_names_here(&work_dir)?;
    }
    for root in &rules.code_roots {
        place_closed_names_here(root)?;
    }
    let mut read_only = Vec::new();
    let mut hidden = Vec::new();
    let mut writable = rules.code_roots.clone();
    let found = guard_root(linux, &work_dir, true, &own.hooks, GeneratedDirs::Skip);
    if linux && !own.read_only {
        refuse_linked(&work_dir, &found.read_only)?;
    }
    read_only.extend(found.read_only);
    hidden.extend(found.hidden);
    let git_outside = found.writable.clone();
    writable.extend(found.writable);
    let (git_sealed, mut git_reopened) = (found.sealed, found.reopened);
    if own.read_only {
        read_only.push(work_dir.clone());
        // Nothing is reopened inside a repository closed whole.
        git_reopened.clear();
    }
    let mut skipped = found.skipped;
    let mut truncated = found.truncated.map(|cut| (work_dir.clone(), cut));
    for root in &rules.code_roots {
        let found = guard_root(linux, root, false, &rules.code_hooks, GeneratedDirs::Skip);
        if linux {
            refuse_linked(root, &found.read_only)?;
        }
        read_only.extend(found.read_only);
        hidden.extend(found.hidden);
        skipped.extend(found.skipped);
        truncated = truncated.or(found.truncated.map(|cut| (root.clone(), cut)));
    }
    // Codex reads the whole disk: the secrets of a project opened to read are
    // hidden like those of a writable one.
    for root in &rules.roots {
        let found = guard_root(linux, root, false, &[], GeneratedDirs::Skip);
        hidden.extend(found.hidden);
        skipped.extend(found.skipped);
        truncated = truncated.or(found.truncated.map(|cut| (root.clone(), cut)));
    }
    // A walk cut short is refused for an opened root only; a project not
    // opened is hidden whole where no name pattern holds (`bwrap`).
    let opened: Vec<&PathBuf> = rules.roots.iter().chain(&rules.code_roots).collect();
    // KT-2451 — a temp root is writable: the projects the room does not open for
    // editing are closed to writes there too.
    let mut write_closed: Vec<PathBuf> = rules
        .roots
        .iter()
        .chain(&rules.closed_roots)
        .cloned()
        .collect();
    let shown_closed = write_closed.clone();
    for root in hidden_roots(registered, &work_dir, opened.iter().copied())? {
        write_closed.push(root.clone());
        if masked_whole(linux, &root, &work_dir, &opened) {
            hidden.push(root);
        } else if linux {
            hidden.extend(masked_around(&root, &work_dir, &opened)?);
        } else {
            let found = guard_root(linux, &root, false, &[], GeneratedDirs::Skip);
            hidden.extend(found.hidden);
            skipped.extend(found.skipped);
        }
    }
    write_closed.extend(missing_registered(registered, &work_dir, &opened));
    // As registered too: one spelled by a link inside a writable root refuses
    // the launch (the link could be replaced), whatever it resolves to.
    let resolved = write_closed.clone();
    write_closed.extend(
        registered
            .iter()
            .filter(|path| {
                !resolved.contains(path)
                    && resolved.contains(&crate::core::task_worker_sandbox::real_path(path))
            })
            .cloned(),
    );
    if let Some((root, cut)) = truncated {
        return Err(walk_cut_refusal(linux, &root, &cut));
    }
    // KT-2246 — a generated tree the walks skipped is hidden whole; one holding
    // the work directory or an opened root (the room runs in a task lane) is
    // hidden around them, each other entry whole.
    let kept: Vec<&Path> = std::iter::once(work_dir.as_path())
        .chain(opened.iter().map(|open| open.as_path()))
        .collect();
    for dir in skipped {
        if kept.iter().any(|kept| kept.starts_with(&dir)) {
            hidden.extend(hidden_around(&dir, &kept)?);
        } else {
            hidden.push(dir);
        }
    }
    read_only.sort();
    read_only.dedup();
    hidden.sort();
    hidden.dedup();
    // KT-2273 — the sandbox takes its paths as text, resolved: one that is not
    // UTF-8 would be closed at another path, so the launch does not start.
    if let Some(odd) = read_only
        .iter()
        .chain(&hidden)
        .find_map(|path| crate::core::vault_guard::unspelled(path))
    {
        return Err(not_utf8_refusal(&odd));
    }
    if read_only.len() + hidden.len() > CODEX_ROOM_PATHS_MAX {
        tracing::warn!(
            paths = read_only.len() + hidden.len(),
            limit = CODEX_ROOM_PATHS_MAX,
            "Codex room exceeds the protected path limit"
        );
        if opened.is_empty() {
            // The room itself can exhaust the profile without a grant to remove.
            let name = project_folder(&work_dir);
            return Err(match crate::core::saved_language::saved_ui_language().as_str() {
                "fr" => format!("Codex ne démarre pas. Le projet « {name} » dépasse à lui seul la limite de chemins protégés. Ouvrez la discussion dans un projet plus petit."),
                "es" => format!("Codex no arranca. El proyecto «{name}» por sí solo supera el límite de rutas protegidas. Abra la discusión en un proyecto más pequeño."),
                "zh" => format!("Codex 无法启动。仅项目“{name}”就已超出受保护路径的数量限制。请在较小的项目中打开讨论。"),
                _ => format!("Codex cannot start. The project “{name}” alone exceeds the protected path limit. Open the discussion in a smaller project."),
            });
        }
        return Err(rules.too_many_projects_refusal("Codex"));
    }
    Ok(crate::core::vault_guard::CodexRoomLaunch::workspace_write(
        crate::core::vault_guard::CodexRoomRoots {
            extra_writable: writable,
            extra_read_only_inside: read_only,
            extra_hidden: hidden,
            git_sealed,
            git_reopened,
            git_outside,
            write_closed,
            shown_closed,
        },
    ))
}

/// Names an agent's own instruction files hold: closed to a confined agent,
/// open at full access, where the owner decided a project's instructions are
/// the agent's to edit.
fn is_instruction_entry(name: &str) -> bool {
    matches!(
        name,
        "AGENTS.md"
            | "CLAUDE.md"
            | "GEMINI.md"
            | ".cursorrules"
            | ".windsurfrules"
            | ".clinerules"
            | ".github/copilot-instructions.md"
            | ".github/instructions"
    )
}

/// Whether `relative` holds the `/`-separated `entry` as consecutive names, at
/// any depth, whatever the case: a case-insensitive disk reads `.GITHOOKS` as `.githooks`.
fn holds_entry(relative: &[&std::ffi::OsStr], entry: &str) -> bool {
    let parts: Vec<&str> = entry.split('/').collect();
    relative.windows(parts.len()).any(|window| {
        window
            .iter()
            .zip(&parts)
            .all(|(name, part)| name.to_string_lossy().eq_ignore_ascii_case(part))
    })
}

/// Whether a write to `resolved` (canonical, `relative` to its root) lands on
/// what Git, a hook manager, an editor or an agent runs or loads later: the
/// same names the Claude and Codex policies close. `own` is the room's own
/// repository, whose `.git` opens only what a commit on `branch` (its current
/// branch at the launch) writes. The agents' instruction files stay open when
/// `instructions_open` (full access).
pub fn write_is_closed(
    root: &Path,
    resolved: &Path,
    relative: &Path,
    own: bool,
    hooks: &[PathBuf],
    branch: Option<&str>,
    instructions_open: bool,
) -> bool {
    if hooks.iter().any(|hooks| resolved.starts_with(hooks)) {
        return true;
    }
    let names: Vec<&std::ffi::OsStr> = relative
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    if let Some(at) = names
        .iter()
        .position(|name| name.to_string_lossy().eq_ignore_ascii_case(".git"))
    {
        // Only the top `.git` of the own repository, a directory, is partly open.
        let top_dir = own
            && at == 0
            && std::fs::symlink_metadata(root.join(".git")).is_ok_and(|meta| meta.is_dir());
        if !top_dir || !commit_writes(&names[1..], branch) {
            return true;
        }
    }
    CODE_ROOT_EXECUTABLE_PATHS
        .iter()
        .filter(|entry| **entry != ".git")
        .chain(
            KRONN_OWNED
                .iter()
                .filter(|entry| !instructions_open || !is_instruction_entry(entry)),
        )
        .chain(CODE_ROOT_CREDENTIAL_FILES)
        .any(|entry| holds_entry(&names, entry))
}

/// One directory a native session may touch, canonical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerRoot {
    pub path: PathBuf,
    pub writable: bool,
    /// The room's own repository: its `.git` keeps objects, refs and the index
    /// writable; an opened project's `.git` is closed whole.
    pub own: bool,
    /// `core.hooksPath` inside the root: a hook written there runs later.
    pub hooks: Vec<PathBuf>,
    /// The own repository's branch at the launch: the only ref a write may move.
    pub branch: Option<String>,
}

#[cfg(any(test, feature = "test-support"))]
impl ReadOnlyRepos {
    /// The directories this policy opens, for the tests of the launch arguments.
    pub fn roots_for_tests(&self) -> &[PathBuf] {
        &self.roots
    }
}

impl BrokerRoot {
    /// A root; the own repository's hooks path and branch are read now, so a
    /// root built without the launch's policy still closes them.
    pub fn new(path: PathBuf, writable: bool, own: bool) -> Self {
        let (mut writable, mut hooks, mut branch) = (writable, Vec::new(), None);
        if own {
            match hooks_inside(&path) {
                Some(found) => hooks = found,
                None => writable = false,
            }
            branch = current_branch(&path);
        }
        Self {
            path,
            writable,
            own,
            hooks,
            branch,
        }
    }
}

/// KT-2103 — the roots a native ACP agent's permission broker limits it to: the
/// room's own repository and the validated checkouts, each as the launch opens
/// it. Built once at the launch, like the Claude and Codex policies.
pub fn native_room_roots(
    work_dir: &Path,
    checkouts: &[VerifiedCheckout],
) -> Result<Vec<BrokerRoot>, String> {
    check_room_platform(&AgentType::OpenCode)?;
    let work_dir = canonical_directory(work_dir)?;
    refuse_protected_overlap(&work_dir)?;
    if is_shared_directory(&work_dir) {
        return Err(format!(
            "{} is a shared directory, not a project repository: it is not opened for editing",
            work_dir.display()
        ));
    }
    let own = own_root(&work_dir);
    let mut roots = vec![BrokerRoot {
        branch: current_branch(&work_dir),
        path: work_dir.clone(),
        writable: !own.read_only,
        own: true,
        hooks: own.hooks,
    }];
    for checkout in checkouts.iter().filter(|checkout| !checkout.closed) {
        checkout.still_holds()?;
        refuse_overlap(&checkout.root, &work_dir)?;
        let mut root = BrokerRoot::new(checkout.root.clone(), false, false);
        if checkout.writable {
            refuse_protected_overlap(&checkout.root)?;
            // `core.hooksPath` may have changed since the plan.
            match hooks_path(&checkout.root)? {
                HooksPath::Root => {}
                HooksPath::Inside(paths) => {
                    root.writable = true;
                    root.hooks = paths;
                }
                HooksPath::Elsewhere => root.writable = true,
            }
        }
        roots.push(root);
    }
    Ok(roots)
}

/// KT-2103 — a registered project an HTTP agent reaches at Accès complet, as a
/// root: `None` for what Kronn never opens (its data, a shared directory). A
/// `core.hooksPath` at the root leaves it read-only.
pub fn registered_project_root(path: &Path) -> Option<BrokerRoot> {
    let root = canonical_directory(path).ok()?;
    refuse_protected_overlap(&root).ok()?;
    if is_shared_directory(&root) {
        return None;
    }
    let mut out = BrokerRoot::new(root.clone(), true, false);
    match hooks_path(&root) {
        Ok(HooksPath::Elsewhere) => {}
        Ok(HooksPath::Inside(paths)) => out.hooks = paths,
        // Unreadable settings fail closed like a hooks path at the root.
        Ok(HooksPath::Root) | Err(_) => out.writable = false,
    }
    Some(out)
}

/// KT-2103 (F1) — what a later launch or tool reads, closed on Linux before it
/// exists: `bwrap` mounts only over a path that exists, so the launch places an
/// empty one first. The agents' configuration directories and Kronn's own,
/// the hook managers' directories (an empty directory is not in `git status`).
const PLACEHOLDER_DIRS: &[&str] = &[
    ".claude",
    ".codex",
    ".gemini",
    ".kiro",
    ".vibe",
    ".opencode",
    ".cursor",
    ".kronn",
    ".ai",
    ".husky",
    ".githooks",
    ".lefthook",
];
/// What the placed `.mcp.json` holds: no server. The runner reads it as no file.
pub const MCP_JSON_PLACEHOLDER: &str = "{\"mcpServers\":{}}\n";
/// The MCP and configuration files an agent loads at its next launch, with a
/// content each reads as "nothing configured". `.envrc` is loaded by the
/// owner's shell, whose `direnv` Kronn cannot see.
pub const PLACEHOLDER_FILES: &[(&str, &str)] = &[
    (".mcp.json", MCP_JSON_PLACEHOLDER),
    ("opencode.json", "{}\n"),
    ("opencode.jsonc", "{}\n"),
    (".envrc", ""),
];
/// Read by lefthook, which only a Git hook starts.
const LEFTHOOK_FILES: &[&str] = &[
    "lefthook.yml",
    "lefthook.yaml",
    "lefthook-local.yml",
    ".lefthook.yml",
];

/// Whether a hook of `root` (its Git hooks, or `core.hooksPath` inside it)
/// starts lefthook: only then is a lefthook file read by a later commit.
fn hooks_start_lefthook(root: &Path) -> bool {
    let mut dirs: Vec<PathBuf> = git_common_dir(root)
        .map(|dir| dir.join("hooks"))
        .into_iter()
        .collect();
    dirs.extend(hooks_inside(root).unwrap_or_default());
    dirs.iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| entry.metadata().is_ok_and(|meta| meta.len() <= 64 * 1024))
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .any(|text| text.windows(8).any(|window| window == b"lefthook"))
}

/// The placeholders a Linux launch places in `root`: the directories, the
/// configuration files, and lefthook's files where a lefthook file exists or a
/// hook starts lefthook.
fn placeholders(root: &Path) -> Vec<(&'static str, Option<&'static str>)> {
    let mut out: Vec<(&str, Option<&str>)> =
        PLACEHOLDER_DIRS.iter().map(|dir| (*dir, None)).collect();
    out.extend(
        PLACEHOLDER_FILES
            .iter()
            .map(|(name, content)| (*name, Some(*content))),
    );
    if LEFTHOOK_FILES
        .iter()
        .any(|name| std::fs::symlink_metadata(root.join(name)).is_ok())
        || hooks_start_lefthook(root)
    {
        out.extend(LEFTHOOK_FILES.iter().map(|name| (*name, Some(""))));
    }
    out
}

/// KT-2103 (R1) — `bwrap` mounts on a link's target, never on the link: the
/// agent could remove the link and create the name. A closed name that a later
/// launch loads, or a hooks path inside the tree with a link on its way, is
/// refused on Linux.
fn refuse_linked_closed_names(root: &Path) -> Result<(), String> {
    let mut paths: Vec<PathBuf> = placeholders(root)
        .into_iter()
        .map(|(name, _)| root.join(name))
        .collect();
    paths.extend(
        hooks_inside(root)
            .unwrap_or_default()
            .into_iter()
            .filter(|hooks| hooks.starts_with(root)),
    );
    refuse_linked(root, &paths)
}

/// KT-2103 (A-RED-3) — every closed path of a writable `root`, at any depth
/// (`apps/web/.claude`, `.kiro/settings/mcp.json`), with a link on its way
/// from the root: refused on Linux, where the mount lands on the target.
fn refuse_linked_closed_paths(
    linux: bool,
    root: &Path,
    own: bool,
    hooks: &[PathBuf],
) -> Result<(), String> {
    if !linux {
        return Ok(());
    }
    // KT-2246 — the full walk: the Claude room does not hide a pnpm store
    // whole, so a closed name behind a link inside one is still refused.
    refuse_linked(
        root,
        &guard_root(linux, root, own, hooks, GeneratedDirs::Walk).read_only,
    )
}

/// The first path of `paths` below `root` with a link on its way, refused.
fn refuse_linked(root: &Path, paths: &[PathBuf]) -> Result<(), String> {
    for path in paths {
        let mut at = path.as_path();
        while at != root && at.starts_with(root) {
            if std::fs::symlink_metadata(at).is_ok_and(|meta| meta.file_type().is_symlink()) {
                return Err(format!(
                    "{} is a symbolic link: on this system Kronn closes the link's target, \
                     not the name, so a confined agent could replace it. Replace the link \
                     with a copy, or raise the room to Accès complet",
                    shown(at)
                ));
            }
            let Some(parent) = at.parent() else { break };
            at = parent;
        }
    }
    Ok(())
}

/// KT-2103 (F1) — places the absent [`placeholders`] in a writable `root`
/// before a Linux launch binds them read-only. They stay after the turn (an
/// empty directory, or a file that configures nothing). Each is created where
/// nothing is, never through a link ([`place_file`], a single-name `mkdir`); one
/// that cannot be placed, or a closed name that is a link, refuses the launch.
pub fn place_closed_names(root: &Path) -> Result<(), String> {
    refuse_linked_closed_names(root)?;
    for (name, content) in placeholders(root) {
        let path = root.join(name);
        let placed = match content {
            None => std::fs::create_dir(&path),
            Some(content) => place_file(&path, content),
        };
        match placed {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(format!(
                    "{} cannot be closed before the launch ({error}): the agent could create \
                     it, and a later launch would read it",
                    shown(&path)
                ))
            }
        }
    }
    // A link placed between the check and the creation is refused too.
    refuse_linked_closed_names(root)?;
    if let Err(error) = exclude_placeholders(root) {
        // Cosmetic: the placeholders only show in `git status`.
        tracing::warn!(root = %root.display(), "placeholders not excluded from Git: {error}");
    }
    Ok(())
}

/// Kronn's block in a repository's `info/exclude` (local, never committed).
const EXCLUDE_BEGIN: &str = "# >>> Kronn: empty files that close a name to agents (Linux)";
const EXCLUDE_END: &str = "# <<< Kronn";

/// Puts `content` at `path` whole or not at all: staged beside it, then hard
/// linked in, which fails on any existing name (a link included) and replaces
/// nothing. A failure never leaves a partial file at `path`.
fn place_file(path: &Path, content: &str) -> std::io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(std::io::Error::other("no parent directory"));
    };
    let staged = staged_file(dir, &name.to_string_lossy(), content.as_bytes())?;
    let linked = std::fs::hard_link(&staged, path);
    let _ = std::fs::remove_file(&staged);
    linked
}

/// A new file in `dir` holding `content`, under a name no other launch uses;
/// only a file this call created is ever removed.
fn staged_file(dir: &Path, stem: &str, content: &[u8]) -> std::io::Result<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    for _ in 0..8 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let count = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = dir.join(format!(
            "{stem}.kronn-{}-{nanos}-{count}",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                return match std::io::Write::write_all(&mut file, content) {
                    Ok(()) => Ok(path),
                    Err(error) => {
                        let _ = std::fs::remove_file(&path);
                        Err(error)
                    }
                };
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free staging name",
    ))
}

/// KT-2103 — keeps the placeholders in `root` out of `git status` through the
/// repository's `info/exclude`, in one Kronn block. That file is shared by
/// every checkout of the repository (main and linked worktrees), so each line
/// is decided over all of them by [`kronn_owns`]: a name is excluded while some
/// checkout holds Kronn's placeholder and none holds a user file; a name gone
/// from every checkout is no longer excluded, so a file the user writes there
/// later shows. Residuals: a user file created in another checkout after this
/// launch stays hidden until the next launch; a user file holding exactly the
/// placeholder's content (an empty `.envrc`) reads as Kronn's. A pattern or a
/// negation the user wrote is never overridden; a line outside the block is
/// never touched. The file is replaced, never written through a link.
fn exclude_placeholders(root: &Path) -> Result<(), String> {
    // Only a checkout's top: a pattern there is relative to it.
    if std::fs::symlink_metadata(root.join(".git")).is_err() {
        return Ok(());
    }
    let Some(common) = git_common_dir(root) else {
        return Ok(());
    };
    let info = common.join("info");
    match std::fs::symlink_metadata(&info) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            return Err(format!("{} is not a plain directory", info.display()))
        }
        Ok(_) => {}
        Err(_) => std::fs::create_dir(&info).map_err(|error| error.to_string())?,
    }
    let exclude = info.join("exclude");
    let current = match std::fs::symlink_metadata(&exclude) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(format!("{} is not a plain file", exclude.display()))
        }
        Ok(_) => std::fs::read_to_string(&exclude).map_err(|error| error.to_string())?,
        Err(_) => String::new(),
    };
    let checkouts = checkouts_of(&common, root);
    // Every placeholder still in `root`, created by this launch or an earlier one.
    let candidates: Vec<&str> = PLACEHOLDER_FILES
        .iter()
        .map(|(name, _)| *name)
        .chain(LEFTHOOK_FILES.iter().copied())
        .filter(|name| held(root, name) == Held::Placeholder)
        .collect();
    let next = excluded(&current, &candidates, |name| kronn_owns(&checkouts, name));
    if next == current {
        return Ok(());
    }
    let staged =
        staged_file(&info, "exclude", next.as_bytes()).map_err(|error| error.to_string())?;
    std::fs::rename(&staged, &exclude).map_err(|error| {
        let _ = std::fs::remove_file(&staged);
        error.to_string()
    })
}

/// Every checkout sharing the Git directory `common`, read from it without
/// running Git: the main one above a `.git`, and each linked worktree's
/// recorded `gitdir` (`<checkout>/.git`). `root` is always one.
fn checkouts_of(common: &Path, root: &Path) -> Vec<PathBuf> {
    let mut found = vec![root.to_path_buf()];
    if common.file_name().is_some_and(|name| name == ".git") {
        found.extend(common.parent().map(Path::to_path_buf));
    }
    let linked = std::fs::read_dir(common.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten();
    for entry in linked {
        let gitdir = entry.path().join("gitdir");
        if !std::fs::symlink_metadata(&gitdir)
            .is_ok_and(|meta| meta.is_file() && meta.len() <= 4096)
        {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&gitdir) else {
            continue;
        };
        // A relative path (`worktree.useRelativePaths`) is relative to the entry.
        let dot_git = entry.path().join(text.trim());
        found.extend(dot_git.parent().map(Path::to_path_buf));
    }
    let mut unique: Vec<PathBuf> = Vec::new();
    for path in found {
        let path = path.canonicalize().unwrap_or(path);
        if !unique.contains(&path) {
            unique.push(path);
        }
    }
    unique
}

/// What a placeholder name holds in one checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Absent,
    Placeholder,
    User,
}

/// The content Kronn places at `name`; `None` for any other name.
fn placeholder_content(name: &str) -> Option<&'static str> {
    PLACEHOLDER_FILES
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, content)| *content)
        .or_else(|| LEFTHOOK_FILES.contains(&name).then_some(""))
}

/// What `name` holds in `checkout`. Only Kronn's placeholder names are read,
/// and only a plain file of the placeholder's exact length; anything else
/// (another name, a link, a directory, an unreadable entry) is the user's.
fn held(checkout: &Path, name: &str) -> Held {
    let Some(wanted) = placeholder_content(name) else {
        return Held::User;
    };
    let path = checkout.join(name);
    let meta = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Held::Absent,
        Err(_) => return Held::User,
        Ok(meta) => meta,
    };
    if !meta.file_type().is_file() || meta.len() != wanted.len() as u64 {
        return Held::User;
    }
    let mut bytes = Vec::new();
    let read = std::fs::File::open(&path).and_then(|file| {
        std::io::Read::read_to_end(&mut std::io::Read::take(file, meta.len() + 1), &mut bytes)
    });
    if read.is_ok() && bytes == wanted.as_bytes() {
        Held::Placeholder
    } else {
        Held::User
    }
}

/// Whether Kronn's line for `name` belongs in the shared exclude: some checkout
/// holds the placeholder, and none holds a user file of that name.
fn kronn_owns(checkouts: &[PathBuf], name: &str) -> bool {
    let states: Vec<Held> = checkouts
        .iter()
        .map(|checkout| held(checkout, name))
        .collect();
    !states.contains(&Held::User) && states.contains(&Held::Placeholder)
}

/// `current` with Kronn's block rewritten in place (appended when there is
/// none): its names and the `candidates` that `keep` accepts and that no user
/// line lists or negates. Every other line keeps its bytes. Pure.
fn excluded(current: &str, candidates: &[&str], keep: impl Fn(&str) -> bool) -> String {
    let lines: Vec<&str> = current.split_inclusive('\n').collect();
    let text = |line: &str| line.trim_end_matches(['\n', '\r']).to_string();
    // A block is a BEGIN with a later END and no marker between; an orphan
    // marker is a user line like any other.
    let mut open = None;
    let mut span = None;
    for (at, line) in lines.iter().enumerate() {
        let line = text(line);
        if line == EXCLUDE_BEGIN {
            open = Some(at);
        } else if let (EXCLUDE_END, Some(begin)) = (line.as_str(), open) {
            span = Some((begin, at));
            break;
        }
    }
    let (before, block, after) = match span {
        Some((begin, end)) => (&lines[..begin], &lines[begin + 1..end], &lines[end + 1..]),
        None => (&lines[..], &lines[..0], &lines[..0]),
    };
    let user_has = |pattern: &str| {
        before
            .iter()
            .chain(after)
            .any(|line| text(line).trim() == pattern)
    };
    let wanted = |name: &str| {
        keep(name)
            && !user_has(&format!("/{name}"))
            && !user_has(name)
            // Git's last match wins: Kronn's line would override the user's negation.
            && !user_has(&format!("!/{name}"))
            && !user_has(&format!("!{name}"))
    };
    let mut names: Vec<String> = Vec::new();
    let from_block = block.iter().map(|line| {
        let line = text(line);
        let line = line.trim();
        line.strip_prefix('/').unwrap_or(line).to_string()
    });
    let listed = from_block.chain(candidates.iter().map(|name| name.to_string()));
    for name in listed {
        if !name.is_empty() && !names.contains(&name) && wanted(name.as_str()) {
            names.push(name);
        }
    }
    let mut next = before.concat();
    if !names.is_empty() {
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(EXCLUDE_BEGIN);
        next.push('\n');
        for name in &names {
            next.push('/');
            next.push_str(name);
            next.push('\n');
        }
        next.push_str(EXCLUDE_END);
        next.push('\n');
    }
    next.push_str(&after.concat());
    // A file Kronn has nothing to change in keeps its exact bytes.
    if next.trim_end() == current.trim_end() {
        return current.to_string();
    }
    next
}

/// [`place_closed_names`] on this host: Linux only.
fn place_closed_names_here(root: &Path) -> Result<(), String> {
    if cfg!(target_os = "linux") {
        place_closed_names(root)
    } else {
        Ok(())
    }
}

/// Names the launch closes that do not exist yet and that no placeholder
/// covers. `bwrap` mounts only over a path that exists, so on Linux the agent
/// can still create them; Seatbelt matches the path and closes them anyway.
/// What is left is what no later launch loads as code or configuration: the
/// instruction files, `.vscode`, `.env`, and lefthook's files where no hook
/// starts lefthook.
pub fn names_not_closable_yet(root: &Path, linux: bool) -> Vec<String> {
    if !linux {
        return Vec::new();
    }
    let covered: Vec<&str> = placeholders(root)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let names: Vec<&str> = CODE_ROOT_EXECUTABLE_PATHS
        .iter()
        .chain(KRONN_OWNED)
        .chain(CODE_ROOT_CREDENTIAL_FILES)
        .copied()
        .filter(|name| *name != ".git")
        .filter(|name| {
            !covered
                .iter()
                .any(|placed| name == placed || name.starts_with(&format!("{placed}/")))
        })
        .collect();
    // The own `.git` is bound read-only whole there: its names are closed too.
    let mut missing: Vec<String> = names
        .into_iter()
        .filter(|name| std::fs::symlink_metadata(root.join(name)).is_err())
        .map(str::to_owned)
        .collect();
    missing.sort();
    missing.dedup();
    missing
}

/// The hooks `core.hooksPath` puts inside `root`; `None` when it is the root
/// itself (every file a hook) or unreadable: nothing in it may then be written.
pub fn hooks_inside(root: &Path) -> Option<Vec<PathBuf>> {
    match hooks_path(root) {
        Ok(HooksPath::Inside(paths)) => Some(paths),
        Ok(HooksPath::Elsewhere) => Some(Vec::new()),
        Ok(HooksPath::Root) | Err(_) => None,
    }
}

/// The room's own repository has `core.hooksPath` at its root: every file in it
/// would be a hook, so the launch cannot open it for editing.
pub fn own_hooks_at_root(work_dir: &Path) -> bool {
    work_dir
        .canonicalize()
        .ok()
        .is_some_and(|dir| matches!(hooks_path(&dir), Ok(HooksPath::Root) | Err(_)))
}

/// A code root may not contain, or be inside, the Kronn data directory (or the
/// backup directory): its shell would write the vault from there.
pub fn overlaps_protected_dir(root: &Path) -> bool {
    crate::core::trust_sandbox::protected_dirs()
        .iter()
        .any(|protected| root.starts_with(protected) || protected.starts_with(root))
}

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

/// The filesystem root, the home or the temporary directory: never a repository.
pub fn is_shared_directory(path: &Path) -> bool {
    // Windows can supply a profile directory without setting HOME.
    is_shared_directory_with_homes(
        path,
        crate::core::child_env::var_os("HOME").map(PathBuf::from),
        crate::core::trust_sandbox::host_home(),
    )
}

fn is_shared_directory_with_homes(
    path: &Path,
    env_home: Option<PathBuf>,
    host_home: Option<PathBuf>,
) -> bool {
    let real = |dir: PathBuf| dir.canonicalize().unwrap_or(dir);
    path.parent().is_none()
        || path == real(std::env::temp_dir())
        || env_home.is_some_and(|home| path == real(home))
        || host_home.is_some_and(|home| path == real(home))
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
        check_room_platform(agent)?;
        let work_dir = canonical_directory(work_dir)?;
        let path = crate::core::host_paths::resolve_host_path(location);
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
        let path = crate::core::host_paths::resolve_host_path(location);
        if !path.is_absolute() || location.trim().is_empty() {
            return None;
        }
        // A closed root is a literal sandbox entry (KT-2103, YELLOW-A): any name
        // but a line break, which no settings line or profile carries as such.
        let root = path.canonicalize().ok()?;
        if !root.is_dir() || root.to_str()?.contains(['\n', '\r']) {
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
        matches!(hooks_path(&self.root), Ok(HooksPath::Root) | Err(_))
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

/// A room's checkout is opened for Claude Code, Codex, and a native ACP agent
/// whose broker limits it to the room's roots (KT-2103).
fn check_room_platform(agent: &AgentType) -> Result<(), String> {
    // An HTTP agent's file tools run in Kronn, like a native runtime's broker.
    let native = matches!(
        agent,
        AgentType::OpenCode
            | AgentType::GeminiCli
            | AgentType::CopilotCli
            | AgentType::Kiro
            | AgentType::Vibe
            | AgentType::Ollama
            | AgentType::LiteLlm
            | AgentType::Nvidia
            | AgentType::Custom
    );
    if native && !cfg!(windows) {
        return Ok(());
    }
    check_platform(agent)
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

/// Trees a link may lead into and stay readable: read-only toolchains and the
/// kernel's interfaces. Deeper under any other system directory (`/run/secrets`,
/// `/opt/app`, `/etc/app`, `/var/lib`, `/Library/…`) a link is hidden where it leads.
const LINK_KEPT_TREES: &[&str] = &[
    "/usr",
    "/nix/store",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/System",
    "/dev",
    "/proc",
    "/sys",
];

/// KT-2103 (YELLOW-B) — a link target a launch cannot lose: in a kept tree, a
/// system directory itself or a directory holding one (`/etc`, `/opt`, `/`), or a
/// shared directory (the root, the home, the temporary directory).
fn system_tree(path: &Path) -> bool {
    LINK_KEPT_TREES.iter().any(|tree| path.starts_with(tree))
        || SYSTEM_DIRS
            .iter()
            .chain(&["/private/etc", "/private/var"])
            .any(|dir| Path::new(dir).starts_with(path))
        || is_shared_directory(path)
}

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
            crate::core::data_dir::config_dir().ok(),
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
    pub(crate) fn allow_closing(&self, root: &Path) -> bool {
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
            let path = crate::core::host_paths::resolve_host_path(location);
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
            closed_roots: Vec::new(),
            granted_dirs,
            own: None,
            hidden_roots: Vec::new(),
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
        Self::room_policy(agent, work_dir, checkouts, max_bytes, None).map(Some)
    }

    /// KT-2103 — the policy of a confined room launch (Standard, Confiance):
    /// built with or without opened projects, so the room's own repository is
    /// writable either way. The work directory is a writable root, so it may
    /// not overlap Kronn's data and may not be a shared directory.
    pub fn resolve_room_confined(
        agent: &AgentType,
        work_dir: &Path,
        checkouts: &[VerifiedCheckout],
    ) -> Result<Self, String> {
        Self::resolve_room_confined_hiding(agent, work_dir, checkouts, &[])
    }

    /// [`Self::resolve_room_confined`] that also hides the secrets of the
    /// `registered` projects' directories the launch does not open (N8).
    pub fn resolve_room_confined_hiding(
        agent: &AgentType,
        work_dir: &Path,
        checkouts: &[VerifiedCheckout],
        registered: &[PathBuf],
    ) -> Result<Self, String> {
        let canonical = canonical_directory(work_dir)?;
        refuse_protected_overlap(&canonical)?;
        if is_shared_directory(&canonical) {
            return Err(format!(
                "{} is a shared directory, not a project repository: it is not opened for editing",
                canonical.display()
            ));
        }
        Self::room_policy(
            agent,
            work_dir,
            checkouts,
            ROOM_SETTINGS_MAX_BYTES,
            Some(registered),
        )
    }

    /// `registered` is `Some` for a confined launch: the projects whose secrets
    /// it hides besides the ones it opens.
    fn room_policy(
        agent: &AgentType,
        work_dir: &Path,
        checkouts: &[VerifiedCheckout],
        max_bytes: usize,
        registered: Option<&[PathBuf]>,
    ) -> Result<Self, String> {
        let confined = registered.is_some();
        let work_dir = canonical_directory(work_dir)?;
        let mut policy = Self::room_rules(agent, &work_dir, checkouts)?;
        // A confined launch edits its own repository: it keeps what a code root keeps.
        policy.own = confined.then(|| own_root(&work_dir));
        // KT-2273 — every Git path the rules close must be spelled as itself
        // (a ref `feat(x)` or a name that is not UTF-8 would close another path).
        for path in policy.own.iter().flat_map(|own| &own.git.closed) {
            claude_rule_text(path)?;
        }
        if confined {
            let linux = cfg!(target_os = "linux");
            if let Some(own) = policy.own.as_ref().filter(|own| !own.read_only) {
                place_closed_names_here(&work_dir)?;
                refuse_linked_closed_paths(linux, &work_dir, true, &own.hooks)?;
            }
            for root in &policy.code_roots {
                place_closed_names_here(root)?;
                refuse_linked_closed_paths(linux, root, false, &policy.code_hooks)?;
            }
        }
        policy.hidden_roots = hidden_roots(
            registered.unwrap_or_default(),
            &work_dir,
            policy.roots.iter().chain(&policy.code_roots),
        )?;
        // The walk happens here, once, at the launch. Selection happens only
        // after every root has contributed to the same settings byte budget.
        let mut scans = policy
            .roots
            .iter()
            .chain(&policy.code_roots)
            .chain(confined.then_some(&work_dir))
            .map(|root| (root.clone(), scan_secrets(root)))
            .collect::<Vec<_>>();
        // Where no pattern holds, a walk cut short would leave secrets readable:
        // refused for an opened root.
        let linux = cfg!(target_os = "linux");
        if let Some((root, _)) = scans.iter().find(|(_, scan)| linux && scan.truncated) {
            return Err(format!(
                "{} holds more files than Kronn scans for secrets ({SCAN_MAX_ENTRIES}, depth \
                 {SCAN_MAX_DEPTH}): Claude Code cannot hide them by name on this system, so \
                 the room does not start",
                root.display()
            ));
        }
        let opened: Vec<&PathBuf> = policy.roots.iter().chain(&policy.code_roots).collect();
        for root in &policy.hidden_roots {
            let scan = if masked_whole(linux, root, &work_dir, &opened) {
                ScannedSecrets {
                    unnamed: vec![root.clone()],
                    ..ScannedSecrets::default()
                }
            } else if linux {
                ScannedSecrets {
                    unnamed: masked_around(root, &work_dir, &opened)?,
                    ..ScannedSecrets::default()
                }
            } else {
                scan_secrets(root)
            };
            scans.push((root.clone(), scan));
        }
        // Where no pattern holds (`bwrap`), every secret found is a must.
        if linux {
            for (_, scan) in &mut scans {
                let named = std::mem::take(&mut scan.named);
                scan.unnamed.extend(named);
            }
        }
        // KT-2273 — Claude's rules and sandbox lists take text: a secret or hook
        // path that is not UTF-8 would be denied at another path.
        if let Some(odd) = scans
            .iter()
            .flat_map(|(_, scan)| scan.named.iter().chain(&scan.unnamed))
            .find(|path| path.to_str().is_none())
        {
            return Err(not_utf8_refusal(odd));
        }
        // The hook paths are written in permission rules too: spelled as themselves.
        for hooks in policy
            .own
            .iter()
            .flat_map(|own| &own.hooks)
            .chain(&policy.code_hooks)
        {
            claude_rule_text(hooks)?;
        }
        policy.fit_scanned_to_room_budget(&work_dir, &scans, max_bytes)?;
        // The CLI's `allowRead` re-opens a denied path below a kept tree.
        if policy.guard_secrets && cfg!(target_os = "macos") {
            let args = policy.args(&AgentType::ClaudeCode, &work_dir)?;
            if let Some(path) = denied_under_kept_tree(policy.settings_document(&args), &work_dir) {
                return Err(format!(
                    "{path} must stay hidden but lies in a system or package-manager tree \
                     Claude Code keeps readable: move Kronn's data or the project elsewhere"
                ));
            }
        }
        Ok(policy)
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
                        let args = policy.args(&AgentType::ClaudeCode, &work_dir)?;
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
        refuse_unspellable_closed_inside(&closed, roots.iter().chain(&code_roots))?;
        Ok(Self {
            roots,
            code_roots,
            closed_roots: closed,
            scanned: Vec::new(),
            code_hooks,
            guard_secrets: true,
            granted_dirs: Vec::new(),
            own: None,
            hidden_roots: Vec::new(),
        })
    }

    fn settings_root(&self, root: &Path) -> Result<String, String> {
        settings_path(root)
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
    ) -> Result<(), String> {
        self.scanned.clear();
        let required = self.args(&AgentType::ClaudeCode, work_dir)?;
        let mandatory_len = self.settings_document(&required).len();
        if mandatory_len > max_bytes || !sandbox_holds(self.settings_document(&required), 100) {
            tracing::warn!(
                "a room's fixed rules need {mandatory_len} bytes and {} sandbox paths, above \
                 {max_bytes} bytes and {SANDBOX_PATHS_MAX} paths",
                sandbox_weight(self.settings_document(&required)).0,
            );
            return Err(self.too_many_projects_refusal("Claude Code"));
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
                    Ok((
                        root.clone(),
                        paths
                            .iter()
                            .map(|path| settings_path(path))
                            .collect::<Result<Vec<_>, _>>()?,
                    ))
                })
                .collect::<Result<_, String>>()?;
            let args = self.args(&AgentType::ClaudeCode, work_dir)?;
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
        let current = self.args(&AgentType::ClaudeCode, work_dir)?;
        let settings: serde_json::Value =
            serde_json::from_str(self.settings_document(&current)).expect("settings are JSON");
        // Entries as encoded: a literal and a glob of one spelling are two.
        let encoded_entries = |list: &str| -> std::collections::HashSet<String> {
            settings["sandbox"]["filesystem"][list]
                .as_array()
                .into_iter()
                .flatten()
                .map(serde_json::Value::to_string)
                .collect()
        };
        let mut deny_read = encoded_entries("denyRead");
        let mut deny_write = encoded_entries("denyWrite");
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
            let code = self.code_roots.contains(root)
                || (self.own.is_some() && root.as_path() == work_dir);
            for path in &scan.named {
                let path = settings_path(path)?;
                let encoded = ClaudeSandboxPath::Literal(path.clone()).entry().to_string();
                let read_bytes = usize::from(!deny_read.contains(&encoded)) * (encoded.len() + 1);
                let write_bytes =
                    usize::from(code && !deny_write.contains(&encoded)) * (encoded.len() + 1);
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
                deny_read.insert(encoded.clone());
                if code {
                    deny_write.insert(encoded);
                }
                let selected = self
                    .scanned
                    .iter_mut()
                    .find(|(selected_root, _)| selected_root == root)
                    .expect("every scanned root has a selection");
                push_unique_string(&mut selected.1, path);
            }
        }
        let final_args = self.args(&AgentType::ClaudeCode, work_dir)?;
        let final_len = self.settings_document(&final_args).len();
        if final_len > max_bytes || !sandbox_holds(self.settings_document(&final_args), 100) {
            tracing::warn!(
                "a room's Claude settings grew to {final_len} bytes and {} sandbox paths, above \
                 {max_bytes} bytes and {SANDBOX_PATHS_MAX} paths",
                sandbox_weight(self.settings_document(&final_args)).0
            );
            return Err(self.too_many_projects_refusal("Claude Code"));
        }
        Ok(())
    }

    /// KT-1971 — the projects the room opens, by folder, those open for editing
    /// first (they cost the most), in the saved UI language.
    fn too_many_projects_refusal(&self, agent: &str) -> String {
        let names = |roots: &[PathBuf]| -> Vec<String> {
            roots.iter().map(|root| project_folder(root)).collect()
        };
        too_many_projects_refusal_in(
            agent,
            &names(&self.code_roots),
            &names(&self.roots),
            &crate::core::saved_language::saved_ui_language(),
        )
    }

    /// KT-2273 — `Err` when a rule cannot spell a path: `args` is left as it
    /// was and the launch is refused.
    pub fn apply(
        &self,
        agent: &AgentType,
        work_dir: &Path,
        args: &mut Vec<String>,
    ) -> Result<(), String> {
        let mut applied = args.clone();
        let prompt = applied.pop().expect("command builder ends with a prompt");
        applied.retain(|arg| {
            arg != "--dangerously-skip-permissions" && !arg.starts_with("--sandbox=")
        });
        applied.extend(self.args(agent, work_dir)?);
        // KT-1495 — one `--settings` document: the vault rules join the policy's.
        crate::core::vault_guard::fold_vault_into_claude_settings(
            &mut applied,
            &self.granted_dirs,
        )?;
        applied.push(prompt);
        *args = applied;
        Ok(())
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

    pub fn args(&self, agent: &AgentType, work_dir: &Path) -> Result<Vec<String>, String> {
        match agent {
            AgentType::ClaudeCode => {
                // KT-2273 — a root whose text goes into a permission rule is spelled
                // as itself, or the launch is refused (`Edit(//p/a[b]/**)` would
                // close `/p/ab`, leaving the read-only `/p/a[b]` editable).
                let ruled = |root: &Path| -> Result<String, String> {
                    // Both texts come from the same components; only a Windows path spells them apart, and rooms refuse Windows.
                    claude_rule_text(root)?;
                    self.settings_root(root)
                };
                let mut deny: Vec<String> = self
                    .roots
                    .iter()
                    .map(|path| Ok(rule("Edit", &ruled(path)?, "**")))
                    .collect::<Result<_, String>>()?;
                let literal = ClaudeSandboxPath::Literal;
                let mut allow_write = vec![literal(settings_path(work_dir)?)];
                for root in &self.code_roots {
                    allow_write.push(literal(self.settings_root(root)?));
                }
                let mut deny_write: Vec<ClaudeSandboxPath> = self
                    .roots
                    .iter()
                    .map(|root| self.settings_root(root).map(literal))
                    .collect::<Result<_, _>>()?;
                let mut deny_read: Vec<ClaudeSandboxPath> = Vec::new();
                // KT-2100 — a linked worktree's `.git` pointer names the repository Kronn and
                // the owner's git trust there: read, never written (as for a task worker).
                if git_pointer_file(work_dir) {
                    let root = ruled(work_dir)?;
                    // Claude Code matches these rules in any letter case on macOS; every
                    // case is still spelled, for a version that matches as written.
                    for name in git_name_cases() {
                        for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
                            deny.push(rule(tool, &root, &name));
                        }
                    }
                    push_entry(&mut deny_write, literal(format!("{root}/.git")));
                }
                // A granted project the launch does not open has no rule of its
                // own: its directory is closed whole, secrets included.
                for closed in &self.closed_roots {
                    let root = self.settings_root(closed)?;
                    // Inside an opened project the file tools reach it too. A
                    // name no rule spells never gets here
                    // (`refuse_unspellable_closed_inside` refused the launch).
                    if rule_spells(&root)
                        && self
                            .roots
                            .iter()
                            .chain(&self.code_roots)
                            .any(|open| closed.starts_with(open))
                    {
                        deny.push(rule("Read", &root, "**"));
                        deny.push(rule("Edit", &root, "**"));
                    }
                    push_entry(&mut deny_read, literal(root.clone()));
                    push_entry(&mut deny_write, literal(root));
                }
                // A room's read-only checkouts keep their secrets closed too: a
                // lower level never reads what `code` cannot.
                if self.guard_secrets {
                    for root in &self.roots {
                        let settings_root = ruled(root)?;
                        deny.extend(secret_rules(&["Read"], &settings_root));
                        for path in secret_sandbox_paths(&settings_root, self.scanned_for(root)) {
                            push_entry(&mut deny_read, path);
                        }
                    }
                }
                for root in &self.hidden_roots {
                    for path in self.scanned_for(root) {
                        push_entry(&mut deny_read, literal(path.clone()));
                    }
                }
                for root in &self.code_roots {
                    let settings_root = ruled(root)?;
                    deny.extend(code_root_deny_rules(
                        root,
                        &settings_root,
                        &self.code_hooks,
                        false,
                    )?);
                    for path in secret_sandbox_paths(&settings_root, self.scanned_for(root)) {
                        push_entry(&mut deny_read, path.clone());
                        push_entry(&mut deny_write, path);
                    }
                    for path in
                        executable_sandbox_paths(root, &settings_root, &self.code_hooks, false)?
                    {
                        push_entry(&mut deny_write, path);
                    }
                }
                if let Some(own) = &self.own {
                    let settings_root = ruled(work_dir)?;
                    deny.extend(code_root_deny_rules(
                        work_dir,
                        &settings_root,
                        &own.hooks,
                        true,
                    )?);
                    for path in secret_sandbox_paths(&settings_root, self.scanned_for(work_dir)) {
                        push_entry(&mut deny_read, path.clone());
                        push_entry(&mut deny_write, path);
                    }
                    for path in
                        executable_sandbox_paths(work_dir, &settings_root, &own.hooks, true)?
                    {
                        push_entry(&mut deny_write, path);
                    }
                    // The Git policy shared with Codex: a `.git` file stays closed,
                    // a linked worktree opens only what its own branch commits write.
                    for path in &own.git.closed {
                        // KT-2273 — spelled as itself, or the launch is refused.
                        let text = claude_rule_text(path)?;
                        push_entry(&mut deny_write, literal(settings_path(path)?));
                        for tool in ["Edit", "Write"] {
                            for suffix in ["", "/**"] {
                                push_unique_string(&mut deny, format!("{tool}(/{text}{suffix})"));
                            }
                        }
                    }
                    // `bwrap` binds only what exists: a name Git would obey there
                    // cannot be closed before it is created, so Linux keeps the
                    // own `.git` and a linked worktree's Git directory read-only.
                    if cfg!(target_os = "linux") {
                        for git in &own.git.sealed {
                            push_entry(&mut deny_write, literal(settings_path(git)?));
                        }
                    } else {
                        for path in &own.git.writable {
                            push_entry(&mut allow_write, literal(settings_path(path)?));
                        }
                    }
                    if own.read_only {
                        for tool in ["Edit", "Write"] {
                            deny.push(rule(tool, &settings_root, "**"));
                        }
                        push_entry(&mut deny_write, literal(settings_root));
                    }
                }
                let allow_write = claude_sandbox_entries(&allow_write);
                let deny_write = claude_sandbox_entries(&deny_write);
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
                        "credentials": claude_hidden_sign_in(),
                        "filesystem": {
                            "disabled": false,
                            "allowWrite": allow_write,
                            "denyWrite": deny_write
                        }
                    }
                });
                // KT-2103 (N8) — the secret names across the whole disk, toolchains
                // kept readable; on macOS only, where the CLI matches globs.
                let mut allow_read = Vec::new();
                if self.guard_secrets && cfg!(target_os = "macos") {
                    let (deny, allow) = disk_secret_claude_globs();
                    for glob in deny {
                        push_entry(&mut deny_read, ClaudeSandboxPath::Glob(glob));
                    }
                    allow_read = allow;
                }
                if !deny_read.is_empty() {
                    settings["sandbox"]["filesystem"]["denyRead"] =
                        claude_sandbox_entries(&deny_read);
                }
                if !allow_read.is_empty() {
                    settings["sandbox"]["filesystem"]["allowRead"] = serde_json::json!(allow_read);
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
                    )?;
                }
                for root in self.roots.iter().chain(&self.code_roots) {
                    let root = crate::core::task_worker_sandbox::sandbox_text(root)?;
                    args.extend(["--add-dir".into(), root.to_string()]);
                }
                Ok(args)
            }
            AgentType::Codex => {
                // --add-dir is a WRITE grant in Codex. Explicit read entries
                // also protect repositories located below /tmp or TMPDIR; Kronn's
                // own profile, where it replaces this one, closes them (KT-2451).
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
                let quoted = |path: &Path| -> Result<String, String> {
                    serde_json::to_string(crate::core::task_worker_sandbox::sandbox_text(path)?)
                        .map_err(|error| format!("Unable to encode {}: {error}", shown(path)))
                };
                for root in &self.roots {
                    filesystem.push(format!("{}=\"read\"", quoted(root)?));
                }
                // KT-2100 — the worktree's `.git` pointer is read only, as for Claude.
                if git_pointer_file(work_dir) {
                    let dir = work_dir
                        .canonicalize()
                        .unwrap_or_else(|_| work_dir.to_path_buf());
                    filesystem.push(format!("{}=\"read\"", quoted(&dir.join(".git"))?));
                }
                args.extend(["-c".into(), format!(
                    "permissions={{kronn_read_only_repos={{extends=\":workspace\",workspace_roots={{}},filesystem={{{}}}}}}}",
                    filesystem.join(",")
                )]);
                Ok(args)
            }
            _ => unreachable!("provider checked at resolution"),
        }
    }
}

/// KT-2528 — the `sandbox.credentials` of a Claude Code launch: its commands do not
/// receive the variables the CLI signs in with.
pub fn claude_hidden_sign_in() -> serde_json::Value {
    let hidden: Vec<_> = crate::core::child_env::AgentFamily::Claude
        .sign_in_names()
        .iter()
        .map(|name| serde_json::json!({ "name": name, "mode": "deny" }))
        .collect();
    serde_json::json!({ "envVars": hidden })
}

/// Names a refusal lists before it counts the others.
const REFUSAL_NAMES: usize = 8;

fn project_folder(root: &Path) -> String {
    shown(Path::new(root.file_name().unwrap_or(root.as_os_str())))
}

/// KT-1971 — a room whose projects need more rules than the agent's sandbox
/// carries: what to reduce, the projects open for editing (`code`) first.
pub fn too_many_projects_refusal_in(
    agent: &str,
    code: &[String],
    read: &[String],
    language: &str,
) -> String {
    let list = |names: &[String]| -> String {
        let mut shown: Vec<String> = names
            .iter()
            .take(REFUSAL_NAMES)
            .map(|name| match language {
                "en" | "zh" => format!("“{name}”"),
                "es" => format!("«{name}»"),
                _ => format!("« {name} »"),
            })
            .collect();
        let more = names.len().saturating_sub(REFUSAL_NAMES);
        if more > 0 {
            shown.push(match language {
                "fr" if more == 1 => "1 autre".to_string(),
                "fr" => format!("{more} autres"),
                "es" => format!("{more} más"),
                "zh" => format!("另外 {more} 个"),
                _ => format!("{more} more"),
            });
        }
        shown.join(", ")
    };
    let every: Vec<String> = code.iter().chain(read).cloned().collect();
    let (code, every) = (list(code), list(&every));
    match (language, code.is_empty()) {
        ("fr", false) => format!("{agent} ne démarre pas : les projets ouverts à cette discussion demandent plus de règles de protection que son bac à sable n'en porte. Ouvrez {code} en Lecture plutôt qu'en Modification, ou retirez de la discussion ceux dont elle n'a pas besoin parmi {every}, puis réessayez"),
        ("fr", true) => format!("{agent} ne démarre pas : les projets ouverts à cette discussion demandent plus de règles de protection que son bac à sable n'en porte. Retirez de la discussion ceux dont elle n'a pas besoin parmi {every}, puis réessayez"),
        ("es", false) => format!("{agent} no arranca: los proyectos abiertos a esta discusión piden más reglas de protección de las que lleva su sandbox. Abra {code} en Lectura en lugar de Modificación, o quite de la discusión los que no necesita entre {every}, y vuelva a intentarlo"),
        ("es", true) => format!("{agent} no arranca: los proyectos abiertos a esta discusión piden más reglas de protección de las que lleva su sandbox. Quite de la discusión los que no necesita entre {every}, y vuelva a intentarlo"),
        ("zh", false) => format!("{agent} 无法启动：向此讨论开放的项目所需的保护规则超出了其沙箱的承载上限。请将 {code} 改为以“读取”而非“修改”方式打开，或从此讨论中移除 {every} 中不需要的项目，然后重试"),
        ("zh", true) => format!("{agent} 无法启动：向此讨论开放的项目所需的保护规则超出了其沙箱的承载上限。请从此讨论中移除 {every} 中不需要的项目，然后重试"),
        (_, false) => format!("{agent} cannot start: the projects opened to this discussion need more protection rules than its sandbox carries. Open {code} in Read instead of Edit, or remove from the discussion those it does not need among {every}, and try again"),
        (_, true) => format!("{agent} cannot start: the projects opened to this discussion need more protection rules than its sandbox carries. Remove from the discussion those it does not need among {every}, and try again"),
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

/// KT-2103 (RED-R4-1) — the Claude settings of a launch with no access decision
/// (a general or overlapping debate, a project-less turn) below full access:
/// its shell is not allowed, so the file tools are what reach the disk. Each
/// registered project it does not work in is denied to them whole, one holding
/// its directory around it ([`hidden_around`]). A path no rule can spell
/// (pattern characters) blocks every read outside the working directories
/// instead. `None` when there is nothing to deny.
pub(crate) fn claude_registered_settings(
    work_dir: &Path,
    registered: &[PathBuf],
) -> Result<Option<String>, String> {
    let closed = claude_closed_paths(work_dir, registered, &[])?;
    Ok(registered_settings_of(cfg!(windows), &closed))
}

/// What the file tools of such a launch never read: each registered project it
/// neither works in nor opens, one holding such a directory around it.
fn claude_closed_paths(
    work_dir: &Path,
    registered: &[PathBuf],
    linked: &[PathBuf],
) -> Result<Vec<PathBuf>, String> {
    let work_dir = literal_directory(work_dir)?;
    let kept: Vec<&Path> = std::iter::once(work_dir.as_path())
        .chain(linked.iter().map(PathBuf::as_path))
        .collect();
    let mut closed = Vec::new();
    for root in hidden_roots(registered, &work_dir, linked.iter())? {
        if kept.iter().any(|kept| kept.starts_with(&root)) {
            closed.extend(hidden_around(&root, &kept)?);
        } else {
            closed.push(root);
        }
    }
    Ok(closed)
}

/// KT-2457 — [`claude_registered_settings`] for an audit that reads the `linked`
/// repositories. A `Read` rule, not `--add-dir`: an added directory takes edits
/// and file commands (`cp`, `mv`) in `acceptEdits`, and brings its own skills. The
/// shell is closed: `grep -r` there prints a file the `Read` rules deny.
pub fn claude_linked_settings(
    work_dir: &Path,
    registered: &[PathBuf],
    linked: &[VerifiedCheckout],
) -> Result<Option<String>, String> {
    if linked.is_empty() {
        return claude_registered_settings(work_dir, registered);
    }
    let mut allow = Vec::new();
    let mut deny = vec!["Bash".to_string(), "PowerShell".to_string()];
    let mut roots = Vec::new();
    for checkout in linked {
        checkout.still_holds()?;
        let root = claude_rule_text(&checkout.root)?;
        push_unique_string(&mut allow, format!("Read(/{root}/**)"));
        for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
            for suffix in ["", "/**"] {
                push_unique_string(&mut deny, format!("{tool}(/{root}{suffix})"));
            }
        }
        for rule in secret_rules(&["Read"], &root) {
            push_unique_string(&mut deny, rule);
        }
        roots.push(checkout.root.clone());
    }
    for path in claude_closed_paths(work_dir, registered, &roots)? {
        let text = claude_rule_text(&path)?;
        for suffix in ["", "/**"] {
            push_unique_string(&mut deny, format!("Read(/{text}{suffix})"));
        }
    }
    Ok(Some(
        serde_json::json!({ "permissions": { "allow": allow, "deny": deny } }).to_string(),
    ))
}

/// Whether the name of `path` is one the rules of [`claude_audit_docs_settings`]
/// close at any depth, in the letter case they are written in.
fn closed_by_pattern(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    crate::core::audit_docs::CLOSED_NAMES.contains(&name)
        || SECRET_FILE_GLOBS.iter().any(|glob| {
            let parts: Vec<&str> = glob.split('*').collect();
            match parts.as_slice() {
                [whole] => name == *whole,
                [start, end] => {
                    name.len() >= start.len() + end.len()
                        && name.starts_with(start)
                        && name.ends_with(end)
                }
                ["", middle, ""] => name.contains(middle),
                _ => false,
            }
        })
}

/// KT-2734 — `settings` with the one folder an audit step writes: its edits are
/// allowed there and refused on what `docs` closes, on the names a later program
/// loads and on the secrets. The launch's `dontAsk` mode refuses the rest.
pub fn claude_audit_docs_settings(
    settings: Option<String>,
    docs: &crate::core::audit_docs::AuditDocsRoots,
) -> Result<String, String> {
    let mut settings: serde_json::Value = match settings {
        Some(text) => serde_json::from_str(&text).map_err(|error| error.to_string())?,
        None => serde_json::json!({}),
    };
    let tools = ["Edit", "Write"];
    let root = claude_rule_text(&docs.dir)?;
    let allow = tools.map(|tool| rule(tool, &root, "**")).to_vec();
    let mut deny = secret_rules(&tools, &root);
    for name in crate::core::audit_docs::CLOSED_NAMES {
        deny.extend(rules_for_name(&tools, &root, name, true));
    }
    for path in &docs.closed {
        // Named by a pattern above: a path no rule can spell (`[slug]/CLAUDE.md`)
        // must not refuse the step, nor a long list outgrow the command line.
        if closed_by_pattern(path) {
            continue;
        }
        let text = claude_rule_text(path)?;
        for tool in tools {
            for suffix in ["", "/**"] {
                deny.push(format!("{tool}(/{text}{suffix})"));
            }
        }
    }
    for (list, rules) in [("allow", allow), ("deny", deny)] {
        let kept = &mut settings["permissions"][list];
        if !kept.is_array() {
            *kept = serde_json::json!([]);
        }
        let kept = kept.as_array_mut().expect("just made an array");
        for rule in rules.into_iter().map(serde_json::Value::from) {
            if !kept.contains(&rule) {
                kept.push(rule);
            }
        }
    }
    Ok(settings.to_string())
}

/// KT-2457 — the secrets of the `linked` repositories a Codex audit reads, hidden
/// one by one where no name pattern holds (`linux`: `bwrap`).
pub fn codex_linked_hidden(
    linux: bool,
    linked: &[VerifiedCheckout],
) -> Result<Vec<PathBuf>, String> {
    let mut hidden = Vec::new();
    for checkout in linked {
        checkout.still_holds()?;
        if !linux {
            continue;
        }
        let found = guard_root(linux, &checkout.root, false, &[], GeneratedDirs::Skip);
        if let Some(cut) = &found.truncated {
            return Err(walk_cut_refusal(linux, &checkout.root, cut));
        }
        hidden.extend(found.hidden);
        hidden.extend(found.skipped);
    }
    Ok(hidden)
}

/// KT-2457 — why an audit in `work_dir` cannot open this repository linked to its
/// project; `None` when it can. The launch checks again what can change.
pub fn linked_refusal(
    agent: &AgentType,
    work_dir: &Path,
    registered: &[PathBuf],
    checkout: &VerifiedCheckout,
) -> Option<String> {
    let root = &checkout.root;
    if overlaps_protected_dir(root) || is_shared_directory(root) {
        return Some("it holds, or lies in, a directory Kronn never opens".into());
    }
    let real = crate::core::task_worker_sandbox::real_path;
    if registered.iter().any(|path| {
        let path = real(path);
        path != *root && path.starts_with(root)
    }) {
        return Some("it holds another project registered in Kronn".into());
    }
    let one = std::slice::from_ref(checkout);
    match agent {
        AgentType::ClaudeCode => {
            if let Err(why) = claude_rule_text(root) {
                return Some(why);
            }
            // The cause can name another project: it goes to the log, not to the agent.
            claude_linked_settings(work_dir, registered, one)
                .err()
                .map(|why| {
                    tracing::warn!("Linked repository not opened: {why}");
                    "Kronn could not keep the other projects closed beside it".into()
                })
        }
        AgentType::Codex => codex_linked_hidden(cfg!(target_os = "linux"), one).err(),
        _ => checkout.still_holds().err(),
    }
}

/// The settings of [`claude_registered_settings`] for the `closed` paths, as
/// Windows (`windows`) or Unix spells them: a path no rule spells blocks reads.
fn registered_settings_of(windows: bool, closed: &[PathBuf]) -> Option<String> {
    let mut deny = Vec::new();
    let mut block_outside = false;
    for path in closed {
        let Ok(text) = claude_rule_text_on(windows, path) else {
            block_outside = true;
            continue;
        };
        for suffix in ["", "/**"] {
            push_unique_string(&mut deny, format!("Read(/{text}{suffix})"));
        }
    }
    if deny.is_empty() && !block_outside {
        return None;
    }
    let mut permissions = serde_json::json!({ "deny": deny });
    if block_outside {
        permissions["blockReadsOutsideWorkingDirectories"] = serde_json::json!(true);
    }
    Some(serde_json::json!({ "permissions": permissions }).to_string())
}

/// KT-2103 — Claude Code on a host with no OS sandbox (Restricted): no sandbox to
/// turn on, but the CLI's own rules still hold. The project's settings are not
/// loaded (they could allow what Kronn refuses), and the own repository's
/// secrets and executables are denied to the file tools, as in a confined room.
pub fn restricted_claude_args(work_dir: &Path) -> Result<Vec<String>, String> {
    let work_dir = canonical_directory_named(
        work_dir,
        "the working directory of this Claude Code launch, held by its own rules on a host \
         with no system sandbox (Restricted),",
    )?;
    let own = own_root(&work_dir);
    // KT-2273 — a rule that does not spell its path closes nothing: such a path
    // refuses the launch.
    let root = claude_rule_text(&work_dir)?.to_string();
    for hooks in &own.hooks {
        claude_rule_text(hooks)?;
    }
    let mut deny = code_root_deny_rules(&work_dir, &root, &own.hooks, true)?;
    for path in &own.git.closed {
        let text = claude_rule_text(path)?;
        for tool in ["Edit", "Write"] {
            for suffix in ["", "/**"] {
                push_unique_string(&mut deny, format!("{tool}(/{text}{suffix})"));
            }
        }
    }
    let settings = serde_json::json!({
        "permissions": {
            "blockReadsOutsideWorkingDirectories": true,
            "deny": deny
        }
    });
    let mut args = vec![
        "--setting-sources".into(),
        String::new(),
        "--settings".into(),
        settings.to_string(),
    ];
    crate::core::vault_guard::fold_vault_into_claude_settings(&mut args, &[])?;
    Ok(args)
}

fn canonical_directory(path: &Path) -> Result<PathBuf, String> {
    canonical_directory_named(path, "read_only_repos path")
}

/// [`canonical_directory`], the refusal naming `what` the path is for, so it
/// says why this launch needs a rule there.
fn canonical_directory_named(path: &Path, what: &str) -> Result<PathBuf, String> {
    let canonical = literal_directory(path)?;
    check_directory_rule(&canonical, path, what)?;
    Ok(canonical)
}

fn check_directory_rule(canonical: &Path, path: &Path, what: &str) -> Result<(), String> {
    // Validate the rule spelling, keeping the native path for filesystem use.
    // On Windows the drive prefix and separators are not part of a name.
    if claude_rule_text(canonical).is_err() {
        return Err(format!(
            "{what} contains permission-pattern or control characters: {}",
            shown(path)
        ));
    }
    Ok(())
}

/// KT-2103 (C-RED-1) — a directory as `bwrap` and a literal sandbox entry take
/// it: any name, pattern characters included. Only a root a launch opens needs
/// [`canonical_directory`]; one it hides never goes through a pattern.
fn literal_directory(path: &Path) -> Result<PathBuf, String> {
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
            policy
                .apply(&AgentType::ClaudeCode, work, &mut args)
                .unwrap();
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
        let args = policy.args(&AgentType::Codex, &work).unwrap();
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
        policy
            .apply(&AgentType::ClaudeCode, &work, &mut args)
            .unwrap();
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
        // KT-2528: what the CLI signs in with is not for its commands.
        let hidden = settings["sandbox"]["credentials"]["envVars"]
            .as_array()
            .unwrap();
        for name in ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"] {
            assert!(hidden.contains(&serde_json::json!({ "name": name, "mode": "deny" })));
        }
        // The read-only rule first, then the Kronn data-dir rules (KT-1495) in
        // the same document.
        let mut deny = vec![format!("Edit(/{}/**)", repo.display())];
        deny.extend(crate::core::vault_guard::claude_permission_deny().unwrap());
        assert_eq!(settings["permissions"]["deny"], serde_json::json!(deny));
        assert_eq!(
            settings["sandbox"]["filesystem"]["denyRead"],
            serde_json::json!(crate::core::vault_guard::claude_sandbox_deny_read().unwrap())
        );
        assert_eq!(
            settings["sandbox"]["filesystem"]["denyWrite"],
            serde_json::json!(std::iter::once(repo.display().to_string())
                .chain(crate::core::vault_guard::claude_sandbox_deny_read().unwrap())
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
        policy.apply(&AgentType::Codex, &work, &mut args).unwrap();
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
        let args = policy.args(&AgentType::ClaudeCode, &work).unwrap();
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
        let codex = policy.args(&AgentType::Codex, &work).unwrap().join(" ");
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

    // KT-2103 — Standard and Confiance: the room's own repository is editable
    // with no opened project, and Kronn's data stays out of reach.
    // N8 — a confined Claude room hides the secrets of a registered project it does
    // not open and of a folder reached through a link, by path; on macOS the names
    // are denied across the disk too, templates and CA bundles allowed back.
    #[cfg(unix)] // links made with std::os::unix::fs::symlink
    #[serial_test::serial] // reads KRONN_DATA_DIR, which other tests point elsewhere
    #[test]
    fn a_confined_claude_room_hides_registered_and_linked_secrets() {
        let (temp, work, registered) = fixture();
        let linked = temp.path().canonicalize().unwrap().join("linked");
        std::fs::create_dir(&linked).unwrap();
        std::fs::write(registered.join(".env"), "x").unwrap();
        std::fs::write(registered.join(".env.example"), "x").unwrap();
        std::fs::write(linked.join("credentials.json"), "x").unwrap();
        std::os::unix::fs::symlink(&linked, work.join("vendor")).unwrap();
        let settings_of = |registered: &[PathBuf]| -> serde_json::Value {
            let policy = ReadOnlyRepos::resolve_room_confined_hiding(
                &AgentType::ClaudeCode,
                &work,
                &[],
                registered,
            )
            .unwrap();
            let args = policy.args(&AgentType::ClaudeCode, &work).unwrap();
            let at = args.iter().position(|arg| arg == "--settings").unwrap();
            serde_json::from_str(&args[at + 1]).unwrap()
        };
        let settings = settings_of(std::slice::from_ref(&registered));
        let list = |name: &str| -> Vec<String> {
            settings["sandbox"]["filesystem"][name]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(|path| path.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let deny = list("denyRead");
        // A secret reached through a link is denied where it really lies too;
        // a project not opened is walked (macOS) or hidden whole (Linux, F3).
        let hidden_project = if cfg!(target_os = "linux") {
            registered.clone()
        } else {
            registered.join(".env")
        };
        for secret in [
            hidden_project,
            work.join("vendor/credentials.json"),
            linked.join("credentials.json"),
        ] {
            assert!(
                deny.contains(&secret.display().to_string()),
                "{secret:?}: {deny:?}"
            );
        }
        assert!(!deny.contains(&registered.join(".env.example").display().to_string()));
        let allow = list("allowRead");
        // One bracketed glob per name, which the CLI's converter turns into a
        // class (F5); globs on macOS only; no template re-opened, as
        // `allowRead` wins (F6).
        assert!(
            !allow.iter().any(|glob| glob.contains("xample")),
            "{allow:?}"
        );
        assert_eq!(
            deny.contains(&"/**/.[eE][nN][vV]*".to_string()),
            cfg!(target_os = "macos"),
            "{deny:?}"
        );
        assert!(!deny
            .iter()
            .any(|glob| glob == "/**/.env*" || glob == "/**/.ENV*"));
        assert_eq!(
            allow.contains(&"/**/[cC][aA][cC][eE][rR][tT].[pP][eE][mM]".to_string()),
            cfg!(target_os = "macos")
        );
        // The work directory and Kronn's data are never a hidden root.
        let own = settings_of(&[work.clone(), registered.clone()]);
        assert_eq!(
            own["sandbox"]["filesystem"]["denyRead"],
            settings["sandbox"]["filesystem"]["denyRead"]
        );
    }

    #[test]
    fn a_denied_path_under_a_kept_tree_is_named_and_a_glob_is_not() {
        let document = |deny: &[&str]| {
            serde_json::json!({"sandbox": {"filesystem": {"denyRead": deny}}}).to_string()
        };
        let work = Path::new("/Users/me/work");
        assert_eq!(
            denied_under_kept_tree(&document(&["/opt/homebrew/var/kronn/vault"]), work),
            Some("/opt/homebrew/var/kronn/vault".to_string())
        );
        assert_eq!(
            denied_under_kept_tree(&document(&["/etc/kronn"]), work),
            Some("/etc/kronn".to_string())
        );
        assert_eq!(
            denied_under_kept_tree(
                &document(&["/Users/me/work/.env", "/**/.env*", "a/.env"]),
                work
            ),
            None
        );
    }

    #[test]
    fn a_secret_name_becomes_one_bracketed_claude_glob() {
        assert_eq!(name_glob(".env*"), ".[eE][nN][vV]*");
        assert_eq!(name_glob("*.pem"), "*.[pP][eE][mM]");
        assert_eq!(
            name_glob(".kronn/backups"),
            ".[kK][rR][oO][nN][nN]/[bB][aA][cC][kK][uU][pP][sS]"
        );
        let (deny, allow) = disk_secret_claude_globs();
        // One glob per name: the room budget pays for each name once.
        assert_eq!(deny.len(), SECRET_FILE_GLOBS.len() + SECRET_DIR_NAMES.len());
        assert!(deny.contains(&"/**/[iI][dD]_[rR][sS][aA]*".to_string()));
        assert_eq!(
            allow.len(),
            DISK_SECRET_KEPT_NAMES.len() + DISK_SECRET_KEPT_TREES.len()
        );
        assert!(allow.contains(&"/opt/homebrew/**".to_string()));
    }

    // RED-R4-3 — the scan names a
    // secret by its pattern's own case only, so any other case (`id_RSA`,
    // `KEY.PEM`, `.SSH`) and the real path behind a link are literals that are
    // never dropped, whatever the bracketed globs also cover.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_secret_no_glob_spells_is_a_literal_that_is_never_dropped() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".SSH")).unwrap();
        std::fs::create_dir_all(root.join("apps/.ssh")).unwrap();
        for name in [
            "id_RSA",
            "KEY.PEM",
            ".SSH/config",
            "apps/.ssh/config",
            ".env.Prod",
            ".env",
            "prod-secrets.txt",
        ] {
            std::fs::write(root.join(name), "S").unwrap();
        }
        std::os::unix::fs::symlink(root.join("prod-secrets.txt"), root.join(".env.local")).unwrap();
        let scan = scan_secrets(&root);
        for must in ["id_RSA", "KEY.PEM", "prod-secrets.txt"] {
            assert!(scan.unnamed.contains(&root.join(must)), "{must}: {scan:?}");
        }
        assert!(
            scan.unnamed
                .iter()
                .any(|path| path.starts_with(root.join(".SSH"))),
            "{scan:?}"
        );
        // A-RED-1 — a directory glob denies what lies below it too: the CLI
        // reads a `denyRead` glob with `XPo` (`…(/.*)?$`, functions `NF`/`gi`
        // of the 2.1.332 binary), so a lowercase `.ssh/config` may be dropped.
        let (deny, _) = disk_secret_claude_globs();
        for named in &scan.named {
            let relative = named.strip_prefix(&root).unwrap();
            let name = named.file_name().unwrap().to_str().unwrap();
            let by_file = SECRET_FILE_GLOBS.iter().any(|pattern| {
                name_matches(pattern, name) && deny.contains(&format!("/**/{}", name_glob(pattern)))
            });
            let by_dir = SECRET_DIR_NAMES.iter().any(|dir| {
                relative
                    .to_str()
                    .is_some_and(|path| format!("/{path}/").contains(&format!("/{dir}/")))
                    && deny.contains(&format!("/**/{}", name_glob(dir)))
            });
            assert!(
                by_file || by_dir,
                "{named:?} is droppable but no glob spells it: {deny:?}"
            );
        }
        assert!(scan.named.contains(&root.join(".env.Prod")), "{scan:?}");
        assert!(
            scan.named
                .iter()
                .any(|path| path.starts_with(root.join("apps/.ssh"))),
            "{scan:?}"
        );
    }

    // RED-R4-2 — the registered main checkout holding the room's worktree
    // (`<project>/.kronn/worktrees/x`) is hidden around it, nothing walked.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_registered_project_holding_the_work_dir_is_hidden_around_it() {
        let (_temp, _work, repo) = fixture();
        let work = repo.join(".kronn/worktrees/x");
        let sibling = repo.join(".kronn/worktrees/y");
        let opened = repo.join("libs/opened");
        for dir in [
            &work,
            &sibling,
            &opened,
            &repo.join("apps/api"),
            &repo.join("libs/other"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(repo.join("apps/api/.env.Prod"), "S").unwrap();
        std::fs::write(repo.join("README.md"), "r").unwrap();
        std::os::unix::fs::symlink("/usr", repo.join("link")).unwrap();
        let hidden = masked_around(&repo, &work, &[&opened]).unwrap();
        for path in ["apps", "README.md", ".kronn/worktrees/y", "libs/other"] {
            assert!(hidden.contains(&repo.join(path)), "{path}: {hidden:?}");
        }
        // The way to what is kept, what is kept, its Git directory and a link stay.
        for path in [
            ".kronn",
            ".kronn/worktrees",
            ".kronn/worktrees/x",
            "libs",
            "libs/opened",
            ".git",
            "link",
        ] {
            assert!(!hidden.contains(&repo.join(path)), "{path}: {hidden:?}");
        }
    }

    // A-RED-2 — a link beside the work directory is hidden where it leads,
    // never skipped; one leading to what is kept or to a system tree stays.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_link_beside_the_work_dir_is_hidden_where_it_leads() {
        let (temp, _work, repo) = fixture();
        let outside = temp.path().canonicalize().unwrap().join("outside");
        let work = repo.join(".kronn/worktrees/x");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(outside.join("secrets")).unwrap();
        std::fs::write(outside.join("dotenv"), "S").unwrap();
        std::os::unix::fs::symlink(outside.join("dotenv"), repo.join(".env")).unwrap();
        std::os::unix::fs::symlink(outside.join("secrets"), repo.join("secrets")).unwrap();
        std::os::unix::fs::symlink(&work, repo.join("current")).unwrap();
        std::os::unix::fs::symlink("/usr", repo.join("tools")).unwrap();
        std::os::unix::fs::symlink(outside.join("gone"), repo.join("dangling")).unwrap();
        let hidden = masked_around(&repo, &work, &[]).unwrap();
        for path in [outside.join("dotenv"), outside.join("secrets")] {
            assert!(hidden.contains(&path), "{path:?}: {hidden:?}");
        }
        for path in [work.clone(), PathBuf::from("/usr"), outside.join("gone")] {
            assert!(!hidden.contains(&path), "{path:?}: {hidden:?}");
        }
    }

    // C-RED-1, C-Y5 — a registered project whose name holds pattern characters
    // is hidden like any other, and a found path with a bracket set is a
    // literal entry for Claude, never a pattern.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_registered_project_named_with_pattern_characters_is_still_hidden() {
        let (temp, work, _repo) = fixture();
        let base = temp.path().canonicalize().unwrap();
        let archive = base.join("client (archive)");
        let site = base.join("site");
        let routes = site.join("src/routes/[slug]");
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::create_dir_all(&routes).unwrap();
        std::fs::write(archive.join(".env"), "S").unwrap();
        std::fs::write(routes.join(".env"), "S").unwrap();
        let registered = vec![archive.clone(), site.clone()];
        // `bwrap`: both hidden whole, by their literal paths.
        let hidden = registered_hidden_outside_room(&work, &[], &registered).unwrap();
        assert!(
            hidden.contains(&archive) && hidden.contains(&site),
            "{hidden:?}"
        );
        let policy = ReadOnlyRepos::resolve_room_confined_hiding(
            &AgentType::ClaudeCode,
            &work,
            &[],
            &registered,
        )
        .unwrap();
        let args = policy.args(&AgentType::ClaudeCode, &work).unwrap();
        let at = args.iter().position(|arg| arg == "--settings").unwrap();
        let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
        let deny = settings["sandbox"]["filesystem"]["denyRead"]
            .as_array()
            .unwrap()
            .clone();
        let text = |path: &Path| serde_json::json!(path.display().to_string());
        if cfg!(target_os = "linux") {
            assert!(
                deny.contains(&text(&archive)) && deny.contains(&text(&site)),
                "{deny:?}"
            );
        } else {
            assert!(deny.contains(&text(&archive.join(".env"))), "{deny:?}");
            let literal = serde_json::json!({
                "path": routes.join(".env").display().to_string(),
                "literal": true
            });
            assert!(deny.contains(&literal), "{deny:?}");
            assert!(!deny.contains(&text(&routes.join(".env"))), "{deny:?}");
        }
    }

    // KT-2103 (round 9, YELLOW-A) — a path is typed where it is made. A literal
    // holding a glob character is `{path, literal: true}` whatever its source (a
    // closed project, a secret's real path behind a link), and
    // a directory named `**` adds its literal beside Kronn's glob of the same
    // spelling instead of turning that glob into a literal.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn literal_and_glob_entries_are_typed_at_their_source() {
        let (temp, _work, repo) = fixture();
        let base = temp.path().canonicalize().unwrap();
        let lists = |policy: &ReadOnlyRepos, work: &Path| {
            let args = policy.args(&AgentType::ClaudeCode, work).unwrap();
            let at = args.iter().position(|arg| arg == "--settings").unwrap();
            let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
            let list = |name: &str| {
                settings["sandbox"]["filesystem"][name]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            };
            (list("denyRead"), list("denyWrite"))
        };
        let literal = |path: &Path| serde_json::json!({ "path": path.display().to_string(), "literal": true });
        let text = |path: &Path| serde_json::json!(path.display().to_string());

        // A granted project left out of the launch, named with a bracket set.
        let odd = base.join("odd [1]");
        std::fs::create_dir_all(&odd).unwrap();
        let closed = VerifiedCheckout::closed_at(odd.to_str().unwrap()).unwrap();
        let policy = ReadOnlyRepos::resolve_room(&AgentType::ClaudeCode, &repo, &[closed])
            .unwrap()
            .unwrap();
        let (deny_read, deny_write) = lists(&policy, &repo);
        for list in [&deny_read, &deny_write] {
            assert!(list.contains(&literal(&odd)), "{list:?}");
            assert!(!list.contains(&text(&odd)), "{list:?}");
        }

        // The own repository: a directory named `**` holding `.envrc`, a
        // registered project's secret behind a link. A hooks directory with a
        // bracket set now refuses the launch (KT-2273,
        // `a_claude_room_whose_ref_or_hooks_path_no_rule_spells_is_refused`).
        std::fs::create_dir_all(repo.join("**")).unwrap();
        std::fs::write(repo.join("**/.envrc"), "S").unwrap();
        let (vault, client) = (base.join("vault[1]"), base.join("client"));
        std::fs::create_dir_all(&vault).unwrap();
        std::fs::create_dir_all(&client).unwrap();
        std::fs::write(vault.join(".env"), "S").unwrap();
        std::os::unix::fs::symlink(vault.join(".env"), client.join(".env")).unwrap();
        // A registered project named with a bracket set, hidden whole on Linux.
        let archive = base.join("archive [2]");
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::write(archive.join(".env"), "S").unwrap();
        let policy = ReadOnlyRepos::resolve_room_confined_hiding(
            &AgentType::ClaudeCode,
            &repo,
            &[],
            &[client.clone(), archive.clone()],
        )
        .unwrap();
        let (deny_read, deny_write) = lists(&policy, &repo);
        let envrc = repo.join("**/.envrc");
        assert!(deny_write.contains(&literal(&envrc)), "{deny_write:?}");
        assert!(
            deny_write.contains(&text(&envrc)),
            "the glob stays: {deny_write:?}"
        );
        // Linux hides the registered project whole, by its literal path, a
        // bracket set included; elsewhere its secrets by path.
        if cfg!(target_os = "linux") {
            assert!(deny_read.contains(&text(&client)), "{deny_read:?}");
            assert!(deny_read.contains(&literal(&archive)), "{deny_read:?}");
            assert!(!deny_read.contains(&text(&archive)), "{deny_read:?}");
        } else {
            let real = vault.join(".env");
            assert!(deny_read.contains(&literal(&real)), "{deny_read:?}");
        }
    }

    // A-RED-3 — a closed path at any depth with a link on its way from the
    // root refuses the launch on Linux.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_closed_path_behind_a_link_at_any_depth_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (root, real) = (base.join("root"), base.join("real"));
        std::fs::create_dir_all(real.join("web/.claude")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        assert!(refuse_linked_closed_paths(true, &root, true, &[]).is_ok());
        std::os::unix::fs::symlink(&real, root.join("apps")).unwrap();
        let error = refuse_linked_closed_paths(true, &root, true, &[]).unwrap_err();
        assert!(
            error.contains(&root.join("apps").display().to_string()),
            "{error}"
        );
        assert!(refuse_linked_closed_paths(false, &root, true, &[]).is_ok());
        std::fs::remove_file(root.join("apps")).unwrap();
        // A real `.kiro` holding a linked `settings`.
        std::fs::create_dir_all(root.join(".kiro")).unwrap();
        std::fs::create_dir_all(real.join("settings")).unwrap();
        std::os::unix::fs::symlink(real.join("settings"), root.join(".kiro/settings")).unwrap();
        let error = refuse_linked_closed_paths(true, &root, false, &[]).unwrap_err();
        assert!(error.contains(".kiro/settings"), "{error}");
    }

    #[test]
    fn linux_hides_dependency_trees_and_projects_not_opened_whole() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("node_modules")).unwrap();
        let kind = |name: &str| {
            std::fs::symlink_metadata(root.join(name))
                .unwrap()
                .file_type()
        };
        assert!(hidden_whole(true, "node_modules", kind("node_modules")));
        assert!(!hidden_whole(false, "node_modules", kind("node_modules")));
        let work = root.join("work");
        let opened = root.join("opened");
        let (registered, around) = (root.join("other"), root.clone());
        assert!(masked_whole(true, &registered, &work, &[&opened]));
        assert!(!masked_whole(false, &registered, &work, &[&opened]));
        // A project holding the work directory or an opened one is walked.
        assert!(!masked_whole(true, &around, &work, &[&opened]));
        assert!(!masked_whole(true, &around, &root.join("x"), &[&opened]));
    }

    #[test]
    fn a_linux_launch_places_what_a_later_launch_reads_before_binding_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".claude")).unwrap();
        std::fs::write(root.join(".claude/settings.json"), "{\"kept\":1}").unwrap();
        place_closed_names(&root).unwrap();
        for dir in [
            ".codex",
            ".gemini",
            ".kiro",
            ".vibe",
            ".opencode",
            ".husky",
            ".ai",
        ] {
            assert!(root.join(dir).is_dir(), "{dir}");
        }
        assert_eq!(
            std::fs::read_to_string(root.join(".mcp.json")).unwrap(),
            MCP_JSON_PLACEHOLDER
        );
        // `.envrc` whatever Kronn's own PATH holds: the owner's shell loads it.
        assert!(root.join(".envrc").is_file());
        // What exists is left as it is; lefthook's files only where lefthook runs.
        assert_eq!(
            std::fs::read_to_string(root.join(".claude/settings.json")).unwrap(),
            "{\"kept\":1}"
        );
        assert!(!root.join("lefthook-local.yml").exists());
        std::fs::write(root.join("lefthook.yml"), "pre-commit: {}\n").unwrap();
        let own = "{\"mcpServers\":{\"own\":{\"command\":\"x\"}}}";
        std::fs::write(root.join(".mcp.json"), own).unwrap();
        place_closed_names(&root).unwrap();
        assert!(root.join("lefthook-local.yml").is_file());
        assert_eq!(
            std::fs::read_to_string(root.join(".mcp.json")).unwrap(),
            own
        );
        // What is left open on Linux is what no later launch loads as code.
        let missing = names_not_closable_yet(&root, true);
        for name in [
            ".mcp.json",
            ".gemini/settings.json",
            ".kiro/settings/mcp.json",
            ".envrc",
        ] {
            assert!(!missing.contains(&name.to_string()), "{name}: {missing:?}");
        }
        assert!(missing.contains(&"AGENTS.md".to_string()), "{missing:?}");
        // A placeholder that cannot be placed refuses the launch.
        let blocked = root.join("blocked");
        std::fs::write(&blocked, "a file").unwrap();
        assert!(place_closed_names(&blocked).is_err());
    }

    // R1 — a closed name that is a link, or a hook (lefthook started by a Git
    // hook with no lefthook file yet), on a fresh repository.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_linked_closed_name_is_refused_and_a_hook_starting_lefthook_closes_its_files() {
        let (_temp, _work, repo) = fixture();
        let outside = repo.parent().unwrap().join("shared-claude");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join(".claude")).unwrap();
        let refused = place_closed_names(&repo).unwrap_err();
        assert!(
            refused.contains(".claude") && refused.contains("symbolic link"),
            "{refused}"
        );
        // Nothing was created through the link.
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        std::fs::remove_file(repo.join(".claude")).unwrap();
        // A dangling link at a file name is refused, never written through.
        std::os::unix::fs::symlink(outside.join("planted.json"), repo.join(".mcp.json")).unwrap();
        assert!(place_closed_names(&repo).is_err());
        assert!(!outside.join("planted.json").exists());
        std::fs::remove_file(repo.join(".mcp.json")).unwrap();
        // Instruction files may stay links: they are left to the prompt anyway.
        std::fs::write(repo.join("AGENTS.md"), "x").unwrap();
        std::os::unix::fs::symlink(repo.join("AGENTS.md"), repo.join("CLAUDE.md")).unwrap();
        std::fs::write(
            repo.join(".git/hooks/pre-commit"),
            "#!/bin/sh\nlefthook run pre-commit\n",
        )
        .unwrap();
        place_closed_names(&repo).unwrap();
        for name in LEFTHOOK_FILES {
            assert!(repo.join(name).is_file(), "{name}");
        }
    }

    fn untracked(repo: &Path) -> String {
        let output = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(repo)
            .args(["status", "--porcelain", "--untracked-files=all"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    // A placeholder Kronn creates is kept out of `git status` through the local
    // `info/exclude`, until the user writes their own content there; a line the
    // user wrote is never added twice nor touched.
    #[test]
    fn a_placeholder_is_excluded_from_git_until_the_user_owns_the_file() {
        let (_temp, _work, repo) = fixture();
        let exclude = repo.join(".git/info/exclude");
        let theirs = std::fs::read_to_string(&exclude).unwrap_or_default() + "*.log\n/.envrc\n";
        std::fs::write(&exclude, &theirs).unwrap();
        place_closed_names(&repo).unwrap();
        let text = std::fs::read_to_string(&exclude).unwrap();
        assert!(text.starts_with(&theirs), "{text}");
        for line in [
            EXCLUDE_BEGIN,
            "/.mcp.json",
            "/opencode.json",
            "/opencode.jsonc",
            EXCLUDE_END,
        ] {
            assert!(text.lines().any(|kept| kept == line), "{line}: {text}");
        }
        assert_eq!(text.matches("/.envrc").count(), 1, "{text}");
        assert_eq!(untracked(&repo), "", "the placeholders show in git status");
        // A second launch changes nothing.
        place_closed_names(&repo).unwrap();
        assert_eq!(std::fs::read_to_string(&exclude).unwrap(), text);
        // The user's own `.mcp.json` is theirs again at the next launch.
        std::fs::write(repo.join(".mcp.json"), "{\"mcpServers\":{\"db\":{}}}").unwrap();
        place_closed_names(&repo).unwrap();
        let text = std::fs::read_to_string(&exclude).unwrap();
        assert!(!text.contains("/.mcp.json"), "{text}");
        assert!(
            text.contains("/opencode.json") && text.starts_with(&theirs),
            "{text}"
        );
        assert_eq!(untracked(&repo).trim(), "?? .mcp.json");
    }

    // The exclude file is replaced, never written through a link; one that
    // cannot be written leaves the launch going.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn the_git_exclude_is_never_written_through_a_link() {
        let (temp, _work, repo) = fixture();
        let outside = temp.path().join("outside-exclude");
        std::fs::write(&outside, "kept\n").unwrap();
        let exclude = repo.join(".git/info/exclude");
        std::fs::remove_file(&exclude).unwrap();
        std::os::unix::fs::symlink(&outside, &exclude).unwrap();
        place_closed_names(&repo).unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "kept\n");
        assert!(std::fs::symlink_metadata(&exclude)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    fn exclude_lines(repo: &Path) -> Vec<String> {
        std::fs::read_to_string(repo.join(".git/info/exclude"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    // A BEGIN marker with no END after it is a user line: the lines after it
    // are kept byte for byte and a complete block is appended.
    #[test]
    fn an_orphan_kronn_marker_never_takes_the_user_lines_after_it() {
        let current = format!("*.log\n{EXCLUDE_BEGIN}\nsecret.txt\n/build\n");
        let next = excluded(&current, &[".mcp.json"], |_| true);
        assert_eq!(
            next,
            format!("{current}{EXCLUDE_BEGIN}\n/.mcp.json\n{EXCLUDE_END}\n")
        );
        // The next pass reads only the complete block.
        assert_eq!(excluded(&next, &[], |_| true), next);
        assert_eq!(excluded(&next, &[], |_| false), current);
        // An END with no BEGIN before it is a user line too.
        let ended = format!("{EXCLUDE_END}\nkept\n");
        assert_eq!(excluded(&ended, &[], |_| true), ended);
    }

    // Git's last match wins: Kronn never adds, nor keeps, a line for a name
    // the user negates.
    #[test]
    fn a_user_negation_of_a_placeholder_is_never_overridden() {
        let next = excluded("!/.mcp.json\n", &[".mcp.json", "opencode.json"], |_| true);
        assert_eq!(
            next,
            format!("!/.mcp.json\n{EXCLUDE_BEGIN}\n/opencode.json\n{EXCLUDE_END}\n")
        );
        let later =
            format!("{EXCLUDE_BEGIN}\n/.mcp.json\n/opencode.json\n{EXCLUDE_END}\n!.mcp.json\n");
        assert_eq!(
            excluded(&later, &[".mcp.json"], |_| true),
            format!("{EXCLUDE_BEGIN}\n/opencode.json\n{EXCLUDE_END}\n!.mcp.json\n")
        );
    }

    // `info/exclude` is shared by every checkout of a repository: a line is
    // kept only while no checkout holds a user file of that name.
    #[test]
    fn the_shared_exclude_is_decided_over_every_checkout_of_the_repository() {
        let (temp, _work, repo) = fixture();
        git_in(
            &repo,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--allow-empty",
                "-m",
                "x",
            ],
        );
        let linked = temp.path().join("linked");
        git_in(
            &repo,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        let linked = linked.canonicalize().unwrap();
        let kronn_line = || exclude_lines(&repo).iter().any(|line| line == "/.mcp.json");
        // The user's `.mcp.json` in the main checkout stays visible.
        std::fs::write(repo.join(".mcp.json"), "{\"mcpServers\":{\"db\":{}}}").unwrap();
        place_closed_names(&linked).unwrap();
        assert!(!kronn_line(), "{:?}", exclude_lines(&repo));
        let status = untracked(&repo);
        assert!(status.contains("?? .mcp.json"), "{status}");
        // Absent there, the linked placeholder is excluded...
        std::fs::remove_file(repo.join(".mcp.json")).unwrap();
        place_closed_names(&linked).unwrap();
        assert!(kronn_line(), "{:?}", exclude_lines(&repo));
        let status = untracked(&linked);
        assert!(!status.contains(".mcp.json"), "{status}");
        // ...until any checkout holds a user file of that name.
        std::fs::write(repo.join(".mcp.json"), "{}").unwrap();
        place_closed_names(&linked).unwrap();
        assert!(!kronn_line(), "{:?}", exclude_lines(&repo));
        let status = untracked(&repo);
        assert!(status.contains("?? .mcp.json"), "{status}");
    }

    // A name gone from every checkout is no longer Kronn's: the user who later
    // writes their own file sees it (as a launch elsewhere decides).
    #[test]
    fn a_placeholder_gone_from_every_checkout_is_no_longer_excluded() {
        let (_temp, _work, repo) = fixture();
        place_closed_names(&repo).unwrap();
        assert!(exclude_lines(&repo).iter().any(|line| line == "/.mcp.json"));
        std::fs::remove_file(repo.join(".mcp.json")).unwrap();
        exclude_placeholders(&repo).unwrap();
        let lines = exclude_lines(&repo);
        assert!(!lines.iter().any(|line| line == "/.mcp.json"), "{lines:?}");
        assert!(
            lines.iter().any(|line| line == "/opencode.json"),
            "{lines:?}"
        );
        std::fs::write(repo.join(".mcp.json"), "{\"mcpServers\":{}}").unwrap();
        assert_eq!(untracked(&repo).trim(), "?? .mcp.json");
    }

    // Only Kronn's placeholder names are read, as a plain file of the
    // placeholder's length; any other block line is dropped.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn only_kronn_placeholder_names_are_read_or_kept_in_the_block() {
        let (_temp, _work, repo) = fixture();
        place_closed_names(&repo).unwrap();
        let exclude = repo.join(".git/info/exclude");
        // Empty, like the empty placeholders: only its name tells it apart.
        std::fs::write(repo.join("build"), "").unwrap();
        let text = std::fs::read_to_string(&exclude).unwrap().replace(
            &format!("{EXCLUDE_BEGIN}\n"),
            &format!("{EXCLUDE_BEGIN}\n/build\n"),
        );
        std::fs::write(&exclude, &text).unwrap();
        assert_eq!(held(&repo, "build"), Held::User);
        exclude_placeholders(&repo).unwrap();
        let lines = exclude_lines(&repo);
        assert!(!lines.iter().any(|line| line == "/build"), "{lines:?}");
        assert!(lines.iter().any(|line| line == "/.mcp.json"), "{lines:?}");
        // A longer file, or a link of the placeholder's length to its content.
        let big = format!("{MCP_JSON_PLACEHOLDER}{}", " ".repeat(1 << 20));
        std::fs::write(repo.join(".mcp.json"), big).unwrap();
        assert_eq!(held(&repo, ".mcp.json"), Held::User);
        assert_eq!(held(&repo, "opencode.json"), Held::Placeholder);
        std::fs::remove_file(repo.join("opencode.json")).unwrap();
        std::fs::write(repo.join("pla"), "{}\n").unwrap();
        std::os::unix::fs::symlink("pla", repo.join("opencode.json")).unwrap();
        assert_eq!(held(&repo, "opencode.json"), Held::User);
    }

    // A placeholder already there (an earlier or concurrent launch placed it
    // before the exclude was written) is excluded too.
    #[test]
    fn a_placeholder_this_launch_did_not_create_is_excluded_too() {
        let (_temp, _work, repo) = fixture();
        std::fs::write(repo.join(".mcp.json"), MCP_JSON_PLACEHOLDER).unwrap();
        place_closed_names(&repo).unwrap();
        let lines = exclude_lines(&repo);
        assert!(lines.iter().any(|line| line == "/.mcp.json"), "{lines:?}");
        assert_eq!(untracked(&repo), "");
    }

    // Each write stages under its own name: another launch's staged file is
    // never touched, none of ours is left, and a placed file replaces nothing.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn placement_and_exclude_stage_under_their_own_names_and_replace_nothing() {
        let (_temp, _work, repo) = fixture();
        let info = repo.join(".git/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("exclude.kronn-new"), "theirs\n").unwrap();
        std::fs::write(repo.join("opencode.json"), "{\"own\":1}").unwrap();
        place_closed_names(&repo).unwrap();
        assert_eq!(
            std::fs::read_to_string(info.join("exclude.kronn-new")).unwrap(),
            "theirs\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("opencode.json")).unwrap(),
            "{\"own\":1}"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join(".mcp.json")).unwrap(),
            MCP_JSON_PLACEHOLDER
        );
        let lines = exclude_lines(&repo);
        assert!(lines.iter().any(|line| line == "/.mcp.json"), "{lines:?}");
        let leftovers = |dir: &Path| -> Vec<String> {
            std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.contains(".kronn-") && name != "exclude.kronn-new")
                .collect()
        };
        assert_eq!(leftovers(&repo), Vec::<String>::new());
        assert_eq!(leftovers(&info), Vec::<String>::new());
        let refused = place_file(&repo.join("opencode.json"), "{}\n").unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::AlreadyExists);
        std::os::unix::fs::symlink(repo.join("nowhere"), repo.join("dangling")).unwrap();
        let refused = place_file(&repo.join("dangling"), "x").unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!repo.join("nowhere").exists());
        assert_eq!(leftovers(&repo), Vec::<String>::new());
    }

    #[test]
    fn a_closed_path_no_rule_can_spell_does_not_refuse_an_audit_step() {
        let dir = PathBuf::from("/w/docs");
        let docs = |closed: &[&str]| crate::core::audit_docs::AuditDocsRoots {
            dir: dir.clone(),
            closed: closed.iter().map(|name| dir.join(name)).collect(),
        };
        let given = docs(&["app/[slug]/CLAUDE.md", "keys/client (1).pem", ".kronn.json"]);
        let settings = claude_audit_docs_settings(None, &given).unwrap();
        assert!(settings.contains("docs/**/CLAUDE.md)"), "{settings}");
        assert!(settings.contains("docs/**/*.pem)"), "{settings}");
        assert!(settings.contains("docs/.kronn.json)"), "{settings}");
        // One that no pattern closes still refuses it.
        assert!(claude_audit_docs_settings(None, &docs(&["[other]"])).is_err());
    }

    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_confined_room_with_no_opened_project_edits_its_own_repository() {
        let (_temp, work, _repo) = fixture();
        let policy =
            ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &work, &[]).unwrap();
        let args = policy.args(&AgentType::ClaudeCode, &work).unwrap();
        let at = args
            .iter()
            .position(|arg| arg == "--permission-mode")
            .unwrap();
        assert_eq!(args[at + 1], "acceptEdits");
        let at = args.iter().position(|arg| arg == "--settings").unwrap();
        let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
        let filesystem = &settings["sandbox"]["filesystem"];
        assert_eq!(
            filesystem["allowWrite"],
            serde_json::json!([work.display().to_string()])
        );
        assert_eq!(settings["sandbox"]["failIfUnavailable"], true);
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--setting-sources", ""]));
        // Kronn's data directory is denied to the shell by the vault fold of `apply`.
        let mut launch = vec!["--print".to_string(), "prompt".to_string()];
        policy
            .apply(&AgentType::ClaudeCode, &work, &mut launch)
            .unwrap();
        let at = launch.iter().position(|arg| arg == "--settings").unwrap();
        let document = &launch[at + 1];
        let data = crate::core::data_dir::config_dir().unwrap();
        assert!(document.contains(&data.display().to_string()), "{document}");
        assert!(!launch
            .iter()
            .any(|arg| arg == "--dangerously-skip-permissions"));
    }

    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_confined_room_refuses_a_work_dir_that_is_shared_or_holds_kronn_data() {
        for dir in [
            std::env::temp_dir(),
            crate::core::data_dir::config_dir().unwrap(),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            assert!(
                ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &dir, &[]).is_err(),
                "{}",
                dir.display()
            );
        }
        assert!(
            ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, Path::new("/"), &[])
                .is_err()
        );
    }
    // KT-2103 — the own repository is writable for source and Git objects, and
    // closed to what runs later and to its secrets.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn the_own_repository_keeps_hooks_git_config_agent_files_and_secrets_closed() {
        let (_temp, work, _repo) = fixture();
        git_in(&work, &["init"]);
        std::fs::write(work.join(".env"), "TOKEN=1").unwrap();
        let policy =
            ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &work, &[]).unwrap();
        let mut launch = vec!["--print".to_string(), "prompt".to_string()];
        policy
            .apply(&AgentType::ClaudeCode, &work, &mut launch)
            .unwrap();
        let at = launch.iter().position(|arg| arg == "--settings").unwrap();
        let settings: serde_json::Value = serde_json::from_str(&launch[at + 1]).unwrap();
        let strings = |value: &serde_json::Value| -> Vec<String> {
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item.as_str().unwrap().to_string())
                .collect()
        };
        let deny = strings(&settings["permissions"]["deny"]);
        let deny_write = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
        let deny_read = strings(&settings["sandbox"]["filesystem"]["denyRead"]);
        let root = work.display().to_string();
        for name in [
            ".git/hooks",
            ".git/config",
            ".git/info",
            ".husky",
            ".githooks",
            ".claude",
            ".mcp.json",
            ".envrc",
            ".vscode",
        ] {
            for tool in ["Edit", "Write"] {
                let denied = format!("{tool}(/{root}/{name}");
                assert!(
                    deny.iter().any(|rule| rule.starts_with(&denied)),
                    "{tool} {name}"
                );
            }
            assert!(
                deny_write.contains(&format!("{root}/{name}")),
                "denyWrite {name}: {deny_write:?}"
            );
        }
        // The seeded `.env` is closed to reading and writing, by name and as found.
        assert!(deny.contains(&format!("Read(/{root}/.env*)")));
        assert!(deny_read.contains(&format!("{root}/.env")), "{deny_read:?}");
        assert!(
            deny_write.contains(&format!("{root}/.env")),
            "{deny_write:?}"
        );
        // Source and Git objects stay writable: nothing denies them. HEAD names the
        // next launch's branch (closed); on Linux the own `.git` is sealed whole.
        let open_paths: &[&str] = if cfg!(target_os = "linux") {
            &["src"]
        } else {
            &["src", ".git/objects", ".git/refs/heads", ".git/index"]
        };
        for open in open_paths {
            // `.git/objects/info` is closed: only the path itself or all below it counts.
            let covered = |rule: &str| {
                [format!("/{root}/{open})"), format!("/{root}/{open}/**)")]
                    .iter()
                    .any(|end| rule.ends_with(end.as_str()))
                    || rule == format!("{root}/{open}")
                    || rule == format!("{root}/{open}/**")
            };
            assert!(!deny.iter().any(|r| covered(r)), "{open}");
            assert!(!deny_write.iter().any(|r| covered(r)), "{open}");
        }
        assert!(!deny
            .iter()
            .any(|rule| rule == &format!("Edit(/{root}/.git/**)")));
        assert_eq!(
            deny_write.contains(&format!("{root}/.git")),
            cfg!(target_os = "linux")
        );
        assert_eq!(
            strings(&settings["sandbox"]["filesystem"]["allowWrite"]),
            vec![root]
        );
    }

    // KT-2103 — a linked worktree's `.git` is a file: closed for Claude as for
    // Codex, and exactly what a commit on its own branch writes is opened, the
    // same paths on both engines.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_linked_worktree_opens_one_branch_for_both_engines_and_closes_its_pointer() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (main, work) = (base.join("main"), base.join("work"));
        std::fs::create_dir(&main).unwrap();
        git_in(&main, &["init", "-b", "main"]);
        git_in(
            &main,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--allow-empty",
                "-m",
                "x",
            ],
        );
        git_in(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                "kronn/task/x",
                work.to_str().unwrap(),
            ],
        );
        let common = main.join(".git");
        let gitdir = common.join("worktrees/work");
        let settings_of = |policy: &ReadOnlyRepos| -> serde_json::Value {
            let args = policy.args(&AgentType::ClaudeCode, &work).unwrap();
            let at = args.iter().position(|arg| arg == "--settings").unwrap();
            serde_json::from_str(&args[at + 1]).unwrap()
        };
        let list = |value: &serde_json::Value| -> Vec<String> {
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item.as_str().unwrap().to_string())
                .collect()
        };
        let policy =
            ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &work, &[]).unwrap();
        let settings = settings_of(&policy);
        let allow = list(&settings["sandbox"]["filesystem"]["allowWrite"]);
        let deny_write = list(&settings["sandbox"]["filesystem"]["denyWrite"]);
        let deny = list(&settings["permissions"]["deny"]);
        let path = |p: PathBuf| settings_path(&p).unwrap();
        let opened = [
            common.join("objects"),
            gitdir.clone(),
            common.join("refs/heads/kronn/task/x"),
            common.join("refs/heads/kronn/task/x.lock"),
            common.join("logs/refs/heads/kronn/task/x"),
            common.join("logs/refs/heads/kronn/task/x.lock"),
        ];
        // `bwrap` binds only what exists: on Linux Claude keeps the linked
        // worktree's Git directory read-only, so none of these is opened there.
        let linux = cfg!(target_os = "linux");
        for open in &opened {
            assert_eq!(
                allow.contains(&path(open.clone())),
                !linux,
                "{open:?}: {allow:?}"
            );
        }
        for dir in ["refs/heads", "refs/heads/kronn/task", "refs", "logs"] {
            assert!(!allow.contains(&path(common.join(dir))), "{dir}");
        }
        for closed in [
            work.join(".git"),
            gitdir.join("commondir"),
            gitdir.join("gitdir"),
            gitdir.join("config.worktree"),
            gitdir.join("HEAD"),
            common.join("objects/info"),
        ] {
            assert!(deny_write.contains(&path(closed.clone())), "{closed:?}");
            assert!(
                deny.contains(&format!("Edit(/{})", closed.display())),
                "{closed:?}"
            );
        }
        // Codex gets the very same writable and closed Git paths.
        let launch = codex_room_launch(&work, &[]).unwrap();
        for open in &opened {
            assert!(launch.roots.extra_writable.contains(open), "{open:?}");
        }
        for closed in [
            work.join(".git"),
            gitdir.join("commondir"),
            gitdir.join("HEAD"),
        ] {
            assert!(
                launch.roots.extra_read_only_inside.contains(&closed),
                "{closed:?}"
            );
        }
        // A detached HEAD opens no branch ref.
        git_in(&work, &["checkout", "--detach"]);
        let detached =
            ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &work, &[]).unwrap();
        let settings = settings_of(&detached);
        let path = |p: PathBuf| settings_path(&p).unwrap();
        let allow = list(&settings["sandbox"]["filesystem"]["allowWrite"]);
        assert_eq!(allow.contains(&path(common.join("objects"))), !linux);
        assert!(!allow.iter().any(|p| p.contains("/refs/")), "{allow:?}");
        // Argon A RED-3 — HEAD stays closed detached too: rewritten, it would
        // name the branch the next launch opens.
        let deny_write = list(&settings["sandbox"]["filesystem"]["denyWrite"]);
        assert!(
            deny_write.contains(&path(gitdir.join("HEAD"))),
            "{deny_write:?}"
        );
    }

    /// B1 — a main checkout on `main` with a branch `other` and the planted
    /// paths that redirect or replay Git.
    #[cfg(unix)]
    fn main_checkout_with_planted_git_state() -> (tempfile::TempDir, PathBuf) {
        let (temp, work, _repo) = fixture();
        git_in(&work, &["init", "-b", "main"]);
        git_in(
            &work,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--allow-empty",
                "-m",
                "x",
            ],
        );
        git_in(&work, &["branch", "other"]);
        git_in(&work, &["branch", "feature/y"]);
        (temp, work)
    }

    #[cfg(unix)]
    const B1_CLOSED: [&str; 8] = [
        ".git/commondir",
        ".git/worktrees/x/commondir",
        ".git/rebase-merge/git-rebase-todo",
        ".git/rebase-apply",
        ".git/sequencer/todo",
        ".git/packed-refs",
        ".git/refs/heads/other",
        ".git/refs/heads/feature/y",
    ];

    // B1 — Claude's sandbox cannot reopen below a deny: every Git path outside
    // a commit on the current branch is closed by name, existing or not.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn claude_closes_every_own_git_path_but_a_commit_on_the_current_branch() {
        let (_temp, work) = main_checkout_with_planted_git_state();
        let policy =
            ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &work, &[]).unwrap();
        let args = policy.args(&AgentType::ClaudeCode, &work).unwrap();
        let at = args.iter().position(|arg| arg == "--settings").unwrap();
        let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
        let deny_write: Vec<String> = settings["sandbox"]["filesystem"]["denyWrite"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap().to_string())
            .collect();
        let covered = |path: &Path| {
            deny_write
                .iter()
                .any(|denied| path.starts_with(denied) && !denied.contains('*'))
        };
        for closed in B1_CLOSED {
            assert!(covered(&work.join(closed)), "{closed}: {deny_write:?}");
        }
        // KT-2103 — HEAD names the next launch's branch: a commit only takes its lock.
        assert!(covered(&work.join(".git/HEAD")), "{deny_write:?}");
        // On Linux `bwrap` cannot close a name before it exists: `.git` is closed whole.
        for open in [
            ".git/objects/ab/cdef",
            ".git/index",
            ".git/index.lock",
            ".git/HEAD.lock",
            ".git/refs/heads/main",
            ".git/refs/heads/main.lock",
            ".git/logs/HEAD",
            ".git/logs/refs/heads/main",
        ] {
            assert_eq!(
                covered(&work.join(open)),
                cfg!(target_os = "linux"),
                "{open}"
            );
        }
        // A nested repository's `.git`, a submodule pointer included, is closed
        // whole, one directory down included (KT-2103).
        let deny: Vec<String> = settings["permissions"]["deny"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap().to_string())
            .collect();
        for nested in ["*/.git", "*/**/.git"] {
            assert!(deny_write.contains(&format!("{}/{nested}", work.display())));
            for tool in ["Edit", "Write"] {
                for rule in [
                    format!("{tool}(/{}/{nested})", work.display()),
                    format!("{tool}(/{}/{nested}/**)", work.display()),
                ] {
                    assert!(deny.contains(&rule), "{rule}: {deny:?}");
                }
            }
        }
    }

    // B1 — the broker and the HTTP tools apply the allow-list itself.
    #[cfg(unix)] // shares the room tests' fixture: the room policy refuses Windows in check_platform
    #[test]
    fn write_is_closed_opens_only_a_commit_on_the_launch_branch_in_the_own_git_dir() {
        let (_temp, work) = main_checkout_with_planted_git_state();
        let closed = |relative: &str, branch: Option<&str>| {
            write_is_closed(
                &work,
                &work.join(relative),
                Path::new(relative),
                true,
                &[],
                branch,
                false,
            )
        };
        for path in B1_CLOSED.iter().chain(&[
            ".git/objects/info/alternates",
            ".git/config.worktree",
            ".git/refs/tags/v1",
            ".git/refs/heads/fresh",
            ".git/FETCH_HEAD",
            ".git",
            // KT-2103 — HEAD names the branch the next launch opens.
            ".git/HEAD",
        ]) {
            assert!(closed(path, Some("main")), "{path}");
        }
        for path in [
            ".git/objects/ab/cdef",
            ".git/index",
            ".git/index.lock",
            ".git/HEAD.lock",
            ".git/ORIG_HEAD",
            ".git/COMMIT_EDITMSG",
            ".git/refs/heads/main",
            ".git/refs/heads/main.lock",
            ".git/logs/HEAD",
            ".git/logs/refs/heads/main",
        ] {
            assert!(!closed(path, Some("main")), "{path}");
        }
        // The branch is the launch's: a HEAD rewritten later opens no other ref,
        // and a detached HEAD opens none.
        assert!(closed(".git/refs/heads/main", None));
        assert!(closed(".git/refs/heads/other", Some("main")));
        assert_eq!(current_branch(&work).as_deref(), Some("main"));
        let root = BrokerRoot::new(work.clone(), true, true);
        assert_eq!(root.branch.as_deref(), Some("main"));
        assert_eq!(
            native_room_roots(&work, &[]).unwrap()[0].branch.as_deref(),
            Some("main")
        );
    }

    #[test]
    fn a_branch_name_that_climbs_hides_or_locks_opens_no_ref() {
        for bad in [
            "", "../x", "a/../b", ".hidden", "a/.b", "x.lock", "a/x.lock", "a//b", "a b",
        ] {
            assert!(!plain_branch_name(bad), "{bad}");
        }
        for good in ["main", "kronn/task/x", "feat-1_2"] {
            assert!(plain_branch_name(good), "{good}");
        }
    }

    #[cfg(unix)] // a link made with std::os::unix::fs::symlink
    #[test]
    fn a_work_dir_that_is_a_link_into_kronn_data_is_refused() {
        let data = crate::core::data_dir::config_dir().unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("work");
        std::os::unix::fs::symlink(&data, &link).unwrap();
        assert!(ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &link, &[]).is_err());
        let inside = data.join("sub");
        std::fs::create_dir_all(&inside).unwrap();
        let link = temp.path().join("deep");
        std::os::unix::fs::symlink(&inside, &link).unwrap();
        assert!(ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &link, &[]).is_err());
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let output = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    fn codex_checkout(work: &Path, repo: &Path, writable: bool) -> VerifiedCheckout {
        let checkout =
            VerifiedCheckout::verify(&AgentType::Codex, work, &repo.display().to_string()).unwrap();
        if writable {
            checkout.writable().unwrap()
        } else {
            checkout
        }
    }

    // KT-2103 — a Codex room profile writes the room's own repository and the
    // projects opened for editing, and closes what runs later and the secrets.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_profile_closes_what_runs_later_and_the_secrets_in_every_writable_root() {
        let (temp, work, code) = fixture();
        git_in(&work, &["init"]);
        let read = temp.path().join("read-only");
        std::fs::create_dir(&read).unwrap();
        git_in(&read, &["init"]);
        let read = read.canonicalize().unwrap();
        for root in [&work, &code] {
            std::fs::write(root.join(".env"), "TOKEN=1").unwrap();
            std::fs::create_dir_all(root.join("apps/api/.claude")).unwrap();
            std::fs::write(root.join("apps/api/.env.production"), "X=1").unwrap();
        }
        std::fs::write(read.join(".env"), "TOKEN=2").unwrap();
        // A nested repository and a submodule pointer file.
        std::fs::create_dir_all(work.join("vendor/lib")).unwrap();
        git_in(&work.join("vendor/lib"), &["init"]);
        std::fs::create_dir_all(work.join("vendor/sub")).unwrap();
        std::fs::write(
            work.join("vendor/sub/.git"),
            "gitdir: ../../.git/modules/sub",
        )
        .unwrap();
        let launch = codex_room_launch(
            &work,
            &[
                codex_checkout(&work, &code, true),
                codex_checkout(&work, &read, false),
            ],
        )
        .unwrap();
        assert_eq!(
            launch.mode,
            crate::core::vault_guard::CodexMode::WorkspaceWrite
        );
        let roots = &launch.roots;
        // Writable: the opened `code` project, never the read-only one.
        assert_eq!(roots.extra_writable, vec![code.clone()]);
        let closed = |path: PathBuf| roots.extra_read_only_inside.contains(&path);
        for name in [
            ".git/hooks",
            ".git/config",
            ".git/info",
            ".git/modules",
            ".husky",
            ".githooks",
            ".envrc",
            ".vscode",
            ".claude",
            ".mcp.json",
            "AGENTS.md",
            "lefthook.yml",
            "apps/api/.claude",
        ] {
            assert!(closed(work.join(name)), "own {name}");
        }
        // Argon A RED-3 — a nested `.git` is closed whole.
        for nested in ["vendor/lib/.git", "vendor/sub/.git"] {
            assert!(closed(work.join(nested)), "{nested}");
        }
        // The own repository commits: `.git` as a whole, its objects and refs stay open.
        for open in [".git", ".git/objects", ".git/refs", ".git/index", "src"] {
            assert!(!closed(work.join(open)), "own {open} stays writable");
        }
        // HEAD names the branch the next launch opens: a commit only takes its lock.
        assert!(closed(work.join(".git/HEAD")));
        // An opened project closes `.git` whole, and the same names.
        for name in [".git", ".husky", ".envrc", ".claude", "apps/api/.claude"] {
            assert!(closed(code.join(name)), "code {name}");
        }
        assert!(!closed(read.join(".git")) && !closed(read.clone()));
        // Secrets are hidden in the writable roots, wherever they sit.
        for hidden in [
            work.join(".env"),
            work.join("apps/api/.env.production"),
            code.join(".env"),
            code.join("apps/api/.env.production"),
        ] {
            assert!(roots.extra_hidden.contains(&hidden), "{hidden:?}");
        }
        // A project opened to read hides its secrets too: Codex reads the whole disk.
        assert!(roots.extra_hidden.contains(&read.join(".env")));
    }

    // KT-2103 — a linked worktree keeps its Git pointer closed: rewriting it would
    // send the next `git` run to a directory the agent made.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_in_a_linked_worktree_closes_its_git_file_and_not_the_common_dir() {
        let (temp, _work, main) = fixture();
        git_in(
            &main,
            &[
                "-c",
                "user.email=a@b",
                "-c",
                "user.name=a",
                "commit",
                "--allow-empty",
                "-m",
                "x",
            ],
        );
        let linked = temp.path().join("linked");
        git_in(&main, &["worktree", "add", linked.to_str().unwrap()]);
        let linked = linked.canonicalize().unwrap();
        let launch = codex_room_launch(&linked, &[]).unwrap();
        let roots = &launch.roots;
        assert!(roots.extra_read_only_inside.contains(&linked.join(".git")));
        // Only what a commit on its own branch writes is opened in the common
        // Git directory, never its config, hooks, packed refs or another ref.
        let common = main.join(".git");
        for path in &roots.extra_writable {
            let inside = path.strip_prefix(&common).unwrap().display().to_string();
            assert!(
                inside == "objects"
                    || inside == "worktrees/linked"
                    || inside.starts_with("refs/heads/linked")
                    || inside.starts_with("logs/refs/heads/linked"),
                "{inside}"
            );
        }
        assert!(!roots.extra_writable.is_empty());
    }

    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_follows_the_hooks_path_of_each_writable_root() {
        let (_temp, work, code) = fixture();
        git_in(&work, &["init"]);
        git_in(&work, &["config", "core.hooksPath", "tools/hooks"]);
        std::fs::create_dir_all(work.join("tools/hooks")).unwrap();
        git_in(&code, &["config", "core.hooksPath", "ci/hooks"]);
        std::fs::create_dir_all(code.join("ci/hooks")).unwrap();
        let launch = codex_room_launch(&work, &[codex_checkout(&work, &code, true)]).unwrap();
        let closed = &launch.roots.extra_read_only_inside;
        assert!(closed.contains(&work.join("tools/hooks")), "{closed:?}");
        assert!(closed.contains(&code.join("ci/hooks")), "{closed:?}");
        // A hooks path that is the repository itself closes the whole own repository.
        git_in(&work, &["config", "core.hooksPath", "."]);
        let launch = codex_room_launch(&work, &[]).unwrap();
        assert!(launch.roots.extra_read_only_inside.contains(&work));
    }

    #[cfg(unix)] // links made with std::os::unix::fs::symlink
    #[test]
    fn a_codex_room_never_opens_kronn_data_a_shared_directory_or_too_many_paths() {
        let data = crate::core::data_dir::config_dir().unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("work");
        std::os::unix::fs::symlink(&data, &link).unwrap();
        assert!(codex_room_launch(&link, &[]).is_err());
        assert!(codex_room_launch(&std::env::temp_dir(), &[]).is_err());
        // More secrets than the profile carries is a refusal, not a partial protection.
        let work = temp.path().join("big");
        std::fs::create_dir(&work).unwrap();
        for at in 0..=CODEX_ROOM_PATHS_MAX {
            std::fs::write(work.join(format!("key{at}.pem")), "k").unwrap();
        }
        let refusal = codex_room_launch(&work, &[]).err().unwrap();
        assert!(
            refusal.contains("Codex") && refusal.contains("big"),
            "{refusal}"
        );
    }

    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_names_the_grants_to_reduce_in_the_saved_language() {
        let (temp, work, code) = fixture();
        let read = temp.path().join("docs");
        std::fs::create_dir(&read).unwrap();
        git_in(&read, &["init"]);
        let read = read.canonicalize().unwrap();
        for at in 0..=CODEX_ROOM_PATHS_MAX {
            std::fs::write(code.join(format!("key{at}.pem")), "k").unwrap();
        }
        let grants = [
            codex_checkout(&work, &code, true),
            codex_checkout(&work, &read, false),
        ];
        for (language, action) in [
            ("fr", "en Lecture"),
            ("en", "in Read"),
            ("es", "en Lectura"),
            ("zh", "读取"),
        ] {
            let _language = crate::core::saved_language::test_ui_language::set(language);
            let refusal = codex_room_launch(&work, &grants).err().unwrap();
            assert!(
                refusal.contains("Codex") && refusal.contains(action),
                "{refusal}"
            );
            assert!(
                refusal.contains("API équipe") && refusal.contains("docs"),
                "{refusal}"
            );
            assert!(
                !refusal.contains("Claude") && !refusal.contains('/'),
                "{refusal}"
            );
        }
    }

    // KT-2103 (round 9) — where `bwrap` closes a link's target and not its name,
    // a Codex room refuses a closed path behind a link, in its own repository and
    // in a project opened for editing.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_codex_room_refuses_a_closed_path_behind_a_link_in_each_writable_root() {
        let (temp, work, code) = fixture();
        git_in(&work, &["init"]);
        let real = temp.path().canonicalize().unwrap().join("real");
        std::fs::create_dir_all(real.join("web/.claude")).unwrap();
        std::os::unix::fs::symlink(&real, work.join("apps")).unwrap();
        let error = codex_room_launch_on(true, &work, &[], &[]).unwrap_err();
        assert!(
            error.contains(&work.join("apps").display().to_string()),
            "{error}"
        );
        // Where a name pattern holds, the link is no refusal.
        assert!(codex_room_launch_on(false, &work, &[], &[]).is_ok());
        std::fs::remove_file(work.join("apps")).unwrap();
        assert!(codex_room_launch_on(true, &work, &[], &[]).is_ok());
        std::os::unix::fs::symlink(&real, code.join("apps")).unwrap();
        let opened = [codex_checkout(&work, &code, true)];
        let error = codex_room_launch_on(true, &work, &opened, &[]).unwrap_err();
        assert!(
            error.contains(&code.join("apps").display().to_string()),
            "{error}"
        );
    }

    // KT-2103 (round 9, YELLOW-B) — a link stays open only to a read-only
    // toolchain, a kernel interface, a system directory itself or a directory
    // holding one; deeper under `/run`, `/opt`, `/var`, `/etc` or `/Library` it
    // is hidden where it leads.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_link_into_a_system_directory_is_hidden_unless_it_is_a_toolchain() {
        for kept in [
            "/usr",
            "/usr/lib",
            "/usr/local/bin",
            "/nix/store/abc-gcc",
            "/bin/sh",
            "/System/Library",
            "/dev/null",
            "/etc",
            "/opt",
            "/var",
            "/run",
            "/Library",
            "/private/etc",
            "/",
        ] {
            assert!(system_tree(Path::new(kept)), "{kept}");
        }
        for hidden in [
            "/run/secrets/app_env",
            "/opt/app/prod",
            "/etc/app/secret",
            "/private/etc/app",
            "/var/lib/app",
            "/private/var/db/app",
            "/Library/Keychains",
            "/nix/var/nix/profiles",
        ] {
            assert!(!system_tree(Path::new(hidden)), "{hidden}");
        }
        // Through `hidden_around`: a real file under `/etc` is hidden, `/usr/bin` stays.
        let (_temp, _work, repo) = fixture();
        let work = repo.join(".kronn/worktrees/x");
        std::fs::create_dir_all(&work).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", repo.join("hosts")).unwrap();
        std::os::unix::fs::symlink("/usr/bin", repo.join("tools")).unwrap();
        let hidden = masked_around(&repo, &work, &[]).unwrap();
        let hosts = Path::new("/etc/hosts").canonicalize().unwrap();
        assert!(hidden.contains(&hosts), "{hidden:?}");
        let tools = Path::new("/usr/bin").canonicalize().unwrap();
        assert!(!hidden.contains(&tools), "{hidden:?}");
    }

    // KT-2103 (round 9, C-Y7 equal case) — a launch root that is the hidden
    // project itself keeps it whole: the launch writes there, so nothing in it
    // is hidden; one inside it is still hidden around.
    #[test]
    fn a_kept_path_equal_to_the_root_keeps_it_whole() {
        let (_temp, _work, repo) = fixture();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join(".env"), "S").unwrap();
        assert_eq!(
            hidden_around(&repo, &[repo.as_path()]).unwrap(),
            Vec::<PathBuf>::new()
        );
        let inner = repo.join("src");
        let hidden = hidden_around(&repo, &[inner.as_path()]).unwrap();
        assert!(hidden.contains(&repo.join(".env")), "{hidden:?}");
    }

    // Argon A YELLOW-2 — a walk cut short would leave the secrets past it readable:
    // the Codex launch is refused instead.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_whose_secret_walk_is_cut_short_is_refused() {
        let (_temp, work, _repo) = fixture();
        git_in(&work, &["init"]);
        let bulk = work.join("bulk");
        std::fs::create_dir(&bulk).unwrap();
        for at in 0..=SCAN_MAX_ENTRIES {
            std::fs::write(bulk.join(format!("f{at}")), "").unwrap();
        }
        let error = codex_room_launch(&work, &[]).unwrap_err();
        assert!(error.contains("secrets"), "{error}");
    }

    fn bulk(dir: &Path, count: usize) {
        std::fs::create_dir_all(dir).unwrap();
        for at in 0..count {
            std::fs::write(dir.join(format!("f{at}")), "").unwrap();
        }
    }

    /// KT-2246 — what the Codex walk hid in `root` before the skips: every secret
    /// it reached, with no entry cap, and the trees [`hidden_whole`] names. The
    /// reference the hidden set after the change is checked against.
    fn hidden_before(root: &Path) -> Vec<PathBuf> {
        let mut hidden = Vec::new();
        let mut queue = vec![root.to_path_buf()];
        while let Some(dir) = queue.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let kind = entry.file_type().unwrap();
                let name = entry.file_name().to_str().unwrap().to_owned();
                if crate::acp::secret_files::is_secret_file(path.strip_prefix(root).unwrap()) {
                    hidden.push(path.clone());
                    if kind.is_dir() {
                        continue;
                    }
                }
                if hidden_whole(cfg!(target_os = "linux"), &name, kind) {
                    hidden.push(path);
                    continue;
                }
                if kind.is_dir() && !SCAN_SKIPPED_DIRS.contains(&name.as_str()) {
                    queue.push(path);
                }
            }
        }
        hidden
    }

    fn covered(hidden: &[PathBuf], path: &Path) -> bool {
        hidden.iter().any(|dir| path.starts_with(dir))
    }

    // KT-2246 — the lanes and a pnpm store are hidden whole, by name in any
    // letter case and at any depth; a link or a lone `worktrees` is walked.
    #[cfg(unix)] // links made with std::os::unix::fs::symlink
    #[test]
    fn only_kronn_lanes_and_a_pnpm_store_are_skipped_whole() {
        let temp = tempfile::tempdir().unwrap();
        let dir = std::fs::metadata(temp.path()).unwrap().file_type();
        for skipped in [
            ".kronn/worktrees",
            ".KRONN/Worktrees",
            "apps/web/.kronn/worktrees",
            ".pnpm-store",
            "frontend/.pnpm-store",
            ".PNPM-Store",
        ] {
            assert!(skipped_whole(Path::new(skipped), dir), "{skipped}");
        }
        for walked in [
            ".kronn",
            "worktrees",
            "kronn/worktrees",
            "pnpm-store",
            "src",
        ] {
            assert!(!skipped_whole(Path::new(walked), dir), "{walked}");
        }
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(temp.path(), &link).unwrap();
        let link = std::fs::symlink_metadata(&link).unwrap().file_type();
        assert!(!skipped_whole(Path::new(".pnpm-store"), link));
    }

    // KT-2246 (DoD 1) — a project whose own files are under the cap starts a
    // Codex room although its build output, dependencies and Kronn's task lanes
    // hold more entries than the walk counts; the lanes and the pnpm store are
    // hidden whole, the project's own secrets still one by one.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_starts_when_only_build_dependency_and_lane_trees_pass_the_cap() {
        let (_temp, work, _repo) = fixture();
        git_in(&work, &["init"]);
        std::fs::create_dir_all(work.join("src")).unwrap();
        std::fs::write(work.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(work.join(".env"), "TOKEN=1").unwrap();
        // The lanes alone pass the cap: the walk before KT-2246 entered them
        // and refused this project (target/ and node_modules were already one
        // entry each, see SCAN_SKIPPED_DIRS and hidden_whole).
        bulk(
            &work.join(".kronn/worktrees/task-a/src"),
            SCAN_MAX_ENTRIES + 1,
        );
        bulk(&work.join("target/debug/deps"), 1000);
        bulk(&work.join("node_modules/pkg"), 1000);
        bulk(&work.join("frontend/.pnpm-store/v3/files/00"), 500);
        for linux in [false, true] {
            let launch = codex_room_launch_on(linux, &work, &[], &[]).unwrap();
            let hidden = &launch.roots.extra_hidden;
            for whole in [".kronn/worktrees", "frontend/.pnpm-store"] {
                assert!(hidden.contains(&work.join(whole)), "{whole}: {hidden:?}");
            }
            assert!(hidden.contains(&work.join(".env")), "{hidden:?}");
            assert!(!covered(hidden, &work.join("src/main.rs")));
        }
    }

    // KT-2246 (DoD 2) — what is left over the cap once those trees are skipped is
    // still refused, and the refusal names the directory that filled the walk,
    // never a skipped tree.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_over_the_cap_after_the_skips_names_the_directory_that_filled_it() {
        let (_temp, work, _repo) = fixture();
        git_in(&work, &["init"]);
        bulk(&work.join(".kronn/worktrees/task-a"), 3000);
        bulk(&work.join("src"), 50);
        bulk(&work.join("assets/icons"), SCAN_MAX_ENTRIES);
        let named = work.join("assets/icons").display().to_string();
        for linux in [false, true] {
            let error = codex_room_launch_on(linux, &work, &[], &[]).unwrap_err();
            assert!(
                error.contains(&format!("most of them in {named}:")),
                "{error}"
            );
            assert!(
                error.contains("holds more files than Kronn scans"),
                "{error}"
            );
            assert!(!error.contains(".kronn"), "{error}");
            // Claude Code's room refuses such a walk on Linux too.
            assert_eq!(error.contains("Claude Code"), !linux, "{error}");
        }
    }

    // KT-2246 — a directory past the depth the walk enters is refused, named
    // with its folder names escaped: a newline or a bidi character in a name
    // never reaches the refusal raw.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_too_deep_names_the_directory_with_its_names_escaped() {
        let (_temp, work, _repo) = fixture();
        git_in(&work, &["init"]);
        let mut deep = work.join("a\n\u{202e}b");
        for _ in 0..CODEX_SCAN_MAX_DEPTH {
            deep.push("d");
        }
        std::fs::create_dir_all(&deep).unwrap();
        let error = codex_room_launch_on(false, &work, &[], &[]).unwrap_err();
        assert!(
            error.contains("than Kronn scans for secrets (64 levels)"),
            "{error}"
        );
        let shown = format!("{}/a\\n\\u{{202e}}b/d/", work.display());
        assert!(error.starts_with(&shown), "{error}");
        assert!(
            error.contains(&format!("/d lies deeper in {} than", work.display())),
            "{error}"
        );
        assert!(
            !error.contains('\n') && !error.contains('\u{202e}'),
            "{error}"
        );
    }

    fn printable(text: &str) -> bool {
        text.chars().all(|at| {
            !at.is_control() && !matches!(at, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    }

    // KT-2246 — `shown` escapes bidi and invisible format characters too:
    // `escape_debug` leaves none of them raw.
    #[test]
    fn a_shown_path_escapes_controls_and_bidi_and_format_characters() {
        let raw = "/p/\u{061c}\u{200b}\u{200f}\u{202a}\u{202e}\u{2066}\u{2069}\u{feff}\n\u{1b}";
        assert_eq!(
            shown(Path::new(raw)),
            "/p/\\u{61c}\\u{200b}\\u{200f}\\u{202a}\\u{202e}\\u{2066}\\u{2069}\\u{feff}\\n\\u{1b}"
        );
    }

    // KT-2246 (S3) — a cut-short walk's refusal escapes the root as well as the
    // directory the walk found.
    #[test]
    fn a_walk_cut_refusal_escapes_the_root_and_the_names_it_found() {
        let root = Path::new("/projects/we\nb\u{202e}");
        let cut = WalkCut::Entries(root.join("ico\u{1b}[2Jns\u{2067}/x"));
        let error = walk_cut_refusal(false, root, &cut);
        assert!(
            error.starts_with("/projects/we\\nb\\u{202e} holds more"),
            "{error}"
        );
        let separator = std::path::MAIN_SEPARATOR.escape_debug();
        assert!(
            error.contains(&format!(
                "most of them in /projects/we\\nb\\u{{202e}}{separator}ico\\u{{1b}}[2Jns\\u{{2067}}/x:"
            )),
            "{error}"
        );
        assert!(printable(&error), "{error}");
        let error = walk_cut_refusal(true, root, &WalkCut::Depth(root.join("d\u{7}")));
        assert!(
            error.starts_with(&format!(
                "/projects/we\\nb\\u{{202e}}{separator}d\\u{{7}} lies deeper in /projects/we\\nb\\u{{202e}} than"
            )),
            "{error}"
        );
        assert!(printable(&error), "{error}");
        assert!(!error.contains("Claude Code"), "{error}");
    }

    // KT-2246 (S3) — a link refusal escapes the path it names.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_link_refusal_escapes_the_path_it_names() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let link = root.join("li\u{1b}[31mnk\u{202e}");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let error = refuse_linked(&root, &[link.join(".husky")]).unwrap_err();
        let expected = format!(
            "{}/li\\u{{1b}}[31mnk\\u{{202e}} is a symbolic link",
            root.display()
        );
        assert!(error.starts_with(&expected), "{error}");
        assert!(printable(&error), "{error}");
    }

    // KT-2246 — spread evenly, the walk names the root's heaviest child.
    #[test]
    fn a_walk_spread_evenly_names_the_heaviest_child_of_the_root() {
        let root = Path::new("/r");
        let listed: std::collections::HashMap<PathBuf, usize> = [
            (root.to_path_buf(), 3),
            (root.join("a"), 12),
            (root.join("b"), 10),
            (root.join("c/d"), 10),
        ]
        .into_iter()
        .collect();
        assert_eq!(heaviest_dir(root, &listed), root.join("a"));
        let listed = [(root.join("c/d"), 40), (root.join("a"), 5)]
            .into_iter()
            .collect();
        assert_eq!(heaviest_dir(root, &listed), root.join("c/d"));
    }

    // KT-2246 (DoD 3) — every path the walk hid before the skips is still hidden
    // after them: a secret inside a lane or a store is under a tree hidden whole,
    // the project's own secrets stay hidden one by one, and a folder that only
    // bears a skipped name is hidden too, never left readable.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn no_path_hidden_before_the_skips_is_visible_after_them() {
        let (_temp, work, code) = fixture();
        git_in(&work, &["init"]);
        for root in [&work, &code] {
            for secret in [
                ".env",
                "apps/api/.env.production",
                "apps/api/certs/cacert.pem",
                ".kronn/worktrees/task-a/.env",
                ".kronn/worktrees/task-a/.mcp.json",
                ".kronn/worktrees/task-a/certs/server.key",
                ".kronn/worktrees/task-b/.ssh/id_ed25519",
                ".kronn/backups/kronn.db",
                "frontend/.pnpm-store/v3/files/00/cacert.pem",
                "frontend/.pnpm-store/v3/files/01/credentials.json",
                "docs/.PNPM-Store/notes/.npmrc",
                "tools/.kronn/worktrees/lane/.aws/config",
            ] {
                let path = root.join(secret);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "S").unwrap();
            }
            bulk(&root.join(".kronn/worktrees/task-a/src"), 20);
        }
        // `code` opened for editing, opened to read, then registered and not
        // opened (walked where a name pattern holds): each walk hides its
        // skipped trees.
        let launches = [
            codex_room_launch(&work, &[codex_checkout(&work, &code, true)]).unwrap(),
            codex_room_launch(&work, &[codex_checkout(&work, &code, false)]).unwrap(),
            codex_room_launch_on(false, &work, &[], std::slice::from_ref(&code)).unwrap(),
        ];
        for (at, launch) in launches.iter().enumerate() {
            let hidden = &launch.roots.extra_hidden;
            for root in [&work, &code] {
                let before = hidden_before(root);
                // The reference reached into the lanes and the stores.
                assert!(before.contains(&root.join(".kronn/worktrees/task-a/.env")));
                assert!(before.contains(&root.join("frontend/.pnpm-store/v3/files/00/cacert.pem")));
                for path in &before {
                    assert!(
                        covered(hidden, path),
                        "launch {at}: {path:?} is no longer hidden"
                    );
                }
                // What carries no skipped name is still walked, not hidden whole.
                assert!(!covered(hidden, &root.join("apps/api")), "{hidden:?}");
                assert!(covered(hidden, &root.join("docs/.PNPM-Store/notes/x")));
            }
        }
    }

    // KT-2246 — the Claude room hides no pnpm store whole: on Linux, a closed
    // name behind a link inside one is still refused, so its walk enters the
    // store as before.
    #[cfg(unix)] // creates symlinks through std::os::unix::fs
    #[test]
    fn a_closed_name_behind_a_link_in_a_pnpm_store_is_still_refused_for_the_claude_room() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (root, real) = (base.join("root"), base.join("real"));
        std::fs::create_dir_all(root.join(".pnpm-store")).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join(".envrc"), "export X=1").unwrap();
        assert!(refuse_linked_closed_paths(true, &root, false, &[]).is_ok());
        let link = root.join(".pnpm-store/x");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        for own in [true, false] {
            let error = refuse_linked_closed_paths(true, &root, own, &[]).unwrap_err();
            assert!(error.contains(&link.display().to_string()), "{error}");
        }
    }

    // KT-2273 — a folder whose name is not UTF-8 is walked like any other: its
    // `.env` is hidden and its entries count toward the cap. The Codex launch
    // refuses it, since its sandbox takes paths as text.
    #[cfg(unix)] // compiled on every Unix, run on Linux (APFS refuses such a name)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn a_folder_named_with_an_invalid_byte_is_walked_and_its_secrets_hidden() {
        use std::os::unix::ffi::OsStrExt;
        let (_temp, work, _repo) = fixture();
        git_in(&work, &["init"]);
        let odd = work.join(std::ffi::OsStr::from_bytes(b"odd\xff"));
        std::fs::create_dir(&odd).unwrap();
        std::fs::write(odd.join(".env"), "TOKEN=1").unwrap();
        let found = guard_root(
            cfg!(target_os = "linux"),
            &work,
            true,
            &[],
            GeneratedDirs::Skip,
        );
        assert!(
            found.hidden.contains(&odd.join(".env")),
            "{:?}",
            found.hidden
        );
        assert!(found.truncated.is_none());
        for linux in [false, true] {
            let error = codex_room_launch_on(linux, &work, &[], &[]).unwrap_err();
            assert!(
                error.contains("odd\\xff/.env has a name that is not UTF-8"),
                "{error}"
            );
        }
        bulk(&odd.join("bulk"), SCAN_MAX_ENTRIES);
        let found = guard_root(
            cfg!(target_os = "linux"),
            &work,
            true,
            &[],
            GeneratedDirs::Skip,
        );
        assert!(
            found.truncated.is_some(),
            "the entries inside count toward the cap"
        );
    }

    #[cfg(target_os = "linux")] // creates a name that is not UTF-8, which only Linux allows
    #[test]
    fn a_folder_named_with_an_invalid_byte_is_walked_on_linux() {
        a_folder_named_with_an_invalid_byte_is_walked_and_its_secrets_hidden();
    }

    // KT-2273 (B1) — a UTF-8 link to a folder that is not: the walk enters the
    // link first and hides `shared/.env`, which the sandbox resolves to a path
    // that is not UTF-8. The launch is refused on the resolved path, and the
    // `bwrap` writer refuses that hidden path too.
    #[cfg(unix)] // compiled on every Unix, run on Linux (APFS refuses such a name)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn a_utf8_link_to_a_folder_that_is_not_utf8_refuses_the_launch() {
        use std::os::unix::ffi::OsStrExt;
        let (_temp, work, _repo) = fixture();
        git_in(&work, &["init"]);
        let odd = work
            .join("a/b")
            .join(std::ffi::OsStr::from_bytes(b"Donn\xe9es"));
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join(".env"), "TOKEN=1").unwrap();
        std::os::unix::fs::symlink(&odd, work.join("shared")).unwrap();
        let found = guard_root(
            cfg!(target_os = "linux"),
            &work,
            true,
            &[],
            GeneratedDirs::Skip,
        );
        assert!(
            found.hidden.contains(&work.join("shared/.env")),
            "{:?}",
            found.hidden
        );
        for linux in [false, true] {
            let error = codex_room_launch_on(linux, &work, &[], &[]).unwrap_err();
            // Linux refuses the link itself first: `bwrap` would close its target.
            let expected = if linux {
                "shared is a symbolic link"
            } else {
                "a/b/Donn\\xe9es/.env has a name that is not UTF-8"
            };
            assert!(error.contains(expected), "{error}");
        }
        let roots = crate::core::vault_guard::LaunchRoots {
            work_dir: work.clone(),
            registered_hidden: vec![work.join("shared/.env")],
            ..Default::default()
        };
        let confinement = crate::core::trust_sandbox::LevelConfinement::with(
            crate::core::task_worker_sandbox::Mechanism::Bubblewrap,
            Vec::new(),
        );
        let error = crate::core::vault_guard::wrap_launch(
            Some(&confinement),
            crate::core::vault_guard::LaunchSandbox::Codex(
                crate::core::vault_guard::CodexMode::WorkspaceWrite,
            ),
            &roots,
            "codex".to_string(),
            vec!["exec".to_string(), "p".to_string()],
        )
        .unwrap_err();
        assert!(error.contains("Donn\\xe9es/.env has a name"), "{error}");
    }

    #[cfg(target_os = "linux")] // creates a name that is not UTF-8, which only Linux allows
    #[test]
    fn a_utf8_link_to_a_folder_that_is_not_utf8_refuses_the_launch_on_linux() {
        a_utf8_link_to_a_folder_that_is_not_utf8_refuses_the_launch();
    }

    // KT-2273 (SF1) — Codex outside a room: a registered project holding the
    // work directory is hidden around it, and a top-level name there that is not
    // UTF-8 reaches the `bwrap` writer, which refuses the launch.
    #[cfg(unix)] // compiled on every Unix, run on Linux (APFS refuses such a name)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn a_registered_name_that_is_not_utf8_refuses_codex_outside_a_room() {
        use std::os::unix::ffi::OsStrExt;
        let (_temp, _work, main) = fixture();
        let work = main.join("lane");
        std::fs::create_dir_all(&work).unwrap();
        let odd = main.join(std::ffi::OsStr::from_bytes(b"Donn\xe9es"));
        std::fs::create_dir(&odd).unwrap();
        let hidden =
            registered_hidden_outside_room(&work, &[], std::slice::from_ref(&main)).unwrap();
        assert!(hidden.contains(&odd), "{hidden:?}");
        let roots = crate::core::vault_guard::LaunchRoots {
            work_dir: work.clone(),
            registered_hidden: hidden,
            ..Default::default()
        };
        let confinement = crate::core::trust_sandbox::LevelConfinement::with(
            crate::core::task_worker_sandbox::Mechanism::Bubblewrap,
            Vec::new(),
        );
        let error = crate::core::vault_guard::wrap_launch(
            Some(&confinement),
            crate::core::vault_guard::LaunchSandbox::Codex(
                crate::core::vault_guard::CodexMode::WorkspaceWrite,
            ),
            &roots,
            "codex".to_string(),
            vec!["exec".to_string(), "p".to_string()],
        )
        .unwrap_err();
        assert!(error.contains("/Donn\\xe9es has a name"), "{error}");
    }

    #[cfg(target_os = "linux")] // creates a name that is not UTF-8, which only Linux allows
    #[test]
    fn a_registered_name_that_is_not_utf8_refuses_codex_outside_a_room_on_linux() {
        a_registered_name_that_is_not_utf8_refuses_codex_outside_a_room();
    }

    // KT-2273 — a refusal prints each byte that is not UTF-8 as `\xNN`: two
    // names that differ only there are told apart. No rule spells such a path.
    #[cfg(unix)] // builds a name that is not UTF-8 through std::os::unix::ffi
    #[test]
    fn a_name_that_is_not_utf8_prints_its_bytes_and_spells_no_rule() {
        use std::os::unix::ffi::OsStrExt;
        let path = |bytes: &[u8]| PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
        assert_eq!(shown(&path(b"/p/odd\xff\n")), "/p/odd\\xff\\n");
        assert_eq!(shown(&path(b"/p/odd\xfe")), "/p/odd\\xfe");
        assert_eq!(shown(&path(b"/p/\xc3\xa9\xc3")), "/p/\u{e9}\\xc3");
        assert!(!rule_spells(&path(b"/p/odd\xff").display().to_string()));
        assert!(rule_spells("/p/plain"));
        assert!(
            not_utf8_refusal(&path(b"/p/odd\xff\x1b[2J")).starts_with("/p/odd\\xff\\u{1b}[2J has")
        );
        assert!(!rule_spells("/p/a\tb"));
        assert!(!rule_spells("/p/a\0b"));
        assert!(!rule_spells("/p/a\u{1b}b"));
    }

    // KT-2273 (R2, T2d) — a confined Claude room whose own Git paths or hooks
    // directory hold rule syntax is refused: `Edit(//w/.git/refs/heads/feat(x))`
    // would not close that ref.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_claude_room_whose_ref_or_hooks_path_no_rule_spells_is_refused() {
        let (_temp, work) = main_checkout_with_planted_git_state();
        let room = || ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &work, &[]);
        assert!(room().is_ok(), "{:?}", room().err());
        git_in(&work, &["branch", "feat(x)"]);
        let error = room().expect_err("an unspellable ref is refused");
        assert!(error.contains("feat(x)"), "{error}");
        assert!(
            error.contains("cannot be written in a Claude Code rule"),
            "{error}"
        );
        git_in(&work, &["branch", "-D", "feat(x)"]);
        assert!(room().is_ok(), "{:?}", room().err());
        std::fs::create_dir_all(work.join("hooks[1]")).unwrap();
        git_in(&work, &["config", "core.hooksPath", "hooks[1]"]);
        let error = room().expect_err("an unspellable hooks path is refused");
        assert!(error.contains("hooks[1]"), "{error}");
    }

    // KT-2273 (R3) — `core.hooksPath` is decoded strictly: a setting that is not
    // UTF-8 is an error, never a lossy decoy, and the hooks are then held at the
    // root (the checkout is not opened for editing).
    #[cfg(unix)] // sets a value that is not UTF-8 through std::os::unix::ffi
    #[test]
    fn a_hooks_path_that_is_not_utf8_is_an_error_never_a_decoy() {
        use std::os::unix::ffi::OsStrExt;
        let (_temp, work) = main_checkout_with_planted_git_state();
        let status = crate::core::cmd::git_cmd()
            .arg("-C")
            .arg(&work)
            .args(["config", "core.hooksPath"])
            .arg(std::ffi::OsStr::from_bytes(b"hooks\xff"))
            .status()
            .unwrap();
        assert!(status.success());
        let error = hooks_path(&work).expect_err("a non-UTF-8 setting is refused");
        assert!(error.contains("core.hooksPath"), "{error}");
        assert!(hooks_inside(&work).is_none());
        assert!(own_hooks_at_root(&work));
    }

    // KT-2246 — a room that runs in a task lane of a registered project hides the
    // other lanes whole and never the lane it works in.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_codex_room_in_a_task_lane_hides_the_other_lanes_around_it() {
        let (_temp, _work, main) = fixture();
        let lanes = main.join(".kronn/worktrees");
        let lane = lanes.join("task-a");
        std::fs::create_dir_all(&lane).unwrap();
        git_in(&lane, &["init"]);
        let other = lanes.join("task-b");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("notes.txt"), "n").unwrap();
        std::fs::write(other.join(".env"), "S").unwrap();
        let lane = lane.canonicalize().unwrap();
        let launch = codex_room_launch_on(false, &lane, &[], std::slice::from_ref(&main)).unwrap();
        let hidden = &launch.roots.extra_hidden;
        assert!(hidden.contains(&other), "{hidden:?}");
        assert!(!covered(hidden, &lane), "{hidden:?}");
        assert!(!hidden.contains(&lanes), "{hidden:?}");
    }

    // KT-2103 — the roots of a native agent's broker follow the checkouts the
    // launch opened, and what Codex's profile and Claude's rules close is closed
    // there too: one set of names, two enforcement points.
    #[cfg(unix)] // the room policy refuses Windows in check_platform
    #[test]
    fn a_native_room_gets_the_roots_the_launch_opened_and_the_same_closed_names() {
        let (temp, work, code) = fixture();
        git_in(&work, &["init"]);
        git_in(&work, &["config", "core.hooksPath", "tools/hooks"]);
        std::fs::create_dir_all(work.join("tools/hooks")).unwrap();
        let read = temp.path().join("read-only");
        std::fs::create_dir(&read).unwrap();
        git_in(&read, &["init"]);
        let read = read.canonicalize().unwrap();
        let verify = |repo: &Path, writable: bool| {
            let checkout =
                VerifiedCheckout::verify(&AgentType::OpenCode, &work, &repo.display().to_string())
                    .unwrap();
            if writable {
                checkout.writable().unwrap()
            } else {
                checkout
            }
        };
        let roots = native_room_roots(&work, &[verify(&code, true), verify(&read, false)]).unwrap();
        assert_eq!(roots.len(), 3);
        assert!(roots[0].path == work && roots[0].writable && roots[0].own);
        assert_eq!(roots[0].hooks, vec![work.join("tools/hooks")]);
        assert!(roots[1].path == code && roots[1].writable && !roots[1].own);
        assert!(roots[2].path == read && !roots[2].writable);
        // Everything the Codex profile keeps read-only inside a root is closed to a write.
        for (root, own) in [(&work, true), (&code, false)] {
            let hooks = if own {
                roots[0].hooks.clone()
            } else {
                Vec::new()
            };
            let found = guard_root(
                cfg!(target_os = "linux"),
                root,
                own,
                &hooks,
                GeneratedDirs::Skip,
            );
            for closed in &found.read_only {
                let Ok(relative) = closed.strip_prefix(root) else {
                    continue;
                };
                // The agents' instruction files stay open only at full access.
                assert!(
                    write_is_closed(root, closed, relative, own, &hooks, None, false),
                    "{closed:?}"
                );
            }
            assert!(!write_is_closed(
                root,
                &root.join("src/main.rs"),
                Path::new("src/main.rs"),
                own,
                &hooks,
                None,
                false
            ));
        }
        // A hooks path that is the repository itself leaves the own root read-only.
        git_in(&work, &["config", "core.hooksPath", "."]);
        assert!(!native_room_roots(&work, &[]).unwrap()[0].writable);
    }

    #[cfg(unix)] // links made with std::os::unix::fs::symlink
    #[serial_test::serial] // reads KRONN_DATA_DIR, which room_reach tests point elsewhere
    #[test]
    fn a_native_room_never_opens_kronn_data_or_a_shared_directory() {
        let data = crate::core::data_dir::config_dir().unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("work");
        std::os::unix::fs::symlink(&data, &link).unwrap();
        assert!(native_room_roots(&link, &[]).is_err());
        assert!(native_room_roots(&std::env::temp_dir(), &[]).is_err());
    }

    // KT-2273 — launch settings handed over as a file close their own folder in
    // the document's rules: a folder no rule spells is refused, so the document
    // stays inline (`spill_large_settings`).
    #[test]
    fn launch_settings_whose_folder_no_rule_spells_stay_inline() {
        let temp = tempfile::tempdir().unwrap();
        let rules: Vec<String> = (0..4000)
            .map(|n| format!("Read(//a/checkout-{n}/**)"))
            .collect();
        let document = serde_json::json!({
            "sandbox": { "enabled": true, "filesystem": { "denyWrite": [] } },
            "permissions": { "deny": rules }
        })
        .to_string();
        assert!(document.len() > SETTINGS_INLINE_MAX_BYTES);
        let error = write_launch_settings_in(temp.path().join("da[ta]").join("launch"), &document)
            .unwrap_err();
        assert!(
            error.contains("cannot be written in a Claude Code rule"),
            "{error}"
        );
        let path = write_launch_settings_in(temp.path().join("data"), &document).unwrap();
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let resolved = temp.path().canonicalize().unwrap().join("data");
        let text = claude_rule_text(&resolved).unwrap();
        assert!(
            written["permissions"]["deny"]
                .as_array()
                .unwrap()
                .contains(&rule("Edit", &text, "**").into()),
            "{written}"
        );
    }

    // KT-2651 — Full access opens a registered local project on every host.
    #[test]
    fn a_registered_project_accepts_native_separators_but_not_pattern_syntax() {
        let (temp, _, project) = fixture();
        let root = registered_project_root(&project).expect("local registered project");
        assert_eq!(root.path, project);
        assert!(root.writable);

        let pattern = temp.path().join("project[1]");
        std::fs::create_dir(&pattern).unwrap();
        let error = canonical_directory(&pattern).unwrap_err();
        assert!(
            error.contains("permission-pattern or control characters"),
            "{error}"
        );
        assert!(registered_project_root(&pattern).is_none());
    }

    #[test]
    fn the_host_home_is_shared_even_without_home_or_a_data_directory_inside_it() {
        let (_temp, home, project) = fixture();
        // The data-directory overlap check alone would allow this directory.
        refuse_protected_overlap(&home).unwrap();
        assert!(is_shared_directory_with_homes(
            &home,
            None,
            Some(home.clone())
        ));
        assert!(!is_shared_directory_with_homes(
            &project,
            None,
            Some(home.clone())
        ));
        assert!(is_shared_directory_with_homes(
            &home,
            Some(home.clone()),
            Some(project)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn a_canonical_windows_share_is_refused_without_contacting_it() {
        let share = Path::new(r"\\?\UNC\server\share\project");
        let error = check_directory_rule(share, share, "project").unwrap_err();
        assert!(
            error.contains("permission-pattern or control characters"),
            "{error}"
        );
    }

    // KT-2273 (landing review 2) — on Windows a rule spells a path in the POSIX
    // form Claude Code matches (`C:\Users\a` is `/c/Users/a`); a network path, which
    // has no documented form, and a component holding pattern syntax are refused.
    #[test]
    fn a_windows_path_is_spelled_as_claude_code_matches_it() {
        let windows =
            |text: &str| claude_rule_text_on(true, Path::new(text)).map(|text| text.into_owned());
        assert_eq!(
            windows(r"C:\Users\alice\AppData\Roaming\kronn").unwrap(),
            "/c/Users/alice/AppData/Roaming/kronn"
        );
        assert_eq!(
            windows(r"\\?\C:\Users\a b\kronn").unwrap(),
            "/c/Users/a b/kronn"
        );
        assert_eq!(windows("D:/data/kronn/").unwrap(), "/d/data/kronn");
        // A share, a mapped drive (resolved to `\\?\UNC\…`) or a device: refused.
        for network in [
            r"\\server\share\kronn",
            r"\\?\UNC\server\share\kronn",
            r"\\.\pipe\kronn",
            "//server/share/kronn",
            r"\\?\C:/kronn",
        ] {
            let error = windows(network).unwrap_err();
            assert!(error.contains("network path"), "{network}: {error}");
        }
        for refused in [
            r"C:\Users\a*b\kronn",
            r"C:\data\a(1)",
            r"\\?\C:\sh[a]re\kronn",
            "C:\\a\tb",
        ] {
            let error = windows(refused).unwrap_err();
            assert!(
                error.contains("cannot be written in a Claude Code rule"),
                "{error}"
            );
        }
        for relative in [r"kronn\data", r"C:kronn", r"\kronn"] {
            let error = windows(relative).unwrap_err();
            assert!(
                error.contains("not an absolute path"),
                "{relative}: {error}"
            );
        }
        // The vault rule of such a data directory, as the documentation writes it.
        assert_eq!(
            format!("Read(/{}/**)", windows(r"C:\Users\alice\kronn").unwrap()),
            "Read(//c/Users/alice/kronn/**)"
        );
        // Unix is unchanged: `\` is a character there, which a rule reads as syntax.
        assert_eq!(
            claude_rule_text_on(false, Path::new("/p/a b")).unwrap(),
            "/p/a b"
        );
        assert!(claude_rule_text_on(false, Path::new(r"/p/a\b")).is_err());
        assert!(claude_rule_text_on(false, Path::new(r"C:\Users")).is_err());
    }

    // KT-2273 (landing review 2) — the Claude room's walk enters a folder whose
    // name is not UTF-8 as the Codex walk does: its secret refuses the room (a
    // confined room on Linux closes only the secrets it finds), and its entries
    // count toward the cap.
    #[cfg(unix)] // compiled on every Unix, run on Linux (APFS refuses such a name)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn a_claude_room_walks_a_folder_whose_name_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let (_temp, work) = main_checkout_with_planted_git_state();
        let room = || ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &work, &[]);
        assert!(room().is_ok(), "{:?}", room().err());
        let odd = work.join(std::ffi::OsStr::from_bytes(b"odd\xff"));
        std::fs::create_dir(&odd).unwrap();
        std::fs::write(odd.join(".env"), "TOKEN=1").unwrap();
        let (found, truncated) = existing_secrets(&work);
        assert!(found.contains(&odd.join(".env")), "{found:?}");
        assert!(!truncated);
        let error = room().expect_err("a secret no rule spells refuses the room");
        assert!(
            error.contains("odd\\xff/.env") && error.contains("not UTF-8"),
            "{error}"
        );
        std::fs::remove_file(odd.join(".env")).unwrap();
        // A secret whose own name is not UTF-8 is judged by its lossy name.
        let key = work.join(std::ffi::OsStr::from_bytes(b"k\xff.pem"));
        std::fs::write(&key, "KEY").unwrap();
        assert!(existing_secrets(&work).0.contains(&key));
        let error = room().expect_err("its key refuses the room");
        assert!(error.contains("k\\xff.pem"), "{error}");
        std::fs::remove_file(&key).unwrap();
        bulk(&odd.join("bulk"), SCAN_MAX_ENTRIES);
        assert!(
            existing_secrets(&work).1,
            "the entries inside count toward the cap"
        );
    }

    #[cfg(target_os = "linux")] // creates a name that is not UTF-8, which only Linux allows
    #[test]
    fn a_claude_room_walks_a_folder_whose_name_is_not_utf8_on_linux() {
        a_claude_room_walks_a_folder_whose_name_is_not_utf8();
    }

    // KT-2273 (landing review 2) — a ref whose name is not UTF-8 is closed by name
    // like any other, so the rules that cannot spell it refuse the launch.
    #[cfg(unix)] // compiled on every Unix, run on Linux (APFS refuses such a name)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn a_ref_whose_name_is_not_utf8_refuses_the_claude_rules() {
        use std::os::unix::ffi::OsStrExt;
        let (_temp, work) = main_checkout_with_planted_git_state();
        let heads = work.join(".git/refs/heads");
        let odd = heads.join(std::ffi::OsStr::from_bytes(b"feat\xff"));
        std::fs::copy(heads.join("other"), &odd).unwrap();
        assert!(own_root(&work).git.closed.contains(&odd));
        let error =
            ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &work, &[]).unwrap_err();
        assert!(
            error.contains("feat\\xff") && error.contains("not UTF-8"),
            "{error}"
        );
        let error = restricted_claude_args(&work).unwrap_err();
        assert!(error.contains("feat\\xff"), "{error}");
    }

    #[cfg(target_os = "linux")] // creates a name that is not UTF-8, which only Linux allows
    #[test]
    fn a_ref_whose_name_is_not_utf8_refuses_the_claude_rules_on_linux() {
        a_ref_whose_name_is_not_utf8_refuses_the_claude_rules();
    }

    // KT-2273 (landing review 2) — the CLI writes its sandbox lists into a
    // Seatbelt profile: a control character is refused there (R9), while a
    // literal entry keeps its pattern characters.
    #[test]
    fn a_sandbox_list_path_with_a_control_character_is_refused() {
        for odd in ["/p/a\nb", "/p/a\tb", "/p/a\u{1b}[31mb"] {
            let error = settings_path(Path::new(odd)).unwrap_err();
            assert!(error.contains("control character"), "{odd:?}: {error}");
            assert!(error.contains("sandbox lists, so"), "{error}");
        }
        let dir = tempfile::tempdir().unwrap();
        let literal = dir.path().join("a[b]*");
        assert_eq!(settings_path(&literal).unwrap(), literal.to_str().unwrap());
        assert!(settings_path(Path::new("p/a")).is_err());
    }

    // KT-2273 (landing review 2) — a directory a rule names is checked as every
    // rule is (`rule_spells`): braces and every control character included.
    #[cfg(unix)] // Windows cannot name a folder with a control character (NTFS)
    #[test]
    fn a_directory_a_rule_names_is_refused_as_every_rule_refuses_it() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["a{b}", "a\tb", "a\u{1b}b", "a[b]", "a(b)"] {
            let dir = temp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let error = canonical_directory(&dir).unwrap_err();
            assert!(
                error.contains("permission-pattern or control characters"),
                "{name:?}: {error}"
            );
        }
        let plain = temp.path().join("plain dir");
        std::fs::create_dir(&plain).unwrap();
        assert!(canonical_directory(&plain).is_ok());
    }

    // KT-2246 (landing review 2) — the walk takes the host from its caller, so the
    // Linux branch (a build tree hidden whole) is exercised on every host.
    #[test]
    fn the_walk_hides_a_build_tree_whole_only_where_no_name_rule_holds() {
        let (_temp, work, _repo) = fixture();
        git_in(&work, &["init"]);
        std::fs::create_dir_all(work.join("target/debug")).unwrap();
        let linux = guard_root(true, &work, true, &[], GeneratedDirs::Skip);
        assert!(
            linux.hidden.contains(&work.join("target")),
            "{:?}",
            linux.hidden
        );
        let elsewhere = guard_root(false, &work, true, &[], GeneratedDirs::Skip);
        assert!(
            !elsewhere.hidden.contains(&work.join("target")),
            "{:?}",
            elsewhere.hidden
        );
    }

    // KT-2273 (landing review 3) — a registered project on a network path has no
    // rule text on Windows, so the launch blocks every read outside its working
    // directories instead of writing a rule that matches nothing.
    #[test]
    fn a_registered_project_on_a_network_path_blocks_reads_outside() {
        let settings = |closed: &[&str]| -> serde_json::Value {
            let closed: Vec<PathBuf> = closed.iter().map(PathBuf::from).collect();
            serde_json::from_str(&registered_settings_of(true, &closed).unwrap()).unwrap()
        };
        for network in [
            r"\\nas\share\proj",
            r"\\?\UNC\nas\share\proj",
            "//nas/share/proj",
        ] {
            let value = settings(&[r"C:\Users\a\other", network]);
            assert_eq!(
                value["permissions"]["blockReadsOutsideWorkingDirectories"], true,
                "{network}: {value}"
            );
            assert_eq!(
                value["permissions"]["deny"],
                serde_json::json!(["Read(//c/Users/a/other)", "Read(//c/Users/a/other/**)"]),
                "{network}"
            );
        }
        let local = settings(&[r"\\?\C:\Users\a\other"]);
        assert!(
            local["permissions"]
                .get("blockReadsOutsideWorkingDirectories")
                .is_none(),
            "{local}"
        );
        assert_eq!(registered_settings_of(true, &[]), None);
    }

    // KT-2273 (landing review 3) — a hooks path is closed by its text below the
    // root's; one whose text does not start with the root's refuses the launch
    // rather than write an absolute text as a relative rule.
    #[test]
    fn a_hooks_path_not_spelled_below_its_root_refuses_the_rules() {
        // An absolute path on every host, never created.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("kronn-hooks-root");
        let settings_root = claude_rule_text(&root).unwrap().into_owned();
        let hooks = [root.join("tools").join("hooks")];
        let rules = executable_rules(&root, &settings_root, &hooks, false).unwrap();
        assert!(
            rules.contains(&rule("Edit", &settings_root, "tools/hooks")),
            "{rules:?}"
        );
        // `<root>/.` holds the hooks path as a path, not as a text.
        let error = executable_rules(&root.join("."), &settings_root, &hooks, false).unwrap_err();
        assert!(error.contains("not spelled below it"), "{error}");
    }
}
