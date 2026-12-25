//! The role of each argument of an Exec command line: plain data, program
//! text, an option the program still parses, or the program to run.
//!
//! A template value is safe only as data, and Kronn trusts it as data
//! without a human only in a tiny, fully specified set: five exact
//! interpreter shapes ([`trusted_shape`]) and the data-only programs. Every
//! other value is [`Role::Unmodelled`]: refused unless a human approved the
//! line. The program models below (interpreters through `inline_code`,
//! wrappers, `awk`, `sed`, `find -exec`, `git -c`, `ssh`, `docker run`,
//! `npx`…) only decide what no approval lifts: a value in code, at an option
//! position or naming a program, and the run-time checks of rendered values.

/// The options of wrapper `cmd` that take a value (`sudo -u USER`).
pub(crate) fn wrapper_value_options(cmd: &str) -> &'static [&'static str] {
    wrapper(&normalize_command(cmd)).map_or(&[], |spec| spec.value_options)
}

/// The program that receives argument `index`: the nearest program position
/// before it (a wrapper's program, `find -exec`, `docker run`…), else `cmd`.
pub(crate) fn owning_program(cmd: &str, args: &[String], roles: &[Role], index: usize) -> String {
    (0..index)
        .rev()
        .find(|&j| roles.get(j) == Some(&Role::Executable))
        .map(|j| args[j].clone())
        .unwrap_or_else(|| cmd.to_string())
}

/// The program a wrapper launches and its arguments (`env A=1 bash -s` →
/// `bash`, `["-s"]`), following nested wrappers; `None` when `cmd` is not a
/// wrapper or names no program.
pub(crate) fn launched_program(cmd: &str, args: &[String]) -> Option<(String, Vec<String>)> {
    let mut current: Option<(String, Vec<String>)> = None;
    let (mut cmd, mut args) = (cmd.to_string(), args.to_vec());
    for _ in 0..MAX_DEPTH {
        let Some(spec) = wrapper(&normalize_command(&cmd)) else {
            break;
        };
        let roles = wrapper_roles(&spec, &args, &vec![false; args.len()], 0);
        let Some(index) = roles.iter().position(|role| *role == Role::Executable) else {
            break;
        };
        cmd = args[index].clone();
        args = args[index + 1..].to_vec();
        current = Some((cmd.clone(), args.clone()));
    }
    current
}

/// Programs that run another program they are given, which the wrapper table
/// ([`wrapper`]) does not model (KT-2212).
const UNMODELLED_LAUNCHERS: &[&str] = &[
    "runuser",
    "parallel",
    "arch",
    "script",
    "sandbox-exec",
    "ssh-agent",
    "su",
    "pkexec",
    "setpriv",
    "prlimit",
    "numactl",
    "cgexec",
    "firejail",
    "bwrap",
    "fakeroot",
    "faketime",
    "proxychains",
    "proxychains4",
    "torsocks",
    "unbuffer",
    "rlwrap",
    "dbus-run-session",
    "xvfb-run",
    "systemd-inhibit",
    "start-stop-daemon",
    "daemonize",
    "chpst",
    // macOS (KT-2212 round 11): `xcrun curl`, `lockf FILE cmd`,
    // `taskpolicy cmd`, `leaks --atExit -- cmd`, `xctrace record --launch --
    // cmd`, `lldb -- cmd`, `dtruss cmd`, `open BINARY`, `launchctl submit --
    // cmd`.
    "xcrun",
    "lockf",
    "taskpolicy",
    "leaks",
    "xctrace",
    "lldb",
    "dtruss",
    "open",
    "launchctl",
    // Kronn ships rtk: `rtk proxy cmd`, `rtk cmd` passthrough, and `rtk run`
    // (« Execute a shell command via sh -c »).
    "rtk",
    // Terminal multiplexers, file watchers and benchmark or profiling tools
    // that run a command they are given.
    "screen",
    "tmux",
    "watchexec",
    "entr",
    "nodemon",
    "hyperfine",
    "perf",
    "rr",
    "heaptrack",
    "chronic",
    "pueue",
    // Package runners (`pnpx` is `pnpm dlx`), multicall binaries and other
    // launchers.
    "pnpx",
    "coreutils",
    "toybox",
    "sshpass",
    "authbind",
    "nsjail",
    "minijail0",
    "catchsegv",
    "ld.so",
    // KT-2212 round 12. macOS: `apply cmd args…` (each argument through a
    // shell), `dtrace -c cmd`, and the malloc tools that launch with
    // `-atExit -- cmd`.
    "apply",
    "dtrace",
    "heap",
    "vmmap",
    "stringdups",
    "malloc_history",
    // Linux's setarch family: `setarch ARCH cmd`, `linux64 cmd`, `x86_64 cmd`
    // (compared before `normalize_command`, which strips `x86_64` to `x86_`).
    "setarch",
    "linux32",
    "linux64",
    "x86_64",
    "i386",
    "i686",
    "aarch64",
    "uname26",
    // KT-2212 round 13. setarch's other personalities, SELinux's `runcon
    // CONTEXT cmd`, GNU parallel's `sem cmd` and `niceload cmd`, moreutils'
    // `pee cmd…`, `ifne cmd`, `lckdo LOCK cmd` and `mispipe A B`, and the
    // init shims and preload wrappers that run the command they are given.
    "i486",
    "i586",
    "runcon",
    "sem",
    "niceload",
    "pee",
    "ifne",
    "lckdo",
    "mispipe",
    "tini",
    "dumb-init",
    "eatmydata",
    "trickle",
    "grc",
];

/// Name families matched by prefix: the dynamic loaders run the program they
/// are given (`ld-linux-x86-64.so.2 /usr/bin/curl`, `ld-musl-x86_64.so.1 …`);
/// their names carry an architecture and an ABI version (KT-2212 round 12).
/// Round 13: glibc's versioned loader (`ld-2.31.so`), FreeBSD's `ld-elf.so.1`,
/// the LSB loaders (`ld-lsb-x86-64.so.3`) and qemu-user (`qemu-x86_64 cmd`).
const LAUNCHER_FAMILIES: &[&str] = &[
    "ld-linux",
    "ld-musl",
    "ld.so",
    "ld64.so",
    "ld-uclibc",
    "ld-2.",
    "ld-elf",
    "ld-lsb",
];

/// qemu's tools that are not a user-mode emulator (KT-2212 round 14): `qemu-img
/// convert …` stays a command. Every other `qemu-<name>` (`qemu-x86_64 cmd`,
/// `qemu-aarch64-static cmd`) runs the program it is given. A list of the tools
/// rather than of the architectures, so a new architecture is still refused.
const QEMU_TOOLS: &[&str] = &[
    "img",
    "io",
    "nbd",
    "storage-daemon",
    "ga",
    "pr-helper",
    "edid",
    "keymap",
];

/// Whether `binary` is a qemu user-mode emulator (`qemu-<arch>`,
/// `qemu-<arch>-static`), which runs the program it is given; qemu's other
/// tools ([`QEMU_TOOLS`], `qemu-system-*`, the `*-helper` programs) are not.
fn qemu_user_emulator(binary: &str) -> bool {
    let Some(rest) = binary.strip_prefix("qemu-") else {
        return false;
    };
    let tool = rest.strip_suffix("-static").unwrap_or(rest);
    !tool.is_empty()
        && !QEMU_TOOLS.contains(&tool)
        && !tool.starts_with("system-")
        && !tool.ends_with("-helper")
}

/// Clients of a container or VM runtime (KT-2212 round 13). The runtime's
/// daemon does what the line asks outside the vault sandbox: a bind mount
/// (`docker run -v <data dir>:/x …`, `docker cp`, `kubectl cp`) reads any host
/// path, the Kronn data directory included. A trust level never approves a
/// line whose command is one of them ([`level_never_approves`]); a human can.
const RUNTIME_CLIENTS: &[&str] = &[
    "docker",
    "docker-compose",
    "podman",
    "podman-remote",
    "podman-compose",
    "nerdctl",
    "finch",
    "lima",
    "limactl",
    "colima",
    "ctr",
    "crictl",
    "buildah",
    "kubectl",
    "oc",
    "helm",
    "minikube",
    "kind",
    "k3d",
    "microk8s",
    "incus",
    "lxc",
    "lxd",
    "systemd-nspawn",
    "machinectl",
    "virsh",
    "vagrant",
    "multipass",
    "orb",
    "orbctl",
    // KT-2212 round 14: Docker Desktop's own client, the Lima wrappers, the
    // single-binary Kubernetes distributions, the desktop VM managers,
    // Apptainer/Singularity, distrobox and toolbox, the CI and dev-container
    // runners that drive Docker, kubectl's colouring wrapper, the buildx
    // plugin, Apple's `container`, and WSL.
    "com.docker.cli",
    "docker.lima",
    "nerdctl.lima",
    "podman.lima",
    "kubectl.lima",
    "k3s",
    "k0s",
    "vboxmanage",
    "vboxheadless",
    "rdctl",
    "prlctl",
    "vmrun",
    "tart",
    "utmctl",
    "apptainer",
    "singularity",
    "distrobox",
    "toolbox",
    "act",
    "devcontainer",
    "kubecolor",
    "docker-buildx",
    "container",
    "wsl",
];

/// Runtime-client name families matched by prefix (KT-2212 round 14): LXC's
/// tools (`lxc-attach`, `lxc-execute`, `lxc-start`…) and distrobox's
/// (`distrobox-enter`, `distrobox-host-exec`…).
const RUNTIME_CLIENT_FAMILIES: &[&str] = &["lxc-", "distrobox-"];

/// Whether `cmd` is a container or VM runtime client ([`RUNTIME_CLIENTS`],
/// [`RUNTIME_CLIENT_FAMILIES`]), compared as binaries and as the classifier
/// normalises names (`DOCKER.EXE`, `docker.cmd.`, `kubectl1`, `VBoxManage` are
/// `docker`, `kubectl` and `vboxmanage`).
pub fn is_runtime_client(cmd: &str) -> bool {
    let binary = crate::models::program_binary(cmd);
    let normalized = normalize_command(cmd);
    [binary.as_str(), normalized.as_str()].iter().any(|name| {
        RUNTIME_CLIENTS.contains(name)
            || RUNTIME_CLIENT_FAMILIES
                .iter()
                .any(|family| name.starts_with(family))
    })
}

/// Whether a trust level must leave `cmd args` to a human (KT-2212, rounds
/// 12-13): an argument names a program to run
/// ([`runs_an_argument_program`]), so the binary that runs is not the command a
/// block names; or the command is a container or VM runtime client
/// ([`is_runtime_client`]), whose daemon runs outside the vault sandbox.
pub fn level_never_approves(cmd: &str, args: &[String]) -> bool {
    level_refusal_reason(cmd, args).is_some()
}

/// Why a trust level leaves `cmd args` to a human ([`level_never_approves`]),
/// in words a refusal and the trust journal can carry; `None` when a level
/// may approve it.
pub(crate) fn level_refusal_reason(cmd: &str, args: &[String]) -> Option<&'static str> {
    level_refusal(cmd, args).map(|(detail, _)| detail)
}

/// Keep the journal reason next to the corresponding refusal, without parsing prose.
pub fn level_refusal(
    cmd: &str,
    args: &[String],
) -> Option<(&'static str, crate::models::TrustWithdrawal)> {
    if is_runtime_client(cmd) {
        Some((
            "it drives a container or VM runtime, whose daemon runs outside the vault sandbox, \
             which a level never approves",
            crate::models::TrustWithdrawal::Runtime,
        ))
    } else if runs_an_argument_program(cmd, args) {
        Some((
            "an argument names a program to run, which a level never approves",
            crate::models::TrustWithdrawal::ArgumentProgram,
        ))
    } else {
        None
    }
}

/// Prefixes a packaged copy of a wrapper carries: Homebrew's GNU tools
/// (`genv`, `gnice`, `gstdbuf`, `gtime`) and uutils (`uu-env`, `uuenv`).
/// Mapped onto the wrapper table and [`PACKAGED_WRAPPERS`] only (round 12):
/// mapped onto every launcher, `gperf` (GNU's perfect hash generator) read as
/// `perf`.
const WRAPPER_PREFIXES: &[&str] = &["uu-", "uu", "g"];

/// The coreutils and findutils wrappers a GNU or uutils package ships under a
/// prefix (`gtimeout`, `gxargs`, `uu-env`).
const PACKAGED_WRAPPERS: &[&str] = &[
    "env", "nice", "nohup", "stdbuf", "timeout", "chroot", "time", "xargs", "runcon",
];

/// Plain arguments the classifier's own model is probed with: a program that
/// gives one of them the program role ([`Role::Executable`]: `npx curl`,
/// `gdb curl`, `nice curl`) is a launcher.
const LAUNCHER_PROBE: &[&str] = &["kronn-probe-a", "kronn-probe-b", "kronn-probe-c"];

/// Whether `cmd` is a wrapper or a launcher: a program that runs another
/// program it is given (`nice`, `timeout`, `env`, `arch`, `script`, `npx`…).
/// Owner decision (KT-2212, 5 December 2026): such a program is never a
/// command, for an agent or a human, so the program a line really runs is
/// always its command. A program is one when:
/// - the wrapper table ([`wrapper`]) models it, so a wrapper added to that
///   table later is refused too;
/// - it is in [`UNMODELLED_LAUNCHERS`];
/// - the classifier's own model ([`roles_at`]) gives its first plain argument
///   the program role (`npx`, `bunx`, `uvx`, `gdb`). This probe catches a
///   launcher in the first position only; a program named by a later argument
///   or a subcommand (`npm exec curl`, `docker run img curl`) is caught by the
///   argument rule instead ([`runs_an_argument_program`]), which a level
///   never approves;
/// - its name starts with a loader family ([`LAUNCHER_FAMILIES`]);
/// - without a packaging prefix ([`WRAPPER_PREFIXES`]: `gnice`, `uu-env`) it
///   is in the wrapper table or [`PACKAGED_WRAPPERS`].
///
/// Compared as binaries (`crate::models::program_binary`: `TIMEOUT.exe` is
/// `timeout`), and also without a version suffix (`nice2`). A launcher no
/// list knows is a documented residual (agent-secret-boundary.md §4.6b). A
/// program that runs another one named by a later argument (`npm exec curl`,
/// `find -exec`) is not a launcher here: a level never approves such a line
/// ([`runs_an_argument_program`]).
pub(crate) fn is_wrapper_or_launcher(cmd: &str) -> bool {
    let binary = crate::models::program_binary(cmd);
    if launcher_name(&binary) {
        return true;
    }
    WRAPPER_PREFIXES.iter().any(|prefix| {
        binary.strip_prefix(prefix).is_some_and(|rest| {
            let normalized = normalize_command(rest);
            !rest.is_empty()
                && (wrapper(rest).is_some()
                    || wrapper(&normalized).is_some()
                    || PACKAGED_WRAPPERS.contains(&rest)
                    || PACKAGED_WRAPPERS.contains(&normalized.as_str()))
        })
    })
}

/// [`is_wrapper_or_launcher`] for one binary name, without the prefixes.
fn launcher_name(binary: &str) -> bool {
    let normalized = normalize_command(binary);
    if wrapper(binary).is_some()
        || wrapper(&normalized).is_some()
        || UNMODELLED_LAUNCHERS.contains(&binary)
        || UNMODELLED_LAUNCHERS.contains(&normalized.as_str())
        || LAUNCHER_FAMILIES
            .iter()
            .any(|family| binary.starts_with(family))
        || qemu_user_emulator(binary)
    {
        return true;
    }
    // pnpm runs a first word it does not know as a program (`pnpm curl`), yet
    // `pnpm install` stays a command: those lines go to a human by the
    // argument rule ([`runs_an_argument_program`]), not by refusing pnpm.
    if normalized == "pnpm" {
        return false;
    }
    let probe: Vec<String> = LAUNCHER_PROBE.iter().map(|arg| arg.to_string()).collect();
    roles_at(binary, &probe, &vec![false; probe.len()], 0).contains(&Role::Executable)
}

/// Whether the program model of `cmd args` gives ANY argument the program role
/// ([`Role::Executable`]): a subcommand or option that runs another program
/// (`npm exec curl`, `pnpm dlx x`, `uv tool run x`, `pipx run x`, `deno run`,
/// `git bisect run x`, `find -exec x`, `docker run img x`, `kubectl exec`).
/// KT-2212 round 12: a trust level never approves such a line, so the binary
/// a level-approved line runs is always its command, the one a human's block
/// names. Arguments carrying a run value (`{{…}}`) are read both as text and
/// as outside values, so neither reading hides a program position.
pub fn runs_an_argument_program(cmd: &str, args: &[String]) -> bool {
    let untainted = vec![false; args.len()];
    let tainted: Vec<bool> = args.iter().map(|arg| arg.contains("{{")).collect();
    model_roles(cmd, args, &untainted).contains(&Role::Executable)
        || model_roles(cmd, args, &tainted).contains(&Role::Executable)
        || package_runner(cmd, args)
}

/// A package manager's runner subcommand (`npm exec`, `pnpm dlx`, `yarn
/// exec`, `bun x`): it runs a program, or with `-c` / `--call` a shell command
/// line, that the model reads as code rather than as a program position
/// (`npm exec -c "curl …"`). Any such word counts, wherever it sits: a level
/// leaving one more line to a human is the safe direction. Round 13: a word
/// is read as the package manager reads it ([`package_subcommand`]: `npm exe`
/// is `npm exec`, an unknown pnpm or bun word is `exec`).
///
/// Round 14:
/// - pnpm, yarn and bun: a runner word ANYWHERE counts, on top of the
///   subcommand reading, since a word before it may be skipped by the manager
///   (`pnpm recursive exec curl`, `yarn workspace ws exec "curl …"`, `yarn
///   workspaces foreach -A exec curl`);
/// - npm's `explore` runs a shell line ([`npm_command`]: `explo`, `explor`);
/// - an initializer runs `create-<x>` the way `dlx` does: `npm init <x>` (and
///   `npm create <x>`), `pnpm|yarn|bun create <x>`. `npm init` and `npm init
///   -y` stay data.
///
/// Round 15:
/// - pnpm: a leading `pm` is dropped and the rest read as pnpm's argv (pnpm's
///   `parseCliArgs`); `with current|<version> <argv>` runs a pnpm argv again,
///   so any `with` counts as a runner;
/// - pnpm, yarn and bun: `create <x>` anywhere counts (`yarn workspace ws
///   create x`, `yarn workspaces foreach create x`).
///
/// Round 16: pnpm, yarn and bun's `create` with any argument but help is an
/// initializer ([`initializer`]); `yarn node` anywhere counts.
fn package_runner(cmd: &str, args: &[String]) -> bool {
    let name = normalize_command(cmd);
    if !matches!(name.as_str(), "npm" | "pnpm" | "yarn" | "bun") {
        return false;
    }
    let args = if name == "pnpm" && args.first().is_some_and(|arg| arg == "pm") {
        &args[1..]
    } else {
        args
    };
    if name != "npm"
        && args.iter().enumerate().any(|(index, arg)| {
            let word = arg.trim().to_ascii_lowercase();
            matches!(word.as_str(), "exec" | "x" | "dlx")
                || (name == "pnpm" && word == "with")
                // Round 16 (S5): `yarn node <args>` runs node, after the
                // workspace forms too (`yarn workspace ws node -e …`).
                || (name == "yarn" && word == "node")
                || (word == "create" && initializer(&name, "create", &args[index + 1..]).is_some())
        })
    {
        return true;
    }
    // The words that may be the subcommand: the first word that is not an
    // option, and before it every word that may be an option's value
    // (`npm --prefix dir exec curl`), since which options take one is not
    // modelled for every manager. A package name after the subcommand (`npm
    // view x`) is not one of them.
    let mut after_option = false;
    for (index, arg) in args.iter().enumerate() {
        if arg.starts_with('-') {
            after_option = !arg.contains('=');
            continue;
        }
        // A word that may be an option's value is not read through pnpm's
        // fallback (`pnpm -C dir install`); the model reads the options pnpm
        // takes and gives the fallback program its role.
        let subcommand = if name == "pnpm" && after_option {
            arg.clone()
        } else {
            package_subcommand(&name, arg)
        };
        // bun's `run <name>` may run a package binary or, unverified, one on
        // PATH ([`BUN_COMMANDS`]): read like pnpm's fallback, fail closed.
        let bun_run = name == "bun"
            && subcommand == "run"
            && args[index + 1..].iter().any(|arg| !arg.starts_with('-'));
        if matches!(subcommand.as_str(), "exec" | "x" | "dlx" | "explore")
            || bun_run
            || initializer(&name, &subcommand, &args[index + 1..]).is_some()
        {
            return true;
        }
        if !after_option {
            return false;
        }
        after_option = false;
    }
    false
}

