//! KT-1492 — the protection of Kronn's vault from what a trust level grants.
//!
//! A line a level approved (a Quick Exec, an Exec step), a validation a level
//! reached Docker or the host for, runs as the user on the host: it could read
//! the Kronn data directory (`kronn.db`, `encryption_key`, `recovery.key`,
//! `human-admin-secret`, `config.toml`, the TOTP seed, the backups). So
//! everything a level grants runs under an OS sandbox that closes exactly one
//! door and nothing else:
//!
//! - **no read, no write** on the data directory (and on `KRONN_BACKUP_DIR`
//!   when it is set elsewhere).
//!
//! Everything else stays open, as it is in the owner's terminal: project
//! databases, the network, **the Kronn API port** (the agents' MCP bridge and
//! the owner's Quick Exec scripts go through it; the human-only routes are
//! protected by the TOTP proof, not by the network), other repositories and
//! the credentials of third-party CLIs (`~/.aws`, `gh`). The risk panel says
//! so. (KT-1656: an *agent* launch also loses the login files of the other
//! agents, and a sandboxed one the shared credential stores of the home:
//! [`crate::core::home_credentials`].)
//!
//! KT-2295 — what a level grants also loses the container and VM runtimes
//! ([`RuntimeChannels`], [`level_confinement`]): their daemon runs outside the
//! sandbox and can mount the data directory into a container. An agent launch
//! keeps them ([`confinement`]); a project's setting reopens Docker to its
//! validations only.
//!
//! KT-2311 — on macOS every profile that hides a directory also refuses an
//! unlink on each directory above it ([`seatbelt_ancestor_rules`]): renaming
//! one would move the hidden directory to a path no rule names.
//!
//! macOS uses a Seatbelt profile (`sandbox-exec`, allow by default, one deny).
//! Linux uses bubblewrap: the data directory is replaced by an empty tmpfs and
//! the host network is kept (`--share-net`). Landlock was not used: it has no
//! way to hide a directory from a command and keep the rest of the filesystem.
//!
//! Vault protection is a setting, "Protect the Kronn vault from agents"
//! (`server.protect_vault_from_agents`, on by default). It has three states
//! ([`VaultProtection`]): **active**, **disabled** in the config (the owner's
//! choice: level-granted commands run unconfined), or **unavailable** on a host
//! with no sandbox (Windows, no `bwrap`, a container that forbids user
//! namespaces). Neither of the last two refuses a level or a command: the level
//! still needs the TOTP proof and an acknowledgement that names the missing
//! protection.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::core::child_env::ChildRoute;
use crate::core::process_probe::ProbeCommand;
use crate::core::task_worker_sandbox::{
    real_path, sandbox_text, seatbelt_literal, CommandConfinement, Mechanism,
};

static PROTECT_VAULT: AtomicBool = AtomicBool::new(true);

/// Record the "Protect the Kronn vault from agents" setting, at startup.
pub fn set_protect_vault(on: bool) {
    PROTECT_VAULT.store(on, Ordering::Relaxed);
}

/// Whether the owner wants the vault protected (the setting, not the host).
pub fn protect_vault_setting() -> bool {
    PROTECT_VAULT.load(Ordering::Relaxed)
}

/// What a level-confined command must not reach: the data directory and,
/// when it lives elsewhere, the backup directory. Each as given and as
/// resolved (Seatbelt matches real paths, bubblewrap mounts by path).
pub fn protected_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(dir) = crate::core::data_dir::config_dir() {
        dirs.push(dir);
    }
    dirs.extend(backup_dir_of(crate::core::child_env::var_os(
        "KRONN_BACKUP_DIR",
    )));
    protected_from(dirs)
}

/// The backup directory a `KRONN_BACKUP_DIR` value names. KT-2273: read as
/// bytes, so one that is not UTF-8 is protected (and refused by the writers),
/// never skipped.
fn backup_dir_of(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let dir = value.filter(|dir| !dir.as_encoded_bytes().trim_ascii().is_empty())?;
    Some(std::path::absolute(&dir).unwrap_or_else(|_| PathBuf::from(dir)))
}

fn protected_from(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = dirs
        .into_iter()
        .flat_map(|dir| {
            // `real_path` stops at a `..` under a missing folder: normalized too.
            let lexical = lexical_normalize(&dir);
            [real_path(&dir), real_path(&lexical), lexical, dir]
        })
        .collect();
    all.sort();
    all.dedup();
    all
}

/// The Seatbelt profile: allow by default, deny the data directory. The last
/// matching rule wins, so the deny comes last. The network is not touched.
pub fn seatbelt_profile(protected: &[PathBuf]) -> Result<String, String> {
    let mut profile = String::from("(version 1)\n(allow default)\n");
    profile.push_str(&seatbelt_hide_rules(protected)?);
    Ok(profile)
}

/// [`seatbelt_profile`] with the runtime channels closed too (KT-2295).
pub fn seatbelt_profile_closing(
    protected: &[PathBuf],
    runtimes: &RuntimeChannels,
) -> Result<String, String> {
    let mut profile = seatbelt_profile(protected)?;
    profile.push_str(&seatbelt_runtime_rules(runtimes)?);
    Ok(profile)
}

/// The `bwrap` arguments: the host filesystem as it is, each existing
/// protected directory replaced by an empty tmpfs (what a command writes there
/// dies with it), and the host network kept.
///
/// The command gets its own PID namespace and a fresh `/proc`: without them the
/// host's `/proc` stays mounted, and `/proc/<backend pid>/root/<data dir>/…`
/// walks around the tmpfs (same uid, so the kernel allows it).
pub fn bubblewrap_args(protected: &[PathBuf]) -> Result<Vec<String>, String> {
    bubblewrap_args_closing(protected, &RuntimeChannels::default())
}

