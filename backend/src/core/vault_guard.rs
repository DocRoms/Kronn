//! KT-1495 — the Kronn vault out of reach of the agent processes.
//!
//! An agent CLI runs as the user who runs Kronn, so its own tools (a shell, a
//! file reader) could read `encryption_key`, `recovery.key`,
//! `human-admin-secret`, `config.toml`, `trust-proof.json` and `kronn.db`
//! whatever Kronn's gates say. The OS confinement of KT-1492
//! ([`crate::core::trust_sandbox`]) is therefore applied to **every native
//! agent process** at its one spawn point (`agents::runner::try_spawn`: the
//! CLIs, the ACP runtimes, the audits, the task workers), and not only to the
//! lines a trust level granted.
//!
//! The owner's rule is "never bridle more than before": the sandbox denies read
//! and write on the Kronn data directory and **nothing else**. The Kronn API
//! port, the network, the rest of the disk and the agent's own tools stay as
//! they were; the agents use the API, never the files.
//!
//! Two launches start an OS sandbox of their own, and a Seatbelt profile cannot
//! be applied from inside another one (`sandbox_apply: Operation not
//! permitted`, measured on macOS):
//!
//! - a **Claude** launch whose `--settings` enable its sandbox (the task
//!   workers). Its own sandbox is told the data directory in
//!   `sandbox.filesystem.denyRead` ([`claude_sandbox_deny_read`]), which Claude
//!   enforces at the OS level;
//! - a **Codex** launch that keeps Codex's own `read-only` / `workspace-write`
//!   sandbox, which has no setting that hides one directory. Kronn **replaces**
//!   it: Codex runs `--sandbox=danger-full-access` inside a profile Kronn
//!   generates that is equivalent to the mode it would have had
//!   ([`CodexMode`]): read-only writes nothing but the temp directories and
//!   Codex's home, workspace-write adds the worktree (its `.git` stays
//!   read-only), and the data directory is denied on top of both.
//!
//! The one thing the replacement cannot keep is Codex's per-command network
//! block: the profile wraps the whole Codex process, which needs the network
//! for its own model calls, so the commands it runs get the host network. See
//! `docs/architecture/agent-vault-protection.md`.
//!
//! Every Claude launch also carries `permissions.deny` rules for the data
//! directory ([`claude_permission_deny`]): defence in depth for the Read tool.
//!
//! Without a sandbox on the host (Windows, no `bwrap`, a container that forbids
//! user namespaces) or with the setting turned off, nothing is wrapped and
//! nothing is refused: the protection is reported as unavailable or disabled
//! ([`crate::core::trust_sandbox::VaultProtection`]) and the launch runs as it
//! did.

use std::path::{Path, PathBuf};

use crate::agents::read_only_repos::claude_rule_text;
use crate::core::artifacts_reach::{ArtifactsReach, ClaudeReach};
use crate::core::audit_docs::AuditDocsRoots;
use crate::core::child_env::AgentFamily;
use crate::core::home_credentials;
use crate::core::task_worker_sandbox::{
    real_path, sandbox_text, seatbelt_literal, seatbelt_regex_escape, Mechanism,
};
use crate::core::trust_sandbox::{self, LevelConfinement};

/// The sandbox mode a Codex launch would run in by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexMode {
    /// Codex's default for `exec`: reads the disk, writes nothing.
    ReadOnly,
    /// `--sandbox=workspace-write`: writes the working directory and the temp
    /// directories.
    WorkspaceWrite,
}

/// Whether the launch brings an OS sandbox of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchSandbox {
    /// The agent runs with the full privileges of the user: Kronn wraps it.
    None,
    /// The CLI starts its own OS sandbox that Kronn cannot reach into (a Claude
    /// task worker, which takes the data directory in its own settings).
    Own,
    /// Codex keeps its own sandbox: Kronn replaces it with an equivalent one
    /// that also hides the data directory.
    Codex(CodexMode),
}

/// What [`wrap_launch`] did to one launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confined {
    /// The program and arguments, behind the sandbox launcher.
    Wrapped,
    /// Codex's own sandbox replaced by Kronn's equivalent profile.
    Replaced,
    /// Left as it was, and why (surfaced in the debug log, never an error).
    Unchanged(&'static str),
}

/// KT-1977 — what a launch behind Kronn's Seatbelt profile tells the browser
/// servers its agent starts. Chrome isolates its helper processes with a
/// Seatbelt profile of its own, which macOS refuses from inside another one
/// (`sandbox initialization failed: Operation not permitted`, then the page
/// crashes): `@playwright/mcp` reads this variable as its `--no-sandbox`. Only
/// such a launch gets it; a browser started anywhere else keeps its sandbox.
pub fn browser_env_inside(
    outcome: &Confined,
    seatbelt: bool,
) -> Option<(&'static str, &'static str)> {
    let inside = matches!(outcome, Confined::Wrapped | Confined::Replaced);
    (inside && seatbelt).then_some(("PLAYWRIGHT_MCP_SANDBOX", "false"))
}

/// The directories a replaced Codex sandbox lets the process write.
#[derive(Debug, Clone, Default)]
pub struct LaunchRoots {
    /// The agent's working directory (the worktree of a task worker).
    pub work_dir: PathBuf,
    /// The canonical target prepared for a task worker. No Git write grant.
    pub worker_target: Option<PathBuf>,
    /// Codex's own home (`CODEX_HOME`, else `~/.codex`): its sessions, logs
    /// and refreshed credentials.
    pub codex_home: Option<PathBuf>,
    /// The package cache of an `npx` launch.
    pub npm_cache: Option<PathBuf>,
    /// The temporary directories, which both Codex modes write.
    pub temp: Vec<PathBuf>,
    /// KT-1587 — what the launch reaches under the run artifacts root. `None`
    /// leaves the root as it is (protection off); [`Self::default`] is that.
    pub artifacts: Option<ArtifactsReach>,
    /// KT-2103 — what a confined room launch adds to the profile, typed: set by
    /// the launch, never read back out of the arguments.
    pub room: Option<CodexRoomRoots>,
    /// KT-2103 (F8) — what a Codex launch outside a room hides of the registered
    /// projects (Linux; see [`registered_hidden_for`]). A room launch carries its own.
    pub registered_hidden: Vec<PathBuf>,
    /// KT-2451 — what a launch outside a room never writes, though a temp root
    /// holds it: the registered projects and the ones it reads.
    pub write_closed: Vec<PathBuf>,
    /// Of `write_closed`, the projects the launch reads: a refusal may name
    /// them, never the others (the launch was not given them).
    pub shown_closed: Vec<PathBuf>,
    /// KT-2734 — the one folder of the project a read-only audit step writes.
    pub audit_docs: Option<AuditDocsRoots>,
}

/// KT-2103 (F8), KT-2451 — what a Codex launch outside a room keeps from the
/// registered projects: hidden where no name pattern holds, never written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutsideRoom {
    pub hidden: Vec<PathBuf>,
    pub write_closed: Vec<PathBuf>,
    /// Of `write_closed`, the projects the launch reads.
    pub shown: Vec<PathBuf>,
    /// KT-2734 — set for an audit step below Full access only.
    pub audit_docs: Option<AuditDocsRoots>,
}

/// KT-2103 (F8) — the registered projects' paths a launch hides: only a Codex
/// launch outside a room whose sandbox Kronn replaces takes them, and a list the
/// caller could not read (`Err`) refuses that launch.
pub fn registered_hidden_for(
    sandbox: LaunchSandbox,
    room: bool,
    confined: bool,
    hiding: &Result<OutsideRoom, String>,
) -> Result<OutsideRoom, String> {
    if room || !confined || !matches!(sandbox, LaunchSandbox::Codex(_)) {
        return Ok(OutsideRoom::default());
    }
    hiding.clone()
}

/// KT-2734 — a read-only Codex launch that writes its project's documentation: like a
/// room's, only Kronn's profile lets it, whatever the vault setting or the home hold.
pub fn opens_audit_docs(sandbox: LaunchSandbox, outside: &Result<OutsideRoom, String>) -> bool {
    sandbox == LaunchSandbox::Codex(CodexMode::ReadOnly)
        && outside
            .as_ref()
            .is_ok_and(|outside| outside.audit_docs.is_some())
}

