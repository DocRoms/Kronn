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
  `PROBE_DRAIN_GRACE` at most, then drops the output (the exit status still
  decides) [src: file: backend/src/core/task_worker_env.rs:1337].
- `cmd::run_bounded_output` already had the same guard
  [src: file: backend/src/core/cmd.rs:711]. Any new "spawn + read pipes to
  EOF" helper needs it too.

## What catches a hang anyway

- `core::warm_beacon` records the step a warm-up is on and since when. The
  warm-up code calls `warm_beacon::mark(step)` on its bound thread.
- `record_lane_warm_start` supervises the warm-up thread. Once the current
  step outlives `first_build_timeout + WARM_STALL_GRACE`, it gives up on the
  thread (cancelling its token), journals `lane_warm_stalled`, tells the parent
  room and dispatches the worker cold
  [src: file: backend/src/api/orchestration.rs:13842].
- The resilience watchdog runs `park_stalled_warm_ups` every 15 s. It parks
  `Blocked` (resumable) a warm-up that is stuck outside that supervisor (past
  1.5× its bound), or one with no claim and no beacon left in this process
  [src: file: backend/src/api/orchestration.rs:14012].
- `task_exec_status` reads the beacon to report `progress.warming_step` and
  `warming_step_since`, plus the compact `warming` line.

The beacon is process-local: after a restart, a warm-up journalled before the
watchdog started is left to the boot recovery.

See also [worker-lane-warm-start](worker-lane-warm-start.md).