/// [`bubblewrap_args`] with the runtime channels masked too (KT-2295), after
/// the data directory and before the namespace flags.
pub fn bubblewrap_args_closing(
    protected: &[PathBuf],
    runtimes: &RuntimeChannels,
) -> Result<Vec<String>, String> {
    let mut args: Vec<String> = [
        "--bind",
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
    args.extend(bubblewrap_hide_args(protected)?);
    args.extend(bubblewrap_runtime_args(runtimes)?);
    args.extend(
        ["--share-net", "--die-with-parent", "--new-session", "--"]
            .into_iter()
            .map(String::from),
    );
    Ok(args)
}

/// Where bubblewrap mounts the empty tmpfs: each existing protected directory
/// **resolved**, once. `/` is bind-mounted, so a tmpfs over a symlinked alias
/// (a linked `$HOME`, a `KRONN_DATA_DIR` through a link) would leave the real
/// directory readable through its canonical path. A directory that does not
/// exist holds nothing to read and is left out.
pub(crate) fn bubblewrap_mount_points(protected: &[PathBuf]) -> Result<Vec<String>, String> {
    let mut points: Vec<String> = protected
        .iter()
        .map(|dir| real_path(dir))
        .filter(|dir| dir.is_dir())
        .map(|dir| sandbox_text(&dir).map(str::to_string))
        .collect::<Result<_, _>>()?;
    points.sort();
    points.dedup();
    Ok(points)
}

/// Where bubblewrap masks a protected **file** (KT-1656: `~/.npmrc`,
/// `~/.claude.json`): each existing one resolved, once. A tmpfs only covers a
/// directory; a file is bound over with `/dev/null`.
pub(crate) fn bubblewrap_file_mask_points(protected: &[PathBuf]) -> Result<Vec<String>, String> {
    let mut points: Vec<String> = protected
        .iter()
        .map(|path| real_path(path))
        .filter(|path| path.exists() && !path.is_dir())
        .map(|path| sandbox_text(&path).map(str::to_string))
        .collect::<Result<_, _>>()?;
    points.sort();
    points.dedup();
    Ok(points)
}

/// The `bwrap` mounts that hide `protected`: an empty tmpfs over each
/// directory, `/dev/null` over each file. Emitted after every bind so the mask
/// stays on top, and where `/dev` is already mounted.
pub(crate) fn bubblewrap_hide_args(protected: &[PathBuf]) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    for dir in bubblewrap_mount_points(protected)? {
        args.extend(["--tmpfs".to_string(), dir]);
    }
    for file in bubblewrap_file_mask_points(protected)? {
        args.extend(["--ro-bind".to_string(), "/dev/null".to_string(), file]);
    }
    Ok(args)
}

/// The Seatbelt deny rules of the protected directories alone, appended to a
/// stricter profile (a Docker validation keeps its worker sandbox and also
/// loses the data directory).
pub(crate) fn seatbelt_hide_rules(protected: &[PathBuf]) -> Result<String, String> {
    if protected.is_empty() {
        return Ok(String::new());
    }
    let mut rules = String::from("(deny file-read* file-write*\n");
    for dir in protected {
        rules.push_str(&format!("  (subpath {})\n", seatbelt_literal(dir)?));
    }
    rules.push_str(")\n");
    rules.push_str(&seatbelt_ancestor_rules(protected)?);
    Ok(rules)
}

/// KT-2311 — every directory above `paths`, as given and as resolved, `/`
/// excepted, once each.
pub(crate) fn ancestors_of(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut above: Vec<PathBuf> = paths
        .iter()
        .flat_map(|path| [path.clone(), real_path(path)])
        .flat_map(|path| {
            path.ancestors()
                .skip(1)
                .map(Path::to_path_buf)
                .collect::<Vec<_>>()
        })
        .filter(|dir| dir.parent().is_some())
        .collect();
    above.sort();
    above.dedup();
    above
}

/// The Seatbelt operations [`seatbelt_ancestor_rules`] denies.
pub const ANCESTOR_OPERATIONS: &[&str] = &["file-write-unlink", "file-clone"];

/// KT-2311 — an unlink and a clone deny on each directory above `paths`.
/// Seatbelt matches paths, so renaming or swapping one would move what they
/// close to a path no rule names, and an APFS clone of one copies them out
/// whole; a chmod, a touch, a `mkdir -p` and any file inside still work.
pub(crate) fn seatbelt_ancestor_rules(paths: &[PathBuf]) -> Result<String, String> {
    let ancestors = ancestors_of(paths);
    if ancestors.is_empty() {
        return Ok(String::new());
    }
    let mut rules = format!("(deny {}\n", ANCESTOR_OPERATIONS.join(" "));
    for dir in ancestors {
        rules.push_str(&format!("  (literal {})\n", seatbelt_literal(&dir)?));
    }
    rules.push_str(")\n");
    Ok(rules)
}

/// KT-2295 — the ways to a container or VM runtime that a path can close: a
/// daemon socket (the daemon runs outside the sandbox and mounts any host path
/// into a container), the ssh keys of a VM that mounts the home, and a
/// Kubernetes cluster's credentials (a hostPath pod mounts the host too). Each
/// as given and as resolved. A `tcp://` daemon is not a path: it stays
/// reachable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeChannels {
    /// A daemon socket, a VM's ssh key or a kubeconfig, closed by name.
    pub files: Vec<PathBuf>,
    /// A directory of runtime sockets or keys, closed whole: on macOS a socket
    /// made after the sandbox started is in it too.
    pub dirs: Vec<PathBuf>,
    /// Read but never written: the docker contexts and Podman's configs, which
    /// this list is read from.
    pub read_only: Vec<PathBuf>,
}