/// Options of `npm init` whose value is the next argument (`npm init -w
/// packages/a`), so that value is not read as the initializer.
const INITIALIZER_VALUE_OPTIONS: &[&str] = &["-w", "--workspace", "--scope"];

/// The index in `rest` of the initializer an init or create subcommand runs
/// (`npm init react-app` runs `create-react-app`, `pnpm create vite`), if
/// `subcommand` is one and `rest` names an initializer (KT-2212 round 14).
///
/// Round 16 (B1): only `npm init` has a bare mode and options modelled here.
/// pnpm, yarn and bun's `create` has no bare mode (their `init` does that),
/// so any argument that is not a help flag is an initializer: the first word
/// that is not an option, else the first argument (`pnpm create -w x`, `bun
/// c --scope x`). Reading one more line as a program is the safe direction.
fn initializer(name: &str, subcommand: &str, rest: &[String]) -> Option<usize> {
    let creates = match name {
        "npm" => subcommand == "init",
        "pnpm" | "yarn" => subcommand == "create",
        "bun" => matches!(subcommand, "create" | "c"),
        _ => false,
    };
    if !creates {
        return None;
    }
    if name != "npm" {
        let given: Vec<usize> = (0..rest.len())
            .filter(|&j| !matches!(rest[j].trim(), "-h" | "--help"))
            .collect();
        return given
            .iter()
            .copied()
            .find(|&j| !rest[j].starts_with('-'))
            .or_else(|| given.first().copied());
    }
    let mut index = 0;
    while index < rest.len() {
        let arg = rest[index].as_str();
        if arg == "--" {
            return (index + 1 < rest.len()).then_some(index + 1);
        }
        if arg.starts_with('-') {
            let takes_value =
                INITIALIZER_VALUE_OPTIONS.contains(&long_name(arg)) && !arg.contains('=');
            index += if takes_value { 2 } else { 1 };
            continue;
        }
        return Some(index);
    }
    None
}

/// What an argument is to the program that receives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Plain data: a value here can never change what runs.
    Data,
    /// Program text (inline code, a sed or awk script, a remote command).
    Code,
    /// The program still parses options here: a value could become one.
    Option,
    /// The program to run.
    Executable,
    /// Data unless the rendered value starts with `-`, where the program
    /// would read it as an option (git and find operands): checked at run
    /// time on the rendered value.
    RuntimeOption,
    /// An argument of a program the classifier does not model: refused
    /// unless a human approved the step.
    Unmodelled,
}

/// The program name as the classifier compares it: base name of a path,
/// lower case, without a Windows program suffix (`.exe`, `.cmd`, `.bat`,
/// `.com`) and without a version suffix (`/usr/bin/python3.12` → `python`,
/// `node18` → `node`, `Rscript` → `rscript`, `NPM.CMD.` → `npm`).
pub fn normalize_command(cmd: &str) -> String {
    let base = cmd
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Win32 drops trailing dots and spaces (`env.exe.` runs `env.exe`), so
    // they go before the suffix does (KT-2212 round 12).
    let base = base.trim_end_matches(['.', ' ']);
    // Every suffix Windows runs a program by (KT-2212 round 13: `npm.cmd exec
    // curl` is `npm exec curl`), the list `models::program_binary` strips.
    let base = crate::models::WINDOWS_PROGRAM_EXTENSIONS
        .iter()
        .find_map(|extension| base.strip_suffix(extension).filter(|stem| !stem.is_empty()))
        .unwrap_or(base);
    let stripped = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if stripped.is_empty() {
        base.to_string()
    } else {
        stripped.to_string()
    }
}

const MAX_DEPTH: usize = 8;

/// Who stands behind the values of a command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trust {
    /// A human approved the step: a value the model leaves as data is
    /// accepted on any line (never in code, an option or a program name).
    pub approved: bool,
    /// An agent wrote the line: no shape is trusted, every value needs the
    /// approval.
    pub agent_written: bool,
    /// Scripts the step pins by hash (`exec_script_files`): the only ones a
    /// script shape trusts.
    pub declared_scripts: Vec<String>,
}

impl From<bool> for Trust {
    fn from(approved: bool) -> Self {
        Self {
            approved,
            ..Self::default()
        }
    }
}

/// Why a command line is not one of the shapes Kronn trusts without a human.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Untrusted {
    /// The program has no trusted shape.
    Program,
    /// An option outside the shape, or the shape's option missing.
    Shape,
    /// The inline code or the script path carries a template value.
    TemplatedCode,
    /// The script is stdin or a device (`-`, `/dev/stdin`, `//dev/./fd/0`…).
    StdinScript,
}

/// Which trusted shape a line has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `bash|sh -c`, `python3 -c`, `node -e`: the code is in the line.
    InlineCode,
    /// `python3 SCRIPT`, `node SCRIPT`: the code is in a file.
    Script,
}

/// The only lines whose values Kronn trusts without a human, matched exactly:
/// `bash|sh -c SCRIPT [NAME ARGS…]`, `python3 -c CODE [ARGS…]`,
/// `python3 SCRIPT [ARGS…]`, `node -e CODE [-- ARGS…]`, `node SCRIPT [ARGS…]`,
/// where `SCRIPT`/`CODE` carry no outside value. A shell script does not
/// start with `-` or `+`: bash reads it as one more option (`bash -c -- X`
/// runs `X`).
pub(crate) fn trusted_shape(
    cmd: &str,
    args: &[String],
    tainted: &[bool],
) -> Result<Shape, Untrusted> {
    let literal = |i: usize| !tainted.get(i).copied().unwrap_or(false);
    let code_then = |option: &str| -> Result<Shape, Untrusted> {
        if args.first().map(String::as_str) != Some(option) || args.len() < 2 {
            return Err(Untrusted::Shape);
        }
        if !literal(1) {
            return Err(Untrusted::TemplatedCode);
        }
        Ok(Shape::InlineCode)
    };
    let script = || -> Result<Shape, Untrusted> {
        let Some(first) = args.first() else {
            return Err(Untrusted::StdinScript);
        };
        if !literal(0) {
            return Err(Untrusted::TemplatedCode);
        }
        if is_stdin_path(first) {
            return Err(Untrusted::StdinScript);
        }
        if first.starts_with('-') {
            return Err(Untrusted::Shape);
        }
        Ok(Shape::Script)
    };
    match trusted_program(cmd) {
        Some("bash" | "sh") => {
            code_then("-c")?;
            if args[1].starts_with(['-', '+']) {
                return Err(Untrusted::Shape);
            }
            Ok(Shape::InlineCode)
        }
        Some("python3") if args.first().is_some_and(|a| a == "-c") => code_then("-c"),
        Some("python3") => script(),
        Some("node") if args.first().is_some_and(|a| a == "-e") => {
            code_then("-e")?;
            if args.len() > 2 && args[2] != "--" {
                return Err(Untrusted::Shape);
            }
            Ok(Shape::InlineCode)
        }
        Some("node") => script(),
        _ => Err(Untrusted::Program),
    }
}

/// Whether `trust` lets the shape of `cmd args` carry values without a human:
/// a human wrote it, and a script shape runs a script the step pins.
pub(crate) fn trusted_by_shape(
    cmd: &str,
    args: &[String],
    tainted: &[bool],
    trust: &Trust,
) -> bool {
    if trust.agent_written {
        return false;
    }
    match trusted_shape(cmd, args, tainted) {
        Ok(Shape::InlineCode) => true,
        Ok(Shape::Script) => {
            let script = args[0].trim_start_matches("./");
            trust
                .declared_scripts
                .iter()
                .any(|declared| declared.trim_start_matches("./") == script)
        }
        Err(_) => false,
    }
}

/// The trusted program `cmd` names, by exact base name. On Windows `bash`
/// may be the WSL launcher, which hands its command line to another shell:
/// shells there are not trusted.
fn trusted_program(cmd: &str) -> Option<&'static str> {
    let base = cmd.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    let names: &[&'static str] = if cfg!(windows) {
        &["python3", "node"]
    } else {
        &["bash", "sh", "python3", "node"]
    };
    names.iter().copied().find(|name| *name == base)
}

/// A path that names stdin or a device, after lexical normalisation
/// (`//dev/./stdin`, `/dev/../dev/fd/0`).
pub(crate) fn is_stdin_path(path: &str) -> bool {
    if path == "-" {
        return true;
    }
    let device = |normal: &str| {
        normal == "/dev"
            || normal.starts_with("/dev/")
            || normal == "/proc"
            || normal.starts_with("/proc/")
    };
    let normal = normalize_path(path);
    // A relative path climbing past the work dir ends at `/` from any cwd
    // (`../../../../dev/stdin`): judge it re-rooted there.
    device(&normal) || (normal.starts_with("../") && device(&normalize_path(&format!("/{path}"))))
}

/// `path` with `//`, `.` and `..` resolved lexically (relative paths stay
/// relative; a `..` above the root stays at the root).
pub fn normalize_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// The role of every argument of `cmd args` for a line a human wrote, with
/// no pinned script. See [`roles_with`].
pub fn roles(cmd: &str, args: &[String], tainted: &[bool]) -> Vec<Role> {
    roles_with(cmd, args, tainted, &Trust::default())
}

/// The role of every argument of `cmd args`. `tainted` marks arguments that
/// carry an outside value: they never end option parsing or name a program,
/// since their rendered text is not known (or not trusted).
///
/// Only a trusted shape ([`trusted_by_shape`]) or a data-only program keeps
/// a value as data without a human, and only on a line a human wrote: on any
/// other line, a value the model leaves as data is [`Role::Unmodelled`]. The
/// model still decides the refusals no approval lifts (code, option and
/// program positions).
pub(crate) fn roles_with(cmd: &str, args: &[String], tainted: &[bool], trust: &Trust) -> Vec<Role> {
    let mut flags = tainted.to_vec();
    flags.resize(args.len(), false);
    let mut roles = model_roles(cmd, args, &flags);
    let trusted =
        !trust.agent_written && (is_data_only(cmd) || trusted_by_shape(cmd, args, &flags, trust));
    if flags.iter().any(|value| *value) && !trusted {
        for (role, value) in roles.iter_mut().zip(&flags) {
            if *value && matches!(role, Role::Data | Role::RuntimeOption) {
                *role = Role::Unmodelled;
            }
        }
    }
    roles
}

/// The roles the program model gives, before the trusted-shape rule: the
/// run-time checks still use it on an approved line (an approved `git fetch
/// {{remote}}` must not render to `--upload-pack=…`).
pub(crate) fn model_roles(cmd: &str, args: &[String], tainted: &[bool]) -> Vec<Role> {
    let mut flags = tainted.to_vec();
    flags.resize(args.len(), false);
    roles_at(cmd, args, &flags, 0)
}

fn roles_at(cmd: &str, args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    if depth > MAX_DEPTH {
        return vec![Role::Option; args.len()];
    }
    let name = normalize_command(cmd);
    if let Some(spec) = wrapper(&name) {
        return wrapper_roles(&spec, args, tainted, depth);
    }
    if name == "deno" {
        return deno_roles(args, tainted, depth);
    }
    if let Some(roles) = crate::core::inline_code::interpreter_roles(cmd, args, tainted) {
        return roles;
    }
    match name.as_str() {
        "awk" | "gawk" | "mawk" | "nawk" => awk_roles(args, tainted),
        "sed" | "gsed" => sed_roles(args, tainted),
        "osascript" => script_roles(args, tainted, &["-e"], &["-l", "-s"], Tail::AfterScript),
        "lua" | "luajit" => script_roles(args, tainted, &["-e"], &["-l"], Tail::AfterScript),
        "tclsh" | "wish" => script_roles(args, tainted, &[], &["-encoding"], Tail::AfterScript),
        "rscript" => script_roles(args, tainted, &["-e"], &[], Tail::AfterMarker("--args")),
        "r" => script_roles(args, tainted, &["-e"], &["-f"], Tail::AfterMarker("--args")),
        "find" | "gfind" => find_roles(args, tainted, depth),
        "git" => git_roles(args, tainted),
        "ssh" => ssh_roles(args, tainted),
        "docker" | "podman" => docker_roles(args, tainted, depth),
        "npx" | "bunx" | "uvx" => npx_roles(args, tainted, depth),
        "tar" | "gtar" | "bsdtar" => tar_roles(&name, args, tainted),
        "kubectl" | "oc" => kubectl_roles(args, tainted, depth),
        "runuser" => runuser_roles(args, tainted, depth),
        "parallel" => parallel_roles(args, tainted),
        "pip" | "pipx" | "uv" | "go" | "cargo" | "gem" => {
            fetcher_roles(&name, args, tainted, depth)
        }
        "npm" | "pnpm" | "yarn" => package_manager_roles(&name, args, tainted, depth),
        _ if UNMODELLED_EVALUATORS.contains(&name.as_str()) => vec![Role::Option; args.len()],
        _ => match flag_spec(&name) {
            Some(spec) => flag_roles(args, tainted, &spec),
            None if is_data_only(cmd) => data_only_roles(&exact_base(cmd), args, tainted),
            None => vec![Role::Unmodelled; args.len()],
        },
    }
}

/// Data-only programs still parse options: a value is checked at run time
/// until a literal `--` ends them. `echo`, `test` and `[` read no option a
/// value could turn on. `printf`'s format is a small language, so a value
/// there needs a human; so does a file `date` would read (`-f`, `-r`) or a
/// date it would set (`-s`).
fn data_only_roles(name: &str, args: &[String], tainted: &[bool]) -> Vec<Role> {
    if matches!(name, "echo" | "test" | "[" | "true" | "false") {
        return vec![Role::Data; args.len()];
    }
    let mut options_end = false;
    let mut operands = 0;
    let mut roles = vec![Role::Data; args.len()];
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let value = is_tainted(tainted, i);
        let format = name == "printf" && operands == 0;
        if options_end || (!value && !is_option(arg)) {
            if value && format {
                roles[i] = Role::Unmodelled;
            }
            operands += usize::from(arg != "--" || options_end);
            i += 1;
            continue;
        }
        if value {
            roles[i] = if !is_option(arg) {
                operands += 1;
                if format {
                    Role::Unmodelled
                } else {
                    Role::RuntimeOption
                }
            } else if data_only_attached(name, arg) {
                Role::Data
            } else {
                Role::Option
            };
            i += 1;
            continue;
        }
        if arg == "--" {
            options_end = true;
        } else if name == "date" && date_reads_a_file_or_sets(arg) && i + 1 < args.len() {
            if is_tainted(tainted, i + 1) {
                roles[i + 1] = Role::Unmodelled;
            }
            i += 1;
        }
        i += 1;
    }
    roles
}

/// Whether a literal `date` option takes the next argument as a file to read
/// or a date to set: `-f`/`-r`/`-s`, also inside a cluster (`-uf`), and any
/// unambiguous abbreviation of `--file`, `--reference`, `--set` (GNU getopt).
fn date_reads_a_file_or_sets(arg: &str) -> bool {
    if let Some(name) = arg.strip_prefix("--") {
        return !name.contains('=')
            && !name.is_empty()
            && ["file", "reference", "set"]
                .iter()
                .any(|option| option.starts_with(name));
    }
    arg.strip_prefix('-')
        .is_some_and(|cluster| cluster.chars().any(|c| matches!(c, 'f' | 'r' | 's')))
}

/// Whether a templated option of a data-only program keeps its value
/// attached to an option that takes a plain value (`seq -f{{fmt}}`,
/// `date --date={{when}}`), so the rendered text cannot add options.
fn data_only_attached(name: &str, arg: &str) -> bool {
    let (letters, long): (&[char], &[&str]) = match name {
        "basename" => (&['s'], &["--suffix"]),
        "seq" => (&['f', 's'], &["--format", "--separator"]),
        "date" => (&['d'], &["--date"]),
        _ => (&[], &[]),
    };
    let prefix = arg.split("{{").next().unwrap_or_default();
    if prefix.starts_with("--") {
        return prefix
            .split_once('=')
            .is_some_and(|(option, _)| long.contains(&option));
    }
    attached_value(arg, letters)
}

/// Whether a templated option argument keeps its value attached to an option
/// the author wrote: `--name={{v}}`, or `-X{{v}}` where `X` takes a value.
/// Otherwise the rendered text can add options (`-{{x}}`, `--{{x}}`, `-v{{x}}`).
fn attached_value(arg: &str, short_values: &[char]) -> bool {
    let prefix = arg.split("{{").next().unwrap_or_default();
    if let Some(name) = prefix.strip_prefix("--") {
        return name.find('=').is_some_and(|at| at > 0);
    }
    prefix
        .strip_prefix('-')
        .and_then(|rest| rest.chars().next())
        .is_some_and(|letter| short_values.contains(&letter))
}

fn is_tainted(tainted: &[bool], i: usize) -> bool {
    tainted.get(i).copied().unwrap_or(false)
}

fn is_option(arg: &str) -> bool {
    arg.len() > 1 && arg.starts_with('-')
}

/// `--name=value` or `--name`.
fn long_name(arg: &str) -> &str {
    arg.split_once('=').map_or(arg, |(name, _)| name)
}

// ─── Wrappers ────────────────────────────────────────────────────────────────

/// A program that launches another one.
struct Wrapper {
    /// Options whose value is the next argument (or attached after `=`).
    value_options: &'static [&'static str],
    /// Options whose value is a whole command line (`env -S`).
    command_line_options: &'static [&'static str],
    /// Leading positional arguments before the command (`timeout DURATION`).
    leading_positionals: usize,
    /// `NAME=value` assignments may precede the command (`env`, `sudo`).
    assignments: bool,
    /// The remaining arguments are joined into a shell command line
    /// (`watch`), so they are code rather than a program and its argv.
    tail_is_code: bool,
}

fn wrapper(name: &str) -> Option<Wrapper> {
    let spec = |value_options, leading_positionals, assignments| Wrapper {
        value_options,
        command_line_options: &[],
        leading_positionals,
        assignments,
        tail_is_code: false,
    };
    Some(match name {
        "env" => Wrapper {
            value_options: &["-u", "--unset", "-C", "--chdir"],
            command_line_options: &["-S", "--split-string"],
            leading_positionals: 0,
            assignments: true,
            tail_is_code: false,
        },
        "watch" => Wrapper {
            value_options: &["-n", "--interval", "-q", "--equexit"],
            command_line_options: &[],
            leading_positionals: 0,
            assignments: false,
            tail_is_code: true,
        },
        "flock" => Wrapper {
            value_options: &["-w", "--timeout", "-E", "--conflict-exit-code"],
            command_line_options: &["-c", "--command"],
            leading_positionals: 1,
            assignments: false,
            tail_is_code: false,
        },
        "setsid" => spec(&[], 0, false),
        "chroot" => spec(&["--userspec", "--groups"], 1, false),
        "unshare" => spec(
            &[
                "--propagation",
                "--setgroups",
                "--map-user",
                "--map-group",
                "-S",
                "--setuid",
                "-G",
                "--setgid",
                "-R",
                "--root",
                "-w",
                "--wd",
            ],
            0,
            false,
        ),
        "nsenter" => spec(
            &[
                "-t", "--target", "-S", "--setuid", "-G", "--setgid", "-r", "--root", "-w", "--wd",
            ],
            0,
            false,
        ),
        "taskset" => spec(&[], 1, false),
        "ionice" => spec(
            &[
                "-c",
                "--class",
                "-n",
                "--classdata",
                "-p",
                "--pid",
                "-P",
                "--pgid",
                "-u",
                "--uid",
            ],
            0,
            false,
        ),
        "chrt" => spec(
            &[
                "-T",
                "--sched-runtime",
                "-P",
                "--sched-period",
                "-D",
                "--sched-deadline",
            ],
            1,
            false,
        ),
        "strace" => spec(
            &[
                "-o",
                "--output",
                "-e",
                "-p",
                "--attach",
                "-u",
                "--user",
                "-s",
                "--string-limit",
                "-a",
                "-b",
                "-I",
                "-E",
                "--env",
                "-O",
                "-P",
                "-X",
            ],
            0,
            false,
        ),
        "ltrace" => spec(
            &[
                "-o", "--output", "-e", "-p", "-u", "-s", "-a", "-n", "-x", "-L", "-F",
            ],
            0,
            false,
        ),
        "valgrind" => spec(&[], 0, false),
        "systemd-run" => spec(
            &[
                "-u",
                "--unit",
                "-p",
                "--property",
                "-E",
                "--setenv",
                "--uid",
                "--gid",
                "-M",
                "--machine",
                "--description",
                "--slice",
                "--on-calendar",
                "--on-active",
                "--working-directory",
                "-H",
                "--host",
            ],
            0,
            false,
        ),
        "nice" => spec(&["-n", "--adjustment"], 0, false),
        // macOS: `caffeinate -i curl …` runs `curl` (KT-2212).
        "caffeinate" => spec(&["-t", "-w"], 0, false),
        "nohup" | "command" | "busybox" => spec(&[], 0, false),
        "timeout" | "gtimeout" => spec(&["-s", "--signal", "-k", "--kill-after"], 1, false),
        "time" => spec(&["-f", "--format", "-o", "--output"], 0, false),
        "exec" => spec(&["-a"], 0, false),
        "stdbuf" => spec(
            &["-i", "--input", "-o", "--output", "-e", "--error"],
            0,
            false,
        ),
        "sudo" => spec(
            &[
                "-u",
                "--user",
                "-g",
                "--group",
                "-C",
                "--close-from",
                "-D",
                "--chdir",
                "-h",
                "--host",
                "-p",
                "--prompt",
                "-r",
                "--role",
                "-t",
                "--type",
                "-T",
                "--command-timeout",
                "-U",
                "--other-user",
            ],
            0,
            true,
        ),
        "doas" => spec(&["-u", "-C"], 0, false),
        "xargs" | "gxargs" => spec(
            &[
                "-I",
                "-L",
                "-n",
                "-P",
                "-s",
                "-d",
                "-E",
                "-a",
                "--arg-file",
                "--delimiter",
                "--max-args",
                "--max-lines",
                "--max-procs",
                "--max-chars",
                "--eof",
                "--process-slot-var",
            ],
            0,
            false,
        ),
        _ => return None,
    })
}

