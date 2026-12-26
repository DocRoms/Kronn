# Worktree build artefacts — ownership and cleanup policy

**Status:** in force (2026-08-22) · **Origin:** KT-373, after the 2026-08-21 disk-full incident

## Validation output and local servers

The lane's port probe checks whether a worker can bind a socket. A sandboxed
integration validation on macOS cannot connect to loopback, even to its own
test server. This protects local services including the Kronn API (owner
decision of 23 November 2026, KT-2036). Run server tests in the worker's
lane or PR CI and choose a narrower integration command.
See [the platform limits and hold rules](../gotchas/validations-docker-sandbox.md).

Integration validations keep a bounded, redacted summary on the execution.
The worker receives an excerpt on rework. The validation runner supplies
no output directory for a separate raw Quick Exec artifact. A failed
Vitest run through npm or pnpm includes the failure block near the start
of the summary so file counts cannot hide a refused connection (KT-1985).

## What happened, and why the policy is shaped this way

The dev volume reached 100% with 753 MiB free. Seven Kronn worktrees were each
holding their own Rust `target/`, 7.5 to 24.6 GiB apiece. Nothing was
misbehaving: provisioning had simply never been asked to care about disk, and
`target/` is regenerable, so no component considered itself its owner.

Two details from the recovery drive everything below.

**A process scan does not prove a worktree is idle.** `Kronn-kt320/target` was
cleaned because no `cargo` or `rustc` was visible and no working path was open.
The worktree in fact belonged to a live agent that was between builds. Nothing
was lost — sources and Git state were untouched — but the classification was
wrong, and the same reasoning applied to a worktree mid-integration would be
destructive.

**Walking a full `target/` is itself expensive.** The main debug target held
1 689 865 stale files; deleting them one by one took over 44 minutes of APFS
I/O. Any check that runs on a failing path must not be the thing that walks it.

### Recurrence on 2026-09-13 — KT-638

During 0.13.0 qualification, the protected KT-635 candidate was not applied:
its complete library run recorded 5,946 passes and 131 failures, each a
worktree-provisioning refusal below the 5 GiB critical threshold. The saved
failure log therefore identified disk pressure rather than independent product
regressions; the threshold was not lowered. [src: user: 2026-09-13: KT-638 incident record]

The authorised recovery paused owned build activity and reclaimed only named,
regenerable targets after ownership, live-use, path and Git-state checks. It
preserved sources, worktrees, Git state, databases, host settings and the
running backend; the later maintenance inventory rechecked eligibility before
reclaiming its one named managed target. The final recorded free-space reading
was 1,449,400,604 KiB. This recovery is evidence of a manual exception, not
authority for automatic deletion of interactive or unknown targets. [src: user: 2026-09-13: kt638-old-targets-maintenance-013]

