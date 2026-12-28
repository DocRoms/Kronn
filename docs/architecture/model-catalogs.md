# Dynamic model catalogs

Kronn resolves selectable models from one durable catalog contract. The
catalog is independent from the transport used to execute the model.

## Stable identity

The canonical key is `(runtime_target_id, model_id)`:

- a CLI family uses `agent:<canonical-slug>` (`agent:codex`,
  `agent:opencode`, …);
- a named OpenAI-compatible connection uses its immutable database id as
  `http:<connection-id>`;
- `agent_type` is projection metadata for existing UI/runner code, never a
  namespace;
- direct CLI and ACP are routes to the same `agent:*` identity.

Consequently two HTTP connections may expose the same provider `model_id`
while keeping independent freshness, capabilities and tier assignments.
[src: file: backend/src/db/sql/162_model_catalog.sql:1-25#model_catalog_entries]
[src: file: backend/src/db/model_catalog.rs#canonical_id]
[src: file: backend/src/db/model_catalog.rs#http_runtime_target_id]

## Resolution and reconciliation

The resolution order is live discovery, last valid cached snapshot, manual
operator entry, then the one-time migrated seed. A successful refresh merges
on the canonical identity. It preserves the operator alias and tier choice,
updates technical capabilities from the live source, marks disappeared models
`cached` + `unavailable`, and reactivates the same row when it reappears.
Failed refreshes keep every last-known row intact, downgrade `live` provenance
to visibly stale `cached`, and record a normalized target-level error. A
provider failure does not claim that an individual model disappeared.
[src: file: backend/src/models/model_catalog.rs:1-8#Resolution]
[src: file: backend/src/db/model_catalog.rs#reconcile_live]
[src: file: backend/src/db/model_catalog.rs#record_refresh_failure]

The former runtime literals are inserted once during startup and the runner's
hot-path tier lookup is then projected from catalog rows. Editing the manual
catalog refreshes that projection; removing a migrated/manual row therefore
does not make a hidden hard-coded fallback reappear.
[src: file: backend/src/core/model_catalog/mod.rs#refresh_runtime_cache]
[src: file: backend/src/core/model_catalog/mod.rs#migrate_hardcoded_catalog_once]
[src: file: backend/src/api/model_catalog.rs#update_manual]
[src: file: backend/src/api/model_catalog.rs#delete_manual]
[src: file: backend/src/agents/runner.rs#resolve_model_flag]

A named HTTP connection that was read once is read again before a launch when
its listing is older than the CLI catalogues' TTL (KT-2058). This read calls no
model. A listing that fails or is empty changes no row and refuses no launch:
the next attempt waits for the TTL.
[src: file: backend/src/api/external_api_connections.rs#refresh_stale_listing]

A 404, a 410 or a proxy's own denial from an HTTP chat agent marks the model
unavailable on the connection it ran on, whatever launched it: a discussion, a
debate, a workflow step, a shadow or a merge. An answer clears the mark, and so
does a passing « Test » of the connection. Ollama is left out, because its list
is what is installed.
[src: file: backend/src/api/lite_llm.rs#note_refused_launch]

Workflow readiness reports `model_unavailable` for an Agent step on such a
model, and the run refuses it before any request. A shadow on one gives the
`shadow_model_unavailable` warning and is skipped with that reason.
[src: file: backend/src/workflows/readiness.rs#model_findings]

## Discovery boundaries

- ACP runtimes negotiate a throwaway session and read its configuration
  options without sending a prompt.
- Codex uses `codex app-server` and its machine-readable `model/list` result,
  including supported reasoning efforts.
- Named HTTP connections reuse the bounded authenticated connection test and
  capability metadata from the provider. OpenRouter's chat, image and video
  catalogs are deliberately separate (`/v1/models`, `/v1/images/models`,
  `/v1/videos/models`); they are merged by exact model id and persisted under
  `http:<connection-id>`. NVIDIA capability metadata is read from its model
  records. A saved media slot never invents a capability.
[src: file: backend/src/core/model_catalog/acp_discovery.rs#discover_with_transport]
[src: file: backend/src/core/model_catalog/codex_discovery.rs#discover]
[src: file: backend/src/core/model_catalog/codex_discovery.rs#run_handshake_and_list]
[src: file: backend/src/api/external_api_connections.rs#probe_models]
[src: file: backend/src/api/external_api_connections.rs#fetch_capability_catalogue]
[src: file: backend/src/api/external_api_connections.rs#catalog_declares_modality]
[src: file: backend/src/api/external_api_connections.rs#catalog_models_from_body]
[src: file: backend/src/api/external_api_connections.rs#merge_catalog]
[src: file: backend/src/db/model_catalog.rs#reconcile_live]

## Where OpenCode's models come from (KT-928)

Kronn never lists an OpenCode model itself, and never runs `opencode models`.
Its list is what `opencode acp` answers to `session/new`: the `configOptions`
entry whose id names a model. In OpenCode 1.18.33 (read from the bundled
source) that entry has the id `model` and one flat `provider/model` value per
model of every provider OpenCode loaded for the session's directory (for a
local provider, `ollama/qwen3.8:27b`, colon included); a model's variants are
either extra `provider/model/variant` values or a separate `effort` option, and
the session modes are a third option, `mode`. No prompt is sent, so discovery
costs no inference. The reader keeps only each value's id and display name;
nothing else of the response, and no OpenCode config or credential file, is
read into the catalogue. A select option may also group its values (ACP allows
both shapes): groups are flattened, a value offered twice is kept once.
[src: file: backend/src/core/model_catalog/acp_discovery.rs#models_from_config_options]
[src: file: backend/src/acp.rs#is_model_option_id]
[src: file: backend/src/acp.rs#collect_config_values]

**The list depends on the directory.** OpenCode loads its providers per working
directory: the user-level config (`opencode.json[c]` in its config directory),
the `opencode.json[c]` found from the session directory upwards, the
`.opencode/opencode.json[c]` of that directory, and `OPENCODE_CONFIG`. A launch
runs in the project directory; discovery used to run in the OS temporary
directory and therefore saw the user-level config only. A provider declared by
a project's own config — typically a local Ollama — was offered to every run of
that project and appeared in no selector. This, not a filter or a cache, is why
models were missing: the Config UI applies no filter to what the catalogue
holds (`catalogModelOptions`).
[src: file: frontend/src/lib/modelCatalogSelection.ts#catalogModelOptions]

OpenCode opens an ACP session and starts the configured MCP servers. Discovery
uses the 90 s ACP session setup limit for OpenCode. Other agents keep their
20 s discovery limit. Kronn checks a neutral directory and up to 16 registered
projects in parallel. It looks for `opencode.json` or `opencode.jsonc` in the
project root and in `.opencode/`. Kronn checks whether those files exist.
OpenCode reads their contents.

Kronn lists each model once. The neutral session takes precedence. For a model
offered only by a project, the description names the first project that
reported it. A failed neutral check fails the refresh.

If a project check fails, the project list cannot be read or more than 16
projects qualify, Kronn keeps the results from successful sessions and treats
the listing as partial. An absent model can be marked as disappeared only
after a complete refresh.
[src: file: backend/src/core/model_catalog/mod.rs#OPENCODE_PROJECT_CONFIGS]

Known gaps: a model seen only through `OPENCODE_CONFIG` set in a user's shell,
or through an `opencode.json` above the project directory, is not found, since
Kronn's process does not see that environment and only checks the project's own
directory. While a project's discovery fails, the models only it offers fall
back to `cached` + `unavailable` until the next successful refresh. The `mode`
option of a session is folded into `reasoning_modes` by the generic ACP reader
(its id contains "mode"), so OpenCode models without variants list `build` and
`plan` there; this is display only, no effort is ever sent to OpenCode.

**The chosen model is the model that runs.** The runner applies the resolved
model with `session/set_config_option`, searching the model option before any
other option (an effort or mode value never stands in for a model). A session
that lists no models keeps its own default: there is nothing to match. A
session that lists models without the chosen one used to be left on OpenCode's
own default while every screen showed the chosen model; the launch is now
refused, naming the model, before any prompt is sent.
[src: file: backend/src/agents/runner.rs:7113-7167#offers_model_catalogue]
[src: file: backend/src/acp.rs#offers_model_catalogue]
[src: file: backend/src/acp.rs#select_model]

## Launch safety and UI

Discussion dispatch is the shared boundary for ordinary discussions, Quick
Prompts, comparisons and judges. It checks the exact durable target before
marking the provider as started. Workflows check every statically reachable
agent step before the first step and check each step again immediately before
dispatch. A known unavailable model or a blocking target refresh failure returns
a structured diagnostic and zero agent tokens are consumed. A stale CLI target
first receives one bounded refresh attempt; the preflight consumes its
normalized auth/timeout/missing-runtime result.
For Claude only, a discovery `Timeout` or `ProviderError` does not block an exact
model still recorded `Available`. The cached provenance and error remain visible;
this is permission to attempt execution, not proof of account access. Missing CLI,
authentication failures and unavailable/unknown identities are not covered by
that exception, and other runtimes keep their existing failure policy.
[src: file: backend/src/core/model_catalog/mod.rs:1357-1367#retained_claude_model]
[src: file: backend/src/api/discussions/streaming.rs:5278-5325#preflight_resolve]
[src: file: backend/src/workflows/runner.rs:2108-2222#preflight_resolve]
[src: file: backend/src/workflows/steps.rs#preflight_workflow_launch]

A comparison's TARGET decides which connection its run uses (KT-672). A row
that names a connection uses it; a row on another agent uses none, even when
the Quick Prompt itself is backed by one. Sending the Quick Prompt's connection
along with a different agent is what made every CLI and local target of an HTTP
Quick Prompt fail at dispatch ("the selected external API connection no longer
matches this agent target"): measured on a sandbox, 0 of 5 targets ran. A
classic batch, which runs the Quick Prompt's own agent, still inherits it.
A connection Kronn cannot route to yet — no endpoint, or no model on any tier —
is shown in the target list with that reason instead of being dropped from it
in silence.
[src: file: backend/src/db/batch_launch.rs#connection_for_batch_item]
[src: file: frontend/src/lib/externalAgentIdentity.ts#unusableExternalAgentTargets]

`AgentSwitchPicker` remains the common selector on discussion, QP/compare and
workflow surfaces, the API assistants, the shadows' exact model and (through its
palette) the composer's @ menu (KT-1885). It reads the shared snapshot, shows
provenance, and leaves known unavailable choices visible but disabled. Settings
exposes refresh plus manual create/update/delete, including chat/image/video
capabilities and reasoning modes.
[src: file: frontend/src/components/AgentSwitchPicker.tsx:1321#useModelCatalogSnapshot]
[src: file: frontend/src/lib/agentAvailability.ts#tierAvailability]
[src: file: frontend/src/components/settings/ModelCatalogSection.tsx:182-211#createManual]
[src: file: frontend/src/components/settings/ModelCatalogSection.tsx:212-229#deleteManual]
[src: file: frontend/src/components/settings/ModelCatalogSection.tsx:327-337#capability]
[src: file: frontend/src/components/settings/ModelCatalogSection.tsx:373-382#refresh]

## Reasoning-effort presets and transmission (KT-646)

`ModelTierConfig` (per-agent Economy/Default/Reasoning model tiers, stored in
`config.toml` under `[agents.model_tiers]`) carries an optional effort string
alongside each tier's model (`economy_effort`/`default_effort`/
`reasoning_effort`), additive and backward compatible: an untouched config
deserializes every new field to `None`. Without an execution override or a
preset, no effort flag is sent: the runtime's own default applies, never a
silently assigned `high`/`max`.
[src: file: backend/src/models/setup.rs#ModelTierConfig]

Resolution is a single precedence, mirrored on `effective_model_flag`:
`runner::resolve_reasoning_effort` — explicit per-step/per-QP
`AgentSettings.reasoning_effort` (the execution override) wins outright; else
the tier's configured preset applies only when the final model equals that
tier's resolved model; else `None`. This retains a preset when an internal
caller pre-resolves the same model, but never carries it onto a different
model pin. The candidate is sent only when that exact available catalog entry
advertises it in `reasoning_modes`. `runner::agent_supports_reasoning_effort`
gates the whole precedence to agents with a proven contract: Codex via its
documented per-run
`-c model_reasoning_effort=<value>` TOML override
([config reference](https://learn.chatgpt.com/docs/config-file/config-reference),
[developer commands](https://learn.chatgpt.com/docs/developer-commands?surface=cli)),
and Claude Code via its installed `--effort <level>` CLI flag. Direct CLI and
the default Claude/Codex ACP adapters carry the same resolved value; other
ACP and HTTP routes receive no guessed parameter.
Free-text API/workflow overrides are trimmed, then must match an advertised
mode exactly, including case (`high` is not `High`). Use the catalog value;
Kronn does not guess a spelling or substitute another effort level. When a
candidate differs from an advertised mode only by case or whitespace, the
refusal names that mode instead of the generic "catalogue does not list
that combination" message, which otherwise reads as if the mode is entirely
absent (KT-656).
[src: file: backend/src/agents/runner.rs#agent_supports_reasoning_effort]
The direct Codex runner still starts a fresh execution on each turn; its ACP
adapter supports thread resume. Claude supports resume on both routes. Effort
is transmitted on every supported fresh/resumed invocation; this feature does
not add resume to the direct Codex runner. Delegated task workers take the
same route as ordinary turns, with their isolated worker arguments.
[src: file: backend/src/agents/runner.rs:16199-16239#reasoning_effort]
[src: file: backend/src/agents/runner.rs:16331-16362#model_reasoning_effort]
[src: file: backend/src/acp/claude_adapter.rs:399-412#reasoning_effort]
[src: file: backend/src/acp/codex_adapter.rs:688-717#model_reasoning_effort]
[src: file: backend/src/agents/runner.rs#adapter_task_worker_args]

Both standalone and embedded-desktop startup await catalog bootstrap before
starting workflows or serving requests. Even after the one-time migration is
already recorded, bootstrap reloads models and their effort modes from the
durable catalog. Bootstrap failures are logged; an unavailable projection
does not silently authorize an effort. Discussion preflight may refresh the
catalog afterward, but the first scheduled workflow does not depend on opening
Settings first.
[src: file: backend/src/main.rs:348-352#migrate_hardcoded_catalog_once]
[src: file: desktop/src-tauri/src/main.rs:818-821#migrate_hardcoded_catalog_once]
[src: file: backend/src/core/model_catalog/mod.rs#refresh_runtime_cache]

A Quick Prompt's explicit `agent_settings.reasoning_effort` is copied onto a
hydrated workflow step the same way its `agent_settings.model` already is
(step wins if it sets its own), so a QP-driven step carries the effort its
author picked. Both, like the QP's connection, belong to the QP's agent: a
step that runs another agent takes none of them.
[src: file: backend/src/workflows/quick_prompt_hydrate.rs:140-192#qp_effort]

Standalone QP launches additionally capture their explicit effort alongside
the resolved model, agent and tier in `discussion_effort_snapshots` (migration
176). The template, model settings and source version come from one QP read.
Creation returns the persisted model, and inserts the discussion and override
atomically. Resumes read this immutable discussion snapshot, never the current
QP or a version that may have been removed. Existing discussions are not
backfilled. A changed model/agent/tier, HTTP connection or per-message tier
override does not inherit this QP override; the new run's own preset resolution
still applies. Failure to read the snapshot stops the run explicitly.
An explicit nonblank QP effort requires a resolved model: if neither the QP,
tier setting nor catalog assignment provides one, creation fails atomically
with an actionable `validation` error (choose a model or clear the effort),
not a database error. This also applies to previously saved QPs whose effort
was formerly inert; ignoring it silently would claim a setting was applied
when it was not. QPs with no effort or only whitespace keep the old behavior.
[src: file: backend/src/db/discussion_effort.rs#UnresolvedQuickPromptEffort]
[src: file: backend/src/db/sql/176_discussion_effort_snapshots.sql:1-8#discussion_effort_snapshots]
[src: file: backend/src/api/discussions/crud.rs:873-906#capture]
[src: file: backend/src/api/discussions/crud.rs:983-991#UnresolvedQuickPromptEffort]
[src: file: backend/src/api/discussions/streaming.rs:5194-5231#for_run]
[src: file: backend/src/db/discussion_effort.rs#for_run]

These snapshots are local execution state, not a portable QP setting. Exporting
or importing a QP preserves its editable `agent_settings`, while it does not
reconstruct historic discussion launch overrides.
[src: file: backend/src/db/discussion_effort.rs:1#Immutable]
[src: file: backend/src/models/quick.rs#QuickPromptExportEnvelope]
[src: file: backend/src/api/quick_prompts.rs#export_qp]

Settings → Agents exposes an effort selector per tier for Claude and Codex.
It derives choices from the selected model's catalog entry, retains an invalid saved value only as an
explained disabled option, and clears an incompatible effort in the same save
that changes the model. Even without available modes, the control remains
usable to clear an invalid saved effort. The selector sits beside each mode's
model picker; the cards of other runtimes carry none (KT-1807).
[src: file: frontend/src/components/settings/AgentsSection.tsx#saveTierPreference]
[src: file: frontend/src/components/settings/AgentsSection.tsx:1081-1107#renderEffortSelect@use]
[src: file: frontend/src/components/settings/AgentsSection.tsx#renderTierEfforts]

## One list for agents (KT-1679)

`GET /api/models` and the `model_list` tool give one row per (source, model)
over the CLI agents, the named connections, Ollama and ComfyUI. ComfyUI supplies
its files. Named HTTP connections share the bounded, cached transport check
used by `agent_list`. Two sources with the same model name stay two rows.

Only a fresh failed check blocks a connection's models. A check without an answer
in time says slow, not down: the state is `unverified`, a success of the last
minute stays, and no model is blocked. For LiteLLM and NVIDIA, the provider's own
check then settles it, for both lists. `connection_problems`
keeps the reason and `checked_at` once per target, even if `usable: true` hides
every blocked row. The past answer date and any quota expiry stay on the model.
`old_model_lists` names the sources whose list of models could not be refreshed,
or was not within 24 hours. The connection may still work: `agent_list` says so.

An answer holds ten rows by default. Without a filter it adds `sources`, the
count of models, answered and blocked, per target. (KT-2726)

| Field | Where it comes from |
|---|---|
| `media` | Only with `type: image` or `video`, for the rows shown. The limits are those `media_generate` checks: the provider's media catalogue, then the owner's limits, or the local workflow for ComfyUI. `observed_cost` averages past generations by connection, without those paid with the owner's own provider key. `limits_known: false` is an unreadable catalogue or a model it does not name. |
| `types` | What the source declares: chat, agentic, vision, decision, image, video, or `unknown`. A CLI agent always calls tools. Codex says what a model reads (`inputModalities`). `types_assumed` marks a source that lists names only. |
| `cost` | The owner's `cost_hint`, then `listed_cost`: the price of the source's own list, kept in its own column. A zero in a LiteLLM proxy means nobody set a price, so it stays `unknown`. A model computed on this machine is free. |
| `location` | Local for Ollama and ComfyUI on this machine, except Ollama's `cloud` models. A named connection to a local server is `unknown`: it may forward to a paid provider. |
| `state` | `answered` (a check of the catalogue, a discussion message or a finished image or video), `untried`, or `blocked` with a `reason`. An active refusal wins over a past answer. |
| `roles` | What the owner chose the model for in Kronn. |

A filter leaves out the rows whose source does not say, and
`left_out_unknown` counts them. `offset` reads the next page. `refresh=true`
first reads again the lists older than ten minutes (CLI agents that can start,
Ollama, connections), within a minute; a silent source keeps its known list.

`PATCH /api/config/model-tiers` (`{agent, tier, model}`) changes one tier and
keeps the others; `model: null` goes back to the built-in one. Agents cannot
call it: settings belong to the owner. An agent that needs an exact model
passes `model` to `disc_create`. Both refuse a model the agent's catalogue does
not offer and name the closest ones.
[src: file: backend/src/api/model_inventory.rs#ModelRow]
[src: file: backend/src/db/model_catalog.rs#model_not_offered]
[src: file: backend/src/api/setup.rs#change_model_tier]

## Migration and test invariants

Migration 162 creates both catalog tables and keys the refresh log by
`runtime_target_id`. Its upgrade test always starts from the immediately
preceding registered migration (161, the ACP session migration). Tests pin manual/live reconciliation, idempotency,
disappearance/reappearance, refresh errors, cache staleness, provider media
capability isolation and same-model isolation across HTTP connections.
Generated TypeScript remains owned by `make typegen`.
[src: file: backend/src/db/migrations.rs#model_catalog_upgrades_from_its_immediate_predecessor]
[src: file: backend/src/db/sql/162_model_catalog.sql:32-42#model_catalog_refresh_log]
[src: file: backend/src/db/model_catalog.rs#reconcile_live_promotes_manual_entry_preserving_overrides]
[src: file: backend/src/db/model_catalog.rs#reconcile_live_is_idempotent]
[src: file: backend/src/db/model_catalog.rs#disappearance_downgrades_to_cached_never_deletes]
[src: file: backend/src/db/model_catalog.rs#identical_http_model_ids_are_isolated_by_connection]
[src: file: docs/testing-quality.md:15-16#typegen]

## OpenCode Zen: cost hint and privacy note (KT-543)

OpenCode's own docs qualify every model routed through its hosted gateway
("OpenCode Zen") as `opencode/<model-id>` inside its multi-provider config.
Neither ACP's `session/new` config options nor Zen's own `/v1/models`
endpoint (verified: only `id`/`object`/`created`/`owned_by`) expose pricing,
so migration 164 adds a generic, provider-agnostic overlay —
`cost_hint` (`free`/`paid`/`unknown`) and `privacy_note` — to every catalog
entry, not a Zen-specific table. `reconcile_live` auto-tags a first-seen
model as `Unknown` with a structural (non-per-model) privacy note purely by
checking the `opencode/` provider-namespace prefix on `runtime_target_id ==
"agent:opencode"` — never a hardcoded model id. Both fields are
operator-overridable through the same manual-entry path as
`display_alias`/`tier_assignment`, but unlike `tier_assignment` a `None` in
`UpsertManualModelRequest` preserves the existing value (COALESCE) instead
of clearing it, so an unrelated edit (e.g. a rename) cannot silently wipe an
auto-detected or previously-confirmed assessment.
[src: file: backend/src/db/model_catalog.rs#derive_opencode_zen_overlay]
[src: file: backend/src/db/model_catalog.rs#update_manual]
[src: file: backend/src/db/sql/164_model_catalog_cost_privacy.sql:1-7#cost_hint]
[src: file: backend/src/models/model_catalog.rs#UpsertManualModelRequest]
[src: url: https://opencode.ai/docs/zen/]
[src: url: https://opencode.ai/zen/v1/models]