fn is_assignment(arg: &str) -> bool {
    arg.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// The wrapper's own options and values are option positions; the first
/// remaining argument is the program, and its arguments are classified as
/// if it were run directly.
fn wrapper_roles(spec: &Wrapper, args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let mut positionals = spec.leading_positionals;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if is_tainted(tainted, i) {
            if spec.assignments && is_assignment(arg) || positionals > 0 {
                positionals = positionals.saturating_sub(usize::from(!is_assignment(arg)));
                i += 1;
                continue;
            }
            // A value where the program name belongs: nothing after it can
            // be classified, and the program itself is not known.
            roles[i] = Role::Executable;
            return roles;
        }
        if arg == "--" {
            i += 1;
            break;
        }
        if is_option(arg) {
            match wrapper_option(spec, arg) {
                WrapperOption::CommandLine => {
                    // That command line and everything after it is code.
                    roles[i..].fill(Role::Code);
                    return roles;
                }
                WrapperOption::TakesNext => i += 2,
                WrapperOption::Flag => i += 1,
            }
            continue;
        }
        if spec.assignments && is_assignment(arg) {
            i += 1;
            continue;
        }
        if positionals > 0 {
            positionals -= 1;
            i += 1;
            continue;
        }
        break;
    }
    if spec.tail_is_code {
        roles[i.min(args.len())..].fill(Role::Code);
        return roles;
    }
    if i < args.len() {
        roles[i] = Role::Executable;
        let inner = roles_at(&args[i], &args[i + 1..], &tainted[i + 1..], depth + 1);
        roles[i + 1..].copy_from_slice(&inner);
    }
    roles
}

enum WrapperOption {
    /// The option's value is a shell command line (`env -S`, `flock -c`).
    CommandLine,
    /// The option takes the next argument as its value.
    TakesNext,
    /// A flag, or an option whose value is attached.
    Flag,
}

/// Whether `option` (exact, or an unambiguous long prefix getopt accepts,
/// e.g. `--spl` for `--split-string`) is in `list`.
fn option_in(option: &str, list: &[&str]) -> bool {
    list.contains(&option)
        || (option.starts_with("--")
            && option.len() > 3
            && list
                .iter()
                .any(|known| known.starts_with("--") && known.starts_with(option)))
}

/// How a wrapper reads one option argument, scanning a short cluster letter
/// by letter (`sudo -Eu root`, `env -iS 'cmd'`, `xargs -0I {}`).
fn wrapper_option(spec: &Wrapper, arg: &str) -> WrapperOption {
    if arg.starts_with("--") {
        let name = long_name(arg);
        if option_in(name, spec.command_line_options) {
            return WrapperOption::CommandLine;
        }
        if option_in(name, spec.value_options) && !arg.contains('=') {
            return WrapperOption::TakesNext;
        }
        return WrapperOption::Flag;
    }
    let cluster = arg.strip_prefix('-').unwrap_or_default();
    for (at, c) in cluster.char_indices() {
        let short = format!("-{c}");
        if spec.command_line_options.contains(&short.as_str()) {
            return WrapperOption::CommandLine;
        }
        if spec.value_options.contains(&short.as_str()) {
            // The rest of the cluster is the value, or the next argument is.
            return if at + c.len_utf8() == cluster.len() {
                WrapperOption::TakesNext
            } else {
                WrapperOption::Flag
            };
        }
    }
    WrapperOption::Flag
}

// ─── Evaluators ──────────────────────────────────────────────────────────────

/// awk: the program text is the first operand unless `-f`/`-e`/`-E` gave
/// it; `-v NAME=value` with a literal name and later operands are data.
fn awk_roles(args: &[String], tainted: &[bool]) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let mut program_given = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if is_tainted(tainted, i) {
            i += 1;
            continue;
        }
        if arg == "--" || !is_option(arg) {
            let first = if arg == "--" { i + 1 } else { i };
            for (j, role) in roles.iter_mut().enumerate().skip(first) {
                *role = if !program_given && j == first {
                    Role::Code
                } else {
                    Role::Data
                };
            }
            return roles;
        }
        let flag = arg.get(..2).unwrap_or(arg);
        let attached = arg.get(2..).unwrap_or_default();
        let value_index = if attached.is_empty() { i + 1 } else { i };
        match flag {
            "-v" => {
                let value = args
                    .get(value_index)
                    .map(String::as_str)
                    .unwrap_or_default();
                let value = if value_index == i { attached } else { value };
                if is_assignment(value) && value_index < args.len() {
                    roles[value_index] = Role::Data;
                }
                i = value_index + 1;
            }
            "-e" => {
                program_given = true;
                if value_index < args.len() {
                    roles[value_index] = Role::Code;
                }
                i = value_index + 1;
            }
            "-f" | "-E" | "-i" | "-l" | "-F" => {
                program_given |= flag == "-f" || flag == "-E";
                i = value_index + 1;
            }
            _ if arg.starts_with("--source") => {
                program_given = true;
                roles[i] = Role::Code;
                if !arg.contains('=') && i + 1 < args.len() {
                    roles[i + 1] = Role::Code;
                    i += 1;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    roles
}

/// sed: the script is `-e`/`--expression` or, without them, the first
/// operand; `-f` names a script file. Other operands are files (data).
fn sed_roles(args: &[String], tainted: &[bool]) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let script_given = args.iter().enumerate().any(|(i, arg)| {
        !is_tainted(tainted, i)
            && (arg.starts_with("--expression")
                || arg.starts_with("--file")
                || (!arg.starts_with("--")
                    && arg.strip_prefix('-').is_some_and(|cluster| {
                        cluster
                            .chars()
                            .take_while(|c| *c != 'i')
                            .any(|c| c == 'e' || c == 'f')
                    })))
    });
    let mut script_seen = script_given;
    let mut options_done = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if is_tainted(tainted, i) && !options_done {
            i += 1;
            continue;
        }
        if options_done || !is_option(arg) {
            if !options_done && arg == "--" {
                options_done = true;
                i += 1;
                continue;
            }
            roles[i] = if script_seen { Role::Data } else { Role::Code };
            script_seen = true;
            options_done = true;
            i += 1;
            continue;
        }
        if arg.starts_with("--expression") || arg.starts_with("--file") {
            let code = arg.starts_with("--expression");
            roles[i] = if code { Role::Code } else { Role::Option };
            if !arg.contains('=') && i + 1 < args.len() {
                roles[i + 1] = if code { Role::Code } else { Role::Option };
                i += 1;
            }
            i += 1;
            continue;
        }
        if arg.starts_with("--") {
            i += if arg == "--line-length" { 2 } else { 1 };
            continue;
        }
        // A short cluster: `-n`, `-ne SCRIPT`, `-escript`, `-i.bak`.
        let cluster = arg.strip_prefix('-').unwrap_or_default();
        let mut consumed_next = false;
        for (at, c) in cluster.char_indices() {
            match c {
                'i' => break, // the rest is an in-place suffix
                'e' | 'f' | 'l' => {
                    let role = if c == 'e' { Role::Code } else { Role::Option };
                    if at + 1 < cluster.len() {
                        roles[i] = role;
                    } else if i + 1 < args.len() {
                        roles[i + 1] = role;
                        if c == 'e' {
                            roles[i] = Role::Code;
                        }
                        consumed_next = true;
                    }
                    break;
                }
                _ => {}
            }
        }
        i += if consumed_next { 2 } else { 1 };
    }
    roles
}

/// Where data starts after the script of [`script_roles`].
enum Tail {
    /// Arguments after the script file are its data.
    AfterScript,
    /// Data only after a marker (`--args` for R).
    AfterMarker(&'static str),
}

/// Interpreter-like evaluators: `code_options` take program text, the first
/// operand is a script file, data follows per `tail`.
fn script_roles(
    args: &[String],
    tainted: &[bool],
    code_options: &[&str],
    value_options: &[&str],
    tail: Tail,
) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let mut i = 0;
    while i < args.len() {
        if is_tainted(tainted, i) {
            i += 1;
            continue;
        }
        let arg = &args[i];
        if let Tail::AfterMarker(marker) = tail {
            if arg == marker {
                roles[i + 1..].fill(Role::Data);
                return roles;
            }
        }
        if arg == "--" {
            if let Tail::AfterScript = tail {
                // The script name follows, then its data.
                roles[(i + 2).min(args.len())..].fill(Role::Data);
                return roles;
            }
            i += 1;
            continue;
        }
        if is_option(arg) {
            if let Some(code) = code_options.iter().find(|code| arg.starts_with(**code)) {
                roles[i] = Role::Code;
                if arg.len() == code.len() && i + 1 < args.len() {
                    roles[i + 1] = Role::Code;
                    i += 1;
                }
                i += 1;
                continue;
            }
            i += if value_options.contains(&long_name(arg)) && !arg.contains('=') {
                2
            } else {
                1
            };
            continue;
        }
        // The script file itself must not come from a value.
        if let Tail::AfterScript = tail {
            roles[i + 1..].fill(Role::Data);
            return roles;
        }
        i += 1;
    }
    roles
}

/// find: starting points, then an expression. A value may be the operand of
/// a test (`-name {{x}}`) but never an operator or a starting point (it
/// could render to `-delete`); `-exec`, `-execdir`, `-ok`, `-okdir` run a
/// command whose own arguments are classified as such.
fn find_roles(args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    const TESTS_WITH_VALUE: &[&str] = &[
        "-name",
        "-iname",
        "-path",
        "-ipath",
        "-wholename",
        "-iwholename",
        "-regex",
        "-iregex",
        "-lname",
        "-ilname",
        "-newer",
        "-anewer",
        "-cnewer",
        "-samefile",
        "-user",
        "-group",
        "-uid",
        "-gid",
        "-type",
        "-xtype",
        "-size",
        "-perm",
        "-mtime",
        "-mmin",
        "-atime",
        "-amin",
        "-ctime",
        "-cmin",
        "-maxdepth",
        "-mindepth",
        "-links",
        "-inum",
        "-used",
        "-fstype",
        "-context",
        "-regextype",
        "-printf",
    ];
    const RUNS: &[&str] = &["-exec", "-execdir", "-ok", "-okdir"];
    let mut roles = vec![Role::Option; args.len()];
    let mut i = 0;
    while i < args.len() {
        if is_tainted(tainted, i) {
            i += 1;
            continue;
        }
        let arg = args[i].as_str();
        if TESTS_WITH_VALUE.contains(&arg) {
            if i + 1 < args.len() {
                roles[i + 1] = Role::Data;
            }
            i += 2;
            continue;
        }
        if RUNS.contains(&arg) {
            let end = (i + 1..args.len())
                .find(|&j| !is_tainted(tainted, j) && (args[j] == ";" || args[j] == "+"))
                .unwrap_or(args.len());
            if i + 1 < end {
                roles[i + 1] = Role::Executable;
                let inner = roles_at(
                    &args[i + 1],
                    &args[i + 2..end],
                    &tainted[i + 2..end],
                    depth + 1,
                );
                roles[i + 2..end].copy_from_slice(&inner);
            }
            i = end + 1;
            continue;
        }
        i += 1;
    }
    roles
}

/// git: `-c name=value` and `--config-env` can run commands (`alias.x=!…`,
/// `core.sshCommand`, `credential.helper`…), so their values are code. The
/// global options and the subcommand are option positions. After the
/// subcommand an operand is data unless its rendered value starts with `-`
/// (`--upload-pack=…`), checked at run time; after `--`, plain data.
fn git_roles(args: &[String], tainted: &[bool]) -> Vec<Role> {
    const GLOBAL_VALUES: &[&str] = &["-C", "--git-dir", "--work-tree", "--namespace"];
    const SUBCOMMAND_VALUES: &[&str] = &[
        "-m",
        "--message",
        "-b",
        "-B",
        "--branch",
        "--author",
        "--date",
        "-t",
        "--track",
    ];
    let mut roles = vec![Role::Option; args.len()];
    let mut i = 0;
    // Global options, up to the subcommand.
    while i < args.len() {
        if is_tainted(tainted, i) {
            i += 1;
            continue;
        }
        let arg = args[i].as_str();
        if arg == "-c" || arg == "--config-env" {
            if i + 1 < args.len() {
                roles[i + 1] = Role::Code;
            }
            i += 2;
            continue;
        }
        if arg.starts_with("--config-env=") || arg.starts_with("--exec-path") {
            roles[i] = Role::Code;
            i += 1;
            continue;
        }
        if is_option(arg) {
            if GLOBAL_VALUES.contains(&long_name(arg)) && !arg.contains('=') {
                if i + 1 < args.len() {
                    roles[i + 1] = Role::Data;
                }
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        break; // the subcommand
    }
    if i >= args.len() || is_tainted(tainted, i) {
        return roles;
    }
    let subcommand = args[i].as_str();
    // Subcommands whose operands are a command to run.
    if subcommand == "submodule" && args.get(i + 1).is_some_and(|next| next == "foreach") {
        roles[i + 2..].fill(Role::Code);
        return roles;
    }
    if subcommand == "bisect" && args.get(i + 1).is_some_and(|next| next == "run") {
        let command = i + 2;
        if command < args.len() {
            roles[command] = Role::Executable;
            let inner = roles_at(
                &args[command],
                &args[command + 1..],
                &tainted[command + 1..],
                1,
            );
            roles[command + 1..].copy_from_slice(&inner);
        }
        return roles;
    }
    if subcommand == "config" {
        // A config value can be a command (`alias.x=!…`, `core.sshCommand`).
        for (j, role) in roles.iter_mut().enumerate().skip(i + 1) {
            *role = if is_tainted(tainted, j) {
                Role::Code
            } else {
                Role::Data
            };
        }
        return roles;
    }
    let code_options = git_command_options(subcommand);
    let mut i = i + 1;
    while i < args.len() {
        let arg = args[i].as_str();
        if !is_tainted(tainted, i) && arg == "--" {
            roles[i + 1..].fill(Role::Data);
            return roles;
        }
        if is_tainted(tainted, i) {
            roles[i] = if is_option(arg) {
                // `--exec={{x}}` / `-x{{x}}`: the value of an option the
                // author wrote; code when that option runs a command.
                if attached_option_matches(arg, code_options) {
                    Role::Code
                } else if attached_value(arg, git_value_letters(subcommand)) {
                    Role::Data
                } else {
                    Role::Option
                }
            } else {
                Role::RuntimeOption
            };
            i += 1;
            continue;
        }
        roles[i] = Role::RuntimeOption;
        if option_in(long_name(arg), code_options) && !arg.contains('=') {
            if i + 1 < args.len() {
                roles[i + 1] = Role::Code;
            }
            i += 2;
            continue;
        }
        if SUBCOMMAND_VALUES.contains(&arg) && i + 1 < args.len() {
            roles[i + 1] = Role::Data;
            i += 2;
            continue;
        }
        i += 1;
    }
    roles
}

/// Short options of a git subcommand that take a value (`commit -m{{msg}}`).
fn git_value_letters(subcommand: &str) -> &'static [char] {
    match subcommand {
        "commit" | "tag" | "merge" | "notes" | "stash" => &['m'],
        "log" | "shortlog" | "rev-list" | "whatchanged" => &['n'],
        _ => &[],
    }
}

/// Options of a git subcommand whose value is a command to run.
fn git_command_options(subcommand: &str) -> &'static [&'static str] {
    match subcommand {
        "rebase" => &["-x", "--exec"],
        "fetch" | "pull" | "ls-remote" => &["--upload-pack"],
        "clone" => &["-u", "--upload-pack", "-c", "--config", "--template"],
        "push" => &["--receive-pack", "--exec"],
        "archive" => &["--exec", "--remote"],
        "difftool" | "mergetool" => &["-x", "--extcmd", "-t", "--tool"],
        "grep" => &["-O", "--open-files-in-pager"],
        "filter-branch" => &[
            "--env-filter",
            "--tree-filter",
            "--index-filter",
            "--parent-filter",
            "--msg-filter",
            "--commit-filter",
            "--tag-name-filter",
        ],
        "send-email" => &["--sendmail-cmd", "--smtp-server", "--to-cmd", "--cc-cmd"],
        _ => &[],
    }
}

/// Whether `arg` is one of `options` with its value attached (`-xVALUE`,
/// `--exec=VALUE`, or an unambiguous long prefix with `=`).
fn attached_option_matches(arg: &str, options: &[&str]) -> bool {
    if arg.starts_with("--") {
        return arg.contains('=') && option_in(long_name(arg), options);
    }
    options
        .iter()
        .any(|option| option.len() == 2 && !option.starts_with("--") && arg.starts_with(option))
}

/// ssh: options can run local commands (`-o ProxyCommand=…`), the
/// destination could render to an option, and everything after it is a
/// command line for the remote shell. No argument is data.
fn ssh_roles(args: &[String], tainted: &[bool]) -> Vec<Role> {
    const VALUES: &[&str] = &[
        "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o", "-p",
        "-Q", "-R", "-S", "-W", "-w",
    ];
    let mut roles = vec![Role::Option; args.len()];
    let mut i = 0;
    while i < args.len() {
        if is_tainted(tainted, i) {
            i += 1;
            continue;
        }
        let arg = args[i].as_str();
        if is_option(arg) {
            i += if VALUES.contains(&arg) { 2 } else { 1 };
            continue;
        }
        roles[i + 1..].fill(Role::Code);
        break;
    }
    roles
}

