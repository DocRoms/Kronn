# Worker lane warm start (KT-1250)

A Claude task worker builds in its own lane (`<repo>/target/wt-<lane>`, see
[claude-task-worker-e2big.md](claude-task-worker-e2big.md)). Kronn warms that
lane before the worker starts: it clones a warm `debug/` into it, runs the
first build under a host-wide cap, then dispatches the worker.

## What happens at launch

1. The execution, its child room and its worktree are persisted.
2. If a first build has to run (the worktree has a `Cargo.toml` and a
   `Cargo.lock`, and the lane is not already built for that lock), the launch
   **returns at once**, the execution still `Provisioning`, journalled as
   `lane_warming`. `task_exec_status` reports `progress.phase = "warming"` and
   `queued_since`. The silent-worker watchdog only covers `Working`, so this
   phase is the visibility for a lane that is stuck in `Provisioning`.
3. A background task then seeds the lane target, runs `cargo test --lib
   --no-run --locked --offline` (KT-1736: the lib test binary a worker's first
   `cargo test --lib <filter>` needs, not every `tests/*.rs` binary; a crate with
   no library target keeps the whole-package `cargo test --no-run`) through the
   host gate, smoke-checks the toolchain,
   writes the brief and takes the `Provisioning -> Working` checkpoint that
   dispatches the worker.

Failure modes; all but a wait that runs out end in a (cold) dispatch:

- a failed or timed-out first build is journalled in `lane_warm_start` (with the
  first error lines of the build, KT-1736), announced in the worker's room
  (`⚠️ préchauffage échoué : <cause>`) and the worker still starts. With several
  Rust roots the line lists each one, warm or cold with its reason
  (`⚠️ préchauffage partiel :` when some are warm), and says the lane is cold only
  when every root is (KT-2034);
- a root that reads at compile time a build output the lane lacks (a Tauri app's
  `build.frontendDist`, `distDir` before Tauri 2) is not built: its entry is
  `not_warmable` with the path, it leaves no mark, and the other roots warm
  (KT-2034, `project_toolchains::missing_compile_input`);
- on macOS a `.S` source (`aws-lc-sys`) fails under the lane's sandbox with
  `unable to make temporary file: Operation not permitted` unless clang keeps its
  temp files in the lane: the lane environment sets
  `CFLAGS_aarch64_apple_darwin` / `CFLAGS_x86_64_apple_darwin` to
  `-save-temps=obj` (see `docs/operations/worktree-build-artifacts.md`, KT-1736);
- **the seed must carry the same value** (KT-1742): `cc` fingerprints the C flags
  it read, so a main-checkout target built without them is invalid for
  `aws-lc-sys`, `libsqlite3-sys` and their ~12 dependents and the warm-up runs into
  its bound. This holds for any project that builds C through `cc`, so Kronn does
  not rely on a file of the project: before cloning, it checks a stamp beside the
  project's own seed (`<target>/.kronn-seed-env.json`: the lane's compiler
  environment, the main checkout's `Cargo.lock` hash) and, when it is missing or
  differs, runs ONE `cargo build --locked --offline` in the seed's own target with
  that environment (outside the sandbox, behind the gate), writes the stamp, then
  clones. A held Cargo lock (the owner is building) is waited for, bounded, and then
  reported as `aligned: false` — the lane falls back to the current behaviour. Every
  such outcome is in `lane_warm_start` (`seed.aligned`, per-crate `crates[]`). The
  environment, the alignment switch, the first-build command and its bound are
  settings with detected defaults: Settings > Workers (global) and the project card
  (override). Even with an aligned seed the `kronn` crate's two compiles take ~33 min
  at load 14 (measured in `docs/operations/worktree-build-artifacts.md`), which is
  why the default bound is 60 min, not 30;
- the warm-up is not Kronn-specific: every Rust workspace root found from the
  manifests (any depth up to four, e.g. `redis-flush/Cargo.toml`) is warmed, seeded
  from its own target directory (`cargo metadata`, run in the main checkout) and
  aligned; a project with no Rust root is not warmed by Cargo (the record says why)
  and may declare a first-build command instead (`composer install`, `npm ci`).
  That command executes the worktree's own scripts, which the worker writes, so it
  runs **only under the lane's OS sandbox** (the same runner as the cargo first
  build; a runner that does not confine is refused by the engine, a host with no
  sandbox refuses it: `lane_warm_start` says so, nothing is marked warm). It has no
  network there;