impl RuntimeChannels {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.dirs.is_empty() && self.read_only.is_empty()
    }

    fn all(&self) -> Vec<PathBuf> {
        self.files
            .iter()
            .chain(&self.dirs)
            .chain(&self.read_only)
            .cloned()
            .collect()
    }
}

/// Where this host's runtimes keep their channels, as this process sees it.
/// A variable that moves a store adds a place: the default stays, since a
/// command may run without the variable.
#[derive(Debug, Clone, Default)]
pub struct RuntimeHost {
    pub home: Option<PathBuf>,
    pub docker_host: Option<std::ffi::OsString>,
    pub container_host: Option<std::ffi::OsString>,
    /// `DOCKER_CONFIG`, read with `~/.docker`.
    pub docker_config: Option<PathBuf>,
    pub tmp_dir: Option<PathBuf>,
    pub xdg_runtime_dir: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub colima_home: Option<PathBuf>,
    pub lima_home: Option<PathBuf>,
    /// Every file `KUBECONFIG` lists.
    pub kubeconfig: Vec<PathBuf>,
    /// The login name: VirtualBox keeps its sockets in `/tmp/.vbox-<user>-ipc`.
    pub user: Option<std::ffi::OsString>,
    /// Linux: `/run/user/<euid>`, where rootless runtimes live when this
    /// process has no `XDG_RUNTIME_DIR`.
    pub user_run_dir: Option<PathBuf>,
}

impl RuntimeHost {
    pub(crate) fn of_this_process() -> Self {
        Self::of_variables(|name| crate::core::child_env::var_os(name))
    }

