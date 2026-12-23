//! The environment and temporary folder of a single agent launch.
pub use crate::core::process_env::*;
#[cfg(all(test, unix, feature = "full-tests"))]
use std::ffi::OsStr;
use std::path::Path;

/// The values one agent launch adds on top of its inherited environment.
#[derive(Default, Clone, Copy)]
pub struct AgentLaunch<'a> {
    pub discussion_id: Option<&'a str>,
    pub task_worker: Option<&'a TaskWorkerBridgeContext>,
    pub room_agent: Option<&'a RoomAgentBridgeContext>,
    pub workflow_step: Option<&'a WorkflowStepBridgeContext>,
    /// The audit run this agent works for (KT-1324): everything it starts
    /// carries the run's tag, so boot can stop it after a backend stop.
    pub audit_run: Option<&'a str>,
    /// The scoped bridge token minted for this launch (layer B).
    pub bridge_token: Option<&'a str>,
    /// This agent's provider key: `(variable, value)`.
    pub api_key: Option<(&'a str, &'a str)>,
    /// KT-2487 — Claude Code starts its own sandbox, which binds Unix sockets
    /// under `TMPDIR`: a deep work directory gets a short one ([`agent_tmpdir`]).
    pub sandbox_sockets: bool,
}

impl AgentLaunch<'_> {
    /// Names a sealed agent launch keeps although they look like secrets.
    pub fn granted(&self) -> Vec<&str> {
        let mut granted = vec![BRIDGE_TOKEN_ENV, "KRONN_MCP_*"];
        if let Some((name, _)) = self.api_key {
            granted.push(name);
        }
        granted
    }
}

/// KT-2487 — the longest `TMPDIR` an agent gets. Claude Code's sandbox puts
/// its bridge sockets there, and a socket path holds 104 bytes on macOS, 108
/// on Linux: a longer one fails it ("Failed to create bridge sockets").
pub const AGENT_TMPDIR_MAX_BYTES: usize = 60;

/// The folder under which an agent whose work directory is too deep gets its
/// short temporary directory.
#[cfg(unix)]
const SHORT_TMP_BASE: &str = "/tmp";

/// The temporary directory of an agent launched in `work_dir`, created: beside
/// the project, so an agent's rename from a temp file into the work tree never
/// crosses devices (EXDEV under Docker VirtioFS). Only a launch whose sandbox
/// binds sockets there (`sandbox_sockets`) gets a private short one when that
/// path is too long for a socket (a run or lane worktree).
pub fn agent_tmpdir(work_dir: &Path, sandbox_sockets: bool) -> std::path::PathBuf {
    let beside = work_dir.join(".kronn/tmp");
    #[cfg(unix)]
    if sandbox_sockets && beside.as_os_str().len() > AGENT_TMPDIR_MAX_BYTES {
        match short_agent_tmpdir(Path::new(SHORT_TMP_BASE), work_dir, &FALLBACK_TMP) {
            Ok(short) => return short,
            Err(error) => tracing::warn!(
                "no short temporary directory for the agent in {}: {error}; its sandbox \
                 may fail to start",
                work_dir.display()
            ),
        }
    }
    // KT-2131 — made without following a link a worker planted on the way.
    #[cfg(unix)]
    let _ = crate::core::rooted_fd::Dir::open_path(work_dir, Path::new(".kronn/tmp"), true);
    #[cfg(not(unix))]
    let _ = std::fs::create_dir_all(&beside);
    beside
}