/// KT-2103 — the roots of a Codex room launch beyond the work directory's defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexRoomRoots {
    /// Writable next to the work directory: the projects opened for editing.
    pub extra_writable: Vec<PathBuf>,
    /// Read-only inside a writable root. Replaces the default `.git` rule: the
    /// room's own repository keeps `.git` writable except what Git runs.
    pub extra_read_only_inside: Vec<PathBuf>,
    /// Neither read nor written: the secrets found in the writable roots.
    pub extra_hidden: Vec<PathBuf>,
    /// The own main checkout's `.git`, closed whole by Seatbelt...
    pub git_sealed: Vec<PathBuf>,
    /// ...with only what a commit on its current branch writes reopened. `bwrap`
    /// cannot reopen a name that does not exist yet (`index.lock`), so Linux binds
    /// the sealed `.git` read-only whole and reopens nothing: no commit there.
    pub git_reopened: Vec<PathBuf>,
    /// Of `extra_writable`, what a linked worktree opens outside its tree (its Git
    /// directory, the shared objects, its branch's ref). Seatbelt closes the names
    /// Git would create there; `bwrap` cannot, so Linux leaves them read-only.
    pub git_outside: Vec<PathBuf>,
    /// KT-2451 — never written, though a temp root holds them: the projects
    /// opened to read, closed or not opened.
    pub write_closed: Vec<PathBuf>,
    /// Of `write_closed`, the projects the room was granted: a refusal may name them.
    pub shown_closed: Vec<PathBuf>,
}

/// KT-2103 — a Codex launch Kronn confines to its room: the mode and roots the
/// launch decided, handed to the spawn so a resumed turn keeps them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexRoomLaunch {
    pub mode: CodexMode,
    pub roots: CodexRoomRoots,
}

impl CodexRoomLaunch {
    /// A room launch is always `workspace-write`: the typed mode is what the
    /// profile follows, whatever (or whichever flag) the arguments carry.
    pub fn workspace_write(roots: CodexRoomRoots) -> Self {
        Self {
            mode: CodexMode::WorkspaceWrite,
            roots,
        }
    }
}

/// The sandbox and roots of a launch once its typed room policy is applied: only
/// a Codex launch that keeps its own sandbox takes it.
pub fn with_codex_room(
    sandbox: LaunchSandbox,
    roots: &mut LaunchRoots,
    room: Option<&CodexRoomLaunch>,
) -> LaunchSandbox {
    match (sandbox, room) {
        (LaunchSandbox::Codex(_), Some(room)) => {
            roots.room = Some(room.roots.clone());
            LaunchSandbox::Codex(room.mode)
        }
        (sandbox, _) => sandbox,
    }
}