    /// The host as the variables `var` reads describe it. KT-2273: each value
    /// is kept as bytes, so one that is not UTF-8 reaches the writers, which
    /// refuse it, instead of being dropped with the channel it names.
    pub(crate) fn of_variables(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Self {
        let text = |name: &str| {
            var(name).filter(|value| !value.as_encoded_bytes().trim_ascii().is_empty())
        };
        let path = |name: &str| text(name).and_then(|value| absolute_path(&value));
        let kubeconfig = text("KUBECONFIG")
            .map(|list| {
                std::env::split_paths(&list)
                    .filter_map(|path| absolute_path(path.as_os_str()))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            home: host_home(),
            docker_host: text("DOCKER_HOST"),
            container_host: text("CONTAINER_HOST"),
            docker_config: path("DOCKER_CONFIG"),
            tmp_dir: Some(path("TMPDIR").unwrap_or_else(std::env::temp_dir)),
            xdg_runtime_dir: path("XDG_RUNTIME_DIR"),
            xdg_data_home: path("XDG_DATA_HOME"),
            xdg_config_home: path("XDG_CONFIG_HOME"),
            colima_home: path("COLIMA_HOME"),
            lima_home: path("LIMA_HOME"),
            kubeconfig,
            user: text("USER").or_else(|| text("LOGNAME")),
            user_run_dir: user_run_dir(),
        }
    }
}

#[cfg(target_os = "linux")]
fn user_run_dir() -> Option<PathBuf> {
    // SAFETY: geteuid has no precondition and cannot fail.
    Some(PathBuf::from(format!("/run/user/{}", unsafe {
        libc::geteuid()
    })))
}

#[cfg(not(target_os = "linux"))]
fn user_run_dir() -> Option<PathBuf> {
    None
}

/// `value` as an absolute path, lexically normalized. A relative path is
/// relative to a working directory not known here; a NUL cannot be passed on.
/// KT-2273: a line break or bytes that are not UTF-8 are kept, so the writers
/// refuse the launch (Seatbelt) or mask the path as it is (`bwrap`), instead of
/// leaving what it names open.
fn absolute_path(value: &std::ffi::OsStr) -> Option<PathBuf> {
    if value.as_encoded_bytes().contains(&0) {
        return None;
    }
    let path = Path::new(value);
    path.is_absolute().then(|| lexical_normalize(path))
}

/// A socket, key or file named by a variable, a config or the disk: absolute,
/// and not `/` nor an existing directory (a planted `unix:///Users/<u>` must
/// not close the home).
fn named_file(value: impl AsRef<std::ffi::OsStr>) -> Option<PathBuf> {
    absolute_path(value.as_ref()).filter(|path| path.parent().is_some() && !path.is_dir())
}

/// The system daemons' sockets, at their fixed paths: Docker, Multipass, LXD,
/// Incus, libvirt.
const SYSTEM_RUNTIME_SOCKETS: &[&str] = &[
    "/var/run/docker.sock",
    "/run/docker.sock",
    "/var/run/multipass_socket",
    "/var/snap/multipass/common/multipass_socket",
    "/var/snap/lxd/common/lxd/unix.socket",
    "/var/lib/lxd/unix.socket",
    "/var/lib/incus/unix.socket",
    "/var/run/libvirt/libvirt-sock",
];
/// Podman, containerd and Docker's runtime state, Podman's machine sockets in
/// `/tmp`, Finch's VM and microk8s' credentials.
const SYSTEM_RUNTIME_DIRS: &[&str] = &[
    "/run/podman",
    "/var/run/podman",
    "/run/containerd",
    "/var/run/containerd",
    "/run/docker",
    "/tmp/podman",
    "/Applications/Finch/lima/data",
    "/var/snap/microk8s/current/credentials",
];
/// Under the home: OrbStack, Docker Desktop (macOS and Linux), Colima and Lima
/// (sockets, ssh control sockets and keys), Rancher Desktop, Kubernetes.
const HOME_RUNTIME_DIRS: &[&str] = &[
    ".orbstack/run",
    ".orbstack/ssh",
    ".docker/run",
    ".docker/desktop",
    "Library/Containers/com.docker.docker/Data",
    "Library/Group Containers/group.com.docker",
    "Library/Group Containers/HUAQ24HBR6.dev.orbstack",
    ".colima",
    ".lima",
    ".rd",
    "Library/Application Support/rancher-desktop/lima",
    ".kube",
    ".minikube",
];
/// Podman 4's default machine key.
const HOME_RUNTIME_FILES: &[&str] = &[".ssh/podman-machine-default"];
/// Folders whose links point at a runtime's socket elsewhere.
const HOME_LINKED_SOCKET_DIRS: &[&str] = &[".docker/run", ".orbstack/run", ".rd"];
/// The names those links usually have, read even when a folder overflows.
const LINKED_SOCKET_NAMES: &[&str] = &["docker.sock", "docker-cli.sock", "podman.sock"];
/// Under `XDG_RUNTIME_DIR`: rootless Podman, Docker, containerd and libvirt.
const USER_RUNTIME_DIRS: &[&str] = &["podman", "docker", "containerd-rootless", "libvirt"];
/// The entries a runtime's config folder is read for, at most.
const RUNTIME_SCAN_ENTRIES_MAX: usize = 1024;
/// The size of a runtime's config file read, at most.
const RUNTIME_CONFIG_BYTES_MAX: u64 = 64 * 1024;

/// The runtime channels of this host ([`runtime_channels_of`]).
pub fn runtime_channels() -> RuntimeChannels {
    runtime_channels_of(&RuntimeHost::of_this_process())
}

/// The runtime channels of `host`: `DOCKER_HOST` and `CONTAINER_HOST` when
/// they name a Unix socket, the socket of every docker context, the system
/// daemons' fixed paths, the runtimes and Kubernetes credentials of the home,
/// the podman machines' keys and sockets and, under the user's runtime
/// directory, the rootless runtimes.
pub(crate) fn runtime_channels_of(host: &RuntimeHost) -> RuntimeChannels {
    let mut files: Vec<PathBuf> = SYSTEM_RUNTIME_SOCKETS.iter().map(PathBuf::from).collect();
    let mut dirs: Vec<PathBuf> = SYSTEM_RUNTIME_DIRS.iter().map(PathBuf::from).collect();
    let mut read_only = Vec::new();
    for endpoint in [&host.docker_host, &host.container_host]
        .into_iter()
        .flatten()
    {
        files.extend(unix_socket_of(endpoint.as_os_str()));
    }
    let home = host.home.as_deref();
    // A variable never moves a store onto the home or above it.
    let moved = |path: &&PathBuf| {
        path.parent().is_some() && !home.is_some_and(|home| home.starts_with(path))
    };
    let with_default = |default: &str, moved_to: &Option<PathBuf>| -> Vec<PathBuf> {
        home.map(|home| home.join(default))
            .into_iter()
            .chain(moved_to.iter().filter(moved).cloned())
            .collect()
    };
    for config in with_default(".docker", &host.docker_config) {
        let contexts = config.join("contexts");
        match docker_context_sockets(&contexts) {
            Some(sockets) => files.extend(sockets),
            // Fails closed: what it could not read may name a socket.
            None => dirs.push(config.clone()),
        }
        read_only.push(contexts);
    }
    for config in with_default(".config", &host.xdg_config_home) {
        dirs.push(config.join("colima"));
        read_only.push(config.join("containers"));
        match podman_machine_channels(&config, home) {
            Some(found) => files.extend(found),
            None => {
                dirs.push(config.join("containers"));
                dirs.extend(home.map(|home| home.join(".ssh")));
            }
        }
    }
    for data in with_default(".local/share", &host.xdg_data_home) {
        dirs.push(data.join("containers/podman/machine"));
        dirs.push(data.join("rancher-desktop/lima"));
    }
    if let Some(home) = home {
        dirs.extend(HOME_RUNTIME_DIRS.iter().map(|dir| home.join(dir)));
        files.extend(HOME_RUNTIME_FILES.iter().map(|file| home.join(file)));
        for dir in HOME_LINKED_SOCKET_DIRS {
            files.extend(link_targets(&home.join(dir)));
        }
    }
    dirs.extend(
        [&host.colima_home, &host.lima_home]
            .into_iter()
            .flatten()
            .filter(moved)
            .cloned(),
    );
    files.extend(
        host.kubeconfig
            .iter()
            .filter(moved)
            .filter(|path| !path.is_dir())
            .cloned(),
    );
    if let Some(tmp) = &host.tmp_dir {
        dirs.push(tmp.join("podman"));
    }
    let users = host
        .user
        .clone()
        .into_iter()
        .chain(home.and_then(Path::file_name).map(ToOwned::to_owned));
    // A `/` would name another folder; a line break reaches the writers, which
    // refuse it (KT-2273).
    for user in users.filter(|user| {
        let bytes = user.as_encoded_bytes();
        !bytes.is_empty() && !bytes.iter().any(|byte| matches!(byte, b'/' | b'\0'))
    }) {
        // KT-2273: the name as it is, never a lossy decoy.
        let mut dir = std::ffi::OsString::from("/tmp/.vbox-");
        dir.push(&user);
        dir.push("-ipc");
        dirs.push(PathBuf::from(dir));
    }
    for runtime in [&host.xdg_runtime_dir, &host.user_run_dir]
        .into_iter()
        .flatten()
    {
        files.push(runtime.join("docker.sock"));
        dirs.extend(USER_RUNTIME_DIRS.iter().map(|dir| runtime.join(dir)));
    }
    RuntimeChannels {
        files: protected_from(files),
        dirs: protected_from(dirs),
        read_only: protected_from(read_only),
    }
}

/// The socket a `unix:` endpoint names (`unix:///path`, or Podman's
/// `unix:/path`, in any case); `tcp://`, `ssh://` and the rest name none.
fn unix_socket_of(endpoint: impl AsRef<std::ffi::OsStr>) -> Option<PathBuf> {
    let bytes = endpoint.as_ref().as_encoded_bytes().trim_ascii();
    if !bytes.get(..5)?.eq_ignore_ascii_case(b"unix:") {
        return None;
    }
    let rest = &bytes[5..];
    let rest = rest.strip_prefix(b"//").unwrap_or(rest);
    // SAFETY: `rest` is an `as_encoded_bytes` slice cut only next to ASCII bytes.
    named_file(unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(rest) })
}

/// The entries of `dir`: none when it does not exist, `None` when it holds
/// more than [`RUNTIME_SCAN_ENTRIES_MAX`] or cannot be read whole (a `chmod
/// 000`, a file in its place would otherwise hide what it names).
fn bounded_entries(dir: &Path) -> Option<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut found = Vec::new();
    for entry in entries {
        found.push(entry.ok()?.path());
        if found.len() > RUNTIME_SCAN_ENTRIES_MAX {
            return None;
        }
    }
    Some(found)
}

