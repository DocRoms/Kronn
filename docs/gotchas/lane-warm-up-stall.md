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
  up. A step with a longer bound of its own moves the beacon with `mark_beyond`
  instead, which adds the excess to that step only (KT-2260): `gate_wait` gets
  the lane's whole wait bound and a lane's own seed refresh the seed's build
  bound [src: file: backend/src/core/warm_beacon.rs:350-370#mark_beyond]. Given
  up: its token is cancelled, its lease revoked (a later `mark` moves nothing)
  and the build slot it holds forfeited (`BuildGate::forfeit`). It journals
  `lane_warm_stalled`, tells the parent room, records
  `FirstBuild::Stalled { step }` (no build "timed out" when the step was a
  seed clone) and dispatches the worker cold
  [src: file: backend/src/api/orchestration.rs:13856].
- The resilience watchdog runs `park_stalled_warm_ups` every 15 s. It parks a
  warm-up stuck outside that supervisor (past 1.5× its bound: the dependency
  fetch, the smoke check), or one with no claim and no beacon left in this
  process (its room line then says it has no live supervisor and names the
  last step the journal shows finished, not a stuck step). Parked means
  `Interrupted` from `Provisioning` with a pending `resume_provisioning`
  decision, which `task_exec_resume` takes up. Each park's room line has its
  own id (the stall's rank), so a second park of one attempt is told too.
- The park lets go of the warm-up only *after* its transaction commits, still
  inside the same `with_conn` closure: the claim is released and its token
  fired, the beacon generation retired, the threads bound to it given up on.
  A resume needs that connection to make the execution `Provisioning` again,
  so it never lands in between; a park that is refused or fails lets go of
  nothing and the next sweep still sees the warm-up
  [src: file: backend/src/api/orchestration.rs:14323].
- Every launch with a warm-up holds a claim, the inline one (a lane already
  built) as much as the deferred one, so a park or a cancel can always fire
  its token.
- `task_exec_status` reads the beacon to report `progress.warming_step` and
  `warming_step_since`, plus the compact `warming` line.

## A given-up launch moves nothing

- Its checkpoint checks the token inside the checkpoint's own `with_conn`
  closure, serialized with the park, and `commit_provisioning_checkpoint`
  refuses any execution that is not `Provisioning`: the transition guard
  alone would let `Interrupted` (from `Provisioning`) go to `Working`
  [src: file: backend/src/db/orchestration.rs:4560].
- Its journal writes check too, under the write connection: the dependency
  fetch record and the smoke check (capabilities, `smoke_check` step) check
  the token; the `lane_warm_start` record checks
  `warm_beacon::is_retired(generation)`. A generation that was only replaced
  by a later launch's (a restart's resume) still journals what it finishes.
- A revoked thread's `mark` moves nothing (checked under the beacons' lock,
  the one `revoke` takes), and a seed clone that returns after the give-up
  is not moved into the lane, nor are the lane's files re-dated
  (`commit_into_lane` refuses on a given-up thread).

## What is left behind

- A given-up thread is not killed: a wait that never returns keeps that one
  thread of the blocking pool until the backend exits. Its build slot is freed.
- If a given-up build was in fact still compiling, the host runs one build
  more than `max_concurrent_builds` until it ends.
- The beacon is process-local: after a restart, a warm-up journalled before
  the watchdog started is left to the boot recovery.

See also [worker-lane-warm-start](worker-lane-warm-start.md).
