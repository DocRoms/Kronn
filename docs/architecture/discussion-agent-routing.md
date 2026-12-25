# Discussion agent routing

> Identity & addressing reference: `docs/architecture/agent-identities.md`
> (every addressable identity, its exact alias, wake/awareness/reply/reload
> behaviour — KT-211).

Kronn routes human turns to durable **identities**, not provider names. Three
responders may all be Codex without being interchangeable:

- `discussion_agent`: the agent configured for the discussion (a target naming
  another agent is refused; another agent is addressed with `agent`);
- `agent`: a native punctual agent invoked for this turn only;
- `cli`: one exact joined CLI session, identified by its session row.

`message_targets` preserves those identities in textual order.
`messages.target_agent` and `target_agents` remain compatibility projections
for older clients and peers.
[src: file: backend/src/models/discussions.rs:839-865#MessageTargetKind]
[src: file: backend/src/db/sql/099_typed_message_targets.sql:1-37#message_targets]

The composer parses prose once and submits the typed target list. The backend
validates that every CLI session belongs to the discussion before accepting
the message; it never reparses Markdown to guess an owner.
[src: file: frontend/src/lib/messageTargets.ts:182-215#positionedTargetsFromComposerText]
[src: file: backend/src/api/discussions/messaging.rs:197-331#canonical_targets]

## Human turn (UI): complete target matrix

| Explicit mentions | Composer/API result | Reply owners |
|---|---|---|
| None | `targets=[]` | Only the configured discussion agent answers. Joined CLIs do not suppress or duplicate it. |
| Configured agent mention | One `discussion_agent` target | The configured discussion agent answers. |
| Other installed agent mention | One `agent` target | One durable native one-shot is created for that agent. |
| Joined CLI mention | One `cli` target with `cli_session_id` | That exact CLI session owns the reply, even when another CLI or native agent has the same provider type. |
| Several usable mentions | Ordered, deduplicated typed list | Each identity independently owns one reply; no unlisted third answer and no automatic synthesis. |
| `@all` | `target_all=true` | Expands to the active configured agent, previously addressed punctual agents, and every non-left joined CLI already visible in the discussion. A configured agent disabled by `no_agent` is excluded. It never means every installed agent. |
| Same mention repeated | One target at its first text position | One reply obligation, never one per textual occurrence. |
| Disabled/unavailable agent mentioned in the UI | Not offered by autocomplete | It remains prose and follows the zero-target route. A direct API client may still submit an explicit typed target. |
[src: file: frontend/src/lib/messageTargets.ts:26-125#composerMentions]
[src: file: backend/src/api/discussions/messaging.rs:197-331#canonical_targets]

Mentions inside inline code or fenced code are examples, not dispatch requests.
This is the supported escape hatch when a human or agent needs to discuss the
syntax itself (write `` `@codex` `` rather than a live mention). The UI composer
and MCP bridge apply the same exemption before resolving targets.
[src: file: frontend/src/lib/messageTargets.ts:137-153#proseOnly]
[src: file: backend/scripts/disc-introspection-mcp.py:5389-5400#_structured_message_targets]

| Room mode | Target state | Result |
|---|---|---|
| Native enabled | No target or `discussion_agent` | One native principal job. |
| Native enabled | `agent` | One native job with that punctual override. Runtime unavailability keeps the durable obligation retryable; it is never reassigned by provider-name coincidence. |
| Any mode | `cli` | No local process; the exact joined session receives the User turn through `disc_wait_for_peer`. |
| Native enabled | Mixed identities | Native identities become durable jobs; CLI identities receive their own copy. |
| Native disabled (`no_agent`) | Untargeted | No native process; joined CLIs retain the autonomous-room broadcast behaviour. |
| Native disabled (`no_agent`) | Native identity | No local process starts. |
[src: file: backend/src/api/discussions/routing.rs:20-40#route_human_turn]
[src: file: backend/src/api/discussions/messaging.rs:79-127#NativeDispatchTarget]

The room mode is an explicit persisted operator choice. Disabling the native
discussion agent sets `discussions.no_agent` without pausing, removing, or
hiding joined peers. The mode switch retires pending native dispatches in the
same transaction, and the dispatcher's final claim also checks that native
mode is still enabled.
[src: file: backend/src/db/discussions.rs:1218-1237#set_disc_no_agent_within_tx]
[src: file: backend/src/db/agent_dispatch.rs:1126-1214#claim_with_limits]
[src: file: backend/src/db/agent_dispatch.rs:1418-1436#mark_agent_started]

Current bridges send their durable session id on every wait (resolved by
session id alone when the provider is unknown). Waking and seeing are separate
concerns for those callers. A session is WOKEN only by a turn whose exact
`cli` target matches it, or by an untargeted human turn in a room whose joined
CLIs are the designated responders (no native agent). Everything else —
untargeted User and Agent traffic, turns addressed to another responder —
never wakes it: it accumulates and attaches to its next legitimate wake as
bounded `awareness: true` context (at most 20 per wake, overflow counted in
`awareness_omitted` and re-attached later). `@` therefore picks who answers;
it never makes a turn invisible to the other participants, and a quiet or
awareness-only window does not make the bridge return on its own. Legacy
bridges without a session id retain the old room-visible projection during
rolling upgrades. Host runtimes can still impose their own wake semantics:
Claude Code 2.x backgrounds a tool call at 120 seconds and exposes a
model-visible task notification. That notification is not permission to stack
a second wait while the first is active. The bridge serves one request at a
time, so any other Kronn call ends that wait; the call's result carries
`wait_preempted` and the agent must re-arm. True zero-turn silence on such a
host needs an out-of-band push capability.
[src: file: backend/src/api/disc_invite.rs:1807-1876#addressed_to_caller]
[src: file: backend/src/api/disc_invite.rs:1232-1236#AWARENESS_MAX_MESSAGES]
[src: file: backend/scripts/disc-introspection-mcp.py:7667-7698#_WAIT_PREEMPTED_NOTICE]
[src: file: backend/scripts/disc-introspection-mcp.py:13162-13169#_with_wait_preempted@use]

Awareness delivery follows a scan / offer / ack contract with two durable
per-session cursors. When a wake response attaches a batch, the server
persists the OFFER high-water mark (`awareness_offered_upto`, migration 106).
The bridge stages that value when a wait emits it (a ride-along on another
tool's result stages nothing), commits it on the model's next tool
call, and echoes it back as `ack_awareness_upto`; only then does the acked
cursor (`user_catchup_cursor`) advance, clamped to the offer — so a cancelled
call, a bridge crash, an oversized or racing ack can only cause a bounded
replay, never a skipped turn. Message revision events ride the same backlog.
New and migrated sessions start both cursors at the room's current tip.
[src: file: backend/src/db/sql/105_user_turn_catchup.sql:12-23#user_catchup_cursor]
[src: file: backend/src/db/sql/106_awareness_offered_cursor.sql:1-11#awareness_offered_upto]
[src: file: backend/src/api/disc_invite.rs:1520-1548#ack_awareness_upto]
[src: file: backend/scripts/disc-introspection-mcp.py:3530-3539#_PENDING_AWARENESS_ACK_BY_DISC]
[src: file: backend/scripts/disc-introspection-mcp.py:4041-4058#_ack_pending_read_cursors]
[src: file: backend/scripts/disc-introspection-mcp.py:4083-4095#_stage_awareness_ack]
[src: file: backend/src/db/discussion_sessions.rs:455-489#create_session]

## Queue, restart, and edit/resend

| Situation | Contract |
|---|---|
| User sends while a response is streaming | The UI queue keeps each follow-up as its own durable entry with its own targets, stored before it is accepted, and sends the entries one at a time; a failed send retries the same id. |
| Several local targets | Every job commits with the human message. The first is claimed for the active SSE stream; later jobs remain Pending and drain sequentially. |
| Backend restart after acceptance | Running jobs return to the durable queue and Pending jobs remain present; the per-message/per-target dedupe key prevents duplicate obligations. |
| A sibling answers first, then a restart | The recovered job is kept. Recovery supersedes a job whose turn the room has moved past, and a sibling's reply to the **same** trigger is not the room moving on — it is the turn being served. Comparing against the trigger message, rather than against any newer message, is what tells those apart. |
| HTTP retry with the same `client_message_id` | The existing human message is returned as a duplicate and no additional target job is created. |
| Edit/resend while a response is active | Rejected with `DispatchInProgress`; the current obligation is not mutated underneath a runner. |
| Successful edit/resend | Replaces the message's target list atomically with the content revision and creates at most one new durable job per absent listed target. |
| Federation/catch-up | The ordered target list travels with live messages and revision events. A frame from an older peer that carries only `target_agents` is read as plain `agent` targets, and the stored `target_agent` is the first target. |
[src: file: frontend/src/hooks/useMessageQueue.ts:13-26#QueuedMessage]
[src: file: frontend/src/hooks/useMessageQueue.ts:162-258#processingDiscsRef@use]
[src: file: frontend/src/hooks/useMessageQueue.ts:260-280#enqueue]
[src: file: backend/src/db/discussions.rs:1637-1657#insert_user_message_with_dispatches]
[src: file: backend/src/db/agent_dispatch.rs:1231-1405#recover_after_restart]
[src: file: backend/src/db/discussions.rs:4050-4052#DispatchInProgress]
[src: file: backend/src/api/discussions/messaging.rs:1381-1389#DispatchInProgress]
[src: file: backend/src/db/discussions.rs:4302-4557#revise_message_with_dispatch]
[src: file: backend/src/api/federation.rs:16-73#federate_message]
[src: file: backend/src/api/federation.rs:332-377#federate_message_revision]
[src: file: backend/src/api/ws.rs:1980-1988#resolved_targets]
[src: file: backend/src/api/ws.rs:1581#target_agent]

New-discussion aliases follow the same independent fan-out contract. Creation
persists the initial typed targets and keeps every native target visible as a
room participant; the subsequent `/run` call materializes one durable dispatch
per native identity. It does **not** call the orchestration endpoint, add debate
framing, or append a synthesis. Because those jobs drain sequentially inside
one discussion, each later runner receives a bounded prompt containing the
shared trigger plus any direct sibling replies already completed for that same
turn. This lets it complement or answer a concrete peer request without an
extra dispatch. Later human turns and unrelated handoff branches remain hidden.
Agent-to-agent handoffs remain governed separately by the opt-in collaboration
setting below.
Within the same root user turn, an agent already named in the user's target list
or admitted by an earlier handoff is considered scheduled: sibling replies are
told not to wait for or relaunch it, and the persistence boundary rejects any
redundant handoff. Natural `@alias` references in generated prose are inert. A
new native dispatch requires the explicit hidden
`<!-- kronn:handoff @alias -->` marker described in the collaboration prompt;
Kronn removes that marker before persistence. When a joined CLI of that
provider wrote the answered turn, or is the only one joined and the provider is
not the room's agent, the alias (marker or prose) wakes that CLI instead and
spawns nothing (KT-1201, `agent-identities.md` §2). An agent not scheduled yet can
still be delegated a concrete follow-up under the normal collaboration limits.

The UI makes this contract visible (KT-1109). A turn naming several agents is
labelled as a parallel launch in the composer and on the sent message. When
the first named agent is told to delegate to the others, the composer asks
before sending: "orchestrate" sends `attach_agents` (participants only, no
dispatch) and then addresses the first agent alone, so its handoff markers can
reach the others; "parallel" keeps the fan-out above. A native reply's prose
mention that launched nobody is annotated with its reason (already scheduled
on the root turn, or no marker), computed from `message_targets`.
[src: file: frontend/src/lib/agentDelegation.ts:62-149#detectDelegation]
[src: file: backend/src/db/discussions.rs:2091-2135#native_agents_scheduled_for_root_turn]
[src: file: backend/src/api/discussions/crud.rs:722-734#initial_participants]
[src: file: backend/src/api/discussions/messaging.rs:121-164#enqueue_dispatches_for_trigger]
[src: file: backend/src/api/discussions/crud.rs:1249-1253#attach_discussion_participants]
[src: file: backend/src/api/discussions/streaming.rs:3002-3114#independent_sibling_notice]
[src: file: backend/src/api/discussions/streaming.rs:2897-2952#discussion_at_dispatch_trigger]
[src: file: backend/src/api/discussions/streaming.rs:2955-2990#thread_under_trigger]
[src: file: backend/src/db/discussions.rs:2353-2377#already_scheduled]

## Joined agent turn (MCP)

A live MCP `disc_append` carries the same ordered `targets` model as the human
composer. The bridge resolves canonical native mentions (`@codex`) separately
from exact joined aliases (`@codex-cli`, `@codex-cli-2`, …) using the
discussion's participant order. Several mentions fan out once per durable
identity. The legacy single `target_agent` field remains accepted during
rolling upgrades, with its historical provider-level semantics.
[src: file: backend/scripts/disc-introspection-mcp.py:5389-5475#_structured_message_targets]
[src: file: backend/src/api/disc_source.rs:471-491#legacy_requested_target]

For each native identity, the message and its dispatch obligation commit in one
transaction. Exact CLI identities create no local runner: the addressed session
receives the Agent turn through its next poll, while every unrelated CLI skips
it and advances its cursor. Bulk imports, historical appends, duplicates and
appends without a live JOIN session never start a runner.
[src: file: backend/src/db/discussions.rs:1876-1939#insert_message_with_targets_and_dispatches_within_tx]
[src: file: backend/src/api/disc_invite.rs:1791-1810#addressed_to_caller]

Every verified live MCP append also records its exact author session in
`message_cli_authors`. This is local routing provenance, not portable transcript
data: imports and federated messages never acquire a local CLI identity. When a
later live peer uses `reply_to_message_id` without an explicit target, Kronn
routes the reply to that exact author session. Explicit typed or legacy targets
still win. A native agent's reply to such a message defaults to the same exact
session unless it names someone else, and delivery treats an untargeted agent
reply to a session's own message as addressed to it (KT-1201). This lets two Codex CLIs answer one another without waking the native
Codex agent or filtering the sibling as “self”; only the author session excludes
its own append. An untargeted message from the native Codex agent remains a real
peer turn for a Codex CLI — provider equality alone is never treated as
self-authorship. Messages written before this provenance existed may be replayed
once when an old cursor is restored because Kronn cannot safely guess which
historical CLI wrote them. `disc_wait_for_peer` and `disc_get_message` expose
the identity as `reply_target` so agents can inspect the decision without
loading session tables.
[src: file: backend/src/db/sql/100_message_cli_authors.sql:1-14#message_cli_authors]
[src: file: backend/src/api/disc_source.rs:488-521#author_cli_session_id] [src: file: backend/src/api/disc_source.rs:575-602#message_cli_author_target]
[src: file: backend/src/api/disc_invite.rs:1784-1842#reply_target]
[src: file: backend/src/api/disc_invite.rs:2256-2276#addressed_to_session]
[src: file: backend/src/api/disc_introspection.rs:85-88#reply_target] [src: file: backend/src/api/disc_introspection.rs:565-578#reply_target]

A joined CLI or a workflow Agent step posting a report without a recipient
does not start a native turn. Human messages retain the usual room default.
Use an explicit mention to hand work back. The bridge distinguishes a native
`@opencode` from the exact joined `@opencode-cli` session. A reply to a CLI
author keeps its exact address. Legacy `target_agent` still checks presence.
A failed lookup cannot start the native runner.
[src: file: backend/src/api/discussions/routing.rs:41-54#route_joined_peer_turn]
[src: file: backend/src/api/disc_source.rs:777-814#route_joined_peer_turn]
[src: file: backend/src/db/discussion_sessions.rs:201-214#cli_trigger_stem]

### A burst of wake-ups is one turn (KT-1539)

A job is one *turn*, and a turn reads the whole room when it runs. Jobs of one
room run one after the other, so every live peer append used to queue its own
job and the room's agent answered each in turn: near-identical replies about a
minute apart. `enqueue_coalescing_peer_wake` now folds a peer wake-up
(`peer:` dedupe key, no chain, batch or group) into a `Pending` one already
waiting for the same responder (same `agent_override` and connection): nothing
is lost, because the waiting turn sees every message posted before it is
claimed. A `Running` turn is never reused, so the events of its window queue
exactly one follow-up, and the rest fold into that one. Jobs under any other
dedupe key (execution workers, resume completions, human turns, question
answers) are neither absorbed nor absorbing. Server-authored orchestration
events post with zero dispatch; they do not queue a turn. One exception
(KT-2507): when a worker delivers and the review request is addressed to the
room's own agent, Kronn queues that agent's review turn. The rules are the ones
of a review resumed after a restart. There is one turn per execution attempt,
and one waiting turn per room, which reads every request posted before it
starts. A delivery after that turn has started queues the next one. A pinned
CLI principal is woken through its session, a delegation step reviews on its
own resume, and a review held by a decision card waits for the card.
[src: file: backend/src/db/agent_dispatch.rs:396-463#enqueue_coalescing_peer_wake]
[src: file: backend/src/db/discussions.rs:1876-1939#insert_message_with_targets_and_dispatches_within_tx]

## When a start is refused

A dispatch that never reaches the agent is settled as a refused preflight, and the
reason it was refused is persisted on the job (`agent_dispatch_jobs.last_error`) and
shown in the room. That is recent: until 0.13.0 both code paths that settle a refusal
reported the same nine words, "agent execution preflight failed", for every condition
but two — a missing project path, an endpoint that no longer resolves, a connection
that no longer matches the target, a model the catalogue refuses. Kronn knew which one
and replaced it with a sentence nobody can act on. Mentioning three agents and watching
two disappear twenty seconds later left no trace anywhere; the cause could only be read
out of the database.

Two distinctions the reason must not blur, and does not:

- **Refused is not unavailable.** A settled refusal and a retryable outage
  (`RuntimeUnavailable`) remain different outcomes with different handling. Carrying the
  diagnosis never depended on merging them.
- **The tracked path is the one a room goes through.** It settles a durable dispatch
  job, so its text is what lands in `last_error` and in the transcript. A fix applied to
  the untracked path alone changes nothing a room user sees — which is exactly how the
  second producer of the generic string survived the first fix. `strings` on the built
  binary, not a source grep, is what proved a second one existed.
[src: file: backend/src/api/discussions/streaming.rs:1763-1808#AgentExecutionOutcome@use] [src: file: backend/src/api/discussions/streaming.rs:2127-2143#finish_tracked_preflight]

## Exact model of a discussion (KT-1993)

A discussion can pin one exact model id (the picker's "Custom" choice) instead of
the model its tier maps to.

- **Where it is stored.** `discussions.model`, nullable. It is set at creation by
  `CreateDiscussionRequest.model`, or inherited from the Quick Prompt that launched
  the discussion, where an explicit request model wins.
  [src: file: backend/src/models/discussions.rs:252] [src: file: backend/src/api/discussions/crud.rs:448] [src: file: backend/src/api/discussions/crud.rs:470]
- **Run time.** It wins over the tier. Two cases drop it: a per-message tier override
  drops it for that turn, and a fallback pin replaces it with the link's own model.
  The choice is `turn_exact_model`, called once per turn.
  [src: file: backend/src/api/discussions/streaming.rs:2251] [src: file: backend/src/api/discussions/streaming.rs:3127]
  The id reaches the CLI as the token after `--model`.
  [src: file: backend/src/agents/runner.rs:14542]
- **Update field, three states** (as `connection_id`): absent keeps the stored model,
  `null` clears it so the tier applies again, a string sets it. The field is applied
  last in the update transaction, so a model sent with an agent change wins over that
  change's clear. [src: file: backend/src/models/discussions.rs:714] [src: file: backend/src/api/discussions/crud.rs:921] [src: file: backend/src/api/discussions/crud.rs:1071]
- **Clearing rules**, enforced by the server when no model is sent: a change of agent
  clears it, a change of connection clears it, and a `tier` in the request clears it
  even when the tier is the same one. The first two are SQL `CASE` expressions that
  fire only on a real change.
  [src: file: backend/src/db/discussions.rs:1210] [src: file: backend/src/db/discussions.rs:1242] [src: file: backend/src/api/discussions/crud.rs:1079]
- **Validation** (`normalize_exact_model`): trimmed, not empty, one line of at most
  256 characters (`MAX_MODEL_ID_CHARS`), and not starting with `-`, because the CLI
  would read a leading dash as an option. Inner spaces are kept: each id is one argv
  token, not a shell line. A refused id returns an error and writes nothing.
  [src: file: backend/src/models/setup.rs:2039] [src: file: backend/src/models/setup.rs:2071]
- **Every stored model id, and the runner as a last check (KT-1998).** The same rule,
  with the same 256-character limit as the manual catalogue, applies wherever a model id
  is saved: Quick Prompt `agent_settings.model` (create, update, JSON import, bundle,
  Artifact import, repository resource sync, a workflow import's bundled prompts);
  workflow steps, shadow and merge agents, delegated workers and the Decide model
  (create, update, step patch, import, bundle); a launch's `step_agents` choice, before
  the run row exists; tier slots; the six model slots of an HTTP connection; agent and
  connection fallback links; the worker and reviewer models of a task execution and a
  campaign; the manual catalogue. A save that stores the text as given
  (`check_model_id`) judges that raw text: a control character anywhere or a length
  over the limit is refused; plain spaces around the id are tolerated. A blank optional
  slot still means "no model". A database restore (`do_import_db`) is not checked: its
  rows, like rows saved before the rule and hand-edited config, rely on the runner.
  `launch_model_flag` resolves the model every CLI route (native ACP, adapted ACP,
  direct CLI) receives and refuses one that starts with `-` or holds a control
  character, naming the value and where it comes from (the run's pin, a tier slot of
  the settings, the catalogue); no other model is substituted. HTTP agents send the
  model in a JSON body, not on a command line.
  [src: file: backend/src/models/setup.rs:1819] [src: file: backend/src/models/setup.rs:1848] [src: file: backend/src/models/setup.rs:1858] [src: file: backend/src/api/workflows.rs:463] [src: file: backend/src/db/orchestration.rs:1293] [src: file: backend/src/api/setup.rs:2707] [src: file: backend/src/agents/runner.rs:3861] [src: file: backend/src/agents/runner.rs:3921] [src: file: backend/src/agents/runner.rs:4789]
- **Unknown ids** are accepted. At launch `preflight_resolve` passes an id absent from
  the catalogue through unchanged. Only an id that disappeared from the live catalogue
  is replaced by a same-agent model or refused. OpenCode can reach several
  providers. Automatic replacements, including resolved aliases and tier
  defaults, must keep the same provider prefix in `provider/model`. If no
  eligible model is available, choose a replacement before retrying.
  [src: file: backend/src/core/model_catalog/mod.rs:933-946#same_provider]
  [src: file: backend/src/core/model_catalog/mod.rs:948-966#live_replacement_for_entry]
  [src: file: backend/src/core/model_catalog/mod.rs:987-1020#tier_replacement_for_entry]
  [src: file: backend/src/core/model_catalog/mod.rs:1420-1496#ModelDisappearedNoReplacement]

## Persistence and interruption

- `message_targets` records every intended addressee kind, agent type,
  optional exact CLI session and optional per-turn reasoning tier in order.
  New-discussion `@alias` routing is persisted on the initial user message
  before its independent dispatches start, so every responder resolves its own tier;
  targets without an override inherit the discussion tier.
  [src: file: backend/src/api/discussions/crud.rs:840-887#replace_message_targets]
  [src: file: backend/src/api/discussions/runtime.rs:1272-1291#dispatch_target_tier]
- `message_cli_authors` records the exact local CLI author for verified live MCP
  appends, enabling deterministic `reply_to` routing across same-provider peers.
- `messages.target_agent` remains the first-target compatibility projection.
- `agent_dispatch_jobs.agent_override_json` records the native one-shot for
  one target. Dedupe keys include the message (or revision) and target agent.
- A backend restart resets a claimed durable job to pending for the boot drain.
- A watchdog timeout is a completed failed attempt, not a restart. Its message
  names the elapsed deadline and offers an explicit retry.
[src: file: backend/src/db/discussions.rs:1820-1863#insert_message_with_targeted_dispatch]
  [src: file: backend/src/api/discussions/messaging.rs:121-164#enqueue_dispatches_for_trigger]
[src: file: backend/src/db/agent_dispatch.rs:1231-1405#recover_after_restart]
[src: file: backend/src/api/discussions/streaming.rs:783-799#timeout_notice]

The pure zero/single-target decision table remains in
`backend/src/api/discussions/routing.rs`. The HTTP adapter applies it once per
explicit target, and the MCP adapter now applies the same policy once per typed
target.