- what a root did is remembered **per root** (`.kronn-warm.json` `roots[]`, keyed on
  the root's `Cargo.lock` hash and the compiler environment): a root that built stays
  built when another fails, and a root that FAILED is cached beside its seed
  (`<target>/.kronn-warm-failures.json`) and not rebuilt by a relaunch or by the next
  lane until its lock or the environment changes — Kronn's own `desktop/src-tauri`
  needs system libraries a host may lack, and used to be rebuilt by every lane. A
  timeout, a cancellation or a build that never started is never cached. A project
  can list the roots to warm (project card, `rust_roots`; default every detected
  root);
- a queue that does not drain is given up at its own bound (KT-2260): the
  lane's integration seed bound (half again its longest measured build, at most
  3 h, 90 min before any measure) plus one first-build bound plus
  `WARM_STALL_GRACE`. The lane then fails with `the wait for the integration
  seed or a build slot was exceeded`: nothing is built, the worker is not
  started cold and the execution is parked `Blocked` with the code
  `lane_wait_exceeded`. `task_exec_resume` (its `next_action`) warms it again in
  its worktree. The first-build bound starts once the lane holds its slot. See
  `docs/operations/worktree-build-artifacts.md`, "A lane's wait and a seed build
  have bounds of their own";
- a task's status cannot be changed by hand while its execution is `Pending` or
  `Provisioning`: the refusal names the execution. If the task is not ready when
  the worker is to start (it left `todo`, or a blocker appeared), the execution
  is parked `Blocked` with the code `task_not_ready` and keeps its warmed lane:
  put the task right, then `task_exec_resume`;
- a backend restart during the warm-up is the ordinary boot recovery
  (`ResumeProvisioning`): the saga skips what is persisted and warms again; the
  dispatch is made only by the checkpoint compare-and-swap, so it happens once;
- an unexpected error of the background task parks the execution `Blocked`
  (resumable), never silently `Provisioning`.

## Seeding rules

The only sources are the main checkout's own targets — one per Rust root, the
`target_directory` that `cargo metadata` gives for the root's directory **in the
main checkout** (KT-1742; not a hard-coded `<repo>/target`) — and only when the
lane uses the host's `CARGO_HOME`. The lane has one `debug/`: the first source is
cloned whole, further ones are merged into it entry by entry. **A lane target
(`target/wt-*`) is never a source.** Each worker's sandbox may write its own lane target (and the
`.kronn-warm.json` marker in it), and Kronn runs the seeded lane's first build
OUTSIDE the sandbox: a worker that planted a proc-macro `.dylib` with a newer
mtime in its `debug/` (Cargo trusts mtimes, not contents) would have it loaded
by the next lane's build and run as the host user. The main checkout's
`target/` is outside every worker's write roots. The marker still exists, but
only to skip the first build of a lane that is already built for its own
`Cargo.lock`.

A target is never a source while a build holds its Cargo lock (shared lock on
`debug/.cargo-lock` for the duration of the clone). Where the file system cannot
clone (`clonefile(2)` on APFS, a reflink elsewhere) the lane starts empty.

Not done, on purpose: a Kronn-owned `target/warm-<lockhash>` refreshed from a
trusted build, which would let a branch with another `Cargo.lock` than the main
checkout's start warm. It needs a trusted build step Kronn does not have yet.

## Cancelling during the warm-up

Cancelling the execution (the endpoint, or any path that leaves it
`Provisioning`, which the warm-up polls every 500 ms) stops its first build: a
queued build leaves the gate taking no slot, a running one is killed with its
whole process group (so `rustc` children do not keep compiling), the gate slot
is freed, `lane_warm_start` records `first_build: cancelled`, and neither the
smoke check nor the dispatch happens.

## Dependency fetch before the first build (KT-1649)