/// A runtime's config file, opened without following a link in its last
/// component nor blocking on a FIFO. `Ok(None)` when there is none, `Err` when
/// it is not a plain file of at most [`RUNTIME_CONFIG_BYTES_MAX`]: a command
/// may have written it, to hang or blind this scan.
fn read_small_config(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    match file.metadata() {
        Ok(meta) if meta.is_file() && meta.len() <= RUNTIME_CONFIG_BYTES_MAX => {}
        _ => return Err(()),
    }
    let mut bytes = Vec::new();
    file.take(RUNTIME_CONFIG_BYTES_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > RUNTIME_CONFIG_BYTES_MAX {
        return Err(());
    }
    Ok(Some(bytes))
}

/// The Unix sockets the docker contexts under `contexts` point at
/// (`meta/*/meta.json`, `Endpoints.docker.Host`). `None` when the folder holds
/// more entries than a docker config does, or a context that is not a small
/// plain file: the caller then closes the whole config.
fn docker_context_sockets(contexts: &Path) -> Option<Vec<PathBuf>> {
    let mut sockets = Vec::new();
    for context in bounded_entries(&contexts.join("meta"))? {
        if !context.is_dir() {
            continue;
        }
        let Some(bytes) = read_small_config(&context.join("meta.json")).ok()? else {
            continue;
        };
        let host = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|meta| {
                meta.pointer("/Endpoints/docker/Host")
                    .and_then(serde_json::Value::as_str)
                    .and_then(unix_socket_of)
            });
        sockets.extend(host);
    }
    Some(sockets)
}

/// The ssh keys and sockets Podman names under the config folder `config`:
/// each machine's `IdentityPath` (`containers/podman/machine/*/*.json`) and
/// `~/.ssh/<machine>`, where Podman 4 puts it, then each connection's
/// `Identity` and `unix:` URI (`containers/podman-connections.json`). `None`
/// as for [`docker_context_sockets`].
fn podman_machine_channels(config: &Path, home: Option<&Path>) -> Option<Vec<PathBuf>> {
    use serde_json::Value;
    let podman = config.join("containers");
    let mut found = Vec::new();
    let mut read = 0;
    for provider in bounded_entries(&podman.join("podman/machine"))? {
        if !provider.is_dir() {
            continue;
        }
        for machine in bounded_entries(&provider)? {
            read += 1;
            if read > RUNTIME_SCAN_ENTRIES_MAX {
                return None;
            }
            if machine.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let name = machine.file_stem().map(Path::new);
            if let (Some(home), Some(name)) = (home, name) {
                if matches!(
                    name.components().next(),
                    Some(std::path::Component::Normal(_))
                ) && name.components().count() == 1
                {
                    found.extend(named_file(home.join(".ssh").join(name)));
                }
            }
            let Some(bytes) = read_small_config(&machine).ok()? else {
                continue;
            };
            if let Ok(json) = serde_json::from_slice::<Value>(&bytes) {
                for pointer in ["/IdentityPath", "/SSH/IdentityPath"] {
                    found.extend(
                        json.pointer(pointer)
                            .and_then(Value::as_str)
                            .and_then(named_file),
                    );
                }
            }
        }
    }
    if let Some(bytes) = read_small_config(&podman.join("podman-connections.json")).ok()? {
        // An unreadable list or a long one could hide a connection: fails closed.
        let json = if bytes.trim_ascii().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice::<Value>(&bytes).ok()?
        };
        let connections = json
            .pointer("/Connection/Connections")
            .and_then(Value::as_object);
        if connections.is_some_and(|all| all.len() > RUNTIME_SCAN_ENTRIES_MAX) {
            return None;
        }
        for connection in connections.into_iter().flat_map(|all| all.values()) {
            found.extend(
                connection
                    .get("Identity")
                    .and_then(Value::as_str)
                    .and_then(named_file),
            );
            found.extend(
                connection
                    .get("URI")
                    .and_then(Value::as_str)
                    .and_then(unix_socket_of),
            );
        }
    }
    Some(found)
}

