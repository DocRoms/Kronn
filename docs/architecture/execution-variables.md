# Execution variables

Kronn resolves automation variables from one of three declared sources:

- `user_input`: entered for the current launch;
- `project_env`: read from an encrypted MCP configuration linked to the
  selected project, through a reference such as `<env.API_TOKEN>`;
- `kronn_context`: read from an allowlisted scalar runtime context through a
  reference such as `<context.issue_key>`.

Templates, versions, clones and exports store the declaration and reference,
never the resolved project value. A launcher without the required project or
trusted runtime context fails its preflight instead of inventing a value.

## Quick Prompt environment syntax

In a Quick Prompt template, write a project environment variable as
`{{env.NAME}}`. This is the recommended form and is resolved only at dispatch.
Existing templates written as `<env.NAME>` remain supported for compatibility.
Open **Environment** beside the prompt to search names for the selected
project. Names load on demand. Picking one inserts the reference at the
caret and returns focus to the editor. The picker receives names only.

[src: file: backend/src/models/quick.rs:308-315#declarations_with_template_environment_variables]
[src: file: backend/src/api/quick_prompts.rs:1215-1227#declarations_with_template_environment_variables]
[src: file: backend/src/api/mcps.rs:1202-1223#project_environment_names]
[src: file: frontend/src/components/workflows/QuickPromptForm.tsx:46-63#EnvironmentNames]
[src: file: frontend/src/components/workflows/QuickPromptForm.tsx:273-275#EnvironmentNames@use]

## Launch contract

The launch form separates values the operator must enter from values provided
by the selected project. Project values are resolved into an encrypted,
ten-minute preview and stay masked until the operator explicitly uses the eye
control. A revealed value is fetched individually, audited, remasked after 30
seconds, on blur, on a second click or when the form closes. Preview errors are
value-free.

The preview is informational, not the execution snapshot. QP, QA, QE and
Workflow launch paths call the same Rust resolver again immediately before
dispatch. Consequently, a project configuration changed after the form was
opened is used by the new run. A provided value is read-only unless the
template author set `allow_manual_override`; enabling that override is an
explicit launch action and its effective provenance is recorded.

An optional `user_input` declaration always contributes a value to the new
execution snapshot. An omitted input uses its configured Select default, or
an empty string when there is no default (`effective_source_ref:
optional_empty`). An explicitly blank input is preserved verbatim, clears
an optional Select default, and retains `user_input` provenance. Required
inputs still reject blank values when no default exists; nonblank Select
values still have to name an enabled option. Undeclared request keys are
not propagated. Missing or ambiguous external sources keep their existing
resolution rules: they are not relabelled as empty operator inputs.

This fixes issue #213, where dropping an optional input from the snapshot
made strict Workflow templates reject its declared name as unknown. The
renderer remains strict. Existing encrypted snapshots are immutable and are
not rewritten; a new launch obtains the corrected snapshot. Resuming an
already affected run retains its original snapshot.

A blank optional input stays a known template name rendering `""`, but a
workflow step's `{{name ?? "text"}}` falls back for it exactly as for an absent
path. This holds whether the key was omitted or submitted empty, so an action
card in a discussion or a Live Page, which posts `""` for an optional field
the human left empty or no binding filled, launches like a manual trigger
without the key. A present empty value from any other source (a step output,
a trigger field) still does not fall back.
[src: file: backend/src/workflows/template.rs:91-112#set_launch_variables]
[src: file: backend/src/workflows/runner.rs:2598#set_launch_variables]

[src: file: backend/src/core/execution_variables.rs:47-181#resolve]
[src: file: backend/src/api/execution_variables.rs:23-101#preview]
[src: file: frontend/src/components/workflows/ProvidedVariablesPreview.tsx:75-136#revealTimers@use]

## Snapshot and discussion trace

One run gets one immutable encrypted snapshot. Every Workflow step and any
technical resume of that run reuse it; a new run resolves a new snapshot. The
durable `execution_context` discussion card contains only snapshot identity,
resolution time, variable names, declared/effective source references and
override provenance. It never contains the values.

The inspector retrieves one historical value only after an explicit reveal.
Metadata access first verifies that the opaque run id still belongs to its
durable discussion/run and project scope. Reveals are audited without storing
the returned value.

[src: file: backend/src/db/execution_variable_snapshots.rs:151-222#insert_execution_context_message] [src: file: backend/src/db/execution_variable_snapshots.rs:33-41#has_live_owner]
[src: file: frontend/src/components/MessageBubble.tsx:717-749#revealExecutionVariable]

## Retention

Encrypted values are retained for 30 days by default. The server setting is
available under Settings → Database and a discussion may inherit or override
it. `0` keeps values only for the run lifetime. Reading a value never extends
retention; an extension is a separate audited operation. Purging removes the
ciphertext irreversibly while preserving value-free provenance and the keyed,
non-reversible fingerprint used for diagnostics.

Launch previews are always capped at ten minutes and cannot be extended,
regardless of the history-retention setting.

## Regression coverage

The backend suite covers missing/ambiguous sources, overrides, immutable
same-run reuse, fresh values on new runs across a database restart, encryption,
authorization, reveal audit, expiry, zero-retention cleanup and irreversible
purge. API tests prove that metadata and preview payloads stay masked. Frontend
tests cover masked rendering, explicit reveal/remask, manual override and
value-free errors.

[src: file: backend/src/core/execution_variables.rs:319-1025#tests]
[src: file: backend/src/db/execution_variable_snapshots.rs:319-597#tests]
[src: file: backend/tests/api_tests.rs:13127-13337#execution_context_http_routes_keep_values_masked_reveal_on_demand_and_audit_extension]
[src: file: frontend/src/components/workflows/__tests__/ProvidedVariablesPreview.test.tsx:71-120#ProvidedVariablesPreview]