impl LaunchRoots {
    /// The roots of a launch in `work_dir` on this host.
    pub fn discover(work_dir: &Path, npx: bool) -> Self {
        let home = crate::core::child_env::var("HOME").ok().map(PathBuf::from);
        let codex_home = crate::core::child_env::var("CODEX_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(".codex")));
        Self {
            work_dir: work_dir.to_path_buf(),
            worker_target: None,
            codex_home,
            npm_cache: if npx {
                home.map(|home| home.join(".npm"))
            } else {
                None
            },
            temp: temp_roots(),
            artifacts: None,
            room: None,
            registered_hidden: Vec::new(),
            write_closed: Vec::new(),
            shown_closed: Vec::new(),
            audit_docs: None,
        }
    }

    /// KT-1587 — closes the run artifacts root to the launch, but for the run
    /// directories `granted`: the typed grant Kronn built for this step, never
    /// something read back out of the arguments.
    pub fn with_run_artifacts(mut self, granted: &[PathBuf]) -> Self {
        self.artifacts = ArtifactsReach::for_launch(granted);
        if self.artifacts.is_some() {
            // A mount hides a directory that exists: a run created while the
            // agent lives must find the root already covered.
            let _ = crate::core::run_dirs::ensure_root();
        }
        self
    }
}

/// The temporary directories, which both Codex modes write.
fn temp_roots() -> Vec<PathBuf> {
    let mut temp: Vec<PathBuf> = ["/tmp", "/var/tmp", "/private/tmp", "/dev/shm"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    if cfg!(target_os = "macos") {
        // `TMPDIR` and the per-user cache live under here.
        temp.push(PathBuf::from("/private/var/folders"));
    }
    if let Some(dir) = crate::core::child_env::var_os("TMPDIR") {
        temp.push(PathBuf::from(dir));
    }
    temp
}

/// KT-2451 — a work directory that is a temp root itself (a project-less step,
/// a Quick Prompt, a judge) is scratch: no project under it is part of the launch.
pub fn is_scratch_dir(dir: &Path) -> bool {
    let real = real_path(dir);
    temp_roots()
        .iter()
        .chain([&std::env::temp_dir()])
        .any(|root| real_path(root) == real)
}

/// KT-2451 — a closed path missing from the disk under a writable folder: `bwrap`
/// binds only what exists, so the launch could create it there.
/// Named by its folder, never its path (the room may not have been granted it),
/// in the saved UI language.
pub(crate) fn missing_closed_refusal(path: &Path) -> String {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    missing_closed_refusal_in(&name, &crate::core::saved_language::saved_ui_language())
}

pub(crate) fn missing_closed_refusal_in(name: &str, language: &str) -> String {
    match language {
        "fr" => format!("refusé : le projet « {name} » est enregistré dans Kronn mais absent du disque, sous un dossier que ce lancement peut écrire, et le bac à sable ne peut pas le garder fermé. Restaurez-le, ou retirez-le de Kronn, puis réessayez"),
        "es" => format!("rechazado: el proyecto «{name}» está registrado en Kronn pero falta en el disco, bajo una carpeta que este lanzamiento puede escribir, y el sandbox no puede mantenerlo cerrado. Restáuralo, o quítalo de Kronn, y vuelve a intentarlo"),
        "zh" => format!("已拒绝：项目「{name}」已在 Kronn 中注册，但磁盘上不存在，且位于此次启动可写入的文件夹下，沙箱无法保持其关闭。请恢复它，或将其从 Kronn 中移除，然后重试"),
        _ => format!("refused: the project « {name} » is registered in Kronn but missing from the disk, under a folder this launch may write, so the sandbox cannot keep it closed. Restore it, or remove it from Kronn, and try again"),
    }
}

/// What a refusal of [`nested_protected_refusal`] may say of the path it keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nested<'a> {
    /// A project the launch was given, or its own repository: named.
    Given(&'a Path),
    /// A project the launch was not given: never named.
    NotGiven,
    /// A path Kronn keeps from every agent (its data, a credential store).
    Kept(&'a Path),
}

/// KT-2451 — refused below Full access: a protected path a rename or a replaced
/// link could carry away from its rule. Each is resolved as the kernel does, and
/// every name met on the way inside a folder the launch may write must be one
/// neither sandbox lets a rename move: one a rule holds (Seatbelt checks a rename
/// on the name itself, so never one a commit reopens), a writable root (on
/// Seatbelt held by the unlink deny over each folder above a ruled path), on
/// `bwrap` (`mounted`) a mount point, and one whose parent this user can neither
/// write nor open to writes. A link met there could be replaced. Protected: a
/// closed or read project, each project the launch writes as given, the Git
/// directories `git` obeys in each project the launch opens and the `.git` of
/// each writable folder, and the paths Kronn hides (`kept`); Seatbelt's ancestor
/// rules already hold their folders, not a link. A Git directory inside a
/// writable root no rule holds is refused too.
fn nested_protected_refusal(
    mode: CodexMode,
    roots: &LaunchRoots,
    kept: &[PathBuf],
    mounted: Option<&[PathBuf]>,
) -> Result<(), String> {
    let seatbelt = mounted.is_none();
    // A kept path missing from the disk has no rule to be carried from; a dangling link does.
    let kept: Vec<&PathBuf> = kept
        .iter()
        .filter(|path| std::fs::symlink_metadata(path).is_ok())
        .collect();
    let writable = codex_writable(mode, roots);
    let mut ruled = codex_write_closed(mode, roots, &writable);
    ruled.extend(codex_read_only_inside(mode, roots));
    let (sealed, reopened) = codex_git_allow_list(mode, roots);
    ruled.extend(sealed);
    ruled.extend(kept.iter().map(|path| path.to_path_buf()));
    let ruled: Vec<PathBuf> = real_paths(ruled)
        .into_iter()
        .filter(|path| path.exists())
        .collect();
    // `bwrap` mounts the own `.git` read-only whole: it reopens nothing.
    let reopened = if seatbelt {
        real_paths(reopened)
    } else {
        Vec::new()
    };
    let mut pinned = bound_roots(mode, roots);
    pinned.extend(ruled.iter().cloned());
    pinned.extend(mounted.into_iter().flatten().cloned());
    // A rule over `path` at or below `root`, the deepest writable root holding it
    // (one above is opened again there), and no commit path reopened over `path`
    // unless a rule inside that one closes it again.
    let held = |path: &Path, root: &Path| {
        ruled.iter().any(|rule| {
            path.starts_with(rule)
                && rule.starts_with(root)
                && !reopened
                    .iter()
                    .any(|open| path.starts_with(open) && !rule.starts_with(open))
        })
    };
    let fixed = |name: &Path, root: &Path| {
        pinned.iter().any(|pin| pin == name) || held(name, root) || parent_closed_to_this_user(name)
    };
    // A room's lane: its Git paths outside its tree are the room's (sealed, reopened).
    let lane_git = match (&roots.room, mode) {
        (Some(room), CodexMode::WorkspaceWrite) => real_paths(room.git_outside.clone()),
        _ => Vec::new(),
    };
    let unruled = |path: &Path| {
        let real = real_path(path);
        if lane_git.iter().any(|git| real.starts_with(git)) {
            return None;
        }
        let root = writable
            .iter()
            .filter(|root| real.starts_with(root))
            .max_by_key(|root| root.components().count())?;
        (!held(&real, root)).then(|| root.clone())
    };
    // (as met, as shown, given, whether a folder met counts, a Git directory)
    let mut protected: Vec<(PathBuf, PathBuf, Option<bool>, bool, bool)> = Vec::new();
    let mut guard = |path: PathBuf, given: Option<bool>| {
        let folders = !seatbelt || given.is_some();
        protected.push((path.clone(), path, given, folders, false));
    };
    let mut shown = roots.shown_closed.clone();
    let mut closed = roots.write_closed.clone();
    // The projects the launch opens: the Git directories `git` obeys in each.
    let mut opened = vec![roots.work_dir.clone()];
    opened.extend(roots.shown_closed.iter().cloned());
    opened.extend(codex_writable_given(mode, roots));
    if mode == CodexMode::WorkspaceWrite {
        opened.extend(roots.worker_target.iter().cloned());
    }
    if let Some(room) = &roots.room {
        closed.extend(room.write_closed.iter().cloned());
        shown.extend(room.shown_closed.iter().cloned());
        opened.extend(room.shown_closed.iter().cloned());
        room.git_sealed
            .iter()
            .for_each(|git| guard(git.clone(), Some(true)));
    }
    if mode == CodexMode::ReadOnly && !is_scratch_dir(&roots.work_dir) {
        guard(roots.work_dir.clone(), Some(true));
    }
    closed.into_iter().for_each(|path| guard(path, Some(false)));
    kept.iter().for_each(|path| guard(path.to_path_buf(), None));
    // Each project the launch writes, as given: a link on its way could be replaced.
    if mode == CodexMode::WorkspaceWrite {
        let mut given = vec![&roots.work_dir];
        given.extend(roots.worker_target.iter());
        if let Some(room) = &roots.room {
            let projects = room.extra_writable.iter();
            given.extend(projects.filter(|dir| !room.git_outside.contains(dir)));
        }
        for dir in given {
            protected.push((dir.clone(), dir.clone(), Some(true), false, false));
        }
    }
    let own = with_real_paths(codex_writable_given(mode, roots))
        .into_iter()
        .map(|dir| dir.join(".git"))
        .filter(|git| std::fs::symlink_metadata(git).is_ok())
        .map(|git| (git.clone(), git));
    // Each once: a `.git` folder is also its own Git directory.
    let mut gits: Vec<(PathBuf, PathBuf)> = Vec::new();
    for git in own.chain(opened.iter().flat_map(|dir| git_dirs_of(dir))) {
        if !gits.contains(&git) {
            gits.push(git);
        }
    }
    protected.extend(
        gits.into_iter()
            .map(|(met, as_resolved)| (met, as_resolved, Some(true), true, true)),
    );
    for (met, path, given, folders, git) in &protected {
        let moved = carried_away(met, &writable, &fixed, *folders);
        let Some(root) = moved.or_else(|| git.then(|| unruled(path)).flatten()) else {
            continue;
        };
        let real = real_path(path);
        // As resolved where it lies in that root, else as spelled: a `..` after a
        // name a rename moves leads elsewhere.
        let path = if real.starts_with(&root) { path } else { met };
        let named = shown.iter().find(|open| real_path(open) == real);
        let git_parent = (path.file_name() == Some(".git".as_ref()))
            .then(|| path.parent())
            .flatten()
            .filter(|parent| real_path(parent) != root);
        let nested = match (given, named) {
            (None, _) => Nested::Kept(path),
            (Some(true), _) => Nested::Given(git_parent.unwrap_or(path)),
            (Some(false), Some(open)) => Nested::Given(open),
            (Some(false), None) => Nested::NotGiven,
        };
        let language = crate::core::saved_language::saved_ui_language();
        return Err(nested_protected_refusal_in(nested, &root, &language));
    }
    Ok(())
}

/// The deepest writable root holding a name met resolving `path` that a rename
/// (`folders`, unless `fixed` in that root) or a replaced link could move, if any.
/// The last name is the path's own only if no `..` left it.
fn carried_away(
    path: &Path,
    writable: &[PathBuf],
    fixed: &dyn Fn(&Path, &Path) -> bool,
    folders: bool,
) -> Option<PathBuf> {
    let (met, left) = names_met(path);
    let last = met.len().checked_sub(1)?;
    met.iter().enumerate().find_map(|(at, (name, link))| {
        let root = writable
            .iter()
            .filter(|root| name.starts_with(root) && name != *root)
            .max_by_key(|root| root.components().count())?;
        let on_the_way = at != last || left;
        (*link || (folders && on_the_way && !fixed(name, root))).then(|| root.clone())
    })
}

/// Every name met resolving `path` as the kernel does, at the folder it lies in
/// once resolved, and whether it is a link (followed, 40 at most), then whether a
/// `..` came after the last one. A missing name ends the resolution: the rest is
/// met as spelled.
fn names_met(path: &Path) -> (Vec<(PathBuf, bool)>, bool) {
    fn walk(
        mut at: PathBuf,
        path: &Path,
        met: &mut Vec<(PathBuf, bool)>,
        hops: &mut u8,
        left: &mut bool,
    ) -> PathBuf {
        let mut missing = false;
        for part in path.components() {
            match part {
                std::path::Component::RootDir => at = PathBuf::from("/"),
                std::path::Component::ParentDir => {
                    at.pop();
                    *left = true;
                }
                std::path::Component::Normal(name) => {
                    let next = at.join(name);
                    let meta = std::fs::symlink_metadata(&next).ok().filter(|_| !missing);
                    let link = meta
                        .as_ref()
                        .is_some_and(|meta| meta.file_type().is_symlink());
                    met.push((next.clone(), link));
                    *left = false;
                    missing = meta.is_none();
                    match std::fs::read_link(&next)
                        .ok()
                        .filter(|_| link && *hops < 40)
                    {
                        Some(target) => {
                            *hops += 1;
                            at = walk(at, &target, met, hops, left);
                        }
                        None => at = next,
                    }
                }
                _ => {}
            }
        }
        at
    }
    let (mut met, mut left) = (Vec::new(), false);
    walk(PathBuf::from("/"), path, &mut met, &mut 0, &mut left);
    (met, left)
}

/// Whether this user can neither write `path`'s folder nor make it writable
/// (another owner's, closed to this user): nothing renames `path`, whatever
/// the sandbox. `names_met` walks from the top down, so this is only asked once
/// every folder above is fixed.
fn parent_closed_to_this_user(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Some(parent) = path.parent() else {
            return true;
        };
        let (Ok(meta), Ok(text)) = (
            std::fs::metadata(parent),
            std::ffi::CString::new(parent.as_os_str().as_encoded_bytes()),
        ) else {
            return false;
        };
        // SAFETY: plain reads of this process's identity and of a path's access.
        meta.uid() != unsafe { libc::geteuid() }
            && unsafe { libc::access(text.as_ptr(), libc::W_OK) } != 0
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// KT-2451 — the Git directories `git` obeys in `dir`, found as it finds them:
/// the nearest `.git` at or above `dir`, where a `.git` file points, and the
/// common directory that one names. Each as spelled, every name on the way met,
/// and with each `..` resolved, for its rule and its name.
fn git_dirs_of(dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let start = real_path(dir);
    let Some(top) = start
        .ancestors()
        .find(|at| std::fs::symlink_metadata(at.join(".git")).is_ok())
    else {
        return Vec::new();
    };
    let dot_git = top.join(".git");
    let mut found = vec![(dot_git.clone(), dot_git.clone())];
    let (spelled, git_dir) = match std::fs::read_to_string(&dot_git) {
        Ok(pointer) => match pointer.trim().strip_prefix("gitdir:") {
            Some(target) => (
                top.join(target.trim()),
                joined_as_resolved(top, target.trim()),
            ),
            None => return found,
        },
        Err(_) => (dot_git.clone(), dot_git),
    };
    if let Ok(common) = std::fs::read_to_string(git_dir.join("commondir")) {
        let common = common.trim();
        found.push((spelled.join(common), joined_as_resolved(&git_dir, common)));
    }
    found.push((spelled, git_dir));
    found
}

/// `base` joined with `rest`, each `..` leaving the folder resolved so far as the
/// kernel does; other names stay as spelled, so a link among them is still met.
fn joined_as_resolved(base: &Path, rest: &str) -> PathBuf {
    let mut at = base.to_path_buf();
    for part in Path::new(rest).components() {
        match part {
            std::path::Component::ParentDir => {
                at = real_path(&at);
                at.pop();
            }
            std::path::Component::CurDir => {}
            other => at.push(other),
        }
    }
    at
}

/// The refusal of [`nested_protected_refusal`], `root` named without a trailing slash.
pub fn nested_protected_refusal_in(nested: Nested<'_>, root: &Path, language: &str) -> String {
    let root: PathBuf = root.components().collect();
    let root = root.display();
    match (language, nested) {
        ("fr", Nested::Given(path)) => { let path = path.display(); format!("refusé : « {path} » est dans « {root} », que ce lancement peut écrire, où un renommage le soustrairait à sa règle. Sortez « {path} » de « {root} », ou passez ce lancement en Accès complet") }
        ("fr", Nested::NotGiven) => format!("refusé : un projet enregistré dans Kronn que ce lancement n'a pas reçu est dans « {root} », que ce lancement peut écrire, où un renommage le soustrairait à sa règle. Sortez ce projet de « {root} », ou passez ce lancement en Accès complet"),
        ("fr", Nested::Kept(path)) => { let path = path.display(); format!("refusé : « {path} », que Kronn garde hors de portée de tout agent, est dans « {root} », que ce lancement peut écrire, où un renommage le soustrairait à sa règle. Sortez « {path} » de « {root} », ou passez ce lancement en Accès complet") }
        ("es", Nested::Given(path)) => { let path = path.display(); format!("rechazado: «{path}» está dentro de «{root}», que este lanzamiento puede escribir, donde un cambio de nombre lo sacaría de su regla. Saca «{path}» de «{root}», o pasa este lanzamiento a Acceso total") }
        ("es", Nested::NotGiven) => format!("rechazado: un proyecto registrado en Kronn que este lanzamiento no recibió está dentro de «{root}», que este lanzamiento puede escribir, donde un cambio de nombre lo sacaría de su regla. Saca ese proyecto de «{root}», o pasa este lanzamiento a Acceso total"),
        ("es", Nested::Kept(path)) => { let path = path.display(); format!("rechazado: «{path}», que Kronn mantiene fuera del alcance de todo agente, está dentro de «{root}», que este lanzamiento puede escribir, donde un cambio de nombre lo sacaría de su regla. Saca «{path}» de «{root}», o pasa este lanzamiento a Acceso total") }
        ("zh", Nested::Given(path)) => { let path = path.display(); format!("已拒绝：「{path}」位于此次启动可写入的「{root}」之中，在其中重命名即可使其脱离规则约束。请将「{path}」移出「{root}」，或将此次启动设为完全访问") }
        ("zh", Nested::NotGiven) => format!("已拒绝：一个已在 Kronn 中注册但未授予此次启动的项目位于此次启动可写入的「{root}」之中，在其中重命名即可使其脱离规则约束。请将该项目移出「{root}」，或将此次启动设为完全访问"),
        ("zh", Nested::Kept(path)) => { let path = path.display(); format!("已拒绝：Kronn 对所有代理隐藏的「{path}」位于此次启动可写入的「{root}」之中，在其中重命名即可使其脱离规则约束。请将「{path}」移出「{root}」，或将此次启动设为完全访问") }
        (_, Nested::Given(path)) => { let path = path.display(); format!("refused: « {path} » lies inside « {root} », which this launch may write, where a rename would carry it away from its rule. Move « {path} » out of « {root} », or raise this launch to Full access") }
        (_, Nested::NotGiven) => format!("refused: a project registered in Kronn that this launch was not given lies inside « {root} », which this launch may write, where a rename would carry it away from its rule. Move that project out of « {root} », or raise this launch to Full access"),
        (_, Nested::Kept(path)) => { let path = path.display(); format!("refused: « {path} », which Kronn keeps from every agent, lies inside « {root} », which this launch may write, where a rename would carry it away from its rule. Move « {path} » out of « {root} », or raise this launch to Full access") }
    }
}

/// Whether `args` of a launch of `binary` (or its `npx` package) make the CLI
/// start an OS sandbox of its own. Pure.
pub fn launch_sandbox(binary: &str, npx_package: Option<&str>, args: &[String]) -> LaunchSandbox {
    let claude = binary == "claude" || npx_package == Some("@anthropic-ai/claude-code");
    let codex = AgentFamily::from_launch(binary, npx_package, "") == AgentFamily::Codex;
    if claude && claude_settings_enable_sandbox(args) {
        return LaunchSandbox::Own;
    }
    if codex && codex_keeps_its_sandbox(args) {
        return LaunchSandbox::Codex(codex_mode(args));
    }
    LaunchSandbox::None
}

fn claude_settings_enable_sandbox(args: &[String]) -> bool {
    args.windows(2).any(|pair| {
        pair[0] == "--settings"
            && serde_json::from_str::<serde_json::Value>(&pair[1])
                .is_ok_and(|settings| settings["sandbox"]["enabled"] == true)
    })
}

/// Codex keeps its own sandbox unless the launch turns it off: `exec` runs in
/// a `read-only` sandbox by default.
fn codex_keeps_its_sandbox(args: &[String]) -> bool {
    const OFF: [&str; 3] = [
        "--sandbox=danger-full-access",
        "--dangerously-bypass-approvals-and-sandbox",
        "sandbox_mode=\"danger-full-access\"",
    ];
    let spelled_apart = args.windows(2).any(|pair| {
        matches!(pair[0].as_str(), "--sandbox" | "-s") && pair[1] == "danger-full-access"
    });
    !(spelled_apart || args.iter().any(|arg| OFF.contains(&arg.as_str())))
}

/// The mode Codex would run in: the `--sandbox` it was given, else read-only.
fn codex_mode(args: &[String]) -> CodexMode {
    let given = args.iter().enumerate().find_map(|(at, arg)| {
        arg.strip_prefix("--sandbox=")
            .map(str::to_owned)
            .or_else(|| {
                matches!(arg.as_str(), "--sandbox" | "-s")
                    .then(|| args.get(at + 1).cloned())
                    .flatten()
            })
    });
    if given.as_deref() == Some("workspace-write") {
        CodexMode::WorkspaceWrite
    } else {
        CodexMode::ReadOnly
    }
}

/// `args` with Codex's own sandbox switched off: any `--sandbox` it carried is
/// dropped and `--sandbox=danger-full-access` follows `exec`, with the variables
/// Codex signs in with kept from its commands (KT-2528). `None` when this is not
/// an `exec` launch.
fn codex_without_its_sandbox(args: &[String]) -> Option<Vec<String>> {
    args.iter().position(|arg| arg == "exec")?;
    let mut kept = Vec::with_capacity(args.len() + 1);
    let mut skip_value = false;
    for arg in args {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        match arg.as_str() {
            "--sandbox" | "-s" => skip_value = true,
            other if other.starts_with("--sandbox=") => {}
            _ => kept.push(arg.clone()),
        }
    }
    let at = kept.iter().position(|arg| arg == "exec")?;
    let hidden = serde_json::json!(AgentFamily::Codex.sign_in_names());
    kept.splice(
        at + 1..at + 1,
        [
            "--sandbox=danger-full-access".to_string(),
            "-c".to_string(),
            format!("shell_environment_policy.exclude={hidden}"),
        ],
    );
    Some(kept)
}

fn with_real_paths(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = dirs
        .into_iter()
        .flat_map(|dir| {
            let real = real_path(&dir);
            [dir, real]
        })
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Each path once, as resolved: `bwrap` cannot mount on a link, and the depth
/// that orders the mounts must be that of the folder each one lands on.
fn real_paths(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = dirs.iter().map(|dir| real_path(dir)).collect();
    all.sort();
    all.dedup();
    all
}

/// What a Codex launch in `mode` may write, each folder as it resolves: Seatbelt
/// matches the resolved path, so a link's own name would only let the link be
/// replaced by a folder there.
pub fn codex_writable(mode: CodexMode, roots: &LaunchRoots) -> Vec<PathBuf> {
    let mut dirs = real_paths(codex_writable_given(mode, roots));
    if mode == CodexMode::WorkspaceWrite {
        // Already canonical and checked by the launcher. Following a new
        // link here could open an unrelated checkout.
        dirs.extend(roots.worker_target.iter().cloned());
        dirs.sort();
        dirs.dedup();
    }
    dirs
}

/// KT-2451 — the writable roots that exist, as they resolve, but under a lane's
/// Git paths outside its tree (left read-only on Linux): `bwrap` binds each, a
/// mount point nothing renames.
fn bound_roots(mode: CodexMode, roots: &LaunchRoots) -> Vec<PathBuf> {
    let outside = match (&roots.room, mode) {
        (Some(room), CodexMode::WorkspaceWrite) => real_paths(room.git_outside.clone()),
        _ => Vec::new(),
    };
    codex_writable(mode, roots)
        .into_iter()
        .filter(|dir| dir.exists() && !outside.iter().any(|git| dir.starts_with(git)))
        .collect()
}

/// What a Codex launch in `mode` may write, as given.
fn codex_writable_given(mode: CodexMode, roots: &LaunchRoots) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = roots.temp.clone();
    dirs.extend(roots.codex_home.clone());
    dirs.extend(roots.npm_cache.clone());
    if mode == CodexMode::WorkspaceWrite {
        dirs.push(roots.work_dir.clone());
        if let Some(room) = &roots.room {
            dirs.extend(room.extra_writable.iter().cloned());
        }
    } else if let Some(docs) = &roots.audit_docs {
        dirs.push(docs.dir.clone());
    }
    dirs
}

/// KT-2451 — what a writable root (a temp directory) holds, or is, that the
/// launch never writes: a project it does not own, its work directory when
/// read-only (scratch excepted). As given and as resolved, shallow first, once.
fn codex_write_closed(mode: CodexMode, roots: &LaunchRoots, writable: &[PathBuf]) -> Vec<PathBuf> {
    let mut closed = roots.write_closed.clone();
    if let Some(room) = &roots.room {
        closed.extend(room.write_closed.iter().cloned());
    }
    if mode == CodexMode::ReadOnly && !is_scratch_dir(&roots.work_dir) {
        closed.push(roots.work_dir.clone());
    }
    let mut closed: Vec<PathBuf> = with_real_paths(closed)
        .into_iter()
        .filter(|path| writable.iter().any(|dir| path.starts_with(dir)))
        .collect();
    closed.sort_by_key(|path| (path.components().count(), path.clone()));
    closed.dedup();
    closed
}

/// The writable roots strictly inside `path`, spelled as they resolve: allowed
/// again after it is closed. Seatbelt matches the resolved path, so another
/// spelling would only reopen the link's own name inside `path`.
fn writable_inside<'a>(
    writable: &'a [PathBuf],
    path: &'a Path,
) -> impl Iterator<Item = &'a PathBuf> {
    writable.iter().filter(move |dir| {
        dir.starts_with(path) && dir.as_path() != path && real_path(dir) == **dir
    })
}

/// Whether `dir` is the worker's build directory and `hidden` the folder holding it.
fn masked_around(hidden: &Path, worker_target: Option<&Path>, dir: &Path) -> bool {
    worker_target == Some(dir) && dir.parent() == Some(hidden)
}

/// What the room profile hides on top of the protected directories, each path
/// spelled by `spell`.
fn codex_hidden(
    roots: &LaunchRoots,
    protected: &[PathBuf],
    writable: &[PathBuf],
    spell: fn(Vec<PathBuf>) -> Vec<PathBuf>,
) -> Vec<PathBuf> {
    let mut hidden = spell(protected.to_vec());
    let extra = match &roots.room {
        Some(room) => spell(room.extra_hidden.clone()),
        None => spell(roots.registered_hidden.clone()),
    };
    // C-Y7 — a writable root of the launch (a shared build directory in the
    // registered main checkout) is hidden around, never under a mount.
    for path in extra {
        // A worker's build directory is mounted again over the mask, which so
        // covers the siblings created after the launch too.
        let inside: Vec<&Path> = writable
            .iter()
            .filter(|dir| dir.starts_with(&path))
            .filter(|dir| !masked_around(&path, roots.worker_target.as_deref(), dir))
            .map(PathBuf::as_path)
            .collect();
        if inside.is_empty() {
            hidden.push(path);
            continue;
        }
        match crate::agents::read_only_repos::hidden_around(&path, &inside) {
            Ok(parts) => hidden.extend(parts),
            Err(_) => hidden.push(path),
        }
    }
    hidden
}

/// What stays read-only inside a writable root: the repository metadata of the
/// worktree, as Codex's own `workspace-write` keeps it.
fn codex_read_only_inside(mode: CodexMode, roots: &LaunchRoots) -> Vec<PathBuf> {
    if mode == CodexMode::WorkspaceWrite {
        if let Some(room) = &roots.room {
            return with_real_paths(room.extra_read_only_inside.clone());
        }
        with_real_paths(vec![roots.work_dir.join(".git")])
    } else {
        // KT-2734 — as they are spelled below the folder, itself resolved: a closed
        // link must not close the document it leads to.
        let docs = roots.audit_docs.as_ref();
        docs.map(|docs| docs.closed.clone()).unwrap_or_default()
    }
}

/// The own main checkout's `.git` and what a commit reopens in it (Seatbelt only).
fn codex_git_allow_list(mode: CodexMode, roots: &LaunchRoots) -> (Vec<PathBuf>, Vec<PathBuf>) {
    match (&roots.room, mode) {
        (Some(room), CodexMode::WorkspaceWrite) => (
            with_real_paths(room.git_sealed.clone()),
            with_real_paths(room.git_reopened.clone()),
        ),
        _ => (Vec::new(), Vec::new()),
    }
}

/// The Seatbelt profile that replaces Codex's own sandbox: allow by default
/// (the network, the Kronn API port and every read stay open, as they are for
/// Codex's own process), no write outside the mode's roots, the data directory
/// neither read nor written. The last matching rule wins. `Err` names a path
/// that is not UTF-8 (KT-2273): Seatbelt would close another path.
pub fn codex_seatbelt_profile(
    mode: CodexMode,
    roots: &LaunchRoots,
    protected: &[PathBuf],
) -> Result<String, String> {
    nested_protected_refusal(mode, roots, protected, None)?;
    let writable = codex_writable(mode, roots);
    let mut profile = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    profile.push_str("(allow file-write*\n  (subpath \"/dev\")\n");
    for dir in &writable {
        profile.push_str(&format!("  (subpath {})\n", seatbelt_literal(dir)?));
    }
    profile.push_str(")\n");
    // KT-2451 — the last matching rule wins: each closed path after the temp
    // roots, then the launch's own roots inside it again, as on the rest of the disk.
    let closed = codex_write_closed(mode, roots, &writable);
    for path in &closed {
        profile.push_str(&format!(
            "(deny file-write* (subpath {}))\n",
            seatbelt_literal(path)?
        ));
        for dir in writable_inside(&writable, path) {
            profile.push_str(&format!(
                "(allow file-write* (subpath {}))\n",
                seatbelt_literal(dir)?
            ));
        }
    }
    profile.push_str(&trust_sandbox::seatbelt_ancestor_rules(&closed)?);
    // A `.git` created below a writable root during the turn is a repository the
    // next `git` there obeys: closed at any depth, whatever its case.
    if let (Some(room), CodexMode::WorkspaceWrite) = (&roots.room, mode) {
        let outside = with_real_paths(room.git_outside.clone());
        let mut tops = with_real_paths(vec![roots.work_dir.clone()]);
        tops.extend(with_real_paths(room.extra_writable.clone()));
        tops.retain(|dir| !outside.contains(dir));
        tops.sort();
        tops.dedup();
        for top in tops {
            profile.push_str(&format!(
                "(deny file-write* (regex #\"^{}/.+/\\.[gG][iI][tT](/.*)?$\"))\n",
                seatbelt_regex_escape(&top)?
            ));
        }
    }
    if let (Some(docs), CodexMode::ReadOnly) = (&roots.audit_docs, mode) {
        let escaped = seatbelt_regex_escape(&docs.dir)?;
        profile.push_str("(deny file-write*\n");
        for pattern in crate::core::audit_docs::seatbelt_closed_patterns(&escaped) {
            profile.push_str(&format!("  (regex #\"{pattern}\")\n"));
        }
        profile.push_str(")\n");
    }
    let read_only = codex_read_only_inside(mode, roots);
    let (sealed, reopened) = codex_git_allow_list(mode, roots);
    if !read_only.is_empty() || !sealed.is_empty() {
        profile.push_str("(deny file-write*\n");
        for dir in read_only.iter().chain(&sealed) {
            profile.push_str(&format!("  (subpath {})\n", seatbelt_literal(dir)?));
        }
        profile.push_str(")\n");
        // KT-2451 — a folder above a read-only name (`.github` above its
        // instructions) renamed would carry the name away from its rule.
        let guarded: Vec<PathBuf> = read_only.iter().chain(&sealed).cloned().collect();
        profile.push_str(&trust_sandbox::seatbelt_ancestor_rules(&guarded)?);
    }
    if !reopened.is_empty() {
        profile.push_str("(allow file-write*\n");
        for path in &reopened {
            profile.push_str(&format!("  (subpath {})\n", seatbelt_literal(path)?));
        }
        profile.push_str(")\n");
        // A closed path inside a reopened one (`objects/info`) is closed again.
        let again: Vec<&PathBuf> = read_only
            .iter()
            .filter(|dir| reopened.iter().any(|open| dir.starts_with(open)))
            .collect();
        if !again.is_empty() {
            profile.push_str("(deny file-write*\n");
            for dir in again {
                profile.push_str(&format!("  (subpath {})\n", seatbelt_literal(dir)?));
            }
            profile.push_str(")\n");
        }
    }
    // KT-2103 (N8, F8) — Codex reads the whole disk: the secret names are hidden
    // everywhere, in every launch this profile wraps (room turn, debate, workflow
    // step, probe, Quick Prompt), before the rules that hide Kronn's data and
    // the room's secrets.
    profile.push_str(&crate::agents::read_only_repos::disk_secret_seatbelt_rules());
    profile.push_str(&trust_sandbox::seatbelt_hide_rules(&codex_hidden(
        roots,
        protected,
        &writable,
        with_real_paths,
    ))?);
    if let Some(artifacts) = &roots.artifacts {
        profile.push_str(&artifacts.seatbelt_rules()?);
    }
    Ok(profile)
}

/// The `bwrap` arguments that replace Codex's own sandbox: the filesystem
/// read-only, each existing writable root bound read-write, the data directory
/// an empty tmpfs, the host network kept. Later mounts win, so the tmpfs of the
/// data directory comes last. `Err` names a path that is not UTF-8 (KT-2273).
pub fn codex_bubblewrap_args(
    mode: CodexMode,
    roots: &LaunchRoots,
    protected: &[PathBuf],
) -> Result<Vec<String>, String> {
    // A linked worktree's Git paths outside its tree stay read-only here: a name
    // Git would obey there (`config.worktree`) cannot be closed before it exists.
    // KT-2451 — every path below as it resolves, once: the depth that orders the
    // mounts is the depth `bwrap` mounts at.
    let sealed = match (&roots.room, mode) {
        (Some(room), CodexMode::WorkspaceWrite) => real_paths(room.git_sealed.clone()),
        _ => Vec::new(),
    };
    // Nothing in a linked worktree's Git paths outside its tree is meant to be
    // bound writable: a folder under one stays read-only with it.
    let writable = bound_roots(mode, roots);
    // KT-2734 — `bwrap` mounts only over what exists: a missing state file would
    // be the agent's to create.
    if let (Some(docs), CodexMode::ReadOnly) = (&roots.audit_docs, mode) {
        let state = crate::core::audit_docs::STATE_FILES.iter();
        if state.map(|name| docs.dir.join(name)).any(|p| !p.is_file()) {
            return Err(crate::core::audit_docs::Refusal::NotClosable.message());
        }
    }
    // KT-2451 — a closed path read-only again under the temp roots, the own roots
    // inside it writable again.
    let (closed, missing): (Vec<PathBuf>, Vec<PathBuf>) =
        real_paths(codex_write_closed(mode, roots, &writable))
            .into_iter()
            .filter(|path| writable.iter().any(|dir| path.starts_with(dir)))
            .partition(|path| path.exists());
    let mut inside = codex_read_only_inside(mode, roots);
    if mode == CodexMode::ReadOnly {
        inside.retain(|path| !crate::core::audit_docs::is_link(path));
    }
    let read_only: Vec<PathBuf> = real_paths(inside)
        .into_iter()
        .filter(|dir| dir.exists() && !sealed.iter().any(|git| dir.starts_with(git)))
        .collect();
    // The own `.git` read-only whole: a mount point, so it cannot be renamed or
    // replaced, and no name in it is created. Commits are made outside the turn.
    let mut rules: Vec<(PathBuf, bool)> = writable.iter().map(|dir| (dir.clone(), true)).collect();
    rules.extend(
        closed
            .iter()
            .chain(sealed.iter().filter(|dir| dir.exists()))
            .chain(&read_only)
            .map(|path| (path.clone(), false)),
    );
    // `bwrap` binds only what exists: a missing closed path the launch could
    // create (its nearest folder writable) refuses the launch.
    let missing = missing.iter().find(|path| {
        path.ancestors()
            .skip(1)
            .find(|dir| dir.exists())
            .is_some_and(|dir| writes_at(&rules, dir))
    });
    // KT-2103 (R1) — a folder that holds a closed name but is no mount point can
    // be renamed with the mount inside it, and the name created again: each
    // folder between a writable root and a closed name is bound onto itself,
    // so it is a mount point the kernel refuses to rename (EBUSY), as the rules
    // above it leave it.
    let guarded: Vec<PathBuf> = closed.iter().chain(&read_only).cloned().collect();
    let pins: Vec<(PathBuf, bool)> = pinned_ancestors(&guarded, &writable)
        .into_iter()
        .map(|dir| {
            let writes = writes_at(&rules, &dir);
            (dir, writes)
        })
        .collect();
    rules.extend(pins);
    // KT-2451 — a bind replaces whatever was mounted below it: shallow first, so
    // each folder ends as its deepest rule says, read-only where two disagree.
    rules.sort_by(|a, b| {
        (a.0.components().count(), &a.0, a.1).cmp(&(b.0.components().count(), &b.0, b.1))
    });
    rules.dedup_by(|later, first| later.0 == first.0);
    let hidden = codex_hidden(roots, protected, &writable, real_paths);
    // Each a mount point, which no rename moves.
    let mounted: Vec<PathBuf> = rules
        .iter()
        .map(|(path, _)| path.clone())
        .chain(hidden.iter().filter(|path| path.exists()).cloned())
        .collect();
    nested_protected_refusal(mode, roots, protected, Some(&mounted))?;
    if let Some(missing) = missing {
        return Err(missing_closed_refusal(missing));
    }
    // Own PID namespace and a fresh `/proc`: the host's `/proc` would let
    // `/proc/<backend pid>/root/<data dir>` walk around the tmpfs.
    let mut args: Vec<String> = [
        "--ro-bind",
        "/",
        "/",
        "--dev-bind",
        "/dev",
        "/dev",
        "--unshare-pid",
        "--proc",
        "/proc",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for (path, writes) in &rules {
        let text = sandbox_text(path)?.to_string();
        let flag = if *writes { "--bind" } else { "--ro-bind" };
        args.extend([flag.to_string(), text.clone(), text]);
    }
    args.extend(trust_sandbox::bubblewrap_hide_args(&hidden)?);
    // `bwrap` reads a bind's source on the host, under the mask or not.
    if let Some(target) = roots.worker_target.as_deref().filter(|target| {
        writable.iter().any(|dir| dir == target)
            && hidden
                .iter()
                .any(|dir| masked_around(dir, Some(target), target))
    }) {
        // This mount comes last: it must never lie over the mask of a path Kronn
        // keeps from every agent.
        if real_paths(protected.to_vec())
            .iter()
            .any(|kept| kept.starts_with(target) || target.starts_with(kept))
        {
            return Err("Codex task worker lane overlaps a path Kronn protects".into());
        }
        let text = sandbox_text(target)?.to_string();
        args.extend(["--bind".to_string(), text.clone(), text]);
    }
    if let Some(artifacts) = &roots.artifacts {
        args.extend(artifacts.bubblewrap_mounts()?);
    }
    args.extend(
        ["--share-net", "--die-with-parent", "--"]
            .into_iter()
            .map(String::from),
    );
    Ok(args)
}

/// KT-2273 — `path` as given or resolved, whichever is not UTF-8: the room's
/// early, readable refusal (the sandbox writers refuse such a path anyway).
pub(crate) fn unspelled(path: &Path) -> Option<PathBuf> {
    if path.to_str().is_none() {
        return Some(path.to_path_buf());
    }
    let real = real_path(path);
    real.to_str().is_none().then_some(real)
}

/// Whether `dir` is writable under `rules`: its deepest rule decides, read-only
/// where two at that depth disagree, read-only under none (`/` is).
fn writes_at(rules: &[(PathBuf, bool)], dir: &Path) -> bool {
    let deepest = rules
        .iter()
        .filter(|(path, _)| dir.starts_with(path))
        .map(|(path, _)| path.components().count())
        .max();
    deepest.is_some_and(|depth| {
        rules
            .iter()
            .filter(|(path, _)| dir.starts_with(path) && path.components().count() == depth)
            .all(|(_, writes)| *writes)
    })
}

/// The folders strictly between a writable root and each closed path, shallow
/// first: bound onto themselves before the closed paths' read-only mounts. A
/// link is no folder (the launch refuses a linked closed name).
fn pinned_ancestors(closed: &[PathBuf], writable: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for path in closed {
        let Some(root) = writable
            .iter()
            .filter(|root| path.starts_with(root) && path != *root)
            .max_by_key(|root| root.components().count())
        else {
            continue;
        };
        let mut at = path.parent();
        while let Some(dir) = at {
            if dir == root.as_path() || !dir.starts_with(root) {
                break;
            }
            if std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())
                && !out.iter().any(|seen| seen == dir)
            {
                out.push(dir.to_path_buf());
            }
            at = dir.parent();
        }
    }
    out.sort_by_key(|dir| (dir.components().count(), dir.clone()));
    out
}

/// `program args` behind the sandbox, or unchanged. Pure: nothing is started.
///
/// `--new-session` is dropped from the Linux arguments: the agent is its own
/// process-group leader (`setpgid` before the exec, so a cancellation takes the
/// whole tree), and `setsid` refuses a group leader. An agent has no terminal.
///
/// `Err` (KT-2273) when a path written into the profile or the arguments is not
/// UTF-8: the launch is refused, never confined at a lossy path.
pub fn wrap_launch(
    confinement: Option<&LevelConfinement>,
    sandbox: LaunchSandbox,
    roots: &LaunchRoots,
    program: String,
    args: Vec<String>,
) -> Result<(String, Vec<String>, Confined), String> {
    let Some(confinement) = confinement else {
        return Ok((
            program,
            args,
            Confined::Unchanged("vault protection is off or the host has no sandbox"),
        ));
    };
    match sandbox {
        LaunchSandbox::Own => {
            return Ok((
                program,
                args,
                Confined::Unchanged("the CLI starts a sandbox of its own"),
            ));
        }
        LaunchSandbox::Codex(mode) => {
            let Some(without) = codex_without_its_sandbox(&args) else {
                return Ok((
                    program,
                    args,
                    Confined::Unchanged("a Codex launch that is not `exec`"),
                ));
            };
            let mut wrapped = match confinement.mechanism() {
                Mechanism::Seatbelt => vec![
                    "-p".to_string(),
                    codex_seatbelt_profile(mode, roots, confinement.protected())?,
                ],
                Mechanism::Bubblewrap => {
                    codex_bubblewrap_args(mode, roots, confinement.protected())?
                }
            };
            wrapped.push(program);
            wrapped.extend(without);
            return Ok((
                confinement.mechanism().launcher().to_string(),
                wrapped,
                Confined::Replaced,
            ));
        }
        LaunchSandbox::None => {}
    }
    let (launcher, mut wrapped) = confinement.wrap(&program, &args)?;
    wrapped.retain(|arg| arg != "--new-session");
    if let Some(artifacts) = &roots.artifacts {
        close_artifacts(confinement.mechanism(), artifacts, &mut wrapped)?;
    }
    Ok((launcher, wrapped, Confined::Wrapped))
}

/// KT-1587 — the run artifacts root closed in a wrapped launch: its Seatbelt
/// profile gets the rules last, its `bwrap` mounts come before the `--` that
/// ends the options.
fn close_artifacts(
    mechanism: Mechanism,
    artifacts: &ArtifactsReach,
    wrapped: &mut Vec<String>,
) -> Result<(), String> {
    match mechanism {
        Mechanism::Seatbelt => {
            let rules = artifacts.seatbelt_rules()?;
            wrapped
                .get_mut(1)
                .ok_or_else(|| {
                    "the sandbox profile to close the run artifacts in is missing".to_string()
                })?
                .push_str(&rules);
        }
        Mechanism::Bubblewrap => {
            let end = wrapped.iter().position(|arg| arg == "--").ok_or_else(|| {
                "the `bwrap` arguments to close the run artifacts in have no `--`".to_string()
            })?;
            wrapped.splice(end..end, artifacts.bubblewrap_mounts()?);
        }
    }
    Ok(())
}

/// The confinement an agent launch gets on this host: `None` when the owner
/// turned the protection off or the host has no sandbox. Never an error.
pub fn launch_confinement() -> Option<LevelConfinement> {
    // Unit tests spawn throwaway programs (`sh`, `python`) through the real
    // spawn point, from inside whatever sandbox the machine runs them in; the
    // ones about the wrap choose with `set_test_wrap`.
    #[cfg(any(test, feature = "test-support"))]
    {
        if !test_wrap() {
            return None;
        }
    }
    trust_sandbox::confinement()
}

/// The data directory as Claude's rules name it: `Read(//abs/path/**)`, the
/// double slash being Claude's spelling of a path from the filesystem root.
/// `Err` for a path that is not UTF-8 (KT-2273): a lossy rule denies nothing.
pub(crate) fn claude_rule(tool: &str, dir: &Path) -> Result<String, String> {
    Ok(format!(
        "{tool}(/{}/**)",
        claude_rule_text(dir)?.trim_end_matches('/')
    ))
}

/// The directories to hide, as given and as resolved, when the owner kept the
/// protection on (independent of the host's sandbox: a CLI's own rule needs no
/// OS facility).
fn hidden_dirs() -> Vec<PathBuf> {
    if trust_sandbox::protect_vault_setting() {
        trust_sandbox::protected_dirs()
    } else {
        Vec::new()
    }
}

/// `permissions.deny` for every Claude launch: the Read, Edit and Write tools
/// refuse the data directory, `--dangerously-skip-permissions` included (a deny
/// rule is checked before the permission mode).
fn claude_vault_permission_deny(hidden: &[PathBuf]) -> Result<Vec<String>, String> {
    hidden
        .iter()
        .flat_map(|dir| {
            ["Read", "Edit", "Write"]
                .into_iter()
                .map(|tool| claude_rule(tool, dir))
        })
        .collect()
}

/// The Read tool's rule for a credential store (KT-1656): `Read(//abs/dir/**)`
/// for a directory, `Read(//abs/file)` for a file, which `/**` would not match.
fn claude_credential_rule(path: &Path) -> Result<String, String> {
    if path.is_dir() {
        claude_rule("Read", path)
    } else {
        Ok(format!("Read(/{})", claude_rule_text(path)?))
    }
}

/// The credential stores of the home that the **shell** of a sandboxed Claude
/// (a task worker, a read-only review) must not read (KT-1656). Nothing is
/// spared: the CLI reads its own login from outside its sandbox, and the
/// commands it runs never need it. Independent of the "protect the Kronn vault"
/// setting, which is about Kronn's own data.
fn claude_credential_stores() -> Vec<PathBuf> {
    home_credentials::hidden(None, home_credentials::Reach::Sandboxed)
}

/// What Claude's settings carry for a launch granted the run directories
/// `granted` (KT-1587): the vault rules (plus the credential stores of the home
/// when Claude's own sandbox is `sandboxed`), and the run artifacts root either
/// denied whole (no grant) or closed but for the grant (a deny beats an allow,
/// so the other run directories are named one by one).
fn claude_reach(granted: &[PathBuf], sandboxed: bool) -> Result<ClaudeReach, String> {
    claude_reach_over(
        &hidden_dirs(),
        &claude_credential_stores(),
        granted,
        sandboxed,
    )
}

/// [`claude_reach`] over the given hidden directories and credential stores.
pub(crate) fn claude_reach_over(
    hidden: &[PathBuf],
    stores: &[PathBuf],
    granted: &[PathBuf],
    sandboxed: bool,
) -> Result<ClaudeReach, String> {
    let mut permission_deny = claude_vault_permission_deny(hidden)?;
    if sandboxed {
        for path in stores {
            permission_deny.push(claude_credential_rule(path)?);
        }
    }
    let mut reach = ClaudeReach {
        permission_deny,
        sandbox_allow_read: Vec::new(),
        withheld: Vec::new(),
    };
    if let Some(artifacts) = ArtifactsReach::for_launch(granted) {
        let artifacts = artifacts.claude_reach()?;
        reach.permission_deny.extend(artifacts.permission_deny);
        reach.sandbox_allow_read = artifacts.sandbox_allow_read;
        reach.withheld = artifacts.withheld;
    }
    Ok(reach)
}

/// `permissions.deny` of a Claude whose settings enable its own sandbox: the
/// vault rules, the Read tool refused the credential stores of the home
/// (KT-1656), and the run artifacts root whole, this launch having no grant
/// (KT-1587).
pub fn claude_permission_deny() -> Result<Vec<String>, String> {
    Ok(claude_reach(&[], true)?.permission_deny)
}

/// `sandbox.filesystem.denyRead` of Claude's own sandbox (the task workers):
/// the data directory, the credential stores of the home (KT-1656) and the run
/// artifacts root (KT-1587), a granted run directory being re-opened by
/// `allowRead`.
pub fn claude_sandbox_deny_read() -> Result<Vec<String>, String> {
    claude_sandbox_deny_read_over(&hidden_dirs(), &claude_credential_stores())
}

/// [`claude_sandbox_deny_read`] over the given hidden directories and stores.
pub(crate) fn claude_sandbox_deny_read_over(
    hidden: &[PathBuf],
    stores: &[PathBuf],
) -> Result<Vec<String>, String> {
    let mut dirs: Vec<String> = hidden
        .iter()
        .chain(stores)
        .map(|dir| claude_rule_text(dir).map(std::borrow::Cow::into_owned))
        .collect::<Result<_, _>>()?;
    if let Some(artifacts) = ArtifactsReach::for_launch(&[]) {
        dirs.extend(artifacts.claude_sandbox_deny()?);
    }
    Ok(dirs)
}

/// KT-2103 — a path of Claude's sandbox settings (`denyRead`, `denyWrite`,
/// `allowWrite`), typed where it is made: a glob Kronn wrote, or a literal path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeSandboxPath {
    Glob(String),
    Literal(String),
}

impl ClaudeSandboxPath {
    /// The settings entry. A literal holding a character the CLI reads as a glob
    /// (`* ? [ ]`, Claude Code 2.1.332's `Bu`) is `{path, literal: true}` (`bKn`).
    pub fn entry(&self) -> serde_json::Value {
        match self {
            Self::Literal(path) if path.contains(['*', '?', '[', ']']) => {
                serde_json::json!({ "path": path, "literal": true })
            }
            Self::Glob(path) | Self::Literal(path) => serde_json::json!(path),
        }
    }
}

/// Settings entries in order, one per (kind, path): a literal never swallows a
/// glob of the same spelling, nor the reverse.
pub(crate) fn claude_sandbox_entries<'a>(
    paths: impl IntoIterator<Item = &'a ClaudeSandboxPath>,
) -> serde_json::Value {
    let mut entries: Vec<serde_json::Value> = Vec::new();
    for path in paths {
        let entry = path.entry();
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    serde_json::Value::Array(entries)
}

/// The `--settings` value every Claude launch without a sandbox of its own
/// carries, or `None` when the protection is off.
pub fn claude_vault_settings() -> Result<Option<String>, String> {
    let deny = claude_reach(&[], false)?.permission_deny;
    if deny.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(&serde_json::json!({ "permissions": { "deny": deny } }))
        .map(Some)
        .map_err(|error| format!("Unable to encode the Claude vault settings: {error}"))
}

/// A policy that brings its own Claude `--settings` (the read-only repositories)
/// replaces the standalone vault one: two `--settings` flags are not merged by
/// Claude, so the vault rules are folded into the policy's own document instead.
/// A policy whose own sandbox is on also gets the credential stores of the home
/// (KT-1656), whatever the vault setting says. Does nothing when there is
/// nothing to add or no policy document is present.
///
/// `granted` is the typed run artifacts grant of the policy (KT-1587): never
/// derived from `args`, which carry the prompt.
///
/// KT-2273 — `Err` when a rule cannot spell a path: `args` is left untouched
/// (it is only changed once nothing can fail) and the launch is refused.
pub fn fold_vault_into_claude_settings(
    args: &mut Vec<String>,
    granted: &[PathBuf],
) -> Result<(), String> {
    let vault = claude_vault_settings()?;
    let standalone = vault.as_ref().and_then(|vault| {
        args.windows(2)
            .position(|pair| pair[0] == "--settings" && &pair[1] == vault)
    });
    let Some(own) = args.iter().enumerate().position(|(at, arg)| {
        arg == "--settings"
            && Some(at) != standalone
            && args.get(at + 1).is_some_and(|value| value.starts_with('{'))
    }) else {
        return Ok(());
    };
    let Ok(mut settings) = serde_json::from_str::<serde_json::Value>(&args[own + 1]) else {
        return Ok(());
    };
    let sandboxed = settings["sandbox"]["enabled"] == true;
    if vault.is_none() && !sandboxed {
        return Ok(());
    }
    let push_unique = |target: &mut serde_json::Value, values: Vec<serde_json::Value>| {
        if !target.is_array() {
            *target = serde_json::json!([]);
        }
        let list = target.as_array_mut().expect("just made an array");
        for value in values {
            if !list.contains(&value) {
                list.push(value);
            }
        }
    };
    let strings = |values: Vec<String>| {
        values
            .into_iter()
            .map(serde_json::Value::from)
            .collect::<Vec<_>>()
    };
    // The protected directories are literal paths, whatever their names hold.
    let deny_read = if sandboxed {
        claude_sandbox_deny_read()?
    } else {
        Vec::new()
    };
    let literals = || {
        deny_read
            .iter()
            .map(|dir| ClaudeSandboxPath::Literal(dir.clone()).entry())
            .collect::<Vec<_>>()
    };
    let reach = claude_reach(granted, sandboxed)?;
    push_unique(
        &mut settings["permissions"]["deny"],
        strings(reach.permission_deny),
    );
    if sandboxed {
        push_unique(
            &mut settings["sandbox"]["filesystem"]["denyRead"],
            literals(),
        );
        // KT-1587 — the run directory the launch was granted.
        if !reach.sandbox_allow_read.is_empty() {
            push_unique(
                &mut settings["sandbox"]["filesystem"]["allowRead"],
                strings(reach.sandbox_allow_read),
            );
        }
        // KT-1491 — a checkout opened for editing (a `code` grant) must not reach
        // the data directory through the shell's writes either.
        push_unique(
            &mut settings["sandbox"]["filesystem"]["denyWrite"],
            literals(),
        );
    }
    args[own + 1] = settings.to_string();
    if let Some(at) = standalone {
        args.drain(at..at + 2);
    }
    // KT-1587 — a grant the rules withheld is not opened by the arguments
    // either: `--add-dir` would let the file tools read it past the denies.
    let mut at = 0;
    while at + 1 < args.len() {
        if args[at] == "--add-dir"
            && reach
                .withheld
                .iter()
                .any(|dir| Path::new(&args[at + 1]) == dir.as_path())
        {
            args.drain(at..at + 2);
        } else {
            at += 1;
        }
    }
    Ok(())
}

/// The tier of home credential stores a launch loses (KT-1656), from its real
/// trust level and not from the kind of its sandbox. Only a launch the owner
/// opened in full access, with no sandbox of its own, keeps the shared stores
/// (`~/.ssh`, `~/.aws`, `~/.config/gh`, …), as the tools of the owner's
/// terminal; every other launch (a worker, a read-only review, a restricted
/// Gemini, Kiro, Copilot, Vibe, Claude or ACP launch, a Codex `read-only` /
/// `workspace-write` one) loses them too.
pub fn launch_reach(sandbox: LaunchSandbox, full_access: bool) -> home_credentials::Reach {
    match sandbox {
        LaunchSandbox::None if full_access => home_credentials::Reach::FullAccess,
        LaunchSandbox::None | LaunchSandbox::Own | LaunchSandbox::Codex(_) => {
            home_credentials::Reach::Sandboxed
        }
    }
}

/// [`launch_confinement`] for the agent a launch starts (KT-1656): the same
/// confinement, with the credential stores of the home that agent does not own
/// hidden as well, and the shared ones according to [`launch_reach`]. The
/// agent's own store stays open: its process needs it.
///
/// The stores are hidden **whatever the "protect the vault" setting says**:
/// with it off the launch is confined to hide them only, no Kronn data. The
/// result is `None` only when the host has no sandbox, or when the setting is
/// off and there is no store to hide.
pub fn launch_confinement_for(
    family: AgentFamily,
    sandbox: LaunchSandbox,
    full_access: bool,
) -> Option<LevelConfinement> {
    #[cfg(any(test, feature = "test-support"))]
    {
        if !test_wrap() {
            return None;
        }
    }
    confinement_hiding(home_credentials::hidden(
        Some(family),
        launch_reach(sandbox, full_access),
    ))
}

/// KT-2355 — a plugin launch Kronn starts itself (a probe), whose command or
/// arguments a caller may have written: an agent launch's confinement, for a
/// process that owns no agent CLI's login and keeps the tool stores a plugin
/// may wrap (`glab`, `az`).
pub fn plugin_launch_confinement() -> Option<LevelConfinement> {
    launch_confinement_for(AgentFamily::Other, LaunchSandbox::None, true)
}

/// [`launch_confinement_for`] for a Codex room launch or audit step: the profile is what lets
/// it write, so it exists whatever the vault setting says and whether or not the
/// home holds a store to hide. `None` only when the host has no sandbox, and the
/// launch then keeps Codex's own read-only sandbox.
pub fn codex_room_confinement(
    family: AgentFamily,
    sandbox: LaunchSandbox,
    full_access: bool,
) -> Option<LevelConfinement> {
    launch_confinement_for(family, sandbox, full_access).or_else(|| {
        #[cfg(any(test, feature = "test-support"))]
        {
            if !test_wrap() {
                return None;
            }
        }
        trust_sandbox::credential_confinement()
    })
}

/// The vault confinement with `stores` hidden as well; with no vault
/// confinement (the setting is off), a confinement of the stores alone.
fn confinement_hiding(stores: Vec<PathBuf>) -> Option<LevelConfinement> {
    if stores.is_empty() {
        return trust_sandbox::confinement();
    }
    trust_sandbox::credential_confinement().map(|confinement| confinement.hiding_also(stores))
}

#[cfg(any(test, feature = "test-support"))]
static TEST_WRAP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tests opt into the real wrap of `try_spawn`. It changes every launch of the
/// process, so only a test alone in its process (`test_mode::in_own_process`, or
/// nextest) may.
#[cfg(any(test, feature = "test-support"))]
pub fn set_test_wrap(on: bool) {
    assert!(
        crate::core::test_mode::one_test_in_process(),
        "set_test_wrap outside a process of its own: run the test through test_mode::in_own_process"
    );
    TEST_WRAP.store(on, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(any(test, feature = "test-support"))]
fn test_wrap() -> bool {
    TEST_WRAP.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
#[path = "vault_guard_tests.rs"]
mod vault_guard_tests;

#[cfg(test)]
#[path = "vault_guard_reach_tests.rs"]
mod vault_guard_reach_tests;