/// Where the links directly in `dir` point, when not at a directory: a
/// runtime's socket linked from a folder this list closes to one it does not.
fn link_targets(dir: &Path) -> Vec<PathBuf> {
    let links = bounded_entries(dir).unwrap_or_else(|| {
        LINKED_SOCKET_NAMES
            .iter()
            .map(|name| dir.join(name))
            .collect()
    });
    links
        .into_iter()
        .filter_map(|link| std::fs::read_link(&link).ok())
        .filter_map(|target| named_file(dir.join(target)))
        .collect()
}

/// The Seatbelt rules that close `runtimes` (KT-2295), appended after every
/// allow. Seatbelt matches a socket by its resolved path, so a rename of the
/// socket or of a directory above it would reach the daemon by a path no rule
/// names: the file deny refuses the first, the unlink deny on each parent the
/// second. Unlink alone also refuses a swap, and leaves chmod, mkdir and touch.
pub(crate) fn seatbelt_runtime_rules(runtimes: &RuntimeChannels) -> Result<String, String> {
    let mut rules = String::new();
    // An empty deny would close every connection: each block only with entries.
    if !runtimes.files.is_empty() || !runtimes.dirs.is_empty() {
        rules.push_str("(deny network-outbound\n");
        for file in &runtimes.files {
            rules.push_str(&format!(
                "  (remote unix-socket (path-literal {}))\n",
                seatbelt_literal(file)?
            ));
        }
        for dir in &runtimes.dirs {
            rules.push_str(&format!(
                "  (remote unix-socket (subpath {}))\n",
                seatbelt_literal(dir)?
            ));
        }
        rules.push_str(")\n(deny file-read* file-write*\n");
        for file in &runtimes.files {
            rules.push_str(&format!("  (literal {})\n", seatbelt_literal(file)?));
        }
        for dir in &runtimes.dirs {
            rules.push_str(&format!("  (subpath {})\n", seatbelt_literal(dir)?));
        }
        rules.push_str(")\n");
    }
    if !runtimes.read_only.is_empty() {
        rules.push_str("(deny file-write*\n");
        for dir in &runtimes.read_only {
            rules.push_str(&format!("  (subpath {})\n", seatbelt_literal(dir)?));
        }
        rules.push_str(")\n");
    }
    rules.push_str(&seatbelt_ancestor_rules(&runtimes.all())?);
    Ok(rules)
}

/// The `bwrap` mounts that close `runtimes` (KT-2295): each existing
/// read-only folder bound back read-only, then `/dev/null` over each existing
/// socket or key and an empty tmpfs over each existing directory, each
/// resolved. A file inside a masked directory is already gone.
pub(crate) fn bubblewrap_runtime_args(runtimes: &RuntimeChannels) -> Result<Vec<String>, String> {
    let dirs = bubblewrap_mount_points(&runtimes.dirs)?;
    let files: Vec<PathBuf> = runtimes
        .files
        .iter()
        .filter(|file| {
            let real = real_path(file);
            !dirs.iter().any(|dir| real.starts_with(dir))
        })
        .cloned()
        .collect();
    let mut args = Vec::new();
    // First: a mask over a folder that holds one stays on top.
    for dir in bubblewrap_mount_points(&runtimes.read_only)? {
        args.extend(["--ro-bind".to_string(), dir.clone(), dir]);
    }
    for dir in dirs {
        args.extend(["--tmpfs".to_string(), dir]);
    }
    for file in bubblewrap_file_mask_points(&files)? {
        args.extend(["--ro-bind".to_string(), "/dev/null".to_string(), file]);
    }
    Ok(args)
}

/// Whether an argument names the data directory or a directory containing it:
/// a Docker volume (`-v ~/.config:/x`, `-v /:/host`) would hand the daemon's
/// root view of it to a container. Every source is expanded the way a shell
/// would (`~`, `$HOME`, `${VAR}`), a relative one is joined to `cwd` (the
/// validation's directory, not the backend's), and each is compared as written
/// **and** with its symlinks resolved (a worktree link to the data directory
/// is the data directory). Best effort on the argv Kronn sees; the daemon
/// itself is root and cannot be confined from here, so a script, a compose
/// file or any program that runs `docker` itself is out of its reach.
pub fn argv_reaches_protected(
    argv: &[String],
    protected: &[PathBuf],
    cwd: &Path,
) -> Option<String> {
    argv_reaches_protected_from(argv, protected, cwd, host_home().as_deref())
}

/// [`argv_reaches_protected`] with the home directory given.
pub(crate) fn argv_reaches_protected_from(
    argv: &[String],
    protected: &[PathBuf],
    cwd: &Path,
    home: Option<&Path>,
) -> Option<String> {
    for arg in argv {
        for part in arg
            .split([':', '=', ','])
            .flat_map(unglue_short_flag)
            .filter(|part| !part.is_empty())
        {
            for candidate in source_candidates(part, cwd, home) {
                if protected
                    .iter()
                    .any(|dir| names_or_contains(&candidate, dir))
                {
                    return Some(arg.clone());
                }
            }
        }
    }
    None
}

