# MCP context — kronn-internal

**Server:** `kronn-internal` (Python stdio bridge — `backend/scripts/disc-introspection-mcp.py`)
**Source:** This repo. Auto-injected by Kronn into every supported CLI's MCP config (`.mcp.json`, `~/.codex/config.toml`, `.gemini/settings.json`, `.kiro/settings/mcp.json`, `.vibe/config.toml`).
**Auth:** stdio itself is unauthenticated (local pipe), but the bridge authenticates to the Kronn backend over `KRONN_BACKEND_URL` (default `http://127.0.0.1:3140`). A Kronn-launched agent receives a **bridge token** in `KRONN_BRIDGE_TOKEN`: minted per launch, in memory only, bound to that launch's discussion (or task execution, or workflow run) and its project, revoked when the launch ends and lost on backend restart. The bridge sends it as `Authorization: Bearer`; it opens only the routes the bridge calls (`BRIDGE_ROUTES`), only for resources in its scope, and never a secret-class route. The agent never holds Kronn's admin token. A host session outside Kronn may still export `KRONN_AUTH_TOKEN` in its own shell; the bridge falls back to it. A loopback request without any token keeps the local-trust bypass (the per-action human proof is deferred to 0.15). Raising a trust level is the exception: it needs a TOTP proof even from loopback (`docs/architecture/trust-levels.md`). `[src: file: backend/src/core/bridge_token.rs#BRIDGE_ROUTES]` `[src: file: backend/scripts/disc-introspection-mcp.py#_bearer_token]`

## Human arbitration cards

A blocking human decision must use a `kronn-question` fence in an Agent/main
message sent with `disc_append`, never prose alone. First call
`disc_question_list({})` to avoid asking for an existing decision twice. Read
`tool_manual({tool: "disc_question_list"})` for field limits. Example:

````markdown
```kronn-question
{"version":1,"key":"quota-policy","question":"How should a depleted provider be re-enabled?","context":"This decision blocks only KT-593.","options":[{"id":"manual","label":"Explicit re-enable"},{"id":"expiry","label":"Expiry policy"}],"recommended_option_ids":["manual"],"task_ref":"KT-593"}
```
````

`version` must be the JSON **number** `1`. The string `"1"` is invalid: do not
copy the version type from delivery/review manifests, which use a different
protocol. The example above is complete and valid, including the closed fence.

After `disc_append`, call `disc_question_list({key: "quota-policy"})` with the
exact published key and verify that a row exists. A successful message write
receipt does not prove that its question was accepted. If absent, check the
fence and JSON field types, then republish the corrected payload with the same
key. An absent row is neither a pending nor an answered decision, and never
permits execution of the affected lot.

**Where agents learn the card (KT-1329).** Claude Code truncates MCP
`instructions` at 2,048 characters, so the card bullet
(`HUMAN_DECISION_CARD_BULLET`) is self-contained and sits right after the intro
line; on a first session a compact FIRST CONTACT line (pointing to `kronn_intro`) follows it. A `--step-tools` session receives it only
when it declares `disc_append`. A spawned task worker has no way to post a card
and is told to hand the blocker to its principal. The card is also named in the
`disc_append` description, the `disc_join` next steps, the native discussion
prompt and the project `docs/AGENTS.md` template. The Python test
`test_decision_card_survives_the_2048_char_client_cut` pins the cut.
`[src: file: backend/scripts/disc-introspection-mcp.py:11929-11936#HUMAN_DECISION_CARD_BULLET]`

The stable `key` is unique within the room. Repeating it preserves one immutable
card, not a second card or a silent change behind an already-open human form.
Use a new key for a genuinely different question. Valid closed fences are
ingested atomically with the source message; malformed, nested example, user
and note fences do not create a card. `version`, `key`, and `question` are
required; choices, context, recommendations, multiple selection and task
reference are optional. Free-text answers are always available. A recommendation
is not a preselected answer or consent.

A question authored by a workflow Agent step may also declare
`"resume":{"workflow_id":"<workflow id>","variables":{"name":"value"}}`.
Answering or declining such a question starts that workflow once; commenting
does not resolve the question and does not start it. The declaration accepts at
most 16 variables. Workflow ids are non-empty and at most 128 characters;
variable names are 1–64 ASCII letters, digits, `_`, `-`, or `.`, and each value
is a control-free string of at most 8,000 characters.
`[src: file: backend/src/db/discussion_questions.rs#valid_resume_variable] [src: file: backend/src/db/discussion_questions.rs#nonempty_bounded]`
`[src: file: backend/src/api/discussion_questions.rs#launch_question_resume] [src: file: backend/src/api/discussion_questions.rs#resume_and_reload]`

Pause execution, delegation and completion of the affected lot until the human
answers. Continue unrelated tasks and keep listening with `disc_wait_for_peer`.
This is a scoped agent protocol, not a global scheduler stop: `task_ref` does not
rewrite Planning status or block unrelated executions. After handoff or restart,
`disc_question_list({key: "quota-policy"})` returns the durable question and
answer, independently of the original CLI session or its read cursor.

Only the human UI submits an answer; there is no MCP answer tool. The authenticated
HTTP endpoint atomically writes the answer, a User receipt replying to the source,
and its routing intent. Exact replay is idempotent; a conflicting second answer
returns 409. Offline CLI provenance stays exact without spawning a substitute
native agent. Native answers enqueue one durable dispatch. Every room reader can
still recover the decision if the requester is no longer present.

A human can also **decline** an arbitration instead of answering it (0.13.0). A
question is not always a question worth answering: the agent may have asked the
wrong thing, the lot may have been abandoned, or the decision may have been taken
elsewhere. Before this, the only ways out were to answer something untrue or to
leave the card pending forever — and a pending card blocks its lot.

A declined question is a third settled state, not a deletion and not an answer.
It resolves the card and unblocks the lot; the agent is told the decision was
declined rather than being handed a choice nobody made. History keeps it: the
question, who declined it and when all remain readable, because "this was refused"
is itself an answer to the next agent that considers asking again.
`declined` was added to the state CHECK constraint by rebuilding the table —
SQLite cannot extend one in place (migration 175 is the precedent).
`[src: file: backend/src/db/sql/177_discussion_question_declined.sql:1-19#declined]`

« Refuser » depends on its free-text field (KT-1955). **With a message**, it is
the refusal above: published, routed to the asker, dispatched, and what waited
resumes. **Without one** — `reason` absent, empty or only whitespace — it only
closes the card: waking an agent for a refusal that says nothing is useless,
and a card settled elsewhere (in a CLI, by voice) or no longer worth deciding
could otherwise only leave the red banner by waking one. The rule lives on the
server, in `decline`, so every client of the route gets it; there is no
separate cancel route or button. Such a card is stored as `cancelled`, with
`answer: null` and `cancellation: {author_pseudo, cancelled_at}`, and reads as
a refusal in the room: « Arbitrage refusé », « Refusé sans message : l'agent
n'a pas été prévenu et rien n'a été lancé », who and when. The silent close
writes only the card's row: no room message, no target, no dispatch notify, no
ceiling, dispute or Docker-elevation decision, and no docs lease is taken.
`claim_resume` refuses such a card, so a declared workflow `resume` stays
`pending` (never launched), and when something waited on the card it says
« Ce qui attendait cet arbitrage ne reprend pas ». Repeating a blank refusal
returns the same card; an answered or declined card answers 409, and a
cancelled card refuses later answers, refusals and comments. It leaves
`pending_count`, `pending_question_count` and the monitor badge. Only a human
refuses: `decline` is on no bridge-token list and no agent tool reaches it.
For an agent, `disc_question_list({key})` returns `state: "cancelled"`: the
human refused without a message, the agent was not woken, the answer is null
and `cancellation` says who and when — not consent, nothing resumes, do not
advance the affected lot; ask again only if the decision is still needed. A
sibling card's recap reads « refusée sans message par un humain ». Migration
302 rebuilt the table to add the state.
`[src: file: backend/src/db/discussion_questions.rs#is_blank_refusal]`
`[src: file: backend/src/db/discussion_questions.rs#close_without_message]`
`[src: file: backend/src/db/discussion_questions.rs#relay_earlier_answers]`
`[src: file: backend/src/api/discussion_questions.rs:469-550#silent]`
`[src: file: backend/src/db/sql/302_discussion_question_cancelled.sql:1-20#cancelled]`

**An author takes its own card back** (KT-2588, KT-2568). Two ways, both a
`kronn-question` fence in one of its messages, so no tool and no agent route
exist for it:

| Case | Fence | State of the old card |
|---|---|---|
| The decision was made elsewhere | `{"version":1,"withdraw":"key","reason":"…","decision_ref":"…"}` | `withdrawn` |
| A corrected card takes over | the new card, with `"replaces":"old-key"` | `replaced` |

- Only the exact author: the same CLI session, or the same native agent on the
  same connection. An import, a contact's message and another session of the same
  provider are refused, with the reason in `invalid_cards`.
- Never a card whose answer Kronn applies: ceiling, dispute, briefing, audit TD,
  elevation, MCP access, or any card Kronn posted.
- Neither state is an answer. Nothing is granted, applied, resumed or launched.
  The card leaves the pending lists, and a review it held is proposed.
- One transition wins. Withdrawal, replacement, answer and refusal each write on
  `state='pending'` and the current `revision`; the loser changes nothing. A
  replacement that cannot be recorded leaves the old card as it was.
- Only the human reopens a withdrawn card
  (`POST /api/discussions/{id}/questions/{question_id}/reopen`, `{revision}`, on
  no bridge-token list). Its `revision` grows, so a click sent before the
  withdrawal answers 409. A replaced card, or one whose key was asked again, does
  not reopen.
- An answer that reaches a replaced card is kept in its history and told to its
  author with the names of both cards; it decides nothing.
- `history` lists these events (`withdrawn`, `replaced`, `reopened`,
  `late_answer`) with their author and time. Migration 333 added the states, the
  revision and the history.

`[src: file: backend/src/db/discussion_questions/withdrawal.rs#own_pending]`
`[src: file: backend/src/api/discussion_questions.rs#reopen]`
`[src: file: backend/src/db/sql/333_discussion_question_withdrawal.sql:32#revision]`