/// docker / podman: `run`/`create`/`exec` start a program inside a
/// container, classified like a direct command after the image (or
/// container). Options, the image and `--entrypoint` are never values.
fn docker_roles(args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    const GLOBAL_VALUES: &[&str] = &[
        "--context",
        "-c",
        "-H",
        "--host",
        "--config",
        "-l",
        "--log-level",
    ];
    const RUN_VALUES: &[&str] = &[
        "-a",
        "--attach",
        "--add-host",
        "--annotation",
        "--blkio-weight",
        "--cap-add",
        "--cap-drop",
        "--cgroup-parent",
        "--cgroupns",
        "--cidfile",
        "--cpu-period",
        "--cpu-quota",
        "-c",
        "--cpu-shares",
        "--cpus",
        "--cpuset-cpus",
        "--cpuset-mems",
        "--device",
        "--dns",
        "--dns-option",
        "--dns-search",
        "--domainname",
        "--entrypoint",
        "-e",
        "--env",
        "--env-file",
        "--expose",
        "--gpus",
        "--group-add",
        "--health-cmd",
        "--health-interval",
        "--health-retries",
        "--health-timeout",
        "-h",
        "--hostname",
        "--ip",
        "--ip6",
        "--ipc",
        "--isolation",
        "-l",
        "--label",
        "--label-file",
        "--link",
        "--log-driver",
        "--log-opt",
        "--mac-address",
        "-m",
        "--memory",
        "--memory-swap",
        "--mount",
        "--name",
        "--network",
        "--net",
        "--network-alias",
        "--pid",
        "--pids-limit",
        "--platform",
        "-p",
        "--publish",
        "--pull",
        "--restart",
        "--runtime",
        "--security-opt",
        "--shm-size",
        "--stop-signal",
        "--stop-timeout",
        "--sysctl",
        "--tmpfs",
        "--ulimit",
        "-u",
        "--user",
        "--userns",
        "--uts",
        "-v",
        "--volume",
        "--volumes-from",
        "-w",
        "--workdir",
        "--detach-keys",
    ];
    let mut roles = vec![Role::Option; args.len()];
    let mut i = 0;
    while i < args.len() {
        if is_tainted(tainted, i) {
            i += 1;
            continue;
        }
        let arg = args[i].as_str();
        if is_option(arg) {
            i += if GLOBAL_VALUES.contains(&long_name(arg)) && !arg.contains('=') {
                2
            } else {
                1
            };
            continue;
        }
        break;
    }
    if i >= args.len() || is_tainted(tainted, i) {
        return roles;
    }
    // `docker container run`, `docker compose [-f x] run|exec SERVICE`.
    let mut subcommand = args[i].as_str();
    if subcommand == "container" || subcommand == "compose" {
        let group = subcommand;
        i += 1;
        while i < args.len() && !is_tainted(tainted, i) && is_option(&args[i]) {
            let takes = group == "compose"
                && matches!(
                    long_name(&args[i]),
                    "-f" | "--file"
                        | "-p"
                        | "--project-name"
                        | "--profile"
                        | "--env-file"
                        | "--project-directory"
                )
                && !args[i].contains('=');
            i += if takes { 2 } else { 1 };
        }
        if i >= args.len() || is_tainted(tainted, i) {
            return roles;
        }
        subcommand = args[i].as_str();
    }
    if !matches!(subcommand, "run" | "create" | "exec") {
        // Unknown subcommands are not modelled: a value stays out.
        return roles;
    }
    let mut i = i + 1;
    while i < args.len() {
        if is_tainted(tainted, i) {
            i += 1;
            continue;
        }
        let arg = args[i].as_str();
        if arg == "--" {
            i += 1;
            break;
        }
        if is_option(arg) {
            // `--entrypoint PROG` / `--entrypoint=PROG` replaces the image's
            // program (KT-2212 round 13): its value is the program that runs.
            if subcommand != "exec" && long_name(arg) == "--entrypoint" {
                if arg.contains('=') {
                    roles[i] = Role::Executable;
                } else if i + 1 < args.len() {
                    roles[i + 1] = Role::Executable;
                }
            }
            i += if RUN_VALUES.contains(&long_name(arg)) && !arg.contains('=') {
                2
            } else {
                1
            };
            continue;
        }
        break;
    }
    // `i` is the image (run/create) or the container (exec), then the command.
    let command = i + 1;
    if command < args.len() {
        roles[command] = Role::Executable;
        let inner = roles_at(
            &args[command],
            &args[command + 1..],
            &tainted[command + 1..],
            depth + 1,
        );
        roles[command + 1..].copy_from_slice(&inner);
    }
    roles
}

/// npx: `-c`/`--call` take a shell command line; `-p`/`--package` name what
/// gets installed; the first operand is the program, its arguments follow.
fn npx_roles(args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let mut i = 0;
    while i < args.len() {
        if is_tainted(tainted, i) {
            i += 1;
            continue;
        }
        let arg = args[i].as_str();
        if arg == "--" {
            i += 1;
            break;
        }
        if arg == "-c" || arg.starts_with("--call") {
            roles[i] = Role::Code;
            if !arg.contains('=') && i + 1 < args.len() {
                roles[i + 1] = Role::Code;
                i += 1;
            }
            i += 1;
            continue;
        }
        if is_option(arg) {
            i += if (arg == "-p" || arg == "--package") && !arg.contains('=') {
                2
            } else {
                1
            };
            continue;
        }
        break;
    }
    if i < args.len() {
        roles[i] = Role::Executable;
        let inner = roles_at(&args[i], &args[i + 1..], &tainted[i + 1..], depth + 1);
        roles[i + 1..].copy_from_slice(&inner);
    }
    roles
}

// ─── Programs that take code in an option ────────────────────────────────────

/// How the operands (non-option arguments) of a [`flag_roles`] program are read.
#[derive(Clone, Copy)]
enum Operands {
    /// Every operand has this role.
    All(Role),
    /// The first operand is the program to run, the rest are its data.
    ProgramThenData,
    /// The first operand has this role, every later one is code (sqlite3 SQL).
    FirstThenCode(Role),
}

/// A program whose code arrives through options.
struct FlagSpec {
    /// Options whose value (attached after `=` or the next argument) is code.
    code: &'static [&'static str],
    /// Short letters that take code, alone or in a cluster (`rsync -avze`).
    short_code: &'static [char],
    /// `+command` arguments are code (vim).
    plus_is_code: bool,
    /// A templated `NAME=value` operand assigns code (make variables expand
    /// `$(shell …)`).
    assignments_are_code: bool,
    operands: Operands,
    /// Short options taking a plain value (`mysql -u{{user}}`).
    values: &'static [char],
}

fn flag_roles(args: &[String], tainted: &[bool], spec: &FlagSpec) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let mut operand = 0;
    let mut i = 0;
    let operand_role = |index: usize| match spec.operands {
        Operands::All(role) => role,
        Operands::ProgramThenData if index == 0 => Role::Executable,
        Operands::ProgramThenData => Role::Data,
        Operands::FirstThenCode(role) if index == 0 => role,
        Operands::FirstThenCode(_) => Role::Code,
    };
    while i < args.len() {
        let arg = args[i].as_str();
        if is_tainted(tainted, i) {
            if is_option(arg) {
                // `-x{{v}}` / `--opt={{v}}`: the author wrote the option, the
                // value is the outside part.
                let cluster = arg.strip_prefix('-').unwrap_or_default();
                let code = spec.code.iter().any(|option| {
                    arg.starts_with(option) && !arg.starts_with("--")
                        || arg.starts_with(&format!("{option}="))
                }) || (arg.starts_with("--")
                    && arg.contains('=')
                    && option_in(long_name(arg), spec.code))
                    || (!arg.starts_with("--")
                        && cluster
                            .chars()
                            .take_while(|c| c.is_ascii_alphabetic())
                            .any(|c| spec.short_code.contains(&c)));
                roles[i] = if code {
                    Role::Code
                } else if attached_value(arg, spec.values) {
                    Role::Data
                } else {
                    Role::Option
                };
                i += 1;
                continue;
            }
            roles[i] = if (spec.assignments_are_code && is_assignment(arg))
                || (spec.plus_is_code && arg.starts_with('+'))
            {
                Role::Code
            } else {
                operand_role(operand)
            };
            operand += 1;
            i += 1;
            continue;
        }
        if arg == "--" {
            for (j, role) in roles.iter_mut().enumerate().skip(i + 1) {
                *role = match spec.operands {
                    Operands::FirstThenCode(_) => Role::Code,
                    // make still reads `NAME=value` after `--`.
                    _ if spec.assignments_are_code && is_tainted(tainted, j) => {
                        if is_assignment(&args[j]) {
                            Role::Code
                        } else {
                            Role::RuntimeOption
                        }
                    }
                    _ if j == i + 1
                        && matches!(spec.operands, Operands::ProgramThenData)
                        && operand == 0 =>
                    {
                        Role::Executable
                    }
                    _ => Role::Data,
                };
            }
            return roles;
        }
        if spec.plus_is_code && arg.starts_with('+') {
            roles[i] = Role::Code;
            i += 1;
            continue;
        }
        if is_option(arg) {
            let name = long_name(arg);
            if option_in(name, spec.code) {
                roles[i] = Role::Code;
                if !arg.contains('=') && i + 1 < args.len() {
                    roles[i + 1] = Role::Code;
                    i += 1;
                }
                i += 1;
                continue;
            }
            if !arg.starts_with("--") {
                let cluster = arg.strip_prefix('-').unwrap_or_default();
                if let Some((at, c)) = cluster
                    .char_indices()
                    .find(|(_, c)| spec.short_code.contains(c))
                {
                    roles[i] = Role::Code;
                    if at + c.len_utf8() == cluster.len() && i + 1 < args.len() {
                        roles[i + 1] = Role::Code;
                        i += 1;
                    }
                    i += 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }
        roles[i] = operand_role(operand);
        operand += 1;
        i += 1;
    }
    roles
}

/// npm / pnpm / yarn: `exec`, `x`, `dlx` run a program (and `-c`/`--call` a
/// command line), `install`/`add` fetch and run package code, `run` picks a
/// script by name. Other subcommands read operands as data unless they look
/// like options once rendered.
/// npm's commands (`lib/utils/cmd-list.js`): npm 11.21's, plus `hook` (npm
/// 10) and `patch` (npm 12). [`NPM_VERSION_GAPS`] names what each supported
/// npm lacks.
const NPM_COMMANDS: &[&str] = &[
    "access",
    "adduser",
    "approve-scripts",
    "audit",
    "bugs",
    "cache",
    "ci",
    "completion",
    "config",
    "dedupe",
    "deny-scripts",
    "deprecate",
    "diff",
    "dist-tag",
    "docs",
    "doctor",
    "edit",
    "exec",
    "explain",
    "explore",
    "find-dupes",
    "fund",
    "get",
    "help",
    "help-search",
    "hook",
    "init",
    "install",
    "install-ci-test",
    "install-scripts",
    "install-test",
    "link",
    "ll",
    "login",
    "logout",
    "ls",
    "org",
    "outdated",
    "owner",
    "pack",
    "patch",
    "ping",
    "pkg",
    "prefix",
    "profile",
    "prune",
    "publish",
    "query",
    "rebuild",
    "repo",
    "restart",
    "root",
    "run",
    "sbom",
    "search",
    "set",
    "shrinkwrap",
    "stage",
    "star",
    "stars",
    "start",
    "stop",
    "team",
    "test",
    "token",
    "trust",
    "undeprecate",
    "uninstall",
    "unpublish",
    "unstar",
    "update",
    "version",
    "view",
    "whoami",
];

/// npm's command aliases (npm 11.21, `lib/utils/cmd-list.js`). npm 10 has
/// `run-script` as the command and `run` as its alias: one name to Kronn.
const NPM_ALIASES: &[(&str, &str)] = &[
    ("u", "update"),
    ("ic", "ci"),
    ("innit", "init"),
    ("ogr", "org"),
    ("add", "install"),
    ("add-user", "adduser"),
    ("author", "owner"),
    ("c", "config"),
    ("cit", "install-ci-test"),
    ("clean-install", "ci"),
    ("clean-install-test", "install-ci-test"),
    ("create", "init"),
    ("ddp", "dedupe"),
    ("dist-tags", "dist-tag"),
    ("find", "search"),
    ("hlep", "help"),
    ("home", "docs"),
    ("i", "install"),
    ("in", "install"),
    ("ins", "install"),
    ("inst", "install"),
    ("insta", "install"),
    ("instal", "install"),
    ("install-clean", "ci"),
    ("isnt", "install"),
    ("isnta", "install"),
    ("isntal", "install"),
    ("isntall", "install"),
    ("isntall-clean", "ci"),
    ("issues", "bugs"),
    ("it", "install-test"),
    ("info", "view"),
    ("la", "ll"),
    ("list", "ls"),
    ("ln", "link"),
    ("r", "uninstall"),
    ("rb", "rebuild"),
    ("remove", "uninstall"),
    ("rm", "uninstall"),
    ("rum", "run"),
    ("run-script", "run"),
    ("s", "search"),
    ("se", "search"),
    ("show", "view"),
    ("sit", "install-ci-test"),
    ("t", "test"),
    ("tst", "test"),
    ("udpate", "update"),
    ("un", "uninstall"),
    ("unlink", "uninstall"),
    ("up", "update"),
    ("upgrade", "update"),
    ("urn", "run"),
    ("v", "view"),
    ("verison", "version"),
    ("why", "explain"),
    ("x", "exec"),
];

/// The npm versions a user may run, with the names of [`NPM_COMMANDS`] and
/// [`NPM_ALIASES`] each one lacks: npm 10 (bundled with Node 22), npm 11
/// (Node 24 and 26) and npm 12 (the latest). A word is read as every one of
/// them reads it ([`npm_command`]): which prefix is unique depends on the list.
const NPM_VERSION_GAPS: &[&[&str]] = &[
    &[
        "approve-scripts",
        "deny-scripts",
        "install-scripts",
        "patch",
        "stage",
        "trust",
        "u",
        "undeprecate",
    ],
    &["hook", "patch"],
    &[
        "add-user",
        "adduser",
        "hook",
        "shrinkwrap",
        "star",
        "stars",
        "unstar",
    ],
];

/// The npm command a word names, as npm reads it (KT-2212 round 13): an exact
/// command or alias, else an unambiguous prefix of one (npm's `abbrev`: `npm
/// exe curl` is `npm exec curl`), then the alias resolved. Any prefix of
/// `exec` of three letters or more is `exec`. `None` for a word npm refuses.
///
/// KT-2584: read with the list of each supported npm ([`NPM_VERSION_GAPS`]),
/// keeping the reading that runs the most (`ad` is `add`, so `install`, in
/// npm 12 alone), and a camelCase word as npm spells it (`cleanInstall` is
/// `clean-install`, so `ci`); a word npm's spelling misses is still read in
/// lower case, which only ever reads more.
fn npm_command(word: &str) -> Option<&'static str> {
    let kebab = word.chars().fold(String::new(), |mut out, c| {
        if c.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
        out
    });
    npm_command_in_versions(&kebab).or_else(|| npm_command_in_versions(&word.to_ascii_lowercase()))
}

/// [`npm_command`] for one spelling: the reading of the supported npm that
/// runs the most ([`npm_command_weight`]).
fn npm_command_in_versions(word: &str) -> Option<&'static str> {
    if word.len() >= 3 && "exec".starts_with(word) {
        return Some("exec");
    }
    NPM_VERSION_GAPS
        .iter()
        .filter_map(|gaps| npm_command_in(word, gaps))
        .max_by_key(|command| npm_command_weight(command))
}

/// How much an npm command runs from its arguments, so a word read
/// differently by two npm versions keeps the stricter reading.
fn npm_command_weight(command: &str) -> u8 {
    match command {
        "exec" | "explore" => 4,
        "init" => 3,
        "install" | "install-test" | "install-ci-test" | "ci" | "update" | "link" => 2,
        "run" => 1,
        _ => 0,
    }
}

/// A word as one npm reads it, without the names it lacks (`gaps`).
fn npm_command_in(word: &str, gaps: &[&str]) -> Option<&'static str> {
    let names = NPM_COMMANDS
        .iter()
        .copied()
        .chain(NPM_ALIASES.iter().map(|(alias, _)| *alias))
        .filter(|name| !gaps.contains(name));
    let name = match names.clone().find(|name| *name == word) {
        Some(name) => name,
        None => {
            let mut prefixed = names.filter(|name| name.starts_with(word));
            let first = prefixed.next()?;
            if prefixed.next().is_some() || word.is_empty() {
                return None;
            }
            first
        }
    };
    Some(
        NPM_ALIASES
            .iter()
            .find(|(alias, _)| *alias == name)
            .map_or(name, |(_, command)| command),
    )
}

/// pnpm's own commands and their aliases (pnpm 9-11, the ones it passes to npm
/// included). Any other first word runs a package script of that name or, when
/// there is none, a program (`pnpm curl …` runs `curl`, pnpm's
/// `fallbackCommandUsed`), so it is read as `pnpm exec` (KT-2212 round 13).
/// Round 14: synced with pnpm 11, where `start`, `test`/`t`/`tst`, `server`,
/// `doctor` and `add-user` go through that fallback and `x` is no command. So
/// a script shorthand (`pnpm build`, `pnpm test`) is left to a human by a
/// level; `pnpm run <script>` is not. Round 15: `pm` is no command (pnpm drops
/// a leading `pm` and parses the rest; anywhere else it is an unknown word, so
/// the fallback), and `with` runs a pnpm argv again (its own arm below).
///
/// KT-2584: a word counts only when every supported pnpm treats it as its own
/// command: pnpm 9, 10 and 11 (the latest of each) and 12, checked by running
/// each word with a program of that name on PATH. `approve-builds`,
/// `ignored-builds` (pnpm 9), `clean`, `purge`, `dist-tags`, `owners`,
/// `pack-app`, `peers`, `runtime`, `rt`, `sbom` (pnpm 9 and 10), `ss` and
/// `undeprecate` (no command before pnpm 11) went through the fallback in
/// some of them, so they left the list; `clean-install`, `doctor`, `get` and
/// `set` are commands in all four. So is `restart`, but it runs the package's
/// `stop`, `restart` and `start` scripts: it stays off the list, so a level
/// leaves it to a human as it does `pnpm start`. `with` (pnpm 11 and 12) stays
/// for its arm, which also reads it as the program pnpm 9 and 10 run. The
/// words pnpm 9 and 10 hand to npm are commands only as the first argument
/// ([`PNPM_FIRST_WORD_COMMANDS`]).
const PNPM_COMMANDS: &[&str] = &[
    "access",
    "add",
    "adduser",
    "audit",
    "bin",
    "bugs",
    "c",
    "cache",
    "cat-file",
    "cat-index",
    "ci",
    "clean-install",
    "completion",
    "config",
    "create",
    "dedupe",
    "deploy",
    "deprecate",
    "dislink",
    "dist-tag",
    "dlx",
    "docs",
    "doctor",
    "edit",
    "env",
    "exec",
    "fetch",
    "find",
    "find-hash",
    "get",
    "help",
    "home",
    "i",
    "ic",
    "import",
    "info",
    "init",
    "install",
    "install-clean",
    "install-test",
    "issues",
    "it",
    "la",
    "licenses",
    "link",
    "list",
    "ll",
    "ln",
    "login",
    "logout",
    "ls",
    "m",
    "multi",
    "outdated",
    "owner",
    "pack",
    "patch",
    "patch-commit",
    "patch-remove",
    "ping",
    "pkg",
    "prefix",
    "profile",
    "prune",
    "publish",
    "rb",
    "rebuild",
    "recursive",
    "remove",
    "repo",
    "rm",
    "root",
    "run",
    "run-script",
    "s",
    "se",
    "search",
    "self-update",
    "set",
    "set-script",
    "setup",
    "show",
    "star",
    "stars",
    "store",
    "team",
    "token",
    "un",
    "uni",
    "uninstall",
    "unlink",
    "unpublish",
    "unstar",
    "up",
    "update",
    "upgrade",
    "v",
    "version",
    "view",
    "whoami",
    "why",
    "with",
];

/// The words pnpm 9 and 10 pass to npm (their `passThruToNpm` switch), which
/// only reads the first argument: after an option (`pnpm --silent view x`)
/// they go through the fallback there (KT-2584).
const PNPM_FIRST_WORD_COMMANDS: &[&str] = &[
    "access",
    "adduser",
    "bugs",
    "deprecate",
    "dist-tag",
    "docs",
    "edit",
    "find",
    "home",
    "info",
    "issues",
    "login",
    "logout",
    "owner",
    "ping",
    "prefix",
    "profile",
    "pkg",
    "repo",
    "s",
    "se",
    "search",
    "set-script",
    "show",
    "star",
    "stars",
    "team",
    "token",
    "unpublish",
    "unstar",
    "v",
    "version",
    "view",
    "whoami",
];

/// The subcommand a package manager reads in `word` (KT-2212 round 13): npm's
/// command ([`npm_command`]), `exec` for a word pnpm does not know
/// ([`PNPM_COMMANDS`]), else the word itself.
fn package_subcommand(name: &str, word: &str) -> String {
    match name {
        "npm" => npm_command(word).map_or_else(|| word.to_owned(), str::to_owned),
        "pnpm" if !PNPM_COMMANDS.contains(&word) => "exec".to_owned(),
        "bun" if !BUN_COMMANDS.contains(&word) => "exec".to_owned(),
        _ => word.to_owned(),
    }
}

/// bun's own commands (bun 1.x). bun runs any other first word as a package
/// script, a file or a package binary; whether it then falls back to a program
/// on PATH could not be checked (no bun here, KT-2212 round 14), so such a word
/// is read as `bun exec`, as pnpm's fallback is: fail closed.
const BUN_COMMANDS: &[&str] = &[
    "a",
    "add",
    "audit",
    "build",
    "c",
    "completions",
    "create",
    "discord",
    "exec",
    "feedback",
    "getcompletes",
    "help",
    "i",
    "info",
    "init",
    "install",
    "link",
    "outdated",
    "patch",
    "patch-commit",
    "pm",
    "publish",
    "remove",
    "repl",
    "rm",
    "run",
    "test",
    "unlink",
    "update",
    "upgrade",
    "why",
    "x",
];