/// One fragment of an argument, quotes trimmed, as every value it can carry:
/// Docker reads `-v/Users/x/.kronn:/c` and `-v~/.kronn:/c` as the volume flag
/// followed by its value, and a group of short flags (`-itv/Users/x/.kronn:/c`,
/// `-dv~/.kronn:/c`) as each letter in turn, the last one taking the value. So
/// every suffix that starts after one of the leading flag letters is a possible
/// source. A long flag (`--volume`, `--mount`) is a name, not a source: its
/// value comes after the `=` or in the next argument.
fn unglue_short_flag(part: &str) -> Vec<&str> {
    fn unquote(text: &str) -> &str {
        text.trim().trim_matches(|c| c == '"' || c == '\'')
    }
    let part = unquote(part);
    if part.starts_with("--") {
        return Vec::new();
    }
    let Some(flag) = part.strip_prefix('-') else {
        return vec![part];
    };
    let letters = flag
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    // Letters are ASCII, so a byte offset is a char offset up to `letters`.
    let first = usize::from(letters > 0);
    (first..=letters)
        .filter(|at| flag.is_char_boundary(*at))
        .map(|at| unquote(&flag[at..]))
        .collect()
}

pub fn host_home() -> Option<PathBuf> {
    directories::BaseDirs::new()
        .map(|dirs| dirs.home_dir().to_path_buf())
        .or_else(|| crate::core::child_env::var("HOME").ok().map(PathBuf::from))
}

/// The absolute forms a mount source can take: expanded, joined to `cwd` when
/// relative, then as written, lexically normalized and with symlinks resolved.
/// A bare word (an image, a flag value) is only a source when it names
/// something that exists under `cwd`.
fn source_candidates(part: &str, cwd: &Path, home: Option<&Path>) -> Vec<String> {
    let expanded = expand_shell_word(part, home);
    let path = Path::new(&expanded);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else if expanded.starts_with('.') || cwd.join(&expanded).symlink_metadata().is_ok() {
        cwd.join(&expanded)
    } else {
        return Vec::new();
    };
    let normalized = lexical_normalize(&path);
    let mut forms: Vec<String> = [
        path.clone(),
        normalized.clone(),
        real_path(&path),
        real_path(&normalized),
    ]
    .iter()
    .map(|form| {
        let text = form.to_string_lossy();
        let trimmed = text.trim_end_matches('/');
        if trimmed.is_empty() { "/" } else { trimmed }.to_string()
    })
    .collect();
    forms.sort();
    forms.dedup();
    forms
}

/// `~`, `~/x`, `$HOME`, `${HOME}` and any other `$VAR` / `${VAR}` the process
/// environment defines; a variable that is not defined is left as written.
fn expand_shell_word(word: &str, home: Option<&Path>) -> String {
    let lookup = |name: &str| -> Option<String> {
        if name == "HOME" {
            if let Some(home) = home {
                return Some(home.to_string_lossy().into_owned());
            }
        }
        crate::core::child_env::var(name).ok()
    };
    let word = match home {
        Some(home) if word == "~" => return home.to_string_lossy().into_owned(),
        Some(home) if word.starts_with("~/") => {
            format!("{}{}", home.to_string_lossy(), &word[1..])
        }
        _ => word.to_string(),
    };
    let mut out = String::new();
    let mut rest = word.as_str();
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let (name, after) = if let Some(braced) = tail.strip_prefix('{') {
            match braced.find('}') {
                Some(end) => (&braced[..end], &braced[end + 1..]),
                None => ("", tail),
            }
        } else {
            let end = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(tail.len());
            (&tail[..end], &tail[end..])
        };
        match name.chars().next() {
            Some(first) if !first.is_ascii_digit() => match lookup(name) {
                Some(value) => out.push_str(&value),
                None => {
                    out.push('$');
                    out.push_str(name);
                }
            },
            _ => out.push('$'),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `.` and `..` folded out of a path without touching the disk.
fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `source` is `dir`, a parent of it (`/` included) or something inside it.
fn names_or_contains(source: &str, dir: &Path) -> bool {
    let dir_text = dir.to_string_lossy();
    source == "/"
        || dir_text == source
        || dir_text.starts_with(&format!("{source}/"))
        || source.starts_with(&format!("{dir_text}/"))
}

/// Whether the vault is protected from what a level grants, on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultProtection {
    /// Level-granted commands run under the sandbox.
    Active,
    /// The owner turned "Protect the Kronn vault from agents" off in the config.
    Disabled,
    /// The host has no sandbox it can apply; the reason says which.
    Unavailable(String),
}

impl VaultProtection {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }

    /// The sentence the panel, the level control and the acknowledgement use to
    /// name the missing protection; `None` when the vault is protected.
    pub fn missing(&self) -> Option<String> {
        match self {
            Self::Active => None,
            Self::Disabled => Some(
                "Kronn vault protection is turned off (protect_vault_from_agents = false in the config)"
                    .to_string(),
            ),
            Self::Unavailable(reason) => Some(format!(
                "Kronn vault protection is unavailable on this machine (no sandbox-exec or bubblewrap): {reason}"
            )),
        }
    }
}

/// The state of the vault protection on this host: the setting first, then
/// whether a sandbox can be applied.
pub fn vault_protection() -> VaultProtection {
    if !protect_vault_setting() {
        return VaultProtection::Disabled;
    }
    host_mechanism().map_or_else(VaultProtection::Unavailable, |_| VaultProtection::Active)
}