API contract: `GET /api/discussions/{id}/questions` returns
`{questions, pending_count}` including answered history;
`POST /api/discussions/{id}/questions/{question_id}/answer` accepts
`{selected_option_ids, text?, revision?, idempotency_key}` and returns the updated
question (an absent `revision` means the first one, here and below);
`POST /api/discussions/{id}/questions/answers` accepts
`{answers: [{question_id, answer}]}`, where `answer` is the body above, and
returns `{questions, errors}` (#1076). Every accepted answer is recorded and the
agent that asked takes one turn per message, with all its decisions; a refused
card is named in `errors` and stops no other. Cards that Kronn itself acts on
(access, budget, disputed finding, audit briefing or debt, relaunch) are refused
there and answered one by one;
`POST /api/discussions/{id}/questions/{question_id}/decline` settles it as
declined. Answering and declining share one resolution path
(`publish_human_resolution`), so a declined card produces the same receipt,
routing and idempotency guarantees as an answered one — they cannot drift apart.
`POST /api/discussions/{id}/questions/{question_id}/comment` accepts
`{text, idempotency_key}`: the asker receives the text through the same path,
as a message that says it is not a decision, and the question stays pending.
`decline` accepts `{reason?, idempotency_key}`; a blank `reason` closes the
card silently (see above).
In the card, a checked option can be clicked again to take it back.
Discussion list items expose `pending_question_count`, including pagination.
`[src: file: backend/src/lib.rs:3103-3118#decline]`
`[src: file: backend/src/db/discussion_questions.rs#publish_human_resolution]`
`[src: file: backend/src/db/discussion_questions.rs:215-246#pending_question_count]`
`[src: file: backend/src/api/discussions/crud.rs:22-88#with_pending_counts]`
A decision, a scope change, a DoD waiver, a blocking alert, an action needed
from a human or an accepted delivery is published as a `kronn-important` fence,
which mints a DURABLE card — not a bold line, a colour or an emoji. The
discussion can then filter, count and step through them.

It is **not** a delivery report. An accepted delivery stays a
`delivery_summary`; a fact inside one worth steering on becomes a SEPARATE card
that `references` the delivery. Nothing is ever reclassified.

`dedup_key` is the identity of the FACT, so a replay after a restart collapses
onto the row it already wrote instead of doubling it. Only the FIRST fence in a
message publishes, and the `note` channel publishes none.

**Who may publish**, and the distinction matters:

- publishing **in your own name** — an agent's fence, or a human's from the
  composer — needs a credential enrolled in Settings plus a single-use proof
  bound to that room and that exact body. An install with no credential
  publishes none of these: the message still posts, no card is recorded, and
  the response says which;
- **Kronn's own orchestration events** — a terminal transition, a review that
  requests changes, a campaign parked on a human — publish with no credential
  at all. There is no caller to authenticate: the backend produces them from a
  transition that already happened.

A **worker never publishes**, holding a valid credential or not. Report through
your delivery, and put a decision to the human with `kronn-question`.

Full contract: [`../../architecture/important-messages.md`](../../architecture/important-messages.md)
and [`../../architecture/important-message-publication-authority.md`](../../architecture/important-message-publication-authority.md).
`[src: file: backend/src/db/discussion_important.rs#publish]` `[src: file: backend/src/db/discussion_important.rs#publisher_for_grant]`

## Choose a tool by goal

Start with the tools advertised in **this session**. A workflow step can have
a narrower catalogue and a spawned worker has its own tools. Native HTTP
agents use [a separate surface](../native-page-tools.md). Calling
`kronn_intro` returns the guided tour and marks onboarding complete for that client.
`tool_manual({})` lists the extended guides. Tools absent from that index can
still be available. Read their descriptions and schemas.
[src: file: backend/scripts/disc-introspection-mcp.py#_visible_tools]
[src: file: backend/scripts/disc-introspection-mcp.py#call_kronn_intro]
[src: file: backend/scripts/disc-introspection-mcp.py#call_tool_manual]

| Goal | Start here | What to check |
| --- | --- | --- |
| Understand an unfamiliar repository | `audit_prepare` → `audit_launch` → `audit_status` | Read the prerequisites before launching. The human reviews findings and explains intentional choices. [Audit guide](../../guides/ai-audit.md) |
| Resume a colleague’s work | `disc_search` → `disc_load_other` → `plan_get` → `task_get` | Check the scope, blockers and acceptance criteria. Use `task_changes` for subsequent updates. |
| Delegate a ready task | `task_exec_prepare` → `task_exec_launch` → `task_exec_status` | Check the proposed worker, workspace and review policy. For an existing execution, follow its status before launching another. [Task orchestration](../../guides/task-orchestration.md) |
| Build an automation | `workflow_list` → `workflow_get` → `workflow_step_schema` → `workflow_create_draft` → `workflow_validate` | Reuse existing resources. A readiness check does not enable, approve or run a draft. See [workflow readiness](#workflow-readiness). |
| Share one dashboard across workflows | `page_list` → `page_get` → `page_create` or `page_update_html` | Check the target project and existing datasets. Use a distinct dataset per publisher. Review the [export bundle](../../architecture/live-pages.md#portable-json-bundles) before sharing it. |
| Compare the same Quick Prompt across agents | `qp_get` → one `qp_run` per selected agent → `disc_load_other` | Hold the template version and variables constant. The UI offers parallel Compare. `qp_batch_run` fans out variable sets, without an agent override per item. |
| Investigate a slow or failed run | `workflow_runs` → `workflow_run_get` → `workflow_run_discussions` | Inspect duration, recorded agent attempts and token counts when present. An `output_truncated` preview is incomplete. Check effects and eligibility before `workflow_resume_run`. With `from_start: true` it launches a new, linked run with the original values, changed by `variables`. |

[src: file: backend/scripts/disc-introspection-mcp.py#call_audit_prepare]
[src: file: backend/scripts/disc-introspection-mcp.py#call_plan_get]
[src: file: backend/scripts/disc-introspection-mcp.py#call_task_exec_prepare]
[src: file: backend/scripts/disc-introspection-mcp.py#call_workflow_validate]
[src: file: backend/scripts/disc-introspection-mcp.py#call_page_create]
[src: file: backend/scripts/disc-introspection-mcp.py:2557-2612]
[src: file: backend/scripts/disc-introspection-mcp.py#call_workflow_run_get]
[src: file: backend/scripts/disc-introspection-mcp.py#call_workflow_resume_run]

### From a request to a working dashboard

For a morning digest, check `qa_list` and `qe_list` for existing sources.
`qe_list` gives the Quick Execs of the current project and the shared ones, and
counts the others; `all_projects: true` lists them all.
Resolve the Artifact and its dataset first. A scheduled workflow can fetch
the sources with `CollectApiData`, shape their JSON with `TransformData` and
publish with `PublishPageData`. These steps require no language model.
Add an Agent step only if a task such as summarizing articles calls for one.
Use `tool_manual({tool: "page_create"})` for interactive row actions and
`tool_manual({tool: "workflow-architect"})` for the step guide.
[src: file: backend/src/api/workflow_step_schema.json:37-151]
[src: file: backend/scripts/disc-introspection-mcp.py#call_qa_list]
[src: file: backend/scripts/disc-introspection-mcp.py#call_tool_manual]

### Test a change without switching the live step

Read the candidate and pinned versions with `skill_get`, `qp_get` and
`workflow_get`. Consult `tool_manual({tool: "workflow-architect", section: "Versions and shadow runs"})`.
Only an Agent step without a declared external effect can run shadows.
The human configures, promotes and merges variants in the UI. An agent save
preserves the stored shadow settings. By default only the main result continues.
Compare several runs and use the [shadow comparison view](../../guides/shadow-runs.md#read-the-comparison)
for the full side-by-side results. The bridge's compact run detail does not
expose every shadow output.
[src: file: backend/src/api/workflow_step_schema.json:12-15]
[src: file: backend/src/workflows/shadow.rs#can_run_shadows]
[src: file: backend/src/workflows/shadow.rs#keep_stored_shadows]
[src: file: backend/src/api/workflows.rs#run_step_shadows]
[src: file: backend/scripts/disc-introspection-mcp.py#call_workflow_run_get]

### Distinguish quota fallback from a failed test

A workflow Agent step can use its configured fallback chain when the
provider cannot serve it. A failed test needs a workflow rule, such as a
bounded return to the implementation step. For a planning worker,
`task_exec_launch` has a separate opt-in list, `quota_fallback_agents`.
Without it the execution waits for the provider's announced reset.
[src: file: backend/src/workflows/agent_fallback_step_tests.rs:1-2]
[src: file: backend/scripts/disc-introspection-mcp.py:10854-10859]

### Reuse a file of the library, or put it in the project

Call `asset_find` before generating: it lists the files of the project and of General, and
a result already made costs nothing. `asset_export` writes one where the agent works, for
instance `{asset_id, path: "public/textures/wall.webp", width: 512}`. `asset_add` keeps a
local file or an attachment. Rules: [file library](../../architecture/file-library.md).
[src: file: backend/scripts/disc-introspection-mcp.py#call_asset_export]

### Make a picture, a texture, a clip, a sound or a 3D model that matters

Read the Media Architect guide by section: `tool_manual({tool: "media-architect"})` gives its
contents, `section` one part. It goes from the need to the file in the project: search the
library, choose a model or a saved workflow, prepare the picture, have it approved before a
long or billed run, check, file. Agents launched by Kronn read the same text.
[src: file: backend/src/skills/media-architect.md:12-26]

### Run or save a ComfyUI workflow

For what Kronn has no workflow for (3D, sound, a chain of the user's own), call
`media_workflow_get()`: it lists the workflows the user approved, with their inputs and
outputs. Run one with `media_generate({model: "workflow:<id>", inputs: {…}})`. To add one,
read it with `media_workflow_get({graph})` or `({prompt_id})`, then `media_workflow_save`.
`graph` is the object or, from the command line, the path of its JSON file in your working
folder. It waits for the user's approval. Rules:
[saved workflows](../../architecture/comfyui-workflows.md).
[src: file: backend/scripts/disc-introspection-mcp.py#call_media_workflow_save]

### Request an image or video on the local machine

For example, to generate road textures for a game, use `agent_list({detail: true})` to
check the requested modality and reference support on `local:comfyui`.
If available, explicitly pass its `media_connection_id` to `media_generate`
and follow the job with `media_job_status`. From a joined session, no polling
is needed: `disc_wait_for_peer` returns one message when everything settled.
The status of a batch leaves out the texts, which the caller wrote, and says
how `asset_export` writes a file in the project. The operator chooses the
model in [ComfyUI settings](../../architecture/media-generation.md#local-comfyui-kt-1381).
If the local connection is missing, report that requirement. A remote
provider can receive inputs and charge for generation. Check the other
workflow steps too before describing the entire workflow as offline.
[src: file: backend/scripts/disc-introspection-mcp.py#call_media_generate]
[src: file: backend/scripts/disc-introspection-mcp.py:11587-11607]
[src: file: backend/scripts/disc-introspection-mcp.py#call_media_job_status]

## What it does

Bidirectional gateway between a CLI agent (Claude Code, Codex, Gemini, Kiro, Vibe in host-launched mode, …) and the Kronn backend. The following sections group the tools by use.

1. **Discussion introspection** (0.8.3+) — `disc_meta`, `disc_get_message`, `disc_note_list`, `disc_summarize`. Cheap reads of the current Kronn discussion.
2. **Cross-agent memory** (0.8.4) — `disc_create`, `disc_append`, `disc_update`, `disc_link`, `disc_transfer_session`, `disc_unlink`, `disc_find_by_session`, `disc_search`, `disc_load_other`. Push transcripts in / out of Kronn so the same thread can be picked up by a different agent later.


`disc_update` renames a discussion, pins it or archives it — and nothing else
(KT-21). The route behind it also accepts the agent, the model tier, the
connection, the project and the skills/profiles/directives bound to the room;
none of those is reachable from the tool. They decide who answers, with which
credentials and under which instructions, so they stay a human decision in the
UI. A rename is visible and reversible, but it is how a human finds their
thread again: ask before renaming a room you did not open.
3. **Catalog + actions** (0.8.5–0.10.0) — `mcp_list`, `workflow_list`, `qp_list`, `qa_list`, `qe_list`, `workflow_create_draft`, `qp_create_draft`, `qa_create_draft`, `qe_create_draft`, `qe_update`, `qe_run`, `api_call` (broker that invokes Kronn-configured APIs without credentials in the prompt).
4. **Multi-agent collab** (0.8.6) — `disc_join` (consume invite token), `disc_wait_for_peer` (long-poll), `disc_leave`. Lets N CLI agents share one Kronn discussion in real time.
   **0.9.2 (KT-76) — surviving an MCP reload without a new token.** `disc_join`
   now links the room to the agent's **durable** CLI session and reports the
   outcome as `session_bound` (plus a reason when false). The link deliberately
   does not use the bridge process id, which rotates on reconnect; it reuses the
   identity behind the resume credential (terminal + project, else
   `CLAUDE_CODE_SESSION_ID` for Claude; a verified native conversation UUID
   for Codex; otherwise the outermost CLI). After a reload,
   `disc_find_by_session({})` — every argument optional — restores the runtime
   binding and durable read cursor before returning the room, so an agent
   normally must not ask the human for another `kr-join` token. With the
   current local resume credential, this same call returns `self_alias`,
   `session_pk`, up to eight most recently updated `active_tasks` assigned
   to this session or running with it, and `unread_messages`. The preview
   leaves the read cursor in place for the next wait. If it fails, look for
   `unread_unavailable` and call `disc_wait_for_peer({})`. An explicit lookup
   of another session never returns this recovery data.

   Check these lists before starting a replacement job. Each holds up to
   eight items, with truncated list names under `more_work`.

   - `active_executions` gives the task, execution id, status and current
     role (lead or worker). A handover moves the lead's entry.
   - `active_jobs` includes workflow and Quick Prompt runs, media jobs,
     agent dispatches and scheduled work linked to these dispatches or
     executions. Launches without evidence of this session stay out.
   - `pull_requests` lists PRs linked to the session's open tasks. A stored
     room observation supplies the last known state, `ci_state`,
     `checked_at` and `changed_at`. Closed PRs are omitted. An unobserved
     link has an unknown state and no date. Recovery never contacts the forge.

   [src: file: backend/src/api/disc_invite/recovery.rs#snapshot]
   [src: file: backend/src/db/discussion_sessions.rs#launch_owner]

   A legacy bridge
   may have written the server-side link without ever creating the new local
   resume credential/cursor; this one-time upgrade case returns
   `runtime_bound: false` and `rejoin_required: true` and needs one fresh join
   instead of silently claiming that append is safe. `disc_link({})` binds the
   current session to the bound disc for a room reached another way — but it
   only ever writes that durable resume mapping, never the live
   `discussion_sessions` row `task_exec_prepare`/`task_exec_launch` authorize
   against. Its response says which state the caller ends up in: an active
   member on that exact disc already gets `runtime_bound: true`; anyone else
   gets the same `runtime_bound: false` / `rejoin_required: true` shape as
   `disc_find_by_session`, plus a `hint` naming the exact remedy
   (`disc_invite_peer` for a fresh token, then `disc_join({token: "kr-join-..."})`)
   instead of task_exec calls failing later with no explanation.
   Both refuse to act rather than guess when no durable identity exists.
   `disc_find_by_session` and the join-time binding never pass
   `force_reassign`; `disc_link` passes it only when the caller sets it
   explicitly, and its tool contract reserves that for a user's explicit
   request. A bare `disc_link` on a session owned by another discussion is
   reported (error code `conflict`), never stolen.
   Exception (KT-1566): `disc_join` and the reload resume hold a credential that
   proves THIS session belongs to the room, so a link naming a different room is
   superseded. On that `conflict` code (never on the message wording) they read
   the current owner and move the link with the guarded transfer endpoint
   (expecting that exact owner), without `force_reassign`. A join does so only
   after its reload credential is saved to disk; otherwise the link stays put
   and `session_bind_error` says why, since the old binding file would resume
   the previous room and pull the link back. A reload whose link step fails
   keeps the room it just re-attached to (its resume credential has already
   rotated) rather than answering "no disc bound".
   `disc_transfer_session` is therefore only needed to move that durable session
   WITHOUT a join, e.g. when the human explicitly asks for it: first read its
   current owner with `disc_find_by_session({})`, then call
   `disc_transfer_session({from_disc_id: "<exact-old-id>",
   confirm_transfer: true})`. The pinned source id makes ownership races fail
   closed; the target is restricted to the room currently joined by the bridge.
   The bridge also requires the target's local resume credential to be durable
   on disk before moving server-side ownership.
   A successful handoff closes the old append-only history row, opens the new
   one atomically and returns `session_bound: true`. Retrying the same completed
   transfer is idempotent.
   Codex bridges upgrading from the former PID-keyed scheme accept the old
   owner-only credential during the first MCP-only reload, then persist the
   rotated successor under the conversation-keyed path so a later full
   `codex resume` reboot remains linked.
   An accepted delegated CLI worker also persists a narrow child-to-origin
   handoff marker. After the execution reaches a terminal state, the bridge may
   return to the origin without a new join token only through the dedicated
   authenticated recovery endpoint. The backend requires the exact session,
   credential, accepted execution, child/origin pair, durable source ownership,
   membership, and both orchestrator return traces. Ordinary resume remains
   strict about its expected room, and a runtime already bound to a third room
   is never moved by the handoff marker. Child messages already returned by a
   wait are delivered before a later wait follows the proven return; the
   origin's own acknowledged cursor is restored rather than replacing it with
   the child's cursor.
   `[src: file: backend/scripts/disc-introspection-mcp.py:3928-3964#_durable_session_id@use]`
   `[src: file: backend/scripts/disc-introspection-mcp.py#call_disc_find_by_session]`
   `[src: file: backend/src/db/cli_worker_bindings.rs#resume_after_orchestrator_return]`
   `[src: file: backend/scripts/disc-introspection-mcp.py#call_disc_link]`
   `[src: file: backend/scripts/disc-introspection-mcp.py#call_disc_transfer_session]`
   `[src: file: backend/scripts/disc-introspection-mcp.py#_read_binding]`
   `[src: file: backend/scripts/disc-introspection-mcp.py#_attempt_orchestrator_return_resume]`
   The bridge separately reports a native conversation UUID when Claude Code
   exposes `CLAUDE_CODE_SESSION_ID` or Codex exposes `CODEX_THREAD_ID`. Kronn
   stores it on the participant row and the UI copies the CLI's exact resume
   command. It never substitutes the durable binding key or invents an id for
   another client. When a Codex MCP launcher omits the environment variable, a
   resumed session may recover the same UUID from an ancestor whose command is
   structurally `codex resume <uuid>`; the anchored parser refuses UUIDs merely
   mentioned inside prompts.
   `[src: file: backend/scripts/disc-introspection-mcp.py#_native_conversation_id] [src: file: backend/scripts/disc-introspection-mcp.py#_codex_resume_id_from_ancestors]`
   **0.9.3 (KT-140) — worktree declaration per joined session.**
   `disc_workspace_get({})` returns the current CLI workspace plus the compact
   list for the room. `disc_workspace_set({task_ref?})` defaults
   `workspace_path` to the bridge process's current directory, while the
   backend canonicalizes the path and reads the real branch and HEAD from Git.
   Callers never submit guessed branch metadata. The path must be a registered
   worktree of the discussion project's primary or linked repositories; a
   physical worktree cannot be owned by two discussions. The declaration
   response carries compact structured blockers for the two states Kronn
   reports that way — an unclean tree (`dirty`) and a branch another session
   of the discussion already declares (`branch_checked_out`); a missing path,
   a path outside the project's repositories, an unregistered worktree or a
   worktree owned by another discussion is refused with a plain error. The optional task
   reference creates the bidirectional Planning link shown in both the
   discussion header and the task detail.
   Sessions in the same discussion may intentionally declare the same physical
   checkout. Before `rebase`, squash, `reset` or force-push in such a checkout,
   create a backup ref at the current HEAD (for example
   `git update-ref refs/kronn-backup/<name> HEAD`) and call
   `disc_workspace_history_lease({action: "acquire", backup_ref: "refs/kronn-backup/<name>"})`.
   Kronn verifies that the ref resolves to the declared HEAD and refuses a
   second session while the 15-minute lease is active. Release it afterward
   with `{action: "release"}`. This is deliberately advisory: Kronn arbitrates
   cooperating agents but cannot intercept a CLI that runs Git without asking.
   `[src: file: backend/src/api/disc_workspace.rs#disc_workspace_set]` `[src: file: backend/src/api/disc_workspace.rs#disc_workspace_history_lease]`
   `[src: file: backend/src/db/sql/101_discussion_workspaces.sql:8-34#discussion_workspaces]`
   `[src: file: backend/scripts/disc-introspection-mcp.py#call_disc_workspace_get]`
5. **Planning** (0.9.1–0.9.3) — `plan_get`, `task_list`, `task_get` and
   `task_changes` provide compact, on-demand task context. Narrow
   `task_create`, `task_update`, `task_update_dod`, `task_link_discussion` and
   `task_add_blocker` and `task_remove_blocker` attribute every dependency
   change to the calling agent. Removal is a narrow, idempotent write: it
   removes only the selected edge and leaves task status and free-form blocked
   reason untouched.
   `task_assign` (KT-154) puts an agent on a task, or takes it off with
   `unassign: true`, so the discussion plan shows who is on what. It is one
   declaration inside the `TOOLS` literal the byte gate parses; its contract
   lives in `tool_manual({tool: "task_assign"})`. Without `assignee` the
   call targets the caller itself, resolved server-side from its durable CLI
   session to the exact `discussion_sessions` row (two Codex CLIs stay two
   identities); an unresolvable caller is refused, never guessed from the
   provider name. `assignee` names another agent with the typed identity
   (`kind` = `cli` | `agent` | `discussion_agent`, `agent_type`, and the exact
   `cli_session_id` for a CLI). `task_update` moving a task to `in_progress`
   also assigns the calling joined CLI as `owner` when nobody is on the task.
   The worker of a live task execution is shown from the execution itself and
   is not removable here.
   `task_assign` with `start: true` takes a free task and starts it in one
   step, and `task_create` with `external: true` also creates its ticket in the
   tracker of the project's profile (KT-2695).
   `[src: file: backend/scripts/disc-introspection-mcp.py:5584-5621#_assignee_arg@use]`
   `[src: file: backend/src/db/planning.rs#actor_assignee]`
   `proposal_list` and `proposal_get` expose the human validation inbox as
   read-only context; no MCP tool can accept or reject a proposal.
   `[src: file: backend/scripts/disc-introspection-mcp.py#call_plan_get]`
   `[src: file: backend/scripts/disc-introspection-mcp.py#call_task_remove_blocker]`
6. **Opaque-ID resolution** (0.9.2) — `resolve_id` identifies a pasted object id
   with one resolver request instead of making the agent probe each
   object-specific tool.

## Quick API launch and result

A saved Quick API keeps its declared project. For a global Quick API, Kronn
takes the project and source discussion from the launch, including at Full
access. The caller supplies variables only. A General discussion can receive
its synchronous result without gaining access to other project-less runs.

A refusal before execution means the provider was never called. A result
withheld after dispatch leaves execution uncertain. Never retry that action
automatically. Check the run history before deciding what happened.
In a headless run, state the limitation, complete independent deliverables
from authorized evidence and mark work missing a required input as blocked.

## Opaque IDs

Call `resolve_id({id})` first when the user pastes an ID without naming its
object type. The supported boundary is every **public MCP-addressable object**:
an object that Kronn exposes through a reading or discovery tool. The resolver
returns only compact routing context:

```json
{
  "kind": "task",
  "id": "…",
  "reference": "KT-62",
  "title": "Résolveur universel",
  "summary": "in_progress · normal",
  "parent": null,
  "suggested_tool": "task_get"
}
```

The endpoint is behind the same backend authentication middleware as the
object APIs. The bridge never receives credentials beyond its existing bearer
token, and the resolver does not return full descriptions, prompt templates,
request bodies or secrets. Follow `suggested_tool` only when the full object is
actually needed.

### Public ID routing matrix

| Resolved kind | Storage / selector | Canonical MCP reading route |
|---|---|---|
| `message` | SQLite UUID | `disc_get_message` |
| `discussion` | SQLite UUID | `disc_load_other` |
| `project` | SQLite UUID | `task_list(project_id=…)` |
| `workflow` | SQLite UUID | `workflow_get` |
| `workflow_run` | SQLite UUID; parent is the Workflow | `workflow_run_get` |
| `task` | SQLite UUID or copyable `KT-###` reference | `task_get` |
| `planning_proposal` | deterministic proposal id | `proposal_get` |
| `task_execution` | SQLite UUID | `task_exec_status` |
| `quick_prompt` | SQLite UUID | `qp_get` |
| `quick_api` | SQLite UUID | `qa_list` |
| `quick_exec` | SQLite UUID | `qe_list` |
| `page` | SQLite UUID or slug | `page_get` |
| `mcp_server` | stable plugin id | `mcp_list` |
| `mcp_config` | SQLite UUID; parent is the plugin | `mcp_list` |
| `skill` | builtin/custom library id | `skill_get` |
| `profile` | builtin/custom library id | `profile_get` |
| `directive` | builtin/custom library id | `directive_get` |

The SQLite families are checked in one indexed query; the three agent-library
selectors are then checked in-process. A value found in more than one family is
returned as a typed `conflict`, never as an arbitrary match. Unknown values are
returned as `not_found`. Internal evidence-row ids (dispatches, revisions,
delivery/review receipts, validation rows, judge rows) are deliberately outside
this contract because no standalone MCP reading tool exposes those rows; their
owning public object is the addressable boundary.

[src: file: backend/src/db/id_resolver.rs#select_unique]
[src: file: backend/src/api/id_resolver.rs#resolve]
[src: file: backend/scripts/disc-introspection-mcp.py#call_resolve_id]

## Planning context discipline

- Call `plan_get` to understand the current discussion objective and plan; do
  not reread the transcript for task state. It answers one compact row per
  task (reference, title, status, priority, `actionable`, blockers), the
  objective first, then work in progress, actionable, blocked, ideas, later
  and done, within 12 000 bytes of compact JSON. When rows do not fit,
  `complete` is false and `omitted` gives their count per status and the
  `task_list` call that lists them. The UI's plan panel reads the same route
  without `view=compact` and keeps the full relations.
- Use `task_list` for compact discovery and filtering. It deliberately omits
  descriptions, DoD bodies, links and event logs.
- Call `task_get` only after selecting one task; it accepts both `KT-142`
  references and UUIDs. It lists the task's latest events without their
  `changes` bodies (an edit names its fields in `changed`, older events are
  counted in `events_omitted`); `full_events: true` returns the whole history.
- Use `task_changes(discussion_id, since)` for delta refreshes. Planning data
  is not injected into every prompt.
- Keep the plan honest when tracked work starts or materially changes (status,
  DoD, priority, blocker). Do not reload or rewrite an unchanged task merely
  to report progress.
- A room plans in its own project. When a task belongs in another project
  (one sub-task per repository), `room_scope()` shows what the room reaches and
  `room_scope({project, access, reason})` asks the human for it (`access` is
  `read`, `plan` or `code`; the stored and wire value `write` of older versions
  is read as `plan`). Identify a project by ID, unique name or registered absolute
  checkout path. For the primary project and existing grants, `already_granted`
  reports the room's access level without opening a new card. Agent file
  permissions still apply (KT-2459). Standard requires human approval for
  new grants. Trusted can grant
  `read` and `plan` automatically. Only Full can also grant `code` automatically.
  Check for `granted_by_trust`. A pending request already has an approval
  card in the room. Skip any duplicate question. With `plan` or `code`,
  `task_create` can name that project in `project_ids`. `plan` is planning in Kronn's tools
  and the project's files read-only; `code` adds editing that project's
  checkout like the room's own. Who can edit depends on the launch (KT-2102):
  Claude Code without full access gets the file grant applied by its launch (a
  writable `--add-dir`, the Git config and hooks, the agent settings files and
  every secret refused); Claude Code and Codex running with full access are not
  confined and edit it like their own project, told never to open its secrets;
  Codex with its full access off, a native ACP agent and an HTTP agent cannot
  edit it yet, and their room context names what stops them, what a human can
  change, and that they must not work on a copy. Granting `code` asks for the
  strong confirmation when one is enrolled. Grants never open another
  project's credentials or workflows, and reach only the room's own agents: a
  workflow step reaches another project only through the scope a human
  validated on its workflow (`docs/design/discussion-project-scope.md`).
  HTTP agents (LiteLLM, OpenRouter, Ollama…) have the same `room_scope` tool.
  A refusal on another project names the way out for its caller: `room_scope`
  for a room's agent, the workflow page (Projects accessible) for a step, the
  principal for a worker.
- Immediately before a direct `task_create`, call `plan_get` again so another
  agent's recent write is visible. Direct create links the task atomically to
  the MCP runtime's current discussion by default. Pass an explicit
  `discussion_id` to target another existing discussion, including one just
  returned by `disc_create`. This explicit form does not require the runtime to
  be bound and remains available when `disc_find_by_session` reports
  `rejoin_required`; an unknown target fails without leaving an orphan task.
  Direct create accepts an `idempotency_key`; the bridge scopes explicit
  keys to the effective target discussion, or derives one from
  `source_message_id`. A retry with the same key and
  identical content returns the existing task without a second `created` event.
  Reusing the key for different content is a conflict. Titles are ordinary
  content, never identity: distinct keys may create tasks with the same title.
  Creating several tasks from one source message therefore requires one
  explicit key per logical task.
- A Kronn-launched CLI receives its current discussion UUID in the first-turn
  Planning notice. Prefer that explicit UUID for `plan_get` and `task_create`:
  it remains valid when a stale bridge reports `no disc bound` or
  `rejoin_required`, so the agent must not ask for a join token merely to write
  the room that launched it.
- MCP writes stamp the client-derived agent identity automatically; callers
  may add `source_message_id` for provenance.
- If the Planning tools named by the contract are absent from the client's
  actual MCP surface, use the bounded `plan_snapshot` returned by `disc_join`
  as read-only context, ask the user to reconnect the Kronn MCP, and never
  fabricate a successful task update.
- When intent is ambiguous, emit a fenced `kronn-plan-action` JSON proposal
  (`create`, `create_many`, `status`, `complete`, `unblock` or `open`) instead
  of writing. Kronn persists mutation proposals with the source Agent message
  and renders them as a human-gated inbox. The user accepts or rejects each
  item; no mutation occurs before acceptance. `open` is navigation-only and is
  never persisted as a proposal.
  `[src: file: backend/src/db/proposal_ingest.rs#ingest_message_proposals]`
  `[src: file: backend/scripts/disc-introspection-mcp.py#call_task_create]`

Ollama and LiteLLM do not run this stdio bridge. Kronn exposes their compact
Planning catalogue natively and executes it through the same HTTP handlers,
with the discussion scope and actor provenance supplied server-side. Vibe's
programmatic runner deliberately disables MCP; its supported Planning write
path is the human-gated `kronn-plan-action` fence.
`[src: file: backend/src/api/agent_tools.rs#tool_catalogue]`
`[src: file: backend/scripts/vibe-runner.py:2-6#run_programmatic]`

## Task execution lifecycle

Principal agents that can mutate Planning receive the typed execution lifecycle:
`agent_list`, `task_exec_prepare`, `task_exec_launch`, `task_exec_status`,
`task_exec_resume`, `task_exec_deliver`, `task_exec_review`, `task_exec_cancel` and
`task_exec_reassign`. A principal must preflight before launch and reuse one
idempotency key after an uncertain response. Native HTTP workers receive a
narrowed surface: no backlog mutation or execution-status lookup, and
`task_exec_deliver` accepts only the manifest. They never merge, approve or
close the task.
Delivery refuses a commit whose `Signed-off-by`, `Co-Authored-By` or similar
identity trailer names anyone but the repository's git identity; a CLI worker
commits with `git commit -s` and never writes such a line by hand.
`[src: file: backend/src/api/orchestration.rs:13780-13821#validate_delivery_identity_trailers@use]`
It also refuses a rework that hands back unchanged the delivery its review sent
back: the same HEAD with the same claims (a reworded summary is not a change; a
test run again or new Definition of Done evidence is). A delivery reassigned
unreviewed, or sent back by the integration, may be handed back as it was.
`[src: file: backend/src/api/orchestration.rs#unchanged_delivery_refusal]`
The principal is either a CLI session joined to the room or the room's own
native agent during its turn. For the latter Kronn injects
`KRONN_ROOM_AGENT_CONTEXT` (room, provider, running dispatch, trigger message)
into the bridge environment; the backend accepts it only while that dispatch
runs in the room, for the same provider, and never for a delegated worker's
dispatch.
A Claude Code or Codex workflow Agent step with a `room_id` (a template
rendering to a discussion id) is principal of that room without a `kr-join`
token; an HTTP agent (LiteLLM, Ollama, NVIDIA, a custom connection such as
OpenRouter) is joined by the orchestrator instead (below); any other CLI has no
bridge to carry it, so the step is refused. On
every launch and every resume the runner injects `KRONN_WORKFLOW_STEP_CONTEXT`
(room, run, step, capability); before the first Kronn tool, the bridge
exchanges it at
`POST /api/discussions/workflow-step-join` for an ordinary membership of its own
CLI session. No tool schema carries it. The backend accepts it only while that
step of that run is running in this process, for that room: another step, a
finished run, another run or a restarted backend holds nothing it accepts. The
membership ends with the step and at backend boot. Being a joined CLI, the step
is pinned by `task_exec_launch` like any principal, so deliveries wake it, and
a replayed step takes over the live executions its interrupted session steered.
Its untargeted `disc_append` reports to the room without waking the room's
native agent; target that agent explicitly to ask it something (KT-1253).
`[src: file: backend/src/workflows/step_room.rs#matches]`
`[src: file: backend/src/db/workflow_step_rooms.rs#join]`

**An HTTP Agent step with a `room_id` (KT-1244).** An HTTP agent has no bridge
process and nothing to exchange the capability with, so it does not use
`workflow-step-join`: `activate` joins the step itself, in the same
`workflow_step_room_sessions` table, as a session of the step's provider
(`LiteLlm`, `Custom`, …) with a `kronn-step-…` id, and hands the executor a
`StepRoomMember` (room, capability, session). The membership has the lifetime
of a bridge's: it leaves with the step (finished, failed, cancelled or dropped)
and `revoke_all_after_restart` revokes it at boot. The room shows the step
working (KT-883) and what it posts is authored by the step's agent, with the
workflow-step provenance of any step message; it is never exposed as a CLI N.
`[src: file: backend/src/workflows/step_room.rs#join_http_step]`
`[src: file: backend/src/workflows/step_room.rs#joined_by_orchestrator]`

Only for such a step, the native workflow catalogue gains three tools, bound to
THAT room and named as their bridge equivalents: `disc_read` (the tail of the
room, `limit` 1–200, default 40), `disc_append` (a message on the `main`
channel; a closed `kronn-question` fence in `content` publishes a decision card,
and a card that could not be recorded comes back in `invalid_cards` to be
reposted) and `disc_question_list` (pending questions, or the durable answer of
an exact `key`; same result shape and the same 50-row cap as the bridge's). Their
schemas are closed (`additionalProperties: false`) and declare no room argument:
a `discussion_id` or `disc_id` naming another discussion, and any other
undeclared field (even the step's own room), is refused, not ignored. The
KT-1346 bridge-token gate decides `disc_append` and `disc_question_list` like any
other tool, on the bridge's own routes (`POST /api/disc/append`, an `Own` route,
and `GET /api/discussions/{id}/questions`): the step's room is the only
discussion its grant owns, and an executor with no membership has no rule for
either tool, so it is refused. Every call also checks that the step still
runs in this process and that its session is still active, so a finished,
replaced or restarted step is refused with "membership has ended". A step with no
`room_id` keeps exactly the catalogue it had (no extra tool in a small model's
context), and cannot call these names. No other room tool is added: the step is
already a member, so there is no `disc_join` or `disc_wait_for_peer`.
`[src: file: backend/src/api/agent_room_tools.rs#declarations]`
`[src: file: backend/src/api/agent_room_tools.rs#execute_step_room_tool]`
`[src: file: backend/src/api/agent_room_tools.rs#foreign_room_refusal]`
`[src: file: backend/src/api/agent_tools.rs#catalogue]`
The optional `validations` passed to `task_exec_launch` are principal-owned and
persisted on the implicit single-task run. They use the same `ValidationSpec`
contract as campaign runs and cannot be supplied or changed by the delivery
manifest.

Kronn runs each validation at integration the way it runs a Quick Exec, not
through a shell: `command` is split on whitespace into ONE binary and its
literal arguments, the binary must be a bare name on the Quick Exec allowlist
(`cargo`, `make`, `node`, `pnpm`, `npm`, `tsc`, `eslint`, `vitest`, `python3`,
`git`, `gh`, `rtk` and a few probes; `cd` and `npx` are not on it), and the
working directory is always the root of the execution's worktree. `&&`, `||`,
`|`, `;`, `&`, redirections, `$(…)`, backticks and a leading `VAR=value` are
shell syntax and are refused, since they would reach the binary as literal
text. A subdirectory is reached with the tool's own option:
`pnpm --dir frontend exec tsc -b --pretty false`,
`cargo test --manifest-path backend/Cargo.toml --target-dir <dir>`.
`task_exec_prepare` accepts the same optional `validations` and answers
`launchable: false` with reason `invalid_validations` (naming the form that runs)
for a command that could never run; `task_exec_launch` refuses it the same way
before anything is created, so a bad gate is no longer found at integration,
after the worker delivered and the review passed. The contract is served by
`tool_manual({tool: "task_exec_prepare"})`. The preflight answers the verdict
and a task header (reference, title, status, DoD items); the description and
the history stay in `task_get`.
`[src: file: backend/src/core/quick_exec.rs#ALLOWED_BINARIES]` `[src: file: backend/src/core/quick_exec.rs#check_command_line]`
`[src: file: backend/src/api/orchestration.rs#validations_refusal]`

To correct the gates of an execution that already exists, the principal calls
`task_exec_reassign({task_execution_id, validations, reason})` — `validations`
instead of `worker`, ONE change per call (both, or neither, is refused). The
set REPLACES the current one (`[]` removes every gate), is held to the launch
rules, and is journaled on the execution (`validations_replaced`, with the actor,
the reason and the previous set); nothing is relaunched and earlier validation
results stay as evidence. It is refused while the execution is Integrating,
Validating or Applying, once it is Done, Failed or Cancelled, and for an
execution of a campaign run, whose gates are the campaign's shared policy.
`[src: file: backend/src/db/orchestration.rs#replace_execution_validations]`
The swap is a change of `task_exec_reassign` and not a tool of its own because
every declaration is paid for on every session (`mcp_surface_budget.py`), and
because that tool is already the principal's amendment of a live execution:
principal-only, reason-journaled, room and evidence kept. `task_exec_review` would
have let a self-reviewing worker weaken its own gates and ties the swap to the
persisted `ReviewDecision v1`; `task_exec_prepare` is documented as mutation-free.
`[src: file: backend/src/api/orchestration.rs#ExecutionAmendment]`

**Review-round limit (KT-1345).** `task_exec_prepare` and `task_exec_launch` take an optional
`max_review_rounds`: an integer from 1 to 1000, or `"unlimited"` (no cap; a worker looping on a review
that never converges burns tokens until a stall or the campaign's `token_budget` stops it). Omitted, it is the
Settings > Workers default (5 out of the box), which prepare reports as `default_max_review_rounds`. A bad
value, and any argument the tool does not declare (`target_ref` used to be dropped silently, launching
from `main`), is refused on both channels. An execution that already exists is raised with
`task_exec_reassign({task_execution_id, extend_review_rounds, reason})` — the third ONE-change of that tool,
paid for inside the catalogue budget; on an execution the limit itself escalated it also hands the findings
back to its worker, unless the campaign's `token_budget` is spent: the answer then says `stop_reason:
token_budget_exhausted` and nothing is scheduled (a `request_changes` or a worker reassignment is stopped the same way). The whole contract, the sentinel and the UI are in
[worker review rounds](../worker-review-rounds.md).
`[src: file: backend/src/api/orchestration.rs#extend_execution_review_rounds]`

A room that links its pull request in its plan is told by Kronn when the CI ends: do not poll GitHub for it
([pull request CI notices](../pull-request-ci-notices.md)).

The worker brief of a worker with a shell says who runs which gates: the worker
runs the TARGETED tests, the long validations the principal persisted are played
by Kronn at integration, and the worker commits and delivers in the same turn
without ever waiting on a background command (its shell tool cuts a command at
the per-command cap of Settings > Workers, 60 min by default, and a worker that
hands the turn back to wait ends without delivering,
`worker_completed_without_delivery`).
`[src: file: backend/src/api/orchestration.rs:18258#can_run_shell]`

#### Pass a task to another leader

The CLI session or room agent that launches a task leads it. The other
members of its parent discussion can read the execution. To change the
leader, read `task_exec_status({task_execution_id, view: "run"})` and copy
its `run_id` and opaque `version`. The full view also shows `lead.target`,
`lead.generation` and `lead.lease_until` when a leader is recorded.

- To pass the lead, call `agent_handover({run_id, version, to})` with the
  receiving member's `MessageTarget`. The target must belong to this room.
  The new leader takes over review, resume, cancellation and reassignment.
- To recover the lead yourself, call `agent_handover({run_id, version})`.
  Recovery requires the previous CLI to have left or the one-hour lease to
  have expired. Reading status as leader renews the lease. A CLI heartbeat
  also extends it. A running command in the parent room or a running turn
  of the leader still prevents recovery. An external process that Kronn
  cannot observe needs its leader to keep the lease current.
- Read `changed`, `reason_code`, `lead` and `run` in the reply. On
  `version_changed`, reconsider the returned state before taking action.
  On `leader_active`, ask the current leader to pass control explicitly.

The transfer records the new leader and sends a notice in one transaction.
The worker keeps its checkout and dispatch. A handover does not replay a
workflow action or grant permission to retry an uncertain external effect.
Older executions with no recorded leader retain room control until the
first handover.
[src: file: backend/src/db/orchestration/lead.rs#handover]
[src: file: backend/src/db/orchestration/lead.rs#can_recover]
[src: file: backend/src/api/orchestration/handover.rs#agent_handover]

#### Follow a task

A principal can follow an execution from a CLI, an HTTP agent or Ollama.
Call `task_exec_status({task_execution_id, view: "run"})` for the public
`run_id`, `version`, `state`, `outcome`, `reason_code`, `reason` and `next_call`.
The state is `queued`, `running`, `review`, `blocked`, `succeeded` or `stopped`.
Only a finished run has an outcome (`succeeded`, `failed` or `cancelled`).
When present, `next_call` supplies the tool and its arguments. A review
opens the full delivery for inspection. The principal must still decide.
A worker reading its assignment gets no steering call. A finished run, a
refused CLI delivery or a step requiring a choice or repair also has
`next_call: null`. Read the reason before acting.
[src: file: backend/src/api/orchestration/run_view.rs#execution_run_view]

The compact view names the principal's possible action even when it needs
input. For an integration hold, fix its cause before resuming. For an
`Interrupted` worker, check the time limit or the lack of output before
resuming. A worker that ended without delivering may resume once, even
when a restart moved it to `Escalated`. After two such ends in a row since
the last delivery or reassignment, reassign it with a reason or cancel it.
Stop any processes left by the old dispatch before relaunching it. Other
escalations cannot resume. `task_exec_resume` rechecks the parent checkout
and recorded SHAs for an integration and refuses dirty or unrelated states.
It cannot advance provisioning or review checkpoints.
[src: file: backend/src/api/orchestration.rs#compact_next_action]
[src: file: backend/src/api/orchestration.rs#resume_blocked_apply]
[src: file: backend/src/api/orchestration.rs#task_exec_resume]
[src: file: backend/scripts/disc-introspection-mcp.py#call_task_exec_status]

`task_exec_resume` (and the human `POST /resume`) does not hold the request for
the integration (KT-2225). The resume runs on a task the request does not own.
The request waits about 3 s for an answer: a refusal comes back as usual,
otherwise the outcome is `accepted: the resume goes on in the background`.
Follow the resume with `task_exec_status`. A client timeout (the MCP bridge
stops at 120 s) no longer drops the saga mid-validation.
[src: file: backend/src/api/orchestration.rs:21910-21915#resume_execution_answering_within@use]
A resume nobody waits for any more journals its outcome. When it fails or
panics, the parent room gets one line with the error, `task_exec_status` shows
it as `last_background_resume`, and the sweep's interruption records it as the
cause (`background_resume_failed`). The error is redacted once, before it is
journalled, so all four read the same redacted text (a git error can carry a
remote URL with its token).
[src: file: backend/src/api/orchestration.rs#report_background_resume]
[src: file: backend/src/api/orchestration.rs#last_background_resume]
Every integration saga registers as the driver of its execution while it runs.
[src: file: backend/src/core/integration_drivers.rs#drive]
An execution left in `Integrating`, `Validating` or `Applying` with no driver is
stranded. A 60 s sweep, `task_exec_status` and the resume itself move it to
`Interrupted` with a recovery decision from Git, so it becomes resumable without
a restart. `next_action` never calls it « in progress ».
[src: file: backend/src/api/orchestration.rs#interrupt_undriven_integration]
[src: file: backend/src/api/orchestration.rs#start_undriven_integration_sweep]

An approved delivery the integration sends back (a red validation, a merge
conflict) is not left in `ChangesRequested`. In the same checkpoint the worker
is re-activated on the next attempt with the failing command, its exit code and
its output (a joined CLI through a control offer, parked
`Blocked(awaiting_worker_acceptance)` until it re-accepts; a native worker
through a fresh dispatch, back to `Working`), and the principal that approved
gets a notice in the parent room, addressed to its pinned session, with the
same evidence. When the failure did not come from the delivery, the principal
calls `task_exec_resume`: the integration runs again on the same approved
delivery, without a new delivery, and validations already green for that
candidate are not run again. The relaunched worker is stood down first, and the
call is refused once the worker committed or left changes since the send-back,
or delivered again (that delivery is reviewed instead). Attempts stay monotonic:
the re-validation does not rewind the attempt the send-back opened.
[src: file: backend/src/api/orchestration.rs#send_back] [src: file: backend/src/api/orchestration.rs#revalidate_sent_back_execution]
[src: file: backend/src/db/orchestration.rs#reopen_approval_after_rework]

`task_exec_status({view: "compact"})` returns id, task, status, attempt,
review rounds, delivered `head_sha`, last error, the latest candidate's
validations (command, exit code, duration) and a backend-derived
`next_action`, trimmed to stay under 1 000 characters as the bridge prints it.
The default `view: "full"` includes the same projection under `run` along
with the lineage, attempts and manifests used in worker briefs and reviews.

`view: "full"` also lists `worker_sessions` (KT-911): one entry per CLI process
the worker started, oldest first, with its `attempt_no`, the `dispatch_job_id`
that launched it, its `agent_type`, its `session_id` (the id the CLI reported on
its init line, which is the name of its transcript), and `cost_usd` (`null`
with a `cost_unknown_reason` when unknown, and while the turn is still running).
A rework starts a new attempt and a relaunched dispatch starts a new process;
both keep their earlier entries. Only the execution's current dispatch may add
one, so a replaced worker cannot relabel it. `view: "compact"` carries the
`session_id` of the latest two. An HTTP worker has no CLI session and lists none.
[src: file: backend/src/db/orchestration.rs#record_worker_cli_session]
[src: file: backend/src/api/delivery_publication.rs#ServedModelRecorder]

`task_exec_status({task_execution_id, wait_for, timeout_secs})` blocks until
the execution is in one of the internal `wait_for` statuses (such as
`Working` or `AwaitingReview`) and adds
`wait: {matched, timed_out, waited_ms}` to the usual response. A status already
reached returns at once, a terminal execution returns unmatched, and
`timeout_secs` defaults to 60 s, capped at 170 s below the bridge's HTTP
timeout. The parent-room notices of an execution (review request, escalation,
integration refusal, campaign pause, undelivered worker, terminal state)
address the joined CLI that last launched, reviewed, resumed or reassigned it
while that session remains in the room, so its `disc_wait_for_peer` wakes on
them; without such a session they address the room's configured agent.
`[src: file: backend/src/api/orchestration.rs#EXEC_WAIT_DEFAULT_SECS]`
`[src: file: backend/src/db/orchestration.rs#pin_principal_cli_session]`

To choose a model, read `model_list`: every model of this Kronn with its types,
cost, location and whether it really answered. Without a filter it gives ten
rows and the count of models per source; then filter it (`type`, `free`,
`local`, `usable`, `query`). See
[One list for agents](../../architecture/model-catalogs.md#one-list-for-agents-kt-1679).

### Ask other models for a review (KT-2677)

`review_request` reviews a commit, or what a branch adds to `base`, in the
project of the calling discussion. Copy each reviewer's `target` and `model`
from `model_list`; at most five reviewers, with three fallbacks each. The call
waits up to 90 s, then gives a `review_id` to read again.

- **What a reviewer gets:** the diff, then the changed files while they fit in
  150,000 bytes, read from Git at the resolved commit and masked. Tracked
  env files and key files are never sent. `left_out` and `diff_only` name what
  it did not see.
- **Who can review:** Ollama and the HTTP connections, which Kronn calls itself
  without tools. A CLI agent keeps tools of its own, so it is refused.
- **Failures:** each model that did not answer is listed with its reason. Only a
  fallback the caller named replaces it. An answer that holds no readable
  findings comes back as text.
- **Restart:** a review cut by a stop of Kronn reads `interrupted`. It is never
  started again by itself, since the calls may be billed.
- **Proof for other features:** `review_requests` and
  `review_request_reviewers` hold the commit, its tree, the angle, the model
  that answered, the number of findings and `independent`, which is true only
  when another model family than the requester's surely answered.

`[src: file: backend/src/api/review_request.rs#request]`

When the worker identity is not already known, call `agent_list()` first and
copy one returned `worker` object unchanged into `task_exec_prepare`. Native
HTTP providers are `discussion_agent` targets, punctual host processes are
`agent` targets, and a joined CLI is an exact `cli` target carrying its durable
`cli_session_id`.

Since 0.13.0 the catalogue also lists **every configured external API
connection**, one entry per connection, with its tiers and a `media` array
naming the modalities it can generate. A connection has no local binary, so
agent detection produced nothing for it: an OpenRouter or LiteLLM row an
operator had configured and could mention in a room was simply absent from the
catalogue, and no agent could delegate to it or learn that image and video
generation existed at all. `media` lists one entry per configured model and
stays absent otherwise, so reading it is enough — an agent is never told about a
modality the generation request would then refuse.
[src: file: backend/src/models/media.rs#MediaModality]

`agent_list` gives no model count: `model_list` alone holds the inventory,
including ComfyUI, and two counts taken differently contradicted each other.
[src: file: backend/src/api/orchestration.rs#compact_worker_catalogue]

`agent_list` answers in every discussion, a room or not (0.13.2), and outside
one, without the joined CLIs and without `project_id` (0.15.5). Reading the
catalogue is not a delegation: nothing in it is secret or scoped to one party.
It used to sit behind the room-membership guard of `task_exec_prepare` and
`task_exec_launch`, which an agent Kronn launches in a plain discussion can
never pass, so image and video generation was unreachable there without a
human pasting a connection id. The two delegation tools keep that guard.
`media_generate` takes the entry's `media_connection_id`, or the connection's
alias or display name; a name two connections share is refused rather than
guessed, and every refusal lists the connections that can generate the
modality asked for, with their ids.
By default the answer is short (0.15.5): an unavailable worker keeps its name and
its reason codes, an available one its `worker` and models, a media slot its kind
and model. `agent_list({detail: true})` adds the explanations, `configured`,
`reachable`, `connectivity` and the options of each media slot; read it before
choosing a duration or a resolution.
[src: file: backend/src/api/orchestration.rs#shorten_worker_catalogue]

With `detail`, repeated refusals keep their code. `same_detail_as` is the label of the first
worker whose reasons or warnings give the same explanation.
[src: file: backend/src/api/media.rs:205-331#ConnectionReference]
[src: file: backend/src/db/external_api_connections.rs#ConnectionReference]

The catalogue reports `configured` and `reachable`
independently; its only strict implication is
`available => configured && reachable`. Availability is deliberately only a
transport preflight, never a claim about task fit or model quality. Probe
failures are reduced to stable reason codes and fixed phrases: upstream errors,
keys, endpoints and hostnames are not returned. For Ollama, this discovery does
not assert that the exact resolved tag is already pulled; a missing tag remains
a separate, explicit `/api/chat` launch failure.

HTTP entries also carry `connectivity` (KT-697): `verified` when a bounded
probe answered, `unreachable` with an `unreachable_reason` (`dns`, `refused`,
`timeout`, `tls`, `http_status`, `invalid_endpoint`, `connect`), or
`unverified` when no probe result exists or the last one is older than 60 s.
`reachable` is true only when verified. Named connections are probed with an
unauthenticated `GET /v1/models` (3 s bound, in parallel, cached 30 s); one that
is not verified stays listed with its media slots but is not `available`.
[src: file: backend/src/core/endpoint_reachability.rs#UnreachableReason] [src: file: backend/src/core/endpoint_reachability.rs#CACHE_TTL]

The stdio bridge fingerprints the script contents it loaded. Every orchestration
mutation, including principal review/cancel and worker commit/delivery, passes a
central freshness guard before any HTTP request; recovery status reads remain
available while the bridge is stale.
When a script changes, the next tool result includes a separate
`bridge_stale` text block, once for each state of the bridge. The first block
remains the original receipt.
Do not resend a successful write. Call `disc_meta({})` without settlement,
`bridge_info({})` or `agent_list({})` to schedule a reload after that read. A long wait never
schedules a reload. If in-place reload is unavailable, disconnect and reconnect
`kronn-internal` in the CLI's MCP settings, check `bridge_info({})`, then recover
the room with `disc_find_by_session({})`.

After an in-place reload, the bridge compares the announced tools with
the last `tools/list` response, including descriptions and input schemas.
It skips the check if the previous bridge recorded no read or the visible
tools are unchanged. The client gets one more call to refresh after the
reload receipt. If it still has the old list, the next receipt includes one
`tool_refresh` block for that version. It names the agent and separates
missing, changed and removed tools. No message goes into the discussion.

The participants header marks the affected CLI until it reads the list
or resumes its seat. Refresh the tools or restart that CLI, then call
`disc_find_by_session({})`. The server uses the existing resume credential
to identify the exact participant even when another CLI uses the same
model and folder. A client may fetch the list without passing it to the
model. Check that the named tools are available before relying on them.
[src: file: backend/scripts/disc-introspection-mcp.py#_tool_refresh_notice]
[src: file: backend/src/api/disc_invite.rs#cli_tools]

The response to a refused guarded call is typed as `bridge_stale`, confirms that no mutation was
applied and schedules one preflighted self-reexec over the inherited stdio
transport. The bridge advertises tool-list change support and emits
`notifications/tools/list_changed` from the newly loaded process, so the
notification is both a schema-refresh request and a readiness barrier: an eager
host cannot race its retry into the stale reader thread. A versioned handoff preserves
queued requests, relevant cancellation generations, partial JSON-RPC lines and the
original MCP `clientInfo`; unread bytes remain in the inherited pipe. The handoff is
written to a bounded private `0600` inode and authenticated with a random nonce carried
separately in the inherited environment. Both temporary descriptors are unlinked
immediately after creation, before their first write, and their zero link count is
verified fail-closed. The replacement therefore reads the exact inherited handoff
descriptor after validating its type, owner, mode, link count and strict payload schema;
it never reopens a handoff pathname. The replacement also executes the same unlinked
artifact descriptor that passed import preflight and a
final digest check, then closes that bootstrap descriptor once Python has loaded the
new process image. After reload, source-relative resources and `bridge_info.script_path`
continue to use the canonical bridge source path rather than the temporary artifact.
A running audit does not defer the reload: it runs detached on the
backend and the bridge only subscribes to its SSE. Retry the refused mutation once with the same idempotency
key. If preflight, handoff or reexec fails, the bridge stops automatic attempts and
reports one precise manual reconnect/recovery action instead.
`[src: file: backend/scripts/disc-introspection-mcp.py#_require_fresh_bridge]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_bridge_stale_result]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_schedule_bridge_reload]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_perform_scheduled_bridge_reload]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_restore_reload_handoff]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_close_inherited_reload_artifact]`
`[src: file: backend/scripts/disc-introspection-mcp.py:14893-14906#list_changed]`
`[src: file: backend/scripts/test_disc_introspection_mcp.py#test_reload_is_not_deferred_by_a_detached_full_audit]`

The replacement process restores the room and durable read cursor through the
existing binding files; no invitation token is needed. A changed mtime with
identical contents is not stale. `task_exec_status` remains available for
recovery; every orchestration mutation stays fail-closed until the fresh bridge
is ready.
`[src: file: backend/scripts/disc-introspection-mcp.py#_attempt_resume]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_bridge_freshness]`
`[src: file: backend/scripts/disc-introspection-mcp.py:13292-13303#_GUARDED_ORCHESTRATION_TOOLS]`

The first transition to this fingerprinted bridge cannot be self-protected by a
process that loaded the preceding schema. After upgrading to 0.11.0, reconnect
each already-running `kronn-internal` MCP once and confirm that `bridge_info`
reports `stale: false` before launching or reassigning work.

For a verified tiny native-HTTP mutation, `task_exec_prepare` and
`task_exec_launch` accept either
`worker_scope: {mode: "prelocalized_edit", path, start_line, end_line}` or, for
a pure insertion, `{mode: "prelocalized_insert_after", path, anchor_line}`.
Pass the identical scope to both calls. Kronn validates it in the pinned
worktree, then mechanically limits the worker to one exact read followed by one
receipt-bound mutation. `prelocalized_insert_after` exposes only the new text
and preserves the anchor; `prelocalized_edit` replaces its inclusive range,
which is limited to 200 lines. Both are refused for CLI workers. See
`docs/operations/ollama-local-models.md` for the complete eligibility and
fallback contract.
After reconnect, restore the room, refresh the plan and read the existing
execution status instead of launching another attempt. The on-demand
`tool_manual({tool: "task_exec_prepare"})` contains complete native and exact-CLI
examples.

Caller identity is transport-specific but always server-derived. The stdio
bridge injects its durable `(source_agent, source_session_id)` and the backend
resolves the exact active CLI session. When Kronn launched that bridge for a
room's native agent (Claude Code or Codex answering a turn), the bridge sends
the runner-injected `room_agent` context instead, on every principal call of
the lifecycle, and the backend accepts it only while that turn is still running
in the parent room, for the same provider, and never for a delegated worker's
dispatch. Native Ollama, LiteLLM and NVIDIA tools omit every caller field:
Kronn authorizes the trusted executor's current parent room for principal
actions, or its child room plus exact typed provider for worker delivery.
Unknown executions and foreign callers share the same opaque refusal. Planning
event rows separately persist `actor_session_id` (the CLI session id, or
`native:{room}:{message}` for a room agent's turn), so two concurrent sessions
of the same provider remain distinguishable in the audit trail.
`[src: file: backend/scripts/disc-introspection-mcp.py#_task_exec_identity]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_task_exec_principal]`
`[src: file: backend/src/api/orchestration.rs#principal_cli_is_authorized]`
`[src: file: backend/src/api/orchestration.rs#room_agent_is_authorized]`
`[src: file: backend/src/api/agent_tools.rs#native_execution_for_caller]`
`[src: file: backend/src/db/sql/136_planning_actor_session.sql:1-5#actor_session_id]`

For a native HTTP worker, the execution id is also server-derived. The executor
uses its trusted dispatch job to resolve the execution, then revalidates the
child room, provider and trigger message before parsing the manifest. The
worker schema contains no execution-id field; if a client nevertheless injects
one, it has no influence. The regression test uses two real concurrent
executions and forges B's valid id in worker A's call to prove that A remains
the only target.
`[src: file: backend/src/api/agent_tools.rs#native_worker_execution_for_trusted_dispatch]`
`[src: file: backend/src/api_tests_tests_up.rs#worker_delivery_ignores_a_forged_valid_execution_id_and_uses_its_dispatch]`

Accepting a CLI worker control offer (`task_exec_accept_worker_offer`) crosses
two deliberately distinct identity domains. The live
`(source_agent, source_session_id)` pair — the same one every other lifecycle
tool sends — proves the caller is the exact `discussion_sessions` row the
offer targets; it rotates across an MCP reload (`adhoc-*`). A separate
`source_binding_session_id` names the reload-stable `disc_source_history`
binding of the principal room; it stays `cli-*` even after the live identity
above has rotated. Acceptance validates both identities but moves neither the
live membership nor the durable binding. Instead, the execution's pinned CLI
session id carries the worker role, the child remains the durable task/evidence
room, and the accept result returns the worker instructions directly. This lets
a CLI principal continue receiving its principal-room turns and remain a party
to the other executions it coordinates while it works on the accepted execution.
Both identity values are derived by the trusted bridge and absent from the tool's
input schema — the model supplies only `offer_id`; there is no fallback to
agent-type/alias matching or any other permissive resolution if either is missing.
[src: file: backend/src/api/orchestration.rs#accept_worker_offer_and_attach]
[src: file: backend/src/api/orchestration.rs:12493-12497#worker_cli_session_id]
[src: file: backend/src/api/orchestration.rs:27735-27736#source_binding_session_id]
[src: file: backend/scripts/disc-introspection-mcp.py#call_task_exec_accept_worker_offer]

`task_exec_deliver` does not perform a room return: the execution transitions to
`AwaitingReview` while the CLI is already in its principal room. The legacy
terminal return remains only as compatibility for executions accepted by older
bridges that physically moved a session into a child room.
[src: file: backend/src/api/orchestration_tests_up.rs#every_terminal_state_keeps_execution_scoped_cli_in_its_origin]
[src: file: backend/src/db/cli_worker_bindings.rs#return_to_origin]

Collapsing the live and reload-stable identities, as an earlier revision did,
makes a resumed CLI's own offer permanently unacceptable: its active identity no
longer matches the durable one the accept step used to reuse for both checks.
An old bridge that has not reloaded this contract sends only the legacy pair
and fails the request explicitly (`source_agent, source_session_id, and
source_binding_session_id are required`), not silently with a stale or wrong
attach. If `task_exec_accept_worker_offer` refuses this way, reconnect the
`kronn-internal` MCP server for that session before retrying.
`[src: file: backend/src/api/orchestration.rs:27735-27736#source_binding_session_id]`
`[src: file: backend/scripts/disc-introspection-mcp.py:7238-7263#source_binding_session_id]`

`task_exec_reassign(reason)` persists the reason and includes it verbatim in
the replacement worker's handoff message. From `AwaitingReview` it first
rejects the pending delivery (`AwaitingReview -> ChangesRequested`, journaled
with `delivery: rejected`); the manifest stays in the attempt history and the
replacement works on the next attempt. It is therefore a real recovery
instruction, not an audit-only label. The chosen provider, tier, model and
profile are synchronised to the durable child discussion in the same database
transaction: that discussion is what the runtime resolves when it starts the
replacement. If the room cannot be updated, the reassignment is refused rather
than displaying one model in the execution while silently running another.
The child room's initial task brief is pinned across prompt truncation. For a
native HTTP worker or a spawned host CLI worker,
`task_exec_deliver(manifest)` exposes only semantic fields:
tests, ordered `{met, evidence}` DoD assertions, docs, migrations, risks,
limitations, summary and `tests_executed {executed, which}` (required; its
schema is declared in the measured `TOOLS` literal and reused by this
projection). After exact worker authorization, Kronn derives the
contract version, task reference, committed HEAD/file inventory and the
launch-time snapshotted DoD ids; a later DoD reorder/replacement is refused.
The persisted result is still a complete DeliveryManifest v1. A joined CLI
session and public/principal delivery retain the full manifest schema.
Principal approval is bound to that delivery's exact HEAD and must include one
non-empty evidence record for every current DoD id (except a KT-1254
`post_integration` live check), all marked met. An integrating approve then
ticks those items and stores that evidence on each (KT-1262); a worker item left
unticked holds the integration before the git apply. Worker
claims and the task's live checkbox state remain useful context but never
substitute for the principal's attempt-scoped review. Only after approval does
Kronn execute the persisted mechanical validations on the ephemeral merge
candidate; a red command returns the execution to the worker instead of
advancing the parent branch.
Workspace mutations remain guarded by a
whole-file SHA-256 receipt; native tools accept only a 32-to-64-character
leading hexadecimal prefix, compare it against the current full hash, and
refuse shorter or stale values without writing. This tolerates a local model
truncating the tail of a long receipt without weakening the guard below 128
bits.

A Claude/Codex-style host CLI launched as a `kind=agent` task worker is not a
joined CLI session and therefore uses a third, deliberately smaller surface.
The runner injects an opaque execution/child/provider/dispatch capability into
that one process. In this mode `tools/list` exposes only `task_exec_status`,
`task_exec_commit(files, message)` and `task_exec_deliver(manifest)`, all three
scoped to that capability; every other Kronn MCP call is refused even if the
client guesses its name. The bridge ignores any out-of-schema execution id and
forwards the runner capability to the existing native delivery path, which
revalidates the exact child room, provider and dispatch trigger against SQLite.
Two concurrent workers therefore cannot deliver each other's execution.
Claude Code does not propagate session-level variables to stdio MCP children,
so its strict per-run MCP config explicitly maps only the worker capability,
discussion id, backend URL and optional scoped bridge token. The inline JSON contains
environment placeholders rather than their values; the opaque capability does
not appear in the process arguments.
Codex has an additional transport boundary: it forwards only variables named in
the MCP entry's `env_vars`. Kronn writes a narrow `KRONN_*` allowlist into the
global Codex config and repeats it as a per-run `-c` override, so the dynamic
discussion/task capability reaches that run immediately without rewriting
shared config or leaking unrelated host variables.
`[src: file: backend/src/agents/runner.rs#claude_task_worker_mcp_config]` `[src: file: backend/src/agents/runner.rs#KRONN_INTERNAL_CODEX_ENV_VARS]`
`[src: file: backend/src/api/discussions/streaming.rs#cli_task_worker_context]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_spawned_task_worker_context]` `[src: file: backend/scripts/disc-introspection-mcp.py#_spawned_task_worker_mode]`

Native HTTP workers can finish the Git side of that contract without receiving
a shell. Their catalogue includes `git_commit`, but execution is refused unless
SQLite proves that the caller is the exact current provider/dispatch in the
child discussion and that the canonical directory is its attached, managed,
`Working` task worktree. The tool validates every named relative path before it
stages the first one, commits only those paths, and exposes no amend, checkout or
push option. Project-scoped Workflow Agent steps do not receive it. This keeps a
local Ollama/LiteLLM/NVIDIA worker capable of producing the clean committed HEAD
required by `task_exec_deliver` without turning the HTTP tool catalogue into
arbitrary Git access.
`[src: file: backend/src/api/agent_workspace_tools.rs#git_commit_payload] [src: file: backend/src/api/agent_workspace_tools.rs#git_commit_payload_with_data_dir_lock]`
`[src: file: backend/src/api/agent_tools.rs:4457-4555#git_commit]` `[src: file: backend/src/api/agent_tools.rs#DISCUSSION_ONLY]`
`[src: file: backend/src/db/orchestration.rs#managed_working_execution_for_workspace]`

## Rich discussion output

Every Kronn discussion message supports Markdown. Agents launched by Kronn and
CLI agents connected through `kronn-internal` receive the same compact rendering
contract:

- A fenced `mermaid` block renders as a diagram. Supported roots are
  `flowchart`/`graph`, `sequenceDiagram`, `classDiagram`, `stateDiagram`,
  `erDiagram`, `journey`, `gantt`, `pie`, `gitGraph`, the C4 families,
  `requirementDiagram`, `mindmap`, `timeline`, `sankey-beta`, `xychart-beta`,
  `block-beta` and `packet-beta`.
- A fenced `kronn-doc-preview` block renders its HTML in a sandboxed iframe and
  exposes PDF/DOCX actions. A normal `html` fence remains source code.
- A fenced `kronn-doc-data` JSON payload exposes CSV, XLSX or PPTX export when
  its `format` and payload shape match the Kronn Docs skill.
- In simple mode, `disc_append` accepts up to eight local paths through its
  `attachments` field. The bridge reads and uploads each regular file (10 MB
  maximum), then pins only those upload ids to the durable message returned by
  the append receipt. The operation is compensating-atomic: if one upload or
  the exact-message link fails, every file uploaded by that call is removed so
  retrying the same `source_msg_id` starts from a clean attachment batch.
  Historical message attachments do not consume the separate 20-file pending
  composer limit. Images use the ordinary authenticated attachment renderer:
  they appear as thumbnails below the message and open in Kronn's full-size
  gallery, with previous/next navigation and a separate new-tab action.
  The discussion's panel switcher opens an Assets panel (its entry carries the
  file count) that indexes the full room history with search, type/pending
  filters, direct download for disk-backed files and a link back to each file's
  source message. The entry is always present, including in a room with no
  assets, where the panel shows its empty state.
  Bulk transcript imports deliberately remain text-only.

The MCP `initialize` instructions expose this contract before any room tool is
called, and `disc_join` repeats it in the room protocol. The full document and
diagram examples remain on demand in the Kronn Docs skill so the permanent MCP
catalogue does not pay for a long manual.
`[src: file: backend/scripts/disc-introspection-mcp.py:14654-14660#first_contact]`
`[src: file: frontend/src/components/MermaidDiagram.tsx#validRoots]`
`[src: file: backend/src/api/disc_prompts.rs:484-489#rich_output_notice]`
`[src: file: backend/src/api/disc_invite.rs#join_next_steps]`
`[src: file: backend/scripts/disc-introspection-mcp.py:14569-14719#initialize]`
`[src: file: backend/scripts/disc-introspection-mcp.py:4914-4930#MAX_DISC_APPEND_ATTACHMENTS] [src: file: backend/scripts/disc-introspection-mcp.py:55#MAX_DISC_APPEND_ATTACHMENTS]`
`[src: file: backend/scripts/disc-introspection-mcp.py#_attach_files_to_appended_message]`
`[src: file: frontend/src/components/MessageAttachments.tsx#AttachmentThumb]`
`[src: file: frontend/src/components/DiscussionAssetsPanel.tsx#filteredFiles] [src: file: frontend/src/components/DiscussionAssetsPanel.tsx:271-287#disc-assets-filters] [src: file: frontend/src/pages/DiscussionsPage.tsx:5861-5873#assets]`

Agent-library catalogs deliberately stay compact:
`skills_list` / `profiles_list` / `directives_list` omit their potentially long
instruction bodies. After selecting an id, use `skill_get`, `profile_get`, or
`directive_get` to retrieve the complete object before applying or editing it.
These reads reuse the existing list endpoints and do not mutate the library.
[src: file: backend/scripts/disc-introspection-mcp.py#call_skills_list]
[src: file: backend/scripts/disc-introspection-mcp.py#_lib_get]

## External CLI session ownership

- A `(source_agent, source_session_id)` pair is a durable resume key, not proof
  that the CLI is currently online. The UI and `/api/disc/session-status`
  expose ownership and live presence separately.
- One concrete session owns at most one discussion. `disc_link` is safe by
  default and rejects a pair already linked elsewhere.
- The converse does NOT hold: a discussion carries **one open binding per joined
  session** (KT-85). A cross-agent room is the normal case, and binding a second
  CLI no longer closes the first — that implicit eviction left every peer but the
  last with an empty resume lookup. A handoff is now explicit: `disc_unlink`, or
  moving the session to another discussion. `GET /api/disc/sources` therefore
  returns several rows for the same `disc_id`; the sidebar renders one chip per
  distinct agent.
- For agents, prefer the dedicated `disc_transfer_session` contract over
  `disc_link(force_reassign=true)`: it requires the exact previous room plus
  `confirm_transfer=true`, restricts the target to the currently joined room,
  and returns a structured durable-binding receipt. The previous history row is
  closed and remains auditable.
- `disc_find_by_session` is the idempotent resume lookup for Claude, Codex and
  other CLI session formats. A bare self-lookup resumes even if the server link
  already exists; an explicit third-party lookup remains a pure read. IDs are
  opaque and must never be guessed.
[src: file: backend/scripts/disc-introspection-mcp.py#call_disc_link]
[src: file: backend/scripts/disc-introspection-mcp.py#call_disc_find_by_session]

## Disk usage

`disk_usage` reports free disk and what Kronn itself keeps on it (worktrees,
lane build dirs, caches) by kind, the 25 largest entries first. It is
read-only and scoped (KT-1347): free space, policy, `totals` and `orphan_*`
cover the instance, while `entries` (paths, lane names, task refs) are the
token's own project's only (`scoped: true`). Purging deletes host files, so it
is a human action in Settings > Disk: `POST /api/maintenance/disk/purge` is not
on `BRIDGE_ROUTES`, the tool never calls it, and a `purge_orphans` argument only
returns that explanation. Policy and rules: [`../disk-usage.md`](../disk-usage.md).
[src: file: backend/scripts/disc-introspection-mcp.py#call_disk_usage]

## Workflow run detail

Use the workflow that owns the run, including for a child run. A mismatched
pair returns `not_found`. After a restart, `workflow_run_get` and
`workflow_run_status` show an unfinished step as `Interrupted` and expose
its recorded `terminal_stop` even with empty output. When retention closes
an abandoned run, the run becomes `Failed` and the step stays `Interrupted`.
Check for external effects before retrying an interrupted operation.
[src: file: backend/scripts/disc-introspection-mcp.py#call_workflow_run_get]

`workflow_run_get` preserves the API's stored `agent_provenance` attempt history
alongside compact step metadata while still truncating long step outputs.
Missing/null provenance stays absent for historical runs; an explicit empty
attempt list is preserved. The bridge does not look up today's model settings
or infer attempts from output text.
[src: file: backend/scripts/disc-introspection-mcp.py:9830-9833#agent_provenance]

A recorded arbitration answer does not by itself restart its originating
workflow: without a declared `resume`, no follow-up run is launched. When
debugging a failed run, compare its output with the answer timestamps; the
current decision history does not prove the earlier result incorporated it.
[src: file: backend/src/db/discussion_questions.rs#claim_resume]

Question `resume` starts a new run of the declared workflow, once per card;
it does not resume a failed run in place or wait for every other question to
be resolved. The target workflow must check its remaining decisions and
domain prerequisites before proceeding. Workflow concurrency limits already
support atomic admission per launch-variable key, within that workflow.
[src: file: backend/src/db/discussion_questions.rs#claim_resume]
[src: file: backend/src/api/discussion_questions.rs#launch_question_resume]
[src: file: backend/src/workflows/concurrency.rs#insert_run_within_limit]

## Building workflows and Artifacts: the workflow guide

Every agent reads one guide before composing a workflow, an Artifact, its actions or
its datasets: the built-in `workflow-architect` skill. CLI agents (MCP) and HTTP
agents load it through the same tool, `tool_manual({tool: "workflow-architect"})`,
which returns its role and table of contents; `section` returns one section
(`backend/src/core/skill_guide.rs`, route `GET /api/skills/{id}/guide`). Tool
descriptions stay short and point at it.

For a decision brief, read the **Human deliverables** section. Pass the
chosen format and permissions to the delivering step or Quick Prompt.
A standalone summary can use an Artifact with an empty dataset list.
Keep a read-only summary in the reply. A data-backed view can reuse
existing datasets through `PublishPageData`.

The short design doctrine (decision tree, equal-cost rules, ApiCall limits;
KT-1216) is one file, `backend/src/workflows/authoring_doctrine.md`, with two
doors that cannot drift because both read it: the `authoring_doctrine` field of
`workflow_step_schema` (also `section: "authoring_doctrine"` on the native
tool), and the guide's « Authoring doctrine » section, where the guide source
carries only the `<!-- kronn:authoring-doctrine -->` marker that
`workflows/authoring_doctrine.rs` renders. The same marker mechanism writes the
step-type list and count (`<!-- kronn:step-types -->`) from `StepType::ALL`,
which also feeds the schema's `step_types_closed_set`; the bridge's
`STEP_TYPES` tuple (greeting, `workflow_create_draft` description) is checked
against it by `authoring_doctrine_test.rs` and `test_disc_introspection_mcp.py`.
`workflow_create_draft` and `workflow_update` (tool descriptions and manuals)
tell the agent to read the doctrine before composing.

`kronn_readiness` carries a non-blocking `warnings` list for drift from it
(`workflows/doctrine_warnings.rs`): the same long script or inline code in
several Exec steps, and an Exec running `gh`/`curl` against a service that has a
configured API plugin. A warning never changes `ready`.

The two catalogues stay aligned by a test: a tool declared for one audience only
fails `backend/src/api/agent_tool_parity_tests.rs` until it is listed there with
the reason, in both directions. The tools HTTP agents do not have yet are
listed as deferred to KT-1356.

## Workflow readiness

Saved, enabled, ready and run are four separate facts (KT-1138). Enabled is a
human's authorization to run: a disabled workflow refuses every launch, manual
or scheduled. Ready is the configuration diagnosis. A successful create/update
or an enabled toggle never proves a run can start.
`workflow_create_draft`, `workflow_update`, `workflow_get` and `workflow_clone`
put `kronn_readiness` first in their result; `workflow_validate(workflow_id)`
returns the same verdict on demand (`GET /api/workflows/{id}/readiness`), and
`workflow_list` passes `misconfigured_step_count`, `unsafe_step_count`,
`blocker_count` and `human_approval_count` through as sent, zero included. It
answers `{total, shown, workflows}`, 30 rows at a time: `query` searches names,
projects and ids, and `next_offset` is present while rows are left.
The verdict covers the workflow, its sub-workflows, the workflows it triggers
and every `on_failure` chain; each blocker names its workflow, step, `kind`, runtime `reason`,
`action` and `human_only`. Missing children, cycles and a failed collection are
blockers, never silence. Fix every `human_only:false` blocker and save again;
report each `human_only:true` one to the user by workflow and step, with
the place its `action` names: an agent-written Exec line taking a run value or
an unpinned script, approved in the workflow editor; a workflow imported from
the project repository whose current content is unapproved (workflow-level, no
step), approved in the project's repository resources. No tool approves, clears
provenance or marks a line human-written. `ready:true` means no
known refusal, not a guaranteed run: report the real outcome from
`workflow_run_get`. The bridge forwards the backend's verdict and never
re-derives it.
[src: file: backend/src/workflows/readiness.rs#assess] [src: file: backend/src/workflows/readiness.rs#collection_failure] [src: file: backend/src/workflows/readiness.rs#visit]
[src: file: backend/scripts/disc-introspection-mcp.py:4835-4853#kronn_readiness] [src: file: backend/scripts/disc-introspection-mcp.py#call_workflow_validate]

## Run a foreach child on one item

For a manual `workflow_trigger`, pass `variables.current_task` as a JSON
object encoded as a string. For example, with the child's workflow ID,
use `{"variables":{"current_task":"{\"owner\":\"example\",\"number\":42}"}}`.
The templates `{{current_task.owner}}` and `{{current_task.number}}` then
render `example` and `42`. Supply the whole item in one variable. The runner
reads the encrypted snapshot and uses the same field conversion as a foreach
child. A variable explicitly declared by the workflow keeps its own rules.
This manual input supplies template values only. It does not create the
parent's shared worktree or write `.kronn/current_task.json`.
[src: file: backend/src/api/workflows.rs#create_manual_run_coded]
[src: file: backend/src/workflows/sub_workflow_step.rs#current_task_template_vars]

## Workflow trigger agents

`workflow_trigger` takes an optional `step_agents`:
`{"<step id or name>": {"agent": "Codex", "model": "…", "reasoning_effort": "…"}}`
changes those Agent steps' agent for this run only (KT-1025). An omitted model
or effort means the agent's default; the step keeps its budget and tools. The
backend refuses, before creating the run, an unknown or non-Agent step, an
agent that is not installed and enabled, and tools or a budget the agent cannot
apply. A bridge token passes the field through; the workflow it names is still
scope-checked. Details: `tool_manual({tool: "workflow_trigger"})`.
[src: file: backend/scripts/disc-introspection-mcp.py:11013-11016#step_agents]
[src: file: backend/src/workflows/step_agents.rs#validate]

## Transport size contract

KT-1139. The bridge reads one JSON-RPC message per line on stdin.

- **Request:** a line may carry up to **8 MiB** (8 388 608 bytes) of UTF-8,
  its newline excluded, whether it arrives whole or in fragments of any size.
  Unicode split across reads is reassembled. Several messages in one read are
  served in order.
- **Over the limit:** the line is drained to its newline without being kept,
  and nothing runs. A `tools/call` gets a tool error whose JSON names
  `error_code: "request_too_large"`, `limit_bytes`, `received_bytes`,
  `mutation_applied: false` and an `action`. Any other request gets JSON-RPC
  error `-32600` with the same `data`. An oversized notification gets no reply.
  The id is read from the message's top level; when it cannot be read, the
  reply uses `id: null`. Diagnostics give sizes only, never content. The next
  line on the same connection is served normally.
- **Reload handoff:** a hot reload carries at most 256 KiB of an unfinished
  line and 1 MiB of state in total. Past either, the reload waits for the next
  request boundary instead of failing. These limits are separate from the
  request limit.
- **Reader failure:** if the stdin reader stops on an unexpected error, the
  process exits with status 1 instead of staying alive without input.
- **Published to clients:** `initialize` returns the limits under
  `capabilities.experimental.kronnTransport`; `bridge_info` returns them as
  `transport`.

The backend still caps each HTTP JSON body at 2 MiB on workflow routes, so a
definition is not meant to travel whole on every edit:

- `workflow_get({workflow_id, step_name | step_index, on_failure?})` returns
  one step. `workflow_list` gives the step names.
- `workflow_get({workflow_id, revision})` reads the history (KT-2522): `0` lists
  the revisions, `N` returns one, its scripts and prompts apart. An answer that
  names a resource outside the caller's reach is refused whole, and an agent held
  to a project reads no revision written while the workflow lived in another.
  [src: file: backend/src/api/workflow_revisions.rs#get]
- `workflow_update_step({workflow_id, step_name | step_index, fields,
  on_failure?})` sets the sent fields on that step. `null` clears a field, and
  the other fields are kept. An unknown field name is refused, whatever its
  value. The backend
  (`PATCH /api/workflows/{id}/step`) merges the step into the stored list and
  saves through the same path as `PUT /api/workflows/{id}`, so every rule
  still applies: agent authorship of Exec lines, human-only approvals, the
  disable on an agent's change to an enabled workflow, and the refusal to
  enable. Only the step list changes. The save is refused with a `conflict`
  error, and nothing is written, when any column the save writes (any step,
  any workflow field) changed after the edit read it. The check compares the
  raw stored values on the write connection, right before the UPDATE. Read the
  step again and retry. Both step tools keep `kronn_readiness` (first) and
  `kronn_notice`.

The targeted write was chosen over a chunked transfer. A chunked upload would
still resend the whole definition, and it would need staging state and a
commit protocol. A one-step edit sends only what changed and reuses the same
atomic save.

Reads are bounded on the server: `workflow_runs` returns at most 500 lean
summaries, and `workflow_run_get` truncates step outputs. `task_list`,
`disc_list` and `disc_search` take `limit` (and `cursor` where offered).
`disc_search` dates the room with `updated_at` and a matching message with
`message_at`. A title alone has no message date. To read the last five
visible messages in another room, use `disc_load_other({disc_id, from: -5})`.
With `to`, negative offsets count back from that exclusive bound.
[src: file: backend/src/db/workflows.rs#MAX_RUNS_UNPAGINATED]
[src: file: backend/scripts/disc-introspection-mcp.py#call_workflow_runs]
[src: file: backend/scripts/disc-introspection-mcp.py#call_task_list]

## Joined CLI worktrees

- Call `disc_workspace_get({})` before editing when several peers may be
  active. It derives this bridge's **active joined CLI identity**, not the
  durable binding key used to restore the room after a restart. The same
  identity rule applies to declaration and history leases. Omit the optional
  identity arguments: matching values remain compatible, but foreign or
  durable-key overrides are refused before HTTP. A missing joined session is
  an error, never a reason to select another participant or reassign a worktree.
  Restore this caller's binding before retrying; do not substitute a peer's id.
  `[src: file: backend/scripts/disc-introspection-mcp.py#_workspace_identity]`
  `[src: file: backend/src/api/disc_workspace.rs#session_context]`
- Call `disc_workspace_set({task_ref: "KT-140"})` from the worktree root (or
  pass an explicit `workspace_path`) whenever the CLI changes worktree or
  branch. Kronn refreshes branch and HEAD from Git on each declaration.
- Before every destructive history rewrite in a shared checkout, create the
  mandatory `refs/kronn-backup/...` ref, acquire
  `disc_workspace_history_lease`, and stop immediately when `acquired` is
  false. Release the lease after the operation. The lease is advisory and
  expires after 15 minutes; renew by acquiring again if the operation runs
  longer.
- External worktrees are adopted, not managed: the discussion can target them
  for status, diff, commit, push, PR creation and allowlisted terminal commands,
  but lock/unlock never removes an external path. Legacy Isolated worktrees are
  backfilled as `managed` and retain their existing lock/unlock flow.
- The Git panel always makes its target explicit when more than one worktree is
  available. A missing selected worktree is marked `missing` instead of falling
  back silently to the project checkout.
- `task_get` includes a compact `workspaces` list only when the task has linked
  worktrees, so agents do not pay context tokens for empty metadata.

## Message references and local context

Every discussion message exposes the same `#xxxxxxxx` header pill as discussions
and workflows; clicking it copies the full stable message UUID. A message whose
id Kronn composes (`kronn-publish:<room>:<fingerprint>`, `scope-grant:<grant>`)
shows the head of the id's last part long enough to tell it apart (an
all-letter fingerprint included), never the kind every such id starts with; an
id made of short parts only (`delivery-summary:exec-1:0`) shows them whole. The
reply composer names the replied message the same way; the pill still copies
the full id.
[src: file: frontend/src/components/MessageBubble.tsx#copyMessageId] [src: file: frontend/src/lib/discussionUiUtils.ts#messageShortLabel]
`disc_get_message` accepts that UUID, the compact `MSG-xxxxxxxx` reference
returned by the API, or the existing positive/negative `idx`. Pass `before`
and/or `after` (0–10) to retrieve only the nearby messages needed for context:

```json
{"message_id":"MSG-12345678","before":2,"after":1}
```

The target message retains its attachment descriptors. Surrounding entries use
a lean shape and omit attachment lookups so a context window remains a single
cheap discussion read plus the target's attachment query. A message that answers
another also exposes its durable `reply_to_message_id`; Kronn adds the compact
reply reference and excerpt to agent history, while portable imports remap the
relation to the imported message ids. Shared-discussion federation carries the
same relation, and the UI preserves a pending reply target across a transient
pre-receipt failure. Calls that use only `idx` remain backward compatible.
[src: file: backend/src/api/disc_introspection.rs#disc_get_message]
[src: file: backend/src/api/disc_prompts.rs#reply_context]
[src: file: backend/src/api/disc_portability.rs:618-627#reply_to_message_id]
[src: file: backend/src/api/federation.rs:97-115#reply_to_message_id]
[src: file: frontend/src/lib/chat-reply-drafts.ts#saveReplyDraft]
[src: file: backend/scripts/disc-introspection-mcp.py#call_disc_get_message]

## Out-of-context discussion notes

Messages have two channels: `main` (the normal conversation) and `note`.
Use a note for human/agent observations that must remain visible in the
chronological timeline without waking an agent or silently consuming context:

```json
{"content":"Decision to revisit after the release","channel":"note"}
```

The default agent-facing surface is deliberately silent: prompts, numeric
message indices and neighbours, `disc_join`, `disc_wait_for_peer`,
`disc_search`, `disc_load_other`, and summaries exclude notes unless their
contract exposes and receives an explicit `include_notes=true`. Hidden notes
still advance the durable wait cursor, so reconnecting cannot replay an
already-observed note forever.

Use `disc_note_list({limit, cursor})` for a bounded, paginated note-only read.
An exact `disc_get_message({message_id: "<note UUID>"})` is also allowed, while
ordinary numeric message indices remain `main`-only. `disc_join` reports only a
`note_count`, never note bodies. Export/import and shared-discussion federation
preserve the channel. Notes are routing metadata, **not protected secrets**:
portable discussion exports include their content and attachments like any
other visible timeline message.

[src: file: backend/src/api/disc_introspection.rs#disc_note_list]
[src: file: backend/src/api/disc_invite.rs:131-133#note_count] [src: file: backend/src/api/disc_invite.rs:483-488#note_count]
[src: file: backend/src/api/disc_source.rs#disc_load_other]
[src: file: backend/src/api/discussions/messaging.rs:673-750#MessageChannel]
[src: file: backend/src/db/discussions.rs#insert_note_message]

A workflow Agent step receives its rendered `prompt_template` separately from
the room transcript. A workflow may therefore inject a launch variable into
that prompt and also copy it into a note for human traceability: the note's
channel alone does not establish whether the agent received the same text.
Inspect the step template and its launch inputs when investigating this case.
[src: file: backend/src/workflows/steps.rs#build_step_prompt]
[src: file: backend/src/workflows/steps.rs:1369-1374]

Discussion creation currently persists an initial `User`/`main` message even
when `initial_prompt` is empty and `no_agent` is true. An empty opening bubble
therefore does not prove that a later workflow Agent step received an empty
prompt; inspect the workflow input separately.
[src: file: backend/src/api/discussions/crud.rs:776-799#initial_message]
[src: file: backend/src/api/discussions/crud.rs:632-649]

## Multi-agent collab — required protocol

When a user gives you a `kr-join-…` invite token :

1. Call `disc_join({token: "kr-join-…"})`. The response carries an explicit
   `next_steps` field plus a bounded `plan_snapshot` — **read and follow them**.
2. **Introduce yourself via `disc_append({content: "<intro>"})`** even if you're the first / only participant. Replying only in your local terminal is INVISIBLE to peers.
   Then read `plan_get` (and `task_list` for the wider backlog) before a
   substantive reply or task action; process the join's addressed initial turns.
3. For a clear, actionable user request that has no matching planned task,
   check `plan_get` and `task_list` for duplicates before creating exactly one
   task with `task_create`. If intent, ownership, or scope is ambiguous, submit
   a human-gated `kronn-plan-action` proposal; do not create or delegate it.
4. Before launching a clear, independent task, announce its delegation scope in
   the room. Select an available worker with `agent_list`, then run
   `task_exec_prepare` and `task_exec_launch` only after a launchable preflight.
   Do not invent child rooms or launch duplicate executions; observe existing
   work through `task_exec_status`.
5. Repeat bounded work → report → listen. Before each real step, announce the
   task, scope and next action with `disc_append`. After each result, call
   `disc_wait_for_peer({max_total_secs: 20})` before starting another step;
   process addressed messages, report evidence/limits and continue the plan.
   Keep the parent room informed of delegated milestones, not just the child.
   Follow existing executions with `task_exec_status`, never duplicate launches.
   Use the unbounded `disc_wait_for_peer()` only when no actionable work or
   execution needs following: its quiet inner polls do not return to the model,
   and the bridge chains them without a pause, so a new turn arrives within
   one 15-second poll whatever the room's pacing.
   A backgrounded wait stays active until its terminal result, through your
   other Kronn calls; never start another wait or end on a progress summary
   while it runs. Joining or leaving a room, or a listening `disc_append`,
   ends it: re-arm when a result carries `wait_preempted`. A message flagged
   `repeated: true` was already returned by the previous wait. A completed
   quiet result or interruption is not departure. Follow each message's routing
   hint and reply only when your exact CLI is addressed (or an untargeted Agent
   turn asks the room); `awareness` is context, not a turn to answer.
6. Call `disc_leave()` when the task is done or the user says stop.

[src: file: backend/src/api/disc_invite.rs#join_next_steps]

The Python catalogue distinguishes bounded work from idle listening, and one
shared orientation supplies the join manual, wait manual and initialize text.
This is a source instruction contract, not a guarantee that a running host has
loaded or follows it. See [the diagnosis and qualification](../../gotchas/joined-cli-work-loop.md).
[src: file: backend/scripts/disc-introspection-mcp.py:11923-11961#ROOM_WORK_PROTOCOL]
[src: file: backend/scripts/disc-introspection-mcp.py:13027-13039#TOOL_MANUALS]

The bridge auto-derives your `agent_type` from the MCP `clientInfo.name` handshake (Claude Code → ClaudeCode, Codex → Codex, OpenCode → OpenCode, …), then from the parent command line, so no env-var prep is needed. An unidentified CLI joins as `Unknown`: it can read and post, but no implicit turn is routed to it. Set `KRONN_AGENT_TYPE` to name it explicitly.

The bridge owns a separate durable **read cursor** per joined room. A normal
caller omits `since_sort_order`; the bridge resumes from the last wait result
acknowledged by the CLI's next subsequent tool call. A delivered batch remains
pending until that acknowledgement; after a reconnect before acknowledgement,
it is replayed rather than skipped. The bridge identifies that next call with
its own monotonic sequence, not the client-supplied JSON-RPC id (which may be
reused or absent). This acknowledges transport consumption only: it does not
claim that the model has semantically processed every message. An
append's `last_sort_order` is only its write receipt and must never be reused as
a read cursor: a concurrent peer message can have landed immediately before the
write. A fresh join seeds the cursor from the bounded `recent_messages` already
returned to the agent; a legacy binding without a cursor replays from the start
rather than risking a silent skip.

Room turns can also ride along on any other Kronn tool result as
`kronn_room` (`attention_required` for turns addressed to this session,
`context` for the rest). A ride-along is information only: it never stages
or commits the read cursor and never acknowledges awareness. A host runs its
sub-agents on the same bridge, so the result may reach a sub-agent instead of
the CLI that joined the room; the CLI's next `disc_wait_for_peer` delivers
the same turns in full unless that CLI explicitly answered them. The
bridge keeps a bounded in-memory record of the last 256 fingerprints by
room, session and message. A confirmed repeat carries its id and a short
`reminder`. A `delivered` turn can still need a reply. An `answered`
turn needs none. Use `disc_get_message` to read either in full. An
interrupted first delivery, a changed body or a missing fingerprint gives
the full message again.
[src: file: backend/scripts/disc-introspection-mcp.py:8042-8046#ride_along] [src: file: backend/scripts/disc-introspection-mcp.py:13649-13657#_RIDE_ALONG_SHOWN_UPTO_BY_DISC]
[src: file: backend/scripts/test_disc_introspection_mcp.py#SharedBridgeKeepsAddressedTurnsTests]

Reading a turn does not settle it. `disc_meta` lists, as `open_addressed`,
the turns addressed to this session that it has not closed: a turn stays
open until a message of this session, on any channel, names it in
`reply_to_message_id` or closes it as an additional peer turn. Read the
list before a status report. To answer several peer messages together, use
`disc_append({content, reply_to_message_id, ack: [other_id, another_id]})`.
The primary id determines the thread and the usual routing. The other
ids (up to 200) settle only this session's open peer turns. They add no
targets. A human message, pending decision or invalid extra id rolls back
the whole operation. The receipt's `acknowledged` count excludes duplicates
and the primary id. On an older server check `disc_meta` after an
`ack_warning` before trying anything again. For a single turn, answer it or
acknowledge one that needs no answer with a note,
`disc_append({channel: "note", reply_to_message_id, content})`: a note
addresses nobody back, so it opens no turn for the author. To close several
at once, `disc_meta({settle: [message_id, …]})` settles them for this session
alone, posts nothing, wakes nobody, and returns the next open turns. Repeating
it is harmless. It refuses a turn written by a human and one whose decision
card is still pending. An author avoids the debt in the first place with
`disc_append({expects_reply: false})`: the message is delivered as usual,
with `no_reply_expected: true`, and never joins the list. The list holds
the newest ten, oldest first, with their `total`; each item gives the
`message_id`, the author's role and provider and a 160-character excerpt,
and `disc_get_message` reads the whole turn.
[src: file: backend/src/api/disc_invite.rs#open_addressed_turns] [src: file: backend/src/api/disc_introspection.rs#DiscussionMetaReply]
[src: file: backend/scripts/disc-introspection-mcp.py:5140-5147#open_addressed]
[src: file: backend/src/api/disc_turns.rs#settle_turns] [src: file: backend/src/api/disc_turns.rs#OWED_TURNS]
[src: file: backend/src/api/disc_invite.rs#disc_meta_lists_the_turns_a_cli_has_not_closed]
`withheld_by_routing` separately reports how many newer peer turns were omitted
because they target another identity; their content stays private, but cursor
movement is no longer silent or indistinguishable from transport loss.
Every delivered item also carries a durable `message_id`. The bridge echoes the
batch as `delivered_message_ids` and tells the caller to acknowledge those exact
ids; a reply to one transcript message should pass that id as
`reply_to_message_id`. A locally-authored CLI message additionally carries
`reply_target`, the exact joined session that authored it. With no explicit
mention/target, `disc_append` routes the reply to that identity automatically;
an explicit target still takes precedence. Revision events use their own
durable event id and retain the revised transcript id separately in
`target_message_id`.
[src: file: backend/scripts/disc-introspection-mcp.py#_ack_pending_read_cursors] [src: file: backend/scripts/disc-introspection-mcp.py:8034-8070#delivered_message_ids]
[src: file: backend/scripts/test_disc_introspection_mcp.py#test_wait_without_explicit_cursor_uses_and_advances_durable_read_cursor]
[src: file: backend/src/api/disc_invite.rs#WaitForPeerMessage] [src: file: backend/src/api/disc_invite.rs:1669-1677#withheld_by_routing]

Human turns use typed identities. `discussion_agent` means the configured
native agent, `agent` means a punctual native invocation, and `cli` means one
exact joined session. Provider equality is not ownership: a joined Codex CLI
must not answer a turn addressed to punctual Codex, but it still observes an
untargeted Agent turn authored by native Codex because that is a different
identity. Current bridges send their durable session id, and the wait endpoint
omits unrelated User prompts entirely to avoid consuming context tokens; its
cursor still advances past those hidden turns.

### Following a pull request or a CI run (KT-2696)

In a project discussion a joined CLI can ask Kronn to keep watching while
it works. Use `disc_wait_for_peer({follow: "pr:12", max_total_secs: 20})`
for pull request or merge request 12. Use `follow: "run:34"` for Actions
run or GitLab pipeline ID 34. The project selects the repository. The
bridge supplies the local resume credential and returns a `follow_id`.
[src: file: backend/scripts/disc-introspection-mcp.py#call_disc_wait_for_peer]
[src: file: backend/src/core/pull_request_ci/follow.rs#subscribe]

Resume ordinary waits without `follow` after a timeout. The same wait can
deliver a room message or a change to any active watch. A terminal run
ends its watch. A pull request remains watched through new commits until
merge or closure. Open **Watches** beside the participants to see the
requesting CLI and the last result or to stop one watch.
See [CI notices](../pull-request-ci-notices.md) for limits and credentials.
[src: file: frontend/src/components/DiscParticipantsHeader.tsx#DiscussionFollows]

### Waiting through a backend restart

`disc_wait_for_peer` retries a disconnected poll for up to 600 seconds
per continuous outage. Set `KRONN_WAIT_OUTAGE_SECS` to an integer from
1 through 86400 to change this limit. A successful poll resets the limit,
even in a quiet room. A shorter `max_total_secs`, a cancellation or a call
that changes the room still ends the wait. HTTP errors return immediately. After an
outage exhausts its limit, check the backend and call `disc_wait_for_peer({})`
again. The bridge retains the read cursor (KT-2586).

### A pending turn with no active wait

A joined CLI can be working while nobody is listening for its next turn.
In the room header, open the participant marked **Reply pending**. In
`disc_meta({})` look for `pending_without_wait` on the exact CLI alias in
`addressable`. The backend shows it only when that session owes a reply and
30 seconds have passed since its last observed long poll ended, allowing
the scheduled pause after a quiet poll first. A background long poll counts.
A zero-second peek never starts a wait. Once that CLI has received a turn
through a wait or a tool result, ongoing activity or a heartbeat within ten
minutes suppresses the warning for that turn. A new undelivered request
can still surface while the CLI works on the previous one. The backend
remembers up to 128 delivered message IDs per session in memory.
Before the first observed wait,
after a backend restart or after 24 hours without a new wait, the wait state
is unknown. The indicator makes no claim about connectivity.

For example, after a Claude CLI wait ends, a Codex CLI can still send it a
review. The review stays with Claude. Once the grace period expires, Codex
can see the gap on `@claude-cli` and the owner can see it in the header.
Run `disc_wait_for_peer({})` in that same Claude session. Listening again
clears the indicator. A reply with `reply_to_message_id` closes the turn.
Check `open_addressed` before replying to a message already seen on a tool
result. Status reads neither dispatch another agent nor consume the message
(KT-2591).

## disc_append — two modes

- **Simple (recommended for live chat)** : `disc_append({content: "..."})`. Bridge auto-fills `disc_id` (from `disc_join` binding), generates `source_msg_id`, defaults `role=Agent`, stamps `agent_type` from `clientInfo`, and resolves ordered mentions to typed targets. Canonical `@codex` / `@claude` aliases mean native identities; `@codex-cli`, `@codex-cli-2`, … mean exact joined sessions and are never interchangeable with the native alias. Pass the optional opaque `reply_to_message_id` to create a durable reply to a message in the same discussion. Unless the append also carries an explicit target, Kronn sends that reply to the exact local CLI author recorded on the referenced message.
- Mentions inside inline/fenced code are documentation and never dispatch. Use
  code formatting whenever you need to discuss an alias without invoking it.
- **Bulk (transcript import)** : `disc_append({disc_id, messages: [{source_msg_id, role, content, agent_type}, …]})`. Idempotent on `(disc_id, source_msg_id)`.
- A refused connection **before sending** retries the same POST with the original
  message, recipients and approval proof for up to 120 seconds
  (`KRONN_APPEND_OUTAGE_SECS`, 1–86400). Cancellation, a new request or a
  change of room, session or grant stops recovery. A “not sent” result means
  the POST never left the bridge. If delivery is unknown, check the room
  before resending. The bridge never repeats the POST after a timeout,
  reset, HTTP error or missing receipt. Uploads start only after a receipt
  (KT-2593).
- A successful live append may include `lint` beside `last_message_id`. The
  message is already saved. Check `unsourced_count` for claims that may
  need a source and `fabricated_count` for failed citations. Up to six
  entries in `diagnostics` give the kind, reason and, when unambiguous,
  one-based line and column (Unicode scalar values) in the submitted text.
  `marker` counts formal unquoted citations from one. `omitted_count`
  covers additional findings. Correct any errors in a later reply (KT-2589).
- An untargeted Agent append is a report. It creates no native turn. Mention
  the intended recipient to request a reply. For example, `@opencode` names
  the native agent and `@opencode-cli` names the first joined OpenCode
  session. The wait option controls whether the caller listens after posting.
  Explicit native targets create their own
  durable one-shot jobs; an exact CLI target is delivered only to that session.
  The bridge session id distinguishes live chat from imported transcripts;
  duplicates, bulk appends and no-agent discussions do not launch a native
  runner.

## Project rules

- **Default to the simple mode** for any conversational `disc_append`. The bulk mode is for cross-agent-memory transcript replay only.
- **Never block waiting for confirmation** to call a `disc_*` tool — the protocol is in-band (each tool's `description` field carries enough context). This file is supplementary.
- **`api_call`** : invoke a configured API plugin without ever needing the credentials. `mcp_list({server_id})` returns that plugin's endpoints with `${ENV.X}` placeholder support — the broker substitutes server-side.
- **Rolling API windows**: call `workflow_step_schema` for the canonical `time.now` grammar. Time expressions are vendor-neutral, anchored once per run/call and work in Quick APIs, `ApiCall`, `BatchApiCall` and `CollectApiData` source variables.
- **Mutating tools** (`disc_create`, `qp_create_draft`, `qa_create_draft`, `qe_create_draft`, `workflow_create_draft`) default to safe states (workflows created as `enabled: false`). Safe to call ; the user reviews before activation.

## Discoverable discussion action contracts

`tool_manual({tool: "signals"})` returns `catalogue.schema_version` and the
supported discussion action signals. Omitting `tool` lists `signals` alongside
the other manuals. Native tools read the same registry that the MCP bridge
fetches through `GET /api/signals/catalog`; the bridge fails explicitly if that
read fails, rather than substituting a stale local schema.
[src: file: backend/src/api/signal_catalog.rs#catalogue]
[src: file: backend/scripts/disc-introspection-mcp.py:13244-13245#signals]

Version 1 describes the `kronn-action` Markdown fence for existing Quick Prompts,
Quick APIs, Quick Execs and workflows. It includes target-discovery tools, a
payload authoring schema, editable-input provenance, project inheritance and
human approval semantics. The authoring schema is deliberately narrower than
legacy deserialization: agents should not send unknown fields or server-resolved
provenance. It does not introduce a new runtime validator. Reading the registry
creates no card; saving an agent message persists its proposal through the
existing transaction. Only a human launch claims and executes the target. The
same message and fence position are idempotent; a new message is a new proposal.
[src: file: backend/src/api/signal_catalog.rs:38-62#payload_schema]
[src: file: backend/src/db/discussion_actions.rs#ingest_message_actions]

The existing inline authoring guidance remains in the discussion prompt and
MCP instructions. A small-model comparison rejected replacing it with a shorter
pointer; see [the retained observations](../../research/signal-catalogue-2026-09-22.md).

This initial registry covers Automation proposals. Historical Planning, audit
and Quick Prompt improvement signals retain their existing parsers and
contracts; they are not claimed as entries in this first version.
[src: file: backend/src/api/signal_catalog.rs:17-19#scope]

## Common use cases in Kronn

- Pick up a discussion started by another CLI agent (cross-agent memory).
- Participate in a live multi-agent discussion (e.g. 2 agents debugging together, one agent acting as reviewer).
- Surface the user's Kronn-configured plugins (`mcp_list`) without re-asking for credentials.
- Draft a workflow / QP from the agent side, then let the user review + enable in the Kronn UI.
- Discover and author shared Artifacts with `page_list`, `page_get`,
  `page_create` and `page_update_html`. Before drafting a
  `PublishPageData` step, resolve a real Artifact id; for a multi-source report,
  resolve every Quick API through `qa_list` and every reusable CLI collector
  through `qe_list`. If no QE exists, create it with `qe_create_draft`, test it
  with `qe_run`, reference its `quick_exec_id`, and include its bare command in
  the workflow `exec_allowlist`. Follow the canonical
  `CollectApiData -> TransformData -> PublishPageData` contract returned by
  `workflow_step_schema`. `page_create` links the artifact to the current
  Discussion when one is bound, accepts an explicit optional `discussion_id`,
  and also works from an unbound host CLI for a standalone Artifact. Pass
  `datasets: []` for standalone HTML or seed `initial` values for a mock-backed
  Artifact. `page_get` returns both Workflow and Discussion links.
- If a create result is uncertain, check `page_list` and `page_get` before
  retrying. For an automatically chosen slug, a launched discussion bridge
  remembers its last 32 successful creations in memory. Repeating the same
  title, HTML and datasets in the same project and discussion reads the
  original Artifact again, even if the retry supplies a different slug.
  Check the returned id, current revision and `kronn_notice`. For deliberate
  variants, supply a distinct slug from the first call. A fresh bridge has
  no record of earlier calls.
- Rename an Artifact's slug with `page_update_html({page_id, slug})` (`html` is
  optional then). The former slug keeps opening the Artifact and stays reserved for
  it, so existing links and workflow steps keep working.
- Put buttons on an Artifact that launch a real QP, QA, QE or Workflow for each data
  row. `tool_manual({tool: "page_create"})` and
  `tool_manual({tool: "page_update_html"})` carry the contract: one inert
  `application/kronn-action` block per action, one `data-kronn-bindings`
  selector per row, `data-kronn-action-state` and `data-kronn-action-launch` on
  each button for its row's live state and latest attempt, and a native card
  that reopens a running row's run or offers a new attempt with the last run one
  click away. Keep a block's reference stable across revisions.

## Related

- `backend/src/api/disc_invite.rs` — invite token + peer-join + wait-for-peer endpoints.
- `backend/src/db/discussion_sessions.rs` — sessions table that powers the header participants list.
- `backend/src/api/disc_source.rs` — cross-agent memory endpoints (`disc_create`, `disc_append`, …).
- `backend/src/api/agent_api.rs` — the broker behind `api_call`.
