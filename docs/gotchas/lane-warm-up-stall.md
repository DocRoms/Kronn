# A lane warm-up that hangs with no process left (KT-2226)

A deferred lane warm-up kept its execution `Provisioning` for hours with no
`cargo`/`git` child left and nothing logged after the dependency fetch.

## Why it could hang

- A probe's output pipes stay open as long as *any* process holds them. A child
  that made a session of its own (`setsid`) escapes the session ending of
  `SessionEndingProbeRunner` and keeps them open after the probe exits
  [src: file: backend/src/core/task_worker_env.rs:1251].
- `run_process` used to `join()` its pipe-drain threads with no deadline, so
  such a child held the warm-up thread until it died. It now waits
  `PROBE_DRAIN_GRACE` at most. Each reader writes into a buffer it shares with
  the probe (`Drain`), so what was read by then is kept, error lines included;
  the exit status still decides the outcome
  [src: file: backend/src/core/task_worker_env.rs:1573].
- `cmd::run_bounded_output` already had the same guard
  [src: file: backend/src/core/cmd.rs:711]. Any new "spawn + read pipes to
  EOF" helper needs it too.

## What catches a hang anyway

- `core::warm_beacon` records the step a warm-up is on and since when: the
  launch moves it (`dependency_fetch`, `smoke_check`) with `enter`, the warm-up
  thread (`lane_provision`, `seed_clone`, `gate_wait`, `first_build`) with
  `mark`. Each launch owns one generation of the beacon, each warm-up thread a
  `Lease` of it.
- `record_lane_warm_start` supervises the warm-up thread. Once the current
  step outlives `first_build_timeout + WARM_STALL_GRACE`, it gives the thread
  up: its token is cancelled, its lease revoked (a later `mark` moves nothing)
  and the build slot it holds forfeited (`BuildGate::forfeit`). It journals
  `lane_warm_stalled`, tells the parent room, records
  `FirstBuild::Stalled { step }` (no build "timed out" when the step was a
  seed clone) and dispatches the worker cold
  [src: file: backend/src/api/orchestration.rs:13785].
- The resilience watchdog runs `park_stalled_warm_ups` every 15 s. It parks a
  warm-up stuck outside that supervisor (past 1.5× its bound: the dependency
  fetch, the smoke check), or one with no claim and no beacon left in this
  process. Parked means `Interrupted` from `Provisioning` with a pending
  `resume_provisioning` decision, which `task_exec_resume` takes up; the claim
  is released and the beacon generation retired *before* that write, so a
  resume is never refused as "already warming" and the given-up launch moves
  nothing, nor dispatches, if its hung step returns later
  [src: file: backend/src/api/orchestration.rs:14097].
- `task_exec_status` reads the beacon to report `progress.warming_step` and
  `warming_step_since`, plus the compact `warming` line.

## What is left behind

- A given-up thread is not killed: a wait that never returns keeps that one
  thread of the blocking pool until the backend exits. Its build slot is freed.
- If a given-up build was in fact still compiling, the host runs one build
  more than `max_concurrent_builds` until it ends.
- The beacon is process-local: after a restart, a warm-up journalled before
  the watchdog started is left to the boot recovery.

See also [worker-lane-warm-start](worker-lane-warm-start.md).
