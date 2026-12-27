# HTTP model-provider transport (KT-545)

Companion to [`docs/design/adr-004-http-transport.md`](../design/adr-004-http-transport.md),
which is the source of truth for the design rationale. This page is the
operator-facing "how does a target actually resolve / what changed / how do
I debug it" view.

## What this is

LiteLLM, NVIDIA and any number of named Custom OpenAI-compatible connections
(configured in Settings → Agents → External API, KT-339) all dispatch over
the same shared HTTP chat path, owned by `backend/src/http_transport.rs`.
This is a distinct transport from ACP (`docs/operations/acp-adapters.md`) —
it never becomes an ACP runtime or an MCP server just because it streams
model output.

## Codec

Every HTTP-chat agent (`LiteLlm`, `Nvidia`, `Custom`) speaks the
OpenAI-compatible `/v1/chat/completions` wire (`OpenAiCodec`); `Ollama`
speaks its own native `/api/chat`. The choice is made once, explicitly, by
`http_transport::resolve_chat_codec` — there is no per-connection codec
override today.

## Repository mutations and audit usage

After a successful workspace mutation, HTTP runs invalidate their cached file,
search and Git observations. This applies to audit and general runs as well as
orchestration workers. Non-worker runs restore readers withdrawn
for repetition only; exhausted call budgets and open error circuits still
apply, and effectful calls remain cached. Workers retain their separate bounded
finalization policy. This prevents a post-edit verification from receiving the
pre-edit file or a repetition refusal (KT-948).
[src: file: backend/src/agents/runner.rs:801-844#observation_readers_to_restore]

The HTTP runner also publishes structured input/output and reported cache-token
counters through `AgentProcess`, which Full and partial audits consume. Each
provider response contributes once, even when a stream repeats cumulative usage
frames. Unreported usage stays unknown. Sums cover reported values only; they
are not an independent billing reconciliation.
[src: file: backend/src/agents/runner.rs:10838-10849#cached_prompt_tokens]
[src: file: backend/src/agents/runner.rs:2324-2331#reported_usage_counters] [src: file: backend/src/agents/runner.rs:12522-12544#task_usage]
A cost the provider reports itself (OpenRouter's `usage.cost`, requested with
`usage.include` on OpenRouter only; Claude Code's `total_cost_usd`) is summed
per response as integer micro-USD and exposed by `reported_cost_usd_micros`;
`None` means unknown, never zero (KT-997). If any response of the run reported
no cost, the sum is partial and the run's cost is `None` as well.
[src: file: backend/src/agents/chat_codec.rs:162#cost_usd_micros]
[src: file: backend/src/agents/runner.rs:9964-9970#request_provider_cost]
[src: file: backend/src/agents/runner.rs:2321-2326#cost_incomplete]
[src: file: backend/src/api/audit/full.rs:2244#reported_cost_usd_micros]
[src: file: backend/src/api/audit/drift.rs:1397#reported_cost_usd_micros]

Audit executors have a separate bounded policy: 64 calls per file mutation tool
(`write_file`, `edit_file`, `edit_lines`, `insert_after_line`), 48 for
`search_text`. Other budgets, context-sized round caps,
timeouts, identical-call protection and error circuits remain active. When an
artifact check fails after a ceiling, the step warning records the ceiling
alongside the missing-output reason. Reaching a search ceiling alone does not
fail an otherwise valid artifact (KT-951).
[src: file: backend/src/agents/runner.rs:26-27#MAX_AUDIT_SEARCH_CALLS]
[src: file: backend/src/agents/runner.rs:685-710#max_calls_for_tool]
[src: file: backend/src/api/audit/validation.rs:240-280#with_http_diagnostics]

Hosted OpenAI-wire models (LiteLLM, NVIDIA, Custom, OpenRouter) send no
`num_ctx`, so their context pressure is measured on a bounded step budget:
the smaller of the advertised window and 128 000 tokens
(`KRONN_HTTP_STEP_CTX_BUDGET`). Workers finalize and audits open their write
window at 75 % of it [src: file: backend/src/agents/runner.rs:107-108#WORKER_CONTEXT_PRESSURE_PERCENT]. An audit step also opens its write window once it has
spent 1 500 000 cumulative input tokens (`KRONN_HTTP_AUDIT_STEP_INPUT_BUDGET`;
the estimated prompt counts when the provider reports no usage). Tool results
are not clamped on this wire, and discussion round caps still follow the
advertised window (KT-998).
[src: file: backend/src/agents/runner.rs:9975-9977#HOSTED_STEP_CTX_BUDGET]
[src: file: backend/src/agents/runner.rs:9979-9981#HOSTED_AUDIT_STEP_INPUT_BUDGET]
[src: file: backend/src/agents/runner.rs:14822-14837#audit_budget_spent]

Full audits check changed documents against the final documentary gate during
each step. Comma-bundled file references (including a repeated `file:` prefix)
are split only when every individual path and line resolves; fenced examples are
never touched, a human-owned section is normalized like the rest and its owner is
asked to reconfirm it, and a document Kronn does not own is reported, never
rewritten. Originals are saved by content hash under
`.kronn/audit/citation-originals/*.bak`, outside the audited `docs/`. Remaining blockers receive at most two
agent correction attempts, with existing human-section protection. Invalid
paths and ranges still block validation. Retry usage is included in the step
total (KT-952).
[src: file: backend/src/api/audit/document_repair.rs:815-889#split_verified_citations]
[src: file: backend/src/core/audit_state.rs:11#CITATION_ORIGINALS_DIR]
[src: file: backend/src/api/audit/full.rs:2560-2590#check_attempt]
[src: file: backend/src/api/audit/full.rs:1900-1904#max_attempts]
[src: file: backend/src/api/audit/anti_hallu_enforce.rs:28#MAX_ATTEMPTS]
[src: file: backend/src/api/audit/document_repair.rs:439-446#feedback]

An incomplete dimension-coverage matrix also receives targeted feedback in a
Full audit after the agent exits successfully. This shares the same three-attempt
budget as documentary correction; it does not add another retry budget. Resume
recomputes the matrix failure from the current index before its first attempt.
Invalid tables remain blocking, provider errors do not trigger this correction,
and existing TD files and human sections remain protected (KT-956).
[src: file: backend/src/api/audit/validation.rs:107-128#coverage_repair_feedback]
[src: file: backend/src/api/audit/full.rs:2451-2470#coverage_repair_feedback]

A failed provider launch finalizes the step with its error and elapsed time.
If a corrective attempt had already consumed tokens, that usage remains in the
persisted step and its terminal SSE event; an unmeasured launch stays unknown.
[src: file: backend/src/api/audit/full.rs:3008-3055#previous_attempt_usage]

A provider error during a step also survives in its persisted warning and SSE
recap. HTTP status 429 is identified as a rate limit or exhausted quota, not as
evidence that tool calling is unsupported. Only typed status metadata enters
this diagnostic; provider response bodies and endpoint URLs are excluded.
Partial files remain in place. This failure does not automatically retry the
request after tool execution or replay that effect (KT-955).
[src: file: backend/src/agents/http_diagnostics.rs:36-50#failure_summary]
[src: file: backend/src/api/audit/validation.rs:240-280#with_http_diagnostics]
[src: file: backend/src/agents/runner.rs:10887-10889#HTTP_PROVIDER_MAX_ATTEMPTS]

A request that fails before any HTTP status names, for each attempt, what
ended it, after how long, and the transport error chain without the URL. A
refused connection, a host name that did not resolve or a connect timeout reads
« unreachable ». A request timeout, a reset or a server closing the
connection reads « ended without an answer », and the discussion card then does
not send the reader to check the network. A retried HTTP answer (503, 429…) is
listed among those attempts with its status, so a server that answered once is
never reported unreachable. A timeout reported by reqwest can also come
from the operating system. The message names the phase and retains the
underlying error. Kronn names its own deadlines when it enforces them
directly, as with the first-token watchdog. It does not retry a request
timeout or a transport failure after at least 30 s (KT-2462, KT-2671).

The final gate also invalidates the relevant step rows so Resume names earlier
documents that failed after their agent returned success. Recovery rechecks the
actual files, including runs made before this fix. Auxiliary documents with no
durable writer attribution are explicitly assigned to the founding step's
repair prompt. A corrected reference establishes existence, not factual truth.
A blocker is charged to the step that introduced it (blocking set diffed
around each step, kept in `.kronn/audit/document-blame.json`), so a document no
step targets is redone with the step that wrote it, not with the founding
step (the baseline is taken before any write of the step, the cross-agent
path's included); and a step is blocked only by diagnostics absent before it ran
(`documentary_preexisting` reports the others) unless the recovery plan hands
them to it (KT-1306).
[src: file: backend/src/api/audit/document_repair.rs:303-339#recovery_plan]
[src: file: backend/src/db/audit_runs.rs:1563-1581#invalidate_documentary_steps]

A `TypedSchema` step sends its envelope schema as `response_format` with
`strict: false` on the OpenAI wire: the envelope does not satisfy OpenAI's
strict subset, and Kronn validates the extracted data itself. See
[TypedSchema on the OpenAI wire](../gotchas/typed-schema-openai-strict-mode.md).
[src: file: backend/src/agents/chat_codec.rs:201-208#response_format]

## Pre-dispatch capability check

If a named connection's live catalogue (Settings → test a connection) tags a
model with capabilities that exclude `"chat"` — for example a video-only
model like `bytedance/seedance-2.0-mini` — a launch targeting that model is
refused *before* any request reaches the provider, with a structured
diagnostic (`CatalogPreflightFailure`, `reason: "unsupported"`). A model the
catalog has never seen (never tested, or a hand-typed override) is not
blocked — only a positive capability mismatch refuses.

These launch paths reuse `model_catalog::preflight_check`, but their refusal
presentation differs. Discussions and Quick Prompts return an API diagnostic;
workflow execution records a failed preflight result and emits a run error.
The shared gate does not imply an identical UI card on every surface.

## The discussion's sticky connection

Every discussion whose primary agent is a named connection persists that
connection on the `discussions.connection_id` column (migration 166), set at
creation and updated whenever the discussion's agent is switched via the
ChatHeader picker. This is what an *ordinary reply with no explicit
`@mention`* resolves through — before this column existed, only the very
first message of the discussion reliably carried its connection; every
plain follow-up reply lost it and failed to dispatch.

Switching a discussion's agent to a different `AgentType` (not `Custom`, not
`LiteLlm`/`Nvidia`) automatically clears the stored connection unless the
same request also sets a new one, so a stale connection id never lingers
under an unrelated agent.

## Surfaces with connection-aware targets

- **Discussions** — New Discussion, mid-thread `@mention` (the backend
  resolves aliases server-side regardless of frontend autocomplete), and the
  ChatHeader picker (now `availableTargets`-aware). A human turn's punctual
  target or `@mention` of a connection agent queues its dispatch on that
  connection, on a send and on an edit alike, so it runs in a room led by
  another agent too. Each dispatch carries the connection of the target that
  produced it, never one matched from the turn's targets by position, so two
  connections addressed together each keep theirs. The principal's dispatch
  carries none and reads the room's sticky connection at launch (KT-2512).
  An agent's turn posted through `disc_append` does the same: each connection
  agent it names gets a dispatch on its own connection, and the `peer:` dedupe
  key names that connection, so two of them no longer fold into one (KT-2515).
  [src: file: backend/src/db/discussions.rs:1970-1982#human_turn_dispatch]
- **Quick Prompts** — connection picker already existed (KT-339/486).
- **Compare** — the AI judge and prompt-improver launch now accept an
  optional `connection_id`, validated against the chosen `agent` the same
  way every other surface is.
- **Orchestration (multi-agent debate)** — each participant is now an
  `OrchestrationParticipant { agent_type, connection_id }` instead of a bare
  `AgentType`, so two different named connections can both appear in one
  debate without colliding on `AgentType::Custom`.

## Workflow Agent steps with a `room_id` (KT-1244)

An HTTP Agent step (`Ollama`, `LiteLlm`, `Nvidia`, `Custom` — any provider on
this transport, OpenRouter included) accepts `room_id`, at save and at launch,
like a Claude Code or Codex step: the provider stays a free choice. It has no
bridge process, so there is no `KRONN_WORKFLOW_STEP_CONTEXT` exchange; the
orchestrator, which already runs this agent's tools in-process, makes the step a
member of the room itself when it activates it. The membership is the KT-793
one: the same `workflow_step_room_sessions` row, ended with the step and
revoked at backend boot, and the room shows the step working (KT-883).
`[src: file: backend/src/workflows/step_room.rs:582-615#join_http_step]`
`[src: file: backend/src/api/workflows.rs:775-782]`

Only then does the step's native catalogue carry three room tools, bound to that
room: `disc_read`, `disc_append` (main channel; this is also how a
`kronn-question` card is published) and `disc_question_list` (the same contract
as the bridge's: pending questions or the answer of an exact `key`; absence is
not consent). The schemas are closed: a `discussion_id` naming any other
discussion, or any undeclared field, is refused, and the bridge-token gate
decides the two writing/asking tools on the room the step owns. What the
step posts is authored by the step's provider, not by the room's agent. A step
without a `room_id` is offered exactly the workflow catalogue it had before,
because every tool declaration costs a small model context. The model-facing
behaviour is the same as for a joined CLI; see
[kronn-internal.md](mcp-servers/kronn-internal.md) for the full contract.
`[src: file: backend/src/api/agent_tools.rs:1916-1918#catalogue]`
`[src: file: backend/src/api/agent_room_tools.rs:19-65#declarations]`

## Known limitations

- **Preflight remains caller-owned.** Each launch surface must pass the actual
  runtime target to `model_catalog::preflight_resolve` (`preflight_check` is its
  blocking-only wrapper). Orchestration and
  Workflow Agent steps fail closed when their named connection cannot be
  resolved. Orchestration resolves and checks a fresh connection/model snapshot
  immediately before each launch. A future
  centralized guard can make this invariant structural once the agent runner
  is available for that refactor.
  [src: file: backend/src/core/model_catalog/mod.rs:1583-1590#preflight_resolve]
  [src: file: backend/src/api/discussions/orchestration.rs:66-132#checked_launch_connection]
  [src: file: backend/src/api/discussions/orchestration.rs:768-776#checked_launch_connection]
  [src: file: backend/src/api/discussions/orchestration.rs:679-687#checked_launch_connection]
  [src: file: backend/src/api/discussions/orchestration.rs:1106-1114#checked_launch_connection]
  [src: file: backend/src/workflows/steps.rs:1697-1737#resolve_step_connection]
  [src: file: backend/src/workflows/steps.rs:1857-1914#preflight_workflow_launch]
- **Mid-thread `@mention` autocomplete doesn't suggest connection aliases.**
  The composer's autocomplete only lists built-in agents; typing a
  connection's exact alias (e.g. `@groq`) still dispatches correctly — the
  backend resolves it independently of what the UI suggested — but nothing
  prompts the user to type it.
- **Stored provider API keys are encrypted since 0.14.3, with residuals.**
  A connection's `credential_slug` resolves an `ApiKey` of the live
  configuration; `config::save` stores those keys encrypted with the instance
  key in the `stored_credentials` table and writes `config.toml` without them
  (KT-1007). What stays open: on a host with no keychain and no verified
  recovery passphrase, the key sits in `config.toml` next to the data it
  decrypts; a locked or missing key at boot leaves pre-migration plaintext in
  `config.toml` until restored; a set-aside `config.toml.corrupt.<timestamp>` is
  encrypted whole (or reduced to its key line when no key store holds a key). See
  [key-management.md](key-management.md) and
  `docs/inconsistencies-tech-debt.md` (TD-20260901).
  [src: file: backend/src/core/credential_store.rs:136-153#encrypt_rows]
  [src: file: backend/src/core/credential_store.rs:347-350#sync_for_save]

## Troubleshooting

- **"The selected external API connection is unavailable" on an otherwise
  working discussion:** check the discussion's agent — if it's `Custom` and
  was switched away from and back without re-selecting the connection in the
  picker, `discussions.connection_id` may be unset. Re-select the connection
  from the ChatHeader picker.
- **A model that used to work now gets refused pre-dispatch:** re-test the
  connection (Settings → External API → Test). If the provider's catalogue
  now tags that model as image/video-only, the refusal is correct — pick a
  chat-capable model for that connection's tier.
- **HTTP 402 / billing error during a connection test:** check the provider's
  API account balance and billing, then test again. This is handled for every
  preset during catalogue discovery, OpenRouter key validation and model
  invocation. It stops the test immediately: later model errors cannot hide
  the billing failure. The form and saved connection card show a translated
  message; provider response bodies and credentials remain private.
  [src: file: backend/src/api/external_api_connections.rs:1397-1403#PAYMENT_REQUIRED]
  [src: file: backend/src/api/external_api_connections.rs:629-635#PAYMENT_REQUIRED]
  [src: file: backend/src/api/external_api_connections.rs:712-716#ChatProbe]
  [src: file: backend/src/api/external_api_connections.rs:775-795#failure_response]
  [src: file: backend/src/api/external_api_connections.rs:889-900#assemble_tier_report]
  [src: file: frontend/src/components/settings/ExternalApiSection.tsx:415-416#billing_error]
  [src: file: frontend/src/components/settings/ExternalApiSection.tsx:1205#billing_error]
  Xiaomi MiMo returns HTTP 402 (`insufficient_balance`) when generation lacks
  credit, even when the key can load `/v1/models`. Previously the generic
  fallback could hide this behind a later HTTP 400 from a TTS model.
  [src: url: https://mimo.mi.com/docs/en-US/api/guidance/error-codes]


## Discussion attachments (KT-946)

Ordinary HTTP discussion turns load the room's image attachments separately
from its text context. A model with the catalogue capability `vision` receives
OpenAI `image_url` data-URL parts (LiteLLM, NVIDIA and named connections), or
Ollama `images` base64 values. Settings → model catalogue exposes **Vision
(read images)** independently of the `image` generation capability. Provider
image-input declarations also populate it; without a catalogue declaration,
Ollama `/api/show` and LiteLLM `/model/info` may confirm vision for the exact
model. A missing declaration never causes an image to be sent speculatively.
[src: file: backend/src/agents/vision.rs:520-551#attach_to_chat_body]
[src: file: backend/src/agents/vision.rs:145-169#ollama_show_vision]
[src: file: backend/src/api/discussions/streaming.rs:3514-3555#http_context_images]

Every withheld image is named in the model's context with an explicit instruction
not to describe its contents, and a way for the user to supply the information.
PNG, JPEG, GIF and WebP are supported. The eight most recent attachments are
eligible, bounded to 5 MiB per transmitted image and 12 MiB in total before
base64. Uploads up to 10 MiB that exceed the transmission limit are decoded
under allocation/dimension limits and downscaled to PNG, preserving the original
file. Failed decoding or remaining limits produce the same explicit withholding
notice. Transmission/downscaling counts are logged without the image payload.
Prompt estimates count a bounded image allowance instead of base64 text bytes.
[src: file: backend/src/agents/vision.rs:40-56#MAX_IMAGE_BYTES]
[src: file: backend/src/agents/vision.rs:451-511#withheld_sentence]

The notice names every attached image by filename and context file id; the id
is the value for `media_generate`'s `reference_asset_ids`. `media_generate` also
accepts the exact filename of exactly one image of the same discussion, and an
unknown reference is refused with the list of this discussion's usable images.
A refused generation is reported to the runner as a failed tool call.
[src: file: backend/src/api/media.rs:2506-2522#unknown_reference_error]

`read_file` accepts only file paths registered to the current discussion, even
without a project. This exception grants no directory listing or writing rights;
`.kronn/context-files` remains read-only inside a project too. Symlink
attachments are refused. Unrelated files outside the workspace keep the existing
refusal. Images are never returned as lossy text by `read_file`.
[src: file: backend/src/api/agent_tools.rs:4267-4299#read_attached_file]
[src: file: backend/src/api/agent_workspace_tools.rs:1902-1946#read_attachment_payload]

CLI agents retain the existing attachment prompt: an image's path and an
instruction to inspect it with their own image/file tools before describing it.
Kronn does not claim that every CLI/model can decode every format. The HTTP
image parts described here apply to ordinary discussion turns; workflow Agent
steps do not implicitly import attachments from an unrelated discussion.
[src: file: backend/src/core/context_files.rs:788-811#build_context_prompt]
