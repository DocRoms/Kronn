# Integration validations that need Docker

## The lane sandbox keeps Docker closed (KT-1433)

Before integrating an approved delivery, Kronn runs the plan's validations
(`make iso-deps`, `cargo test`…) in the worker's lane sandbox: writes only in
the lane, no outbound connection, Unix sockets included. A validation that goes
through Docker (OrbStack, Docker Desktop, Colima) therefore fails with
`permission denied while trying to connect to the docker API`, even with
Docker running. `failed to connect … no such file or directory` means Docker
itself is stopped.

## What Kronn does

- A validation that fails because of its environment (Docker unreachable or
  closed, a launch the sandbox refused) is not sent back to the worker: the
  execution is held with a card naming the fix, and its approval stays.
  [src: file: backend/src/api/orchestration.rs:10671-10759#environment_cause]
- When the sandbox kept Docker closed, Kronn also posts an elevation card:
  refuse, allow for this discussion, or allow for the project. An answer that
  allows records the grant and resumes the integration on its own. It comes
  from this machine or carries the API token, even with auth off, and with an
  authenticator enrolled it asks for the code first; a refusal needs neither
  (KT-2332). Only a message Kronn posted counts, and no agent token can answer
  it, even with a code.
  [src: file: backend/src/db/orchestration.rs:5661-5716#record_docker_elevation]
- The same environment refusal twice in a row on one candidate (same
  command, same cause) is not run a third time (KT-1485): Kronn posts one card
  to the human, and every other attempt, the principal's resume or a restart,
  is refused while it waits. « Environment repaired: relaunch » runs the
  validations again on the same candidate, and the integration lands if they
  pass; « leave the integration on hold » leaves it to the principal. Each
  card is bound to its candidate: an answer to an earlier card, or about an
  earlier delivery, relaunches nothing.
  [src: file: backend/src/db/orchestration.rs:5422-5465#record_environment_refusal]
- A project's validations reach is a human setting, in the project's settings:
  sandbox only (default), Docker allowed (the sandbox plus the resolved Docker
  socket, nothing else), or full access (no sandbox, behind a warning).
  [src: file: backend/src/models/projects.rs:201-209#ValidationsAccess]
- A trust level does not open Docker on its own (KT-2295). In the same place,
  « Docker for the validations a trust level runs » (off by default, human
  only) lets Trusted open Docker to the validations it runs, and Full access
  keep it. It is off because the daemon runs outside the sandbox and can mount
  Kronn's data folder (keys, database) into a container. With it off, a
  validation a level ran that needed Docker is held with a message naming the
  setting, and no elevation card is posted.
  [src: file: backend/src/api/orchestration.rs:10565#of_run]
  [src: file: backend/src/api/orchestration.rs:10779-10788#docker_held_fix]
- The reach changes the sandbox, never where a validation builds (KT-2024):
  at every reach the command gets the environment of its lane (its build and
  data directories, ports and build budget), whatever target directory the
  Kronn process itself was started with. What exists only because the sandbox
  refuses something (the offline switch, caches moved out of the home) is
  left out of a validation that runs without it.
  [src: file: backend/src/api/orchestration.rs:11499-11558#launch_for_reach@use]
- The socket comes from `DOCKER_HOST` (Unix only), then `docker context
  inspect`, then the known OrbStack, Docker Desktop, Colima and `/var/run`
  paths. A TCP endpoint is refused.
  [src: file: backend/src/core/task_worker_sandbox.rs:843-859#host_docker_socket]

The Docker socket carries the host's rights: allow it only for a project whose
validations you trust.

## macOS: no loopback connection, not even to a server the validation started (KT-2036)

On macOS a validation cannot connect to `127.0.0.1`, including to a server it
started itself (a wiremock, a supertest app, a Python stub). The Seatbelt
profile denies every outbound connection, loopback included; it only lets a
loopback port be bound and accepted on.
[src: file: backend/src/core/task_worker_sandbox.rs:423-443#seatbelt_profile]
The reason: the Kronn API, Ollama and a local database all listen on loopback,
and Seatbelt cannot limit loopback to the ports the validation bound itself.
The boundary stays (owner decision, 2026-11-23). Inside the profile a Python
`urllib` call to a loopback server fails with `[Errno 1] Operation not
permitted`.

A test that talks to a local server therefore passes in the worker's run, on
Linux and in CI, then fails at integration on macOS. Such a test belongs in CI
or in the worker's run, not in a macOS validation gate: name only the ticket's
modules in a gate filter, or add `--skip <module>`. On Linux, bubblewrap
gives the sandbox its own network namespace (`--unshare-net`), with a private
loopback, so the same test passes there.
[src: file: backend/src/core/task_worker_sandbox.rs:525-567#bubblewrap_args_hiding]

When it is selected anyway, the worker can do nothing about it (KT-2251). A
red `cargo test` or `cargo nextest` gate whose every failing test says the
sandbox refused its loopback socket (a refused `bind`, or a connection
refused or unreachable, to `localhost`, a `127.x.x.x` address or `::1`) is
held as an environment cause, never sent back to the worker. Only the test's
own failure counts, and only the exact host of its URL or address: a remote
name that merely contains `localhost` keeps the gate red. The hold names those tests
and says to keep them out of the gate. A real failure next to them, or more
failures than the stored output explains one by one, keeps the gate the
worker's. With full access no sandbox runs the gate, and the rule is off.
[src: file: backend/src/api/orchestration.rs:11073-11109#loopback_refused_tests]

Kronn's own autoCode dry runs, which call a loopback stub, probe a loopback
connect once and skip with an explicit message where it is refused.
[src: file: backend/src/workflows/autocode_issue_template_test.rs:446-465#dry_run_skipped]