/// pnpm options whose value is the next argument (pnpm 11, KT-2212 round 14).
/// KT-2584: those that take one in pnpm 9, 10, 11 and 12 alike, checked as
/// `pnpm <option> <word> install` (which runs `install` only when the option
/// took the word). `--state-dir`, `--userconfig`, `--npmrc-auth-file`,
/// `--http-proxy`, `--no-proxy`, `--lockfile-dir`, `--env-file` and
/// `--workspace-concurrency` take one in some versions only, or depending on
/// the value: unknown, so read both ways ([`package_manager_readings`]).
const PNPM_VALUE_OPTIONS: &[&str] = &[
    "-C",
    "--dir",
    "--prefix",
    "-F",
    "--filter",
    "--filter-prod",
    "--loglevel",
    "--reporter",
    "--test-pattern",
    "--changed-files-ignore-pattern",
    "--store-dir",
    "--registry",
    "--https-proxy",
    "--workspace-packages",
    "--modules-dir",
    "--virtual-store-dir",
    "--global-dir",
    "--cache-dir",
];

/// pnpm flags (no value) that may come before its command. KT-2584: the
/// global flags pnpm 12 lists that are flags in pnpm 9, 10 and 11 too.
const PNPM_FLAGS: &[&str] = &[
    "-w",
    "--workspace-root",
    "-r",
    "--recursive",
    "-s",
    "--silent",
    "--stream",
    "--parallel",
    "--aggregate-output",
    "--no-color",
    "--use-stderr",
    "--frozen-lockfile",
    "--offline",
    "--prefer-offline",
    "--if-present",
    "--no-bail",
    "--bail",
    "-h",
    "--help",
    "-v",
    "--version",
    "-y",
    "--yes",
    "--ignore-workspace",
    "--fail-if-no-match",
    "--no-fail-if-no-match",
    "--include-workspace-root",
    "--no-include-workspace-root",
    "--sort",
    "--no-sort",
    "--reverse",
];

/// pnpm's `--color`: `[Boolean, "always", "auto", "never"]`, so it takes the
/// next word only when that word is one of these (nopt's typed array).
const PNPM_COLOR_VALUES: &[&str] = &["always", "auto", "never"];

/// npm and pnpm options whose value is a program npm starts (KT-2212 round
/// 14): `browser` (docs, bugs, repo and help, through a shell), `editor`
/// (edit), `shell` and `script-shell` (run-script, explore, exec) and `git`.
/// An `.npmrc` can set them too, which no argv shows (a documented residual).
const PACKAGE_PROGRAM_OPTIONS: &[&str] = &["browser", "editor", "shell", "script-shell", "git"];

/// Whether `arg` sets one of [`PACKAGE_PROGRAM_OPTIONS`] as npm's option
/// parser (nopt) reads it (KT-2212 round 15): every leading dash is stripped
/// (`-browser=x`, `---git=x`), a value after `=` is split off, any `no-`
/// prefix is dropped (`--no-browser=x` still sets it to `x`), and a unique
/// abbreviation names the option (`--br`, `--edito`, `--scr`). A prefix of at
/// least two letters of one of these names counts, even where nopt would find
/// it ambiguous: reading one more line as a program is the safe direction.
fn names_a_program_option(arg: &str) -> bool {
    arg.starts_with('-') && program_option_key(arg)
}

/// Whether `key` (an option or a `config set` key, with or without its
/// `=value`) names one of [`PACKAGE_PROGRAM_OPTIONS`] as nopt reads a name:
/// leading dashes and `no-` prefixes dropped, case folded, a prefix of at
/// least two letters counting. Round 17: compared on letters and digits only,
/// so pnpm's camelCase (`scriptShell`) and npm's padded keys match too.
fn program_option_key(key: &str) -> bool {
    let name = key
        .split('=')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_start_matches('-')
        .to_ascii_lowercase();
    let mut name = name.as_str();
    while let Some(rest) = name.strip_prefix("no-") {
        name = rest;
    }
    let fold =
        |text: &str| -> String { text.chars().filter(char::is_ascii_alphanumeric).collect() };
    let name = fold(name);
    !name.is_empty()
        && PACKAGE_PROGRAM_OPTIONS.iter().any(|option| {
            let option = fold(option);
            option == name || (name.len() >= 2 && option.starts_with(&name))
        })
}

/// Where the keys of a `config set` start: `npm config set`, `npm c set`,
/// `npm set`, `pnpm config set`, `pnpm set` (KT-2212 round 16, S4). The first
/// such form counts, wherever it sits. Round 17: a run value after `config`
/// may render `set` (`npm config {{op}} browser curl`).
fn config_set_keys(args: &[String], tainted: &[bool]) -> Option<usize> {
    (0..args.len()).find_map(|j| match args[j].trim().to_ascii_lowercase().as_str() {
        "config" | "c"
            if args.get(j + 1).is_some_and(|next| next.trim() == "set")
                || is_tainted(tainted, j + 1) =>
        {
            Some(j + 2)
        }
        "set" => Some(j + 1),
        _ => None,
    })
}

/// pnpm's words that skip to the next one as the command (`pnpm recursive exec
/// curl`).
const PNPM_RECURSIVE: &[&str] = &["recursive", "m", "multi"];

/// The argument pnpm's fallback runs: the first one that does not start with
/// `-`, after an optional `--` (pnpm 11's `params2`).
fn pnpm_fallback_program(args: &[String]) -> Option<usize> {
    let mut j = 0;
    while j < args.len() && args[j].starts_with('-') && args[j] != "--" {
        j += 1;
    }
    if j < args.len() && args[j] == "--" {
        j += 1;
    }
    (j < args.len()).then_some(j)
}

fn package_manager_roles(name: &str, args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    let mut roles = package_manager_readings(name, args, tainted, depth);
    // A program named by an option's value, wherever it sits (`npm docs x
    // --browser=curl`, `npm edit x --editor curl`).
    if matches!(name, "npm" | "pnpm") {
        for j in 0..args.len() {
            if is_tainted(tainted, j) || !names_a_program_option(&args[j]) {
                continue;
            }
            if args[j].contains('=') {
                roles[j] = Role::Executable;
            } else if j + 1 < args.len() {
                roles[j + 1] = Role::Executable;
            }
        }
        // Round 16 (S4): `config set browser curl`, `set script-shell=curl`
        // write the same option to the user's config. Every word after the
        // `set` that names one is a key (no pairing is assumed, so an option
        // in between hides nothing): its value is a program.
        if let Some(keys) = config_set_keys(args, tainted) {
            for j in keys..args.len() {
                // A run value may render any key: its value fails closed.
                let key = is_tainted(tainted, j)
                    || (!args[j].starts_with('-') && program_option_key(&args[j]));
                if !key {
                    continue;
                }
                // Round 17: a run value may hold `key=value` itself
                // (`set {{kv}}`), so it fails closed even with no `=`.
                if args[j].contains('=') || is_tainted(tainted, j) {
                    roles[j] = Role::Executable;
                }
                if !args[j].contains('=') && j + 1 < args.len() {
                    roles[j + 1] = Role::Executable;
                }
            }
        }
    }
    roles
}

/// What an option before the command does in one reading of the line.
#[derive(Clone, Copy, PartialEq)]
enum Took {
    /// The option at this position takes the next argument.
    Next(usize),
    /// The option at this position, which usually takes one, takes none.
    Nothing(usize),
}

/// KT-2584: an option before the command whose arity Kronn does not know may
/// take the next word as its value, so the command may be any later word: an
/// npm option other than `--prefix` and `-w`/`--workspace` (npm 10-12 parse
/// hundreds), or a pnpm option in neither [`PNPM_VALUE_OPTIONS`] nor
/// [`PNPM_FLAGS`] (pnpm 12 reads the command after an option's value, pnpm 9-11
/// may not). Each such position is read with the words before it joined to
/// the option they follow (`npm --tag view explore x …` as `--tag=view
/// explore x …`), and every argument keeps its strictest role.
fn package_manager_readings(
    name: &str,
    args: &[String],
    tainted: &[bool],
    depth: usize,
) -> Vec<Role> {
    merged_readings(name, args, tainted, depth, false)
}

/// [`package_manager_readings`]. Of the ways to read the words before the same
/// command, the first one visited is kept; `every_path` keeps them all, for the
/// test that compares the roles of both over short lines.
fn merged_readings(
    name: &str,
    args: &[String],
    tainted: &[bool],
    depth: usize,
    every_path: bool,
) -> Vec<Role> {
    let mut roles = package_manager_command_roles(name, args, tainted, depth);
    if !matches!(name, "npm" | "pnpm") {
        return roles;
    }
    let known_value = |option: &str| match name {
        "npm" => matches!(option, "--prefix" | "-w" | "--workspace"),
        _ => PNPM_VALUE_OPTIONS.contains(&option),
    };
    // pnpm's `--color` takes only one of its enum words, which no reading
    // changes.
    let known_flag =
        |option: &str| name == "pnpm" && (PNPM_FLAGS.contains(&option) || option == "--color");
    // Every way to read the words before the command, one per command position.
    // An option of unknown arity takes the next word, another option included
    // (`npm --cache --prefix exec …` runs `exec`), or nothing.
    let mut readings: Vec<(usize, Vec<Took>)> = Vec::new();
    let start = usize::from(name == "pnpm" && args.first().is_some_and(|arg| arg == "pm"));
    let mut reached = vec![false; args.len()];
    let mut open = vec![(start, Vec::new())];
    while let Some((j, took)) = open.pop() {
        if j >= args.len() || (std::mem::replace(&mut reached[j], true) && !every_path) {
            continue;
        }
        let arg = args[j].as_str();
        // `--` ends the options: the command is the word after it.
        if !is_tainted(tainted, j) && arg == "--" {
            if j + 1 < args.len() && (!std::mem::replace(&mut reached[j + 1], true) || every_path) {
                readings.push((j + 1, took));
            }
            continue;
        }
        if is_tainted(tainted, j) || !is_option(arg) {
            readings.push((j, took));
            continue;
        }
        let option = long_name(arg);
        let next = args.get(j + 1).map(String::as_str);
        let enum_value = name == "pnpm"
            && option == "--color"
            && next.is_some_and(|next| PNPM_COLOR_VALUES.contains(&next));
        let mut then = |step: usize, how: Option<Took>| {
            let mut took = took.clone();
            took.extend(how);
            open.push((j + step, took));
        };
        if arg.contains('=') || (known_flag(option) && !enum_value) {
            then(1, None);
        } else if known_value(option) || enum_value {
            // npm's take an option too; a pnpm String option may not. None
            // takes `--`, which ends the options (npm's nopt; `-C --` run
            // on pnpm 9 to 12).
            let ends = next == Some("--");
            if ends || (name == "pnpm" && !enum_value && next.is_some_and(is_option)) {
                then(1, Some(Took::Nothing(j)));
            }
            if !ends {
                then(2, None);
            }
        } else {
            if next.is_some_and(|next| next != "--") && !is_tainted(tainted, j + 1) {
                then(2, Some(Took::Next(j)));
            }
            then(1, None);
        }
    }
    readings.sort_by_key(|(command, _)| *command);
    if readings.len() < 2
        && readings
            .iter()
            .all(|(command, took)| took.is_empty() && !(name == "npm" && *command > 0))
    {
        return roles;
    }
    for (command, took) in &readings {
        let mut takes = vec![None; args.len()];
        for how in took {
            let (Took::Next(at) | Took::Nothing(at)) = *how;
            takes[at] = Some(*how);
        }
        let mut joined: Vec<String> = Vec::new();
        let mut joined_tainted: Vec<bool> = Vec::new();
        let mut origin: Vec<Vec<usize>> = Vec::new();
        for (p, arg) in args.iter().enumerate() {
            let as_value = p > 0 && takes[p - 1] == Some(Took::Next(p - 1)) && !origin.is_empty();
            if as_value {
                let last = joined.len() - 1;
                joined[last] = format!("{}={arg}", joined[last]);
                joined_tainted[last] |= is_tainted(tainted, p);
                origin[last].push(p);
                continue;
            }
            // The option right before the command takes no value here.
            let takes_nothing = takes[p] == Some(Took::Nothing(p));
            let before_command = p + 1 == *command
                && arg != "--"
                && !is_tainted(tainted, p)
                && is_option(arg)
                && !arg.contains('=')
                && !known_value(long_name(arg))
                && !known_flag(long_name(arg));
            joined.push(if before_command || takes_nothing {
                format!("{arg}=")
            } else {
                arg.clone()
            });
            joined_tainted.push(is_tainted(tainted, p));
            origin.push(vec![p]);
        }
        let reading = package_manager_command_roles(name, &joined, &joined_tainted, depth);
        for (q, positions) in origin.iter().enumerate() {
            for &p in positions {
                roles[p] = stricter(roles[p], reading[q]);
            }
        }
    }
    roles
}

/// The role that leaves a value less room ([`package_manager_readings`]).
fn stricter(a: Role, b: Role) -> Role {
    let rank = |role: Role| match role {
        Role::Data => 0,
        Role::RuntimeOption => 1,
        Role::Unmodelled => 2,
        Role::Option => 3,
        Role::Code => 4,
        Role::Executable => 5,
    };
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

fn package_manager_command_roles(
    name: &str,
    args: &[String],
    tainted: &[bool],
    depth: usize,
) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    // pnpm drops a leading `pm` and parses the rest (KT-2212 round 15).
    let mut i = usize::from(name == "pnpm" && args.first().is_some_and(|arg| arg == "pm"));
    let mut unknown_option = false;
    // Round 16 (B2): a pnpm String option never takes a word that looks like
    // an option, and no option takes `--` (nopt), where this table would: the
    // command pnpm reads may then differ from ours, so its fallback program
    // fails closed (`pnpm --reporter --test-pattern env -- curl`).
    let mut misread_value = false;
    loop {
        while i < args.len() {
            if is_tainted(tainted, i) {
                i += 1;
                continue;
            }
            let arg = args[i].as_str();
            if is_option(arg) {
                let option = long_name(arg);
                let takes_value = if name == "pnpm" {
                    if option == "--color" {
                        // N-b: a value only when the next word is one of the
                        // enum's (`pnpm --color always install`).
                        !arg.contains('=')
                            && args
                                .get(i + 1)
                                .is_some_and(|next| PNPM_COLOR_VALUES.contains(&next.as_str()))
                    } else {
                        if !PNPM_VALUE_OPTIONS.contains(&option) && !PNPM_FLAGS.contains(&option) {
                            unknown_option = true;
                        }
                        let takes = PNPM_VALUE_OPTIONS.contains(&option);
                        if takes && !arg.contains('=') {
                            // `--filter` takes an array, which keeps a dash
                            // word as today; `--` is never a value.
                            let array = matches!(option, "-F" | "--filter" | "--filter-prod");
                            if args.get(i + 1).is_some_and(|next| {
                                next == "--" || (!array && next.starts_with('-'))
                            }) {
                                misread_value = true;
                            }
                        }
                        takes
                    }
                } else {
                    matches!(
                        option,
                        "--prefix"
                            | "-C"
                            | "--dir"
                            | "--workspace"
                            | "-w"
                            | "--filter"
                            | "-F"
                            | "--cwd"
                    )
                } && !arg.contains('=');
                i += if takes_value { 2 } else { 1 };
                continue;
            }
            break;
        }
        // `pnpm recursive exec …`: pnpm skips that word.
        if name == "pnpm" && i < args.len() && PNPM_RECURSIVE.contains(&args[i].as_str()) {
            i += 1;
            continue;
        }
        break;
    }
    // The argv pnpm parses, after a leading `pm` it drops.
    let start = usize::from(name == "pnpm" && args.first().is_some_and(|arg| arg == "pm"));
    // KT-2584: pnpm 9 and 10 drop no `pm`: their fallback runs it.
    if start == 1 {
        roles[0] = Role::Executable;
    }
    // Round 16 (B2) and round 15 (N-a): a value pnpm would not take, or options
    // pnpm does not model unless every other word is a pnpm command, make the
    // fallback's program a program. Round 17: decided before the command word,
    // which the options may all have taken (`pnpm --reporter --filter -C curl`).
    if name == "pnpm" && (misread_value || unknown_option) {
        let all_commands = !misread_value
            && (start..args.len())
                .filter(|&j| !is_option(&args[j]))
                .all(|j| !is_tainted(tainted, j) && PNPM_COMMANDS.contains(&args[j].as_str()));
        if !all_commands {
            if let Some(first) = pnpm_fallback_program(&args[start..]) {
                roles[start + first] = Role::Executable;
            }
        }
    }
    if i >= args.len() || is_tainted(tainted, i) {
        return roles;
    }
    let word = args[i].as_str();
    let mut subcommand = package_subcommand(name, word);
    // KT-2584: pnpm 9 and 10 hand these words to npm only as the very first
    // argument; after an option they are unknown words, so the fallback.
    if name == "pnpm" && i != 0 && PNPM_FIRST_WORD_COMMANDS.contains(&word) {
        subcommand = "exec".to_owned();
    }
    let rest = i + 1;
    // `pnpm curl …`: a word pnpm does not know runs that program (KT-2212
    // round 13), the word itself in the program position. Round 14: pnpm's
    // fallback runs the first argument that does not start with `-` (pnpm's
    // `params2`), even one the table read as an option's value (`pnpm -C
    // curl start` runs `curl start`).
    if name == "pnpm" && subcommand == "exec" && word != "exec" {
        roles[i] = Role::Executable;
        let inner = roles_at(word, &args[rest..], &tainted[rest..], depth + 1);
        roles[rest..].copy_from_slice(&inner);
        if let Some(first) = pnpm_fallback_program(&args[start..]) {
            roles[start + first] = Role::Executable;
        }
        return roles;
    }
    // An option pnpm does not model may take the word after it as its value:
    // the command is then the next word, which fails closed when pnpm does not
    // know it either (`pnpm --unknown install curl`).
    if name == "pnpm" && unknown_option {
        if let Some(next) = (rest..args.len()).find(|&j| !is_option(&args[j])) {
            if !is_tainted(tainted, next) && !PNPM_COMMANDS.contains(&args[next].as_str()) {
                roles[next] = Role::Executable;
            }
        }
    }
    let subcommand = subcommand.as_str();
    if let Some(offset) = initializer(name, subcommand, &args[rest..]) {
        roles[rest + offset] = Role::Executable;
        return roles;
    }
    match subcommand {
        // npm 11's explore joins every argument after the package name into a
        // shell line (explore.js, through run-script).
        "explore" if name == "npm" => {
            if let Some(package) = (rest..args.len()).find(|&j| !is_option(&args[j])) {
                roles[package + 1..].fill(Role::Code);
            }
        }
        // Round 15: `pnpm with current|<version> <argv>` runs that pnpm argv
        // (again, or with another pnpm version): read it as a fresh one.
        "with" if name == "pnpm" => {
            // KT-2584: pnpm 9 and 10 know no `with`: their fallback runs it.
            roles[i] = Role::Executable;
            if rest < args.len() {
                roles[rest] = if is_tainted(tainted, rest) {
                    Role::Executable
                } else {
                    Role::Data
                };
                let inner =
                    package_manager_roles(name, &args[rest + 1..], &tainted[rest + 1..], depth + 1);
                roles[rest + 1..].copy_from_slice(&inner);
            }
        }
        "exec" if name == "yarn" => roles[rest..].fill(Role::Code),
        "exec" | "x" | "dlx" => {
            let inner = npx_roles(&args[rest..], &tainted[rest..], depth + 1);
            roles[rest..].copy_from_slice(&inner);
        }
        // KT-2584: `install-test` (`it`) installs its arguments too.
        "install" | "i" | "add" | "ci" | "clean-install" | "install-clean" | "ic" | "update"
        | "up" | "upgrade" | "link" | "install-test" | "install-ci-test" | "it" => {
            for (j, role) in roles.iter_mut().enumerate().skip(rest) {
                *role = if is_tainted(tainted, j) {
                    Role::Executable
                } else {
                    Role::Data
                };
            }
        }
        "run" | "run-script" | "rr" => {
            // The script name selects code; values go after `--`.
            let dash = (rest..args.len()).find(|&j| !is_tainted(tainted, j) && args[j] == "--");
            if let Some(dash) = dash {
                roles[dash + 1..].fill(Role::Data);
            }
        }
        _ if name == "yarn" && !matches!(subcommand, "info" | "why" | "list" | "outdated") => {
            // `yarn <script>` runs a script by name.
        }
        _ => {
            for (j, role) in roles.iter_mut().enumerate().skip(rest) {
                *role = if is_tainted(tainted, j) {
                    Role::RuntimeOption
                } else {
                    Role::Data
                };
            }
        }
    }
    roles
}