/// The folder made when `/tmp/kronn-<uid>` is refused, kept for this process.
#[cfg(unix)]
static FALLBACK_TMP: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// `<base>/kronn-<uid>/<fingerprint of work_dir>`: the user's own folder
/// (0700) keeps other users out, one folder per work directory keeps agents
/// apart as `.kronn/tmp` did. Anyone can create that name first in `/tmp`: when
/// it is not the user's own private folder, one with a random name replaces it.
#[cfg(unix)]
fn short_agent_tmpdir(
    base: &Path,
    work_dir: &Path,
    fallback: &std::sync::Mutex<Option<String>>,
) -> std::io::Result<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    // As it resolves: a sandbox matches the real path (`/tmp` is a link on macOS).
    let base = base.canonicalize()?;
    // SAFETY: geteuid has no precondition and cannot fail.
    let uid = unsafe { libc::geteuid() };
    let digest = Sha256::digest(work_dir.as_os_str().as_encoded_bytes());
    let name: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let user = format!("kronn-{uid}");
    let refused = match private_tmp_child(&base, &user, &name, uid) {
        Ok(dir) => return Ok(dir),
        Err(error) => error,
    };
    let mut kept = fallback
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(made) = kept.as_deref() {
        if let Ok(dir) = private_tmp_child(&base, made, &name, uid) {
            return Ok(dir);
        }
    }
    tracing::warn!(
        "{} cannot hold the agents' temporary files ({refused}); a private folder replaces it \
         until Kronn restarts. Remove it, or ask its owner to",
        base.join(&user).display()
    );
    let made = format!("kronn-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    crate::core::rooted_fd::Dir::open_under(&base, &[], false)?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?
        .create_new_child(&made)?;
    let dir = private_tmp_child(&base, &made, &name, uid)?;
    *kept = Some(made);
    Ok(dir)
}

/// `<base>/<folder>/<name>`, created. Owner and mode are read on the opened
/// folders themselves: their names could change between a check and its use.
#[cfg(unix)]
fn private_tmp_child(
    base: &Path,
    folder: &str,
    name: &str,
    uid: u32,
) -> std::io::Result<std::path::PathBuf> {
    let dir = base.join(folder).join(name);
    if dir.as_os_str().len() > AGENT_TMPDIR_MAX_BYTES {
        return Err(std::io::Error::other(format!(
            "{} is too long",
            dir.display()
        )));
    }
    let private = |opened: &crate::core::rooted_fd::Dir, shown: &Path| {
        let stat = opened.stat_self()?;
        if stat.owner == uid && stat.mode & 0o077 == 0 {
            return Ok(());
        }
        Err(std::io::Error::other(format!(
            "{} is not a folder only this user can open",
            shown.display()
        )))
    };
    let parent = crate::core::rooted_fd::Dir::open_under(base, &[folder], true)?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    private(&parent, &base.join(folder))?;
    private(&parent.create_child(name)?, &dir)?;
    Ok(dir)
}

/// Apply one agent launch's own values: its temporary directory
/// ([`agent_tmpdir`]), room and workflow contexts, backend URL, bridge token
/// and key. `backend_url` is resolved by the caller (WSL-aware on the direct
/// route). The caller also keeps `.kronn/tmp/` out of `git status`
/// (`mcp_scanner::ensure_local_exclude`).
pub fn apply_agent_launch(
    command: &mut std::process::Command,
    work_dir: &Path,
    launch: &AgentLaunch<'_>,
    backend_url: Option<String>,
) -> Result<(), String> {
    let agent_tmpdir = agent_tmpdir(work_dir, launch.sandbox_sockets);
    command.env("TMPDIR", &agent_tmpdir);
    command.env("TEMP", &agent_tmpdir);
    command.env("TMP", &agent_tmpdir);

    if let Some(discussion_id) = launch.discussion_id {
        command.env("KRONN_DISCUSSION_ID", discussion_id);
    }
    if let Some(url) = backend_url {
        command.env("KRONN_BACKEND_URL", url);
    }
    if let Some(context) = launch.task_worker {
        let encoded = serde_json::to_string(context)
            .map_err(|error| format!("Unable to encode task worker context: {error}"))?;
        command.env("KRONN_TASK_WORKER_CONTEXT", encoded);
        // KT-1266 — what the worker starts carries its dispatch, so it can be
        // stopped when the dispatch ends wherever it ran in the process tree.
        command.env(
            crate::core::dispatch_identity::DISPATCH_ENV,
            &context.dispatch_job_id,
        );
    }
    // KT-1324 — an audit run's agent is stopped by its run's tag at boot.
    if let (Some(run_id), None) = (launch.audit_run, launch.task_worker) {
        command.env(
            crate::core::dispatch_identity::DISPATCH_ENV,
            crate::core::dispatch_identity::audit_run_tag(run_id),
        );
    }
    // A worker's capability excludes the room and step identities.
    if launch.task_worker.is_none() {
        if let Some(context) = launch.room_agent {
            let encoded = serde_json::to_string(context)
                .map_err(|error| format!("Unable to encode room agent context: {error}"))?;
            command.env("KRONN_ROOM_AGENT_CONTEXT", encoded);
        }
        if let Some(context) = launch.workflow_step {
            let encoded = serde_json::to_string(context)
                .map_err(|error| format!("Unable to encode workflow step context: {error}"))?;
            command.env("KRONN_WORKFLOW_STEP_CONTEXT", encoded);
        }
    }
    if let Some(token) = launch.bridge_token {
        command.env(BRIDGE_TOKEN_ENV, token);
    }
    if let Some((name, value)) = launch.api_key {
        command.env(name, value);
    }
    Ok(())
}

