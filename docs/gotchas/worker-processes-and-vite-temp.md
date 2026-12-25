# Task workers: processes outlive the turn, Vite cannot write its config bundle

## What a worker starts dies with its dispatch (KT-1266)

A worker's shell tool starts a backend or a Vite in a process group of its own,
so signalling the agent's group when the run ends left them listening on the
lane's ports (the sandbox denies the worker the signal to stop them).

Every launch of a worker carries `KRONN_TASK_DISPATCH_ID=<dispatch job id>`, and
so does everything it starts. When the dispatch ends (completed, failed,
cancelled) or the watchdog finds its run gone, the processes carrying that id
get SIGTERM, then SIGKILL, and the table is re-read for what was started
meanwhile. Only the ended dispatch's id is matched.
[src: file: backend/src/core/dispatch_reaper.rs:29-30#DISPATCH_ENV]
[src: file: backend/src/core/child_env.rs:179-191#DISPATCH_ENV]
[src: file: backend/src/api/orchestration.rs:1018-1032#stop_worker_dispatch_processes]
[src: file: backend/src/api/orchestration.rs:1030-1036#stop_worker_dispatch_processes_with@use]
[src: file: backend/src/core/dispatch_reaper.rs:714-770#reap_dispatch]

What is taken, and what is not:

- **Tagged processes are always taken.** A process that copies the variable
  into something it launches for the operator (a direnv `.envrc` that exports
  it, a tool that persists its environment) makes that thing the worker's: it is
  stopped with the dispatch.
- **An untagged descendant is taken only in the session of the taken process it
  descends from** (`getsid`). That still catches a server that cleared its
  environment. A daemon the worker started (tmux, `ollama serve`, sccache, a
  gradle daemon) carries the tag, so it is stopped, and so are its children
  that inherited its environment (tmux panes do). Only a child that is both
  untagged and in a session of its own survives.
- **Some processes escape the reap on macOS.** `KERN_PROCARGS2` shows no
  environment for platform or hardened binaries, nor for a process that
  rewrote its argument area. Such a process is found only as a same-session
  descendant; once its tagged parent exits it belongs to launchd and is missed.
- **A pid is never signalled on a stale snapshot.** The start stamp
  (`agent_orphans::start_stamp`) is compared at kill time, and the tag or the
  session is read again right before each signal (SIGTERM and SIGKILL).
  A process whose stamp could not be read is never a target.
[src: file: backend/src/core/dispatch_reaper.rs:118-158#run_processes]
[src: file: backend/src/core/dispatch_reaper.rs:552-588#macos_procargs]
[src: file: backend/src/core/dispatch_reaper.rs:659-692#is_still_ours]

- macOS hides the environment of platform binaries (`/bin/sh`, `/bin/sleep`,
  `/usr/bin/*`), as `ps eww` does: such a process is found only as a descendant
  of a visible tagged one. A server run by a node, python or cargo binary is
  visible. A test that needs a tagged process must not use a system binary.
- The table is read with libproc and `KERN_PROCARGS2` on macOS and `/proc` on
  Linux: no `ps`, which the worker sandbox refuses to execute.
  [src: file: backend/src/core/dispatch_reaper.rs:441-504#process_table]
  [src: file: backend/src/core/dispatch_reaper.rs:506-550#process_table]
- On Linux the kernel refuses `/proc/<pid>/environ` of a zombie and of a
  process of the same user that is not dumpable (`(sd-pam)`, `ssh-agent`).
  A zombie is skipped; any other such process makes the reap unverified only
  when it is the backend's child or descends from a run process. For a worker
  stop, a hidden child of the backend outside the run is the worker's only if
  it is its agent: once the recorded agent group is killed or found gone, or
  for an HTTP worker, which runs none, it holds no launch, release or
  relaunch (KT-2118). The stop reads the agent the launch recorded, never the
  room's: a reassignment rewrites the room before it stops the replaced run.
  [src: file: backend/src/core/dispatch_reaper.rs:370-399#hidden_kin]
[src: file: backend/src/core/dispatch_reaper_test.rs:195-199#start_python_under_shell]
- Boot stops only the worker sessions its own instance recorded (KT-2021).
  Each CLI or HTTP worker launch leaves a row in `task_worker_processes` (a
  joined CLI worker, which Kronn does not start, has none): dispatch,
  execution, instance id, the agent launched, then the agent's process group
  and start stamp. At
  boot, before the lanes are classified, every unsettled row of this instance
  is stopped: the recorded group is killed only when its start stamp still
  matches (pid 0, pid 1 and the backend's own group are refused), then the
  dispatch tag is reaped. A row of another instance (a lane's own backend with
  its scratch database, a bench on a copy of the database) is never signalled,
  so such a backend cannot kill the workers of the host.
- The same stop runs when a dispatch ends, when the watchdog finds its run
  gone, before a worker is started beside a previous session of its execution
  (the launch is deferred with `previous_worker_session_alive` while one may
  still run), and when a delivery is approved. Each stop is journaled on the
  execution as `worker_processes_stopped`, which the audit events of the
  execution carry as a typed `worker_stop`. A stop runs detached: a caller
  dropped mid-stop does not lose its record (KT-2118).
- The watchdog requeues a dispatch only once it is proven dead: neither its
  stream nor its completion observer (registered as `settling:<dispatch>`
  until its settlement is written) is registered, and its stop leaves nothing
  that may still run. After 20 stops that leave something, the watchdog
  escalates the dispatch (`dispatch_stalled`) instead of requeueing it, and
  tells its room what is left: the pids that survived, the worktree and branch,
  and the `KRONN_TASK_DISPATCH_ID` tag the processes carry. Any escalated
  dispatch (also one that stalled again after its single requeue) is settled
  like a failed one in the same transaction: its room stops waiting on it
  (unless another turn is active there) and drops its retention-0 Quick Prompt
  snapshot, its batch counts it failed and is broadcast, so a batch step ends
  instead of waiting out its budget. An escalated task worker's execution is
  parked `Interrupted` (`worker_stalled_without_delivery`, with `: processes
  left` when its stop left some) and its principal told; with processes left,
  its next action and the principal's notice say to stop them first, since
  they hold any relaunch, and both say to reassign rather than resume after two
  undelivered ends in a row; the principal's notice then drops the room
  notice's closing « retry or reassign », so it never contradicts itself. The
  notices are best effort: one that cannot be posted never rolls the settlement
  back, but an error that ended the whole transaction (a full disk) fails the
  escalation, so no notice commits alone; so does a notice whose rollback fails
  while the transaction is still open, so no half-written notice commits.
  A scan or an escalation that fails keeps the stops
  counted. A launch given up beside a previous session fails
  with the kind `previous_worker_session_alive`, which its notice reads
  (KT-2118).
- Off unix nothing can be looked for (no process group, no dispatch tag): a
  stop kills and reaps nothing, settles the recorded launch so no launch or
  release waits on it, journals `agent: "unsupported"` once per dispatch, and
  is not counted as a stopped session.
- A checkout is not removed while a recorded session of its worker may still
  run: the release is kept with the reason (`worktree_release_kept`) and the
  next sweep retries (KT-1986).
- An HTTP task worker's launch is recorded too, with no agent group and its
  agent type (KT-2118).
- A daemon that also calls `setsid` *and* clears its environment cannot be told
  from a foreign one; it is left running. So is a daemon whose environment the
  kernel hides once it left the run's tree for init or a subreaper (KT-2118):
  nothing tells it from a user's own `ssh-agent`.
- An HTTP worker starts no process that carries its tag (its tools run in the
  backend, a `qe_run` command is not tagged), so a hidden child of the backend
  never holds it.

## Vite's config loader needs a writable `node_modules` (KT-1266)

Vite bundles `vite.config.ts` under `<nearest node_modules>/.vite-temp`, and
only handles `EACCES`: the sandbox answers `EPERM`, so `vite` and `vitest` died
on a `node_modules` that was a link to the main checkout's. The lane now makes
`frontend/node_modules` a real directory whose entries link to the main
checkout's (never `.vite-temp`, `.vite`, `.cache`), so the bundle lands in the
lane and no `--configLoader native` is needed. A whole-directory link from an
earlier launch is replaced; packages installed in the main checkout since are
linked at the next launch. An entry the lane already holds as a real directory
is left alone and does not stop the entries after it.
[src: file: backend/src/core/task_worker_env.rs:750-797#link_frontend_deps]
[src: file: backend/src/core/task_worker_env.rs:759-803#layer_frontend_deps@use]
[src: file: backend/src/core/task_worker_env.rs:831-849#link_entries]

The smoke check also loads the config (`vitest run --passWithNoTests <no
match>`), which `--version` never did. That executes the worker-authored
`vite.config.ts`, so it runs through the same `SandboxedProbeRunner` as the
lane's first build (KT-1255): the deny-default profile, never the backend's own
rights. If vitest cannot load its config under that profile the frontend reads
as unavailable, with the command's output as the reason.
[src: file: backend/src/core/task_worker_env_probes.rs:104-180#check_frontend]
[src: file: backend/src/api/orchestration.rs:5111-5131#worker_probe_runner]