The recurrence also exposed that non-terminal old executions and unregistered
manual worktrees do not become reclaimable merely because a planning task is
done. KT-638 keeps prevention open: it does not lower disk thresholds, ignore
tests, scan recursively on a failing request, or authorise deletion of active
or unowned targets. [src: file: backend/src/db/orchestration.rs:429-542#worktree_cleanup_liveness] [src: file: backend/src/core/worktree.rs:1266-1330#ensure_build_disk_headroom]

The retained maintenance record distinguishes each authorised batch. These are
dated physical free-space observations, not quotas or reusable deletion grants:

| Batch | Available space afterwards | Preserved boundary |
| --- | ---: | --- |
| Principal qualification incremental cache | 14,919,256 KiB | Main backend/watcher and worker targets untouched |
| Remaining principal debug artifacts | 91,250,360 KiB | Sources, Git, independent logs and active workers retained |
| Entire main `target/debug`, then backend-only offline rebuild | 517,517,132 KiB | Running executable backed up; original backend process stayed online |
| Eligible KT-486 maintenance API target | 523,800,688 KiB | Other inventory entries refused/untouched |
| Explicitly authorised 27 old targets | 1,449,400,604 KiB | Fixed inventory; live-use and unchanged Git state verified per target |

The main-cache batch rebuilt only the backend with command-local
`CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=0`, in 1 min 29 s; its rebuilt
debug directory reported 1.85 GiB. The final 27-target batch freed about
882.73 GiB, without rebuilding or restarting a service. Twenty targets were
under the managed root (six escalated, fourteen without recorded ownership),
and seven belonged to external worktrees. Human confirmation of inactivity
authorised that manual exception; automatic eligibility was not widened.
Sources, worktrees and non-integrated work were not removed. Such duplication
can affect other Rust projects too, but Kronn's approved versioned profile
change does not alter their Cargo settings.
[src: user: 2026-09-13: kt638-old-targets-maintenance-013]
[src: user: 2026-09-13: kt638-kronn-only-profile-approval-013]

Continuous learning was disabled, so no proposal became an accepted automatic
memory. KT-638, this document, and room
`85513703-3169-451d-88e3-e03fbaac34b1` retain the incident record. KT-639 covers
storage visibility and sorting/filtering separately and was explicitly deferred
from 0.13.0. None of these records authorises another purge.
[src: user: 2026-09-13: kt639-release-scope-013]

## Ownership

| Path | Owner | Cleanable |
|---|---|---|
| `<repo>/.kronn/worktrees/<name>/target/` | Kronn, via the task execution that provisioned the worktree | Yes, once the execution is terminal |
| `<repo>/target/` | The developer and their watcher | **Never automatically** — this is the interactive build |
| `CARGO_TARGET_DIR` under a temp dir | The run that set it | Yes, at the end of that run |
| Anything else | Not Kronn | Never |

"Managed" is not a filesystem pattern. A path qualifies only if
`assert_managed_task_worktree_path` accepts it: a direct child of
`<repo>/.kronn/worktrees`, with no symlink or reparse point anywhere between
the repo root and the target, canonicalised and re-checked against the managed
root.

## When a target becomes cleanable

A worktree's `target/` may be removed when **the durable execution state says
its execution is terminal** — `Done`, `Failed` or `Cancelled`
(`TaskExecutionStatus::is_terminal`, an exhaustive match, so a new status
cannot silently become cleanable).

The durable state is the **only** thing that may authorise a cleanup. A process
scan may still *refuse* one — a visible `cargo` is evidence of activity — but it
can never authorise it. This asymmetry is the direct lesson of the incident:
absence of a compiler is not evidence of absence of work.

Never cleaned, regardless of state: a worktree whose execution is missing from
the database (that is an inconsistency to report, not a directory to delete),
the repository's own `target/`, and any path the managed-path assertion refuses.

## What may be removed

Only `target/`, and only when it is a real directory. A `target` that is a
symlink is left alone: it points at storage this repository does not own.

Sources, Git state, `.git`, worktree metadata and any file outside `target/`
are never touched. Cleanup deletes work that a compiler can rebuild, and
nothing else.

## Cost rules

- Free space is read from the filesystem's own counter — O(1), no walk. This is
  what gates provisioning.
- An exact size is only computed when a human asks for an inventory, and the
  walk stops at a fixed entry budget, reporting a floor rather than stalling.
  A partial answer now beats an exact one after the disk fills.
- Nothing recursive ever runs on the provisioning path.

## Failure handling

A failure to resolve, lock, read or delete stops that target and surfaces a
diagnostic naming the path and the reason. It never proceeds to the next target
silently, and it never falls back to a broader deletion.

## Thresholds

`server.disk_warning_gib` (default 20) logs a warning and continues.
`server.disk_critical_gib` (default 5) refuses provisioning, naming the setting
in the error so the operator knows which knob to turn. A warning configured
below the critical mark is raised to it: a contradictory config must not read
as "merely warn" on a disk that is in fact below the refusal line.

Two further settings (KT-1318) make a launch sweep orphaned lane build dirs and
then refuse below `server.disk_launch_min_free_gib` (default 30), and set how
long such a dir must be idle (`server.disk_sweep_idle_hours`, default 6); see
[disk-usage.md](disk-usage.md).

## Native development and qualification builds

The native backend supervisor exports `CARGO_TARGET_DIR` as
`<checkout>/target`; it does not inherit a target directory from another
checkout. Before its initial and watched `cargo build`, it checks free space on
that exact directory's filesystem and refuses without starting Cargo below the
critical limit. The guard never removes files. Its default is 5 GiB; when a
deployment has changed either server disk threshold, the operator must supply
the same approved values through `KRONN_DEV_BACKEND_DISK_WARNING_GIB` and
`KRONN_DEV_BACKEND_DISK_CRITICAL_GIB` rather than reading a host configuration
file from the shell. [src: file: scripts/dev-backend-supervisor.sh:19-22#CARGO_TARGET_DIR] [src: file: scripts/dev-backend-supervisor.sh:140-163#build_backend] [src: file: scripts/dev-backend-watch-command.sh:24-30#dev-backend-build-guard]
[src: file: scripts/dev-backend-build-guard.sh:8-48#KRONN_DEV_BACKEND_DISK_CRITICAL_GIB]

Kronn's versioned backend and desktop development profiles use line-table-only
debug information, disable incremental compilation, and explicitly retain
debug assertions and overflow checks. A developer needing full debug info may
use Cargo's explicit command-line override, for example
`cargo build --config 'profile.dev.debug=true'`; this is a local choice and is
not a global Cargo setting. [src: file: backend/Cargo.toml:353-364#profile.dev]
[src: file: desktop/src-tauri/Cargo.toml:52-58#profile.dev]

Qualification validation resolves a Cargo validation's effective target through
`cargo metadata` before Quick Exec is allowed to spawn its build. The metadata
call retains the validation's `--manifest-path`, `--config`, and
`--target-dir` inputs, runs offline with a bounded deadline, so root-launched
backend gates measure the same target filesystem as Cargo. A new target is
created only at Cargo's exact target path when its immediate parent is already a
real directory; an existing symlink, non-directory, or inspection failure is
refused. Non-Cargo
validations use their declared working directory. A critical-space refusal is
stored as a refused validation rather than a pass. [src: file: backend/src/core/worktree.rs:1266-1330#ensure_build_disk_headroom]
[src: file: backend/src/api/orchestration.rs:11742-11799#validation_build_path]
[src: file: backend/src/api/orchestration.rs:11798-11894#validation_metadata_command]
[src: file: backend/src/api/orchestration.rs:11567-11584#run_one_validation_with@use]
[src: file: backend/src/api/orchestration.rs:12039-12101#run_one_validation_checked_with_runner]

There is intentionally no automatic lifecycle cleanup for the interactive
target or unknown qualification caches. The only automatic reclamation remains
the existing managed-worktree path: ownership, terminal execution state,
attached sessions, and worker leases are all checked before deletion. [src: file: backend/src/core/worktree.rs:293-388#clean_worktree_build_artifacts]
[src: file: backend/src/db/orchestration.rs:429-542#worktree_cleanup_liveness]

For an interactive or qualification cache outside that managed ownership path,
the bounded policy is refusal and escalation: the build guard names its exact
target and configured critical threshold, while the maintenance inventory lists
managed candidates and their refusal reason. An operator may request a manual,
path-specific reclaim only after the inventory's ownership and terminal-state
checks; this document does not authorise a broad purge or deletion of unknown,
active, or leased targets. [src: file: backend/src/core/worktree.rs:1225-1260#ensure_disk_headroom_for] [src: file: scripts/dev-backend-build-guard.sh:41-44#critical_gib]
[src: file: backend/src/api/maintenance.rs:125-190#list_build_artifacts]
[src: file: backend/src/db/orchestration.rs:429-542#worktree_cleanup_liveness]

## KT-638 profile benchmark record

The principal ran both profiles on September 13, 2026, at the same clean
commit `624df2894d57e83e491f5fd76c29e8e51fd55d5d` (backend tree
`a542a367b8a2015ff88da0de4b651305a86bc8f8`). Both used Cargo 1.98.0 and
rustc 1.98.0, two jobs, offline locked dependencies, and only the `kronn`
backend binary. Debug assertions and overflow checks remained enabled in both.
Each profile had its own initially absent target directory; no cache was
deleted and no backend was started. [src: commit: 624df2894d57e83e491f5fd76c29e8e51fd55d5d]

| Phase | Historical debug=2, incremental=true | New line-tables-only, incremental=false |
| --- | ---: | ---: |
| Cold: wall time / allocated target | 254.182 s / 6,097,596 KiB | 217.998 s / 3,434,628 KiB |
| Warm, unchanged source | 0.457 s / 6,097,596 KiB | 0.447 s / 3,434,628 KiB |
| Touch only `main.rs`, then rebuild | 1.689 s / 6,134,920 KiB | 2.352 s / 3,443,268 KiB |

All six commands exited zero, with identical tracked source before and after;
the touch phases restored the original source timestamps. In this scenario,
the final target decreased from 5.851 GiB to 3.284 GiB (43.87% less), while the
small source-touch rebuild was 0.663 s slower. These are single local
observations, not CI SLO samples or a general performance guarantee. Cold means
an empty Cargo target, not a purged OS/registry cache; independent qualification
work could run in the background. Desktop builds and the complete test-target
footprint were not part of this size comparison.
[src: file: docs/releases/0.13.0-rust-profile-benchmark.json:11-28#measurements]

The new binary also emitted a macOS linker warning that `__eh_frame` exceeded
the compact-unwind table's 16 MiB encoding limit and exception-handling
performance might be affected. It did not fail the build, but this record does
not classify that warning as resolved or claim warning-free linking. Strict
all-target Clippy on the candidate had separately passed; it is not a substitute
for the linked-binary result.
[src: file: docs/releases/0.13.0-rust-profile-benchmark.json:15-20#limitations]

To reproduce the profile inputs with new owned targets:

```text
CARGO_TARGET_DIR=<owned-old-target> CARGO_INCREMENTAL=1 CARGO_PROFILE_DEV_DEBUG=2 CARGO_PROFILE_DEV_INCREMENTAL=true CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=true CARGO_PROFILE_DEV_OVERFLOW_CHECKS=true cargo build --manifest-path backend/Cargo.toml --offline --locked --bin kronn -j 2
CARGO_TARGET_DIR=<owned-new-target> CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_DEV_INCREMENTAL=false CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=true CARGO_PROFILE_DEV_OVERFLOW_CHECKS=true cargo build --manifest-path backend/Cargo.toml --offline --locked --bin kronn -j 2
```

The local helper, six immutable JSON receipts, and separate raw stdout/stderr
logs are retained in `/private/tmp/kt638-profile-benchmark.utIscv`. Relevant
compiler/profile overrides were removed from the child environment before the
listed values were installed; system home variables were never changed. The
versioned receipt below preserves the compact results independently of that
temporary evidence directory. [src: file: docs/releases/0.13.0-rust-profile-benchmark.json:13#raw_evidence_directory]

This measurement completes the profile comparison, not release qualification.
The combined unfiltered backend, frontend, Python, shell, desktop and browser
gates remain separate requirements; backend tests must run against their own
data directory, never the real install. [src: file: docs/testing-quality.md:44-62#test-backend] [src: file: docs/testing-quality.md:114-116#ci-test.yml]
[src: file: docs/testing-quality.md:78-83#KRONN_DATA_DIR]

## Background priority of workers and validations (KT-1633)

A worker's builds and a validation's test run can keep every core busy for
minutes, and nothing used to lower their priority, so the owner's interactive
applications competed with them. Kronn now starts them in the background:

| Host | Mechanism |
|---|---|
| macOS | `/usr/sbin/taskpolicy -b <program> …` (background QoS: CPU, I/O, network) |
| Linux | `/usr/bin/nice -n 10 <program> …` (`/bin/nice` when that is where it lives) |
| Windows | the `BELOW_NORMAL_PRIORITY_CLASS` creation flag |

The launcher `exec`s the program, so the process id, the process group Kronn
kills on a timeout or a cancel, and the program's children (which inherit the
policy) are the same as without it. It sits in front of the OS sandbox, never
behind it.

**What runs in the background**

- A **task worker**'s CLI agent, on its first dispatch and on every re-dispatch
  after a reviewer's `request_changes` (a fix is the same worker again).
- The lane's **first build** (`cargo test --lib --no-run`, the warm-up), including
  under the OS sandbox: the priority travels on the probe command and the
  process runner applies it beneath the sandbox's own launcher.
- Every **validation** command of a task, confined or not.
- A workflow **Agent** step's CLI agent and a workflow **Exec** step's command
  (a heavy autoCode build runs there).

**What does not**

- The backend and the UI.
- Interactive discussions: the room principal's agent and any plain discussion
  turn. Reviews now run as read-only discussions that never build, so there is
  no separate review launch to lower.
- Quick Exec collectors the owner starts.
- The short bounded probes: `cargo metadata` (the validation target lookup),
  `cargo nextest --version` / `cargo fetch --offline` and the `vitest` smoke
  checks.
- Native ACP launches that carry no workflow-step or worker context.

**Turning it off.** Settings > Workers > « Run workers at background priority »
(`workers.background_priority` in `config.toml`, on by default). Saving it takes
effect at the next spawn, with no restart. `KRONN_BACKGROUND_PRIORITY=0`
(`false`, `off` and `no` work too, any case) in the backend's environment turns
it off as well: the mechanism runs only when both the setting and the
environment allow it.

**A host that refuses the launcher.** At boot, before any worker can be
dispatched, the backend runs the launcher once on `true`, on a blocking thread
(`check_launcher_at_boot`); a spawn only reads the stored answer and never waits
on a process. Only a definitive answer is kept. If the launcher is missing or
exits non-zero (a backend running inside an OS sandbox that forbids lowering a
priority gets `taskpolicy: setpriority(): Operation not permitted`), a warning
is logged once and workers and validations keep the backend's priority: a worker
at normal priority beats one that never starts. A transient failure (no process
slot, an interrupted call) is not stored: the boot probe retries, and until an
answer is known a spawn runs at normal priority while a re-check, at most every
30 seconds, runs on a thread of its own.

[src: file: backend/src/core/background_priority.rs:104-133#background_priority]
[src: file: backend/src/core/background_priority.rs:168-182#plan_here]
[src: file: backend/src/core/background_priority.rs:293-295#check_launcher_at_boot]
[src: file: backend/src/core/cmd.rs:351-362#async_cmd_with]
[src: file: backend/src/core/cmd.rs:391-400#sync_cmd_with]
[src: file: backend/src/core/task_worker_env.rs:853]
[src: file: backend/src/core/task_worker_lane_warm.rs:917]
[src: file: backend/src/agents/runner.rs:16983-16992#agent_launch_priority]
[src: file: backend/src/core/quick_exec.rs:694-718#build_command]
[src: file: backend/src/workflows/steps.rs:1413]
[src: file: backend/src/workflows/exec_step.rs:74-90#EXEC_STEP_PRIORITY]
[src: file: backend/src/core/config.rs:610-611]

## Native task workers and their build directories (KT-2121)

Kronn prepares the lane before dispatching Claude Code or Codex. It fetches
dependencies, runs the first build when needed and checks the tools listed
in the brief. Direct launches and ACP adapters use the same Cargo target for
builds and intermediate files, offline dependencies, private package caches,
scratch data and ports. Joined CLI sessions manage their own environment.
HTTP workers have no local shell.

A Codex worker can write its worktree and its own `target/wt-<lane>` build
directory. Git metadata stays read-only. When Kronn supplies the sandbox,
Seatbelt or Bubblewrap grants that directory. Otherwise Kronn passes the
directory to `codex exec --add-dir` under `workspace-write`. A linked or
unwritable target, a conflicting sandbox policy or a launch through WSL
that cannot map the host directory stops the Codex worker with a reason.
Claude Code retains its own sandbox policy and can use a linked target.

## A failed lane warm-up is never silent (KT-1736)

On 2026-11-12 every lane's warm-up ended `first_build.outcome = "failed"` after
about 90 s (`task_execution_events`, `action = 'lane_warm_start'`), so each worker
met a cold lane (KT-1718 measured 41 min 43 s for its first
`cargo test --lib <filter>`). The stored reason was only the last 300 bytes of
`cargo test --no-run` — the end of the `cc` command line of the file that failed
(`…/aws-lc-sys-0.44.0/…/arm/aes/aes-xts-enc.S`) and cargo's
`warning: build failed` epilogue — never the compiler's own message, printed far
above. The warm-up ran to completion for the other jobs (hence the 90 s) and left
no `.kronn-warm.json`.

What was established, and what was not:

- The failure is specific to the warm-up's environment: the same crate builds
  from a clean lane in a worker's own shell (`cargo build -p aws-lc-sys`,
  1 min 04 s) and, replaying the warm-up's sealed environment without the OS
  sandbox, cargo does not even consider the crate stale on a lane seeded from the
  main checkout (no `dirty:` line for `aws-lc-sys` under
  `CARGO_LOG=cargo::core::compiler::fingerprint=info`; its build script only
  tracks `MACOSX_DEPLOYMENT_TARGET`, `CC`, `CFLAGS`, `AWS_LC_SYS_*`… and the
  seed's run recorded none of them). So the `.S` compile only runs, and fails,
  on a lane whose seed lacks a fresh `aws-lc-sys` build.
- The later lanes of the day end `timed_out`, not `failed`: the lane of this very
  task was seeded in 522 ms and its first build then ran 1 800 043 ms — the
  `KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS` bound — without an `aws-lc-sys` error.
  `cargo test --no-run` rebuilt the worktree's own crate (a workspace crate is
  fingerprinted by its path, so a seed never covers it) for the lib test binary
  **and for every `tests/*.rs` binary**, which does not fit in 30 minutes on a
  loaded host. A targeted `cargo test --lib <filter>` needs the first of them
  only — see "What the warm-up builds" below.
- The failing file is an assembly source, and the cause is measured (13/11,
  unsandboxed shell, the worker's Seatbelt rules from `seatbelt_profile_with`,
  writable = one lane directory `W`, `TMPDIR=W/tmp`):

  | Replay of `cc -c …/arm/aes/aes-xts-enc.S -o W/b.o` | Result |
  |---|---|
  | worker profile, unchanged | `clang: error: unable to make temporary file: Operation not permitted` |
  | + `(subpath "/private/var/folders/<u>/T")` — the real path of `getconf DARWIN_USER_TEMP_DIR` | passes the temp stage (`/var/folders/…` without `/private` does **not** match) |
  | + `/private/tmp` | still fails |
  | worker profile, unchanged, `-save-temps=obj` | passes the temp stage |

  Apple clang compiles a `.S` as two jobs (preprocess to a temporary `.s`, then
  `-cc1as`). The first job's temporary file is created in the per-user Darwin temp
  directory, which the worker profile does not grant — a `.c` source has no such
  file, hence only the assembly sources fail. A first error line that names
  `unable to make temporary file` is therefore the signature of this cause.

**The fix: the temporary file stays in the lane.** The lane environment
(`WorkerLane::env`, so the warm-up, every validation whatever its reach *and* the worker's
own shell) carries `-save-temps=obj` on macOS for a project that builds C through
`cc` — under the target-scoped `CFLAGS_aarch64_apple_darwin` /
`CFLAGS_x86_64_apple_darwin` since KT-1742 (it was a plain `CFLAGS` on every macOS
lane in KT-1736), and configurable globally and per project; see "Seed and lane
agree on the C flags" below: clang
then writes its intermediate files next to the object file, inside the lane's own
target, and the profile is **not** widened. The alternative — granting the real
`DARWIN_USER_TEMP_DIR` to the profile — would let worker-written code (a
`build.rs`, a test) write into a directory shared with every other process of the
owner's session, and was not taken.

- Checked with `aws-lc-sys` 0.44.0 and `libsqlite3-sys` rebuilt from an empty
  target with the flag (`CFLAGS=-save-temps=obj cargo build --offline --locked
  -p aws-lc-sys -p libsqlite3-sys`): exit 0 in 1 min 38 s, 629 saved `.s`/`.i`
  temps (`aes-xts-enc.s` among them) next to the objects. The crate's own probes
  (`is_flag_supported`, the `memcmp` check) are unaffected, so the flag is safe for
  the build scripts of the graph. That run was in a worker's sandbox, which does
  not reproduce the refusal, so it proves the flag breaks no build — not the
  refusal's absence; the refusal's absence under the profile is the replay row
  above.
- A lane whose seed was built without the flag recompiles its `cc` build scripts
  (the `cc` crate tracks `CFLAGS` with `rerun-if-env-changed`) **and everything
  that depends on them**. KT-1736 called that "the cost of the fix"; on 13/11 it
  was the cause of the next timeout, and KT-1742 removes it by having Kronn build
  the project's seed with the same flag before cloning it (next section). Linux hosts are untouched: bubblewrap gives
  a private `/tmp`, so the variable is not set there.
- The lane sets the flag as a default: a command that sets its own
  (`probe.env`) wins over the lane's variable, but a plain `CFLAGS` of a project is
  shadowed by it in `cc`-based builds, since `cc` reads `CFLAGS_<target>` before
  `CFLAGS` (KT-1742).

**What the warm-up builds (decided by the owner, KT-1736).** The first build is
`cargo test --lib --no-run --locked --offline` — the dependency graph (the test
profile inherits `dev`, so its dependencies are the `dev` ones) and the crate's
own **lib test binary**: exactly what a worker's first targeted
`cargo test --lib <filter>` needs. It no longer builds every `tests/*.rs`
integration binary (each links the whole crate again; with them the warm-up ended
`timed_out` at the 30-minute bound on 12/11); the validations that run them build
them. A manifest with no library target (no `src/lib.rs`, no `[lib]`) keeps the
whole-package `cargo test --no-run`, since `--lib` would be an error there.

So the failure now explains itself the next time it happens:

- **The event keeps the first errors.** `ProcessProbeRunner` scans a probe's
  stderr while it streams and keeps its first 8 error lines (`error…`,
  `… : error`, `fatal error`, `error occurred`, `panicked at`; each clipped to 400
  characters around an ellipsis, so the file name at the end of a `cc` command
  survives) beside the last 300 bytes. A failed probe's reason reads
  `exited with exit status: 101: first errors: … | last output: …`. Every probe
  that goes through the process runner gets it, not only the warm-up.
- **The room says so.** When the first build fails or times out, the worker's
  room gets a system line before the worker is dispatched —
  `⚠️ préchauffage échoué : <cause>` (`⚠️ warm-up failed: <cause>` in an English
  room) followed by the fact that the worker starts on a cold lane. The cause is
  the recorded reason, clipped to 900 characters. A warm, cancelled or skipped
  first build posts nothing. KT-2034: with several roots the line is per root —
  `` `backend` : chaude `` / `` `desktop/src-tauri` : froide — <cause> `` — headed
  `⚠️ préchauffage partiel :` when a root is warm; "cold lane" is said only when
  no root is. A root not built because it is not warmable in a lane (below)
  counts as cold, with its reason, even when every build that ran succeeded.

**Reproducing a warm-up by hand.** Replay the same command in the lane, under the
OS sandbox the warm-up uses
(`sandbox-exec -p <profile> cargo test --lib --no-run --locked --offline` from the
manifest directory, `TMPDIR=<lane target>/.kronn-tmp`, the lane's `CARGO_*` and
`CFLAGS` variables), then read the first error lines of the execution's
`lane_warm_start` event. A worker cannot do this itself: `sandbox-exec` does not
nest, so the replay has to come from an unsandboxed shell (the principal's, or the
owner's terminal). To test one compile alone, run the `cc` command of the failing
file under the profile with `-save-temps=obj` added or removed.

**What Kronn writes into a lane (KT-2131).** Kronn writes into a lane's write
roots outside the sandbox, on every launch, after workers may have run there:
the warm marker, the dependency layer and its marker, the Cargo home links, the
lane's data and temp dirs, the git shim (`.kronn/bin/git`), the agent temp dir,
attachment mirrors, task submodule parents, the agent configs copied into a new
worktree (whose checkout may track a link there) and the docs a delivery
re-anchors. Each of these is reached from the parent of the outermost write
root (or from the work dir) through directories opened `O_NOFOLLOW|O_DIRECTORY`
(`core/rooted_fd.rs`). The markers, the shim, the mirrors, the configs and the
docs are fresh `O_EXCL|O_NOFOLLOW` files renamed in place, so a link a worker
planted is replaced, never written through (a config the checkout tracks as a
link is left as it is). A lane whose write roots or temp dir are reached through
a link, on the way or as themselves, is not run: the sandbox resolves its roots
once, and grants only a root that resolves to where it lies.

What is left needs a process writing the lane at that very moment (a race), in
a directory just reached without a link:

- the Cargo home's links and the dependency layer's entries, links, Composer
  copies and PHP proxies (`task_worker_env_layers.rs`), made by path while the
  lane is provisioned;
- a lane seed's `copy_tree` (`task_worker_lane_seeds.rs`), made in a fresh
  staging directory of the worktree, then published by `rooted_io`;
- the HTTP agent's workspace tools (`api/agent_workspace_tools.rs`), which
  check a canonical path inside the workspace, then open it by path;
- a task submodule's `git clone`, into a path just checked not to be a link.

**Measuring.** The number that matters is *lane start → first targeted test
result*: the `lane_warm_start` event's `seed_ms`, `queued_ms` and
`first_build.duration_ms` give the warm-up's share (`timed_steps`), and the
worker's first `cargo test --lib <filter>` the rest. A warm lane is one whose
target holds `.kronn-warm.json`.

Measured on 2026-11-12 on the lane of KT-1736 itself (host load 15–25):

| Step | Duration |
|---|---|
| worktree creation / lane provision / seed clone | 2.8 s / 0.1 s / 0.5 s |
| first build (`cargo test --no-run`, before) | 1 800.0 s — the bound, `timed_out`, no marker |
| smoke check | 1.3 s |
| worker's own `cargo test --lib` build of the `kronn` lib test target, same seeded lane, afterwards | 22 min 19 s, then 8 s for 43 tests |

So on a seeded lane the first targeted result costs about 22 minutes of
compilation of the worktree's own crate, whichever process pays it. Before this
change that compile came *after* a warm-up that had either failed in 90 s
(`aws-lc-sys`, KT-1718: 41 min 43 s to the first test on a fully cold lane) or
spent its whole 30 minutes also building every integration binary. After it, the
warm-up is that same lib-test compile: the figure to expect is the ~22 minutes
above moved from the worker's turn into the warm-up, a worker whose first
`cargo test --lib <filter>` then takes seconds, and a `.kronn-warm.json` in the
target.

The principal confirmed the cause and the fix outside the worker sandbox:
`sandbox-exec` with a worker-like profile and `cargo build --offline --locked -p
aws-lc-sys` on a fresh target fails without `CFLAGS` (`clang: error: unable to
make temporary file: Operation not permitted`, exit 101) and succeeds with
`CFLAGS=-save-temps=obj` (exit 0, 20.81 s). The end-to-end measurement below is
a post-integration live check, run once the restarted Kronn carries this change.

**Not measured here:** a fresh lane's warm-up *under the Seatbelt profile* ending
`succeeded` with the marker written, and the resulting lane start → first test
result. A worker cannot run the profile (see above) and the lane of this task was
seeded before the change; the owner's Mac is where it is read: launch a task on a
project whose seed lacks a fresh `aws-lc-sys`, then read `lane_warm_start`
(`first_build.outcome`, `duration_ms`) and check the lane target for
`.kronn-warm.json`.

[src: file: backend/src/core/process_probe.rs:451-494#drain_output]
[src: file: backend/src/core/task_worker_env.rs:73-85#CLANG_KEEP_TEMPS_IN_OBJ_DIR]
[src: file: backend/src/core/task_worker_env.rs:152-172#compiler_temp_env_for]
[src: file: backend/src/core/task_worker_lane_warm.rs:1701-1713#warm_lane_cancellable]
[src: file: backend/src/core/task_worker_lane_warm.rs:3426-3438#first_build_args]
[src: file: backend/src/core/project_toolchains.rs:657#has_lib_target]
[src: file: backend/src/core/task_worker_sandbox.rs:445-499#seatbelt_profile_with]
[src: file: backend/src/api/orchestration.rs:17468-17521#warm_failure_notice]

## Seed and lane agree on the C flags (KT-1742)

**What happened.** After KT-1736 the two first lanes of 13/11 (KT-1595, KT-1731)
and this task's own lane ended `first_build: timed_out` at 1 800 026 / 1 800 037 /
1 800 030 ms (`build_jobs` 3, seed `main_checkout`, clone under 1 s, host load
8–11), with no `.kronn-warm.json`. `aws-lc-sys` itself now built (its `.i`/`.s`
temps sat beside the `.o`); the time went elsewhere.

**Cause, measured** (13/11, a shell with the lane's environment, outside the OS
sandbox; the seed is the main checkout's `target/debug`, cloned with
`cp -cR` in 7 s):

- `CARGO_LOG=cargo::core::compiler::fingerprint=info cargo test --lib --no-run
  --locked --offline -v` on that clone with the lane's `CFLAGS=-save-temps=obj`
  logs, for the two `cc` build scripts of the graph,
  `dirty: EnvVarChanged { name: "CFLAGS", old_value: None, new_value:
  Some("-save-temps=obj") }` (`aws-lc-sys` `build-script-main`, `libsqlite3-sys`
  `build-script-build`), and then `dirty: UnitDependencyInfoChanged` /
  `StaleDepFingerprint` on everything that depends on them: `aws-lc-sys` (lib),
  `aws-lc-rs` (lib and build script), `rustls`, `rustls-webpki`, `tungstenite`,
  `libsqlite3-sys` (lib), `utoipa-swagger-ui`… (the log was cut at 45 s; the
  complete list is the `Dirty` list of the probe seed below).
- The seed's `run-build-script-*.json` fingerprints record `CFLAGS: None`; this
  task's lane, after its own timed-out warm-up, records
  `CFLAGS: '-save-temps=obj'`. The `cc` crate reads (and so fingerprints)
  `AWS_LC_SYS_CFLAGS[_<target>]`, `CFLAGS_<target>` and `CFLAGS`; the lane set the
  last one and the seed never did.
- Rebuilt by the flag alone: `aws-lc-sys` and `libsqlite3-sys`, then their
  dependents `aws-lc-rs`, `rustls`, `rustls-webpki`, `tokio-rustls`, `tungstenite`,
  `hyper-rustls`, `rustls-platform-verifier`, `tokio-tungstenite`, `axum`,
  `reqwest`, `utoipa-swagger-ui`, `rusqlite` (`cargo build -v` `Dirty …: the env
  variable CFLAGS… changed` / `info of dependency … changed`).

Nothing in that is specific to Kronn's repository: **any** Rust project that
builds C through `cc` (TLS, SQLite, zstd…) and is warmed from its own main-checkout
target meets it. The fix is therefore in the engine, configurable, and does not
rely on a file of the project.

### The fix, generic

**1. The lane's compiler environment is a setting with a detected default**
(`core/task_worker_lane_settings.rs`). Resolved field by field, project over
global over detected:

| Setting | Detected default | Global (`[workers.lane_warm]`, Settings > Workers) | Per project (stored with the project's workspace settings, project card) |
|---|---|---|---|
| `compiler_env` — one `NAME=value` per entry | on macOS, `CFLAGS_aarch64_apple_darwin` / `CFLAGS_x86_64_apple_darwin` = `-save-temps=obj`, **only** when a Rust root of the project lists `cc` in its `Cargo.lock`; nothing otherwise (a project that is not a Rust one, any other host) | replaces it; an empty list means none at all | replaces the global one |
| `seed_alignment` | on | on / off | on / off |
| `first_build_command` | none: the detected cargo warm-up of every Rust root | a shell command that replaces it (runs **only under the lane's OS sandbox**, see 5) | idem |
| `first_build_timeout_min` | 60 | 1–1440 | idem |
| `rust_roots` — the Rust roots to warm, directories relative to the repository (`.` for its root) | every root found from the manifests | not offered (it cannot name directories of repositories it does not know) | the list; blank = every root; a name that is no root is reported in the record, never silently ignored |

The first build's bound resolves **project setting > global setting >
`KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS` > the 60-min default**: the variable
only fills a bound that no setting gave (`WarmStartSettings::with_configured_timeout`,
`EffectiveLaneSettings::configured_first_build_timeout`), and Settings > Workers
and the project card show a notice under the field when it is set on the host
(`GET /api/config/workers/first-build-env-secs`). Before KT-1742's last round
the variable won over both. The flags are target-scoped, never a plain `CFLAGS`: `cc` reads them first
and they reach no Linux or Windows build. The names are validated (portable
names, no `KRONN_*`, none of the variables the lane owns: `CARGO_TARGET_DIR`,
`CARGO_HOME`, `CARGO_BUILD_JOBS`, `CARGO_NET_OFFLINE`, `TMPDIR`, `PATH`). Every
consumer of the lane's environment (the warm-up, the worker's launch, its
sandbox) reads the same resolution, so a build the worker runs later sees the very
environment the seed and the first build were made with.

**2. The seed is built once with that environment** (`core/task_worker_seed_align.rs`).
A seed is the project's own main-checkout target, and nothing in the repository
says which environment built it, so Kronn keeps a stamp beside it,
`<target>/.kronn-seed-env.json` (outside `debug/`, which is what a lane clones):
the compiler environment, the hash of the main checkout crate's `Cargo.lock`, and
the newest modification time of a `run-build-script-*` fingerprint file when the
stamp was written.

- stamp present and matching (same environment, same lock, no build script run
  since — the owner's own build under another environment re-runs the `cc` build
  scripts, which moves that time): the seed is cloned as it is, **no build**;
- stamp missing or different: Kronn runs ONE `cargo build --locked --offline` in
  the seed's own crate directory of the main checkout, outside any sandbox, behind
  the same gate slot and jobs cap as the first build, at background priority, with
  the lane's compiler environment, the host's Cargo home and
  `CARGO_TARGET_DIR` aimed at the seed (nothing of the lane's ports or data), then
  writes the stamp and clones. Its bound is half the first-build bound. The next
  lane of the project with the same lock reuses it;
- **the owner's builds are never disturbed.** Before building, Kronn waits (bounded,
  2 min) for Cargo's locks on `debug/` (`.cargo-lock`, and `.cargo-build-lock`
  and `.cargo-artifact-lock` where Cargo 1.98 writes them); if a build of the owner's
  still holds one, nothing is built, the record says
  `aligned: false (a build holds the seed's Cargo lock …)` and the lane falls back to
  what it did before: a seed a build is writing is not cloned either (KT-1691), so
  the lane starts from the target it has. A failed or timed-out seed build is
  reported the same way, and leaves no stamp;
- not attempted (`aligned: skipped(<reason>)`): alignment off, no compiler
  environment to align to (Linux, no `cc`), no `target/debug` yet in the main
  checkout (Kronn does not create a target in the owner's checkout), the lane does
  not use the host's Cargo home, or no seed target could be resolved.

A trade-off stated plainly: the build is the owner's own `cargo build` of their
**current** checkout, in their target. And because the owner's own `cargo` (the dev
supervisor, an IDE) normally runs without the lane's variables, it re-runs the `cc`
build scripts of the seed the next time it builds, which un-aligns the seed again;
the next lane then notices (the build-script time moved) and aligns once more. A
project that wants one stable fingerprint sets the same variables in its own
`.cargo/config.toml` `[env]` or in its own build scripts; Kronn then finds nothing
to rebuild (its seed build is a no-op) and only writes the stamp.

**3. The warm-up does not assume Kronn's layout** (`core/project_toolchains.rs`,
the one place KT-1747's generic toolchain detection reuses):

- every **Rust workspace root** is found from the manifests, anywhere in the
  checkout up to four levels deep (`backend/`, `redis-flush/`,
  `desktop/src-tauri/`…; a directory with a `Cargo.toml` is a root and its members
  are not searched; `target`, `node_modules`, `vendor`, hidden and `.kronn`
  directories are skipped; at most 8). Each is built
  (`cargo test [--lib] --no-run --locked --offline` in its own directory), seeded
  and aligned; the build bound is shared by all of them;
- the seed of a root is its own target directory: `cargo metadata --format-version
  1 --no-deps --offline` run **in the main checkout** (so only the owner's
  `.cargo/config.toml` speaks; a worker's edit of its own worktree cannot point the
  seed anywhere) and its `target_directory`, never a hard-coded `<repo>/target/debug`.
  The lane has one `debug/`: the first seed is cloned whole, the others are merged
  into it entry by entry (Cargo names every unit by a hash). What a root did is
  remembered **per root** (see 5), not by one lane-wide hash;
- a project with **no Rust root** gets no cargo stub and no Cargo warm-up: the
  record says `no Cargo.toml in the repository and no first-build command declared
  for this project: nothing to warm`. Its owner can declare a **first-build command**
  (global or per project; run in the worktree root **under the lane's OS sandbox**,
  under the same bound, journalled as the crate `command`, marked by a key over the
  command, the locks and the compiler environment): a `composer install`, an
  `npm ci`. KT-1747 provides the dependency directories such a command writes into.
- **KT-1747 — every toolchain, at any depth** (`detect_toolchains` in
  `core/project_toolchains.rs`): besides Cargo, a manifest finds a Node package
  (`package.json`; npm, yarn or pnpm from `packageManager`, else the lock file),
  a Composer one (`composer.json`), CocoaPods (`Podfile`), Xcode (`*.xcodeproj` /
  `*.xcworkspace`) and a Makefile, up to four levels deep, never entering
  `node_modules`, `vendor`, `Pods`, `target`, hidden directories or Xcode bundles.
  Three consumers read this one profile:
  1. **Dependency directories** — the lane layers each root's `node_modules/`,
     `vendor/` or `Pods/` (entry by entry, read-only from the main checkout, never
     replacing a directory the project commits, listed in the sandbox's read roots,
     never a write root, locally git-excluded). `frontend/node_modules` keeps its
     dedicated link (its Vitest capability probe); every other one is a
     `Provisioned.dependency_layers` entry. Two things must not link back to the
     main checkout, or a test run in the lane runs the MAIN checkout's code (a false
     green): a Composer `vendor/autoload.php`, `vendor/composer/` and `vendor/bin/`
     are real files of the lane (PHP resolves symlinks in `__DIR__`, and
     `autoload_static.php` maps the project's namespace as `__DIR__ . '/../..' .
     '/src'`; a `bin/` link to a PHP script becomes the proxy Composer writes, which
     sets `$GLOBALS['_composer_autoload_path']` to the lane's autoloader), and a
     Node workspace package (a relative `node_modules/<pkg>` or `@scope/<pkg>` link
     to a package directory of the repository) is the same relative link, so it
     resolves to the lane's own copy. Only third-party package directories stay links.
     A launch **warns** for each layer the main checkout has not installed, naming
     the command (`npm ci`, `yarn install --frozen-lockfile`, `pnpm install
     --frozen-lockfile`, `composer install`, `pod install`) and where to run it; a
     lane never installs.
  2. **Per-project override** — `dependency_dirs` of the project's lane-warm entry
     (a project's own setting, like `rust_roots`): unset = the detected ones, a list
     = exactly those, an empty list = none. An entry outside the repository (`/x`,
     `..`) is refused on save and ignored with a warning if it ever reaches a lane.
  3. **The worker brief** — a *Project conventions* section (in the room's language)
     lists each toolchain, its directory and where its dependencies live, then the
     project's own agent instructions (a pointer to `AGENTS.md`, `CLAUDE.md`,
     `GEMINI.md`, `.github/copilot-instructions.md`, `ai/index.md`… with a short
     excerpt that never quotes a line that looks like a credential) and the commit
     format its history shows (`CommitFacts::brief_line`); it is absent when none is
     known. It is composed from the worktree (`core/brief_conventions.rs`), so the
     brief of another project never names Kronn's: the *Doc citations* section is
     carried only when the project's docs hold `[src:]` citations, the *UI captures*
     one only when a Node root depends on a UI framework or a dev server, the cargo
     gate only when a Cargo root is detected (any other project, one Kronn does not
     recognise included, gets the generic gate). The launch probes follow the same
     profile: `cargo fetch --offline --locked` runs in each detected Cargo root (a
     crate in `redis-flush/` is probed there, and a failing root is named), and
     `cargo nextest --version` only when the project configures nextest
     (`.config/nextest.toml` in a Cargo root or at the repository root, Kronn's own
     `backend/.config/nextest.toml`); a project that tests with `cargo test` is never
     marked red on a host without nextest. vitest runs in the first Node root that
     has it (a workspace package may use its workspace root's); a Node root that does
     not use vitest is "not applicable", never "unavailable", and the worker is told
     to run the project's own test commands.
  - A package of a Node workspace (an ancestor up to the repository root with a
    `workspaces` field or `pnpm-workspace.yaml`) takes its manager from the nearest
    directory that declares one (`packageManager`, then the lock file), so a yarn or
    pnpm workspace is never reported as npm. Its dependencies are installed by the
    workspace root: its own missing `node_modules` is neither a launch warning nor a
    blocker, and an install notice names the workspace root's command. A package
    with its own lock file (`e2e/package-lock.json` beside a root `workspaces`) is
    not hoisted: it is its own root, and its missing `node_modules` warns and blocks.
  - Detection never enters `fixtures`, `examples`, `dist` or `build` directories and
    never follows a directory link.
  - The ignore rule of a dependency layer is written like the frontend link's: to the
    REGISTERED checkout's `info/exclude` (`ensure_local_git_exclude_pinned_for`),
    never to wherever the lane's agent-writable `.git` pointer says (KT-1595).
  The settings screen has no field for `dependency_dirs` yet (the entry is set
  through the project's workspace settings API); the form is a follow-up. A save of
  the other lane-warm fields carries it through unchanged (`configOf(draft, stored)`
  in `frontend/src/lib/laneWarm.ts` keeps every field the form does not know), as
  the commit identity is kept by the same save.

**4b. The executables a project's validations may run (KT-1751).** A persisted
validation is one binary from Quick Exec's built-in list (`cargo`, `make`, `node`,
`pnpm`, `npm`, …) followed by literal arguments. A PHP, Go or Python project needs
more (`composer`, `go`, `pytest`, `vendor/bin/phpunit`), and Kronn does not guess:
the **project's own** `validation_executables` (the lane-warm entry of its workspace
settings, a list of bare program names or repository-relative paths) is the human's
decision, and only that list widens the allowlist, for that project:

- the human sets it on the project card, block Lane warm-up, field "Validation
  executables" (one entry per line), which is where a refusal sends them;
- the global Settings > Workers entry is never read for it (what one owner trusts for
  one project would widen every other): a save that carries one there is refused,
  and no agent tool writes it;
- an entry is a plain program name (`composer`) or a path inside the repository
  (`vendor/bin/phpunit`, a leading `./` dropped on save where the rest is still a
  path); a repository file at the root keeps its `./` (`./gradlew`, `./mvnw`), since
  without it, it would be a name. A shell, an option, an absolute path, a `..` or a
  character a shell would read is refused on save. A name and a path never match each
  other: `composer` admits the program on the PATH, never a repository file
  `./composer`, and `./gradlew` admits the repository's wrapper, never a `gradlew` on
  the PATH;
- a repository-relative executable is run from the worktree it was checked in: it must
  be listed exactly, resolve (links followed) to a file inside the worktree, and the
  process that starts is that resolved file;
- one exception, for a lane's layered dependency directories (section 4): their
  entries link to the main checkout, so a listed `vendor/phpunit/phpunit/phpunit` or
  `node_modules/.bin/jest` resolves outside the worktree. It is admitted when the
  listed path lies in a dependency directory the lane takes from the main checkout
  AND resolves into the main checkout's copy of that same directory, the main
  checkout being the one the lane's path names (`<repo>/.kronn/worktrees/<name>`).
  Nothing wider: a layer entry re-pointed elsewhere is still refused. Composer's
  `vendor/bin/*` is a lane-owned copy and resolves inside the worktree anyway;
- the run checks the list of the project that owns the worktree: a managed
  `<repo>/.kronn/worktrees/<name>` belongs to `<repo>`, and a tree anywhere else (a
  configured worktree root, an autoCode root, a sub-directory) to the registered
  project whose own `git worktree list` (asked of the registered checkout, never of
  the lane) names it. The owner is chosen among every registered project, with a
  lane entry or not. Kronn keeps their checkouts and lane entries in memory, and
  rebuilds that snapshot whole from the project table
  (`task_worker_lane_settings::rebuild`, through `kronn::arm_lane_settings`) at the
  standalone boot and the desktop boot, after an import (right after its commit,
  before the files it writes) and after a reset. Until one such rebuild succeeds the
  snapshot is unarmed: a project listing that fails empties it, and while unarmed
  only a managed `<repo>/.kronn/worktrees/<name>` is resolved, so a registry filled
  by later saves alone never hands an outer project's list to a nested one. In
  between it updates one project at a time: registered on create, add-folder, clone
  and bootstrap (dropping a lane entry left at that path only when no registered
  project holds it, so a second project at a live project's path never takes its
  list away), moved on a remap or a re-clone, dropped on delete, published on each
  workspace save. A removed folder is
  still forgotten or moved under either spelling of its path (its key, found from
  its deepest existing ancestor, and the path as stored). The most
  specific tree wins; at equal depth a project's own checkout beats a tree it only
  shares through a common repository, and a tie that is still left gives no
  project; a repository nested between the winning tree and the worktree owns the
  worktree. So a project registered inside another one (a monorepo sub-folder, with
  or without a repository of its own) gets its own list, or nothing when it has
  none, never the outer project's. The intake of a validation (campaign, swap, launch) has no
  project, so it only keeps a name no project lists from being accepted, and the
  run's own refusal is the one that decides.

**4c. Per-lane package-manager caches (KT-1751).** A lane may write only its
worktree and its target, so a package manager that caches in the user's home
(`~/.npm`, `~/.cache/yarn`, `~/.composer`) would fail its first install. The lane's
environment (`WorkerLane::env`) moves the download cache of each manager the
project's manifests show, at any depth, to `<worktree>/.kronn/data/cache/<name>`:
`npm_config_cache` (npm), `YARN_CACHE_FOLDER` (yarn), `COMPOSER_CACHE_DIR`
(composer) (`ToolchainKind::cache_env`, `project_toolchains::cache_env`). pnpm keeps
the host's read-only store, Cargo its `CARGO_HOME`; a project that uses none of the
three (Kronn's own: Cargo and pnpm) gets no new variable, so nothing it cached is
invalidated. The opt-in sandbox profiles of the ticket are not done.

**5. Per root, and only under the sandbox** (`core/task_worker_root_marks.rs`,
`core/task_worker_lane_warm.rs`). Kronn's own repository has two roots, `backend/`
and `desktop/src-tauri/`, and they do not warm alike: the desktop one needs system
libraries (GTK, WebKit) a host may lack. A lane-wide marker made its failure erase
the backend's success and be paid again by every relaunch and every new lane. So:

- **a mark per root** in the lane's `.kronn-warm.json` (`roots: [{path, key,
  state: built|failed, reason?, at_unix}]`). The key is a hash of the root, **its**
  `Cargo.lock` hash and the lane's compiler environment (sorted). One root's success
  survives another's failure; a changed lock rebuilds that root only. A marker
  written before (no `roots`) still vouches for the whole lane at its old key;
- **a failure is cached beside the seed**, in `<seed target>/.kronn-warm-failures.json`
  (outside `debug/`, written by Kronn only, never by a worker): a root that FAILED for
  a key is not tried by any later lane of the project until its lock or the
  environment changes. It is reported as `build: failed("not retried: it failed
  before for this Cargo.lock and compiler environment: <reason>")`, takes no build
  slot and does not make the aggregate `first_build` fail (only a root that failed
  *in this run* does, and its detail names the root). A root that builds again
  clears its entry. A **timeout**, a **cancellation**, and a build that never started
  (`not run: …` from a host with no sandbox, `cannot start …`) are never cached: they
  say nothing about the root. To retry a cached failure sooner, delete that file;
- **a root that cannot compile in a lane is not built** (KT-2034). A Tauri app embeds
  its `build.frontendDist` (`distDir` before Tauri 2) at compile time, and that path
  is a frontend build output a fresh lane never has: `tauri::generate_context!()`
  panics after the whole dependency graph compiled. Such a root is reported
  `build: not_warmable(<the key and the missing path>)`, takes no build slot, leaves
  no mark (the next warm-up checks again) and does not change the aggregate; a dev
  URL is not a path. `project_toolchains::missing_compile_input` holds the check;
- **a seed alignment build that fails is cached too** (`.kronn-seed-env-failure.json`
  beside the stamp), for the same lock and environment — but only for 6 hours, because
  unlike a lane (a clean checkout of the base) the seed is built from the owner's live
  tree, where a failure may be half-written code;
- `first_build_pending` (what decides whether the worker's start waits for a first
  build) is per root as well; a root that failed in *another* lane is only known once
  its seed is resolved, so a brand-new lane counts as pending and its warm-up then
  skips that root at once;
- **the declared command runs only under the lane's OS sandbox.** The worktree it
  runs in holds what the worker wrote (`package.json` scripts, a `Makefile`, composer
  scripts), and on a resumed lane that includes files written in an earlier turn; run
  with the host's rights, `npm ci` would execute them as the user. The command goes
  through the same `SandboxedProbeRunner` as the cargo first build (so the process
  Kronn starts is the sandbox launcher and `sh -c` starts inside it: writes confined
  to the lane, no network). The engine also refuses it itself when the runner it was
  given does not report `confined()`, and a host with no usable sandbox refuses it
  (`not run: …`): the record says `first_build: failed("the declared first-build
  command was not run: … only runs under the lane's OS sandbox …")` or the runner's
  reason, nothing reaches a process, nothing is marked warm. Consequence of the
  sandbox, said plainly: a command that needs the network (`npm ci` from a registry)
  fails there; it works for what is already cached or vendored, and KT-1747's
  dependency provisioning is the place for the rest.

**4. What the journal says.** `lane_warm_start` keeps its shape and gains
`seed.aligned` (on the `cloned` outcome: the first root's) and `crates`, one entry
per Rust root (or the declared command): `path`, `seed_target`,
`seed_aligned` (`{"state":"aligned","rebuilt":true|false,"build_ms":…}`,
`{"state":"not_aligned","reason":…}` or `{"state":"skipped","reason":…}`) and its
own `build` outcome. `first_build` is their aggregate.

**Why not the first attempt** (an `[env]` table in the repository's
`.cargo/config.toml`, same two variables, pinned by a test, kept for one review
round): it aligned the Kronn repository only. Any other project's seed was still
built without the lane's flags, so every lane rebuilt its `cc` crates and
dependents. Rejected for that reason, and removed. The other options of the task:

| Option | Verdict |
|---|---|
| Set a plain `CFLAGS` | rejected: reaches the Linux and Windows builds too (a clang flag handed to MSVC; not tried) |
| Set it in the dev supervisor scripts only | rejected: Kronn-only, and any other `cargo` of the owner flips the shared target's fingerprint back and forth |
| Scope it to `aws-lc-sys` (`AWS_LC_SYS_CFLAGS`) | rejected: `aws-lc-sys` and the 11 crates above it still differ from a seed without it; only `libsqlite3-sys` would be spared |
| Stop setting it in the lane | rejected: it is what lets `aws-lc-sys`'s `.S` sources build under the Seatbelt profile (KT-1736) |
| `CFLAGS_<apple triple>` in the lane + a seed aligned by Kronn | **taken**: no effect off macOS, read by `cc` first, identical value on both sides by construction (the first build and the seed build both take the resolved environment) |

**Pinned** (`task_worker_lane_warm_test.rs`, `task_worker_seed_align_test.rs`,
`task_worker_lane_settings_test.rs`, `project_toolchains_test.rs`,
`task_worker_lane_warm_roots_test.rs`, `task_worker_root_marks_test.rs`,
`task_worker_sandbox_test.rs`): two roots, one fails → the other's mark is kept, the
failing one is not rebuilt by a relaunch nor by the next lane with the same lock, and
is retried when its lock or the environment changes
(`one_roots_success_survives_another_roots_failure_and_the_failure_is_not_retried`,
`a_failure_is_tried_again_when_the_compiler_environment_changes`); a timeout is not
cached (`a_timed_out_root_is_not_remembered_as_a_failure`); the roots setting selects
and reports an unknown root
(`the_rust_roots_setting_selects_the_roots_to_warm_and_reports_an_unknown_one`); a
declared command is refused by an unconfined runner, runs as `sandbox-exec … sh -c`
under a confined one, is refused on a host with no sandbox, and a command writing
outside the lane is denied by the OS and reported
(`a_declared_command_is_refused_by_a_runner_that_does_not_confine_it`,
`a_declared_first_build_command_only_ever_runs_inside_the_os_sandbox`,
`a_declared_first_build_command_on_a_host_without_a_sandbox_is_refused_and_reported`,
`a_declared_first_build_command_writing_outside_the_lane_is_denied_by_the_os_and_reported`
— the last one runs only where the OS sandbox can be applied from the test process);
a failed seed build is not retried for the same lock and environment
(`a_failed_seed_build_is_not_retried_for_the_same_lock_and_environment`):
a project that is not Kronn gets its seed aligned once, a second lane reuses it
without a build, a changed lock aligns it again
(`a_project_that_is_not_kronn_gets_its_seed_aligned_once_and_the_next_lane_reuses_it`);
a held Cargo lock falls back and is reported
(`a_seed_the_owner_is_building_is_left_alone_and_the_fallback_is_reported`); every
Rust root is warmed, seeded and aligned wherever it is
(`every_rust_root_of_the_repository_is_warmed_seeded_and_aligned_wherever_it_is`);
a project with no Cargo workspace is skipped with the reason and a declared command
warms it; the settings resolve default / global / project
(`nothing_configured_gives_the_detected_defaults`,
`the_global_entry_overrides_every_detected_default`,
`a_project_field_wins_over_the_global_one_and_the_rest_is_inherited`); the lane
side keeps the target-scoped names on macOS for a `cc` project only
(`the_lane_keeps_clang_temp_files_in_the_object_dir_on_macos_for_a_cc_project_only`).

**What a fresh lane from a fresh seed costs now** (13/11, load average 14, 3
jobs, one lane at a time, outside the OS sandbox; measured with the first attempt's
seed, which has the same fingerprints as an aligned one):

| Step | Measured |
|---|---|
| seed refreshed with the flag (`cargo build -v` of the clone, stopped before the `kronn` crate): `aws-lc-sys`, `libsqlite3-sys`, their 12 dependents above, and 10 units unrelated to the flag (`icu_normalizer`, `idna_adapter`, `idna`, `url`, `zopfli`, `zip`, `regex` rebuilt with no `Dirty` reason, i.e. no usable fingerprint in the main target, and `tower-http`, `calamine`, `serde_json_path` above them) — this is the cost of Kronn's alignment build, paid once per lock | 3 min 41 s, 24 units |
| lane cloned from that seed, `cargo test --lib --no-run`: no `EnvVarChanged`; 24 test-profile units absent from a `cargo build` seed (dev-dependencies such as `wiremock`/`serial_test` unify more features into `futures-util`, `hyper-util`, `reqwest`, `axum`, `image`, `lopdf`…) | 1 min 56 s |
| `kronn` lib **with `test-support`** (the package is its own dev-dependency, `backend/Cargo.toml`: every test build compiles the lib twice) | 8 min 25 s (rustc front end 291 s, codegen 214 s) |
| `kronn` lib **test** binary | 24 min 27 s (1 467 s) |
| **whole `cargo test --lib --timings`** | **32 min 56 s** |

The `cc` crates are no longer in the list; what is left is the worktree's own
crate, which no seed can cover (a path crate is fingerprinted by its path). Cargo's
timings report has no codegen/link split for a test unit, so the share of the final
link in the 24 min was **not** separated (the linker prints `ld: __eh_frame
section too large (max 16MB)`; the dev profile keeps no incremental objects here to
date the link by). Two warm-ups at once were **not** run here.

**Consequence, said plainly: the former 30-minute bound was too tight for this
crate on a loaded host, so the default is now 60 minutes.** With the seed fixed
the warm-up no longer rebuilds the dependency graph, but the two compiles of
`kronn` alone took 32 min 56 s at load 14 with 3 jobs (KT-1736 measured 22 min
19 s for a worker's own `cargo test --lib` build). A 30-min bound would end
`timed_out` just before the last `rustc` finishes and throw that work away (a
killed `rustc` leaves no artifact), so the worker would pay it again.
`DEFAULT_FIRST_BUILD_TIMEOUT` (`backend/src/core/task_worker_lane_warm.rs`) is
therefore 3600 s: the measured 32 min 56 s plus a margin of about 27 min for a
slower or busier host; the per-project and global `first_build_timeout_min` override
it, and `KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS` replaces it only when neither is set. Since
KT-2260 it bounds the first build alone: the gate (queue) wait and a seed build have
bounds of their own (see below). Not done here, its own ticket: lower the gate's
concurrency under load.

**The lib is compiled once (KT-1744).** The package is no longer its own
dev-dependency and the `test-support` feature is gone: the `it` integration binary
arms the real-agent guard with one call
(`kronn::core::cmd::arm_real_agent_guard_for_tests`, made before `main` by
`backend/tests/it.rs`), so nothing in a `cargo test --lib` build asks for a second
compile of the library. The guard still cannot be armed from a shipped binary,
more strictly than before: no environment variable and no cargo feature arms it in
any build (the old `KRONN_TEST_NO_REAL_AGENTS` is read nowhere), nothing under
`backend/src` calls the function
(`nothing_that_ships_arms_the_real_agent_guard`), and the manifest cannot grow the
self dependency back (`the_package_is_not_its_own_dev_dependency`). `cargo test
--lib --timings` after the change lists **one** `kronn` unit, `lib (test)`, 754 s on
a loaded host (452 units in all, dependencies already cached); the figures above
(a `lib` unit with `test-support` of 8 min 25 s, then the test binary, 32 min 56 s
in all) were the same command before it. A before/after at identical load was not
run: the `before` is the 13/11 measurement, not a second one. The live check, done
by the principal after the restart, is: launch two tasks at once on a
project, read each `lane_warm_start` (`seed.aligned`, `crates`,
`first_build.outcome`, `duration_ms`, build_jobs, host load) and look for
`.kronn-warm.json` in the lane target.

[src: file: backend/src/core/task_worker_lane_warm.rs:64-68#DEFAULT_FIRST_BUILD_TIMEOUT]
[src: file: backend/src/core/task_worker_lane_warm.rs:1701-1713#warm_lane_cancellable]
[src: file: backend/src/core/task_worker_lane_warm.rs:1499-1501#warm_units]
[src: file: backend/src/core/task_worker_lane_warm.rs:3447-3450#first_build_pending]
[src: file: backend/src/core/task_worker_root_marks.rs:68-68#root_key]
[src: file: backend/src/core/task_worker_root_marks.rs:131-131#cached_failure]
[src: file: backend/src/core/task_worker_seed_align.rs:288-291#align_seed]
[src: file: backend/src/core/task_worker_seed_align.rs:226-228#recent_failure]
[src: file: backend/src/core/task_worker_lane_settings.rs:91-94#resolve]
[src: file: backend/src/core/project_toolchains.rs:157#select_roots]
[src: file: backend/src/core/project_toolchains.rs:116#rust_roots]
[src: file: backend/src/core/task_worker_env.rs:73-85#CLANG_KEEP_TEMPS_IN_OBJ_DIR]
[src: file: backend/src/core/task_worker_env.rs:152-172#compiler_temp_env_for]

## Long builds in a task worker (KT-1718)

A cold test-profile build of the backend (`cargo test --lib <filter>` compiles
the whole dependency graph and a 1.7 GB `libkronn.rlib`) took 41 min 43 s cold
on a loaded lane, against a 10-minute shell cap (table below). On 2026-11-12 a worker's filtered run hit the shell
tool's cap three times (each timeout killed `rustc`), started the build in the
background, handed the turn back, and the headless Claude process exited and
took the build with it: dispatch `worker_reported_failure`, execution
`Interrupted` (KT-1595, then KT-1692 and KT-1693). Three limits were stacked,
and the worker is told about all three:

| Limit | Value | Who owns it |
|---|---|---|
| Per shell command | Claude Code's own cap is 10 minutes (`BASH_MAX_TIMEOUT_MS`); Kronn now sets **20 min**, below the 30-minute generation limit (60 before KT-2335) | Settings › Work › Workers, `workers.bash_max_timeout_min` (1 to 240) |
| Per shell command when it names no limit | Claude Code's own default is 2 minutes; Kronn now sets **15 min** | Settings › Work › Workers, `workers.bash_default_timeout_min` (1 to the maximum) |
| Generation (the whole turn) | `server.agent_global_timeout_min`, 30 min by default, clamped to 1 to 240 | Settings › Agents and models › Agents |

**Kronn sets the shell limits itself.** Every Claude task worker is launched
with `BASH_DEFAULT_TIMEOUT_MS` and `BASH_MAX_TIMEOUT_MS` taken from the two
settings, so a worker no longer depends on the shell Kronn was started from (the
variables used to be passed through only when present in Kronn's own
environment, which a normal install never has). The settings win over an
inherited value; they are published to the process by `config::save` and at boot,
so a saved change reaches the next spawn without a restart. A hand-edited value
is clamped at spawn and the default never exceeds the maximum. A command allowed
as long as the generation would be cut with it, so Settings > Workers shows the
per-command limits next to the generation limit and warns when the maximum
reaches it.

**The worker brief says how to run a long build.** Run it in the foreground and
pass the Bash tool an explicit `timeout` up to the cap; never cut it short and
never restart it in a loop; never end the turn while a command runs in the
background, because the process exits with the turn and takes the build with it
(a command that must be backgrounded is waited for in the same turn). The
persisted long validations stay Kronn's, run at integration.

**Lane warm-up.** Before the worker starts, the lane runs
`cargo test --lib --no-run --locked --offline` (the test profile, not only the
dev build; KT-1736: the lib test binary only, no `tests/*.rs` binary) and writes `.kronn-warm.json` only when it succeeds; a lane whose marker
matches the current `Cargo.lock` is not built again. A failed or timed-out
warm-up leaves no marker and the worker starts anyway, so a lane without
`.kronn-warm.json` is cold for the test profile whatever its seeded `debug/`
holds.

**Measured on the KT-1718 lane (2026-11-12, `CARGO_BUILD_JOBS=3`, background
priority, machine busy with other workers).** The lane had been seeded with a
`cargo build` target but carried no `.kronn-warm.json`, so its test profile was
cold. From the worker's first build command to the first targeted test result:

| Step | Wall time |
|---|---|
| Cold `cargo check --lib --tests` (the shell tool moved it to the background at its 600 s cap) | 10 min 08 s |
| Cold `cargo test --lib <filter>`: test-profile build, then the filtered run | 41 min 43 s build, 0.00 s run |
| Same lane, source untouched: `cargo test --lib <filter>` | 1.68 s build, 29.6 s for 50 tests |
| Same lane, after a source edit: `cargo test --no-run --locked --offline` (the warm-up command) | 1 min 07 s |
| Same lane, after merging the integration branch (about 80 files changed, backend and docs): rebuild of the test profile | 19 min 45 s |
| Same lane, immediately after: the citation gate test alone, binary already built | 25.6 s |

Before this change that first result was out of reach: the foreground cap (10
minutes) is a quarter of the cold build, so each attempt was killed, which is the
KT-1595 sequence. With a 60-minute cap the cold build completes inside one
foreground command (the measured run used a background command only because this
worker's own environment predates the setting), and on a warmed lane a filtered
`cargo test --lib` is well inside any cap. These are single observations under
load, not a performance guarantee.

[src: file: backend/src/models/setup.rs:150-164#bash_max_timeout_min]
[src: file: backend/src/models/setup.rs:379-386#effective_bash_timeouts_ms]
[src: file: backend/src/core/task_worker_env.rs:1215-1225#apply_bash_timeouts]
[src: file: backend/src/agents/runner.rs:17504#apply_bash_timeouts]
[src: file: backend/src/core/worktree.rs:6760-6761#set_bash_timeouts]
[src: file: backend/src/core/process_env.rs:321-322#BASH_DEFAULT_TIMEOUT_MS]
[src: file: backend/src/api/orchestration.rs:11553-11563]
[src: file: backend/src/core/task_worker_lane_warm.rs:949]
[src: file: frontend/src/components/settings/WorkersSection.tsx:74#WorkersSection]

## A lane whose validations start no build is not warmed (KT-1980)

On 2026-11-20 a fix touching only `frontend/src`, gated by front-end commands
(tsc, oxlint, lint-i18n, three vitest files), spent 33 minutes in
`Provisioning` (seed clone 969 s, first build 284 s, the seed rebuilt in 656 s)
and grew its lane target to 32 GB, then needed 10 minutes of work. The warm-up
built what no gate of that task would ever run.

**The rule.** The execution's validations are its principal's statement of what
the delivery is checked with; a worker cannot change them, so it can neither
obtain nor avoid the skip. Generic, no project's path or command is named:

1. An execution with **no validation** is warmed as before: the intent is unknown.
2. An execution with at least one validation is **not warmed** (no seed
   alignment, no seed clone, no first build) when none of its validations can
   start a build of a warm unit. A validation can when, once an `rtk` or
   `rtk proxy` wrapper is removed, its binary is `cargo` or `make`, or a binary
   of the project's declared first-build command (`cd …`, `VAR=value` prefixes
   and chained commands are read through); a build binary named further on the
   line (`pnpm exec cargo …`) counts too.
3. **When in doubt, warm.** A binary the rule does not know warms the lane. It
   knows the front-end tooling (`pnpm`, `npm`, `npx`, `yarn`, `bun`, `node`,
   `tsc`, `vitest`, `jest`, `eslint`, `oxlint`, `prettier`, `biome`,
   `playwright`), `git`, `gh` and the probes (`echo`, `true`, `false`, `sleep`),
   by bare name only: a repository path may do anything. Shells and script
   interpreters (`sh`, `python3`) are deliberately unknown.

**What is recorded.** A skipped warm-up is a `lane_warm_start` record whose seed
and first build are `not_applicable` / `skipped` with a reason naming the
warm-skip rule and the validations it read, plus `skipped_by_validations` (those
validations and the build binaries). The lane is still provisioned and
smoke-checked; its layout, sandbox and the build gate are unchanged. The
`Provisioning → Working` checkpoint then dispatches the worker, whose Rust
capability (toolchain record, hence brief) says that its target is cold and why.
After the skip is journalled the validations are read again; if the principal
replaced them in between, the new set is decided again.

**Gates replaced later.** On a lane the rule left cold, replacing the validations
(`task_exec_reassign` with `validations`) with one that can start a build is
**refused**, with the reason (it would compile from nothing and run into its
timeout in silence); gates that start no build still swap. To add a backend gate,
relaunch the task with it so its lane is warmed.

**Limit.** A known front-end binary running a package script that itself calls
Cargo (`pnpm tauri build`) is not detected: the rule reads binaries, not scripts.

[src: file: backend/src/core/task_worker_warm_skip.rs:102#decide]
[src: file: backend/src/core/task_worker_warm_skip.rs:149#warm_reason]
[src: file: backend/src/core/task_worker_warm_skip.rs:33#NON_BUILDING_BINARIES]
[src: file: backend/src/core/task_worker_warm_skip.rs:81#cold_target_note]
[src: file: backend/src/core/task_worker_lane_warm.rs:3486-3494#warm_worktree]
[src: file: backend/src/core/task_worker_lane_warm.rs:661-663#skipped_by_validations]
[src: file: backend/src/api/orchestration.rs:16762-16767#warm_lane_for_validations]
[src: file: backend/src/api/orchestration.rs:17677-17680#record_toolchain_smoke_check_on]
[src: file: backend/src/db/orchestration.rs:9943#refusal_for]

## One warm seed per integration branch (KT-1727, slice 1)

**What was measured.** On 24/11 lane creation to worker-ready took 50 to 63
minutes, on 27/11 19 to 25 minutes, all of it compilation. Read in the code:
the seed (the main checkout's `target/debug`) was aligned with `cargo build`
while the lane's first build is `cargo test --lib --no-run` (another profile,
the lib test binary, the dev-dependencies' features); every Rust root was
aligned and warmed, `desktop/src-tauri` included, though no validation built
it; the seed was the owner's live target, at another commit and another path.

**What a lane does now.**

1. **The validations say what to build** (`core/task_worker_warm_plan.rs`).
   `cargo test --manifest-path backend/Cargo.toml --lib X` warms
   `cargo test --manifest-path backend/Cargo.toml --lib --no-run --locked
   --offline`, run from the repository root as the validation is; target and
   feature flags are kept, the test filter, `--` and output flags dropped. A
   root no validation builds is neither aligned nor warmed. `cargo fmt` builds
   nothing. A cargo command that builds in a form the plan does not reproduce
   (`clippy`, `check`, `nextest`, an unknown flag) keeps the default warm-up of
   its root (`cargo test [--lib] --no-run` in the crate) besides its planned
   builds. A validation that may build in a way this does not read (`make`, a
   script, any shell syntax: `&&`, `;`, a pipe, a redirection, quotes, `$`)
   leaves the plan unknown and the warm-up as before (every detected root).
   A `+toolchain` is kept in the planned command. The project's own Rust roots
   setting or declared first-build command still win.
2. **Kronn's seed of the integration branch** (`core/integration_seed.rs`).
   Per (repository, integration branch), under
   `<repo>/target/kronn-seed/<branch>-<hash>/`: a `checkout/` of the branch tip
   written by `git read-tree -u --reset` through a private index (only changed
   files are rewritten, so the seed rebuilds only what changed), a `target/`
   built there with exactly the planned commands and the lane's compiler
   environment, and `seed.json` (commit, key of commands and environment). The
   commands and environment are derived from the checkout at the tip, the same
   way a lane at that tip derives them from its worktree, and the tip is read
   under the seed's lock. It is refreshed in the background once Kronn
   integrated a candidate into the branch, and by a lane's warm-up when the lane
   is at the tip and the seed is not, in both cases through a slot of the host
   build gate. A lane never waits out another refresh. The post-integration
   refresh waits for the seed (a refresh or a clone holding it) without a build
   slot, then takes one; a newer integration of the same branch cancels it, so
   only the newest tip builds. A lane waits at most 120 s
   (`task_worker_seed_align::DEFAULT_LOCK_WAIT`) for the seed's shared lock to
   clone it, never past a cancel. The first build of a seed starts from a clone
   of the main checkout's target minus the units that name the main checkout,
   made in the fresh build directory before any build ran there; a target
   holding a symlink is not taken. A planned build that writes outside
   `target/debug` (`--release`, a profile other than `dev`/`test`, `--target`,
   `--target-dir`) is not seeded: a seed holds `debug/` alone.

   **Integrated code is not trusted** (workers wrote it). Every build in the
   seed runs under the lane sandbox profile (`core/task_worker_sandbox.rs`).
   Writable is one directory created for that refresh,
   `build-<pid>-<time>-<n>/` (the target and the temp dir inside it), never a
   path an earlier refresh's builds could write. The seed's kept `target/` is
   moved in before the first build and out once the builds end. Not writable:
   its `checkout/` (written by git alone), the kept target, state, index or
   lock. No outbound connection; the environment is the lane first build's (the
   sealed tool route). The build leads a session of its own; when it exits,
   before it is reaped, Kronn kills its process group, then every process left
   in its session (one that moved to a group of its own, `setpgid`, included).
   Only a process that made a session of its own (`setsid`) escapes. Seatbelt
   checks paths, so the build directory is then renamed out of the profile's
   path: such a process can no longer open, create or remove anything in it,
   and every check runs on a frozen tree. A file it opened before the rename
   stays writable through that descriptor (a directory held open too, for
   `openat`/`symlinkat`). So, right after the rename and before any check, the
   target is cloned copy-on-write (`clonefile`) into a fresh private directory,
   and the original, with everything such a descriptor still reaches, is
   removed. The checks run on that clone, which becomes the kept target. Kronn removes a tree a sandbox could write only after renaming
   it aside, by its name in the seed root. A build directory left behind (or a
   link planted at its path) is swept that way at the next refresh. The checkout
   is read-only to the builds: a build script that writes into its sources
   fails the seed, and the failure says so. A host with no usable
   sandbox builds no seed, and its lanes seed from the main checkout as
   before. The dependencies are fetched first through KT-1649's lock-only path
   (`task_worker_dep_fetch::seed_fetch`: the `Cargo.lock` is parsed, the fetch
   runs in a scratch project with a cleared environment, never in the checkout
   or with its `.cargo/`). The checkout is written with every filter and
   driver the repository's configuration declares turned off (the tip's
   `.gitattributes` runs nothing). A tip holding a symlink that resolves
   outside its checkout (or does not resolve) is neither read nor built.
   Before a build, what an earlier build left in the checkout goes (untracked
   files, a rewritten tracked file); after it, a build that changed a tracked
   file, left a symlink anywhere in the target, or replaced its build directory
   with a link, leaves no seed. Every refusal (a failed or drifted build, a
   symlink) wipes the seed's target. A
   failed build is recorded with its commit and key and not retried by every
   lane. Seeds of a branch that is gone are removed at the next
   refresh and by the disk purge (`docs/operations/disk-usage.md`).
3. **The lane clones it** when the seed's commit is both the branch tip and
   the lane's HEAD and its key matches; otherwise the main checkout's target is
   the seed, as before (its alignment now runs the lane's first-build commands,
   never `cargo build`; stamp version 2).
4. **What of a clone is valid at another path**
   (`core/task_worker_seed_portable.rs`). Cargo keys a workspace unit by paths
   relative to its package, but keeps the ABSOLUTE path of a file outside the
   package (`include_str!("../../x")`, a `[lib] path` outside the crate) and
   compiles `env!("CARGO_MANIFEST_DIR")` in without tracking it. Such a unit,
   cloned to another path, would keep reading the seed checkout's files: an
   edit in the lane would go unseen (measured on a fixture: Cargo answered
   `Fresh` after the lane edited the included file). After every clone (the
   integration seed or the main checkout) Kronn drops the fingerprint of each
   unit whose Cargo dep-info, fingerprint, rustc dep-info (`deps/*.d`, which
   keeps `env-dep:` values) or build-script output names the checkout the
   seed was built in (paths under the seed's own `debug/` excepted: Cargo
   relocates `OUT_DIR`). Those units rebuild, and everything above them. Then,
   for a lane clean at the seed's commit, each tracked file takes the seed
   checkout's mtime, so the remaining units are `Fresh`; a file the worker
   changes gets a newer mtime and rebuilds. Every file only the lane holds
   (untracked or ignored: its lane seeds, a generated asset) is dated now, so
   a unit that reads one rebuilds rather than trusting the seed, which never
   had it. A file too large to scan, or a build script's own dep-info naming
   the seed checkout, drops its unit too.
5. **Build outputs name the target they live in** (KT-2244,
   `core/integration_seed_relocate.rs`). Cargo relocates a build script's
   `output` lines by itself (from the directory its `root-output` names), not
   what the script generates: utoipa-swagger-ui's `embed.rs` holds
   `include_bytes!("<OUT_DIR>/dist/…")` by absolute path. A seed built in
   `build-<pid>-<time>-<n>/target`, or bootstrapped from the main checkout's
   target, kept naming that directory; once it was pruned or cleaned, the next
   compile of such a unit failed with `couldn't read …` (clippy passed, its
   check units differ), in the seed and in every lane cloned from it.

   `relocate(debug, to, durability)` rewrites any absolute
   `<X>/debug/build/<unit>/…` whose `<unit>` this `debug/` holds and whose
   `<X>` is not `to`: the main checkout's target, a seed's, a build directory
   gone or linked back by hand, with no list of origins. In a dep-info it also
   rewrites `<X>/debug/<entry>` for an entry this `debug/` holds. It reads only
   what Cargo or rustc reads again: the dep-info (`*.d` of `debug/`, `deps/`,
   `examples/` and of the build script units), each build script's `output`
   (`root-output` is left to Cargo), and the `OUT_DIR` files a dep-info names
   (`embed.rs`, included assets). The rest of an `OUT_DIR` is never opened: a
   C build's `.s`, `.i` and `.o` (291 MB of `-save-temps` listings on the
   delivery seed) keep their blocks. A selected file holding a NUL (an
   included image) is not text and is left. A file up to 32 MiB is read whole
   and rewritten; a larger one is scanned in 1 MiB chunks and, when it names
   another target, its unit's fingerprint is removed so its build script runs
   again. So is a unit whose file cannot be rewritten, or that names a unit
   directory of another target that this `debug/` lacks: whether that
   directory exists is never looked up on the host (a path read from a lane
   is its worker's, and an `lstat` of it would tell the worker what the host
   holds behind its sandbox, or hang on a network mount). A unit whose
   fingerprint is already gone is left. Each rewritten file is staged in
   `debug/.kronn-relocating/` (made by each pass, never adopted: one already
   there fails the pass; a crash's leftover is removed by the next pass within
   its bounds) and renamed over the original, only while that name is still
   the file read, with its permissions (never a setuid, setgid or sticky bit)
   and times kept, so no unit turns stale. Only an in-place repair is synced,
   never a copy a crash throws away. Cargo's fingerprints and incremental data
   are never rewritten.

   **Rooted.** Every operation goes through directory fds
   (`core::rooted_fd::Dir`), from the `debug/` down, never by path: each
   directory is opened `O_NOFOLLOW | O_DIRECTORY` and entered only when it is
   on the `debug/`'s own file system (no mount point is crossed), a file is
   opened `O_NOFOLLOW`, a rewritten file is created in the staging directory
   and moved in by `renameat`, and a fingerprint (`.fingerprint/<unit>`, or
   `build/<pkg>/<hash>/fingerprint`) is removed by an `unlinkat` walk that
   follows no link and crosses no mount point. A link is never read, written
   or removed through: the walk leaves it as it is (a `split-debuginfo=packed`
   lane holds `.dSYM` links), and a fingerprint reached through one is not
   removed nor counted. A process that swaps `debug/`, `deps/` or an `out/`
   for a link while it runs changes nothing outside the `debug/`. Only regular
   files are read: a link, a FIFO or a socket at a file's name is skipped.

   **Bounded** (`integration_seed_relocate::Limits`: 300 s, 500,000 entries,
   4 GiB read, 1 GiB written, 64 MiB of named `OUT_DIR` paths), spent through
   one `Budget` that every pass of a check shares (a lane's survey, its retry,
   its relocation and a removal: one deadline, one set of counts). Every
   entry listed, opened or removed and every directory entered on the way to
   a named file is charged, and the clock is read at each step, as is what
   stops the check from outside (a cancel, a give-up). A pass past a bound
   stops and fails (`over_budget`), keeping what it did and reporting it. A
   path a dep-info names deeper than 64 levels (`rooted_fd::MAX_DEPTH`) fails
   it, and so does a file whose length changed between its `fstat` and its
   read (a writer that ignores Cargo's locks): what was read is never written
   back. A tree (a staging leftover, a fingerprint, a lane's `debug/`) is
   removed in batches of at most 1,024 names, each batch charged before any
   of it goes (`rooted_fd::Dir::remove_child_bounded`): past the bound the rest
   stays, for the next pass. A file of more than 65,536 `/debug/`, or whose
   paths take more than 64 bytes looked at per byte to find, or that would
   grow past 32 MiB once rewritten, is never rewritten: its unit's
   fingerprint is removed. A dep-info outside a unit fails the pass instead
   when it cannot be vouched for: too dense, too large once rewritten, or
   larger than 32 MiB and naming another target. A large file is scanned in
   chunks only up to 512 MiB and stops at its first foreign path. The
   samples are capped at 12. A file with several names (a hard link) is read
   once: each of its other names counts as that one did, in a survey as in a
   relocation, which rewrites each name.

   A dep-info escapes a
   space (`\ `); elsewhere a path may hold one. The destination is recognised
   as it is written, by suffix, before any parsing, so a project path holding
   `(`, `[`, `,`, `=` or a quote (`/Users/u/Code/app (2)`) is never taken for
   another target. Another target's path starts after a line break, a tab or
   a NUL, or after a quote, `=` or `:` right before its first `/` (a `=`
   ending a word that is itself an absolute path does not cut: `/u/a=/b` is
   one path; a `:` always does, so a path list keeps its first element:
   `PATH=/usr/lib:<target>/…`);
   outside a dep-info it may also start after a space, `,`, `;`, `(`, `[`,
   `{`, `<`, `|` or `>` (the last such `/` wins), so the text before it stays
   (`SDK=/opt/sdk,<target>/…`, a Markdown link `[s](<OUT_DIR>/s.json)`), and
   never after `)`. Only Unix Cargo paths are matched. Windows leaves seed
   outputs untouched and reports a lane check as `NotChecked`. A file that
   can never be rewritten (`EACCES`, `ELOOP`) drops its unit; a full disk or
   an IO error (`ENOSPC`, `EIO`) fails the pass instead, so no unit is dropped
   for good on its account. In Cargo's v1 layout a unit is one directory
   (`build/<pkg>-<hash>`): an `OUT_DIR` file of it drops `.fingerprint/<pkg>-<hash>`,
   never a `fingerprint/` the build script made in its `out/`.
   [src: file: backend/src/core/integration_seed_relocate.rs:846-862#open_debug]
   [src: file: backend/src/core/task_worker_lane_warm.rs:3180-3187#open_lane_debug]

   It runs at every move: the checked copy before it becomes the kept target,
   the kept target once moved into the next build directory, the bootstrap
   from the main checkout's target, and a lane's clone (of the integration seed
   or of the main checkout's target) in its private staging. An IO error while
   the checked copy is relocated fails the refresh without recording a failure,
   so the next refresh builds again. `seed.json` records `relocation`
   (version 1). A seed kept before that is relocated once in place, under the
   exclusive lock, by its next refresh at the same tip or by
   `integration_seed::repair_all`. That pass runs at the start of every
   `refresh_newest`, before the refresh, over the project's live seeds: it
   sweeps their `build-*` entries (a `build-…/target -> ../target` link made by
   hand included) and a staging leftover, and drops a seed it cannot relocate
   until its next refresh.

   A lane target that already has a `debug/` (cloned before the fix, or from a
   seed whose build directory a refresh pruned since, the link made by hand
   removed with it) is checked by `task_worker_lane_warm::relocate_present`
   at its warm-up, before the worker starts. Only there: a lane seeded since
   the fix is relocated in its private staging, so it names only its own
   target and nothing a later refresh removes; a round of a task worker runs
   no check. The one case this leaves is a lane cloned before the fix that is
   in a review round when the first refresh after the deployment removes the
   hand-made link its outputs name: every build of such a unit in that lane
   fails until the lane's next warm-up repairs it, or until its worker runs
   `cargo clean -p <package>` for that unit.

   It is rooted too. A lane outside the managed layout (no main checkout: its
   target is `<worktree>/.kronn/target`, inside the worker's write root) is
   never checked. Otherwise the lane target is opened from its parent without
   following a link (`WorkerLane::open_in_write_root`), its `debug/` relative
   to that fd with `O_NOFOLLOW` and on the same file system (a link, a file
   or a mount point there: not checked), and every Cargo lock relative to the
   `debug/`'s fd (`seed_prune::CargoLocks::try_exclusive_in`: `.cargo-lock`,
   `.cargo-build-lock` and `.cargo-artifact-lock`, each created when missing;
   a check build such as clippy may hold only `.cargo-build-lock`), all
   exclusively and without waiting: while a build holds one, the lane is not
   checked. A lock file with another name (a hard link to a seed's or the
   owner's lock, which Kronn would then hold) is refused: the lane is not
   checked. The seed prune and the seed-align wait take the same set. A cancel
   or a give-up before the check means no survey; one during it stops the
   walk at its next step. It surveys the `debug/` read only, and once more
   only after an error that may pass (`EINTR`, `EAGAIN`, a file a build
   removed meanwhile; never `EACCES` nor `ELOOP`); outputs that cannot be read
   are kept, never removed. When they name another target, the `debug/` is
   relocated **in place**, under those locks, each file replaced by one rename
   and synced: no copy, no swap, so a Cargo that waited on a lock wakes on the
   very `debug/` it locked, relocated. A relocation a crash stopped leaves
   files that each are whole, and the next warm-up finishes it. A relocation
   stopped on a full disk (`ENOSPC`, `EDQUOT`), past a bound, or by a cancel
   or a give-up is `left_as_is`, relocated as far as it got: the files it
   rewrote and the units it dropped stay so and are what the record counts,
   and the next warm-up checks the rest. Only a `debug/` proven to name
   another target is removed, when its relocation fails otherwise, never once
   the warm-up is cancelled or given up on (KT-2226: the worker may be
   building in it), and only while the lane's `debug` is still the directory
   surveyed: it is moved aside whole by one `renameat` in the lane target
   (`debug.kronn-dropped-<pid>-<n>`, same file system; Cargo's lock files
   leave with it, so a build that starts makes a new `debug/`, never one half
   deleted), then removed within the check's budget by an `unlinkat` walk that
   follows no link and crosses no mount point. What a bound or an error
   leaves of it, the next warm-up removes, within its own bounds. When it
   cannot be moved aside, its warm marker is removed, so a first build runs;
   when that fails too, the lane is left as it is and the note says both
   errors. A lane whose `debug/` was removed is seeded again in the same
   warm-up, like a lane without one. A seed's private staging
   (`<lane>~<pid>-<n>`) is swept when its process is dead, its pid unreadable
   or 0, or it is older than 24 hours (a pid is reused); a warm-up given up on
   stages nothing more, and says so rather than « no main checkout ».

The record `lane_warm_start` carries `warm_plan`, `integration_seed` (used or
not, why, the refresh it ran), `seed_portability` (units dropped, sources
aligned) and `relocation`: the files rewritten to name the lane's target, the
first 12 earlier targets they named, the units that build again (count and the
first 12, lossily as text), its time and, when the lane was not checked, left
as it was or removed, why (`reason`, a code, and `note`, in English with the
error), with `relocation_status`: `relocated`, `nothing_to_do`, `not_checked`
(a build held the lane, it could not be read, it is outside the managed
layout, the warm-up was given up on), `left_as_is` (checked and found naming
another target, but cancelled, given up on, a full disk or a bound: as it was,
or relocated as far as a pass stopped part-way got, which its counts say),
`removed` (its `debug/` went) or `invalidated` (its `debug/` stayed, its warm
marker went). The warm-up's steps show it as `output_relocation`, right after
`seed_clone`, whose time no longer includes it. The card words each status
and reason in the four locales, the separator and brackets in the locale's
own string (full-width in zh, no ASCII space before them), with the backend's
`note` only as the tooltip: the files relocated and the units to rebuild, «
nothing to relocate » (the row and its time stay), or what happened and why;
a lane not checked, left, removed or invalidated is never shown as relocated.
A record written before the status was kept is read from its counts and note.

**Safety.** The seed lives under neither of a worker's write roots (its
worktree and its own lane target), so no worker writes it; it is built from the
branch tip only, under the lane sandbox, and never from a lane target. A lane clones it under the seed's shared lock and only while its
state still names the commit (a refresh removes the state first). Every seed of
a lane (the integration seed or the main checkout's target) is cloned into a
private staging directory, `<main checkout>/target/.kronn-seeding/`, under no
sandbox's write root. That copy is checked there: it must hold no symlink (one
found drops the integration seed until its next refresh), the units naming
another checkout are dropped, and the lane's untracked files are listed. Then
it becomes the lane's `debug/` by one `renameat` relative to the lane target,
opened `O_NOFOLLOW|O_DIRECTORY`. A lane target that a process left by an earlier
attempt swapped for a link is never written through. `clone_tree` refuses a
source that is a link, and the foreign-unit clean-up, which runs outside the
sandbox, refuses a `debug/`, `.fingerprint/`, `deps/` or `build/` that is a
link and removes only unit directories of the clone itself. A clone that cannot
be checked for foreign units is removed, never kept. A seed removed while a locker waited is not taken by that locker
(the lock taken must still be the seed's file). Tested in
`integration_seed_test.rs` (with real Cargo, KT-2244: a build script naming
its `OUT_DIR`, the seed pruned and moved away, the lane compiles again; a seed
bootstrapped from the owner's target, that target's `debug/` removed, a lane
compiles the dependency again without rerunning its build script),
`integration_seed_relocate_test.rs`, `task_worker_seed_portable_test.rs` (a real Cargo
workspace: a changed library source, a changed `build.rs` and a changed
`rerun-if-changed` input rebuild in the clone) and
`task_worker_lane_warm_test.rs`.

**Residual risk.** A build process that makes a session of its own (`setsid`)
is not killed on macOS. It keeps the write access its profile gave, to the path
of a build directory that is no longer there: recreating that path (a directory
or a link) reaches nothing Kronn reads, and the next refresh renames it aside
unread. A file it held open keeps taking its writes until the target is cloned,
right after the build directory is renamed. A write that lands before the clone
is kept as the build's output: it is not limited to what the commit's own build
would write, since the checks read no file contents (a link it planted is still
refused by the symlink check, which runs on the clone). Every write after the
clone goes to the removed original. On
Linux, bubblewrap's `--die-with-parent` and its PID namespace end every process
of the build with it; a file system that cannot clone (`cp --reflink`) keeps the
frozen tree itself.

**Limit, measured on Kronn.** Kronn's own workspace units are never
portable: `kronn-l1..l3` have their `[lib] path` in `../../src/`, outside
their package, and `src/lib.rs` compiles `env!("CARGO_MANIFEST_DIR")` in
(`BACKEND_DIR`). In a lane at another path they are dropped and rebuilt; only
the dependency graph is reused, in the exact form the lane needs. Making them
fresh needs the lane to build at the seed's own path (a stable lane path per
slot, with a per-slot seed): a later slice. The 24/11 trap of a target cloned
from another checkout keeping its binary (a test absent from the run) is what
the drop closes, for the main-checkout seed too.

## A lane's wait and a seed build have bounds of their own (KT-2260)

**What happened.** On 2026-12-05 a seed refresh of an integration branch took
about 51 min (`build_ms: 3062077`) on a lightly loaded host. Later that day two
seed builds held both build slots (`DEFAULT_MAX_CONCURRENT_BUILDS = 2`) under
load and were stopped at 3599 s, the first-build bound they were given. Four
lanes queued behind them were never built and stayed `Provisioning`
(`lane_first_build`), holding worker slots, until the principal cancelled them.
A seed build and a lane's queue for a build slot were both bounded by
`first_build_timeout`, the bound of one lane's first build.

**A seed build's bound (owner's decision, 2026-12-07).** Each seed keeps its own
measure in `measure.json`, beside `seed.json` in its root, so the measure lives
and goes with the seed (no migration). A refresh may build for half again the
longest build the seed measured, at most 3 h (`MAX_BUILD_BOUND`); 90 min before
any measure (`DEFAULT_BUILD_BOUND`). The longest, not the last: an integration
that changes no compiled file rebuilds in seconds, and 1.5× that would cut the
next real rebuild. A build that ends built is measured. One cut at its bound
took at least that long and is measured too, so the next refresh gets half again
more, up to the cap. Both refreshes use this bound: the one after an integration
and the one a lane at the tip runs in its own slot. A lane's first-build setting
no longer bounds a seed.
[src: file: backend/src/core/integration_seed.rs:926-928#build_bound]
[src: file: backend/src/core/integration_seed.rs:931-936#bound_for]
[src: file: backend/src/core/integration_seed.rs:940-952#record_measure]
[src: file: backend/src/core/integration_seed.rs:622#record_measure@use]

**A lane's wait for a build slot.** A lane may queue for a slot for its seed's
bound, plus one first-build bound, plus `WARM_STALL_GRACE` (10 min): at worst the
slot is held by a seed build, then by another lane's first build, and its holder
also works outside both bounds (the seed's checkout and freeze, a target clone).
No new setting: the bound follows the seed's measure and `first_build_timeout_min`
(a lane with no integration seed counts 90 min for the seed part). The refresh
after an integration waits for the seed and a slot within the same bound. When
the wait runs out the lane fails with that reason, in minutes (`the wait for the
integration seed or a build slot was exceeded after 100 min (its bound: 100
min): the lane was not built`): no clone, no build, and its worker is not
started cold. Its record's `first_build` outcome is `wait_exceeded`. The launch
parks the execution `Blocked` with its own code, `lane_wait_exceeded` (not the
`task_not_ready` of a refused checkpoint), and a reason that ends with the way
out: `task_exec_resume`, once a build slot is free. Its status's `next_action`
names that call, and the resume runs the provisioning again in the kept
worktree, warm-up first: no original idempotency key is needed. Not
`task_exec_reassign`: it hands the work to a worker at once, with no warm-up and
no brief, which would be the cold start this rule forbids. The lane's
first-build bound starts once it holds its slot (or once the seed refresh it ran
in that slot ends), so the queue never spends it. The warm-up beacon (KT-2226,
see `docs/gotchas/lane-warm-up-stall.md`) allows the `gate_wait` step and a
lane's own seed refresh their own bound plus the grace: its supervisor no longer
gives such a wait up at the first-build bound and dispatches it cold.
[src: file: backend/src/core/task_worker_lane_warm.rs:1425-1429#slot_wait]
[src: file: backend/src/core/task_worker_lane_warm.rs:1405-1414#exceeded]
[src: file: backend/src/api/orchestration.rs:15909-15922#park_lane_wait_exceeded]
[src: file: backend/src/api/orchestration.rs:21981#LaneWaitExceeded]
[src: file: backend/src/api/orchestration.rs:25974#LaneWaitExceeded]
[src: file: backend/src/core/task_worker_lane_warm.rs:2566-2686#choose_integration_seed]
[src: file: backend/src/core/task_worker_lane_warm.rs:3634-3738#refresh_newest]
[src: file: backend/src/core/warm_beacon.rs:355-375#mark_beyond]
[src: file: backend/src/api/orchestration.rs:5401#WaitExceeded]

**A seed that fails or times out.** Its slot frees and the lanes queued behind
it take a slot in turn. A lane at the tip finds the failure recorded for that
commit and key (`the seed build already failed at …`, with the seed's reason, in
its `integration_seed` record) and seeds from the main checkout's target, as
before; any other lane goes straight to that fallback. Each builds on its own,
and none stays `Provisioning` with nothing running.

Tests: `kt2260_a_lane_queued_past_its_first_build_bound_still_builds_with_the_whole_bound`,
`kt2260_a_seed_refresh_after_an_integration_is_bounded_by_the_seed_not_by_a_first_build`,
`kt2260_a_seed_refresh_is_sized_from_the_seed_s_measured_build` and
`kt2260_lanes_queued_behind_a_seed_refresh_that_fails_build_on_their_own`
(`task_worker_lane_warm_seed_wait_test.rs`);
`kt2260_the_warm_up_beacon_allows_the_wait_and_the_lane_s_seed_refresh_their_own_bounds`
(`task_worker_lane_warm_seed_wait_test.rs`);
`a_worker_stuck_behind_a_full_gate_fails_at_the_wait_s_own_bound_unbuilt`
(`task_worker_lane_warm_test.rs`);
`kt2260_a_lane_whose_wait_runs_out_is_parked_unstarted_and_a_resume_warms_it_again`
(`orchestration_tests_up.rs`);
`kt2260_a_seed_build_is_bounded_by_its_longest_build_and_a_half_capped_at_three_hours`
(`integration_seed_test.rs`); `a_step_with_a_longer_bound_of_its_own_stalls_only_past_it`
(`warm_beacon_test.rs`).

## Where a worker's build time goes (KT-1727, measurement)

Before a warm-up policy is chosen, Kronn measures where each task-worker
execution spends its build time, so one lot can be compared with the next.
Nothing that runs changes: the figures come from what Kronn already times
and from the lines cargo and the test runners already print.

| Measure | Read from | Recorded |
|---|---|---|
| Wait for the host build gate | `queued_ms` of every `lane_warm_start` record: the lane's wait for a slot of `host_build_gate` (its first build, or the seed refresh it runs in that slot), summed over the execution's warm-ups (a resume warms again), saturating | the `lane_warm_start` events |
| Compile against test time, per validation | cargo's `Finished … in <time>` lines (compile), libtest's `test result: … finished in <time>` lines and nextest's `Summary [<time>]` (tests), each summed over the command, saturating. Read only from whole output of a run that ended on its own: a cut stream or a timed-out or cancelled run has no measure, never a partial sum | one `validation_build` event per validation run, keyed by `validation_run_id` |
| Packages cargo compiled or checked | cargo's `Compiling` and `Checking` lines, split between packages from a local path (the workspace) and packages from a registry or git (dependencies). Cargo prints nothing for a fresh package | the same event: `local_crates_compiled`, `dependencies_compiled` |
| Launch to the first Kronn validation result | the execution's creation to the recording of its first validation run whose output carried a test result | read from the runs and the events |

Validations take no slot of the build gate: they have no gate wait.

The dependency count is an observation, shown as such (`N dependencies
compiled or checked`), never as a verdict on the target. The hypothesis it
supports: a target warm for the command and its `Cargo.lock` has no
dependency to compile, so a count above zero suggests a cold or stale
target, or a clone Cargo did not reuse. A `cargo check` or `clippy` against a test-profile target, or a
dependency the worker added, gives a count above zero too.

**Where it shows.** `TaskExecutionDetail.build_timing` (`task_exec_status`
with `view: full`, the execution API): `gate_wait_ms`, `first_test_result_ms`,
`latest_validations` (the latest candidate's measured validations, summed)
and `validations` (each measured run with its command). The compact status
adds one line, `build_timing`, for example `gate wait 3.5 s; first Kronn
validation result 62 min 5 s after launch; validations: build 1 min 10 s,
tests 29.6 s, 290 dependencies compiled or checked (3 local crates)`; it is
dropped right after the session names when the view is over its budget. The
execution card shows the same line in the interface language. A Quick Exec
result carries the same `build` measure when cargo printed its phases.

**Limits.**
- Kronn reads only the commands it runs itself. The worker's own builds and
  tests in its shell are not observed (a tool's output is never copied), so
  the first Kronn validation result is the first one Kronn's validations
  give, at integration, once the worker has delivered.
- A workspace crate recompiled cannot be told apart from the worker's own
  edit from cargo's output alone, and Kronn's own workspace units are always
  dropped from a cloned seed (see "One warm seed per integration branch").
  Only the dependency count hints at the target's state.
- A quiet (`-q`) or JSON-only cargo run, and any other tool, print none of
  these lines: such a validation has no measure. Cargo prints one `Compiling`
  line per package, not per unit.
- The measure is journalled best effort: losing it never fails a validation.

[src: file: backend/src/core/quick_exec.rs:1399-1411#run_build_measure]
[src: file: backend/src/core/quick_exec.rs:1416-1466#build_measure]
[src: file: backend/src/models/agent_jobs.rs:81-95#BuildMeasure]
[src: file: backend/src/api/orchestration.rs:11457-11485#record_validation_result]
[src: file: backend/src/db/orchestration.rs:10219-10242#lane_gate_wait_ms]
[src: file: backend/src/api/orchestration.rs:20787-20828#execution_build_timing@use]
[src: file: backend/src/api/orchestration.rs:26030-26065#build_timing_line]
[src: file: backend/src/models/orchestration.rs:1725-1742#TaskExecutionBuildTiming]

Tests: `kt1727_cargo_s_phases_and_compiled_crates_are_read_from_its_output`,
`kt1727_a_run_carries_the_phases_cargo_printed`,
`kt1727_a_cut_or_stopped_run_gives_no_partial_sum` and
`kt1727_odd_durations_saturate` (`quick_exec_test.rs`),
`kt1727_a_validation_keeps_the_phases_cargo_printed` (`api/orchestration.rs`),
`kt1727_validation_phases_and_the_gate_wait_reach_the_execution_status`
(`db/orchestration_tests.rs`) and the KT-1727 cases of
`TaskExecutionCard.test.tsx`.

## Maintenance command

Two routes, delivered by KT-373, let an operator inspect and reclaim the
build artefacts described above without writing a script.

### `GET /api/maintenance/build-artifacts?project_id=…` — the dry-run

Lists every candidate target for the given project. For each target the
response carries:

- the **path** (`<repo>/.kronn/worktrees/<name>/target/`);
- the **state** — `reclaimable`, or the reason it is refused (execution not
  terminal, path not managed, `target` is a symlink, execution missing from the
  database, …);
- the **age** of the target;
- the **estimated reclaimable space**.

**Refused targets are listed, with their reason.** A refusal is not a silent
skip: the operator sees every target and why it was not reclaimed, so a
"nothing to do" answer is auditable rather than a guess.

### `POST /api/maintenance/build-artifacts/reclaim` — the action

Acts **only on the `target_paths` named by the caller**. There is no "clean
everything" verb: the caller must enumerate the exact paths to reclaim, and
each one is re-judged against the durable state at the moment of deletion.

### Lane targets (`<repo>/target/wt-<lane>`) — KT-1256

A Claude Code or Codex task worker builds in a target outside its worktree. Removing
the worktree alone leaves it behind. Developers and
other tooling build in `target/wt-0151-*` too. Kronn writes
`target/wt-<lane>/.kronn-lane.json` (lane, execution id, worktree) when it
provisions a lane, and only a lane carrying that marker is ever deleted.

| Lane | Outcome |
|---|---|
| No marker, malformed marker, marker whose lane differs from the directory | Reported as `unmarked`, never touched |
| Marked, execution unfinished / unknown, session or lease held | Kept (`claimed`) |
| Marked, execution finished, worktree present with uncommitted changes | Kept with the worktree |
| Marked, execution finished, worktree gone | Removed at boot |
| Marked, execution finished, worktree present and clean | Removed with the worktree, or by name through the reclaim route |

A running Cargo build (its lock) always refuses. The worktree is looked up under
the repository's own managed root from the marker's directory name, never at a
path the marker spells.

- `GET /api/maintenance/lane-targets?project_id=…` is the dry run: every
  `target/wt-*` with its state, reason, execution and measured size.
- `POST /api/maintenance/lane-targets/reclaim` takes `target_paths` and
  re-judges each; there is no "everything" verb.
- The boot report (`lane_target_report`, one line per lane target, plus the
  `lane_targets_unmarked` count) says what was removed and what was left.
- Each removal is audited on its execution as `lane_target_reclaimed` or
  `lane_target_refused`.

### The dry-run does not authorise

The dry-run is a read-only inventory. It **does not authorise** a deletion:
each target is re-judged against the durable execution state at the moment of
the `reclaim` call. A target that was `reclaimable` in the dry-run may be
refused at reclaim time if its execution is no longer terminal, and a target
that was refused in the dry-run is refused again at reclaim time. The durable
state is the only thing that may authorise a cleanup; the dry-run is only a
preview of it.