/// Interpreters and evaluators without a modelled argv: a value anywhere in
/// their arguments is refused rather than assumed to be data.
const UNMODELLED_EVALUATORS: &[&str] = &[
    "bc",
    "dc",
    "expect",
    "julia",
    "ghci",
    "runghc",
    "runhaskell",
    "racket",
    "guile",
    "sbcl",
    "clisp",
    "ecl",
    "erl",
    "escript",
    "elixir",
    "iex",
    "groovy",
    "scala",
    "kotlin",
    "kotlinc",
    "jshell",
    "swift",
    "ocaml",
    "jjs",
    "rhino",
    "tcc",
    "emacs",
    "ed",
    "cmd",
    "wscript",
    "cscript",
    "mshta",
    "crontab",
    "at",
    "batch",
];

/// Programs whose operands are neither code nor paths: a value can only be
/// printed, compared or formatted. Programs that read a path (`cat`, `grep`,
/// `jq`), write one (`cp`, `tee`, `rm`, `chmod`) or read the environment
/// (`printenv`) need a human's approval for a value.
pub const DATA_ONLY_PROGRAMS: &[&str] = &[
    "echo", "printf", "test", "[", "true", "false", "basename", "dirname", "seq", "date",
];

/// Whether `cmd` is a data-only program. The exact base name is compared,
/// without the version-suffix stripping of [`normalize_command`]: `diff3`
/// (which takes `--diff-program`) is not `diff`.
pub(crate) fn is_data_only(cmd: &str) -> bool {
    DATA_ONLY_PROGRAMS.contains(&exact_base(cmd).as_str())
}

/// The base name of `cmd`, lowercased, without `.exe` or version stripping.
fn exact_base(cmd: &str) -> String {
    let base = cmd
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    base.strip_suffix(".exe").unwrap_or(&base).to_string()
}

/// An interpreter with no modelled argv (see [`UNMODELLED_EVALUATORS`]).
pub(crate) fn is_unmodelled_evaluator(name: &str) -> bool {
    UNMODELLED_EVALUATORS.contains(&name)
}

fn flag_spec(name: &str) -> Option<FlagSpec> {
    let spec = |code, short_code, operands| FlagSpec {
        code,
        short_code,
        plus_is_code: false,
        assignments_are_code: false,
        operands,
        values: &[],
    };
    Some(match name {
        "make" | "gmake" | "bmake" => FlagSpec {
            code: &["--eval", "-E"],
            short_code: &[],
            plus_is_code: false,
            assignments_are_code: true,
            operands: Operands::All(Role::RuntimeOption),
            values: &[],
        },
        "gdb" => spec(
            &[
                "-ex",
                "--ex",
                "-iex",
                "--iex",
                "--eval-command",
                "--init-eval-command",
                "-x",
                "--command",
                "-ix",
                "--init-command",
                "-p",
                "--pid",
                "-eval-command",
                "-init-eval-command",
                "-command",
                "-init-command",
            ],
            &[],
            Operands::ProgramThenData,
        ),
        "tar" | "gtar" | "bsdtar" => FlagSpec {
            values: &['f', 'C', 'T', 'X', 'b'],
            ..spec(
                &[
                    "--to-command",
                    "--checkpoint-action",
                    "--use-compress-program",
                    "-I",
                    "--rsh-command",
                    "--info-script",
                    "--new-volume-script",
                    "-F",
                ],
                &['I', 'F'],
                Operands::All(Role::RuntimeOption),
            )
        },
        // BSD `script [opts] file [command ...]` runs the operands after the
        // file, so only the first operand can be a value.
        "script" => spec(
            &["-c", "--command"],
            &[],
            Operands::FirstThenCode(Role::RuntimeOption),
        ),
        "su" => spec(
            &[
                "-c",
                "--command",
                "-s",
                "--shell",
                "-C",
                "--session-command",
            ],
            &[],
            Operands::All(Role::Option),
        ),
        "scp" => FlagSpec {
            values: &['P', 'i', 'l', 'c'],
            ..spec(&["-o", "-S", "-F", "-J"], &[], Operands::All(Role::Option))
        },
        "sftp" => FlagSpec {
            values: &['P', 'i', 'l', 'B', 'R'],
            ..spec(
                &["-o", "-S", "-F", "-b", "-D", "-J"],
                &[],
                Operands::All(Role::RuntimeOption),
            )
        },
        "rsync" => spec(
            &["--rsh", "--rsync-path"],
            &['e'],
            Operands::All(Role::RuntimeOption),
        ),
        "curl" => FlagSpec {
            values: &[
                'H', 'd', 'u', 'o', 'A', 'X', 'e', 'b', 'F', 'T', 'm', 'x', 'w',
            ],
            ..spec(&["-K", "--config"], &[], Operands::All(Role::RuntimeOption))
        },
        "vim" | "vi" | "nvim" | "ex" | "view" | "gvim" | "vimdiff" => FlagSpec {
            code: &["-c", "--cmd", "-S", "-u", "-U", "-s", "-w", "-W"],
            short_code: &[],
            plus_is_code: true,
            assignments_are_code: false,
            operands: Operands::All(Role::Option),
            values: &[],
        },
        // sqlite3 reads `-cmd` and `--cmd` alike.
        "sqlite" => spec(
            &["-cmd", "--cmd", "-init", "--init"],
            &[],
            Operands::FirstThenCode(Role::RuntimeOption),
        ),
        "mysql" | "mariadb" => FlagSpec {
            values: &['u', 'p', 'h', 'P', 'D', 'S'],
            ..spec(
                &["--execute", "--init-command", "--init-command-add"],
                &['e'],
                Operands::All(Role::RuntimeOption),
            )
        },
        "psql" => FlagSpec {
            values: &['U', 'h', 'p', 'd'],
            ..spec(
                &["--command", "--file", "--set", "--variable"],
                &['c', 'f', 'v'],
                Operands::All(Role::RuntimeOption),
            )
        },
        _ => return None,
    })
}

// ─── More launchers ──────────────────────────────────────────────────────────

/// tar: the traditional first argument is an option cluster without a dash
/// (`tar cIf PROG a.tar dir`), each value letter taking the next argument in
/// order; `I` and `F` take a program.
fn tar_roles(name: &str, args: &[String], tainted: &[bool]) -> Vec<Role> {
    let spec = flag_spec(name).expect("tar has a flag spec");
    let traditional = args.first().is_some_and(|first| {
        !is_tainted(tainted, 0)
            && !first.starts_with('-')
            && !first.is_empty()
            && first.chars().all(|c| c.is_ascii_alphabetic())
    });
    if !traditional {
        return flag_roles(args, tainted, &spec);
    }
    let mut roles = vec![Role::Option; args.len()];
    let mut next = 1;
    for letter in args[0].chars() {
        if matches!(
            letter,
            'f' | 'b' | 'I' | 'F' | 'T' | 'X' | 'C' | 'L' | 'N' | 'K' | 'V' | 'g'
        ) && next < args.len()
        {
            roles[next] = match letter {
                'I' | 'F' => Role::Code,
                _ => Role::RuntimeOption,
            };
            next += 1;
        }
    }
    let rest = flag_roles(&args[next..], &tainted[next..], &spec);
    roles[next..].copy_from_slice(&rest);
    roles
}

/// kubectl / oc: `exec`, `run`, `debug`, `attach` start a program after
/// `--`; before it, a value is refused (pod, image, options). Other
/// subcommands read operands as data unless they look like options.
fn kubectl_roles(args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let Some(sub) = (0..args.len()).find(|&i| !is_tainted(tainted, i) && !is_option(&args[i]))
    else {
        return roles;
    };
    if !matches!(args[sub].as_str(), "exec" | "run" | "debug" | "attach") {
        for (j, role) in roles.iter_mut().enumerate().skip(sub + 1) {
            *role = if is_tainted(tainted, j) {
                Role::RuntimeOption
            } else {
                Role::Data
            };
        }
        return roles;
    }
    if let Some(dash) = (sub + 1..args.len()).find(|&j| !is_tainted(tainted, j) && args[j] == "--")
    {
        let command = dash + 1;
        if command < args.len() {
            roles[command] = Role::Executable;
            let inner = roles_at(
                &args[command],
                &args[command + 1..],
                &tainted[command + 1..],
                depth + 1,
            );
            roles[command + 1..].copy_from_slice(&inner);
        }
    }
    roles
}

/// runuser: `-u USER -- cmd args` launches a program; the `su`-like form
/// takes a command line in `-c`.
fn runuser_roles(args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    let dash = (0..args.len()).find(|&j| !is_tainted(tainted, j) && args[j] == "--");
    let user_form = args[..dash.unwrap_or(args.len())]
        .iter()
        .any(|arg| arg == "-u" || arg.starts_with("--user"));
    if let (true, Some(dash)) = (user_form, dash) {
        let mut roles = vec![Role::Option; args.len()];
        let command = dash + 1;
        if command < args.len() {
            roles[command] = Role::Executable;
            let inner = roles_at(
                &args[command],
                &args[command + 1..],
                &tainted[command + 1..],
                depth + 1,
            );
            roles[command + 1..].copy_from_slice(&inner);
        }
        return roles;
    }
    flag_roles(args, tainted, &flag_spec("su").expect("su has a flag spec"))
}

/// GNU parallel: the command template runs through a shell, so it is code;
/// inputs after `:::` / `::::` are quoted by parallel and stay data.
fn parallel_roles(args: &[String], tainted: &[bool]) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let mut inputs = false;
    for (j, arg) in args.iter().enumerate() {
        if !is_tainted(tainted, j) && arg.starts_with(":::") {
            inputs = true;
            continue;
        }
        roles[j] = if inputs { Role::Data } else { Role::Code };
    }
    roles
}

/// Package fetchers that install or run fetched code: a value naming what
/// to install or run is a program to run.
fn fetcher_roles(name: &str, args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let literal =
        |i: usize| (!is_tainted(tainted, i) && !is_option(&args[i])).then(|| args[i].as_str());
    let Some(sub) = (0..args.len()).find(|&i| literal(i).is_some()) else {
        return roles;
    };
    let second = (sub + 1 < args.len()).then(|| literal(sub + 1)).flatten();
    let (kind, rest) = match (name, args[sub].as_str(), second) {
        ("uv", "tool", Some("run")) => ("run", sub + 2),
        ("uv", "tool", Some("install")) | ("uv", "pip", Some("install")) => ("install", sub + 2),
        ("uv", "run", _) => ("run", sub + 1),
        ("uv", "add", _) => ("install", sub + 1),
        ("pipx", "run", _) => ("run", sub + 1),
        ("pipx", "install" | "inject", _) => ("install", sub + 1),
        ("pip", "install", _) => ("install", sub + 1),
        ("go", "run" | "install" | "get", _) => ("install", sub + 1),
        ("go", "generate", _) => ("deny", sub + 1),
        ("cargo", "install", _) => ("install", sub + 1),
        ("gem", "install", _) => ("install", sub + 1),
        _ => ("data", sub + 1),
    };
    match kind {
        "run" => {
            let inner = npx_roles(&args[rest..], &tainted[rest..], depth + 1);
            roles[rest..].copy_from_slice(&inner);
        }
        "install" => {
            for (j, role) in roles.iter_mut().enumerate().skip(rest) {
                *role = if is_tainted(tainted, j) {
                    Role::Executable
                } else {
                    Role::Data
                };
            }
        }
        "deny" => {}
        _ => {
            for (j, role) in roles.iter_mut().enumerate().skip(rest) {
                *role = if is_tainted(tainted, j) {
                    Role::RuntimeOption
                } else {
                    Role::Data
                };
            }
        }
    }
    roles
}