/// The vault sandbox, or `None` when the command must run unconfined (the
/// setting is off, or the host has no sandbox): a level never refuses anything
/// because the vault cannot be protected. An agent launch runs under it as it
/// is; a command a level grants takes [`level_confinement`].
pub fn confinement() -> Option<LevelConfinement> {
    if !protect_vault_setting() {
        return None;
    }
    let mechanism = host_mechanism().ok()?;
    Some(LevelConfinement::with(mechanism, protected_dirs()))
}

/// KT-2295 — the sandbox of what a level grants (a Quick Exec line, an Exec
/// step, a validation): [`confinement`] with the runtime channels closed too.
pub fn level_confinement() -> Option<LevelConfinement> {
    confinement().map(|confinement| confinement.closing_runtimes(runtime_channels()))
}

/// [`confinement`] whatever the "protect the vault" setting says (KT-1656): with
/// the setting off it hides no Kronn data, but still exists, so that the
/// credential stores of the home (`~/.gemini`, `~/.ssh`, …) can be hidden from
/// an agent that is not their owner. `None` only when the host has no sandbox.
pub(crate) fn credential_confinement() -> Option<LevelConfinement> {
    let mechanism = host_mechanism().ok()?;
    let protected = if protect_vault_setting() {
        protected_dirs()
    } else {
        Vec::new()
    };
    Some(LevelConfinement::with(mechanism, protected))
}

/// `Ok` when this host can apply a sandbox, whatever the setting; otherwise why not.
pub fn host_sandbox() -> Result<(), String> {
    host_mechanism().map(|_| ())
}

fn host_mechanism() -> Result<Mechanism, String> {
    // Unit tests do not depend on the sandbox of the machine they run on
    // (a Seatbelt cannot be applied from inside another one): they choose.
    if crate::core::test_mode::on() {
        #[cfg(any(test, feature = "test-support"))]
        {
            match test_unavailable() {
                Some(reason) => Err(reason),
                None => Ok(Mechanism::of_host().unwrap_or(Mechanism::Seatbelt)),
            }
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            unreachable!()
        }
    } else {
        Mechanism::usable_on_host()
    }
}

/// The confinement of a level-approved command on this host.
#[derive(Debug, Clone)]
pub struct LevelConfinement {
    mechanism: Mechanism,
    protected: Vec<PathBuf>,
    /// KT-2295: closed for what a level grants, empty for an agent launch.
    runtimes: RuntimeChannels,
}

impl LevelConfinement {
    pub fn with(mechanism: Mechanism, protected: Vec<PathBuf>) -> Self {
        Self {
            mechanism,
            protected,
            runtimes: RuntimeChannels::default(),
        }
    }

    pub fn mechanism(&self) -> Mechanism {
        self.mechanism
    }

    pub fn protected(&self) -> &[PathBuf] {
        &self.protected
    }

    pub fn runtimes(&self) -> &RuntimeChannels {
        &self.runtimes
    }

    /// This confinement with `runtimes` closed as well (KT-2295).
    pub(crate) fn closing_runtimes(mut self, runtimes: RuntimeChannels) -> Self {
        self.runtimes = runtimes;
        self
    }

    /// This confinement with `more` hidden as well (KT-1656: the credential
    /// stores of the home that the agent being launched does not own).
    pub(crate) fn hiding_also(&self, more: Vec<PathBuf>) -> Self {
        let mut protected = self.protected.clone();
        protected.extend(more);
        protected.sort();
        protected.dedup();
        Self {
            mechanism: self.mechanism,
            protected,
            runtimes: self.runtimes.clone(),
        }
    }

    /// `program args` behind the sandbox launcher. Pure: nothing is started.
    /// `Err` when a protected path is not UTF-8 (KT-2273): it cannot be hidden.
    pub fn wrap(&self, program: &str, args: &[String]) -> Result<(String, Vec<String>), String> {
        let mut wrapped = match self.mechanism {
            Mechanism::Seatbelt => vec![
                "-p".to_string(),
                seatbelt_profile_closing(&self.protected, &self.runtimes)?,
            ],
            Mechanism::Bubblewrap => bubblewrap_args_closing(&self.protected, &self.runtimes)?,
        };
        wrapped.push(program.to_string());
        wrapped.extend(args.iter().cloned());
        Ok((self.mechanism.launcher().to_string(), wrapped))
    }
}

impl CommandConfinement for LevelConfinement {
    fn command(
        &self,
        probe: &ProbeCommand,
        route: ChildRoute,
    ) -> Result<tokio::process::Command, String> {
        let (program, args) = self.wrap(&probe.program, &probe.args)?;
        let mut command = crate::core::cmd::async_cmd_with(&program, route, probe.priority);
        command.args(&args).current_dir(&probe.cwd);
        for (name, value) in &probe.env {
            command.env(name, value);
        }
        crate::core::child_env::seal(command.as_std_mut(), route, &[]);
        // Its own session: no terminal, and a timeout takes the whole group.
        #[cfg(unix)]
        crate::core::process_probe::detach_from_terminal(command.as_std_mut());
        Ok(command)
    }
}

#[cfg(any(test, feature = "test-support"))]
static TEST_UNAVAILABLE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Tests pretend the host has no sandbox (`Some(reason)`), or restore it (`None`).
#[cfg(any(test, feature = "test-support"))]
pub fn set_test_unavailable(reason: Option<&str>) {
    *TEST_UNAVAILABLE.lock().unwrap_or_else(|p| p.into_inner()) = reason.map(str::to_owned);
}

#[cfg(any(test, feature = "test-support"))]
fn test_unavailable() -> Option<String> {
    TEST_UNAVAILABLE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

#[cfg(test)]
#[path = "trust_sandbox_tests.rs"]
pub(crate) mod trust_sandbox_tests;