#[cfg(all(test, unix, feature = "full-tests"))] // unix sockets, chmod mode bits and symlinks
mod agent_tmpdir_tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    /// A folder whose path stays short whatever the host's `TMPDIR`.
    fn short_base() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("k")
            .tempdir_in(SHORT_TMP_BASE)
            .unwrap()
    }

    // KT-2487 — Claude Code's sandbox binds its bridge sockets under TMPDIR:
    // in a run worktree the path passed what a socket holds, and the
    // agent's Bash never ran.
    #[test]
    fn an_agent_in_a_deep_worktree_gets_a_tmpdir_its_sandbox_sockets_fit_in() {
        let project = tempfile::tempdir().unwrap();
        let work_dir = project
            .path()
            .join(".kronn/worktrees/review-the-pull-request--0f8e2c4a-91d3-4b7e-a5c6-2d9f1e3b7a40");
        std::fs::create_dir_all(&work_dir).unwrap();
        let mut command = std::process::Command::new("claude");
        command.env_clear();
        let launch = AgentLaunch {
            sandbox_sockets: true,
            ..Default::default()
        };
        apply_agent_launch(&mut command, &work_dir, &launch, None).unwrap();
        let env: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_os_string(), value?.to_os_string())))
            .collect();
        let tmpdir = std::path::PathBuf::from(&env[OsStr::new("TMPDIR")]);
        assert_eq!(env[OsStr::new("TEMP")], tmpdir.as_os_str());
        assert_eq!(env[OsStr::new("TMP")], tmpdir.as_os_str());
        // As Claude Code names them: a prefix and a random part.
        let socket = tmpdir.join("claude-http-6f1c0b9e2d4a8f73.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket);
        assert!(listener.is_ok(), "{socket:?}: {listener:?}");
        assert!(
            tmpdir.as_os_str().len() <= AGENT_TMPDIR_MAX_BYTES,
            "{tmpdir:?}"
        );
        let meta = std::fs::symlink_metadata(&tmpdir).unwrap();
        assert!(meta.is_dir());
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        let parent = std::fs::symlink_metadata(tmpdir.parent().unwrap()).unwrap();
        assert_eq!(parent.permissions().mode() & 0o777, 0o700);
        assert_eq!(parent.uid(), meta.uid());
        // The same work directory finds the same folder at its next launch.
        assert_eq!(agent_tmpdir(&work_dir, true), tmpdir);
        drop(listener);
        std::fs::remove_dir_all(&tmpdir).unwrap();
    }

    #[test]
    fn a_short_work_dir_keeps_its_tmpdir_beside_the_project() {
        let base = short_base();
        let work_dir = base.path().join("p");
        std::fs::create_dir(&work_dir).unwrap();
        let tmpdir = agent_tmpdir(&work_dir, true);
        assert_eq!(tmpdir, work_dir.join(".kronn/tmp"));
        assert!(tmpdir.is_dir());
    }

    // An agent with no sandbox of its own keeps its temp files beside the
    // project, however deep: a rename into the work tree stays on one device
    // (a Docker bind mount would refuse it across, EXDEV).
    #[test]
    fn another_launch_in_a_deep_worktree_keeps_its_tmpdir_on_the_project_volume() {
        let project = tempfile::tempdir().unwrap();
        let work_dir = project
            .path()
            .join(".kronn/worktrees/review-the-pull-request--0f8e2c4a-91d3-4b7e-a5c6-2d9f1e3b7a40");
        std::fs::create_dir_all(&work_dir).unwrap();
        let mut command = std::process::Command::new("codex");
        command.env_clear();
        apply_agent_launch(&mut command, &work_dir, &AgentLaunch::default(), None).unwrap();
        let tmpdir = command
            .get_envs()
            .find(|(name, _)| *name == "TMPDIR")
            .and_then(|(_, value)| value)
            .map(std::path::PathBuf::from)
            .unwrap();
        assert_eq!(tmpdir, work_dir.join(".kronn/tmp"));
        let temp = tmpdir.join("report.md.partial");
        std::fs::write(&temp, "done").unwrap();
        let target = work_dir.join("report.md");
        std::fs::rename(&temp, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "done");
        assert_eq!(
            std::fs::metadata(&tmpdir).unwrap().dev(),
            std::fs::metadata(&work_dir).unwrap().dev()
        );
    }

    #[test]
    fn each_work_dir_has_a_short_tmpdir_of_its_own() {
        let base = short_base();
        let kept = std::sync::Mutex::new(None);
        let short = |work: &str| short_agent_tmpdir(base.path(), Path::new(work), &kept).unwrap();
        let first = short("/repo/.kronn/worktrees/a");
        let second = short("/repo/.kronn/worktrees/b");
        assert_ne!(first, second);
        assert_eq!(first.parent(), second.parent());
        assert_eq!(short("/repo/.kronn/worktrees/a"), first);
        assert_eq!(*kept.lock().unwrap(), None);
    }

    // The folder lies in a temp root every user writes: one that another
    // user made, opened to others, or a link planted there is never used. The
    // agent still gets a private folder its sockets fit in (KT-2596).
    #[test]
    fn a_refused_tmpdir_folder_is_replaced_by_a_private_one() {
        let base = short_base();
        let real = base.path().canonicalize().unwrap();
        let uid = unsafe { libc::geteuid() };
        let user = real.join(format!("kronn-{uid}"));
        let work = Path::new("/repo/.kronn/worktrees/a");
        let mode = |bits| std::fs::Permissions::from_mode(bits);
        let kept = std::sync::Mutex::new(None);
        let replaced = |case: &str| {
            let dir = short_agent_tmpdir(base.path(), work, &kept).unwrap();
            let parent = dir.parent().unwrap();
            assert_ne!(parent, user, "{case}");
            assert_eq!(parent.parent(), Some(real.as_path()), "{case}");
            for folder in [parent, &dir] {
                let meta = std::fs::symlink_metadata(folder).unwrap();
                assert!(meta.is_dir(), "{case}");
                assert_eq!((meta.uid(), meta.mode() & 0o777), (uid, 0o700), "{case}");
            }
            assert!(dir.as_os_str().len() <= AGENT_TMPDIR_MAX_BYTES, "{case}");
            dir
        };

        std::fs::create_dir(&user).unwrap();
        std::fs::set_permissions(&user, mode(0o755)).unwrap();
        let first = replaced("open to others");
        assert_eq!(std::fs::read_dir(&user).unwrap().count(), 0);
        assert_eq!(replaced("asked again"), first, "one folder per process");
        // Swept from the temp root while Kronn runs.
        std::fs::remove_dir_all(first.parent().unwrap()).unwrap();
        std::fs::remove_dir(&user).unwrap();

        let elsewhere = real.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &user).unwrap();
        replaced("a link");
        std::fs::remove_file(&user).unwrap();

        // The work directory's own folder, swapped for a link.
        let dir = short_agent_tmpdir(base.path(), work, &kept).unwrap();
        assert_eq!(dir.parent(), Some(user.as_path()));
        std::fs::remove_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
        replaced("a link inside");
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    // Private to its owner, but that owner is someone else.
    #[test]
    fn a_tmpdir_folder_of_another_user_is_refused() {
        let base = short_base();
        let real = base.path().canonicalize().unwrap();
        let uid = unsafe { libc::geteuid() };
        assert!(private_tmp_child(&real, "kronn-x", "a", uid).is_ok());
        std::fs::remove_dir(real.join("kronn-x/a")).unwrap();
        let refused = private_tmp_child(&real, "kronn-x", "a", uid + 1).unwrap_err();
        assert!(refused.to_string().contains("only this user"), "{refused}");
        assert!(!real.join("kronn-x/a").exists());
    }
}