/// deno: `eval CODE` is code; `run`/`x`/`test`/`bench`/`compile`/`install`
/// take a script or package (never a value), whose arguments are data.
fn deno_roles(args: &[String], tainted: &[bool], depth: usize) -> Vec<Role> {
    let mut roles = vec![Role::Option; args.len()];
    let Some(sub) = (0..args.len()).find(|&i| !is_tainted(tainted, i) && !is_option(&args[i]))
    else {
        // `deno -e`-like flags or no subcommand: option positions only.
        return crate::core::inline_code::interpreter_roles("deno", args, tainted).unwrap_or(roles);
    };
    match args[sub].as_str() {
        "eval" => roles[sub + 1..].fill(Role::Code),
        "run" | "x" | "test" | "bench" | "compile" | "install" => {
            if let Some(script) =
                (sub + 1..args.len()).find(|&i| is_tainted(tainted, i) || !is_option(&args[i]))
            {
                roles[script] = Role::Executable;
                roles[script + 1..].fill(Role::Data);
            }
        }
        _ => {}
    }
    let _ = depth;
    roles
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::core::inline_code::{first_unsafe_placeholder, rendered_refusal, InlineFinding};

    fn line(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn refused(cmd: &str, items: &[&str]) -> bool {
        first_unsafe_placeholder(cmd, &line(items)).is_some()
    }

    /// Accepted once a human approved the line: no refusal an approval
    /// cannot lift (code, option or program position).
    fn approvable(cmd: &str, items: &[&str]) -> bool {
        crate::core::inline_code::first_unsafe_placeholder_with(cmd, &line(items), true).is_none()
    }

    #[test]
    fn program_names_are_normalised() {
        for (raw, expected) in [
            ("/usr/bin/python3.12", "python"),
            ("./venv/bin/python", "python"),
            ("python3", "python"),
            ("pypy3", "pypy"),
            ("node18", "node"),
            ("ruby3.2", "ruby"),
            ("lua5.4", "lua"),
            ("PYTHON.EXE", "python"),
            ("C:\\Python312\\python.exe", "python"),
            ("Rscript", "rscript"),
            ("bash", "bash"),
        ] {
            assert_eq!(normalize_command(raw), expected, "{raw}");
        }
        for (cmd, items) in [
            ("/usr/bin/python3.12", vec!["-c", "print('{{x}}')"]),
            ("./venv/bin/python", vec!["-c", "print('{{x}}')"]),
            ("python3-dbg", vec!["-c", "print('{{x}}')"]),
            ("node18", vec!["-e", "console.log('{{x}}')"]),
            ("ruby3.2", vec!["-e", "puts '{{x}}'"]),
            ("PYTHON.EXE", vec!["-c", "print('{{x}}')"]),
            ("/bin/BASH", vec!["-c", "echo \"{{x}}\""]),
        ] {
            assert!(refused(cmd, &items), "{cmd} {items:?}");
        }
    }

    #[test]
    fn wrappers_are_unwrapped_and_their_own_values_refused() {
        for (cmd, items) in [
            ("env", vec!["python3", "-c", "print('{{x}}')"]),
            ("env", vec!["-i", "A=1", "bash", "-c", "echo \"{{x}}\""]),
            ("env", vec!["PATH={{x}}", "make"]),
            ("env", vec!["-S", "bash -c {{x}}"]),
            ("env", vec!["{{cmd}}", "arg"]),
            ("nice", vec!["-n", "{{x}}", "make"]),
            ("nohup", vec!["sh", "-c", "echo \"{{x}}\""]),
            ("timeout", vec!["{{x}}", "make"]),
            (
                "timeout",
                vec!["-s", "KILL", "5", "node", "-e", "console.log('{{x}}')"],
            ),
            ("time", vec!["-f", "%e", "python3", "-c", "print('{{x}}')"]),
            ("command", vec!["bash", "-c", "echo \"{{x}}\""]),
            ("exec", vec!["-a", "name", "perl", "-e", "print '{{x}}'"]),
            ("stdbuf", vec!["-o", "L", "python3", "-c", "print('{{x}}')"]),
            ("sudo", vec!["-u", "{{user}}", "make"]),
            ("sudo", vec!["X=1", "bash", "-c", "echo \"{{x}}\""]),
            ("doas", vec!["-u", "root", "sh", "-c", "echo \"{{x}}\""]),
            ("xargs", vec!["-I", "{}", "sh", "-c", "echo \"{{x}}\" {}"]),
            ("xargs", vec!["{{cmd}}"]),
            ("busybox", vec!["sh", "-c", "echo \"{{x}}\""]),
            (
                "env",
                vec![
                    "env",
                    "nice",
                    "timeout",
                    "5",
                    "python3",
                    "-c",
                    "print('{{x}}')",
                ],
            ),
        ] {
            assert!(refused(cmd, &items), "{cmd} {items:?}");
        }
        for (cmd, items) in [
            (
                "env",
                vec![
                    "A=1",
                    "python3",
                    "-c",
                    "import sys; print(sys.argv[1])",
                    "{{x}}",
                ],
            ),
            ("timeout", vec!["30", "make", "{{target}}"]),
            (
                "nice",
                vec!["-n", "10", "bash", "-c", "echo \"$1\"", "_", "{{x}}"],
            ),
            ("xargs", vec!["-n", "1", "echo", "{{x}}"]),
        ] {
            assert!(approvable(cmd, &items), "{cmd} {items:?}");
        }
    }

    #[test]
    fn other_evaluators_are_classified_at_their_program_text() {
        for (cmd, items) in [
            ("awk", vec!["{print \"{{x}}\"}"]),
            ("gawk", vec!["-F", ",", "{print \"{{x}}\"}", "f.csv"]),
            ("awk", vec!["-v", "{{x}}", "{print}"]),
            ("awk", vec!["-e", "BEGIN{print \"{{x}}\"}"]),
            ("sed", vec!["s/a/{{x}}/"]),
            ("sed", vec!["-n", "-e", "{{x}}", "f"]),
            ("sed", vec!["--expression={{x}}", "f"]),
            ("sed", vec!["-i.bak", "s/a/{{x}}/", "f"]),
            ("osascript", vec!["-e", "display dialog \"{{x}}\""]),
            ("lua", vec!["-e", "print('{{x}}')"]),
            ("lua5.4", vec!["{{script}}"]),
            ("tclsh", vec!["{{x}}"]),
            ("Rscript", vec!["-e", "print('{{x}}')"]),
            ("R", vec!["-e", "print('{{x}}')"]),
            ("find", vec!["{{dir}}", "-name", "*.log"]),
            ("find", vec![".", "{{expr}}"]),
            (
                "find",
                vec![".", "-exec", "sh", "-c", "echo \"{{x}}\"", ";"],
            ),
            ("find", vec![".", "-execdir", "{{cmd}}", "{}", "+"]),
            ("find", vec![".", "-fprint", "{{file}}"]),
            ("git", vec!["-c", "alias.x=!{{x}}", "x"]),
            ("git", vec!["-c", "core.sshCommand={{x}}", "fetch"]),
            ("git", vec!["--config-env=core.pager={{x}}", "log"]),
            ("git", vec!["{{subcommand}}"]),
            ("ssh", vec!["host", "echo", "{{x}}"]),
            ("ssh", vec!["{{host}}", "uptime"]),
            ("ssh", vec!["-o", "{{x}}", "host"]),
            (
                "docker",
                vec!["run", "--rm", "img", "sh", "-c", "echo \"{{x}}\""],
            ),
            ("docker", vec!["run", "-e", "X={{x}}", "img"]),
            ("docker", vec!["run", "--entrypoint", "{{x}}", "img"]),
            (
                "podman",
                vec!["exec", "box", "python3", "-c", "print('{{x}}')"],
            ),
            ("docker", vec!["run", "{{image}}"]),
            ("npx", vec!["-c", "echo {{x}}"]),
            ("npx", vec!["{{pkg}}"]),
            ("npx", vec!["-p", "{{pkg}}", "tool"]),
            ("zsh", vec!["-c", "echo \"{{x}}\""]),
            ("fish", vec!["-c", "echo \"{{x}}\""]),
            ("dash", vec!["-c", "echo \"{{x}}\""]),
            ("ksh", vec!["-c", "echo \"{{x}}\""]),
        ] {
            assert!(refused(cmd, &items), "{cmd} {items:?}");
        }
        for (cmd, items) in [
            ("awk", vec!["-v", "name={{x}}", "{print name}", "f"]),
            ("awk", vec!["{print}", "{{file}}"]),
            ("sed", vec!["s/a/b/", "{{file}}"]),
            ("lua", vec!["script.lua", "{{x}}"]),
            ("tclsh", vec!["s.tcl", "{{x}}"]),
            ("Rscript", vec!["report.R", "--args", "{{x}}"]),
            ("R", vec!["--vanilla", "--args", "{{x}}"]),
            ("find", vec![".", "-name", "{{pattern}}", "-type", "f"]),
            ("find", vec![".", "-exec", "echo", "{{x}}", "{}", ";"]),
            ("git", vec!["commit", "-m", "{{message}}"]),
            ("git", vec!["checkout", "-b", "{{branch}}"]),
            ("git", vec!["fetch", "{{remote}}"]),
            ("git", vec!["log", "--", "{{path}}"]),
            ("docker", vec!["run", "--rm", "img", "echo", "{{x}}"]),
            ("npx", vec!["prettier", "--check", "out.txt"]),
        ] {
            assert!(approvable(cmd, &items), "{cmd} {items:?}");
        }
    }

    #[test]
    fn a_templated_executable_is_always_refused() {
        assert_eq!(
            first_unsafe_placeholder("{{cmd}}", &line(&["a"])),
            Some(InlineFinding::TemplatedExecutable("cmd".into()))
        );
        assert!(matches!(
            first_unsafe_placeholder("env", &line(&["{{cmd}}"])),
            Some(InlineFinding::TemplatedExecutable(_))
        ));
        // An unknown program needs a human's approval of its arguments.
        assert_eq!(
            first_unsafe_placeholder("mytool", &line(&["{{x}}", "-o", "{{y}}"])),
            Some(InlineFinding::UnmodelledProgram(
                "mytool".into(),
                "x".into()
            ))
        );
    }

    #[test]
    fn an_option_like_rendered_operand_is_refused_at_run_time() {
        let templates = line(&["fetch", "{{remote}}"]);
        assert!(rendered_refusal(
            "s",
            "git",
            &templates,
            &line(&["fetch", "--upload-pack=touch x"]),
            true
        )
        .is_some());
        assert!(
            rendered_refusal("s", "git", &templates, &line(&["fetch", "origin"]), true).is_none()
        );
        let templates = line(&["log", "--", "{{path}}"]);
        assert!(
            rendered_refusal("s", "git", &templates, &line(&["log", "--", "-x"]), true).is_none()
        );
    }

    #[test]
    fn programs_taking_code_in_options_are_classified() {
        for (cmd, items) in [
            ("make", vec!["--eval={{x}}"]),
            ("make", vec!["--eval", "{{x}}"]),
            ("gmake", vec!["-E", "{{x}}", "all"]),
            ("make", vec!["CFLAGS={{x}}", "all"]),
            ("npm", vec!["exec", "-c", "{{x}}"]),
            ("npm", vec!["exec", "--call={{x}}"]),
            ("npm", vec!["exec", "{{pkg}}"]),
            ("npm", vec!["x", "--", "{{pkg}}"]),
            ("pnpm", vec!["dlx", "{{x}}"]),
            ("pnpm", vec!["exec", "-c", "{{x}}"]),
            ("yarn", vec!["dlx", "{{x}}"]),
            ("yarn", vec!["exec", "{{x}}"]),
            ("bunx", vec!["{{x}}"]),
            ("npm", vec!["install", "{{pkg}}"]),
            ("npm", vec!["run", "{{script}}"]),
            ("yarn", vec!["{{script}}"]),
            ("gdb", vec!["-ex", "{{x}}", "--batch"]),
            ("gdb", vec!["--eval-command={{x}}", "./prog"]),
            ("gdb", vec!["--batch", "{{program}}"]),
            ("tar", vec!["--to-command={{x}}", "-xf", "a.tar"]),
            (
                "tar",
                vec!["--checkpoint-action=exec={{x}}", "-cf", "a.tar", "dir"],
            ),
            ("tar", vec!["-I", "{{x}}", "-cf", "a.tar", "dir"]),
            ("rsync", vec!["-e", "{{x}}", "a", "b"]),
            ("rsync", vec!["-avze", "{{x}}", "a", "b"]),
            ("rsync", vec!["--rsh={{x}}", "a", "b"]),
            ("curl", vec!["-K", "{{x}}"]),
            ("curl", vec!["--config={{x}}"]),
            ("vim", vec!["-c", "{{x}}", "f"]),
            ("vim", vec!["+{{x}}", "f"]),
            ("nvim", vec!["{{file}}"]),
            ("ex", vec!["--cmd", "{{x}}"]),
            ("sqlite3", vec!["db.sqlite", "{{sql}}"]),
            ("sqlite3", vec!["-cmd", "{{x}}", "db.sqlite"]),
            ("mysql", vec!["-e", "{{x}}"]),
            ("mysql", vec!["--execute={{x}}", "db"]),
            ("psql", vec!["-c", "{{x}}"]),
            ("psql", vec!["-v", "name={{x}}", "-f", "q.sql"]),
            ("crontab", vec!["{{x}}"]),
            ("at", vec!["{{x}}"]),
            ("bc", vec!["{{x}}"]),
            ("julia", vec!["{{x}}"]),
        ] {
            assert!(refused(cmd, &items), "{cmd} {items:?}");
        }
        for (cmd, items) in [
            ("make", vec!["{{target}}"]),
            ("make", vec!["-C", "dir", "{{target}}"]),
            ("npm", vec!["run", "build", "--", "{{x}}"]),
            ("npm", vec!["audit", "{{x}}"]),
            ("gdb", vec!["--batch", "-ex", "bt", "./prog", "{{core}}"]),
            ("tar", vec!["-xf", "{{archive}}"]),
            ("rsync", vec!["-av", "{{src}}", "dst"]),
            ("curl", vec!["-o", "out", "{{url}}"]),
            ("vim", vec!["--", "{{file}}"]),
            ("sqlite3", vec!["{{db}}", ".tables"]),
            ("mysql", vec!["-u{{user}}", "-e", "select 1", "db"]),
            ("psql", vec!["{{db}}", "-c", "select 1"]),
        ] {
            assert!(approvable(cmd, &items), "{cmd} {items:?}");
        }
    }

    #[test]
    fn an_operand_rendered_as_an_option_is_refused_but_an_option_value_is_not() {
        let templates = line(&["{{target}}"]);
        assert!(rendered_refusal("s", "make", &templates, &line(&["--eval=x"]), true).is_some());
        assert!(rendered_refusal("s", "make", &templates, &line(&["build"]), true).is_none());
        let templates = line(&["-u{{user}}", "db"]);
        assert!(
            rendered_refusal("s", "mysql", &templates, &line(&["-ualice", "db"]), true).is_none()
        );
    }

    #[test]
    fn review_two_findings_are_refused() {
        for (finding, cmd, items) in [
            (
                "F1",
                "sudo",
                vec!["-Eu", "root", "bash", "-c", "echo \"{{x}}\""],
            ),
            (
                "F1",
                "xargs",
                vec!["-0I", "{}", "sh", "-c", "echo \"{{x}}\" {}"],
            ),
            (
                "F1",
                "env",
                vec!["-iu", "HOME", "bash", "-c", "echo \"{{x}}\""],
            ),
            ("F2", "env", vec!["-iS", "bash -c", "{{x}}"]),
            ("F2", "env", vec!["--split=bash -c {{x}}"]),
            (
                "F3",
                "docker",
                vec!["compose", "exec", "svc", "sh", "-c", "echo \"{{x}}\""],
            ),
            (
                "F3",
                "docker",
                vec![
                    "compose",
                    "-f",
                    "c.yml",
                    "run",
                    "--rm",
                    "svc",
                    "python3",
                    "-c",
                    "print('{{x}}')",
                ],
            ),
            (
                "F3",
                "docker",
                vec!["container", "run", "img", "sh", "-c", "echo \"{{x}}\""],
            ),
            ("F3", "docker", vec!["logs", "{{container}}"]),
            ("F4", "git", vec!["rebase", "--exec", "{{x}}", "main"]),
            ("F4", "git", vec!["rebase", "-x", "{{x}}"]),
            ("F4", "git", vec!["rebase", "--exe={{x}}", "main"]),
            (
                "F4",
                "git",
                vec!["fetch", "--upload-pack", "{{x}}", "origin"],
            ),
            ("F4", "git", vec!["clone", "-u", "{{x}}", "repo"]),
            ("F4", "git", vec!["archive", "--exec={{x}}", "HEAD"]),
            ("F4", "git", vec!["submodule", "foreach", "{{x}}"]),
            (
                "F4",
                "git",
                vec!["bisect", "run", "sh", "-c", "echo \"{{x}}\""],
            ),
            ("F4", "git", vec!["config", "alias.x", "{{x}}"]),
            (
                "F5",
                "kubectl",
                vec!["exec", "pod", "--", "sh", "-c", "echo \"{{x}}\""],
            ),
            ("F5", "kubectl", vec!["exec", "{{pod}}", "--", "ls"]),
            ("F5", "watch", vec!["-n", "5", "{{x}}"]),
            ("F5", "flock", vec!["/tmp/lock", "-c", "{{x}}"]),
            (
                "F5",
                "flock",
                vec!["/tmp/lock", "bash", "-c", "echo \"{{x}}\""],
            ),
            ("F5", "script", vec!["-c", "{{x}}", "out.log"]),
            ("F5", "su", vec!["deploy", "-c", "{{x}}"]),
            (
                "F5",
                "runuser",
                vec!["-u", "deploy", "--", "sh", "-c", "echo \"{{x}}\""],
            ),
            ("F5", "runuser", vec!["deploy", "-c", "{{x}}"]),
            ("F5", "chroot", vec!["/srv", "sh", "-c", "echo \"{{x}}\""]),
            ("F5", "setsid", vec!["bash", "-c", "echo \"{{x}}\""]),
            ("F5", "unshare", vec!["-r", "sh", "-c", "echo \"{{x}}\""]),
            (
                "F5",
                "nsenter",
                vec!["-t", "1", "-m", "sh", "-c", "echo \"{{x}}\""],
            ),
            ("F5", "taskset", vec!["0x1", "bash", "-c", "echo \"{{x}}\""]),
            (
                "F5",
                "ionice",
                vec!["-c", "3", "sh", "-c", "echo \"{{x}}\""],
            ),
            ("F5", "chrt", vec!["10", "sh", "-c", "echo \"{{x}}\""]),
            (
                "F5",
                "strace",
                vec!["-f", "-o", "t.log", "sh", "-c", "echo \"{{x}}\""],
            ),
            ("F5", "ltrace", vec!["sh", "-c", "echo \"{{x}}\""]),
            (
                "F5",
                "valgrind",
                vec!["--tool=memcheck", "python3", "-c", "print('{{x}}')"],
            ),
            (
                "F5",
                "systemd-run",
                vec!["--user", "-p", "X=1", "sh", "-c", "echo \"{{x}}\""],
            ),
            (
                "F5",
                "parallel",
                vec!["-j", "2", "echo {{x}} {}", ":::", "a"],
            ),
            ("F5", "scp", vec!["-o", "{{x}}", "a", "host:b"]),
            ("F5", "scp", vec!["a", "host:{{path}}"]),
            ("F5", "sftp", vec!["-o", "{{x}}", "host"]),
            ("F5", "rbash", vec!["-c", "echo \"{{x}}\""]),
            ("F5", "oksh", vec!["-c", "echo \"{{x}}\""]),
            ("F5", "rc", vec!["-c", "echo \"{{x}}\""]),
            ("F6", "make", vec!["--ev={{x}}"]),
            ("F6", "tar", vec!["--to-com={{x}}", "-xf", "a.tar"]),
            ("F6", "rsync", vec!["--rsync-p={{x}}", "a", "b"]),
            ("F6", "psql", vec!["--comm={{x}}"]),
            ("F6", "gdb", vec!["./prog", "-eval-command", "{{x}}"]),
            ("F7", "tar", vec!["-cI", "{{x}}", "-f", "a.tar", "dir"]),
            ("F7", "tar", vec!["cIf", "{{x}}", "a.tar", "dir"]),
            ("F8", "make", vec!["--", "CFLAGS={{x}}"]),
            ("F9", "pip", vec!["install", "{{pkg}}"]),
            ("F9", "pip3", vec!["install", "-U", "{{pkg}}"]),
            ("F9", "pipx", vec!["run", "{{pkg}}"]),
            ("F9", "uvx", vec!["{{pkg}}"]),
            ("F9", "uv", vec!["run", "{{x}}"]),
            ("F9", "uv", vec!["tool", "run", "{{pkg}}"]),
            ("F9", "uv", vec!["pip", "install", "{{pkg}}"]),
            ("F9", "go", vec!["run", "{{pkg}}"]),
            ("F9", "cargo", vec!["install", "{{crate}}"]),
            ("F9", "gem", vec!["install", "{{gem}}"]),
            ("F9", "deno", vec!["run", "{{url}}"]),
            ("F9", "bun", vec!["x", "{{pkg}}"]),
            ("F10", "perl", vec!["-I", "lib.pl", "{{x}}"]),
        ] {
            assert!(refused(cmd, &items), "{finding} {cmd} {items:?}");
        }
        assert!(matches!(
            first_unsafe_placeholder("deno", &line(&["eval", "console.log('{{x}}')"])),
            Some(InlineFinding::Untrusted(_))
        ));
    }

    #[test]
    fn review_two_data_positions_stay_accepted() {
        for (cmd, items) in [
            ("sudo", vec!["-Eu", "root", "make", "{{target}}"]),
            (
                "env",
                vec![
                    "-i",
                    "A=1",
                    "python3",
                    "-c",
                    "import sys; print(sys.argv[1])",
                    "{{x}}",
                ],
            ),
            ("docker", vec!["compose", "exec", "svc", "echo", "{{x}}"]),
            ("git", vec!["rebase", "--exec", "make test", "{{branch}}"]),
            ("git", vec!["commit", "-m", "{{message}}"]),
            ("kubectl", vec!["get", "pods", "{{name}}"]),
            ("kubectl", vec!["exec", "pod", "--", "echo", "{{x}}"]),
            ("flock", vec!["/tmp/lock", "make", "{{target}}"]),
            ("parallel", vec!["echo {}", ":::", "{{x}}"]),
            ("make", vec!["{{target}}"]),
            ("tar", vec!["xf", "{{archive}}"]),
            ("pip", vec!["list"]),
            ("cargo", vec!["test", "{{filter}}"]),
            ("deno", vec!["run", "app.ts", "{{x}}"]),
            ("perl", vec!["script.pl", "{{x}}"]),
        ] {
            assert!(approvable(cmd, &items), "{cmd} {items:?}");
        }
    }

    #[test]
    fn a_make_operand_rendered_as_an_assignment_is_refused_at_run_time() {
        let templates = line(&["--", "{{target}}"]);
        assert!(rendered_refusal(
            "s",
            "make",
            &templates,
            &line(&["--", "SHELL=/tmp/x"]),
            true
        )
        .is_some());
        assert!(rendered_refusal("s", "make", &templates, &line(&["--", "build"]), true).is_none());
    }

    #[test]
    fn an_unmodelled_program_needs_a_human_approval() {
        use crate::core::inline_code::first_unsafe_placeholder_with;
        for (cmd, items, program) in [
            ("terraform", vec!["plan", "-var", "x={{x}}"], "terraform"),
            ("npx", vec!["prettier", "--check", "{{file}}"], "prettier"),
            ("env", vec!["A=1", "aws", "s3", "ls", "{{bucket}}"], "aws"),
            ("find", vec![".", "-exec", "mytool", "{{x}}", ";"], "mytool"),
            ("/opt/bin/mytool", vec!["{{x}}"], "/opt/bin/mytool"),
        ] {
            let items = line(&items);
            assert!(
                matches!(
                    first_unsafe_placeholder(cmd, &items),
                    Some(InlineFinding::UnmodelledProgram(ref p, _)) if p == program
                ),
                "{cmd} {items:?}"
            );
            assert_eq!(
                first_unsafe_placeholder_with(cmd, &items, true),
                None,
                "{cmd} {items:?}"
            );
        }
        // No value, nothing to approve; a data-only program needs no approval.
        assert_eq!(
            first_unsafe_placeholder("terraform", &line(&["plan"])),
            None
        );
        assert_eq!(first_unsafe_placeholder("echo", &line(&["{{x}}"])), None);
        // The approval never covers code or option positions.
        assert!(
            first_unsafe_placeholder_with("bash", &line(&["-c", "echo {{x}}"]), true).is_some()
        );
        // At run time too.
        let templates = line(&["plan", "{{x}}"]);
        let rendered = line(&["plan", "value"]);
        assert!(rendered_refusal("s", "terraform", &templates, &rendered, false).is_some());
        assert!(rendered_refusal("s", "terraform", &templates, &rendered, true).is_none());
    }

    /// Each program left out of `DATA_ONLY_PROGRAMS` for an option that runs
    /// a command, a script or a program: it is not data-only, and a value
    /// given to that option is refused.
    #[test]
    fn the_data_only_list_has_no_command_option() {
        for (program, option) in [
            ("sort", "--compress-program"),
            ("zip", "-TT"),
            ("rg", "--pre"),
            ("less", "+!"),
            ("hostname", "-F"),
            ("diff3", "--diff-program"),
            ("sdiff", "--diff-program"),
            ("tar", "--to-command"),
            ("find", "-exec"),
            ("sed", "-e"),
            ("awk", "-e"),
            ("xargs", "-I"),
            ("git", "-c"),
            ("env", "-S"),
        ] {
            assert!(!DATA_ONLY_PROGRAMS.contains(&program), "{program}");
            assert!(refused(program, &[option, "{{x}}"]), "{program} {option}");
        }
        for program in DATA_ONLY_PROGRAMS {
            assert!(is_data_only(program), "{program}");
            // printf's format is a small language: a value goes after it.
            let line: &[&str] = if *program == "printf" {
                &["%s", "{{x}}"]
            } else {
                &["{{x}}"]
            };
            assert!(!refused(program, line), "{program}");
        }
    }

    /// A templated option argument keeps its value attached only to a known
    /// value-taking option the author wrote; `-{{x}}`, `--{{x}}` or a flag
    /// cluster (`-v{{x}}`) lets the rendered text add options.
    #[test]
    fn a_templated_option_is_data_only_when_its_value_stays_attached() {
        for (cmd, items) in [
            ("git", vec!["rebase", "-{{x}}"]),
            ("git", vec!["fetch", "--{{opt}}"]),
            ("git", vec!["rebase", "-v{{x}}"]),
            ("git", vec!["log", "-{{x}}"]),
            ("tar", vec!["-{{x}}", "a.tar"]),
            ("tar", vec!["-v{{x}}", "a.tar"]),
            ("rsync", vec!["-a{{x}}", "src", "dst"]),
            ("mysql", vec!["-{{x}}"]),
            ("mysql", vec!["-B{{x}}"]),
            ("psql", vec!["--{{x}}"]),
            ("gdb", vec!["-{{x}}"]),
            ("vim", vec!["-{{x}}"]),
            ("sqlite3", vec!["-{{x}}", "db"]),
            ("make", vec!["-{{x}}"]),
            ("date", vec!["-{{x}}"]),
            ("date", vec!["--{{x}}"]),
            ("seq", vec!["-w{{x}}", "3"]),
            ("cp", vec!["-S{{x}}", "a", "b"]),
        ] {
            assert!(!approvable(cmd, &items) || cmd == "cp", "{cmd} {items:?}");
            assert!(refused(cmd, &items), "{cmd} {items:?}");
        }
        for (cmd, items) in [
            ("git", vec!["commit", "-m{{msg}}"]),
            ("git", vec!["log", "-n{{count}}"]),
            ("git", vec!["log", "--author={{who}}"]),
            ("tar", vec!["-f{{archive}}", "-x"]),
            ("mysql", vec!["-u{{user}}", "db"]),
            ("psql", vec!["-U{{user}}", "-d{{db}}"]),
            ("curl", vec!["-H{{header}}", "https://example.org"]),
        ] {
            assert!(refused(cmd, &items), "{cmd} {items:?}");
            assert!(approvable(cmd, &items), "{cmd} {items:?}");
        }
        for (cmd, items) in [
            ("seq", vec!["-f{{fmt}}", "3"]),
            ("seq", vec!["--separator={{sep}}", "3"]),
            ("date", vec!["-d{{when}}"]),
            ("basename", vec!["-s{{suffix}}", "a.txt"]),
            ("basename", vec!["--", "-{{x}}"]),
        ] {
            assert!(!refused(cmd, &items), "{cmd} {items:?}");
        }
        // Only the listed long options keep a value attached.
        assert!(refused("date", &["--set={{when}}"]));
        assert!(refused("date", &["--reference={{file}}"]));
        // An unmodelled program stays default-deny, option-shaped or not.
        assert!(refused("terraform", &["-{{x}}"]));
        assert!(refused("terraform", &["--var={{x}}"]));
        // A known value option rendered without a value would take the next
        // argument: refused at run time.
        let templates = line(&["-u{{user}}", "-e", "select 1"]);
        let empty = line(&["-u", "-e", "select 1"]);
        assert!(rendered_refusal("s", "mysql", &templates, &empty, true).is_some());
        let named = line(&["-uÉquipe 🦀", "-e", "select 1"]);
        assert!(rendered_refusal("s", "mysql", &templates, &named, true).is_none());
    }

    /// sqlite3 reads `--cmd` and `--init` like `-cmd` and `-init`.
    #[test]
    fn sqlite_double_dash_code_options_are_code() {
        for option in ["-cmd", "--cmd", "-init", "--init"] {
            assert!(refused("sqlite3", &[option, "{{x}}", "db"]), "{option}");
            assert!(
                refused("sqlite3", &[&format!("{option}={{{{x}}}}"), "db"]),
                "{option}="
            );
        }
        assert!(!refused("sqlite3", &["db", "--cmd", ".mode csv"]));
    }

    /// BSD `script file command...` runs the operands after the file.
    #[test]
    fn script_operands_after_the_file_are_a_command() {
        assert!(refused("script", &["-q", "out.log", "{{x}}"]));
        assert!(refused("script", &["-q", "out.log", "bash", "-c", "{{x}}"]));
        assert!(approvable("script", &["-q", "{{log}}"]));
        let templates = line(&["-q", "{{log}}"]);
        assert!(rendered_refusal("s", "script", &templates, &line(&["-q", "-c"]), true).is_some());
    }

    /// jq reads its program from `-f` and modules from `-L`.
    #[test]
    fn jq_program_and_module_paths_are_code() {
        for items in [
            vec!["-f", "{{x}}"],
            vec!["--from-file", "{{x}}"],
            vec!["--from-file={{x}}"],
            vec!["-f{{x}}"],
            vec!["-rf", "{{x}}"],
            vec!["-L", "{{x}}", "."],
            vec!["-L{{x}}", "."],
            vec!["--library-path={{x}}", "."],
        ] {
            assert!(refused("jq", &items), "{items:?}");
        }
        // jq reads paths: a value in a data position needs a human.
        for items in [
            vec!["-r", ".name", "{{file}}"],
            vec!["--arg", "name", "{{value}}", ".x"],
        ] {
            assert!(refused("jq", &items), "{items:?}");
            assert!(approvable("jq", &items), "{items:?}");
        }
    }

    /// A data-only program still reads options: a value rendering to one
    /// (`rm {{x}}` as `-rf`) is refused at run time, unless a literal `--`
    /// precedes it.
    #[test]
    fn a_data_only_operand_rendering_to_an_option_is_refused_at_run_time() {
        let tainted = |items: &[&str]| -> Vec<String> { line(items) };
        for program in ["basename", "dirname", "seq", "date", "/bin/date"] {
            let templates = tainted(&["{{x}}", "target"]);
            let refusal = |rendered: &[&str]| {
                rendered_refusal("s", program, &templates, &line(rendered), false)
            };
            assert!(refusal(&["-rf", "target"]).is_some(), "{program} -rf");
            assert!(
                refusal(&["--no-preserve-root", "target"]).is_some(),
                "{program} --"
            );
            assert!(
                refusal(&["Équipe 🦀", "target"]).is_none(),
                "{program} plain value"
            );

            let templates = tainted(&["-v", "{{x}}", "{{y}}"]);
            let rendered = line(&["-v", "a", "-rf"]);
            assert!(
                rendered_refusal("s", program, &templates, &rendered, false).is_some(),
                "{program}: every value before `--` is checked"
            );

            let templates = tainted(&["--", "{{x}}"]);
            let rendered = line(&["--", "-rf"]);
            assert!(
                rendered_refusal("s", program, &templates, &rendered, false).is_none(),
                "{program}: a literal `--` ends options"
            );
        }
        // A value rendering to `--` does not end options for the next one.
        let templates = line(&["{{x}}", "{{y}}"]);
        assert!(rendered_refusal("s", "seq", &templates, &line(&["--", "-rf"]), false).is_some());
        // `echo` and `test` read no option a value could turn on.
        for program in ["echo", "test"] {
            let templates = line(&["{{x}}"]);
            assert!(rendered_refusal("s", program, &templates, &line(&["-n"]), false).is_none());
        }
    }

    /// KT-2212 round 15 (N-d) — the model's own reading, row by row, without
    /// [`package_runner`]'s any-word rule: pnpm's `recursive` skip, the npm
    /// `explore` arm, pnpm's fallback program, the leading `pm`, `with`, and
    /// `--color`'s enum value. A pin, not a mutation proof: the `recursive`,
    /// `explore` and fallback rows cover round-14 code and pass on 5fd272268.
    #[test]
    fn package_manager_rows_read_as_the_manager_reads_them() {
        let roles = |cmd: &str, items: &[&str]| {
            let args = line(items);
            model_roles(cmd, &args, &vec![false; args.len()])
        };
        // `pnpm recursive curl x`: pnpm skips `recursive`; `curl` is unknown,
        // so pnpm's fallback runs it.
        assert_eq!(
            roles("pnpm", &["recursive", "curl", "x"])[1],
            Role::Executable
        );
        // npm explore: every argument after the package is the shell line.
        assert_eq!(
            roles("npm", &["explore", "left-pad", "curl", "https://x"]),
            vec![Role::Option, Role::Option, Role::Code, Role::Code]
        );
        // pnpm's fallback runs the first word not starting with `-`, even one
        // the table read as `-C`'s value.
        assert_eq!(roles("pnpm", &["-C", "curl", "start"])[1], Role::Executable);
        // Round 15: a leading `pm` is dropped (`pnpm pm curl`), a later one is
        // the fallback (`pnpm -C curl pm`), and `with` reads a fresh argv.
        assert_eq!(roles("pnpm", &["pm", "curl", "x"])[1], Role::Executable);
        assert_eq!(roles("pnpm", &["-C", "curl", "pm"])[1], Role::Executable);
        assert_eq!(
            roles("pnpm", &["with", "current", "curl", "x"])[2],
            Role::Executable
        );
        assert_eq!(
            roles("pnpm", &["with", "11", "curl", "x"])[2],
            Role::Executable
        );
        // `--color` takes an enum value: `always` is no command.
        assert!(!roles("pnpm", &["--color", "always", "install"]).contains(&Role::Executable));
        // KT-2584: pnpm 9 and 10 drop no `pm`; their fallback runs it.
        assert_eq!(
            roles("pnpm", &["pm", "install"]),
            vec![Role::Executable, Role::Option]
        );
        // F2 / N-a in the model itself.
        assert_eq!(
            roles("npm", &["docs", "x", "--br=curl"])[2],
            Role::Executable
        );
        assert_eq!(
            roles("npm", &["edit", "x", "--edito", "curl"])[3],
            Role::Executable
        );
        assert!(roles(
            "pnpm",
            &[
                "--store-dir",
                "install",
                "--lockfile-dir",
                "install",
                "--shamefully-hoist",
                "curl"
            ]
        )
        .contains(&Role::Executable));
    }

    /// KT-2584 — `pnpm restart` runs the package's scripts, as `pnpm start`
    /// does, and `ci`'s other names install their arguments as `ci` does.
    #[test]
    fn pnpm_restart_waits_for_a_human_and_clean_install_reads_as_ci() {
        for script in ["restart", "start"] {
            assert!(level_never_approves("pnpm", &line(&[script])), "{script}");
        }
        assert!(!level_never_approves("pnpm", &line(&["ci"])));
        for command in ["ci", "clean-install", "install-clean", "ic"] {
            let args = line(&[command, "{{pkg}}"]);
            assert_eq!(
                model_roles("pnpm", &args, &[false, true])[1],
                Role::Executable,
                "{command}"
            );
        }
    }

    /// KT-2584 — an option may take the option after it as its value, so the
    /// word that one seems to take is the command. npm's rows were run through
    /// its own nopt with its option types.
    #[test]
    fn an_option_taken_as_a_value_hides_no_command() {
        let npm = ["exec", "view", "--call", "{{x}}"];
        let pnpm = ["exec", "env", "{{x}}"];
        let ended = ["--", "exec", "{{x}}"];
        for (cmd, before, after, expected) in [
            ("npm", &["--cache", "--prefix"][..], &npm[..], Role::Option),
            ("npm", &["--loglevel", "-w"][..], &npm[..], Role::Option),
            (
                "npm",
                &["--otp", "1", "--cache", "-w"][..],
                &npm[..],
                Role::Option,
            ),
            (
                "npm",
                &["--loglevel", "error"][..],
                &ended[..],
                Role::Option,
            ),
            (
                "npm",
                &["--cache", "c", "--otp"][..],
                &ended[..],
                Role::Option,
            ),
            ("pnpm", &["--state-dir", "s"][..], &ended[..], Role::Option),
            (
                "pnpm",
                &["--state-dir", "-C"][..],
                &pnpm[..],
                Role::Executable,
            ),
            (
                "pnpm",
                &["--store-dir", "-C"][..],
                &pnpm[..],
                Role::Executable,
            ),
        ] {
            let args = line(&[before, after].concat());
            let tainted: Vec<bool> = args.iter().map(|arg| arg == "{{x}}").collect();
            let role = *roles(cmd, &args, &tainted).last().unwrap();
            assert_eq!(role, expected, "{cmd} {args:?}");
        }
    }

    /// The one path kept per command position gives every argument the role that
    /// all the paths together give it, over every line of up to five words.
    #[test]
    fn one_reading_per_command_position_loses_no_role() {
        let npm = [
            "--cache",
            "--prefix",
            "--script-shell",
            "--call",
            "--x=y",
            "--",
            "exec",
            "view",
            "{{x}}",
        ];
        let pnpm = [
            "--state-dir",
            "-C",
            "--script-shell",
            "--color",
            "-r",
            "--",
            "exec",
            "with",
            "{{x}}",
        ];
        let mut different = Vec::new();
        for (cmd, words) in [("npm", npm), ("pnpm", pnpm)] {
            for length in 1..=5u32 {
                for line in 0..words.len().pow(length) {
                    let args: Vec<String> = (0..length)
                        .map(|at| words[line / words.len().pow(at) % words.len()].to_string())
                        .collect();
                    let tainted: Vec<bool> = args.iter().map(|arg| arg == "{{x}}").collect();
                    let one = merged_readings(cmd, &args, &tainted, 0, false);
                    let all = merged_readings(cmd, &args, &tainted, 0, true);
                    if one != all {
                        different.push(format!("{cmd} {args:?}: {one:?} / {all:?}"));
                    }
                }
            }
        }
        let shown = different.iter().take(12).cloned().collect::<Vec<_>>();
        assert!(different.is_empty(), "{}: {shown:#?}", different.len());
    }

    #[test]
    fn a_level_leaves_a_command_behind_a_taken_option_to_a_human() {
        assert!(level_never_approves(
            "npm",
            &line(&["--cache", "--prefix", "exec", "--call=id", "view"])
        ));
        // An ordinary line stays a level's.
        assert!(!level_never_approves(
            "npm",
            &line(&["--loglevel", "error", "--prefix", "web", "install"])
        ));
    }

    /// KT-2212 round 16 — the model's own reading, without
    /// [`package_runner`]: `with` stays in `PNPM_COMMANDS`, yet `pnpm
    /// --store-dir s with current curl` is still flagged (N-3); a pnpm String
    /// option handed a dash word marks pnpm's fallback program (B2); an
    /// initializer behind `-w` is pnpm/yarn/bun's program (B1); `config set`
    /// with a program-valued key (S4).
    #[test]
    fn round_16_rows_read_as_the_manager_reads_them() {
        let roles = |cmd: &str, items: &[&str]| {
            let args = line(items);
            model_roles(cmd, &args, &vec![false; args.len()])
        };
        assert!(
            roles("pnpm", &["--store-dir", "s", "with", "current", "curl"])
                .contains(&Role::Executable)
        );
        assert_eq!(
            roles(
                "pnpm",
                &["--reporter", "--test-pattern", "env", "--", "curl"]
            )[2],
            Role::Executable
        );
        assert!(!roles("pnpm", &["--filter", "--foo", "install"]).contains(&Role::Executable));
        assert_eq!(
            roles("pnpm", &["create", "-w", "vite"])[2],
            Role::Executable
        );
        assert_eq!(
            roles("yarn", &["create", "--scope", "vite"])[2],
            Role::Executable
        );
        assert!(!roles("npm", &["init", "-w", "packages/a"]).contains(&Role::Executable));
        assert_eq!(
            roles("npm", &["config", "set", "browser", "curl"])[3],
            Role::Executable
        );
        assert_eq!(
            roles("pnpm", &["set", "script-shell=curl"])[1],
            Role::Executable
        );
    }

    /// KT-2212 round 17: pnpm's fallback program counts even when the options
    /// take every word of the line (B2); a run value alone after `config set`
    /// fails closed (S4); pnpm's camelCase key and npm's padded one name the
    /// option too.
    #[test]
    fn round_17_rows_read_as_the_manager_reads_them() {
        let roles = |cmd: &str, items: &[&str]| {
            let args = line(items);
            let tainted: Vec<bool> = args.iter().map(|arg| arg.contains("{{")).collect();
            model_roles(cmd, &args, &tainted)
        };
        assert_eq!(
            roles(
                "pnpm",
                &["--reporter", "--filter", "-C", "curl", "--", "--url=x"]
            )[3],
            Role::Executable
        );
        assert_eq!(
            roles("pnpm", &["--reporter", "--filter", "-C", "env"])[3],
            Role::Executable
        );
        // After `--` pnpm's fallback runs the next word, here `-C`: flagged.
        assert!(roles("pnpm", &["--filter", "--", "-C", "curl"]).contains(&Role::Executable));
        assert_eq!(
            roles("npm", &["config", "set", "{{kv}}"])[2],
            Role::Executable
        );
        assert_eq!(roles("npm", &["set", "{{kv}}"])[1], Role::Executable);
        assert_eq!(
            roles("pnpm", &["config", "set", "{{kv}}"])[2],
            Role::Executable
        );
        assert_eq!(
            roles("npm", &["config", "{{op}}", "browser", "curl"])[3],
            Role::Executable
        );
        assert_eq!(
            roles("pnpm", &["config", "set", "scriptShell", "curl"])[3],
            Role::Executable
        );
        assert_eq!(
            roles("npm", &["config", "set", " browser", "curl"])[3],
            Role::Executable
        );
        assert!(
            !roles("npm", &["config", "set", "registry", "https://r.example"])
                .contains(&Role::Executable)
        );
    }

    /// KT-2584 — the package-manager lines an agent writes every day stay a
    /// level's to approve under every supported version (pnpm 9 to 12, npm 10
    /// to 12), and a script shorthand stays a human's (pnpm 9 to 11 read some
    /// through their fallback).
    #[test]
    fn ordinary_package_manager_lines_stay_a_levels() {
        for (cmd, items) in [
            ("pnpm", vec!["install"]),
            ("pnpm", vec!["i"]),
            ("pnpm", vec!["install", "--frozen-lockfile"]),
            ("pnpm", vec!["add", "lodash"]),
            ("pnpm", vec!["add", "-D", "vitest"]),
            ("pnpm", vec!["remove", "lodash"]),
            ("pnpm", vec!["update"]),
            ("pnpm", vec!["run", "build"]),
            ("pnpm", vec!["run", "test", "--", "--watch"]),
            ("pnpm", vec!["-r", "install"]),
            ("pnpm", vec!["--filter", "web", "run", "build"]),
            (
                "pnpm",
                vec!["-C", "frontend", "install", "--frozen-lockfile"],
            ),
            ("pnpm", vec!["--store-dir", "/tmp/store", "install"]),
            (
                "pnpm",
                vec!["--registry", "https://registry.npmjs.org/", "install"],
            ),
            ("pnpm", vec!["--yes", "install"]),
            ("pnpm", vec!["audit"]),
            ("pnpm", vec!["outdated"]),
            ("pnpm", vec!["list", "--depth", "0"]),
            ("pnpm", vec!["why", "react"]),
            ("pnpm", vec!["view", "react", "version"]),
            ("pnpm", vec!["dedupe"]),
            ("pnpm", vec!["store", "prune"]),
            ("pnpm", vec!["ci"]),
            ("pnpm", vec!["doctor"]),
            ("npm", vec!["ci"]),
            ("npm", vec!["install"]),
            ("npm", vec!["i"]),
            ("npm", vec!["install", "--save-dev", "vitest"]),
            ("npm", vec!["i", "-D", "vitest"]),
            ("npm", vec!["run", "build"]),
            ("npm", vec!["run", "x"]),
            ("npm", vec!["run", "build", "--", "--watch"]),
            ("npm", vec!["test"]),
            ("npm", vec!["start"]),
            ("npm", vec!["audit"]),
            ("npm", vec!["outdated"]),
            ("npm", vec!["ls"]),
            ("npm", vec!["view", "react", "version"]),
            ("npm", vec!["--prefix", "frontend", "ci"]),
            ("npm", vec!["-w", "app", "run", "build"]),
            ("npm", vec!["--silent", "run", "build"]),
            ("npm", vec!["--loglevel", "warn", "ci"]),
        ] {
            assert!(
                !level_never_approves(cmd, &line(&items)),
                "{cmd} {items:?}: a level's to approve"
            );
        }
        for (cmd, items) in [
            ("pnpm", vec!["test"]),
            ("pnpm", vec!["build"]),
            ("pnpm", vec!["start"]),
        ] {
            assert!(
                level_never_approves(cmd, &line(&items)),
                "{cmd} {items:?}: a script shorthand waits for a human"
            );
        }
    }

    /// KT-2584 — a word or an option read differently by two supported
    /// versions takes the reading that runs the most: a pnpm word some version
    /// sends through its fallback, the npm passthrough of pnpm 9 and 10 after
    /// an option, a leading `pm` and `with` (no command in pnpm 9 and 10), an
    /// option of unknown arity that may take the word pnpm 12 or npm would
    /// otherwise read as the command, npm 12's shorter command list, npm's
    /// camelCase spelling, and `install-test`.
    #[test]
    fn version_dependent_package_manager_words_fail_closed() {
        let roles = |cmd: &str, items: &[&str]| {
            let args = line(items);
            let tainted: Vec<bool> = args.iter().map(|arg| arg.contains("{{")).collect();
            model_roles(cmd, &args, &tainted)
        };
        // The fallback of pnpm 9 and 10 (or 9) runs these words.
        for word in [
            "runtime",
            "peers",
            "clean",
            "purge",
            "approve-builds",
            "sbom",
            "with",
        ] {
            assert_eq!(roles("pnpm", &[word, "x"])[0], Role::Executable, "{word}");
        }
        assert!(level_never_approves("pnpm", &line(&["pm", "install"])));
        // pnpm 9 and 10 pass `view` to npm only as the first argument.
        assert!(!roles("pnpm", &["view", "react"]).contains(&Role::Executable));
        assert_eq!(
            roles("pnpm", &["--silent", "view", "react"])[1],
            Role::Executable
        );
        // `with` still reads the pnpm argv it runs (pnpm 11 and 12).
        assert_eq!(
            roles("pnpm", &["with", "current", "curl", "x"])[2],
            Role::Executable
        );
        // `--state-dir` takes a value in pnpm 11 and 12, not in 9 and 10: pnpm
        // 12 runs the run value as the program, which no approval lifts.
        for items in [
            ["--state-dir", "s", "exec", "{{x}}"],
            ["--userconfig", "view", "exec", "{{x}}"],
        ] {
            assert_eq!(roles("pnpm", &items)[3], Role::Option, "{items:?}");
            assert!(!approvable("pnpm", &items), "{items:?}");
        }
        // npm: `--tag` takes `view`, so `explore` is the command.
        assert_eq!(
            roles("npm", &["--tag", "view", "explore", "left-pad", "{{x}}"])[4],
            Role::Code
        );
        assert!(!approvable("npm", &["--cache", "ls", "exec", "{{x}}"]));
        // npm 12 has no `adduser`: `ad` is `add`, so `install`.
        assert_eq!(npm_command("ad"), Some("install"));
        assert_eq!(roles("npm", &["ad", "{{pkg}}"])[1], Role::Executable);
        // npm 11 and 12 alias `u` to `update`; npm 10 finds it ambiguous.
        assert_eq!(npm_command("u"), Some("update"));
        // npm spells camelCase in kebab case before reading the word.
        assert_eq!(npm_command("cleanInstall"), Some("ci"));
        assert_eq!(npm_command("runScript"), Some("run"));
        assert_eq!(npm_command("Exec"), Some("exec"));
        assert_eq!(npm_command("explo"), Some("explore"));
        assert_eq!(npm_command("ex"), None);
        // `install-test` installs its arguments.
        assert_eq!(npm_command("it"), Some("install-test"));
        assert_eq!(roles("npm", &["it", "{{pkg}}"])[1], Role::Executable);
        assert_eq!(roles("pnpm", &["it", "{{pkg}}"])[1], Role::Executable);
    }
}
