# Trust levels (KT-1492)

A human says "I trust my agents here" at the scope they choose. Approvals that
only protect the user from their own agents are then granted automatically,
journalled, confined by an OS sandbox, and taken back when the level is lowered.

## Model

- **Levels** (`TrustLevel`, `backend/src/models/trust.rs`): `standard` (default,
  every sensitive action asks), `trusted`, `full`. Each includes the one before.
- **Scopes** (`TrustScope`): instance (Settings › Trust levels), workflow, room. The
  narrowest explicit setting wins: room, then workflow, then instance, then
  Standard. An explicit Standard on a room beats a Full instance. When one
  launch belongs to several rooms that disagree, the lowest level wins.
  A task worker's room has no setting of its own: it is held to the level a
  human gave the room that delegated to it, for each agent. An agent's row in
  the principal holds that agent in its workers, and that cap holds the old
  switch too. A principal's level equal to the one the worker would get still
  decides, so an old-switch row on the worker does not lift it
  (`a_worker_room_follows_its_principals_row_for_each_agent`,
  `a_worker_room_follows_the_principals_level_for_each_agent`,
  `a_principal_at_the_default_level_still_holds_its_worker_room`,
  `the_switch_on_stays_under_the_principals_level_in_a_worker_room`).
  **Old-switch rows stay under every cap.** A row the old switch wrote (origin
  `migration`) never lifts a launch past a cap human rows see: a confining row
  or level, and the principal's cap for that agent up the whole chain. When a
  human row decides, the old switch can only take the launch lower; when none
  does, the switch's rows decide under those caps
  (`core::access_launch::decide`). An old-switch row that only confines is a
  cap human rows are read under too
  (`an_old_switch_row_on_a_worker_room_stays_under_its_principal`,
  `a_worker_room_stays_under_its_principals_old_switch_row`).
  A launch is also capped by everything that lent it its level: the room that
  delegated a task to it, the launch that opened its room or its run (a room an
  agent creates, a Quick Prompt run, a media room, a workflow run it starts or
  resumes, an audit and so its validation room, kept in `trust_lenders`,
  migration 306), the run its room belongs to and the run that started that
  run, all the way up. Each lender is read as the launch's own rooms are, for
  each agent: an agent's row in a lender counts, an exception the owner gave
  it there included, so an agent gets in what a lender opened no more than the
  owner gave it in that lender (owner decision, 01/12). That cap holds the old
  switch too. The lowest explicit level found there wins when it is
  lower than the one the launch would get, even over a level set on the
  launch's own room; it never raises one, and more than 64 rooms and runs on
  the way hold the launch to Standard. An opener that names no room or run, and
  a lender since deleted (the migration's triggers keep a `held` row in its
  place), hold what they opened to Standard. Every route records the opener in
  the transaction that creates the room or run, a resume only once its claim
  succeeds, so nothing opens without it. A room with no setting of its
  own takes the workflow of its run. A launch that names no room, run or
  workflow is never granted by a level. Lowering a room takes back what its
  workers were granted. A scope request is
  decided at the level of the launch that files it (all its rooms, its run),
  and of the room it names: both have to grant it, so neither a room the
  agent just opened nor the workflow it runs in opens what the other would not.
  [src: file: backend/src/db/trust.rs:697-765#effective_from]
- **The workflow's level is for its own runs.** A workflow's level applies to the
  agents its steps launch (the run is on the bridge token). A room that merely
  edits a workflow never takes that workflow's level: an agent in a room with no
  level, editing a Full workflow, gets no approval from it.
  [src: file: backend/src/api/workflows.rs:3194-3209#approve_exec_steps_by_trust]
- **Storage**: `trust_settings` (one row per scope, no row = inherit), the journal
  `trust_audit_log` (migrations 278 to 282, 306 and 312), and two marks on the objects a
  level approved: `quick_execs.approved_by_trust` and the step field
  `exec_approved_by_trust`. Deleting a room or a workflow deletes its setting
  and takes back what its level approved at once, on every path that deletes
  one: `delete_discussion`, `delete_workflow`, a project's rooms and a batch
  run's rooms each delete and withdraw **in one transaction**
  (`trust::delete_and_withdraw`; the batch run does it between its own `BEGIN`
  and `COMMIT`, an import inside its transaction). A withdrawal that fails rolls
  the deletion back, so the scope keeps its setting and its grants; a deletion
  that fails or matches nothing withdraws nothing; inside a transaction the
  caller already holds, both join it. One test per path:
  `deleting_a_room_withdraws_what_its_level_approved` and its siblings,
  `a_failed_withdrawal_keeps_the_room_with_its_level_and_its_grants` and its
  siblings. The
  trigger (migration 282) is the net under any other raw delete: it only drops
  the setting, because SQL cannot take an approval back from its object, and a
  flag flipped there would leave an approval no revoke could find (and would miss
  a grant carrying several rooms). A grant such a delete left behind stays
  active and is judged, then withdrawn, by the next `withdraw` against the level
  then in force for its origin (`deleting_a_room_takes_its_setting_with_it_whatever_deleted_it`,
  `deleting_one_of_several_rooms_keeps_the_grant_the_others_still_justify`).
  A deletion never lifts what the deleted scope capped (migration 308, two
  `BEFORE DELETE` triggers, so every path is covered, cascades included).
  Above these copies, a deleted lender holds what it lent to Standard (its
  `held` row in `trust_lenders`), so the rooms of a deleted principal, run or
  workflow are at Standard for every agent, even over their own level; the
  copied caps below only ever confine further.
  - **Deleted room.** Each room it delegated to receives its delegation cap as
    a confine-only setting (`grants = 0`). A room with no level gets the cap;
    a confining level is lowered to it; a granting level is kept. Each
    agent's cap, when lower, is handed on as a confine-only agent row
    (migration 309). Because a trigger cannot recurse, the cap is exact one
    room up; a branch further up is held to Standard (view
    `trust_room_agent_delegation_cap`).
  - **Deleted run.** This covers a workflow's deletion, whose runs cascade, as
    well as `delete_run` and `delete_all_runs`. The rooms of the run receive
    the workflow's own level and each of its agent rows as confine-only rows.
    A room whose own level grants decided before the workflow, so it is
    skipped. A workflow's deletion removes its row before its runs cascade,
    so the workflow's caps are read from its trust rows alone, which its own
    delete trigger drops only afterwards (migration 311): deleting the
    workflow caps its runs' rooms exactly as deleting the run does.
    `delete_workflow` does not delete its runs first; the cascade path is
    the one every delete takes, raw ones included.
  - **Why the run rooms need it.** Only a run's launches read the workflow; a
    room launch never does. Once the run is gone, its rooms carried nothing
    of the workflow.
  - **Rows above the cap.** Every existing agent row on a worker or run room
    that is above the cap handed on is lowered to it, the old switch's rows
    that grant included; an agent row a human gave the room that grants is
    left, as is everything in a room whose own level grants. An old-switch
    row the cap reaches keeps its origin and only confines from then on
    (`grants = 0`), even when it was already at or below the cap: a granting
    old-switch row is invisible to human rows, so the cap would not hold for
    them. Human rows are then read under it, and turning the switch on or off
    never removes it. The cap handed on is the lower of what the walk of
    every row and the walk of human rows read (an old-switch row that grants
    stops the first, not the second). A
    run's rooms are held to the workflow's cap for each agent: its row, and
    its level unless a human row grants (migration 310, view
    `trust_workflow_agent_cap`).
  - **Provenance.** Every row a deletion writes or lowers says so in
    `set_by`: `Kronn (room X was deleted)`, `Kronn (run X was deleted)` or
    `Kronn (workflow X was deleted)`, with its origin kept. A row the deletion
    leaves as it is keeps its writer (migration 311).
  - **Intended.**
    - A worker room's own granting level is capped by its principal like any
      lender's: the level of whatever lent the launch its level wins over it.
    - In a cycle of delegations, a deletion lowers more than the cycle held
      before it: the branch further up is held to Standard.
    - Deleting a run lowers its room read alone to the workflow's cap, not
      only the run's launches.
  - **Bridge tokens.** A token naming a deleted room or run is refused on its
    next call (`resolve_scope_project` → `Dead`), so no combined origin of a
    token outlives the room.

  Tests: `deleting_a_principal_room_keeps_its_worker_rooms_at_its_level`,
  `deleting_a_room_that_only_passed_a_cap_on_holds_its_workers_to_standard`,
  `deleting_a_projects_rooms_holds_the_rooms_they_capped_to_standard`,
  `deleting_a_workflow_holds_the_rooms_of_its_runs_to_standard`,
  `deleting_a_run_holds_its_rooms_to_standard_for_every_agent`,
  `deleting_a_principal_room_holds_its_worker_rooms_to_standard_for_every_agent`,
  `deleting_a_principal_lowers_the_old_switch_row_of_its_worker`,
  `deleting_a_middle_room_lowers_the_old_switch_row_below_it`,
  `deleting_a_standard_principal_keeps_the_old_switch_row_of_its_worker_at_standard`,
  `deleting_a_run_lowers_the_old_switch_rows_of_its_rooms`,
  `deleting_a_middle_room_keeps_the_cap_an_old_switch_row_put_above_it`,
  `deleting_a_principal_turns_an_old_switch_row_at_its_cap_into_a_cap`,
  `the_switch_keeps_an_old_switch_row_that_only_confines`,
  `deleting_a_workflow_caps_its_run_rooms_as_deleting_the_run_does`,
  `a_row_a_deletion_lowers_names_the_deletion`. The
  marks are the server's even though the models (de)serialize them (exports
  carry and seal them): an unsealed import and a bundle clear them, create and
  update overwrite them from the stored object
  (`only_a_sealed_backup_keeps_the_trust_marks`). A
  human activating a waiting Quick Exec line replaces the level's mark with their
  own approval, which a later revoke leaves alone
  (`a_human_activation_clears_a_stale_trust_mark`). Trust is not part of a
  workflow or room export.
- **Policy table**: one function (`core::trust::minimum_level`) says which
  level grants which approval. The gates and the risk panel (`GET /api/trust`
  returns `effects`) read the same table, so the panel lists what the gates do.
  [src: file: backend/src/core/trust.rs:13-24#minimum_level]

| Approval (`TrustApproval`) | From | Gate |
|---|---|---|
| `quick_exec_line` | Trusted | `api::quick_execs::approve_by_trust` (create, update, import by an agent) |
| `exec_step_line` | Trusted | `api::workflows::approve_exec_steps_by_trust` (agent create/update, bridge and native tools) |
| `room_scope_read`, `room_scope_plan` | Trusted | `db::discussion_scope::file_request_with_trust` (a request for a registered project; a request already pending for it is decided the same way, as asked, when the owner raised the level after the card was filed) |
| `validations_docker` | Trusted | `api::orchestration::ValidationReach::of_run` (`widened_by_trust`), only in a project whose « Docker for the validations a trust level runs » is on (KT-2295) |
| `validations_unconfined` | Full | same |
| `code_write_other_project` | Full | `db::discussion_scope::file_request_with_trust` (a room's `code` request on a registered project, KT-1491: the checkout is opened writable; its credentials stay closed) |
| `host_access` | Full | **no gate yet** |
| `owner_browser` | Full | `workflows::steps::owner_browser_refusal`, asked by the run preflight (a run below Full is refused before its first step) and again when each step starts. How to use it: [`guides/owner-browser-step.md`](../guides/owner-browser-step.md) |

`enforced: false` on `host_access` is returned to the raise confirmation, which
marks that effect « not enforced yet » instead of promising an effect that does
not exist yet.

## What a level grants runs in a sandbox

A line a level approved runs as the user on the host. Without a sandbox it could
read the Kronn data directory (`kronn.db`, `encryption_key`, `recovery.key`,
`human-admin-secret`, `config.toml`, the TOTP seed, the backups). So everything a
level grants is confined (`core::trust_sandbox`) to the owner's model: **under
Full the agent does everything the owner could do in a terminal, except read or
change Kronn itself.**

| | Closed | Open |
|---|---|---|
| **Data** | the data directory and `KRONN_BACKUP_DIR` (read and write); the ssh keys of the VM runtimes (KT-2295) | project databases, other repositories, the credentials of other CLIs (`~/.aws`, `gh`) |
| **Network** | the Unix sockets of the container and VM runtimes: Docker, Podman, containerd, OrbStack, Colima, Lima, Rancher Desktop (KT-2295) | the whole TCP network, **including the Kronn API port** |

The sandbox hides the data directory and, since KT-2295, the runtimes whose
daemon would mount it into a container (`level_confinement`; an agent launch
keeps them, see agent-secret-boundary.md §4.6b). It does not close the Kronn API
port and does not cut the network: the agents' MCP bridge and the owner's Quick
Exec scripts go through that port, and a level must not make anything that works
today stop working. The human-only routes are protected by the TOTP proof, not by
the network: a command that sends `PUT 127.0.0.1:<port>/api/trust/instance`
reaches the route and is refused for want of a code (see below).

- macOS: `sandbox-exec` with an allow-by-default profile and one deny, the data
  directory (`seatbelt_profile`). Linux: bubblewrap, the data directory replaced by
  an empty tmpfs, the host network kept with `--share-net` (`bubblewrap_args`).
  The command also gets its own PID namespace and a fresh `/proc`
  (`--unshare-pid --proc /proc`, with `--die-with-parent`): the host's `/proc`
  would otherwise let `/proc/<backend pid>/root/<data dir>/encryption_key` walk
  around the tmpfs, same uid. The worker sandbox's `hidden` directories (a
  validation a level opened to Docker) are mounted by the same builder
  (`bubblewrap_args_hiding`), after every bind and before the namespace flags and
  the `--` sentinel: nothing is spliced into a finished argument list, so an
  option never splits and a command named like a flag cannot move the mounts
  (`the_worker_sandbox_hides_the_data_dir_inside_the_options_before_the_command`).
  The tmpfs goes over each protected directory
  **resolved** (`bubblewrap_mount_points`): `/` is bind-mounted, so a tmpfs over
  a symlinked alias (a linked `$HOME`, a `KRONN_DATA_DIR` through a link) would
  leave the real directory readable. Landlock was not used: it cannot hide one
  directory and keep the rest.
  [src: file: backend/src/core/trust_sandbox.rs:103-107#seatbelt_profile]
- What is confined: an Exec step or a Quick Exec a level approved (the
  `approved_by_trust` mark, `workflows::exec_step::confined_for_level`), a
  validation a level opened to the host (`ValidationReachLaunch::TrustHost`, the
  runtimes closed; `TrustHostWithDocker` where the project's setting or a human
  opened Docker), and a validation a level opened to Docker, only where the
  project's setting allows it (`TrustDocker`: the lane sandbox
  stays, the data directory is closed to it, and an argument that names the data
  directory or a parent as a volume is refused, `argv_reaches_protected`; every
  source is compared as written **and** with its symlinks resolved, so a worktree
  link to the data directory is caught).
  [src: file: backend/src/api/orchestration.rs:11492-11551#launch_for_reach@use]
- A human's approval is not marked and runs as before. A mark survives only on the
  very lines a level approved: an edit of the line, or a request that forges the
  mark, drops it (`mark_line_writers`, `update_as_in`).
- A human who widens a project's validations (« Docker autorisé », « Accès
  complet », « Docker for the validations a trust level runs ») gives the
  authenticator code when one is enrolled, and confirms a dialog when none is; a
  strict lowering, judged against the stored values in the transaction that
  writes it, asks nothing (KT-2332, see
  [strong-confirmation-routes](strong-confirmation-routes.md)).

### Protect the Kronn vault from agents

Since KT-1495 the same sandbox closes the data directory to **every native agent
process**, not only to what a level granted: see
[agent-vault-protection.md](agent-vault-protection.md) for what each runtime can
and cannot read.

A setting, `server.protect_vault_from_agents` in `config.toml`, **on by default**.
It has three states (`trust_sandbox::VaultProtection`):

| State | When | What a level-granted command does |
|---|---|---|
| **Active** | the setting is on and the host has `sandbox-exec` or `bwrap` | runs under the sandbox above |
| **Disabled** | the owner set `protect_vault_from_agents = false` (restart Kronn) | runs unconfined, as the owner chose; an agent's Quick Exec line waits for a human |
| **Unavailable** | the setting is on but the host has no sandbox (Windows, no `bwrap`, a container that forbids user namespaces) | runs unconfined; an agent's Quick Exec line waits for a human |

A missing sandbox **refuses nothing**, with one exception: Trusted and Full access
can be chosen, and every gate, launch and validation works as it does under
Standard, minus the vault protection. The exception is a Quick Exec line an agent
saved (KT-2212, owner decision of 2026-12-03): with no sandbox active, a level
does not approve it, and it waits for a human activation as under Standard
[src: file: backend/src/api/quick_execs.rs:155]. A line a level approved while
the sandbox was active is refused at run time once it is gone, on every path that
runs a saved Quick Exec (`/run`, CollectApiData, readiness, background jobs)
[src: file: backend/src/core/inline_code.rs:405#saved_quick_exec_waiting]; a
human activation makes it usable again. See
[agent-secret-boundary.md §4.6b](../design/agent-secret-boundary.md). What changes
otherwise is what the human is told. `GET /api/trust`
returns `sandbox` (`available`, `reason`, `protect_vault`, `protected`,
`missing`). The level control shows "Kronn vault protection is unavailable on this
machine (no sandbox-exec or bubblewrap)" (or "turned off in the config"), the raise
confirmation repeats it, and a raise while the vault is unprotected needs its own
acknowledgement: the PUT answers 400 unless `acknowledged_vault_unprotected` is
true, which the confirmation sends while it names the missing protection. The
raise still needs the TOTP proof when an authenticator is enrolled.
[src: file: backend/src/core/trust_sandbox.rs:1028-1035#vault_protection]

## Raising a level needs a proof an agent cannot produce

Raising a level (to Trusted or Full, at any scope) and changing or disabling the
confirmation itself need a TOTP code (RFC 6238: SHA-1, 6 digits, 30 s, ±1 step)
from any authenticator app, or one of ten single-use recovery codes
(`core::totp`, `core::trust_proof`), **once an authenticator is enrolled**. It is
enforced in the handler, not the screen, and loopback does not lift it: a command
an agent approved that sends `PUT 127.0.0.1:3140/api/trust/instance` is refused
for want of a code.

**Decision 7 (KT-2103, owner, 29/11).** With no authenticator enrolled, the
explicit confirmation alone raises a level, turns the old per-agent switch on
(the setup wizard included) and writes an agent's own level: the code is asked
only when an authenticator is enrolled (`code_required`, `require_raise_proof`
in `api/trust.rs`). The confirmation itself is always required
(`acknowledged_risks`, and `acknowledged_vault_unprotected` where the vault is
unprotected). The journal writes a `proof` line saying the confirmation alone was
accepted. An unreadable enrolment record asks for the code (fail closed), and the
bridge channel always needs one, so an agent's own call raises nothing while no
authenticator is enrolled. What this leaves open, by the owner's choice: before
an enrolment, a process on the host that is neither the bridge nor marked as an
agent can raise a level with the confirmation fields alone; enrolling closes it.
Tests: `without_an_enrolment_the_confirmation_alone_raises_a_level`,
`with_an_enrolment_the_confirmation_alone_does_not_raise`,
`the_old_switch_raised_asks_the_strong_confirmation_of_the_trust_routes`.
[src: file: backend/src/core/trust_proof.rs:528-578#check_inner]

- **The code is the proof, whatever the channel.** It is accepted from:
  - the UI (the risk panel's code field, the `proof` body field);
  - plain HTTP: the `X-Kronn-Confirm: <code>` header, or the `proof` body field
    (the body wins when both are present);
  - a bridge-token call, so the owner may give a code to an agent for that one
    action. A bridge token reaches a trust write only through
    `PUT /api/trust/instance`, `PUT|DELETE /api/trust/{rooms|workflows}/{id}`,
    the per-agent routes `PUT|DELETE /api/trust/{instance|rooms/{id}|workflows/{id}}/agents/{agent}`
    and `POST /api/trust/proof/disable` (`bridge_token::TRUST_CONFIRM_ROUTES`;
    a source-scan test fails when a trust write of the router is missing from it), and
    only when the request carries a code (`lib.rs`, `trust_confirm_gate`).
    There is **no new MCP tool and no `BRIDGE_ROUTES` entry**: the agent calls the
    HTTP route with the code. Without a valid code, a bridge token is refused. The
    routes that hand back the seed or the recovery codes (`enroll`, `confirm`,
    `recovery-codes`) and every read stay closed to it: the reply would reach a
    model.
  - On the bridge channel the code is required for every write, lowering and
    dropping an override included.
- **Guards, the same on every channel**: a code is **single use** (a code of a step
  already accepted is a replay, a recovery code is spent); it is **bound to the one
  route and object** of the call that presented it (`Binding`: channel, route
  pattern, object such as `room:<id>`; recorded with the record as `last_use`), so
  once spent on one call it is refused on every other; every use and every refusal
  is **journalled with the channel** (`proof` / `proof_refused` lines in
  `trust_audit_log`, migration 280: channel, route, object, never the code); **5
  failures lock the confirmation, for all channels together** (see "Lockout and
  brute force"; a refusal for a lockout is not journalled, so a flood cannot fill
  the journal, but the failure that starts a lockout writes an `ALERT` line).
- **Verify-and-consume is one critical section.** `core::trust_proof` holds a
  process-wide mutex across read, verify and write of the record, and replaces the
  file by an atomic rename from a private temporary file. Two simultaneous
  requests with the same code are serialised: the second sees the step (or the
  recovery code) spent and is refused. A code given for room R therefore cannot
  also raise the instance. Tests:
  `two_simultaneous_requests_with_one_code_cannot_both_pass`,
  `a_recovery_code_is_spent_once_even_when_presented_four_times_at_once`.
- The channel `ui` / `http` / `bridge` is decided by the server: `bridge` is a live
  bridge token seen by the gate, or the agent marker of the MCP bridge; `ui` is a request carrying a browser's `Origin`
  (a label for the journal, not a privilege); anything else is `http`.
- **Enrolment** (Settings › Authenticator): the admin secret, a QR code and the manual
  key, then a first code. The record is `trust-proof.json` in the data directory:
  the seed is encrypted with the installation key, the recovery codes are keyed
  digests, the file is mode 0600. The sandbox hides that directory from what a
  level approves.
- **The first enrolment is a trust root, so it needs the admin secret.** While
  nothing is enrolled a code proves nothing, and whoever enrols owns the proof. A
  token-less loopback `curl` from an agent's shell would otherwise start an
  enrolment, confirm it and read the recovery codes (or hijack the owner's pending
  one). So `POST /api/trust/proof/enroll` and `/confirm` require the human-admin
  secret (`admin_secret` in the body: the content of the `human-admin-secret` file,
  `core::operator_secret`), which sits in the data directory the sandbox hides. The
  owner's effort is one paste. A replacement of a confirmed enrolment needs the
  admin secret **and** a proof of the current one (Settings shows the admin secret
  field only for the first enrolment, for cancelling a pending one and once the
  owner starts a replacement). A pending enrolment (a seed
  issued, no first code yet) is **not replaced** for 15 minutes (`409`). The owner
  does not have to wait: `POST /api/trust/proof/disable` with the admin secret
  cancels a pending enrolment at once (a button in Settings › Authenticator); an agent
  without the secret, or a bridge token, cannot. The admin secret is compared in
  constant time (`admin_secret_matches`). A refusal says which it is: no secret
  (`admin_secret_missing`) or not the current one (`admin_secret_wrong`), both
  `403`; Settings › Authenticator words them, and a wrong code, under the action
  in the interface's language, one at a time, never in a toast (KT-2334). Each accepted
  step is journalled (`enrolment step authorised by the admin secret`); the seed
  and the recovery codes are never sent to a bridge token. The proof state
  (`GET /api/trust/proof`, `TrustOverview.proof`) names where the secret file and
  the data directory are (`admin_secret_path` from `operator_secret::secret_path`,
  `data_dir` from `config::config_dir`, `in_docker`), never the secret, so the
  screen shows the real path per platform. Both hints (first enrolment and
  replacement) name that path, say Kronn generated the secret (at first start,
  at the last `recover-admin-secret` recovery, or at the last `/admin/rotate`)
  and that it proves the machine owner; once an authenticator is enrolled,
  enrolling or revoking a publication credential, rotating a secret with it and
  replacing the authenticator also need the authenticator's code, while listing
  the credentials does not. The claim about readers is scoped: agents Kronn
  launches, and the commands a level lets them run, lose the data directory only
  while vault protection is on; a CLI the owner runs in a terminal can read the
  file.
- **Once enrolled, the admin secret is no standing authority** (KT-1534).
  Minting a publication grant (`POST /api/human-credentials/enrol`) and
  rotating the admin secret (`POST /api/human-credentials/admin/rotate`) are in
  the strong-confirmation list, like `/revoke`; an administering rotation of a
  grant (`POST /api/human-credentials/rotate`, which returns that grant's new
  secret) asks from the handler, while a holder renewing its own grant asks
  nothing. Before an enrolment they behave as before. The recovery path is
  unchanged: `recover-admin-secret` is honoured at boot, gated by write access
  to the data directory (hidden from Kronn-launched agents while vault
  protection is on); an owner who also lost the authenticator uses a recovery
  code, or removes `trust-proof.json` from the same directory. Tests
  (`tests/strong_confirm_gate.rs`):
  `once_enrolled_the_admin_secret_alone_mints_and_rotates_nothing`,
  `before_an_enrolment_the_admin_secret_mints_and_rotates_as_before`. Other tests:
  `the_proof_view_names_the_admin_secret_file_and_the_data_dir_not_the_secret`,
  `the_first_enrolment_needs_the_admin_secret_and_an_agent_without_it_gets_nothing`,
  `a_pending_enrolment_is_not_replaced_until_it_expires`,
  `the_owner_cancels_a_pending_enrolment_with_the_admin_secret`.
  [src: file: backend/src/core/trust_proof.rs:424-457#begin_enrolment]

### Lockout and brute force

The failure state is **persisted** in the data directory (`trust-proof-lock.json`,
mode 0600, hidden from level-granted commands), so a restart does not clear it.

- **Backoff**: 5 wrong codes in a row lock the confirmation for 60 s, the next
  lockout for 2 min, then 4 min, 8 min, … capped at 1 h. The step resets on a
  success.
- **Daily cap**: 30 wrong codes in a 24 h window lock it until the window ends.
  An agent that retries the moment each lockout ends tries at most 30 codes a day
  (the 7 200 a day of the earlier 60 s reset are gone).
- **The owner is never locked out for good**: a **recovery code is accepted while
  locked**, is spent, lifts the lockout, and never counts as a failure. A TOTP
  code is refused while locked without being verified, and without counting. A
  **wrong code of the recovery shape** (12 characters) is a guess at a recovery
  code: it is refused, **counts toward the daily cap** (not the streak, so no extra
  backoff step), and is journalled (`wrong recovery code while locked`) for the
  first 30 of a window, so a flood cannot fill the journal. A valid recovery code
  still unlocks, whatever the cap. The UI keeps the code field and the actions
  enabled during a lockout (the risk panel and Settings › Trust levels), so a
  recovery code can be typed; it re-reads the lock after a refused code and when
  the lockout ends (`useLockExpiry`).
- **Alert**: the wrong code that starts a lockout writes a `proof_refused` line
  containing `ALERT: repeated failures, the confirmation is locked for N s` to the
  journal. The other refusals of a lockout are not journalled.

Tests: `each_lockout_lasts_twice_as_long_up_to_an_hour`,
`a_daily_cap_bounds_the_guesses_whatever_the_backoff`,
`the_lockout_is_persisted_in_the_data_dir`,
`a_recovery_code_unlocks_and_never_counts_as_a_failure`,
`a_wrong_recovery_code_during_a_lockout_counts_toward_the_daily_cap`,
`a_wrong_recovery_code_during_a_lockout_is_journalled`,
`a_lockout_writes_an_alert_to_the_journal`.
- **No enrolment, the confirmation alone** (decision 7): the PUT raises on
  `acknowledged_risks` without a code; on the bridge channel it answers 403 and
  says where to enrol. **Lowering never needs it** (off the bridge channel): setting a lower
  level, an explicit Standard, and dropping an override that
  does not raise the level. Dropping an override that would fall back to a higher
  instance level is refused with a 403: that is a raise, made with a PUT and a code.
  Dropping a room's or a workflow's row below Full is not refused, but it is a
  raise and asks for the gates (the confirmation, and the code when one is
  enrolled): it lifts the cap that row puts on what the scope opens, now or
  later (the judge, below).
- **A scope write is judged per agent.** A `PUT` or `DELETE` of a scope's level is
  measured before and after (the "after" in a rolled-back transaction,
  `db::trust::with_change`, which stores the row a write without the gates would
  store, so a level below the one in force is judged as the confining row it
  becomes) for every CLI agent, in each context that can decide against the
  scope's rows (the contribution rule, below) — the same for one agent's row.
  - **The contribution rule.** A launch's level is the lowest level among
    its rooms that grant. Only when no room grants does it read its workflow,
    then the instance. Every confining row and every delegating room's cap
    then lowers it.
    - That level never rises unless one scope's part rises. A scope's part is
      what it grants, what it caps, and the cap it passes to the rooms it
      delegated to.
    - So a write is measured on the scope it touches, never on every
      combination of origins. Each kind of context is measured once: no
      other row, each workflow, each room (rooms with the same rows and the
      same lenders count once: a worker room, a run's room, an audit's room
      or an opened room is measured apart from its twin without that lender)
      (`Reach::probes`, `trust::scopes_by_rows`).
    - A room's workers need no probe of their own: a room passes them the
      cap it puts on itself in any origin it sits in, so a worker rises only
      if the room's own origin, read in that context, rises.
    - The instance is measured alone, under each kind of workflow and with
      each kind of room; a workflow, on its own launch and with each kind of
      room. Once no human row grants, a room's rows from the old switch
      decide, so a wider write must be read where those rows sit.
    - What a scope lends is measured on the scope itself. A room caps by its
      rows what it opens or delegates to, a workflow what its runs open (the
      lender chain). The cap each of them lends, as the rooms' walk and each
      agent's walk read it, is compared before and after, whether the scope
      lends anything yet or not, since what it opens later is capped by the
      rows it has then: a cap that rises, or one below Full that goes away, is
      a raise (`trust::lent_caps`). So dropping a room's or a workflow's row
      below Full asks for the gates even where its own level stays the same.
      The probes alone missed this for the rooms of a workflow's runs, which
      no workflow probe names.
    - A write that lowers a granting row (a human's, for an agent's row) is
      never a pin: it pins less than the row already did, even when a lender
      holds the scope below that row.
    - There is no bound and no fallback.
    - `judge_write` asks the question before the gates and again inside the
      write's transaction, so a 409 only comes from a concurrent change.
    - The old switch's rows are judged apart. Turning it off only drops the
      rows that left the agent unconfined and confines under Full. Turning it
      on needs its gates whenever it changes any of the agent's rows.
    - The property test `a_change_never_raises_what_it_was_not_judged_to`
      checks the rule against every origin a launch can form from random
      configurations: six rooms delegating in any direction (cycles
      included), half the agent rows the old switch's, a run room, and a
      palette mode where a worker room and its undelegated twin carry the
      same rows. A level write judged not to raise must raise nothing; a
      deleted room, run or workflow must raise no origin that outlives it,
      and once the run is gone, its room read alone may not rise above what
      the run's launch from that room read. With a second room the run's
      launch can read lower than both rooms alone do afterwards: the
      workflow's granting level let the other room's old-switch row cap it,
      and the copied caps only confine. That origin dies with the run's
      tokens, and both rooms stay under the workflow's cap.
      CI runs its 1500 cases as three tests of 500, each with its own seed
      (`a_change_never_raises_what_it_was_not_judged_to`, `_second_part` and
      `_third_part`), and reads up to two rooms per origin; the ignored
      `a_change_never_raises_what_it_was_not_judged_to_with_three_rooms`
      reads three.
  Measured: the level reach follows, each agent's launch level and the level
  human rows alone give it. Any of them rising is a raise and passes
  `gate_raise`, even when the scope's own level does not rise (a room set at the
  level in force lifts an agent an exception held lower; dropping a room's
  Standard hands an agent back to its instance row or to the old switch). The
  scope `DELETE` then takes the raise fields as an optional body, like the
  per-agent one. A scope pinned at or above the level in force is a raise too
  (Standard and the level it already holds excepted): it would keep that level
  when the owner lowers a wider scope. The write itself runs in one transaction
  that measures again, the level in force and each agent's running launches
  included; one that now raises what the gates were told it would not is rolled
  back with a 409 (`error_code: access_changed`). After it, every agent whose
  launch level dropped has its running turns and runs stopped. Tests:
  `a_scope_put_that_lifts_one_agent_needs_the_code`,
  `a_scope_delete_that_lifts_one_agent_needs_the_code`,
  `a_scope_delete_that_hands_an_agent_back_to_the_old_switch_needs_the_code`,
  `pinning_a_level_at_the_one_in_force_needs_the_code`,
  `a_write_that_raises_without_the_gates_is_rolled_back`,
  `dropping_a_room_level_that_capped_its_worker_rooms_needs_the_code`,
  `a_room_with_hundreds_of_worker_rooms_lowers_freely_and_raises_with_the_code`,
  `past_the_origins_measured_an_instance_lowering_is_free_and_a_raise_is_gated`,
  `past_three_hundred_rooms_the_owners_lowerings_ask_nothing`,
  `past_three_hundred_rooms_dropping_a_level_above_the_instance_asks_nothing`,
  `dropping_a_principals_agent_row_that_held_its_worker_room_needs_the_confirmation`,
  `a_worker_room_read_with_another_room_stays_under_its_principal`,
  `dropping_the_instance_row_over_a_rooms_switch_row_needs_the_confirmation`,
  `a_room_twin_of_a_worker_room_is_measured_apart`,
  `dropping_a_confining_room_read_with_a_worker_rooms_twin_needs_the_confirmation`,
  `a_level_changed_after_the_gates_answers_a_conflict`.
- **A row written without the gates only confines.** A scope's level or an
  agent's row stored by a write that did not pass `gate_raise` (no raise, and no
  `acknowledged_risks` with a code, or with none needed) is stored with
  `grants = 0` (`trust_settings.grants`, `trust_agent_levels.grants`, migration
  307): it resolves to the lower of its own level and what the scope or agent
  would get without it, the old switch included. Only a gated write stores a row
  that grants; Standard always grants (the floor), and lowering a human row that
  granted keeps it granting (it cannot give more than the owner confirmed). Rows
  stored before 307 were the owner's screen writes and keep granting. A gated
  write of the same level upgrades a confining row. A level that only confines
  does not shield its room or workflow when the instance is lowered, and a
  room's level that only confines caps the rooms it delegated to while the
  delegation walk goes on to the rooms that delegated to it. Turning the old
  switch off replaces an agent row that only confines with the switch's
  Standard row where the scope is at Full. The view
  says which rows grant: `setting.grants`, and per agent `row_level` and
  `grants`. Tests: `an_agent_row_written_without_the_gates_follows_a_lowered_instance`,
  `an_agent_row_written_through_the_gates_holds_when_the_instance_drops`,
  `every_row_written_without_the_gates_follows_a_lowered_instance`,
  `a_row_written_without_the_gates_only_confines`,
  `a_row_that_only_confines_holds_the_old_switch`,
  `a_room_that_only_confines_does_not_stop_the_delegation_walk`,
  `a_row_written_without_the_gates_does_not_outlast_the_switch_off`,
  `lowering_a_room_under_an_agent_held_lower_asks_nothing`,
  `an_unmarked_room_delete_does_not_lift_the_room_with_its_workflow`,
  `an_unmarked_room_delete_does_not_lift_the_room_with_another_room`,
  `an_unmarked_room_agent_row_delete_does_not_lift_a_combined_origin`.
- **Refusal codes.** `raise_confirmation_required` (400, no `acknowledged_risks`),
  `vault_unprotected_acknowledgement_required` (400),
  `strong_confirmation_required` (403, code missing, wrong or used),
  `not_enrolled` (403, a code is needed and none is enrolled),
  `confirmation_locked` (429), `enrolment_pending` (409), `access_changed` (409).
  Test: `the_raise_refusals_carry_stable_codes`.
- `db::trust::set_level` / `clear_level` are called by `api/trust.rs` alone (a test
  walks the source), and every handler there that stores a level, a scope's or one
  agent's, passes `gate_raise` first (another source-scan test).
- **One agent's exception (KT-2103).** `PUT|DELETE /api/trust/{instance|rooms/{id}|workflows/{id}}/agents/{agent}`,
  `{agent}` being the serialized agent type (`ClaudeCode`, `Codex`, `GeminiCli`,
  `CopilotCli`, `OpenCode`, `Kiro`, `Vibe`; any other name, the migration marker
  or an HTTP agent, answers 404). The PUT body is the scope's (`level`,
  `acknowledged_risks`, `acknowledged_vault_unprotected`, `proof`); the DELETE
  takes the same fields but `level`, optional. A write is judged as a launch reads
  it (`core::access_launch::level_for`, the old switch included) and against the
  rows a human wrote alone: at or above either, it is a raise and passes the same gates
  as a scope (`gate_raise`: the confirmation, the vault acknowledgement, the code
  when an authenticator is enrolled). Only a row strictly lower than both, a
  Standard row or the human row already stored asks nothing: a row pinned at the
  level in force would keep it when the owner lowers the scope or removes the old
  switch's rows. A DELETE that would let the agent follow a
  higher scope is a raise too (measured in a rolled-back transaction,
  `db::trust::with_change`), and both writes are measured again in their own
  transaction (a 409 when they now raise). A write that lowers stops that agent's running
  turns and runs whose launch level dropped, and only those; when they cannot be
  read again, everything running is stopped. The owner removes a migration row of
  the old switch this way; removing one that left the agent unconfined is a
  lowering. Once the boot migration ran, the switch of Claude Code and Codex
  grants nothing its rows do not (`db::trust::switch_carried`): a removed row
  stays removed though `config.toml` still has the switch on; an install the
  migration has not carried keeps the switch as it was; Codex in a container
  follows the same rule (`codex_container_full_access`). The switch shim writes
  its rows through the same measured write: turning it on raises only with the
  token its gates mint (`SwitchGated`), and turning it off removes only the rows
  that left the agent unconfined, never the Standard ones that confine it. The routes write `trust_agent_levels` with origin `human` and never
  touch Kronn's own protections (they decide confinement only). Tests:
  `an_agent_raise_without_an_authenticator_needs_only_the_confirmation`,
  `an_agent_raise_with_an_authenticator_needs_its_code`,
  `lowering_an_agent_stops_its_running_turns_and_spares_the_others`,
  `removing_a_migration_row_is_a_lowering_that_stops_the_agent`,
  `dropping_an_exception_that_would_raise_the_agent_asks_the_raise_gates`,
  `pinning_an_agent_under_the_old_switch_rows_needs_the_code`,
  `removing_the_migration_row_closes_the_old_switch_too`,
  `turning_the_old_switch_off_keeps_the_rows_that_confine`,
  `the_switch_rows_raise_only_with_its_gates_token`,
  `codex_in_a_container_follows_its_rows_once_the_switch_is_carried`,
  `an_unreadable_enrolment_record_asks_for_the_code`,
  `the_agent_routes_reach_nothing_but_an_agents_level`,
  `an_agent_access_exception_is_written_through_its_routes_behind_the_trust_gate`.
- **Each agent's access in the scope view (KT-2103).** `TrustScopeView.agents`
  lists every CLI agent, read only: `level` (what its launches from this scope
  run under, `level_for`), `source` (`room | workflow | instance | default`, plus
  `source_id` for a room or workflow), `exception`, `migrated` and
  `reach_level` (the scope's own level, which project reach and approvals
  follow), `row_level` and `grants` (this scope's own row for the agent, and
  whether it grants). A `migrated` entry came from the old switch: the screen reads it
  « sans confinement (ancien réglage) », never Accès complet, since it lifts the
  launch's confinement and nothing else. `instance_level_explicit` and
  `migration_rows` (every stored migration row, any scope, with `effective`, the
  level the agent's launches from that scope get now, and `grants`) feed the one-time
  card; choosing the instance level never removes those rows. Test:
  `the_scope_view_lists_each_agents_level_and_where_it_comes_from`.
- **Emergency reset** (nothing inside Kronn can do it for an agent): with host
  access outside Kronn, stop Kronn and delete `trust-proof.json` and
  `trust-proof-lock.json` from the data directory. A level then rises on the
  confirmation alone until a new enrolment (decision 7). Levels
  already set stay.
- **Agent marker (KT-1490)**: a request the MCP bridge marked as an agent's, with no
  bridge token (a host-launched CLI), is the `bridge` channel on the trust routes:
  a code is required on every write, even a lowering, and no secret is handed
  back. The marker is read before `Origin`, which a script can set. Test:
  `an_agent_marked_request_is_the_agent_channel_on_the_trust_routes`.
  [src: file: backend/src/api/trust.rs:103-114#AgentMarker]
- The passkey (WebAuthn) factor of the owner's decision B is **not delivered
  yet**: TOTP and recovery codes only.

## Lowering a level takes back what it granted

Every grant is journalled with the kind and id of the object it approved
(`quick_exec`, `workflow_step` with the step name, `room_scope_grant` with the
room) and stays `active` while that object holds the approval. `set_level`,
`clear_level` and `delete_and_withdraw` call `withdraw`: each active grant is judged by
the level now in force for the room or workflow it came from (`effective` on the
origin the journal stores), and when that level no longer grants it the approval
is removed from the object (a Quick Exec's, a step's, a scope grant is revoked) and
a `withdrawn` line names it in the journal, shown in Settings › Trust levels.
[src: file: backend/src/db/trust.rs:1909-2020#withdraw]

- A grant is judged by its **origin**, not by the scope that first gave it.
  Choosing Standard for a room writes an explicit Standard: a grant the room got
  from the instance is withdrawn with it, an unrelated room keeps its own, and a
  room with its own level keeps its grants when the instance is lowered
  (`lowering_a_room_withdraws_the_grants_it_inherited_from_the_instance`,
  `a_room_with_its_own_level_keeps_its_grants_when_the_instance_goes_down`,
  `revoking_a_room_withdraws_what_it_inherited_from_the_instance`).
- The journal keeps every room of the launch behind a grant (`discussion_ids`, a
  JSON array, migration `281_trust_grant_rooms`). A launch that owns several rooms
  is judged by the lowest of their levels, as at grant time, so lowering any one
  of them withdraws the grant (`lowering_the_non_first_room_of_a_multi_room_grant_withdraws_it`,
  `lowering_the_first_room_of_a_multi_room_grant_withdraws_it`). A row written
  before that column falls back to its single `discussion_id`. The workflow of a
  run is not stored twice: the journal resolves it from the run when it writes the
  grant, and `workflow_id` is what `withdraw` replays. The run itself is kept
  (`workflow_run_id`, migration 306), so lowering the opener of a run takes back
  what its steps were granted.
- An object a human has since re-approved (no `approved_by_trust` mark) is left
  alone. Validations' reach has no object: it ends with the level, per run.
- The journal keeps lines 180 days (`AUDIT_MAX_DAYS`), and caps each class of
  line on its own, so a flood of one class never pushes another out:
  lines that needed the owner's proof or the gates (accepted codes and
  single-use grants, confirmation-only raises, admin-secret steps, gated level
  writes, the boot carry and the old switch turned on) under 50 000
  (`AUDIT_MAX_OWNER`, a disk bound only: confirmation alone passes when no
  authenticator is enrolled); refused codes and lockout alerts under 1 000
  (`AUDIT_MAX_REFUSALS`, bounded by the lockout's daily cap); lines anyone can
  write without the owner's proof (refused grants, no-enrolment refusals, level
  writes and clears that passed no gate, `facts.gated` false) under 1 000
  (`AUDIT_MAX_UNPROVEN`). A lowering asks nothing, so the owner's own lowerings
  and the old switch turned off are kept in that class too. What a level granted, its withdrawals and
  lines written before `facts` under 10 000 (`AUDIT_MAX_ROWS`). A grant that can
  still be withdrawn is never pruned. A level write that changes nothing (same
  level, origin and grant state), the old switch turned on again, or a clear of
  an absent row writes no line.
- Each line also stores what it says as data (`facts`, JSON, migration
  `312_trust_audit_facts`): for a level line who wrote it (`human` with their
  name, `migration` for the boot carry of the old switch, `old_switch` for the
  switch turned after it), the level before (none = inherited), whether the row
  only confines, whether it removed a level; for a proof line its kind (`code`,
  `grant`, `confirmation_only` when no authenticator is enrolled, `admin_secret`
  for an enrolment step), the refusal and lockout, the channel, the route and
  the object. `GET /api/trust/audit` returns them as fields with the `agent`, and
  Settings › Accès par défaut words each line in the reader's language; a line
  written before 312 shows its English `subject` and `detail`. The marker row of
  the boot carry is returned as a `switch_migration` event with no agent, never
  as an agent named `__switch_migration__`: it is a real event, so it stays in
  the journal.
- A development database that ran this branch before its migrations were renumbered
  (`277_trust_levels`, `278_trust_withdraw`, `279_trust_proof_events`) keeps its
  receipts: `RENAMED_MIGRATIONS` maps them to 278, 279 and 280, so nothing replays
  (`trust_migrations_renumbered_after_a_dev_run_are_not_replayed`). `281` and `282`
  were added after the renumbering and never carried another number: they need no
  entry.
- Lines approved by the unreleased build that preceded migration 279 carry no mark
  and no object: they stay approved, unconfined. That build never shipped.

### Granting, saving and revoking are one unit

A gate that approves an object does not journal first and write later.
`db::trust::grant_and_write` consults the level, journals the grant and runs the
object's write in **one transaction on the one database connection** (every
`with_conn` closure holds its mutex), and `set_level` / `clear_level` take the
same connection. A lowering therefore comes either first (the level no longer
grants: nothing is approved, the save is refused with "the trust level changed
while the Quick Exec was being saved") or after (the grant is active, so it is
found and withdrawn). Quick Exec create, update and import
(`quick_execs::store_quick_exec`) read the level once to validate the line as
approved, then grant and write together. The workflow path
(`approve_exec_steps_by_trust`) grants and writes on the workflow **as stored
now**, so an edit made since the response was built is not overwritten by an older
copy. Room scope grants already run inside one closure.

**Retaining an approval is part of the same unit.** An update of an unchanged
line (Quick Exec) or step (workflow) copies the level's approval and `by trust`
mark from the row it read before the save. That copy can be stale: the owner may
have lowered the level, withdrawing the approval, in between. So the write
re-reads the row on the write connection first
(`quick_execs::keep_only_a_live_trust_approval`,
`workflows::keep_only_live_trust_marks`): a mark the stored row no longer carries
(or whose line changed) is dropped, never written back, and a human's own approval
of that very line, given since, is kept. The response shows what was stored. Tests:
`an_unchanged_line_save_interrupted_by_a_revoke_does_not_restore_the_approval`,
`an_unchanged_line_save_keeps_a_live_level_approval_and_its_grant`,
`a_stale_level_mark_does_not_erase_a_humans_approval_given_since`,
`a_workflow_save_interrupted_by_a_revoke_does_not_restore_the_approval`.

Other tests:
`a_level_lowered_between_the_check_and_the_save_stores_no_approval`,
`a_level_lowered_right_after_the_save_withdraws_the_approval_it_gave`,
`racing_saves_and_a_lowering_never_leave_an_approval_behind`,
`a_level_approval_of_exec_steps_does_not_overwrite_a_concurrent_edit`,
`a_grant_is_refused_and_nothing_written_when_the_level_no_longer_grants_it`,
`a_failed_write_rolls_the_grant_back_with_it`.

## Gates fail closed

A gate calls `db::trust::grant`, which resolves the level, checks the policy and
writes the journal line in one call. (A host with no sandbox does not stop a
level: see "Protect the Kronn vault from agents".) An unreadable setting is an
error and the gate asks as before. A hard refusal (a value in program text, an
option or a program name) is never an approval, so no level lifts it.

## Never covered

`NeverCovered` lists what no level touches. None of these gates reads a trust
level, and a test (`the_gates_that_hold_the_exclusions_never_read_a_trust_level`)
fails if one starts to:

- Kronn's own secrets (the bridge strips `token_override`; secret stores) and the
  data directory itself, which the sandbox closes to every command a level
  approves (`every_secret_kronn_keeps_is_inside_what_the_sandbox_hides`). Secrets
  are never sent to a model. The credentials of other tools (`~/.aws`, `gh`) are
  **not** covered: the raise confirmation says so;
- changing a trust setting without the owner's code: no trust route is on the
  bridge list (`trust_levels_are_human_only`), a bridge token reaches a write only
  with a valid code, a change is a destructive request (`is_destructive`) and a
  raise needs the proof on every channel;
- delete confirmations (`DELETE` stays destructive);
- a P2P peer: federation and discussion portability never read trust.

## UI

`AccessLevelControl` (`components/AccessLevel.tsx`: Settings › Accès par
défaut, the setup wizard, the workflow wizard, and the « Accès » panel a room or
a workflow opens from its header chip) sets a scope's level and each agent's
exception. A write the server measures as a raise opens `AccessRaiseDialog`: what
the level changes, each effect with its risk and « not enforced yet » when it has
no gate; then, each folded under its title, what stays reachable, what the OS
sandbox keeps closed (Kronn's data, the container and VM runtimes) and what no
level approves (KT-2314); the missing vault protection; and the code when an
authenticator is enrolled, or a link to enrol one. While the vault is unprotected
(no sandbox, or the setting off) the dialog shows no closed list and drops the
never items that rest on the sandbox (Kronn's secrets, the code only the owner
holds): its warning says the authenticator seed and the container runtimes are
reachable too. A reset that raises an agent names no level and shows none of
these lists. `TrustProofSection` (its own card, Settings ›
Authenticator, `/config#settings-authenticator`, between the recovery phrase and
the trust levels: enrolment in numbered steps with the admin secret path, recovery
codes, replace, disable). Every card whose key starts with `kronn-elevation-`
(Kronn's or an agent's) renders a line naming the global setting with a link to
`/config#settings-trust`.

## Limits

- **Agent processes are confined (KT-1495), a terminal CLI is not.** The agent
  CLIs Kronn launches (Claude's Bash, Codex) run without Kronn's data folder, like
  what a level approves, so they cannot read `encryption_key` or
  `trust-proof.json` to mint codes. A CLI the owner starts in their own terminal
  is not launched by Kronn and runs with the owner's rights: the Authenticator card
  says so and asks to enrol early (KT-1534).
- The Docker daemon is root and cannot be confined: Kronn closes its own data to
  the command and refuses a volume that names it. Each source is expanded the way
  a shell would (`~`, `$HOME`, `${VAR}`), a relative one (`./link-to-data`) is
  joined to the validation's own directory, and each is compared as written, with
  `.`/`..` folded and with its symlinks resolved. The short flag glued to its
  value is read too (`-v/Users/x/.kronn:/c`, `-v~/.kronn:/c`), and so is a group of
  short flags (`-itv/Users/x/.kronn:/c`, `-dv~/.kronn:/c`: every suffix after the
  leading letters is a source), as are
  `--volume=…` and `--mount type=bind,source=…` (`unglue_short_flag`). That cannot cover a compose file
  or an image that mounts the directory, **nor a script a level approved that calls
  `docker` itself** (the guard reads the argv of the validation command, not what
  a script it runs does). Tests:
  `a_docker_volume_written_with_a_tilde_a_variable_or_a_relative_link_is_caught`,
  `a_docker_volume_that_reaches_the_data_dir_through_a_symlink_is_caught`,
  `a_docker_argument_that_names_the_data_dir_or_a_parent_is_caught` (glued forms),
  `a_docker_volume_glued_to_a_group_of_short_flags_is_caught`. This guard only
  matters where Docker is open to a level's validation: the project's « Docker
  for the validations a trust level runs » setting, off by default, or a human
  who opened it. Elsewhere the runtime sockets are closed (KT-2295), so neither a
  script nor a compose file reaches the daemon.
- On macOS the encryption key also has a keychain copy; the sandbox does not
  block the keychain (it would break `gh`), the OS asks for approval instead.
- With the vault protection unavailable or off, a level-granted command can read
  the data directory. The human-only routes still need the TOTP code, but the
  encryption key and `trust-proof.json` are then readable by that command: the
  raise confirmation says so and the raise asks to acknowledge it.
- A code given to an agent is good for one action; the agent (or anyone watching
  the CLI) sees it, which is why it is single use and the 30 s window is short.
- The Seatbelt profile is compiled with the OS in tests but applied for real only
  where a sandbox can be nested (a local macOS shell, Linux CI). To run the
  real-sandbox tests on a host:
  `cd backend && cargo nextest run --lib -E 'test(/trust_sandbox|exec_step_trust/)'`
