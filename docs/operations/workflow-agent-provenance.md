# Workflow agent provenance

New Agent step results carry an optional `agent_provenance` object with an
ordered list of launches and the one-based `selected_attempt` whose output was
retained. Initial execution, repair, escalation, debate review and debate author
are separate roles. HTTP tool turns and structured-format negotiation remain
inside the same Agent launch. Failed launches remain visible; a failed step
without retained agent output has no selected attempt.

Each attempt captures its agent, tier, saved connection id, explicit model
override, model resolved at launch, structured model observations, format
fallback, timestamp, duration and launch outcome. Endpoints, credentials,
prompts and tool payloads are not part of this object. Successful execution
does not imply a valid schema or selection: an invalid repair can complete
successfully while the initial output remains selected.

`requested_model` is the explicit override. `resolved_model` is the launch
selection after tier/connection resolution. Neither proves what a proxy served.
`observed_models` contains distinct identifiers from HTTP `model` fields or
Claude assistant/message-start metadata. Missing observations stay empty;
generated prose and CLI initialization configuration do not count as evidence.
Observation identifiers are bounded to 256 bytes and 16 distinct values per
launch. Native ACP can report `model_applied: false` when no matching session
option exists and it retains its own default. That default stays unknown
unless the runtime reports it.

When provenance exists, the compact `step_agent` and `step_model` are derived
from the selected attempt, never overwritten with the original step's agent
after repair or escalation. Observed model identifiers take precedence over
the resolved request; the tier suffix remains part of the compact label.
When no output was retained, these compact fields identify the last attempted
launch so a transport failure remains diagnosable; `selected_attempt` stays
null. An empty attempt list leaves both compact fields unknown.
An invalid repair or rejected debate output preserves the earlier selection.
Historical rows without provenance keep their stored metadata and remain
without an attempt history; changing configuration does not reconstruct it.

Each attempt also keeps the prompt-cache reads and writes its runtime
reported (`cached_prompt_tokens`, `cache_write_prompt_tokens`); the step result
sums them over the attempts that reported one. `tokens_used` excludes them.

Each attempt also names the CLI session it ran in (`session_id`) and what it
cost (`cost_usd`, KT-911). `session_id` is the id a Claude Code process reports
on its `system`/`init` line, which is the name of the transcript it writes under
`~/.claude/projects/`; it is `null` for a runtime with no CLI session (HTTP
providers) or one that died before its init line, and it is kept for failed
attempts too. Relaunches and repair/escalation attempts each have their own.
`cost_usd` is priced like a discussion reply (KT-894, `core::pricing::price_reply`):
the agent's own figure when it reports one, else the four detailed counters
(input, cache reads, cache writes, output) at the rates of the model the
provider reported. It is `null`, never `0`, when it cannot be computed, and
`cost_unknown_reason` then says why: a bare total, cache reads or writes not
reported, no confirmed rate for the served model, no model, several served
models (one aggregate usage no single rate prices), no usage reported, or an
attempt that failed before reporting its usage.

This records execution metadata on the completed step row. It is not an
independent transaction journal of every in-flight provider request; abrupt
process termination before the step result is saved may leave no provenance.
While an Agent step runs, its in-flight result carries `last_activity` (tool,
target, time of the latest tool call), which `workflow_run_status` returns as
`current_activity`. The terminal result replaces that row, so only an
interrupted step keeps it.
The run detail shows each attempt and marks the retained one.
When an attempt has a saved connection ID, it displays a compact, copyable ID;
the tooltip and clipboard expose the full ID. Connection names are not
snapshotted, so the detail never resolves them from the current configuration.
Attempts without a saved connection ID do not invent one.

[src: file: frontend/src/components/workflows/AgentProvenance.tsx:36-75#AgentProvenanceDetails]

## Cost in the comparison

The step and its comparison explain a missing price. A successful local
Ollama run shows zero. If only some attempts have a price, the comparison
marks the known amount as a lower bound. Earlier shadow rows without
a reason show that the cost was not measured.

For a model routed through LiteLLM, the proxy owns the rate. In the proxy's
model configuration, set `model_info.input_cost_per_token` and
`model_info.output_cost_per_token` in USD per token. Divide a price per
million tokens by 1,000,000. Set any separate cache rates according to the
[LiteLLM cost map](https://docs.litellm.ai/docs/proxy/model_cost_map).
On a new run, check that the gateway returns `x-litellm-response-cost`.
Without it, the run says that the cost is unknown and to set the price in LiteLLM.
Kronn uses the amount the proxy reports. A model alias alone cannot tell
Kronn what the proxy charged. Changing rates leaves old runs unchanged.
[src: file: backend/src/agents/runner.rs:8221-8230#response_cost_header_micros]

For direct Claude Code runs, the standard and 1M context variants of
Fable 5.2 use the [published rates](https://platform.claude.com/docs/en/about-claude/pricing)
when the runtime supplies the detailed counters needed to price a reply.

## In templates and Artifact publication

Later steps read the provenance of an earlier Agent step under
`steps.<name>.provenance` (and `previous_step.provenance`), the same way they
read `steps.<name>.data`:

| Path | Value |
|---|---|
| `.agent` | agent of the attempt, e.g. `LiteLlm` |
| `.model` | observed model, else the resolved one; `null` when a native ACP runtime kept its unknown default |
| `.connection_id` | saved connection, or `null` |
| `.role` | `Initial`, `Repair`, `Escalation`, `Review` or `Author` |
| `.retained` | `true` for the attempt whose output was kept; `false` when no output was kept and this is the last launch |
| `.format_fallback` | whether that attempt ran without constrained output |
| `.attempts` | number of launches recorded for the step |

`PublishPageData` can write the whole object with
`value_from: "steps.advise.provenance"`, so an Artifact attributes its analysis to
the agent that produced it instead of hard-coding a provider in its HTML. A
step with no recorded provenance (older runs, non-Agent steps) exposes nothing:
`render_strict` fails on these paths rather than inventing an author from the
current configuration.

[src: file: backend/src/models/workflows.rs:2546-2654#WorkflowAgentProvenance]
[src: file: backend/src/workflows/steps.rs:2146-2216#WorkflowAgentAttempt]
[src: file: backend/src/workflows/runner.rs:6223-6241#record_step_completion]
[src: file: backend/src/agents/provenance.rs:36-101#observe_model]
[src: file: backend/src/agents/runner.rs:6227-6233#claude_observed_model]
[src: file: backend/src/workflows/template.rs:224-265#set_step_provenance]