A worker is offline and reads the host's caches read-only, so a dependency it
bumped (KT-1647: `utoipa-swagger-ui` 10.0.2 while the cache held 10.0.1) could
not be compiled or tested, and was delivered blind. Before the first build,
`record_dependency_fetch` (`api/orchestration.rs`) runs
`core::task_worker_dep_fetch::fetch_missing_dependencies` as **Kronn's own
process, outside the worker's sandbox**, and journals a `dependency_fetch`
event (`db::orchestration::latest_dependency_fetch`): per lock file, the
registries the step was bounded to, its outcome (`cached`, `fetched`,
`refused`, `failed`, `cancelled`) and its duration.

The Cargo lock files fetched are those of every Rust root the warm-up finds
(`project_toolchains::rust_roots`), wherever they are: before KT-2034 only a
`Cargo.lock` at the worktree root or in `backend/` was, and the offline build of
another root (`desktop/src-tauri`) failed on a crate its own lock had bumped.

What bounds the network:

- **The lock file is the whole input, and it is parsed, never scanned.**
  `Cargo.lock` is parsed as TOML; every package `source` must be crates.io (git
  index or sparse), and only lock format 3+ is staged. `pnpm-lock.yaml` is parsed
  with [`yaml_serde`](https://github.com/yaml/yaml-serde). Anchors, aliases,
  merge keys, folded and flow scalars resolve before the walk. Every
  `packages` entry must be a
  registry package — a key with no `:`/path/space — whose `resolution` is an
  `integrity` hash plus at most a `tarball` under `https://registry.npmjs.org/`.
  A `tarball` elsewhere, `type`/`repo`/`commit`/`directory`/`path`, a YAML tag, a
  non-string, a duplicate key, a second document: **the whole lock is refused**
  (`refused`). The worker cannot validate just one document and assume it
  covered the other. One pair is accepted: since version 12, pnpm locks itself
  in a first document (`packageManagerDependencies`), before the project's. Both
  pass the same checks, and only the project's is rebuilt (KT-2676).
  `cargo fetch` fetches all of a lock, so a partial fetch is not
  possible; git dependencies and alternate registries are never fetched and the
  worker stays offline for them, as before.
- **Size caps.** A lock file over `MAX_LOCK_BYTES` (16 MiB) and a
  `pnpm-workspace.yaml` over `MAX_WORKSPACE_BYTES` (1 MiB) are refused unread
  (`read_capped` also bounds the read itself, and refuses a symlink). The cap is
  per file; the YAML parser's own alias-repetition and depth limits bound the rest.
- **Probe first.** `cargo fetch --offline` (and `pnpm fetch --offline`); a complete
  cache never touches the network (`cached`).
- **The command never runs in, or reads, the worktree.** Cargo's configuration is
  not only discovered from the cwd upwards: the worktree's `Cargo.toml` can carry
  `[patch]`/`[source]`/`[registries]`, and discovery differs between Cargo
  versions. So Cargo runs in a private scratch project holding a lock of the
  registry packages only (`name`/`version`/`source`/`checksum`/`dependencies`,
  nothing else the worker wrote) and a generated manifest depending on each locked
  crate at `=version` with default features off, `--manifest-path` pointing at it,
  no `.cargo/`. (`--locked` is not used: the generated root package is not in the
  lock, which `--locked` would refuse; the locked versions are kept by the lock
  copy — the `#[ignore]`d `the_staged_cargo_project_is_accepted_by_the_real_cargo`
  checks this repository's own lock against the real `cargo`.) pnpm gets the same
  treatment: a scratch project with the lock **rebuilt from an allow-list**
  (`lockfileVersion` plus the validated `packages` and `snapshots` fields only —
  `settings`, `overrides`, `patchedDependencies`, `importers` and any other field
  are dropped, so what pnpm parses is what Kronn validated, not the worker's text,
  and a YAML parser differential cannot hide anything), an empty manifest, no
  `.npmrc`, and a workspace file **rebuilt from an allow-list** (`WORKSPACE_KEYS`:
  `allowBuilds`, `onlyBuiltDependencies`, `neverBuiltDependencies`, `overrides`,
  `packageExtensions`, `catalog(s)`, `ignoredOptionalDependencies`,
  `supportedArchitectures`) whose values must be inert (scalars/lists/maps, no tag,
  no `${…}`). Everything else — registries, proxies, store/cache dirs, `pnpmfile`,
  hooks, certificates, `packages` globs — is dropped, not refused. The registry
  and the store go on the command line (`--registry`, `--store-dir`,
  `--ignore-scripts`), and the user/global npm config are pointed at an empty file.
  `cargo fetch` builds nothing, so no `build.rs` or proc-macro runs.
- **The environment is cleared.** Both commands run with `ProbeCommand::clean_env`
  (the process runner calls `env_clear`) and get only `FETCH_ENV_NAMES` (`PATH`,
  locale, `TMPDIR`, the toolchain homes, the operator's proxy and CA variables)
  plus `CARGO_HOME`/`CARGO_NET_OFFLINE` for Cargo. **No home directory is
  inherited** (KT-1674): `HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA` and
  `XDG_CONFIG_HOME` point into the scratch project, so `~/.npmrc`,
  `~/.config/pnpm/rc` and `~/.cargo` are unreachable; Cargo's `CARGO_HOME` is a
  staged directory linking only the host's `registry` (and `git`), never
  `credentials.toml` or `config.toml`. Since a rustup/Volta/corepack shim finds its
  toolchain under `HOME`, `RUSTUP_HOME`/`VOLTA_HOME`/`COREPACK_HOME` are pinned to
  their default location under the operator's real home when unset
  (`toolchain_homes`). The sealed Kronn
  environment is not enough on its own: it inherits `NPM_CONFIG_*`
  (`child_env::is_base`). A host `NPM_CONFIG_REGISTRY`, `CARGO_REGISTRIES_*`,
  `CARGO_HTTP_*` or any token never reaches the child.
- **Scratch lives under the data dir** (`<data dir>/dep-fetch/kronn-dep-fetch-<uuid>`,
  mode 0700, which the worker's sandbox hides), is removed when the step ends, and
  `sweep_stale_scratch` removes what a killed backend left, at startup (`main.rs`).
- It fills the host's `~/.cargo/registry` and pnpm store, the caches the lane
  already reads, so the first build and the worker's own `cargo` see the crate.

Limits: best effort (a failed or refused fetch is journalled and the worker
still starts); cancellable with the warm-up; the pnpm step only fills the
**store** — a package the main checkout's `node_modules` lacks still needs an
offline `pnpm install` by whoever uses it, since the lane's `node_modules` links
the main checkout's. A pnpm workspace whose lock needs a key outside the
allow-list (`patchedDependencies`, say) is fetched without it. Cargo still walks
the scratch project's ancestor directories for `.cargo/config.toml`; a data dir
under the operator's home therefore still exposes `~/.cargo/config.toml` (not
`credentials.toml`, which is read from `CARGO_HOME` only). Cargo's staged
project was run against the real `cargo`; the pnpm commands (and the
`npm_config_userconfig` redirection) were **not** run against pnpm or the live
registry when this was written (the author's sandbox is offline): the lock and
workspace guards and the command shape are unit-tested with a fake runner only.
The proxy/CA variables of the operator are the one piece of host configuration
the fetch keeps; a proxy URL with credentials in it is passed as set.

## Known limits

- Warm-ups, seed refreshes, integration validations and direct build commands
  run by Kronn share the [host queue](../guides/qualify.md) (KT-1772).
  A build launched inside a third-party CLI still inherits the per-build
  `build_jobs` budget (KT-1634). It needs the qualification wrapper to queue.
- Pending integration checks take one slot each (KT-1635). During contention
  `task_exec_status` shows `Queued`, the reason and the start of the wait.
  The `validation_build_queue` events record the wait separately from the
  command duration. A wait that exceeds the host first-build bound stops
  before launch. A resumed integration skips checks already passed for
  that candidate.
- The budget (`task_worker_env::build_budget_env`) sets `CARGO_BUILD_JOBS`,
  `RUST_TEST_THREADS`, `NEXTEST_TEST_THREADS` and `VITEST_MAX_WORKERS` from the
  one `build_jobs` value (jest is not used by the project) [src: file:
  backend/src/core/task_worker_env.rs:109]. `MAKEFLAGS=-jN` is deliberately not
  part of it: `-j` changes what a Makefile that is not parallel-safe does, so it
  is not a pure throttle like a thread count. Kronn neither sets nor forwards
  `MAKEFLAGS`; a project that wants parallel `make` puts `-j` in its own
  Makefile or scripts.
- The budget reaches every agent process Kronn starts **on a linked Git
  worktree**, whatever its role — task workers of any CLI, reviewers and fix
  agents — not only Claude task workers. A linked worktree is a `.git` *file*
  whose `gitdir:` line points at `<common>/worktrees/<name>`
  (`is_linked_worktree`) [src: file: backend/src/core/process_probe.rs:26]:
  an agent on the main checkout (`.git` is a directory), in a submodule
  (`gitdir: .../.git/modules/<name>`) or in a `--separate-git-dir` clone gets
  none (`only_a_worktrees_gitdir_makes_a_linked_worktree`). It is applied
  in `try_spawn` [src: file: backend/src/agents/runner.rs:15043] (the direct
  route, and the adapted ACP route: `acp/claude_adapter.rs` and
  `acp/codex_adapter.rs` call `try_spawn` with `SpawnIo::Adapter`, so the process
  they start is the CLI itself) and in `native_command` (native ACP) [src: file:
  backend/src/acp.rs:897]. Tests: direct, adapted and no-worktree cases in
  `agents/runner_test.rs` (`every_agent_on_a_worktree_gets_the_build_and_test_budget`,
  `an_adapted_acp_cli_gets_the_build_and_test_budget`,
  `an_agent_outside_a_worktree_gets_no_build_and_test_budget`), native in
  `acp.rs` (`a_native_launch_receives_its_key_and_contexts_through_the_builder`).
- A budget variable the launch already carries, or the operator set in the
  backend's own environment, is never overwritten: the operator's value is
  forwarded (the agent's environment is an allow-list, so it would otherwise be
  lost) [src: file: backend/src/core/task_worker_env.rs:151]. The lane's
  private locations (`CARGO_TARGET_DIR`, `CARGO_HOME`, ...) remain
  Claude-task-worker only.
- A lane target is removed with its clean worktree (integration, `RemoveIfClean`
  cancellation) and swept at boot only when it carries `.kronn-lane.json`, its
  execution is finished and its worktree is gone. A lane whose worktree is kept
  dirty stays, and a lane provisioned before KT-1256 has no marker and is only
  reported (`GET /api/maintenance/lane-targets`). `target/wt-*` therefore still
  grows until those are reclaimed by name.
- The first build runs outside the sandbox on the worktree as it is at warm-up.
  It is pristine on a first launch, but a relaunched lane whose `Cargo.lock`
  changed is built from worker-modified sources (build scripts, proc macros).

## Measured on this host (15 Oct 2026, load average 9-30, `CARGO_BUILD_JOBS=4`)

`cargo test --no-run --locked --offline` of `backend/`, main `target/debug` is
103 GB:

| Run | Wall time | `Compiling` lines |
| --- | --- | --- |
| cold, host `CARGO_HOME` | 373 s / 290 s | 353 / 353 |
| clone of main target, host `CARGO_HOME` | 313 s / 179 s | 1 / 1 |
| clone of main target, **lane-private** `CARGO_HOME` | aborted after 10 min | 353+ (everything) |

The clone itself takes 14-38 s and no disk space.

## Gotchas

- **The registry path is part of the fingerprint.** With a private
  `CARGO_HOME`, Cargo logs `dirty: PathToSourceChanged` for every registry
  crate: the clone is worthless. This is why lanes use the host's home.
- **The workspace crate is always rebuilt.** Checked-out sources are newer than
  the cloned dependency info, and a worktree has another path. The gain is the
  dependency graph (353 crates), not the `kronn` crate (about 3 minutes on this
  host). Do not backdate source mtimes to hide this: Cargo would then trust
  stale artifacts.
- **`ps`/`pgrep` are not available to a sandboxed worker**; measure with the
  `Compiling` count and wall time.

## Knobs

| Variable | Default | Effect |
| --- | --- | --- |
| `KRONN_WORKER_CARGO_JOBS` | performance cores / 2 | `CARGO_BUILD_JOBS` of a worker, and the budget of its test and build tools (KT-1634) |
| `KRONN_WORKER_MAX_CONCURRENT_BUILDS` | 1 per 4 logical CPUs, minimum 1 and maximum 2 | slots shared across checkouts for this user. Settings → Workers overrides this value for the backend |
| `KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS` | 3600 (was 1800 until KT-1742) | bound of the first build (since KT-2260 neither of its queue wait nor of a seed build); used only when neither the project's nor the global `first_build_timeout_min` is set (project > global > this variable > default) |
| `KRONN_WORKER_PRIVATE_CARGO_HOME` | unset | `1` keeps KT-1246's lane-private `CARGO_HOME` (no seeding) |

## Where the warming time goes (KT-1637)

`task_exec_status` / the execution detail carry `progress.warming_steps` (the
steps that have finished, in run order, each `{step, duration_ms}`) and
`progress.warming_total_ms` (execution creation to the worker's dispatch, to
now while it still provisions). The room card (`TaskExecutionCard`) renders
them and the part of the total no step explains. They are present in every
phase, so the breakdown outlives the warming phase.

| Step | Measured around | Journalled in |
| --- | --- | --- |
| `worktree_creation` | `git worktree add` (only a checkout this launch really makes; adopting one on resume keeps the original timing) | `lane_warming_step` |
| `lane_seeds` | copying the project's gitignored assets (KT-1438); absent when nothing is seeded | `lane_warming_step` |
| `lane_provision` | `prepare_launch` (Cargo home, shared caches) | `lane_warm_start.provision_ms` |
| `seed_clone` | seeding the lane `debug/` (`clone_ms` is the clone alone); absent when there was no warm target to clone from | `lane_warm_start.seed_ms` |
| `gate_wait` | waiting for a first-build slot | `lane_warm_start.queued_ms` |
| `first_build` | `cargo test --lib --no-run`; absent when skipped or cancelled in the queue | `lane_warm_start` |
| `smoke_check` | the toolchain smoke check that follows the build | `lane_warming_step` |

A step that did not run is absent, never reported as `0`: `provision_ms` and
`seed_ms` are optional in the row, so a lane that was not provisioned, one with
no warm target, or a row journalled before KT-1637 leaves them out (an old
`Cloned` row still reports its `clone_ms`). `warming_total_ms`
minus the sum of the steps is time no step explains (the brief, the database,
a restart between two attempts): that is the figure to chase.

Limits: a step is journalled when it ends, so the step in flight is not listed
(its elapsed time is in the total); a resumed execution shows the latest run of
each step but a total that spans the restart.

The card clamps the unexplained remainder at zero. The total is wall-clock and
the steps are monotonic: when the steps add up to more than the total, the card
says the clocks disagree instead of hiding the gap.

### Reading an execution that predates KT-1637 (KT-1629)

KT-1629 spent 45.8 min in `warming`, 6.8 min of it in the build. A row
journalled before KT-1637 can only account for `lane_warm_start.queued_ms` (the
gate wait), the first build's `duration_ms` and `SeedOutcome::Cloned::clone_ms`.
It has no timing for the worktree, the lane seeds, provisioning or the smoke
check, so whatever `45.8 min - 6.8 min - queued_ms - clone_ms` leaves is not
explained by that row, and it is not attributable to a step: the new steps are
what cover it from now on. Reading that row is the only way to say whether the
39 minutes were the gate wait (`queued_ms`, bounded by
`KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS`, 3600 s by default since KT-1742, 1800 s when that row was written) or an uninstrumented
gap; this was not done from a sandboxed worker, which cannot read the Kronn
database. Run the execution's `lane_warm_start` event through
`WarmStartRecord::timed_steps` (`backend/src/core/task_worker_lane_warm.rs`) and
subtract it from the 45.8 min.
