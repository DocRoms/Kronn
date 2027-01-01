// ╔═══════════════════════════════════════════════════════════════════════════╗
// ║  AUTO-GENERATED — do not edit manually.                                     ║
// ║  Source: ts-rs bindings in backend/bindings/ (`#[derive(TS)]` on Rust      ║
// ║  models). Assembled by frontend/scripts/assemble-generated-types.mjs.       ║
// ║  Regenerate: `make typegen`. CI fails if this file drifts from the models.  ║
// ╚═══════════════════════════════════════════════════════════════════════════╝

export type AcceptAuditStepRequest = {
/**
 * Why the step is accepted; optional.
 */
reason?: string,
/**
 * KT-1211 — accept a step whose failure is known to leave an unsound
 * document (truncated, citations that do not resolve, an undisposed
 * detector signal, a stopped step) anyway. Without it the acceptance is
 * refused and the answer carries the diff to look at.
 */
override_unsound?: boolean, };

export type AcceptAuditStepResponse = { step: number, accepted_by: string, accepted_at: string,
/**
 * Failed steps of the run still neither retried nor accepted. Empty: a
 * resume now only finalizes the run.
 */
remaining_failed: Array<number>, };

/**
 * The formats a person accepted with the file they downloaded.
 */
export type AcceptDataFormats = { formats: Array<AcceptedDataFormat>, };

export type AcceptedDataFormat = { choice: ExportDataChoice, seen: string, };

/**
 * `POST /api/projects/:id/citation-drift/acknowledge` body: the doc whose
 * citations were checked by hand and still hold.
 */
export type AcknowledgeCitationsRequest = { doc: string, };

/**
 * `POST /api/projects/:id/drift/acknowledge` body: the stale sections (their
 * `ai_file`) a human checked and found still true.
 */
export type AcknowledgeDriftRequest = { sections: Array<string>,
/**
 * The gone prose paths the human was shown with those sections: only
 * these are accepted. Absent, none is (an older client accepts nothing
 * it never displayed).
 */
shown_paths?: Array<ShownPath>, };

/**
 * One line of a batch activation: its id and the execution the human read.
 */
export type ActivateQuickExecBatchLine = { id: string, execution: ActivateQuickExecRequest, };

/**
 * `POST /api/quick-execs/activate-batch` body: the lines « Tout activer »
 * shows, each with the execution the human read.
 */
export type ActivateQuickExecBatchRequest = { lines: Array<ActivateQuickExecBatchLine>, };

/**
 * The execution a human read and activates (or refuses): the line and what
 * feeds or frames it, exactly as the Quick Exec reads (KT-2212). An execution
 * changed since — a variable now fed by a project secret, say — is refused.
 * Every field is required: a client that sends the line alone is refused, it
 * never activates what it did not show.
 */
export type ActivateQuickExecRequest = { command: string, args: Array<string>, variables: Array<PromptVariable>, project_id?: string | null, timeout_secs: number, output_format: CollectQuickExecOutputFormat, };

export type ActiveAgentDispatch = { id: string, trigger_message_id: string, agent_type: AgentType, status: string,
/**
 * Number of times this durable dispatch has been claimed. A value above
 * one makes a post-restart retry distinguishable from a first launch.
 */
attempts?: number,
/**
 * Durable transition reason, notably `backend_restarted` while a crashed
 * invocation is waiting to resume.
 */
last_error?: string,
/**
 * Exact external HTTP connection used by a `Custom` dispatch (for
 * example OpenRouter). The generic agent type alone is not enough to
 * render or resume that provider honestly.
 */
connection_id?: string,
/**
 * What this dispatch is doing right now — `upstream_wait` while it queues
 * behind another run, `tool_activity` while a tool is executing. Recorded
 * durably since 0.9.x but never surfaced, so a turn queued behind a
 * neighbour looked identical to one that had simply stalled: issue 202
 * clocked 54 s and 2 min 37 of invisible waiting.
 */
progress_phase?: string,
/**
 * KT-1714 — the place of a local task worker still waiting for its slot.
 */
queue_position?: number, };

/**
 * What a `WaitingQuota` run is parked on.
 */
export type ActiveRunQuota = {
/**
 * The step that was refused.
 */
step_name: string,
/**
 * The agent the refused step runs on, when it is an Agent step.
 */
agent?: AgentType,
/**
 * When the engine resumes the run on its own; `None` while parked.
 */
wake_at?: string,
/**
 * The reset the provider announced.
 */
reset_at?: string, parked?: QuotaParkReason, };

/**
 * One run that is not finished (KT-1657): the board `workflow_active_runs`
 * and the UI's active-run indicators read. A run paused on a provider quota
 * is listed with its wake time, so it is never mistaken for a run that is
 * working, nor invisible while it still holds a concurrency slot.
 */
export type ActiveRunSummary = { run_id: string, workflow_id: string, workflow_name: string, project_id: string | null, status: RunStatus, started_at: string,
/**
 * The sub-workflow's parent run; a child's wait is resumed through it.
 */
parent_run_id?: string,
/**
 * The quota wait, for a `WaitingQuota` run.
 */
quota?: ActiveRunQuota,
/**
 * The last sign of life the run records: the end of its latest finished
 * step, else its start. A step in progress records nothing until it ends.
 */
last_activity_at?: string,
/**
 * The Gate a `WaitingApproval` run waits on: its waiting step's name. A
 * decision taken from this row pins it (`gate_step`), so a later Gate is
 * never decided in its place.
 */
waiting_step?: string,
/**
 * Which wait that is: the same Gate reached again is another one (KT-2774).
 */
wait_id?: string, };

export type ActiveWorkflowStep = { agent_type: AgentType, started_at: string,
/**
 * KT-1252 — the `run_id` of the room's live `AgentRunProgress` frames for
 * this step: the bubble reads the run's phase and tool activity from the
 * run-progress store under it. Absent while the step has none.
 */
progress_run_id?: string,
/**
 * KT-1252 — the run targets this room but its agent has not entered it
 * yet. `step_*` then name the step the run executes now (the preparation),
 * and `agent_type` the agent about to enter.
 */
preparing?: boolean, run_id: string, workflow_id: string, workflow_name: string, step_key: string, step_name: string,
/**
 * KT-2009 — the model the step's attempt that posted a message ran, read
 * from the run's recorded attempts. Only on a message's identity; absent
 * when the run recorded none, so the header keeps its unknown state.
 */
model?: string, };

/**
 * An existing action a row offers. `id` names the UI handler that performs it
 * with `args` (the same call the page's own button makes).
 */
export type ActivityAction = { id: string, kind: ActivityActionKind, args: { [key in string]: string }, };

/**
 * How an action reads on its button. The label follows this, never the row's type.
 */
export type ActivityActionKind = "stop" | "cancel" | "resume_now" | "review_changes" | "resume";

/**
 * What kind of action an agent's tool call is, from a fixed table
 * (`agents::activity::category_of`). The only description of a call that
 * leaves the agent's run: its name, arguments and targets never do.
 */
export type ActivityCategory = "Read" | "Search" | "Edit" | "Execute" | "Web" | "Mcp" | "Kronn" | "Think" | "Other";

/**
 * Where a row sits in the panel. Phase 1 fills `Running` only; the other two
 * are the KT-334 compartments the next phase fills, reserved so adding them
 * reworks neither the endpoint nor the panel.
 */
export type ActivityCompartment = "running" | "needs_decision" | "unseen_done";

export type ActivityLink = { target: ActivityLinkTarget, id: string, run_id?: string, };

/**
 * The kinds of place a row's deep link can open. Resolved to an address by the
 * UI's route table, so a path is never spelled in the backend.
 */
export type ActivityLinkTarget = "discussion" | "workflow" | "workflow_review" | "project" | "project_audit" | "planning_task";

/**
 * `GET /api/activity`.
 */
export type ActivityOverview = { rows: Array<ActivityRow>,
/**
 * Inactivity after which a running row is flagged `stalled`.
 */
stall_after_secs: number, generated_at: string,
/**
 * Sources that could not be read this time: the list is partial, and says so.
 */
unavailable_sources: Array<string>, };

/**
 * A provider refusal. The announced reset can differ from the actual
 * wake-up, or Kronn can be probing the provider without a known date.
 */
export type ActivityQuota = { provider?: string, model?: string, reset_at?: string, rechecking: boolean, };

/**
 * One thing in the attention center.
 */
export type ActivityRow = {
/**
 * `<source>:<native id>`: stable across polls, unique across sources.
 */
id: string,
/**
 * What the row is (`agent_turn`, `workflow_run`, `audit`, `task_worker`, …).
 * An open set: the panel shows a type it does not know without special-casing.
 */
type: string, compartment: ActivityCompartment, state: ActivityState,
/**
 * The state the row is derived from (`workflow_runs`, `agent_dispatch_jobs`,
 * `task_executions`, `audit_tracker`).
 */
source: string, title: string,
/**
 * A second line of context that is data, not prose (project, step, progress).
 */
detail?: string,
/**
 * Why Kronn stopped it, as stored; the UI words it.
 */
cause?: string,
/**
 * The project it belongs to, when it has one.
 */
project_name?: string,
/**
 * Elapsed time is `now - started_at`, counted by the UI.
 */
started_at: string,
/**
 * The last sign of life Kronn has for the row. `None` is "no continuous
 * signal" and is never read as a stall.
 */
last_activity_at?: string,
/**
 * A running row whose last sign of life is older than the overview's
 * `stall_after_secs`. A hint to look, not a verdict: the row may be thinking.
 */
stalled: boolean,
/**
 * When a `Paused` row resumes on its own; `None` while it waits for a person.
 */
wake_at?: string, quota?: ActivityQuota, link?: ActivityLink, actions: Array<ActivityAction>, };

/**
 * What a `Running`-compartment row is doing right now.
 */
export type ActivityState = "running" | "queued" | "paused";

/**
 * Result of adding a contact, with optional diagnostic hint for unreachable peers.
 */
export type AddContactResult = { contact: Contact,
/**
 * Human-readable hint explaining why the contact is pending (network mismatch, etc.)
 */
warning: string | null, };

export type AddPlanningBlockerRequest = { blocker_task_id: string, actor?: PlanningActor, };

export type AdoptHostMcpRequest = {
/**
 * Source file as reported by host_discovery (e.g. "/home/user/.claude.json").
 */
source_file: string,
/**
 * Scope from host_discovery so we can disambiguate the same MCP name
 * living in multiple Claude scopes (user vs local-per-project).
 */
scope: HostScope,
/**
 * Entry name as it appears in the host file.
 */
name: string, };

/**
 * Where one agent's level in force comes from (KT-2103): a scope's level or
 * an exception set there, or nothing set anywhere (the Standard default).
 */
export type AgentAccessSource = "room" | "workflow" | "instance" | "default";

/**
 * One agent's access in a scope, as its launches get it (KT-2103). Read only.
 */
export type AgentAccessView = { agent: AgentType,
/**
 * The level the agent's launches from this scope run under.
 */
level: TrustLevel, source: AgentAccessSource,
/**
 * The room or workflow of `source`.
 */
source_id?: string,
/**
 * An exception for this agent decided it, not a scope's level. Serialized
 * `exception`, the name the screens read.
 */
exception: boolean,
/**
 * The old per-agent switch decided it (a migration row, or the switch
 * itself): it only lifts the launch's confinement. Shown as « sans
 * confinement (ancien réglage) », never as Accès complet: project reach
 * and approvals follow `reach_level`, not this.
 */
migrated: boolean,
/**
 * The level project reach and approvals follow here: the scope's own,
 * whatever the agent's exception or the old switch says.
 */
reach_level: TrustLevel,
/**
 * The level of this scope's own row for the agent, if it has one.
 */
row_level?: TrustLevel,
/**
 * Whether this scope's own row for the agent grants. False: it was written
 * without the raise gates and only lowers what the wider rows give, so
 * `level` may be below `row_level`. True when there is no row.
 */
grants: boolean, };

/**
 * The latest tool call an agent started: its category and the count. A row
 * stored before 0.14.3 also held the tool's name and target; they are not
 * read back, so they are never served again.
 */
export type AgentActivity = { category: ActivityCategory, at: string,
/**
 * Tool calls the launch has started so far, this one included.
 */
calls: number, };

export type AgentApiCallRequest = {
/**
 * `KRONN_DISCUSSION_ID` of the disc making the call, when the
 * agent was spawned from a Kronn disc (auto-injected by the
 * runner). 0.8.6 — now optional: host-CLI sessions (regular
 * `claude` / `codex` etc. launched outside Kronn) don't have it
 * and would otherwise be locked out of the broker. Project scope
 * falls back to `project_id` explicit OR to `config.project_ids[0]`
 * derived from the chosen `api_config_id`. The disc-id path is
 * preferred when available — it links the call to a specific
 * conversation for future audit-log entries.
 */
disc_id?: string | null,
/**
 * 0.8.6 — explicit project scope override. Set this when the
 * agent knows the right project (e.g. from `mcp_list.configs[].
 * project_ids`) but doesn't have a disc id. Highest priority of
 * the 3 resolution sources (explicit > disc > config-derived).
 */
project_id?: string | null,
/**
 * Plugin slug — same value the agent sees in `mcp_list`'s
 * `servers_with_api[].id`. Either this+`api_config_id`, OR
 * `quick_api_id`, MUST be provided.
 */
api_plugin_slug?: string | null, api_config_id?: string | null, quick_api_id?: string | null,
/**
 * Endpoint path on the plugin's API. Without an access policy any path
 * is forwarded; under one, only declared endpoints are (KT-1026).
 */
endpoint_path: string,
/**
 * HTTP method override. For a DECLARED path the method defaults to the
 * one in the plugin spec; for an UNDECLARED path it defaults to GET — so
 * a write (POST/PUT/…) on an undeclared path MUST set this explicitly.
 */
method?: string | null,
/**
 * Path-segment parameters (e.g. `/repos/{owner}/{repo}` →
 * `{"owner": "DocRoms", "repo": "Kronn"}`).
 */
path_params?: { [key in string]: string } | null,
/**
 * Query-string parameters (percent-encoded after rendering).
 */
query?: { [key in string]: string } | null,
/**
 * Extra headers (auth comes from the plugin spec, not here).
 */
headers?: { [key in string]: string } | null,
/**
 * JSON body for POST/PUT/PATCH (string leaves are templated).
 */
body?: JsonValue | null,
/**
 * JSON extract specification (same shape as workflow ApiCall).
 */
extract?: ExtractSpec | null, };

export type AgentApiCallResponse = {
/**
 * `true` when the HTTP call resolved to a 2xx AND the envelope
 * was successfully parsed. Maps to `status == "OK"`.
 */
success: boolean, duration_ms: number,
/**
 * The `data` field from the canonical envelope. `None` on
 * extract failure or transport errors.
 */
data: JsonValue | null,
/**
 * `"OK"` | `"ERROR"`.
 */
status: string,
/**
 * One-line summary suitable for the agent to echo back to the
 * user without dumping the full payload.
 */
summary: string,
/**
 * HTTP status code when the call reached the server. `None` for
 * transport-level errors (DNS, TLS, timeout before connect).
 */
http_status: number | null,
/**
 * Filled when `success == false`. Carries the human-readable
 * error from the executor so the agent can self-correct (wrong
 * endpoint, bad params, expired token, …).
 */
error: string | null, };

export type AgentConfig = { path: string | null, installed: boolean, version: string | null, full_access: boolean,
/**
 * How many runs of THIS agent may execute at once. `None` takes the
 * built-in default for its family. A remote HTTP provider parallelises
 * fine and is left unlimited; a local one is not — Ollama serves a single
 * inference slot, so extra runs only queue and throw away its KV cache.
 */
concurrency?: number | null,
/**
 * Optional UI color used for this agent's canonical `@mention`.
 * `None` keeps the built-in frontend color.
 */
mention_color?: string | null,
/**
 * Where to reach an agent that is a server rather than a binary. Only
 * LiteLLM uses it today: its proxy can live anywhere, so the endpoint is
 * the user's to declare. The matching credential lives in `TokensConfig`
 * under the `litellm` provider, never here — this struct is serialised
 * to the frontend.
 */
base_url?: string | null,
/**
 * KT-1693 — what takes over when THIS agent is unavailable on the provider
 * side (rate limit, quota or credits spent, outage, CLI not authenticated),
 * one row per mode (eco / standard / advanced / decision / image / video):
 * at most one fallback per mode, off by default. When the fallback is itself
 * unavailable, the fallback set on ITS own row applies. A discussion or a
 * workflow step may override a mode.
 */
mode_fallbacks?: Array<ModeFallback>,
/**
 * Operator switch for the Kronn tool executor on an HTTP agent (KT-1600).
 * Tools are on by default: `Some(false)` withholds them from every model
 * of this agent (for one that cannot take tool calls); `None` and
 * `Some(true)` leave them on, Ollama's catalogue still withholding them
 * from a model it lists without `tools`. Ignored by CLI agents.
 */
tools_enabled?: boolean | null, };

/**
 * One agent's effective context.
 */
export type AgentContext = { agent: string,
/**
 * Present files, in the agent's own precedence order.
 */
files: Array<string>,
/**
 * Sum over readable files. `None` when at least one is unreadable, because a
 * partial sum presented as a total understates the cost.
 */
total_bytes: number | null, unreadable_files: Array<string>, duplicated_bytes: number, broken_links: number,
/**
 * A redirect chain that comes back to a file already in the chain.
 */
redirect_cycles: Array<Array<string>>, };

export type AgentContextGrowth = { agent: string, previous_bytes: number, current_bytes: number, delta_bytes: number, };

/**
 * One decision row. Mirrors the `agent_decisions` table 1:1 — see
 * migration `051_agent_decisions.sql`.
 */
export type AgentDecision = { id: string, run_id: string, step_name: string, workflow_id: string, project_id?: string | null, ticket_ref?: string | null,
/**
 * `decided` | `mocked` | `blocked`. `clear` entries are NOT
 * persisted (trivial by definition).
 */
category: string, decision_id: string, what: string, chosen?: string | null,
/**
 * JSON array of strings (each string = one rejected option).
 */
options_json?: string | null, why?: string | null, placeholder?: string | null, strategy?: string | null, revisit_when?: string | null, needed_from?: string | null, workaround?: string | null,
/**
 * `pending` | `auto_approved` | `human_approved` | `overridden` | `resolved`.
 */
gate_status: string, override_value?: string | null,
/**
 * JSON array of `"file:line"` strings, populated by the drift
 * detector after the implement step runs.
 */
code_locations?: string | null, created_at: string, resolved_at?: string | null, };

export type AgentDetection = { name: string, agent_type: AgentType, installed: boolean, enabled: boolean,
/**
 * Separate permission to run a native ACP agent. Absent for other routes.
 */
native_enabled?: boolean, path: string | null,
/**
 * Resolved package-runner executable and argv when no installed CLI was found.
 */
fallback_command?: Array<string>, version: string | null, latest_version: string | null,
/**
 * Time at which the official release source was last checked (RFC 3339).
 */
version_checked_at?: string,
/**
 * Readable reason why the latest version is unknown or stale.
 */
version_check_error?: string,
/**
 * Official release endpoint consulted for this tool.
 */
version_source_url?: string, origin: string, install_command: string | null, host_managed: boolean, host_label: string | null,
/**
 * Agent is runnable via npx/uvx fallback even when no local binary is found
 */
runtime_available: boolean,
/**
 * Whether Kronn has the authentication material required by this runner.
 * Absent when only the CLI can tell. Unknown does not prevent a launch.
 */
auth_ready?: boolean,
/**
 * Local command that prepares authentication when `auth_ready == false`.
 */
auth_setup_command?: string,
/**
 * Stable code saying why `auth_ready == false`, when known:
 * `"api_key_missing"` — the provider refuses an anonymous call and no key
 * resolves for it. Says whether a key resolves, never which.
 */
auth_reason?: string,
/**
 * `rtk` binary found on the host (PATH). Same value for every agent
 * detection in a given sweep, but kept per-agent so the frontend can
 * render the state inline without a separate endpoint.
 */
rtk_available: boolean,
/**
 * The agent's own config file declares an RTK hook. Always `false` for
 * agents that have no shell-exec (API-only agents like Vibe) or no
 * hookable config (Ollama) — they're considered non-applicable.
 */
rtk_hook_configured: boolean,
/**
 * Optional i18n key for a runtime-degradation warning the frontend
 * should surface inline. Set per-agent at detect time.
 * Examples:
 *   - `"vibe.sdk_fallback"` — Vibe SDK signature mismatch detected
 *     (sentinel file present); the runner falls back to direct API
 *     mode, losing the local-tools (bash/file I/O) capability.
 *   - `"vibe.project_config_untrusted"` — Vibe's workspace-trust store
 *     rejects a `.vibe` directory Kronn manages, so it loads none of
 *     the MCP servers Kronn wrote there.
 *
 * `None` means "no degradation detected, agent is healthy".
 */
runtime_warning?: string | null,
/**
 * Other copies of this CLI on PATH, shadowed by `path`, whose version
 * differs from the one Kronn runs. The CLI resolves model aliases itself,
 * so a stale shadowing copy silently changes the model an alias serves.
 */
shadowed_installs?: Array<ShadowedInstall>, };

/**
 * One agent's access as a launch will really apply it.
 */
export type AgentEffectiveAccess = { agent: AgentType, full_access: boolean,
/**
 * Why it differs from the stored setting, when it does.
 */
reason?: string, };

/**
 * KT-1693 — one fallback: the agent and, optionally, the model that takes over.
 */
export type AgentFallback = { agent: AgentType,
/**
 * A specific model on the fallback. `None`: the mode below (else the SAME
 * mode as the interrupted turn), resolved on the fallback agent (a model
 * name is provider-specific, so the failing agent's model is never carried
 * over).
 */
model?: string | null,
/**
 * The mode of the model the fallback runs on. `None`: the mode of the row
 * (or of the turn) it replaces. Must be of the same kind as that mode.
 */
mode?: FallbackMode | null, };

export type AgentFilesPolicy = "repo" | "outside";

/**
 * A row the boot migration of the old per-agent switch wrote (KT-2103 E). It
 * stays until the owner removes it (`DELETE …/agents/{agent}` on its scope);
 * choosing an instance level never removes it.
 */
export type AgentMigrationRow = { scope: TrustScope, scope_id?: string, agent: AgentType, level: TrustLevel,
/**
 * What the row gives: the level the agent's launches from its scope run
 * under now (a human row or a lower scope can hold it below `level`).
 */
effective: TrustLevel,
/**
 * Whether the row grants (false: it only lowers what the wider rows give).
 */
grants: boolean, };

export type AgentProfile = { id: string, name: string, persona_name: string, role: string, avatar: string, color: string, category: ProfileCategory, persona_prompt: string, default_engine?: string | null, is_builtin: boolean,
/**
 * Estimated token cost when injected into an agent prompt (~4 chars = 1 token).
 */
token_estimate: number, };

export type AgentProjectUsage = { project_id: string, project_name: string, tokens_used: number, message_count: number, };

export type AgentReadiness = { agent_type: AgentType, status: AgentReadinessStatus, reason: AgentReadinessReason,
/**
 * The UI's i18n key for `reason`.
 */
message_key: string,
/**
 * Project MCP servers the session was starting when it stalled.
 */
servers: Array<string>,
/**
 * The bound that elapsed, for a timeout.
 */
secs: number | null,
/**
 * The runtime's own error, redacted and bounded.
 */
detail: string | null, cached: boolean, checked_at: string, };

export type AgentReadinessReason = "ready" | "not_installed" | "full_access_required" | "not_logged_in" | "login_unverified" | "session_timeout" | "session_failed" | "not_probed";

export type AgentReadinessRequest = { project_id?: string | null, agents: Array<AgentType>,
/**
 * Ignore cached results.
 */
force?: boolean, };

/**
 * Readiness of one agent before a multi-agent launch (KT-1107).
 */
export type AgentReadinessStatus = "ready" | "not_ready" | "unknown";

export type AgentResumeFailureKind = "command_failed" | "backend_restarted" | "dispatch_stalled" | "quota_exhausted" | "runtime_unavailable";

export type AgentResumeJobKind = "command" | "wake";

export type AgentResumeJobStatus = "pending" | "running" | "completed" | "failed" | "cancelled" | "quota_exhausted" | "escalated";

/**
 * Redacted, bounded state exposed to agents and the attention UI. The command
 * snapshot and variable values intentionally remain backend-only.
 */
export type AgentResumeJobView = { id: string, discussion_id: string, target_agent: AgentType, source_dispatch_job_id: string | null, task_execution_id: string | null, quick_exec_id: string | null, kind: AgentResumeJobKind, status: AgentResumeJobStatus, reason: string, scheduled_at: string, chain_depth: number, wake_budget: number, watchdog_redispatches: number, completion_dispatch_id: string | null, result: QuickExecResult | null, failure_kind: AgentResumeFailureKind | null, started_at: string | null, completed_at: string | null, last_error: string | null, created_at: string, updated_at: string, };

/**
 * An immediately usable call for this reader. The receiving tool still
 * checks the caller and the current state when it handles the call.
 */
export type AgentRunNextCall = { tool: string, arguments: Record<string, unknown>, };

export type AgentRunOutcome = "succeeded" | "failed" | "cancelled";

/**
 * What a running agent is doing, as its live reply bubble shows it
 * (KT-1108). The startup phases come first, in launch order; the last three
 * follow the agent's own output once the prompt is sent.
 */
export type AgentRunPhase = "preparing" | "launching" | "initializing" | "opening_session" | "selecting_model" | "starting_cli" | "waiting_model" | "thinking" | "tool" | "responding" | "waiting_next_answer";

/**
 * When a startup phase began, in milliseconds since the run started.
 */
export type AgentRunPhaseMark = { phase: AgentRunPhase, at_ms: number, };

/**
 * One run's live progress. Categories, counts and durations only: never a
 * tool's name, argument or target, nor any text from the agent.
 */
export type AgentRunProgress = { phase: AgentRunPhase,
/**
 * Milliseconds spent in `phase` so far.
 */
phase_ms: number,
/**
 * Milliseconds since the run started, frozen once it stopped.
 */
elapsed_ms: number,
/**
 * The startup phases reached, in order.
 */
timeline: Array<AgentRunPhaseMark>,
/**
 * How many MCP servers the session declares, when it declares any.
 */
mcp_servers: number | null,
/**
 * The latest tool calls, newest first.
 */
activity: Array<AuditActivityEntry>, tool_calls: number,
/**
 * Milliseconds since the agent last showed any sign of life.
 */
silent_ms: number,
/**
 * The silence after which Kronn stops the agent, when one applies now.
 */
idle_limit_ms: number | null,
/**
 * Time from the start of this run to the next provider attempt.
 */
provider_retry_at_ms?: number, stopped: AgentRunStop | null, };

export type AgentRunState = "queued" | "running" | "review" | "blocked" | "succeeded" | "stopped";

/**
 * Why a run's live progress ended.
 */
export type AgentRunStop = "finished" | "failed" | "cancelled" | "idle" | "timed_out";

export type AgentRunView = { run_id: string,
/**
 * Opaque version of the observed run, echoed unchanged on handover.
 */
version: string, state: AgentRunState,
/**
 * Present only when the run has ended.
 */
outcome: AgentRunOutcome | null, reason_code: string, reason: string,
/**
 * Absent when a person must decide or no further action is available.
 */
next_call: AgentRunNextCall | null, };

export type AgentSettings = {
/**
 * Explicit model override (expert mode). Takes priority over tier.
 */
model?: string | null,
/**
 * Abstract tier selection. Resolved to a concrete --model flag per agent.
 */
tier?: ModelTier | null,
/**
 * Which named external HTTP connection this step talks to.
 *
 * `AgentType::Custom` is shared by every non-legacy OpenAI-compatible
 * connection, so the agent type alone cannot say WHICH one — two
 * OpenRouter accounts, or an OpenRouter and a self-hosted LiteLLM, are
 * indistinguishable without it. Discussions, Quick Prompts, Compare and
 * orchestration all carry this identity already; steps did not, so a step
 * pointed at a named connection failed every run with "the selected
 * external API connection is unavailable" — advice the step author had no
 * way to act on, since there was no selector to re-pick from.
 *
 * `None` for every other agent type, which resolve from their own config.
 */
connection_id?: string | null, reasoning_effort?: string | null, max_tokens?: number | null,
/**
 * KT-908 — the tools this Agent step declares. `None` keeps today's
 * launch exactly; a declaration replaces the catalogue, the MCP servers
 * and the CLI's skill listing with what it names.
 */
tools?: StepTools,
/**
 * KT-1693 — this step's own fallback, for the mode the step runs in (its
 * tier: eco, standard or advanced). `None`: the row of the agent applies;
 * `Some(empty)`: no fallback for this step; links: they replace the row,
 * then the rows of the fallbacks go on.
 */
fallback?: Array<AgentFallback>,
/**
 * The step drives the owner's own browser: logged-in sessions, real
 * network, real console. Only a human sets it, it needs the Full trust
 * level when the step runs, and it is not available under Docker (the
 * browser lives on the host). Each agent satisfies it through its own
 * adapter: Claude Code through the Claude in Chrome extension
 * (`claude --chrome`); an agent with no such adapter is refused at save.
 * The extension is attached to one browser, so Kronn runs one such step
 * at a time across every run.
 */
owner_browser?: boolean,
/**
 * KT-2528 — below Full access, a Claude Code or Codex step may edit the
 * files of its run's isolated worktree, inside the OS sandbox a discussion
 * uses. Absent or false: the step only reads. With no isolated worktree, or
 * on a host with no sandbox, it only reads too. Full access ignores it.
 */
edit_files?: boolean, };

export type AgentType = "ClaudeCode" | "Codex" | "OpenCode" | "Vibe" | "GeminiCli" | "Kiro" | "CopilotCli" | "Ollama" | "LiteLlm" | "Nvidia" | "Custom";

export type AgentUsageSummary = { agent_type: string, total_tokens: number, message_count: number, by_project: Array<AgentProjectUsage>, };

export type AgentsConfig = { claude_code: AgentConfig, codex: AgentConfig, open_code: AgentConfig, gemini_cli: AgentConfig, kiro: AgentConfig, vibe: AgentConfig, copilot_cli: AgentConfig, ollama: AgentConfig, lite_llm: AgentConfig, nvidia: AgentConfig,
/**
 * Per-agent model tier overrides (Economy/Reasoning model names).
 */
model_tiers: ModelTiersConfig,
/**
 * KT-1706 — what takes over a mode of a named HTTP connection (or the image or
 * video mode of ComfyUI) when its provider cannot serve a request. Kept apart
 * from the agents' `mode_fallbacks`: a connection is not an `AgentType`.
 */
connection_fallbacks?: Array<ConnectionFallback>, };

export type AiAuditStatus = "NoTemplate" | "TemplateInstalled" | "Bootstrapped" | "Audited" | "Validated";

export type AiConfigStatus = { detected: boolean, configs: Array<AiConfigType>, };

export type AiConfigType = "ClaudeMd" | "ClauseDir" | "AiDir" | "CursorRules" | "ContinueDev" | "McpJson" | "Custom";

export type AiFileContent = { path: string, content: string, };

export type AiFileNode = { path: string, name: string, is_dir: boolean, children?: Array<AiFileNode>, };

export type AiSearchResult = { path: string, match_count: number, };

export type AnswerDiscussionQuestionRequest = {
/**
 * The revision of the card the human saw; absent, the first one.
 */
revision?: number, selected_option_ids?: Array<string>, item_answers?: Array<DiscussionQuestionItemAnswer>, text?: string | null, idempotency_key: string, };

export type AnswerDiscussionQuestionsRequest = { answers: Array<DiscussionQuestionBatchAnswer>, };

export type AnswerMediaOffer = {
/**
 * The source to pay, among those offered. Absent: none, and nothing is spent.
 */
connection_id?: string, };

export type AnsweredDiscussionQuestions = { questions: Array<DiscussionQuestion>, errors: Array<DiscussionQuestionBatchError>, };

/**
 * A plugin's access policy. Its presence switches the broker to strict mode:
 * only declared endpoints (the spec's and these) may be called.
 */
export type ApiAccessPolicy = { access: ApiAccessRule, endpoints: Array<ApiEndpointAccess>, };

/**
 * A stored policy, as the overview lists it.
 */
export type ApiAccessPolicyEntry = { server_id: string, policy: ApiAccessPolicy, };

/**
 * Who may reach a plugin, or one of its endpoints, through Kronn.
 */
export type ApiAccessRule = { "kind": "all" } | { "kind": "agents", agents: Array<ApiAccessSubject>, } | { "kind": "local_only" } | { "kind": "blocked" };

/**
 * One allowed agent; `model: None` admits every model of that agent.
 */
export type ApiAccessSubject = { agent: AgentType, model?: string, };

export type ApiAuthKind = { "ApiKeyQuery": { param_name: string, env_key: string, } } | { "ApiKeyHeader": { header_name: string, env_key: string, } } | { "Bearer": { env_key: string, } } | { "Basic": { user_env: string, password_env: string, } } | { "BasicApiKey": { env_key: string, } } | { "CliToken": { command: string, args: Array<string>, inject: TokenInjection,
/**
 * Optional encrypted config key used only if the local CLI cannot
 * resolve its own credential. Built-in registry entries alone may
 * declare this fallback.
 */
fallback_env_key?: string, } } | { "OAuth2ClientCredentials": { token_url: string, client_id_env: string, client_secret_env: string, scope: string, extra_headers?: Array<OAuth2ExtraHeader>, } } | { "TokenExchange": {
/**
 * Endpoint relative to the plugin's `base_url`. Examples:
 * `/sessions`, `/oauth/token`, `/v1/auth/exchange`.
 */
endpoint: string,
/**
 * HTTP method — typically `POST`, occasionally `PUT`.
 */
method: string,
/**
 * Request body template. String leaves support `${ENV.KEY}`
 * substitution from the decrypted env (e.g. `"${ENV.API_KEY}"`).
 * Non-string leaves pass through as-is.
 * Didomi example:
 * ```json
 * {"type": "api-key", "key": "${ENV.API_KEY}", "secret": "${ENV.API_SECRET}"}
 * ```
 */
body_template: JsonValue,
/**
 * Body serialization format on the wire.
 */
body_format: TokenExchangeBodyFormat,
/**
 * JSONPath to extract the token from the response. Examples:
 * `$.access_token`, `$.data.token`, `$.session.bearer`.
 */
token_jsonpath: string,
/**
 * Cached-token TTL in seconds. Kronn refreshes at T-30s
 * safety margin. `0` disables caching (re-exchange every call,
 * only useful for testing).
 */
ttl_seconds: number,
/**
 * How to inject the resulting token into subsequent calls on
 * THIS plugin's endpoints.
 */
inject: TokenInjection,
/**
 * Defensive: env_keys the spec needs the user to fill. Empty
 * is permitted but the form/validator can use this to flag
 * missing creds before the exchange fires.
 */
creds_env_keys?: Array<string>, } } | "None";

export type ApiCallLog = { id: string, source: string, project_id: string | null, run_id: string | null, disc_id: string | null, agent: string | null, plugin_slug: string, config_id: string | null, endpoint_path: string, method: string, http_status: number | null, status: string, duration_ms: number, request_excerpt: string | null, response_excerpt: string | null, error_message: string | null, called_at: string, };

export type ApiCallSource = "workflow" | "agent_broker" | "manual_test";

export type ApiCallStatus = "OK" | "ERROR" | "RateLimited" | "TimedOut";

/**
 * A non-secret parameter the plugin instance needs (e.g. host, workspace id).
 * Stored in the same encrypted env blob as the API key, but the UI renders
 * these as plain inputs (no mask). Prompts may reference them symbolically;
 * the broker resolves values server-side when it builds full URLs.
 */
export type ApiConfigKey = { env_key: string, label: string, placeholder: string, description: string,
/**
 * The value is not a credential (a base URL, a workspace id): the call
 * keeps it intact in the data it hands on instead of masking it as a
 * secret. Honoured for registry servers only: an imported or custom
 * definition cannot declare it, see `api_call_executor::is_public_config`.
 */
public?: boolean, };

/**
 * Fixed request header declared on an API plugin. `value` is a literal
 * or contains `${ENV.KEY}` references to the config's fields, resolved
 * server-side so the value never reaches agent prompts.
 */
export type ApiDefaultHeader = { name: string, value: string, };

export type ApiEndpoint = { path: string,
/**
 * `"GET"`, `"POST"`, etc. Kept free-form to avoid constraining agents
 * that want to call a rare verb.
 */
method: string, description: string, };

/**
 * A rule for one endpoint (method + path template), overriding the plugin's.
 */
export type ApiEndpointAccess = { method: string, path: string, access: ApiAccessRule, };

export type ApiKey = { id: string, name: string, provider: string, active: boolean, };

export type ApiKeyDisplay = { id: string, name: string, provider: string, masked_value: string, active: boolean, };

export type ApiKeysResponse = { keys: Array<ApiKeyDisplay>, disabled_overrides: Array<string>, };

/**
 * Response decoding for `ApiCall` / `BatchApiCall`.
 */
export type ApiResponseMode = { "type": "Json" } | { "type": "Binary",
/**
 * Exact types (`image/png`) or a family (`image/*`). Empty = `image/*`.
 */
accept?: Array<string>,
/**
 * Largest accepted body in bytes. Default 256 KiB, at most 2 MiB.
 */
max_bytes?: number | null, };

/**
 * REST API capability for a plugin.
 *
 * Stored on `McpServer` to let a plugin expose an HTTP API alongside (or
 * instead of) an MCP transport. The value is serialized into the
 * `mcp_servers.api_spec_json` column (migration 035) and reused by the
 * prompt-injection path that emits `=== AVAILABLE APIs ===` blocks.
 */
export type ApiSpec = { base_url: string, auth: ApiAuthKind,
/**
 * Short list of the most useful endpoints. Not exhaustive — the UI
 * surfaces `docs_url` for the full reference. Agents may call
 * undocumented endpoints if they know the path; this list is
 * primarily a hint + curl example.
 */
endpoints: Array<ApiEndpoint>,
/**
 * URL of the vendor's API reference documentation.
 */
docs_url?: string | null,
/**
 * Additional config keys the user must provide on top of the credential
 * (e.g. Chartbeat's `host=example.com`). Stored alongside the secret
 * in the config's encrypted env and surfaced to agents only as
 * `${ENV.KEY}` broker references — never as literal prompt values.
 */
config_keys?: Array<ApiConfigKey>,
/**
 * Headers the broker sends on every call, whatever the auth kind
 * (e.g. Notion's mandatory `Notion-Version`). A header given on the
 * call itself overrides the default of the same name.
 */
default_headers?: Array<ApiDefaultHeader>,
/**
 * Path of the declared endpoint the "Test" button calls to check the
 * credentials. Only a `GET` without path parameters qualifies.
 */
test_endpoint?: string, };

export type AppConfig = { server: ServerConfig, tokens: TokensConfig, scan: ScanConfig, agents: AgentsConfig,
/**
 * Local ComfyUI media target (KT-1381).
 */
comfyui?: ComfyUiConfig, media_reference_limits?: Array<MediaReferenceLimit>, media_allowed_models?: Array<MediaAllowedModel>,
/**
 * Local generations one human request may start; absent, the default.
 */
media_local_limit?: number,
/**
 * The library's limits; absent, the defaults.
 */
asset_limits?: AssetLimits,
/**
 * Output language used by agents when they write their replies.
 * Separate from `ui_language` below which controls the Kronn UI locale.
 */
language: string,
/**
 * UI language (FR/EN/ES/ZH) for the React frontend. Persisted here so a
 * Tauri WebView2 localStorage wipe doesn't reset the user's choice
 * every time the app updates or Windows rotates the WebView2 profile.
 * Frontend still writes to localStorage as a fast-path + fallback when
 * the backend is unreachable.
 */
ui_language: string,
/**
 * Persistent STT model choice (e.g. "onnx-community/whisper-tiny").
 * None = first-launch default / user never set it.
 */
stt_model?: string | null,
/**
 * Persistent TTS voice choices, keyed by output language code
 * ("fr" → "voice-id-fr", "en" → "voice-id-en", …).
 */
tts_voices?: Record<string, string>, disabled_agents: Array<AgentType>,
/**
 * KT-1345 — task-worker policy (Settings > Workers).
 */
workers: WorkersConfig, };

export type AppendLintDiagnostic = { kind: string, reason: string,
/**
 * One-based line and Unicode scalar column in the submitted text.
 */
line?: number, column?: number,
/**
 * One-based ordinal among formal, unquoted source markers.
 */
marker?: number, };

export type AppendLintSummary = { fabricated_count: number, unsourced_count: number, note: string, diagnostics: Array<AppendLintDiagnostic>, omitted_count: number, };

export type ApproveGraph = {
/**
 * Of the version the person read.
 */
digest: string, };

/**
 * Body of `POST /api/mcps/configs/{id}/approve-launch`: the launch the owner
 * was shown, by its digest (KT-2355).
 */
export type ApproveLaunchRequest = { digest: string, };

export type ApproveProjectRepositoryResourceRequest = { kind: ProjectRepositoryResourceKind, id: string, };

/**
 * `POST /api/workflows/approve-lines` body (KT-2152): the exact lines the
 * review showed, approved with one strong confirmation, then `ids` enabled
 * once the lines are approved, a sub-workflow before its parent.
 */
export type ApproveWorkflowLinesRequest = { lines: Array<ShownApprovalLine>, ids?: Array<string>, };

export type ArchivedWorkflowRevision = { id: string, workflow_id: string, revision: number, place: string, author_kind: WorkflowAuthorKind, author?: string, restored_from?: number, created_at: string,
/**
 * Path to the hash of its text.
 */
files: { [key in string]: string }, };

export type ArtifactBundle = { kind: string, version: number, exported_at: string, artifact: ArtifactBundlePage, referenced_artifacts: Array<ArtifactBundlePage>, referenced_workflows: Array<Workflow>, referenced_quick_prompts: Array<QuickPrompt>, referenced_quick_apis: Array<QuickApi>, referenced_quick_execs: Array<QuickExec>,
/**
 * KT-1446 — custom skills the bundled workflows and Quick Prompts name.
 */
referenced_skills?: Array<BundledSkill>,
/**
 * KT-1843 — custom directives and profiles the steps and the bundled
 * Quick objects bind; an import reuses the local one that says the same.
 */
referenced_directives?: Array<Directive>, referenced_profiles?: Array<AgentProfile>,
/**
 * Literal credentials replaced before export; locations only, never values.
 */
redacted_fields?: Array<RedactedField>,
/**
 * KT-1843 — what the exported content names and the file does not hold;
 * shown before the file leaves.
 */
not_carried?: Array<NotCarried>,
/**
 * KT-2203 — the plugin each plugin config the steps name is for (config
 * id → plugin id), so an importer can offer its own of the same plugin.
 */
connection_plugins?: { [key in string]: string },
/**
 * KT-2206 — what the steps cite by id outside the typed fields and the
 * declared refs, one row per object, and the missing bound objects.
 */
cited?: Array<CitedObject>, };

export type ArtifactBundleDataset = { name: string, kind: LivePageDatasetKind,
/**
 * Distinguishes a dataset that has never been populated from a JSON null.
 */
has_current: boolean, current: any, schema: any, max_points: number, max_age_days: number | null, updated_at: string, points: Array<ArtifactBundlePoint>, };

export type ArtifactBundleFile = { path: string,
/**
 * The bytes, in base64. Their type is found again where they arrive.
 */
base64: string, };

export type ArtifactBundlePage = { id: string, title: string, slug: string, html: string, created_by_agent: string | null, datasets: Array<ArtifactBundleDataset>,
/**
 * Origins of the third-party content the HTML embeds (`data-kronn-embed`).
 * It tells the importer what the Artifact needs; it never authorizes
 * anything, and the destination Kronn still checks every URL it renders.
 * Omitted when empty, so Artifacts without embeds keep their exact bytes
 * (and the approval fingerprints of repository resources built on them).
 */
embed_origins?: Array<string>,
/**
 * The files beside the HTML. Omitted when empty, like the origins above.
 */
files?: Array<ArtifactBundleFile>,
/**
 * It may play video and sound. Omitted when it may not.
 */
media?: boolean, };

export type ArtifactBundlePoint = { observed_at: string, payload: any, dedupe_key: string | null, };

export type ArtifactImportAction = "create" | "reuse";

export type ArtifactImportApiReview = { method: string | null, endpoint: string, plugin: string, };

export type ArtifactImportChoice = { kind: ArtifactResourceKind, source_id: string, action: ArtifactImportAction, target_id: string | null, };

export type ArtifactImportDisposition = "create" | "reuse" | "update" | "conflict";

export type ArtifactImportEmbedOrigin = { origin: string,
/**
 * Already in this Kronn's allowed sites: nothing to decide.
 */
already_allowed: boolean, };

export type ArtifactImportEntry = { kind: ArtifactResourceKind, source_id: string, name: string, disposition: ArtifactImportDisposition, existing_id: string | null,
/**
 * UI translation key suffix: missing, identical, changed, retargeted, chosen, update.
 */
reason: string, quick_exec?: ArtifactImportExecReview, quick_api?: ArtifactImportApiReview,
/**
 * KT-2324 — a created Artifact or workflow whose name a local one already
 * bears: the first free `name (n)`, offered in its place.
 */
suggested_name?: string, };

export type ArtifactImportExecLine = { command: string, args: Array<string>, };

export type ArtifactImportExecReview = { command: string, args: Array<string>, approved: boolean,
/**
 * The line an update replaces.
 */
previous?: ArtifactImportExecLine, };

/**
 * KT-2324 — the name a created Artifact or workflow takes instead of the
 * file's, chosen when a local one already bears that name.
 */
export type ArtifactImportName = { kind: ArtifactResourceKind, source_id: string, name: string, };

export type ArtifactImportPreview = { title: string, entries: Array<ArtifactImportEntry>, issues: Array<string>, warnings: Array<ArtifactImportWarning>, digest: string, can_import: boolean,
/**
 * One row per distinct origin the Artifact embeds content from.
 */
embed_origins: Array<ArtifactImportEmbedOrigin>,
/**
 * What the import does with each bundled custom skill (KT-1446).
 */
skills: Array<SkillImportDecision>,
/**
 * What the import does with each bundled directive and profile (KT-1843).
 */
bindings: Array<BindingImportDecision>,
/**
 * The plugin and model connections the created resources name that this
 * Kronn lacks, to bind to a local one (KT-2203).
 */
connections: Array<ConnectionImportNeed>,
/**
 * KT-2206 — ids of bundled objects pasted in a step's text (a script,
 * a prompt, a JsonData payload) that the import rewrites to the copies.
 */
pasted_ids_replaced: number,
/**
 * KT-2313 — the copy of this Artifact already here.
 */
existing_copy?: ImportCopy,
/**
 * KT-1820 — the data with values on both sides.
 */
data: Array<ImportedData>, empty_data: Array<EmptyImportedData>,
/**
 * KT-2523 — its `js/kronn/core.js` is not the one of this Kronn: it is not kept.
 */
page_runtime_left_out?: boolean, };

export type ArtifactImportRequest = { content: string, project_id?: string | null, choices?: Array<ArtifactImportChoice>,
/**
 * Source identities of new Quick Execs explicitly reviewed by the user.
 */
approved_quick_exec_ids?: Array<string>,
/**
 * The preview digest is required at commit; stale decisions are rejected.
 */
preview_digest?: string | null,
/**
 * Origins the Artifact declares that the user chose to allow on this
 * Kronn. Added to the global list only once the import commits.
 */
allow_embed_origins?: Array<string>,
/**
 * How each bundled skill in conflict is settled (KT-1446).
 */
skill_choices?: Array<SkillImportChoice>,
/**
 * The local connection chosen for each missing one (KT-2203). A missing
 * connection without a choice keeps the legacy rebind.
 */
connection_choices?: Array<ConnectionImportChoice>,
/**
 * KT-2202 — the repository bundle this content was read from: the import
 * remembers it, so the project's panel matches the bundle to its copy.
 */
bundle_origin?: RepositoryBundleOrigin,
/**
 * KT-2324 — the names the created Artifact and workflows take; a created
 * resource left out keeps the file's name, or the preview's `suggested_name`.
 */
names?: Array<ArtifactImportName>,
/**
 * KT-2313 — rewrites the copy this Kronn already has of the Artifact, and those the
 * import made beside it, instead of adding new ones.
 */
update_copy?: BundleCopyUpdate,
/**
 * KT-1820 — with `update_copy`: the values already here stay without a choice.
 */
data_choices?: Array<DataImportChoice>,
/**
 * With `update_copy`, to import: `existing_copy.seen` of the preview.
 */
update_seen?: string, };

export type ArtifactImportResult = { artifact: LivePage, entries: Array<ArtifactImportEntry>, skills: Array<SkillImportDecision>,
/**
 * What the import did with each bundled directive and profile (KT-1843).
 */
bindings: Array<BindingImportDecision>,
/**
 * Origins this import added to the allowed sites.
 */
allowed_embed_origins: Array<string>,
/**
 * Origins the user chose to add that are NOT allowed although the
 * Artifact was imported (the configuration could not be saved), with
 * `embed_origins_error` saying why. Empty when every choice was applied.
 */
not_allowed_embed_origins: Array<string>, embed_origins_error: string | null,
/**
 * What the import left to configure about connections (KT-2203), read
 * from what was stored: a step or trigger on a connection this Kronn
 * lacks or that cannot run there, a Quick Prompt stored without one.
 */
connection_notes: Array<ConnectionImportNote>,
/**
 * What the stored copies leave to fix, from the ids this import gave:
 * an id a text names that a directive and a profile received apart
 * (KT-1843).
 */
warnings: Array<ArtifactImportWarning>,
/**
 * The workflows this update disabled: a person reviews what changed (KT-2313).
 */
disabled: Array<string>,
/**
 * What the export no longer holds, disabled and left to delete.
 */
dropped: Array<ImportDropped>, };

export type ArtifactImportWarning = { kind: string, id: string, };

/**
 * Where the full streams were kept. Bytes are the real size on disk; `truncated`
 * says the process produced more than that.
 */
export type ArtifactRef = { path: string, bytes: number, truncated: boolean, };

export type ArtifactResourceKind = "artifact" | "workflow" | "quick_prompt" | "quick_api" | "quick_exec";

/**
 * Declared artifact in a workflow. Phase-3 minimal model — only
 * path + optional format hint. Path is resolved relative to the run's
 * workspace; absolute paths and `..` traversal are rejected at
 * validate-time (`validate_artifact_specs`).
 */
export type ArtifactSpec = {
/**
 * Workspace-relative path (e.g. `.kronn/plan.md`).
 */
path: string,
/**
 * Hint for the UI — `"markdown"`, `"yaml"`, `"json"`, `"text"` —
 * informational only, the engine doesn't enforce a format.
 */
format?: string | null, };

export type Asset = { id: string,
/**
 * `None`: the General space.
 */
project_id: string | null, name: string,
/**
 * What it is, in the words of a person or an agent.
 */
description: string, media_type: string, size: number, sha256: string, tags: Array<string>, sources: Array<AssetSource>,
/**
 * Made to repeat without a seam: a resize keeps it so.
 */
seamless: boolean, creator: string, created_at: string, updated_at: string, };

/**
 * What adding a file gave: `already_there` when this space held the same content.
 */
export type AssetAdded = { asset: Asset, already_there: boolean, };

export type AssetChange = { name?: string, description?: string, tags?: Array<string>, };

export type AssetCopy = {
/**
 * The space to copy to; `null`: General.
 */
project_id?: string | null, };

export type AssetDetails = { asset: Asset, origins: Array<AssetOrigin>,
/**
 * The discussions that hold the same content.
 */
discussions: Array<AssetInDiscussion>,
/**
 * Attachments remain to be compared: ask again for the rest.
 */
checking: boolean,
/**
 * The other spaces that hold it; `null` is General.
 */
spaces: Array<string | null>,
/**
 * The latest first.
 */
exports: Array<AssetExport>, };

/**
 * Where the file was written in a project. It may have moved since.
 */
export type AssetExport = {
/**
 * Absent when the folder is in no known project.
 */
project_name?: string, folder: string, path: string, media_type: string, size: number, width?: number, height?: number, creator: string, cli_session?: number, times: number, exported_at: string, };

export type AssetFromFile = {
/**
 * A file of a discussion: an upload, a generated picture or video.
 */
context_file_id: string, project_id?: string, name?: string, tags?: Array<string>, };

export type AssetInDiscussion = { discussion_id: string, title: string, };

/**
 * The three limits of the library, set by a person in Settings.
 */
export type AssetLimits = {
/**
 * Largest file, in MB.
 */
file_mb: number,
/**
 * Everything one project, or General, may hold, in MB.
 */
scope_mb: number,
/**
 * Disk space always left free, in MB.
 */
min_free_mb: number,
/**
 * Largest file of an Artifact, in MB.
 */
page_file_mb: number,
/**
 * Everything one revision of an Artifact may hold, in MB.
 */
page_mb: number,
/**
 * The shared save of an Artifact (`kronn.state`), in MB.
 */
page_state_mb: number, };

export type AssetNotDeleted = { id: string, name: string, reason: string, };

/**
 * One origin, with the names a person knows its discussion and its session by.
 */
export type AssetOrigin = { source: AssetSource,
/**
 * Absent when the discussion was deleted.
 */
discussion_title?: string, session_agent?: string, };

export type AssetPage = { assets: Array<Asset>,
/**
 * Pass it back as `cursor` for the next page.
 */
next_cursor?: string,
/**
 * How many files answer the question, all pages together.
 */
total: number,
/**
 * The page given, from 1: the last one when a later one was asked for.
 */
page: number, };

/**
 * Several files at once.
 */
export type AssetSelection = { ids: Array<string>, };

/**
 * What deleting a selection removes, and how many of its files are found elsewhere.
 */
export type AssetSelectionFacts = {
/**
 * Those still in the library, in the order asked.
 */
ids: Array<string>, bytes: number, in_discussions: number, exported: number, other_spaces: number, };

/**
 * The order of the files of the library.
 */
export type AssetSort = "newest" | "oldest" | "name" | "largest" | "smallest";

/**
 * One origin of a file. The discussion, the prompt and the recipe are left out for
 * a caller that may not read that discussion.
 */
export type AssetSource = { kind: AssetSourceKind, source_id?: string, discussion_id?: string, prompt?: string,
/**
 * What the generation was made with, as JSON.
 */
recipe_json?: string,
/**
 * The command-line session that asked for it or added it.
 */
cli_session?: number,
/**
 * When it was made, when that is known; `created_at` is when it was added.
 */
made_at?: string,
/**
 * Which file of its generation it is: one may make several.
 */
file_id?: string, creator: string, created_at: string, };

/**
 * How a file came into the library.
 */
export type AssetSourceKind = "upload" | "media_job" | "discussion_file" | "extraction" | "workflow_step" | "agent" | "copy";

export type AssetTagCount = { tag: string, files: number, };

/**
 * What one space holds, next to its limits.
 */
export type AssetUsage = { project_id: string | null, files: number, bytes: number, limits: AssetLimits, };

/**
 * Where a file is found outside the library.
 */
export type AssetUse = "discussion" | "exported" | "none";

export type AssetsDeleted = { deleted: Array<string>,
/**
 * Already removed by another request.
 */
gone: Array<string>, failed: Array<AssetNotDeleted>, };

/**
 * KT-154 — `assignee: None` means "the acting agent itself": the server
 * resolves the actor's exact joined CLI session and refuses when it cannot.
 * `role` applies to that self-assignment (default `owner`).
 */
export type AssignPlanningTaskRequest = { assignee?: PlanningAssigneeInput | null, role?: PlanningAssigneeRole | null, actor?: PlanningActor, };

/**
 * What a discussion is created for when it is an assistant conversation:
 * the link is written in the discussion's own transaction, and `secrets`
 * are masked out of its title and first message before anything is stored.
 */
export type AssistantContext = { kind: AssistantKind, target_id?: string | null, target_step?: string | null, plugin_id?: string | null, target_label?: string, secrets?: Array<string>, };

/**
 * One kept assistant conversation, with the discussion fields the lists show.
 */
export type AssistantConversation = { discussion_id: string, kind: AssistantKind,
/**
 * Custom API server id, or the workflow / Quick API owning the step.
 * `None` while the configured object is not saved yet.
 */
target_id: string | null,
/**
 * ApiCall step name; `None` for a plugin.
 */
target_step: string | null,
/**
 * The API plugin the conversation is about, when known.
 */
plugin_id: string | null, target_label: string,
/**
 * Signature of the last proposal the assistant made, if any.
 */
last_proposal_signature: string | null,
/**
 * Signature of the last proposal the user applied, if any.
 */
last_applied_signature: string | null, last_applied_at: string | null, created_at: string, title: string, agent: AgentType, archived: boolean, message_count: number, updated_at: string, };

/**
 * A link as stored, for the logical export.
 */
export type AssistantConversationLink = { discussion_id: string, kind: AssistantKind, target_id: string | null, target_step: string | null, plugin_id: string | null, target_label: string, last_proposal_signature: string | null, last_applied_signature: string | null, last_applied_at: string | null, created_at: string, };

export type AssistantKind = "custom_api" | "api_call_step";

/**
 * One tool call: its category and when it started, nothing else.
 */
export type AuditActivityEntry = { category: ActivityCategory, at: string, };

export type AuditEntry = {
/**
 * ISO date `YYYY-MM-DD` — when the audit completed.
 */
date: string,
/**
 * Kronn version that wrote this entry (`CARGO_PKG_VERSION`).
 */
kronn_version: string,
/**
 * Free-form discriminator: `"full"`, `"partial"`, `"legacy"`, ...
 */
type: string, provenance: AuditProvenance, };

export type AuditEvidenceKind = "no_documentation" | "incomplete_template" | "missing_evidence" | "corrupt_state" | "kronn_audit" | "human_attestation" | "legacy_evidence" | "bootstrap_only" | "recorded_run";

export type AuditEvidenceResponse = { project_id: string, status: AiAuditStatus, kind: AuditEvidenceKind,
/**
 * Repository-relative persisted evidence file. Kept distinct from
 * `.kronn/`, which is the ignored runtime/worktree workspace.
 */
state_file: string, runtime_workspace: string, audit_runs: number, interrupted_runs: number, interruption_rate_percent: number,
/**
 * Present only when the authoritative newest run passes the exact resume
 * gate. The next usable step is this checkpoint + 1.
 */
resumable_after_step: number | null,
/**
 * The evidence file is missing on this branch but another commit carries
 * it: the card offers to restore it.
 */
state_in_history: StateInHistory | null, };

export type AuditFileInfo = { path: string, filled: boolean, };

export type AuditFinding = { severity: string, what: string, where_: string, };

export type AuditInfo = { template_update?: TemplateUpdate, files: Array<AuditFileInfo>, todos: Array<AuditTodo>, tech_debt_items: Array<TechDebtItem>, };

/**
 * 0.8.2 — Specialized audit types ("Design C").
 *
 * `Full` exposes the canonical 9-step foundation; a launched Full audit
 * appends 7 focused dimensions for a 16-step chain. The other variants run
 * one focused dimension. They share the
 * reconciliation + audit_runs row machinery; only the step list differs.
 *
 * `Custom` is the escape hatch: the caller supplies a free-form prompt
 * (single step). All variants are wired through `kind_to_steps()` in
 * `api::audit`.
 */
export type AuditKind = "Full" | "Drift" | "Security" | "Docker" | "Performance" | "Accessibility" | "Rgaa" | "Database" | "ApiDesign" | "CodeQuality" | "Custom";

/**
 * What a client needs to tell where a project's audits stand.
 */
export type AuditLatest = {
/**
 * The newest run of any status: a Cancelled, Failed or Interrupted run
 * after a Completed one is the project's state, not history.
 */
latest: AuditRun | null,
/**
 * The newest Completed run, the health snapshot.
 */
latest_completed: AuditRun | null,
/**
 * 1-based steps a resume of `latest` runs; empty when it is not resumable.
 */
steps_to_redo: Array<number>,
/**
 * The lease is held by a run nobody can settle: every launch is refused
 * until the cleanup action releases it (KT-1134).
 */
lease_orphaned: boolean,
/**
 * The audit run the repository describes (KT-1199): a colleague's run
 * after a fetch or a rebase. Shown as the project's state when
 * `newer_than_local`; `None` when the repository carries no run state.
 */
repo: RepoAuditRun | null, };

/**
 * What one phase of an audit (briefing, audit steps, validation discussion)
 * consumed (KT-1084). Every figure is absent when nothing reported it: a phase
 * whose agents reported no usage is "not measured", never 0. A sum over items
 * some of which reported nothing is a floor, and `cost_unknown_items` says so.
 */
export type AuditPhaseCost = {
/**
 * Finished steps, or agent replies, the phase is made of.
 */
items: number,
/**
 * Of those, the ones that reported token usage.
 */
measured_items: number,
/**
 * Fresh traffic (uncached input plus output); input as reported when an
 * item's cache split is unknown.
 */
total_tokens?: number,
/**
 * Uncached input, summed over the items whose cache split is known.
 */
input_tokens?: number, output_tokens?: number, cache_read_tokens?: number, cache_write_tokens?: number,
/**
 * Measured items whose cache split is unknown: the parts above leave them out.
 */
split_unknown_items: number,
/**
 * Reported cost, else Kronn's estimate, summed over the items that have one.
 */
cost_usd_micros?: number,
/**
 * At least one summed cost is an estimate, not an agent-reported figure.
 */
cost_estimated: boolean,
/**
 * Items with no cost at all: the sum above is a floor.
 */
cost_unknown_items: number,
/**
 * Steps a resume inherited from another run, counted once, at their origin's figures.
 */
carried_items: number, };

/**
 * Live progress of a running audit, exposed via `GET /api/projects/:id/audit-status`.
 *
 * Produced by the SSE streams (`full_audit`, `partial_audit`)
 * which write into `AppState.audit_tracker.progress` as they advance. The UI
 * polls this endpoint to "resume" the progress bar when the user navigates
 * away and comes back — no need to restart the audit since the server-side
 * process keeps running.
 *
 * The struct is deliberately thin: it carries what's needed to paint a
 * progress bar, not the full audit content (that still flows through SSE
 * when the user is actively connected).
 */
export type AuditProgress = { project_id: string,
/**
 * `"installing"` during template install, `"auditing"` during the dynamic chain
 * loop, `"validating"` during phase 3 (validation discussion creation),
 * `"done"` briefly before the tracker clears the entry.
 */
phase: string, step_index: number, total_steps: number,
/**
 * `ai/` file currently being produced (e.g. `"repo-map.md"`), or
 * `"Final review"` for the last step, or `None` between steps.
 */
current_file?: string | null, started_at: string,
/**
 * `"full"` for the chained audit, `"partial"` for drift-triggered
 * sub-audits, `"full_audit"` for the end-to-end variant. Kept as a
 * string so future audit kinds don't force a schema migration.
 */
kind: string,
/**
 * 0.8.3 — live chips state surfaced via the poll endpoint, NOT
 * just via SSE. Solves the case where the SSE stream stalls or
 * buffers (nginx, agent freeze, page re-mount): the frontend
 * polls `/api/audit-status` every few seconds and re-seeds the
 * chips from these fields. Optional so the JSON shape stays
 * backwards-compatible with old clients.
 */
step_tokens?: number | null, total_tokens_so_far?: number | null,
/**
 * The current tool call's category (`ActivityCategory::as_str`), never
 * the tool's own name.
 */
current_tool?: string | null,
/**
 * 0.8.4 (#319 / B3) — running count of `tool_call` events the
 * agent has fired DURING the current step. Reset on every
 * `step_start`. Surfaced as a chip after the tool name (e.g.
 * `🔧 Write (14)`) so the user has a "still alive" signal even
 * when the token chip is frozen (heavy step writing many TD
 * files without intermediate `Usage` blocks — the symptom that
 * confused the user during the 8-min Step 8 of the Full audit).
 */
current_tool_call_count?: number | null,
/**
 * Who is auditing (KT-994): the card freezes its agent panel on this
 * choice while the audit runs, whichever client launched it.
 */
agent?: AgentType, tier?: ModelTier,
/**
 * The named external connection, for an HTTP agent that uses one.
 */
connection_id?: string,
/**
 * The exact model chosen for the run, instead of its tier's.
 */
model?: string,
/**
 * The running step's latest actions, for users who think a long step is
 * stuck. In memory only, already sanitized and bounded.
 */
recent_activity?: AuditRecentActivity,
/**
 * The running step's headline parts, beside `step_tokens`.
 */
step_breakdown?: AuditTokenBreakdown, };

export type AuditProvenance = "kronn_audit" | "human_attestation" | "legacy_evidence";

/**
 * The running step's latest tool calls, newest first, by category only.
 */
export type AuditRecentActivity = { entries: Array<AuditActivityEntry>, };

/**
 * Recommendation emitted by the completion-time cluster detector. Lives in
 * `AuditRun.recommendations_json` as a JSON-encoded list.
 */
export type AuditRecommendation = {
/**
 * The specialized audit kind to suggest.
 */
kind: string,
/**
 * Why this kind is recommended — surfaced in the UI tooltip.
 */
reason: string,
/**
 * Number of TDs that drove the recommendation (the cluster size).
 * Used to rank multiple recommendations.
 */
cluster_size: number, };

/**
 * One row in the `audit_runs` table — one record per audit invocation.
 *
 * Inserted at audit start with `status = Running` and zeroed counts;
 * updated to a terminal status with populated counts when the pipeline
 * finishes. The frontend health badge reads the latest N rows for a
 * project to render the sparkline + delta chip.
 *
 * 0.8.2 — see migration 050 for schema. The `kind` field is forward-
 * compatible: we ship with `Full` only and extend to `Security`,
 * `Docker`, etc. in S2 without touching this struct.
 */
export type AuditRun = { id: string, project_id: string,
/**
 * `Full` | `Drift` | `Security` | `Docker` | `Performance` |
 * `Accessibility` | `Database` | `ApiDesign` | `Custom`.
 * Kept as String for forward-compat (new variants don't break
 * rows already on disk).
 */
kind: string, agent_type: string, started_at: string, ended_at?: string | null, duration_ms?: number | null,
/**
 * `Running` while in flight; `Completed` / `Failed` / `Cancelled` /
 * `Interrupted` once terminal. `Interrupted` (0.8.3 #311) means
 * the SSE stream ended before the executed chain completed, without an
 * explicit cancel — typically a rate-limit, claude crash, or
 * network blip. The frontend treats `Interrupted` specifically:
 * it shows a dynamic resume button naming the steps still to redo
 * instead of a fresh "Lancer".
 */
status: string,
/**
 * 0.8.3 (#311) — how many steps of the executed chain succeeded
 * (KT-931: a count, not the index of the last one — a step that failed
 * in the middle leaves the ones after it done). 0 = no step done yet.
 * A chained Full currently completes at 16. Raised on every `step_done`
 * where `validate_step_output` returns success=true; the steps a resume
 * re-runs come from `audit_run_steps`, not from this figure.
 */
last_completed_step: number,
/**
 * 076 — durable link to the validation discussion created in the SAME
 * transaction as the Completed status. The validate endpoint trusts
 * only this, never title/date heuristics.
 */
validation_discussion_id?: string | null,
/**
 * 076 — structured per-step outcomes (requested/succeeded/unchanged)
 * for partial runs; provenance for the drift oracle.
 */
step_outcomes_json?: string | null, td_critical: number, td_high: number, td_medium: number, td_low: number, td_total: number, td_resolved_since_last: number, td_new_since_last: number, td_carried_over: number,
/**
 * 0-100 health score computed by `compute_health_score` at the
 * moment of completion. `None` while `status == Running`.
 */
health_score?: number | null,
/**
 * Relative path under the project root, e.g.
 * `docs/tech-debt/_reconciliation-2026-05-13.md`.
 */
report_path?: string | null,
/**
 * Raw JSON string of `Vec<AuditRecommendation>`, populated by the
 * completion-time cluster detector (Full audits only). Kept as String
 * in the model to avoid forcing schema migrations on every
 * recommendation-shape tweak.
 */
recommendations_json?: string | null,
/**
 * Commit, branch and source fingerprint at the run's start (KT-1021).
 */
head_sha?: string | null, branch?: string | null, source_fingerprint?: string | null,
/**
 * The model the run's agent used, when known.
 */
model?: string | null,
/**
 * Starter `kronn/project.toml` drafted for a repository without one
 * (KT-920); never written into the checkout.
 */
project_profile_draft?: string | null,
/**
 * KT-1211 — the user cancelled this run while this step was in flight
 * (0 = before step 1). `None` on a run nobody cancelled. A run cancelled
 * after a completed step is `Interrupted` (resumable) and carries this
 * flag; one cancelled before any step is `Cancelled`.
 */
cancelled_at_step?: number,
/**
 * KT-1211 — what moved in the sources between the run this one resumes
 * and the resume itself; saved so the timeline and the validation prompt
 * can say so after the one-off toast is gone.
 */
resume_drift?: string,
/**
 * KT-1353 — JSON of what the documentary gate let through (blockers the
 * committed docs held before the run, in docs no step owns) and repaired
 * by itself (exact gate replacements) during this run, and (KT-1388) the
 * stack conflicts / unproven closures the documents still hold, which
 * never fail the run:
 * `{"preexisting":[{path,message}],"advisories":[{code,path,message}],"autofixes":[{step,path,kind,from,to}]}`.
 * Absent when there was nothing to report.
 */
documentary_notes?: string,
/**
 * KT-1320 — the model tier the run was launched with (`economy`,
 * `default`, `reasoning`); absent on a run recorded before it was kept.
 * A step retry or a resume reuses it unless the human picks another.
 */
tier?: string,
/**
 * KT-1320 — the named API connection the run's HTTP agent used, if any.
 */
connection_id?: string,
/**
 * KT-2753 — the exact model chosen for the run; absent when it used its tier's.
 */
requested_model?: string, };

/**
 * An audit run's tokens and cost per phase and in total (KT-1084).
 */
export type AuditRunCost = { run_id: string,
/**
 * The project's briefing discussion(s) opened since the previous Full run.
 */
briefing: AuditPhaseCost,
/**
 * The run's steps, its own and the ones it carried, each counted once.
 */
audit: AuditPhaseCost,
/**
 * The agent replies of the run's validation discussion.
 */
validation: AuditPhaseCost, total: AuditPhaseCost, };

/**
 * 0.8.4 (#298) — Per-step metrics for the post-audit recap panel.
 *
 * One row per step per `audit_runs` row. Inserted at `step_start`
 * (only the started-at + file_label fields are populated), finalized
 * at `step_done` (ended_at + duration_ms + tokens + cli_success), and
 * decorated by `step_warning` (#292) when the step's output doesn't
 * look right.
 *
 * The frontend ProjectCard reads `GET /api/audit-runs/:run_id/steps`
 * for a collapsed "▾ Détails du dernier audit" panel; the table is
 * sortable by `duration_ms` and `step_tokens` so the user can spot
 * the heaviest step at a glance.
 */
export type AuditRunStep = { audit_run_id: string, step_index: number, file_label: string, started_at: string, ended_at?: string | null, duration_ms?: number | null, step_tokens?: number | null, cumulative_tokens?: number | null,
/**
 * What the step's agent reported, parts apart (KT-927). Each is absent when
 * the runtime did not report it — which is not zero. `step_tokens` is
 * absent too when neither input nor output was reported: the step's cost is
 * unknown, never 0.
 */
input_tokens?: number | null, output_tokens?: number | null, cache_read_tokens?: number | null, cache_write_tokens?: number | null,
/**
 * `false` when the CLI exited non-zero OR `step_warning` fired.
 */
cli_success: boolean, step_warning?: string | null,
/**
 * Mirrors the `step_warning.repaired` field from #292.
 */
step_repaired_from_template: boolean,
/**
 * The target was already up to date: every gate passed and the agent had
 * nothing to change (KT-1130). Neither a success that wrote nor a failure.
 */
unchanged: boolean,
/**
 * A human accepted this failed step as it stands (KT-1131): when, who and
 * why. It counts as done; `cli_success` and `step_warning` keep the failure.
 */
accepted_at?: string, accepted_by?: string, accepted_reason?: string,
/**
 * KT-1211 — what became of the step's target when the step did not
 * succeed: `restored` (put back as it was before the step) or `partial`
 * (kept, with a visible partial marker). `None` when the step wrote
 * nothing wrong.
 */
target_state?: string,
/**
 * The step's cost in millionths of a dollar, when its agent reported one.
 */
cost_usd_micros?: number | null,
/**
 * For a step a resume inherited: the run that actually ran it. Its tokens,
 * duration and cost are that run's, not spent again.
 */
carried_from_run_id?: string | null,
/**
 * Without a reported cost: Kronn's estimate from the step's counters and
 * its run's served model. Computed on read, never stored.
 */
estimated_cost_usd_micros?: number,
/**
 * Why neither a reported nor an estimated cost exists.
 */
cost_unknown_reason?: string,
/**
 * The headline's parts, computed on read. Absent for a row stored before
 * its accounting was recorded: its headline is then the one it was stored with.
 */
breakdown?: AuditTokenBreakdown, };

/**
 * KT-977 — one step of the Full audit, known before any run: lets the UI
 * say what a step not yet run will produce.
 */
export type AuditStepInfo = { index: number, target_file: string, };

/**
 * Everything the audit timeline draws, in one request.
 */
export type AuditTimelineData = {
/**
 * Latest runs of every kind, newest first.
 */
runs: Array<AuditRun>,
/**
 * Steps of the newest Full and Partial runs, grouped by run in `runs` order.
 */
steps: Array<AuditRunStep>,
/**
 * Audits the branch's `docs/.kronn.json` records (another instance, an
 * attestation, legacy evidence), oldest first. Empty without the file.
 */
recorded_audits: Array<AuditEntry>, recorded_validated_at: string | null,
/**
 * Who validated and who opened the validation, from `.kronn.json`
 * (only while `recorded_validated_at` is set).
 */
recorded_validated_by: string | null, recorded_validation_started_by: string | null,
/**
 * The validation discussion linked to the latest run when that run is
 * Completed, archived or not: the timeline offers to validate once it
 * has finished.
 */
latest_validation: AuditTimelineValidation | null,
/**
 * The project's audit lease is held by a run that could not be settled:
 * every launch is refused until the cleanup action releases it (KT-1134).
 */
lease_orphaned: boolean,
/**
 * Why the server would refuse a validation now (`None` = it accepts):
 * the UI shows the reason instead of offering the action.
 */
validation_block: ValidationBlock | null,
/**
 * The docs behind an `unresolved_unknowns` block; empty otherwise.
 */
unresolved_unknowns: Array<string>,
/**
 * The audit run the repository describes (KT-1199): a colleague's run
 * after a fetch or a rebase, read off the working tree at every call.
 */
repo: RepoAuditRun | null,
/**
 * The repository's run is the project's state here and the server would
 * accept a validation from it: the timeline offers to validate.
 */
repo_can_validate: boolean, };

export type AuditTimelineValidation = { discussion_id: string,
/**
 * The server's verdict, from the durable completion stamp: the one
 * parser of the signal lives in the backend.
 */
finished: boolean, archived: boolean, completed_at: string | null,
/**
 * Pseudo of the operator whose audit opened the validation.
 */
started_by: string | null, validated_by: string | null, validated_at: string | null, };

export type AuditTodo = { file: string, line: number, text: string, };

/**
 * What a step's headline (`step_tokens`) is made of. When the cache split is
 * known (`uncached_input` set), the headline is the fresh traffic — uncached
 * input plus output — and `total_with_cache` the vendor's full traffic. When
 * it is not, the headline is `input_as_reported` plus output. Each part is
 * absent when unknown, never 0.
 */
export type AuditTokenBreakdown = { uncached_input?: number, input_as_reported?: number, output?: number, cache_read?: number, cache_write?: number, total_with_cache?: number, };

/**
 * Why Kronn disabled a workflow on its own (KT-1037).
 */
export type AutoDisableReason = "agent_edit" | "dependency_edited_by_agent" | "created_by_agent" | "imported" | "pending_approval" | "repeated_failure";

/**
 * A workflow Kronn disabled on its own and no human has enabled since.
 */
export type AutoDisabledWorkflow = { id: string, name: string, project_id: string | null, trigger: WorkflowTrigger, reason: AutoDisableReason, disabled_at: string,
/**
 * The agent's name, or "import".
 */
disabled_by: string,
/**
 * What changed, in a few words ("steps changed by Codex").
 */
summary: string,
/**
 * False for a workflow listed only because it holds lines to approve.
 */
enabled: boolean,
/**
 * The Exec lines awaiting a human's approval, sub-workflows included.
 */
pending_lines: Array<PendingApprovalLine>,
/**
 * Approvals that only the editor can give (scripts, saved Quick Execs).
 */
unlisted_approvals: number,
/**
 * The workflows it runs as sub-workflows, nested ones included: the
 * review shows them inside it rather than as items of their own.
 */
sub_workflow_ids: Array<string>,
/**
 * KT-2339 — for a schedule Kronn paused, the disabled sub-workflow its
 * runs stop on, read at the listing.
 */
disabled_sub_workflow?: DisabledSubWorkflow,
/**
 * The version a person last had is kept: the review shows what changed since.
 */
kept_version?: boolean, };

/**
 * Auto-trigger regex buckets declared in a skill's frontmatter YAML.
 *
 * ```yaml
 * auto_triggers:
 *   common:
 *     - "\\b(pdf|docx?|xlsx?)\\b"
 *   fr:
 *     - "génér.+(fichier|rapport)"
 *   en:
 *     - "generate.+(file|report)"
 * ```
 *
 * The frontend combines `common` + the entry matching the discussion
 * language (or `en` as fallback) into a single regex list, and tests
 * every pattern against the pending message.
 */
export type AutoTriggers = { common?: Array<string>,
/**
 * Per-locale patterns keyed by IETF language tag (`fr`, `en`, `es`,
 * ...). Additional locales can be added without a code change.
 */
locales?: Record<string, string[]>, };

/**
 * One database copy, as the disk report lists it.
 */
export type BackupFile = { name: string, path: string, kind: BackupKind,
/**
 * With its `-wal`/`-shm` companions, or the whole `.partial` tree.
 */
bytes: number, modified_at: string | null, };

/**
 * The backups section of the disk report.
 */
export type BackupInventory = { dir: string,
/**
 * `KRONN_BACKUP_DIR` points outside the data volume.
 */
external: boolean,
/**
 * Newest first.
 */
files: Array<BackupFile>, total_bytes: number,
/**
 * Of those, what interrupted copies left.
 */
partial_bytes: number, keep: number,
/**
 * `0` = no byte bound.
 */
max_bytes: number,
/**
 * Free space a backup must leave on its volume.
 */
min_free_bytes: number, last_refusal: BackupRefusal | null, };

/**
 * What a database copy on disk is.
 */
export type BackupKind = "auto" | "manual" | "pre_migration" | "partial";

/**
 * One named copy the purge removed, or why it did not.
 */
export type BackupPurgeItem = { path: string, purged: boolean, bytes: number, reason: string | null, };

/**
 * Why the last backup was refused, until one succeeds.
 */
export type BackupRefusal = { at: string, reason: string, };

export type BatchCompareAiEvaluation = { score: number, confidence: number, positives: Array<string>, negatives: Array<string>, contract_violations: Array<string>, judge_run_id: string, judge_agent: AgentType, judge_tier: ModelTier, judge_model: string | null, judge_duration_ms: number | null, judge_tokens_used: number | null, rubric_version: string, judged_at: string, };

export type BatchCompareDetails = { run_id: string, prompt_compatibility: ComparePromptCompatibility, improvement_availability: CompareImprovementAvailability, evaluations: Array<BatchCompareEvaluation>, latest_judge_run: BatchCompareJudgeRun | null, };

export type BatchCompareEvaluation = { discussion_id: string, manual_score: number | null, manual_updated_at: string | null, ai: BatchCompareAiEvaluation | null, };

export type BatchCompareJudgeRun = { id: string, status: string, judge_agent: AgentType, judge_tier: ModelTier,
/**
 * True when the selected judge agent also produced one of the candidate
 * answers. The verdict remains usable but the UI must expose the bias.
 */
self_evaluation: boolean, judge_model: string | null, judge_discussion_id: string | null, rubric_version: string, prompt_review: BatchComparePromptReview | null, error: string | null, tokens_used: number | null, duration_ms: number | null, started_at: string, finished_at: string | null, };

export type BatchComparePromptFinding = { text: string, affects: BatchComparePromptImpact, };

export type BatchComparePromptImpact = "all" | "some";

export type BatchComparePromptReview = { worth_improving: boolean, strengths: Array<string>, weaknesses: Array<BatchComparePromptFinding>, recommendations: Array<BatchComparePromptFinding>, };

/**
 * KT-2270 — one worktree or branch a batch delete kept.
 */
export type BatchDeleteKept = { kind: BatchDeleteKeptKind,
/**
 * The worktree's path as its row named it (a worktree).
 */
path: string | null,
/**
 * The branch (a branch, when known).
 */
branch: string | null, reason: BatchDeleteKeptReason,
/**
 * The English sentence `kept_worktrees` or `kept_branches` carries, for
 * agents and logs.
 */
detail: string, };

/**
 * KT-2270 — what a batch delete kept: a worktree, or a branch whose worktree went.
 */
export type BatchDeleteKeptKind = "worktree" | "branch";

/**
 * KT-2270 — why a batch delete kept an item, a code the interface words; `other`
 * is a text Kronn did not write (git's output, a failed check), quoted as received.
 */
export type BatchDeleteKeptReason = { "code": "shared_worktree", discussions: Array<string>, } | { "code": "unregistered_worktree" } | { "code": "unmanaged_worktree" } | { "code": "unsaved_work" } | { "code": "unreadable_worktree" } | { "code": "nested_repository" } | { "code": "partly_removed" } | { "code": "unmerged_commit", commit: string, } | { "code": "branch_in_use" } | { "code": "not_the_discussion_branch", expected: string, } | { "code": "no_own_branch" } | { "code": "other" };

/**
 * 0.6.0 — payload for `POST /api/quick-apis/:id/batch`. Fan-out the same
 * QA over a list of items (sub-domains, ticket keys, languages, etc.)
 * without needing a workflow. Mirror of the `BatchApiCall` step type
 * but standalone — uses the same parallel HTTP executor under the hood.
 */
export type BatchRunQuickApiRequest = {
/**
 * Items to fan-out over. Accepts:
 *   - JSON array of strings (each fills the QA's first variable):
 *     `["www.example.com", "de.example.com", "fr.example.com"]`
 *   - JSON array of objects (each key maps to a variable name):
 *     `[{"host":"www.example.com","limit":"5"}, ...]`
 */
items: JsonValue,
/**
 * Max parallel HTTP calls (default 5, hard-capped at 20).
 */
concurrent_limit?: number | null, };

/**
 * Response from `POST /api/quick-apis/:id/batch`. The full aggregated
 * envelope produced by the BatchApiCall executor — the frontend renders
 * `envelope.data.items[]` as a per-item result table.
 */
export type BatchRunQuickApiResponse = { run_id: string,
/**
 * Overall status: `OK` (all succeeded), `PARTIAL` (some failed), `ERROR` (all failed).
 */
status: string, duration_ms: number, envelope: JsonValue | null, error: string | null, };

/**
 * Compact summary of a batch workflow run, with its parent linear run
 * resolved to a human-friendly (workflow name + run sequence number) label.
 * Consumed by the discussion sidebar to render a clickable pastille on each
 * batch group ("↗ run #3 de Recap hebdo") so users can trace a batch back
 * to the workflow that spawned it.
 */
export type BatchRunSummary = { run_id: string, batch_name: string | null, batch_total: number, batch_completed: number, batch_failed: number, batch_no_response: number, status: RunStatus,
/**
 * Id + name of the Quick Prompt that this batch fans out. Resolved from
 * the batch run's virtual `qp:<id>` workflow_id prefix. Used by the
 * sidebar as the batch folder label (instead of the first child disc's
 * title, which is just one ticket id among N and misleads users).
 */
quick_prompt_id: string | null, quick_prompt_name: string | null, quick_prompt_icon: string | null,
/**
 * Parent linear workflow run id (None for top-level manual batches).
 */
parent_run_id: string | null,
/**
 * Name of the workflow that spawned this batch, resolved at query time.
 * None when the parent run was deleted or this is a manual batch.
 */
parent_workflow_id: string | null, parent_workflow_name: string | null,
/**
 * 1-based position of the parent linear run among all runs of that
 * workflow (ordered by started_at). None for manual batches.
 */
parent_run_sequence: number | null,
/**
 * KT-2209 — whether a child's work is live: an agent, a dispatch or a
 * resume job (a command) registered under one of its keys, as the batch
 * delete checks. The sidebar offers « Stop the batch » while it is.
 */
live_work: boolean, };

/**
 * One bundled directive or profile as an import preview shows it (KT-1843):
 * reused when a local custom one says the same thing, created otherwise.
 */
export type BindingImportDecision = { kind: BindingKind, source_id: string, name: string,
/**
 * `reuse` or `create`.
 */
action: SkillImportAction,
/**
 * The local entry reused.
 */
existing_id: string | null, };

/**
 * What a bundled binding is (KT-1843).
 */
export type BindingKind = "directive" | "profile";

/**
 * The saved Quick Exec behind a blocker, and the program it hands run values to.
 */
export type BlockedQuickExec = { id: string, name: string,
/**
 * The CollectApiData source alias that runs it.
 */
source_alias: string,
/**
 * The program that receives run values, e.g. `aws`.
 */
program: string, };

/**
 * Structured discriminant for a non-terminal `Blocked` TaskExecution (KT-328). A
 * `Blocked` row also carries a human-readable `blocked_reason`, but a consumer
 * classifies the hold on THIS code — never by matching prose (KT-334 owns the
 * attention-center split). New codes are added here without a schema migration (the
 * column has no SQL CHECK); the strict `FromStr` is the domain guard, so a corrupt
 * value surfaces instead of being silently coerced. Variant names serialize to the
 * exact DB strings (snake_case) so `as_str` and the enum stay in lockstep.
 */
export type BlockedReasonCode = "awaiting_worker_acceptance" | "worker_session_committed_elsewhere" | "integration_target_not_checked_out" | "integration_refused" | "integration_target_drifted" | "lane_wait_exceeded" | "task_not_ready";

export type BootstrapProjectRequest = { name: string, description: string, agent: AgentType, mcp_config_ids?: Array<string>, skill_ids?: Array<string>,
/**
 * Model capability chosen in the bootstrap form's agent picker. Missing
 * keeps the skill-based default (Reasoning for Bootstrap++).
 */
tier?: ModelTier | null, };

export type BootstrapProjectResponse = { project_id: string, discussion_id: string, };

export type BriefingCommitConvention = "unknown" | "conventional" | "ticket_prefixed" | "free";

export type BriefingDefaultBranch = "unknown" | "main" | "master" | "develop" | "trunk";

/**
 * The folder the briefing proposes, and where the proposal comes from.
 */
export type BriefingDefaults = {
/**
 * Relative to the project root, without a trailing slash.
 */
docs_dir: string, docs_dir_source: BriefingDocsDirSource,
/**
 * The folder already exists in the project.
 */
folder_exists: boolean,
/**
 * What the proposed folder already holds.
 */
folder: DocsFolderState, };

/**
 * A location found in the repository, offered as a pre-filled answer.
 */
export type BriefingDetectedDoc = { path: string, kind: BriefingDocKind, is_dir: boolean, last_commit: string | null, };

/**
 * What a documentation location is, classified by Kronn from its path.
 */
export type BriefingDocKind = "readme" | "docs" | "wiki" | "adr" | "api" | "contributing" | "markdown";

/**
 * One documentation location recorded in the briefing.
 */
export type BriefingDocLocation = {
/**
 * Repository-relative, normalised, `/`-separated.
 */
path: string,
/**
 * Recomputed by Kronn on save; the client's value is ignored.
 */
kind: BriefingDocKind, state: BriefingDocState, note: string,
/**
 * At most one source of truth per kind.
 */
source_of_truth: boolean,
/**
 * `YYYY-MM-DD` of the last commit touching the path, read by Kronn on save.
 */
last_commit: string | null, };

/**
 * The state the user gives a location. `Unknown` is an unanswered state.
 */
export type BriefingDocState = "unknown" | "recent" | "old" | "obsolete" | "partial" | "reference";

export type BriefingDocsAnswers = { locations: Array<BriefingDocLocation>, };

export type BriefingDocsDirSource = "project_override" | "existing" | "global_default" | "default";

export type BriefingEnvironment = { kind: BriefingEnvironmentKind, url: string, };

export type BriefingEnvironmentKind = "local" | "dev" | "staging" | "preprod" | "production" | "preview";

/**
 * An external documentation space: its kind and its address, nothing else.
 */
export type BriefingExternalDoc = { kind: BriefingExternalDocKind, url: string, };

/**
 * Where a project's documentation lives outside the repository.
 */
export type BriefingExternalDocKind = "confluence" | "notion" | "wiki" | "other";

/**
 * A project fact a briefing note can be attached to (KT-1196).
 */
export type BriefingFact = "tracker" | "tracker_key" | "forge" | "forge_repo" | "default_branch" | "commit_convention" | "signoff" | "merge_strategy" | "review" | "release_cadence" | "environments" | "people" | "external_docs";

export type BriefingForge = "unknown" | "github" | "gitlab" | "bitbucket" | "azure_devops" | "other";

export type BriefingMergeStrategy = "unknown" | "squash" | "rebase" | "merge_commit";

/**
 * A role and the name/contact the user typed; nothing else is recorded.
 */
export type BriefingPerson = { role: BriefingPersonRole, name: string, contact: string, };

export type BriefingPersonRole = "arbiter" | "tech_lead" | "devops" | "product_owner" | "qa";

/**
 * The answers `docs/project.md` is rendered from.
 */
export type BriefingProjectAnswers = { tracker: BriefingTracker,
/**
 * Jira project key, Linear team key, …: checked when a connection exists.
 */
tracker_key: string, forge: BriefingForge,
/**
 * `owner/name`; inferred from the project's git remote when empty.
 */
forge_repo: string, default_branch: BriefingDefaultBranch, commit_convention: BriefingCommitConvention, signoff_required: BriefingYesNo, merge_strategy: BriefingMergeStrategy, review_policy: BriefingReviewPolicy, release_cadence: BriefingReleaseCadence, environments: Array<BriefingEnvironment>, people: Array<BriefingPerson>,
/**
 * External documentation (Confluence, Notion, a wiki). Omitted when empty
 * so machine copies written before it stay identical.
 */
external_docs?: Array<BriefingExternalDoc>,
/**
 * KT-1196 — optional free-text note per fact: the "how" a closed option
 * cannot say. Omitted when empty so older machine copies stay identical.
 */
notes?: { [key in BriefingFact]?: string }, };

export type BriefingProjectRules = { rules: Array<ProjectRule>, };

export type BriefingReleaseCadence = "unknown" | "continuous" | "scheduled" | "on_demand";

export type BriefingReviewPolicy = "unknown" | "no_review" | "one_approval" | "two_approvals";

export type BriefingTracker = "unknown" | "jira" | "github_issues" | "gitlab_issues" | "linear" | "other" | "none";

export type BriefingYesNo = "unknown" | "yes" | "no";

/**
 * A citation that blocks the validation, with the doc that carries it.
 */
export type BrokenDocCitation = { doc: string, citation: CitationStatus, };

export type BrowseEntry = { name: string, path: string,
/**
 * This directory is itself a working copy — worth selecting as is.
 */
is_repository: boolean, };

export type BrowseListing = {
/**
 * The directory listed, as Kronn reaches it.
 */
path: string,
/**
 * Its parent, when the parent is still inside an allowed root.
 */
parent: string | null,
/**
 * Where browsing may start. Always sent, so the wizard can offer them
 * again after a refusal.
 */
roots: Array<BrowseRoot>, entries: Array<BrowseEntry>,
/**
 * Subdirectories beyond the cap, not listed.
 */
truncated: boolean, };

/**
 * Named server-visible root offered by the setup folder browser.
 */
export type BrowseRoot = { label: string, path: string, };

/**
 * The whole assessment: a verdict, plus every axis so the reason is visible.
 */
export type BudgetAssessment = { verdict: BudgetVerdict, axes: Array<BudgetAxis>,
/**
 * Why, in one sentence, for whoever reads it in a log or a tooltip.
 */
reason: string,
/**
 * The traffic axis with the cache told apart from the real input. `None`
 * when the caller had no counters to split (see `assess`).
 */
traffic: TrafficBreakdown | null, };

/**
 * One axis of the assessment, kept separate so a report can name WHICH ceiling
 * is close instead of a bare colour.
 */
export type BudgetAxis = { name: string,
/**
 * `None` when unmeasured — never 0, which would read as "cost nothing".
 */
current: number | null, ceiling: number,
/**
 * Share of the ceiling used. `None` when unmeasured.
 */
ratio: number | null, };

/**
 * Which ceiling a session is closest to, and how close.
 */
export type BudgetVerdict = "ok" | "warn" | "rotate" | "unknown";

/**
 * KT-1727 — where a cargo command's time went, read from the lines cargo and
 * the test runners print. Cargo prints nothing for a fresh package, so the
 * counts are the packages it had to compile or check.
 */
export type BuildMeasure = {
/**
 * Cargo's `Finished … in <time>` lines, summed: the compile phase.
 */
build_ms?: number,
/**
 * The test runs' own times (libtest `finished in`, nextest `Summary`), summed.
 */
test_ms?: number,
/**
 * Packages from a local path (the workspace, path dependencies) that
 * cargo compiled or checked.
 */
local_crates_compiled: number,
/**
 * Packages from a registry or git that cargo compiled or checked.
 */
dependencies_compiled: number, };

/**
 * One **child workflow** declared inside a bundle (2026-06-11). The
 * parent workflow's `SubWorkflow` step references it via
 * `sub_workflow_id: "@bundle:<bundle_id>"`; the server creates the
 * child FIRST (so its real id exists before the parent's step is
 * substituted) and the child inherits the parent's `project_id` when
 * it doesn't set its own (so linked_repos / project MCPs / the
 * `[TRIAGE]` addendum apply inside the child run — see
 * `docs/design/decomposed-autopilot-presets.md` INV-3).
 */
export type BundleChildWorkflow = { bundle_id: string, name: string, project_id: string | null, trigger: WorkflowTrigger, steps: Array<WorkflowStep>, actions: Array<WorkflowAction>, safety: WorkflowSafety | null, workspace_config: WorkspaceConfig | null, concurrency_limit: number | null, concurrency_key: string | null, guards: WorkflowGuards | null, artifacts: Record<string, ArtifactSpec>, on_failure: Array<WorkflowStep>, exec_allowlist: Array<string>, variables: Array<PromptVariable>,
/**
 * 0.8.5 — optional initial state. Default `true` for back-compat
 * (every UI-driven create stays enabled by default). The MCP
 * `workflow_create_draft` tool sets this to `false` so an
 * agent-spawned workflow lands in the user's Workflows page in a
 * disabled state, ready for review + manual enable. Avoids the
 * "agent just created a cron workflow that fires unattended"
 * failure mode while still letting agents accelerate the
 * adoption of Kronn by drafting common patterns autonomously.
 */
enabled?: boolean | null, project_scope?: WorkflowProjectScope, retention?: WorkflowRetention, refs?: { [key in string]: ResourceRef }, };

/**
 * How an update from a repository bundle treats its copy (KT-2202).
 */
export type BundleCopyUpdate = "if_unchanged" | "overwrite";

/**
 * One artifact that was created by the bundle endpoint. The
 * `bundle_id` is the placeholder the caller used; the `id` is the
 * real DB id the artifact now lives at.
 */
export type BundleCreated = { bundle_id: string, id: string, name: string, };

/**
 * One Custom API plugin declared inside a bundle. The wrapped
 * `payload` mirrors what `POST /api/mcps/configs` accepts for the
 * `Custom API` flow (`materialize_custom_server` consumes it).
 */
export type BundleCustomApi = { bundle_id: string, name: string, base_url: string, description?: string, docs_url?: string | null,
/**
 * 0.8.6 — auth scheme. `ApiAuthKind: Default = None`, so the field
 * is back-compat for any payload that omits it (pre-0.8.6 Custom
 * plugins keep working unchanged). When set, the materialized
 * `ApiSpec.auth` carries it instead of hardcoding `None` — which
 * is what made Custom plugins muets côté auth pre-fix (caught
 * 2026-05-19 on Didomi audit).
 */
auth: ApiAuthKind,
/**
 * List of `{label, value}` pairs. The backend slugifies each label
 * into an `env_key` (UPPER_SNAKE_CASE) and stores the value in the
 * encrypted env blob alongside the rest.
 */
fields?: Array<CustomApiField>,
/**
 * 0.8.6 — endpoints the user (often via the `CustomApiAiHelper`
 * fetching the docs) wants declared on this plugin. Without these,
 * the executor's allowlist refuses any agent-driven ApiCall — so
 * declaring them at create time is what flips `mcp_list`'s hint
 * from `NEEDS_RESEARCH` to `READY`. Blank-path entries are
 * silently dropped at materialize time. Each entry: `{path,
 * method, description}` (matches the existing `ApiEndpoint`
 * shape).
 */
endpoints?: Array<ApiEndpoint>,
/**
 * Headers sent on every call (see `ApiSpec::default_headers`).
 */
default_headers?: Array<ApiDefaultHeader>,
/**
 * Endpoint the "Test" button calls (see `ApiSpec::test_endpoint`).
 */
test_endpoint?: string, };

/**
 * One Quick API declared inside a bundle.
 */
export type BundleQuickApi = { bundle_id: string, name: string, icon: string | null, description: string, project_id: string | null, api_plugin_slug: string, api_config_id: string, api_endpoint_path: string, api_method: string | null, api_query: { [key in string]: string } | null, api_path_params: { [key in string]: string } | null, api_headers: { [key in string]: string } | null, api_body: JsonValue | null, api_extract: ExtractSpec | null, api_pagination: PaginationSpec | null, api_timeout_ms: number | null, api_max_retries: number | null, variables: Array<PromptVariable>, profile_ids: Array<string>, directive_ids: Array<string>, };

/**
 * One Quick Prompt declared inside a bundle. The `bundle_id` is the
 * placeholder used by `@bundle:<id>` references in the workflow
 * JSON; the wrapped `request` is the same payload `/api/quick-prompts`
 * expects.
 */
export type BundleQuickPrompt = { bundle_id: string, name: string, icon: string | null, prompt_template: string, variables: Array<PromptVariable>, agent: AgentType | null, connection_id: string | null, project_id: string | null, skill_ids: Array<string>, profile_ids: Array<string>, directive_ids: Array<string>, tier: ModelTier, agent_settings: AgentSettings | null, description: string, };

/**
 * Top-level bundle payload. Every section is optional except
 * `workflow` — the bundle is anchored on its workflow. An empty
 * bundle (no QP/QA/CustomAPI, just a workflow) is valid and
 * behaves like a regular `POST /api/workflows`.
 */
export type BundleRequest = { quick_prompts?: Array<BundleQuickPrompt>, quick_apis?: Array<BundleQuickApi>, custom_apis?: Array<BundleCustomApi>,
/**
 * Child workflows created before the parent (2026-06-11). Referenced
 * from the parent's `SubWorkflow` step via `@bundle:<bundle_id>` on
 * `sub_workflow_id`. Cycle / depth / no-gate are validated against the
 * in-memory bundle graph + existing DB workflows.
 */
child_workflows?: Array<BundleChildWorkflow>, workflow: CreateWorkflowRequest, };

/**
 * Response payload from `POST /api/workflows/bundle`. Each section
 * mirrors the request's section so the frontend can show "Created N
 * QPs / M QAs / K Custom APIs / 1 Workflow".
 */
export type BundleResponse = { quick_prompts: Array<BundleCreated>, quick_apis: Array<BundleCreated>, custom_apis: Array<BundleCreated>,
/**
 * Child workflows created before the parent (2026-06-11).
 */
child_workflows: Array<BundleCreated>,
/**
 * The workflow doesn't have a `bundle_id` (only one per bundle);
 * the frontend uses `id` + `name` to navigate to it.
 */
workflow: BundleWorkflowCreated,
/**
 * Whether the created chain can start (KT-1138): every blocker of the
 * workflow, its child workflows and rollback chains.
 */
readiness: WorkflowReadiness, };

/**
 * One line about a task: enough to recognise it, not enough to re-read it.
 */
export type BundleTask = { reference: string, title: string, status: string,
/**
 * `n/m` — an agent needs the shape of the remaining work, not every
 * sentence of it.
 */
dod_progress: string | null, };

export type BundleWorkflowCreated = { id: string, name: string, };

/**
 * A custom skill carried by a workflow or Page export (KT-1446): the file as
 * stored, so the importer recreates it byte for byte.
 */
export type BundledSkill = {
/**
 * The id on the exporting Kronn (`custom-<slug>`).
 */
id: string, name: string,
/**
 * The newest version index on the exporting Kronn, when it has a history.
 */
version?: number,
/**
 * Hex sha256 of `content`.
 */
sha256: string,
/**
 * The skill file (frontmatter + body), without any project scope.
 */
content: string, };

/**
 * The reviewer a campaign names at creation. A delivery is never addressed to
 * an agent no session serves: `agent` and `model` are what the campaign room
 * is configured with, `Human` leaves the room to the person.
 */
export type CampaignReviewer = { kind: CampaignReviewerKind, agent?: AgentType, model?: string,
/**
 * The named connection of a `Custom` remote model.
 */
connection_id?: string,
/**
 * The campaign did not ask for this reviewer: Kronn chose it.
 */
defaulted: boolean, };

/**
 * Who reviews the deliveries of a campaign (KT-1643).
 */
export type CampaignReviewerKind = "agent" | "remote_model" | "human";

export type CampaignTaskCandidate = { task: PlanningTaskSummary, plan_position: number, launchable: boolean, reasons: Array<CampaignTaskReason>, };

/**
 * Stable reasons why a plan entry cannot be selected by a campaign. Codes are
 * for clients; `detail` stays readable for agents and humans.
 */
export type CampaignTaskReason = { code: string, detail: string, };

/**
 * Exact default worker choice for a campaign. The typed target preserves the
 * identity (including an exact joined CLI session); model and profile remain
 * explicit, independently overrideable launch dimensions.
 */
export type CampaignWorkerSelection = { target: MessageTarget, model?: string | null, profile_id?: string | null, };

export type CancellationCleanupPolicy = "preserve" | "remove_if_clean";

/**
 * Evidence from a runtime listing, kept apart from availability: a listing
 * is not proof of access, so `NotListed` is a warning, never a refusal.
 */
export type CatalogListing = "unknown" | "listed" | "not_listed";

/**
 * One model as Kronn's shared contract sees it. `id` is an opaque encoding
 * of `(runtime_target_id, model_id)` — stable across reconciliation, free of
 * delimiter ambiguity and never derived from `display_name`.
 */
export type CatalogModelEntry = { id: string,
/**
 * Durable execution target namespace. CLI families use
 * `agent:<canonical-slug>`; named OpenAI-compatible connections use
 * `http:<immutable-connection-id>`. Transport selection is intentionally
 * not encoded here: direct CLI and ACP are routes to the same target.
 */
runtime_target_id: string,
/**
 * Projection metadata used by existing UI and runner code. It is not
 * part of the catalog identity.
 */
agent_type: AgentType,
/**
 * The exact model identifier as the runtime/provider knows it — what a
 * `--model` flag or API `model` field must receive.
 */
model_id: string, display_name: string,
/**
 * Provider-reported canonical model identity. For Claude aliases this
 * lets Kronn relate two CLI identifiers without treating either one as
 * an automatic substitute for the other.
 */
resolved_model?: string | null,
/**
 * Provider-supplied explanatory text, retained verbatim when discovery
 * exposes it. `None` means the source did not report a description.
 */
description?: string | null,
/**
 * Operator-set label override. When present, selectors show this
 * instead of `display_name`, even after the record is reconciled to
 * `Live` (KT-531: operator display choices survive reconciliation).
 */
display_alias?: string | null, provenance: ModelProvenance, availability: ModelAvailability, unavailable_reason?: ModelUnavailableReason | null, unavailable_detail?: string | null,
/**
 * KT-2003 — `unavailable_detail` as a code, when Kronn wrote it.
 */
unavailable_code?: CatalogReasonCode | null, capabilities: Array<string>, reasoning_modes: Array<string>, default_reasoning_mode?: string | null,
/**
 * Operator-assigned Economy/Default/Reasoning tier, if any. Survives
 * reconciliation the same way `display_alias` does.
 */
tier_assignment?: ModelTier | null,
/**
 * Coarse cost classification. `None` means neither reconciliation nor an
 * operator has assessed it — the UI must render this as "unknown", never
 * as free or paid. Overlay field: survives reconciliation like
 * `display_alias`/`tier_assignment`.
 */
cost_hint?: ModelCostHint | null,
/**
 * What the source's own listing says of the price. `cost_hint`, the
 * owner's choice, wins over it.
 */
listed_cost?: ModelCostHint,
/**
 * Free-text confidentiality note (e.g. "routed through a third-party
 * gateway"). Structural/provider-level, never per-model boilerplate
 * invented for a specific name. Overlay field, same survival rule as
 * `cost_hint`.
 */
privacy_note?: string | null,
/**
 * True when this identity was ever created as a manual entry (even if
 * its provenance has since been promoted to `Live` by reconciliation).
 * Kept for the audit trail required by KT-531.
 */
manual_origin: boolean,
/**
 * First time this identity was ever seen (any provenance).
 */
first_seen_at: string,
/**
 * Last time this identity was confirmed present by a live discovery.
 * Manual and migrated rows remain `None` until a live reconciliation.
 */
last_seen_at?: string | null,
/**
 * Last time Kronn attempted to verify this identity, live or not.
 */
last_checked_at: string,
/**
 * What the runtime's own model listing says about this model. Evidence
 * only: `not_listed` warns before launch, it never refuses.
 */
listing?: CatalogListing,
/**
 * Last time a real call to this model answered. Being listed is not
 * being served: `None` means no call has proven it yet.
 */
last_answered_at?: string | null, created_at: string, updated_at: string, };

/**
 * Structured, catalog-driven preflight diagnostic. Shared by discussion
 * dispatch, Quick Prompt runs, comparisons and workflow steps so the UI
 * renders one consistent card regardless of the launch surface.
 */
export type CatalogPreflightFailure = { runtime_target_id: string, agent_type: AgentType, model_id?: string | null, reason: ModelUnavailableReason, detail: string,
/**
 * KT-2003 — `detail` as a code, when Kronn wrote it.
 */
detail_code?: CatalogReasonCode | null, last_checked_at: string,
/**
 * Machine-readable recommended next step (`"configure_manual_model"`,
 * `"recheck_catalog"`, `"install_cli"`, `"authenticate"`,
 * `"choose_another_model"`). The frontend
 * maps this to the recheck/settings shortcut; it is deliberately not a
 * prose sentence so i18n stays centralized in the frontend dictionaries.
 */
recommended_action: string,
/**
 * Live identifier resolving to the same provider model, when discovery
 * reported one. Refusals expose it as operator guidance; successful
 * same-agent fallbacks use `CatalogPreflightWarning` instead.
 */
replacement?: string | null, };

export type CatalogPreflightResolution = { requested_model: string | null, effective_model: string | null, warning?: CatalogPreflightWarning | null,
/**
 * Shown before the run, which still goes ahead: the runtime's complete
 * listing does not contain the model.
 */
notice?: string | null,
/**
 * KT-2003 — `notice` as a code.
 */
notice_code?: CatalogReasonCode | null, };

/**
 * Non-blocking catalogue decision made immediately before a launch. The
 * requested and effective identifiers remain distinct so execution history
 * can explain an automatic same-agent replacement without rewriting config.
 */
export type CatalogPreflightWarning = { requested_model: string, effective_model: string, reason: ModelUnavailableReason, detail: string,
/**
 * KT-2003 — `detail` as a code, when Kronn wrote it.
 */
detail_code?: CatalogReasonCode | null, replacement_source: CatalogReplacementSource, equivalent_tier: ModelTier, };

/**
 * KT-2003 — a reason Kronn itself writes (an unavailable agent, a refused
 * model), as a stable code and its parameters. It rides next to the English
 * sentence the API keeps for agents and logs; the interface writes the
 * sentence from its own locale files. A text that comes from a third party
 * (a provider's error body, a CLI's stderr) is a `detail` parameter, quoted
 * as received. An older client ignores the field; a newer code a client does
 * not know falls back to the English sentence.
 */
export type CatalogReasonCode = { "code": "native_full_access_required", agent: string, } | { "code": "catalog_not_refreshed" } | { "code": "catalog_refresh_failed", detail: string, } | { "code": "catalog_lookup_failed", detail: string, } | { "code": "discovery_timeout" } | { "code": "agent_cli_missing", agent: string, } | { "code": "agent_auth_required", agent: string, } | { "code": "agent_turned_off", agent: string, } | { "code": "catalog_invalid", agent: string, } | { "code": "catalog_too_large", agent: string, } | { "code": "discovery_failed", agent: string, } | { "code": "cli_discovery_failed", agent: string, } | { "code": "catalog_http_error", agent: string, status: number, } | { "code": "discovery_unsupported" } | { "code": "model_disappeared", model_id: string, } | { "code": "model_disappeared_no_replacement", model_id: string, tier: ModelTier, agent: string, } | { "code": "model_unavailable", model_id: string, } | { "code": "model_not_found", status: number, } | { "code": "model_access_denied", status: number, } | { "code": "model_not_chat", model_id: string, capabilities: Array<string>, } | { "code": "model_not_listed", model_id: string, agent: string, version: string | null, };

export type CatalogReplacementSource = "resolved_model" | "equivalent_tier";

/**
 * Whether a tier can launch, and on which model. `requested_model` is `None`
 * when nothing is configured and the runtime's own default applies.
 */
export type CatalogTierVerdict = { tier: ModelTier, requested_model?: string | null, effective_model?: string | null, launchable: boolean, reason?: ModelUnavailableReason | null,
/**
 * Why the tier is refused, or why another model runs in its place.
 */
detail?: string | null,
/**
 * KT-2003 — `detail` as a code, when Kronn wrote it.
 */
detail_code?: CatalogReasonCode | null,
/**
 * A launchable tier's pre-launch warning (model absent from the listing).
 */
notice?: string | null,
/**
 * KT-2003 — `notice` as a code.
 */
notice_code?: CatalogReasonCode | null, };

/**
 * The fallback of one mode row, for display: its own link, the links inherited
 * through the rows of the fallbacks, or the reason it is refused.
 */
export type ChainView = { agent: AgentType, mode: FallbackMode, links: Array<LinkView>, inherited: Array<InheritedView>, error?: string, };

/**
 * The workflow itself, or a resource it uses, that an agent edited.
 */
export type ChangedResource = { workflow_id: string, workflow_name: string,
/**
 * `workflow`, `prompt`, `qa`, `qe` or `skill`.
 */
kind: string, id: string, name: string, edited_by: string,
/**
 * The first edit since a human's version.
 */
edited_at: string, changes: Array<WorkflowFieldChange>,
/**
 * Fields whose earlier value was too large to keep.
 */
omitted: Array<string>, deleted: boolean, };

export type CheckBriefingDocRequest = { path: string, };

/**
 * What a CI check is known to be. `Unknown` is its own value: a check nobody
 * could read is not a passing one.
 */
export type CiState = "passing" | "failing" | "unknown";

export type CitationDriftReport = { sources_state: SourcesState, sections: Array<SectionCitations>, broken_count: number, moved_count: number, unchanged_count: number, };

/**
 * `GET /api/projects/:id/citation-drift`: broken and moved citations per
 * section, plus the last scheduled re-verification.
 */
export type CitationDriftResponse = { last_scheduled_check: ScheduledCheck | null, sources_state: SourcesState, sections: Array<SectionCitations>, broken_count: number, moved_count: number, unchanged_count: number, };

export type CitationState = "unchanged" | "moved" | "changed" | "removed" | "file_missing";

export type CitationStatus = { cite: string, file: string, line: number | null, end_line: number | null, state: CitationState,
/**
 * Where a moved citation now starts.
 */
current_line: number | null, };

/**
 * KT-2206 — one object the exported steps name outside the typed fields and
 * the declared refs, or that they bind and that no longer exists here. One
 * per object, with every place that names it.
 */
export type CitedObject = {
/**
 * `workflow`, `page`, `quick_prompt`, `quick_api`, `quick_exec`, or, for
 * a missing one, `skill`, `directive`, `profile`.
 */
kind: string, id: string,
/**
 * Its name on this instance; empty when it no longer exists.
 */
name: string,
/**
 * The name of its project; `None` for a global object.
 */
project?: string,
/**
 * The file carries it (with what it uses) because a step cites its id.
 */
included: boolean,
/**
 * It no longer exists on this instance: nothing can carry it.
 */
missing: boolean,
/**
 * Why the file could not carry it although it exists, or why it is in
 * the file although it was removed.
 */
reason?: CitedReason,
/**
 * With [`CitedReason::BroughtBack`]: the row whose object uses it by
 * type, so the file carries it with that one.
 */
brought_by?: string, named_in: Array<CitedPlace>, };

/**
 * A step that names a [`CitedObject`], or a Quick object that binds it.
 */
export type CitedPlace = {
/**
 * The citing workflow; `None` for a Quick Prompt or a Quick API.
 */
workflow_id?: string,
/**
 * The workflow's name, or the Quick object's.
 */
owner: string,
/**
 * The step's name; `None` when the owner itself names it.
 */
step?: string, };

/**
 * KT-2206 — why a cited object is not in the file, or is in it although
 * removed. The interface words it; the server's own error stays in its log.
 */
export type CitedReason = "unreadable" | "too_many" | "too_large" | "out_of_scope" | "brought_back" | "page_action";

/**
 * Body of `POST /api/disc/claim-by-token`. A PEER calls this to ask "do you
 * host the room behind this invite code?". Authenticated by `from_invite_code`
 * naming one of our contacts AND a proof made with the secret it was paired
 * with over this request (KT-2369): the secret itself never crosses the wire
 * (so this endpoint is exempt from the bearer middleware).
 */
export type ClaimByTokenRequest = { token: string,
/**
 * The CALLING peer's own invite code — names a known contact here. It is
 * public: it proves nothing without `proof`.
 */
from_invite_code: string, };

export type ClaimByTokenResponse = {
/**
 * True iff WE host the room behind `token`; then we've shared it back.
 */
found: boolean, shared_id: string | null, title: string | null, };

export type CleanupOrphanEnvRequest = { keys: Array<string>, };

export type CleanupOrphanEnvResponse = { configs_updated: number, total_keys_removed: number, };

/**
 * DELETE /api/trust/{scope}/agents/{agent} (KT-2103) — an optional body: what
 * a raise asks, for when dropping the agent's exception would raise its level.
 */
export type ClearAgentTrustRequest = { acknowledged_risks?: boolean, acknowledged_vault_unprotected?: boolean, proof?: string | null, };

/**
 * A credential found in clear in a file, without its value.
 */
export type ClearCredentialView = {
/**
 * `provider_key` or `auth_token`.
 */
kind: string, name: string, provider: string,
/**
 * The same value is in `stored_credentials` and the key in use decrypts it.
 */
verified: boolean, };

export type CliReleaseInfo = { installed: string | null, latest: string | null, checked_at: string | null, check_error: string | null, update_available: boolean,
/**
 * The upgrade for the install that resolves, `None` when Kronn cannot
 * tell how ccusage was installed (KT-1956).
 */
update_command: string | null, };

/**
 * One vendor's counters for one CLI session. A `None` counter is a counter the
 * vendor does not publish — never a zero.
 */
export type CliSessionTelemetry = { cli_session_pk: number, vendor: string,
/**
 * Where the numbers came from, e.g. `claude-code-transcript`. Nothing in
 * this table is an estimate, and a consumer must be able to prove it.
 */
provenance: string, input_tokens: number | null, cache_creation_tokens: number | null, cache_read_tokens: number | null, output_tokens: number | null, measured_responses: number | null, models_json: string | null, window_start: string | null, window_end: string | null,
/**
 * The VENDOR's own cost figure when it publishes one (Vibe does, Claude
 * Code does not). Never merged with a Kronn estimate.
 */
vendor_cost_usd: number | null, read_offset: number, updated_at: string, };

/**
 * Body for `POST /api/projects/:id/clone-and-remap` — re-clone a project's
 * `repo_url` locally and re-point the existing project at the clone. Used to
 * recover projects whose path no longer resolves after a cross-machine DB
 * import (e.g. WSL `/home/...` paths on macOS).
 */
export type CloneAndRemapRequest = {
/**
 * Optional parent directory to clone into. When omitted the server picks
 * a sensible existing location (common parent of on-disk projects →
 * `KRONN_REPOS_DIR` → first existing scan path).
 */
parent_dir?: string | null, };

export type CloneAndRemapResponse = { project_id: string,
/**
 * The local path the project now points at (where the repo was cloned).
 */
new_path: string, };

/**
 * A clone is a `git clone` and a scan: no agent runs, so none is asked for
 * (an older client's `agent` field is ignored).
 */
export type CloneProjectRequest = { url: string, name?: string | null, };

export type CloneProjectResponse = { project_id: string, discussion_id: string | null, };

/**
 * [`EditAccess`] on the wire, for one agent of the room and a `code` grant.
 */
export type CodeEdit = "opened" | "unconfined" | "codex_sandbox" | "http_tools" | "full_level_required" | "no_sandbox" | "not_enabled" | "no_file_tools";

export type CollectApiDataConfig = { sources: Array<CollectApiDataSource>,
/**
 * Nombre maximal d'appels simultanés. Défaut 5, maximum 20.
 */
concurrent_limit?: number | null, };

export type CollectApiDataSource = {
/**
 * Clé stable dans `data.sources`.
 */
alias: string,
/**
 * Quick API enregistrée à exécuter. Vide lorsque la source est une
 * commande CLI déterministe (`quick_exec`).
 */
quick_api_id: string,
/**
 * Quick Exec enregistré. Vide pour les anciennes sources CLI inline.
 */
quick_exec_id: string,
/**
 * Commande CLI directe, sans shell, utile lorsque le plugin ne fournit
 * pas de spec REST mais expose un client local (AWS CLI, Fastly CLI…).
 */
quick_exec?: CollectQuickExecSource | null,
/**
 * Une erreur sur cette source fait échouer le step. Défaut : true.
 */
required: boolean,
/**
 * Variables locales injectées avant le rendu de cette Quick API. Les
 * valeurs peuvent elles-mêmes référencer le contexte du workflow.
 */
variables?: { [key in string]: string }, };

export type CollectQuickExecOutputFormat = "json" | "text" | "lines" | "csv";

export type CollectQuickExecSource = {
/**
 * Nom nu du binaire. Il doit aussi figurer dans `exec_allowlist` du WF.
 */
command: string,
/**
 * Arguments littéraux, rendus séparément par le moteur de templates.
 */
args: Array<string>,
/**
 * Timeout borné entre 1 et 1 800 secondes.
 */
timeout_secs?: number | null,
/**
 * Interprétation du stdout avant insertion dans `data.sources.<alias>`.
 */
output_format: CollectQuickExecOutputFormat, };

export type ComfyFamily = "flux_schnell" | "flux2_klein4b" | "sdxl" | "wan21_t2v" | "wan21_vace";

/**
 * Generation settings a user may override per slot in the card. Empty =
 * the family's measured default.
 */
export type ComfyGenSettings = { steps?: number | null, cfg?: number | null, sampler?: string | null, scheduler?: string | null, denoise?: number, };

/**
 * The local workflow accepted with the source images, kept across queueing and retries.
 */
export type ComfyReferenceContext = { endpoint: string, family: ComfyFamily, settings: ComfyGenSettings, };

/**
 * Saved under `[comfyui]` in config.toml. Empty slots mean "ComfyUI is not
 * offered as a media source".
 */
export type ComfyUiConfig = {
/**
 * Base URL; `None` = the default local address (`http://127.0.0.1:8188`,
 * `host.docker.internal` from Docker).
 */
endpoint?: string | null,
/**
 * Image model file (`checkpoints` or `diffusion_models`, per family).
 */
image_model?: string | null,
/**
 * Diffusion model file used for videos (`models/diffusion_models`).
 */
video_model?: string | null,
/**
 * The workflow validated when the image slot was chosen, so a job does
 * not depend on reading the checkpoint header again.
 */
image_family?: ComfyFamily | null,
/**
 * Where ComfyUI is installed, to tell "installed but stopped" from "not
 * installed"; `None` = `~/ComfyUI-Installs` (Comfy Desktop's default).
 */
install_dir?: string | null,
/**
 * The workflow the user chose for a model Kronn cannot recognise on its
 * own, keyed `<folder>/<file>`.
 */
model_families?: { [key in string]: ComfyFamily },
/**
 * Overrides of the family defaults, per slot.
 */
image_settings?: ComfyGenSettings, video_settings?: ComfyGenSettings, };

export type ComfyUiFamilyDefaults = { family: ComfyFamily, settings: ResolvedGenSettings, };

/**
 * One model file ComfyUI reports, and what Kronn can do with it.
 */
export type ComfyUiModel = {
/**
 * ComfyUI folder: `checkpoints` or `diffusion_models` (image or video).
 */
folder: string, file: string,
/**
 * `None` = Kronn does not know how to run it until the user picks its
 * workflow.
 */
family: ComfyFamily | null, modality: MediaModality | null,
/**
 * The family comes from the user's choice, not from the file.
 */
chosen: boolean, };

/**
 * What the ComfyUI card shows.
 */
export type ComfyUiStatus = {
/**
 * `online` (server answers), `offline` (installed, server down) or
 * `not_found` (nothing detected on this machine).
 */
state: string, endpoint: string, version: string | null, models: Array<ComfyUiModel>, image_model: string | null, video_model: string | null,
/**
 * Why the chosen video model cannot run yet (a missing text encoder or
 * VAE), in a sentence; `None` when it can.
 */
video_blocker: string | null,
/**
 * The one-command install for this OS, only where it was run and
 * verified; elsewhere the card links to the official download page.
 */
install_command: string | null, download_url: string,
/**
 * Models the card offers to download (KT-1385).
 */
suggestions: Array<ComfyUiSuggestion>,
/**
 * The folder checked for an installation, as configured or defaulted.
 */
install_dir: string,
/**
 * What the user typed, `None` while the defaults above apply.
 */
configured_endpoint: string | null, configured_install_dir: string | null, image_settings: ComfyGenSettings, video_settings: ComfyGenSettings,
/**
 * Each family's measured defaults, shown as the placeholders.
 */
family_defaults: Array<ComfyUiFamilyDefaults>,
/**
 * What this ComfyUI's KSampler accepts (empty while it is down).
 */
samplers: Array<string>, schedulers: Array<string>, };

/**
 * One suggested model, as the card shows it.
 */
export type ComfyUiSuggestion = { id: string, family: ComfyFamily, modality: MediaModality,
/**
 * Total size of its files, as the source serves them.
 */
bytes: number,
/**
 * Every file is already in ComfyUI.
 */
installed: boolean,
/**
 * Kronn can write into ComfyUI's model folders from here (a native
 * install; not from Docker, where those paths are the host's).
 */
downloadable: boolean, };

/**
 * A remark on a question that is not a decision: it reaches the asker and
 * leaves the card waiting.
 */
export type CommentDiscussionQuestionRequest = {
/**
 * The revision of the card the human saw; absent, the first one.
 */
revision?: number, idempotency_key: string, text: string, };

/**
 * One resolved policy, with where each half comes from.
 */
export type CommitPolicyView = { name: string, email: string,
/**
 * `setting`, `kronn_config`, `repository`, `conditional`, `kronn_global`, `global` or
 * `fallback`.
 */
identity_source: string, signoff: boolean,
/**
 * `setting`, `kronn_config`, `briefing`, `dco_file`, `commit_msg_hook`,
 * `history`, `kronn_global` or `default`.
 */
signoff_source: string, };

/**
 * What `POST /api/maintenance/disk/compact` answers.
 */
export type CompactNowResult = {
/**
 * `false`: a pass is already running; its progress is in the report.
 */
started: boolean, progress: RetentionProgress, };

export type CompareImprovementAvailability = "available" | "different_prompts" | "missing_prompt" | "no_shared_quick_prompt";

export type ComparePromptCompatibility = "identical" | "different" | "missing";

export type ConditionAction = { "type": "Stop" } | { "type": "Guard" } | { "type": "Skip" } | { "type": "Goto", step_name: string, max_iterations?: number | null, };

export type ConfirmDocsRequest = {
/**
 * Docs to confirm; empty confirms every doc to reconfirm.
 */
docs?: Array<string>, };

/**
 * The first code of an authenticator, to confirm the enrolment.
 */
export type ConfirmTrustProofRequest = { code: string,
/**
 * The human-admin secret, as for starting the enrolment.
 */
admin_secret?: string | null, };

/**
 * The fallback of one media row, for display: its own link, the links inherited
 * through the rows of the fallbacks, or why it is refused.
 */
export type ConnectionChainView = { owner: string, mode: FallbackMode, links: Array<ConnectionLinkView>, inherited: Array<ConnectionLinkView>, error?: string, };

/**
 * KT-1706 — the fallback of one mode of an owner (a connection id, or
 * `local:comfyui` for `image` and `video`).
 */
export type ConnectionFallback = { owner: string, row: FallbackMode, fallback: ConnectionFallbackTarget, };

/**
 * KT-1706 — where a connection-scoped fallback runs: a named HTTP connection (its
 * id) or, for image and video, ComfyUI (`local:comfyui`), and optionally the
 * model; without one, the model that target has in its own slot of the mode.
 */
export type ConnectionFallbackTarget = { connection: string, model?: string | null, };

export type ConnectionImportCandidate = { id: string, label: string, };

/**
 * What an earlier import chose for a connection, and what a step uses now.
 */
export type ConnectionImportChange = { id: string, label: string, now: string, };

/**
 * The importer's answer for one [`ConnectionImportNeed`]: a local connection,
 * or `None` to configure it later (the steps keep the file's id).
 */
export type ConnectionImportChoice = { kind: string, source_id: string, target_id: string | null, };

/**
 * KT-2203 — a plugin or model connection the imported steps name that this
 * Kronn does not have, with what the importer can bind it to instead.
 */
export type ConnectionImportNeed = {
/**
 * `plugin_connection` (a plugin config) or `model_connection`.
 */
kind: string,
/**
 * The id the file names, from the instance it was exported on.
 */
id: string,
/**
 * The plugin (server id, e.g. `mcp-github`) the connection is for, when
 * the file says it; never set for a model connection.
 */
plugin: string | null,
/**
 * This Kronn's name for that plugin, else the plugin id.
 */
plugin_name: string | null,
/**
 * Where the file uses it, one entry per workflow or Quick object.
 */
usages: Array<ConnectionImportUsage>,
/**
 * This Kronn's connections of the same plugin, the preferred one first.
 * For a model connection, the ones every use can run on: the agent each
 * step, shadow or Quick Prompt pairs it with, or a Decide step's
 * OpenRouter decision model.
 */
candidates: Array<ConnectionImportCandidate>,
/**
 * The candidate chosen when the user says nothing: the only one there is,
 * for a known plugin or a model connection.
 */
preselected: string | null,
/**
 * `preselected` is what an earlier import of the same object chose here.
 */
kept?: boolean,
/**
 * Someone chose another connection here since that import: nothing is preselected.
 */
changed?: ConnectionImportChange,
/**
 * A model connection this Kronn has under that id, but that cannot run
 * where the file uses it (another agent, or not a Decide step's decision
 * model): its name. `None` when the id is not here at all.
 */
local_label: string | null,
/**
 * Why that local connection does not fit: `agent` (it goes with another
 * agent than a use's) and/or `decision` (it is not an OpenRouter
 * connection with a Decide step's decision model). Empty otherwise.
 */
local_misfit: Array<string>,
/**
 * The agents a model connection must go with, where the file uses it.
 */
for_agents: Array<AgentType>,
/**
 * The decision models a model connection must serve (a Decide step's).
 */
for_decision_models: Array<string>, };

/**
 * KT-2203 — one connection an import left to configure, where it is used.
 * Read from the stored content, so it says what a run will meet.
 */
export type ConnectionImportNote = {
/**
 * `missing` (not on this Kronn), `other_agent` (goes with another
 * agent), `decision_model` (not an OpenRouter connection with the Decide
 * step's decision model), `prompt_default_endpoint` or `prompt_custom`
 * (a Quick Prompt stored without its connection).
 */
reason: string,
/**
 * `plugin_connection` or `model_connection`.
 */
kind: string,
/**
 * `workflow`, `quick_api` or `quick_prompt`.
 */
owner_kind: string,
/**
 * The owner's id on this Kronn, once imported.
 */
owner_id: string, owner: string,
/**
 * The step, when a step uses it.
 */
step: string | null,
/**
 * Where in the step or workflow: `shadow`, `merge`, `decision` or
 * `trigger` (the Watch trigger); `None` for the step itself.
 */
part: string | null,
/**
 * The shadow's id, for `part = shadow`.
 */
shadow_id: string | null,
/**
 * The id the stored object names (the file's, or the cleared one).
 */
connection_id: string,
/**
 * The connection's name here, when it is here.
 */
connection_label: string | null,
/**
 * The plugin's name, for a plugin connection the file says the plugin of.
 */
plugin_name: string | null,
/**
 * The agent that uses it (a pair's, a Quick Prompt's).
 */
agent: AgentType | null,
/**
 * The agent the connection goes with, for `other_agent`.
 */
expected_agent: AgentType | null,
/**
 * The Decide step's decision model, for `decision_model`.
 */
decision_model: string | null,
/**
 * The same note in English, for API and MCP clients.
 */
message: string, };

export type ConnectionImportUsage = {
/**
 * `workflow`, `quick_api` or `quick_prompt`.
 */
owner_kind: string,
/**
 * The owner's id in the file: two owners of the same name stay apart.
 */
owner_id: string, owner: string,
/**
 * The names of the steps that use it, in order; empty for a Quick object.
 */
steps: Array<string>,
/**
 * The workflow's Watch trigger polls through it.
 */
trigger: boolean,
/**
 * A Quick Prompt's own connection: the prompt's agent. Left to configure
 * later, the prompt is stored without a connection and runs on this
 * agent's default endpoint here (a Custom one cannot run without one).
 */
prompt_agent: AgentType | null, };

/**
 * One link as Settings shows it.
 */
export type ConnectionLinkView = { connection: string, model?: string, transport: FallbackTransport, };

export type Contact = { id: string, pseudo: string, avatar_email: string | null, kronn_url: string, invite_code: string, status: string, created_at: string, updated_at: string, };

/**
 * What happened to a contact, for `WsMessage::ContactChanged`.
 */
export type ContactChange = "paired" | "needs_repair" | "repaired" | "restored" | "deleted";

/**
 * KT-2369 — how a contact's address is reached, for the interface.
 */
export type ContactTransport = "protected" | "plain_allowed" | "plain_refused";

/**
 * KT-2369 — a contact as the contact list shows it.
 */
export type ContactView = { transport: ContactTransport, id: string, pseudo: string, avatar_email: string | null, kronn_url: string, invite_code: string, status: string, created_at: string, updated_at: string, };

export type ContextAudit = { files: Array<InstructionFile>, per_agent: Array<AgentContext>, proposal: Array<TierMove>, findings: Array<AuditFinding>,
/**
 * True when no known instruction file was found. Reported explicitly: an
 * empty audit must not read as a clean one.
 */
no_convention_found: boolean, };

export type ContextAuditResponse = { project_id: string, audit: ContextAudit,
/**
 * The report as text, already bounded.
 */
rendered: string,
/**
 * `None` on the first inspection, which establishes the baseline.
 */
drift: Drift | null, };

/**
 * One measured block of injected context.
 */
export type ContextBlock = { name: string, bytes: number,
/**
 * True when this block is injected regardless of what the caller selected.
 * Those are the ones that multiply by every run.
 */
always: boolean,
/**
 * What makes it worth its bytes, or what to do about them.
 */
note: string, };

/**
 * A file uploaded as context for a discussion.
 * Content is extracted to text at upload time and stored in DB.
 */
export type ContextFile = { id: string, discussion_id: string, filename: string, mime_type: string, original_size: number, extracted_size: number, disk_path: string | null,
/**
 * The message this file is attached to. `None` = pending (still staged in
 * the composer) or a legacy disc-wide file. Always serialized (even when
 * null) so the frontend can split pending-vs-attached without ambiguity.
 */
message_id: string | null,
/**
 * Present only when this file is the recorded output of a completed AI
 * media job. `None` means "no attested AI provenance", never "probably
 * human" based on a filename or MIME-type heuristic.
 */
ai_generation: ContextFileAiGeneration | null,
/**
 * The asset this picture was taken OUT of — a frame decoded from a clip
 * of the same discussion. It is not an AI generation and must never be
 * labelled as one: nothing was produced, a picture was extracted.
 */
extracted_from_asset_id?: string | null, created_at: string, };

/**
 * Provenance recorded by Kronn for an asset produced by an AI media job.
 *
 * Its presence is the attestation used by clients to label an asset as AI
 * generated. Ordinary uploads never receive inferred provenance.
 */
export type ContextFileAiGeneration = { model: string, prompt: string,
/**
 * Length read from the produced file's header, not the one requested:
 * a 5 s request came back as 5042 ms. Absent when it could not be read.
 */
duration_ms: number | null,
/**
 * Cost as declared by the provider for this generation. Absent when none
 * was declared: never a guessed or zero price.
 */
cost_usd: number | null,
/**
 * Billed on the user's own provider key rather than through the
 * connection's credit.
 */
is_byok: boolean,
/**
 * What it ran with, to make it again. Absent on an older generation.
 */
recipe?: MediaRecipe,
/**
 * The source that made it, to offer it again.
 */
connection_id?: string, };

/**
 * A `context_files` row as exported. The bytes are a separate, optional ZIP
 * entry (`has_blob`), and the source machine's `disk_path` is kept out of the
 * archive: an import writes the bytes under its own context-file store.
 */
export type ContextFileRecord = { id: string, discussion_id: string, filename: string, mime_type: string, original_size: number, extracted_text: string, extracted_size: number, message_id: string | null, extracted_from_asset_id: string | null,
/**
 * The column as stored (`YYYY-MM-DD HH:MM:SS`), kept verbatim.
 */
created_at: string,
/**
 * The file's bytes are in the archive as `context-files/<id>`.
 */
has_blob: boolean, };

/**
 * New turns within this scope go to the fallback until `until`.
 */
export type Cooldown = { agent: AgentType,
/**
 * An empty model means every model of this agent.
 */
model: string, until: string,
/**
 * A [`Trigger::code`].
 */
reason: string, };

/**
 * The precise suggestion a client can translate with the reference (KT-2722).
 */
export type CorrectionCode = "cited_content_changed" | "cited_line_removed" | "reference_missing" | "remove_section" | "proposed_work" | "check_or_anchor";

export type CorrectionKind = "recheck" | "replace_or_remove" | "remove_section" | "check_or_anchor";

export type Correspondence = {
/**
 * Repo-relative source path.
 */
source: string,
/**
 * Heading of the section; `None` for a preamble or a whole file.
 */
section: string | null,
/**
 * 1-based inclusive line range in the source (0..0 for non-prose files).
 */
start_line: number, end_line: number,
/**
 * Repo-relative v2 file the section belongs to.
 */
target: string | null, action: MappingAction, };

/**
 * Cost aggregated across one or more token-cost observations. Never
 * fabricates a price and never collapses distinct provenances into one
 * number: a persisted DB amount, a freshly-computed pricing estimate, and a
 * true absence of data are three different things and stay in three
 * different fields.
 *
 * See KT-637: substituting 0.0 for a missing cost, pricing an agent with
 * another provider's table, or asserting a persisted `cost_usd` is a real
 * measurement (it is not, for ANY agent — see `add`) are all fabrications
 * and must never happen again.
 */
export type CostAggregate = {
/**
 * Sum of `messages.cost_usd` (or `workflow_runs`/equivalent) values
 * already persisted for tokens in this group. Provenance is NOT
 * guaranteed to be a real measurement — see `add`. 0.0 with
 * `has_recorded == true` means "recorded as free", which is different
 * from `has_recorded == false` ("nothing recorded at all").
 */
recorded_usd: number,
/**
 * True once at least one token in this group had a persisted, non-null
 * cost folded into `recorded_usd`.
 */
has_recorded: boolean,
/**
 * Sum of pricing estimates computed here (never persisted), for tokens
 * that had no recorded cost at all. Always a genuine, freshly-computed
 * estimate — never a relabeled recorded amount. Only local inference
 * (Ollama, free whatever the split) qualifies: a bare token total cannot
 * be priced, because the cache-read / input / output split is what the
 * price depends on (KT-894).
 */
estimated_usd: number,
/**
 * True once at least one token's cost came from `estimated_usd`.
 */
has_estimate: boolean,
/**
 * Token count with neither a recorded cost nor a way to price it: every
 * cloud agent's rows that were persisted without a cost (their detailed
 * counters were not reported, or the served model has no confirmed rate),
 * plus a run with no agent attribution at all. Non-zero means
 * `recorded_usd + estimated_usd` is a partial total, not a complete one.
 */
unknown_cost_tokens: number, };

export type CreateAdHocCompareRequest = { discussion_ids: Array<string>, };

export type CreateAdHocCompareResponse = { run_id: string, };

export type CreateDirectiveRequest = { name: string, description: string, icon: string, category: DirectiveCategory, content: string, conflicts?: Array<string>, };

export type CreateDiscussionRequest = { project_id?: string | null, title: string, agent: AgentType,
/**
 * Named connection backing `agent` (KT-545) — persisted as the
 * discussion's sticky target so ordinary replies with no explicit
 * @mention keep dispatching through the same connection.
 */
connection_id?: string | null, language?: string, initial_prompt: string,
/**
 * Explicit recipients of the initial message, including per-agent tier
 * overrides selected from the new-discussion composer.
 */
initial_targets?: Array<MessageTarget>, skill_ids?: Array<string>, profile_ids?: Array<string>, directive_ids?: Array<string>, workspace_mode?: string | null, base_branch?: string | null,
/**
 * KT-1645 — the commit a review discussion looks at. Setting it gives the
 * discussion its own detached worktree at that commit (workspace mode
 * `Review`): the agent never runs in the project's main checkout, whatever
 * `workspace_mode` asked for. Needs a `project_id`.
 */
review_head?: string,
/**
 * KT-1645 — start of the reviewed range (`review_base..review_head`).
 * Checked to exist; only valid together with `review_head`.
 */
review_base?: string,
/**
 * Model capability tier (economy / default / reasoning).
 */
tier?: ModelTier,
/**
 * KT-1993 — an exact model id pinned at creation (the picker's "Custom"
 * choice). Wins over the tier, and over a model inherited from the Quick
 * Prompt that launched this discussion. Absent = resolve from the tier.
 */
model?: string,
/**
 * 0.8.5 — when this discussion is being spawned by a Quick Prompt
 * launch (single, batch, or compare-agents path that bypasses
 * `create_batch_run`), the originating QP id. The backend
 * resolves the current version_index and stamps both on the
 * `discussions` row so the metrics aggregator can group.
 * `None` = not a QP launch (briefing / manual / etc.).
 */
originating_qp_id?: string | null,
/**
 * Raw launch inputs for an originating Quick Prompt. The server resolves
 * project/context sources and renders the canonical stored template.
 */
launch_variables?: { [key in string]: string },
/**
 * F9 — create a "human-only" disc: the agent runner never spawns on
 * `send_message`. Used by the contact-click → 1:1 human↔human chat flow.
 */
no_agent?: boolean,
/**
 * KT-1111 — a configuration assistant's conversation: linked in the
 * creation transaction, its secrets masked before the first insert.
 */
assistant?: AssistantContext, };

export type CreateLivePageDataset = { name: string, kind: LivePageDatasetKind,
/**
 * Optional mock/seed value used by Page Studio previews. For a
 * time-series dataset this may be an array of point payloads.
 */
initial?: any, schema?: any, max_points?: number | null, max_age_days?: number | null, };

export type CreateLivePageRequest = { title: string, slug?: string | null, project_id?: string | null, html: string, created_by_agent?: string | null,
/**
 * Optional discussion that originated this Page. Agents set this to the
 * current room so the artifact remains discoverable from both places.
 */
discussion_id?: string | null,
/**
 * Optional source message, which must belong to discussion_id.
 */
source_message_id?: string, datasets?: Array<CreateLivePageDataset>,
/**
 * Lets it play video and sound.
 */
media?: boolean, };

export type CreateMcpConfigRequest = { server_id: string, label: string, env: Record<string, string>, args_override?: Array<string> | null, is_global: boolean, project_ids: Array<string>,
/**
 * Also active in discussions without a project. Omitted => `false`: a new
 * config is never wider than the scope its creator ticked.
 */
include_general?: boolean,
/**
 * Explicit creation-time host scope. Omitted by older clients => the
 * safe existing default (`None`, Kronn-only).
 */
host_sync?: HostSyncMode,
/**
 * Custom API plugin payload. Only honoured when `server_id == "api-custom"`.
 * The backend materializes a new `McpServer` (API-only, `source = Manual`)
 * from these fields, then proceeds with the normal config-creation path.
 * Auth type is always `None` for custom plugins; the agent reads the
 * description + docs_url + fields and figures out auth itself.
 */
custom_spec?: CustomApiPayload | null, };

export type CreatePlanningDodItem = { id: string | null, sentence: string, completed: boolean,
/**
 * KT-1254 — `None` keeps an existing item's mode (`Worker` for a new one).
 */
verification?: PlanningDodVerification, };

export type CreatePlanningTaskLink = { label: string, url: string, };

export type CreatePlanningTaskRequest = { title: string,
/**
 * Optional discussion to link atomically as an active plan item.
 */
discussion_id?: string | null,
/**
 * Opaque caller-scoped retry key. The same key and content returns the
 * existing task; reusing it for different content is a conflict.
 */
idempotency_key?: string | null, description?: string, status?: PlanningTaskStatus, priority?: PlanningTaskPriority, parent_id?: string | null, project_ids?: Array<string>, tags?: Array<string>, definition_of_done?: Array<CreatePlanningDodItem>, links?: Array<CreatePlanningTaskLink>, actor?: PlanningActor, };

export type CreateProfileRequest = { name: string, persona_name?: string, role: string, avatar: string, color: string, category: ProfileCategory, persona_prompt: string, default_engine?: string | null, };

export type CreateQuickApiRequest = { name: string, icon?: string | null, description?: string, project_id?: string | null, api_plugin_slug: string, api_config_id: string, api_endpoint_path: string, api_method?: string | null, api_query?: { [key in string]: string } | null, api_path_params?: { [key in string]: string } | null, api_headers?: { [key in string]: string } | null, api_body?: JsonValue | null, api_extract?: ExtractSpec | null, api_pagination?: PaginationSpec | null, api_timeout_ms?: number | null, api_max_retries?: number | null, variables?: Array<PromptVariable>, profile_ids?: Array<string>, directive_ids?: Array<string>, };

export type CreateQuickExecRequest = { name: string, icon?: string | null, description?: string, project_id?: string | null, command: string, args?: Array<string>, timeout_secs?: number | null, output_format?: CollectQuickExecOutputFormat, variables?: Array<PromptVariable>,
/**
 * See [`QuickExec::unmodelled_args_approved`]. In a human's save, the
 * approval box as the form showed it; a line a trust level approved shows
 * none, and its save keeps the level's mark whatever this says (KT-2212).
 */
unmodelled_args_approved?: boolean,
/**
 * KT-2212 — the version of the row a human's form read, on an update. A
 * row that changed since is refused (« a changé »), so a stale form never
 * approves nor rewrites a line the human did not see. Required to approve
 * a line an agent wrote or a level approved; ignored on a create.
 */
read?: QuickExecRead, };

export type CreateQuickPromptRequest = { name: string, icon?: string | null, prompt_template: string, variables?: Array<PromptVariable>, agent?: AgentType | null, connection_id?: string | null, project_id?: string | null, skill_ids?: Array<string>, profile_ids?: Array<string>, directive_ids?: Array<string>, tier?: ModelTier, agent_settings?: AgentSettings | null, description?: string, };

export type CreateSkillRequest = { name: string, description: string, icon: string, category: SkillCategory, content: string, license?: string | null, allowed_tools?: string | null,
/**
 * Absent keeps the skill's project on update, `null` makes it global.
 */
project_id?: string | null, };

export type CreateWorkflowRequest = { name: string, project_id?: string | null, trigger: WorkflowTrigger, steps: Array<WorkflowStep>, actions?: Array<WorkflowAction>, safety?: WorkflowSafety | null, workspace_config?: WorkspaceConfig | null, concurrency_limit?: number | null, concurrency_key?: string | null, guards?: WorkflowGuards | null, artifacts?: Record<string, ArtifactSpec>, on_failure?: Array<WorkflowStep>, exec_allowlist?: Array<string>, variables?: Array<PromptVariable>,
/**
 * 0.8.5 — optional initial state. Default `true` for back-compat
 * (every UI-driven create stays enabled by default). The MCP
 * `workflow_create_draft` tool sets this to `false` so an
 * agent-spawned workflow lands in the user's Workflows page in a
 * disabled state, ready for review + manual enable. Avoids the
 * "agent just created a cron workflow that fires unattended"
 * failure mode while still letting agents accelerate the
 * adoption of Kronn by drafting common patterns autonomously.
 */
enabled?: boolean | null, project_scope?: WorkflowProjectScope, retention?: WorkflowRetention, refs?: { [key in string]: ResourceRef }, };

/**
 * Where a plugin's outbound API credential actually comes from, computed
 * once server-side (`registry::credential_source`) from `ApiAuthKind`.
 * Independent of the registry's `cli` tag: Microsoft 365 uses `CliToken`
 * (no stored env keys at all) but has no `cli` tag, so the old
 * tag-based frontend guess mislabelled it as "credentials used by the
 * API" (KT-821) — this field lets the badge say "no token stored"
 * whenever the auth kind is actually `CliToken`, Fastly included.
 */
export type CredentialSource = "stored" | "cli_token" | "none";

export type CronPreview = {
/**
 * The zone the schedule is read in.
 */
timezone: string,
/**
 * True when that zone is Kronn's global one (no trigger override).
 */
inherited: boolean,
/**
 * The next firings, RFC 3339 with the zone's offset.
 */
next: Array<string>, };

export type CronPreviewRequest = { schedule: string,
/**
 * The trigger's own zone; absent means Kronn's global zone.
 */
timezone?: string, };

/**
 * The cost of a cross-agent audit, before launch (KT-1183, experimental).
 * Detection runs each cross-checked step once per agent; the cross-check and
 * the reply add at most one call per agent each: the range goes from N to 2N
 * times the step's single-agent cost.
 */
export type CrossAuditEstimate = { agents: number,
/**
 * The steps run cross-agent (finding steps only).
 */
cross_checked_steps: Array<string>, low_factor: number, high_factor: number,
/**
 * Findings challenged per step; the rest are listed as not cross-checked.
 */
max_cross_checked: number,
/**
 * The single-agent run the range scales (its cost: `GET /api/audit-runs/{id}/cost`).
 */
base_run_id?: string, base_tokens?: number, base_cost_usd_micros?: number, low_tokens?: number, high_tokens?: number, low_cost_usd_micros?: number, high_cost_usd_micros?: number,
/**
 * A past cross-agent run of the step with as many agents, as measured.
 */
measured_run_id?: string, measured_tokens?: number, measured_cost_usd_micros?: number,
/**
 * No comparable cross-agent run was measured: the range is an estimate.
 */
estimated: boolean, };

export type CustomApiField = { label: string, value: string, };

/**
 * Free-form spec for a user-defined API plugin (the "Custom API" flow).
 * Captured from the frontend form; the backend turns it into an
 * `ApiSpec` + `McpServer` pair on submit.
 */
export type CustomApiPayload = { name: string, base_url: string, description?: string, docs_url?: string | null,
/**
 * 0.8.6 — auth scheme. `ApiAuthKind: Default = None`, so the field
 * is back-compat for any payload that omits it (pre-0.8.6 Custom
 * plugins keep working unchanged). When set, the materialized
 * `ApiSpec.auth` carries it instead of hardcoding `None` — which
 * is what made Custom plugins muets côté auth pre-fix (caught
 * 2026-05-19 on Didomi audit).
 */
auth: ApiAuthKind,
/**
 * List of `{label, value}` pairs. The backend slugifies each label
 * into an `env_key` (UPPER_SNAKE_CASE) and stores the value in the
 * encrypted env blob alongside the rest.
 */
fields?: Array<CustomApiField>,
/**
 * 0.8.6 — endpoints the user (often via the `CustomApiAiHelper`
 * fetching the docs) wants declared on this plugin. Without these,
 * the executor's allowlist refuses any agent-driven ApiCall — so
 * declaring them at create time is what flips `mcp_list`'s hint
 * from `NEEDS_RESEARCH` to `READY`. Blank-path entries are
 * silently dropped at materialize time. Each entry: `{path,
 * method, description}` (matches the existing `ApiEndpoint`
 * shape).
 */
endpoints?: Array<ApiEndpoint>,
/**
 * Headers sent on every call (see `ApiSpec::default_headers`).
 */
default_headers?: Array<ApiDefaultHeader>,
/**
 * Endpoint the "Test" button calls (see `ApiSpec::test_endpoint`).
 */
test_endpoint?: string, };

export type DailyUsage = { date: string, tokens: number, cost: CostAggregate, anthropic: number, openai: number, google: number, mistral: number, amazon: number, github: number, };

export type DataFiller = { workflow: string, step: string, };

/**
 * What becomes of the values an Artifact already has when a file brings others (KT-1820).
 */
export type DataImportAction = "keep" | "merge" | "replace";

export type DataImportChoice = {
/**
 * The page as the file names it.
 */
page_id: string, dataset: string, action: DataImportAction,
/**
 * The field that names each record of a merged list.
 */
key?: string,
/**
 * The values here the person was shown (`ImportedData.seen`). Needed to merge or replace:
 * those published since are never lost unseen.
 */
seen?: string, };

export type DataMerge = {
/**
 * For a list, the field that names each record.
 */
key?: string, added: number, replaced: number,
/**
 * Points past what the dataset keeps, gone once both are together.
 */
dropped: number, };

/**
 * KT-2142 — the database section of the disk report.
 */
export type DatabaseDiskReport = { path: string, file_bytes: number, wal_bytes: number,
/**
 * Pages the file holds but no longer uses.
 */
free_bytes: number, live_bytes: number,
/**
 * Freed pages go back in steps; until then "Compact now" runs one VACUUM.
 */
incremental_vacuum: boolean,
/**
 * Seconds "Compact now" should take once retention has run.
 */
compact_estimate_secs: number,
/**
 * Largest first.
 */
largest_workflows: Array<WorkflowStorage>,
/**
 * Uncompacted runs by what keeps their outputs, heaviest first.
 */
holds: Array<RetentionHold>, retention: RunRetentionView, progress: RetentionProgress, };

export type DatasetRefreshRefusal = "not_found" | "no_producer" | "multiple_producers" | "missing_variables" | "busy" | "failed";

/**
 * Result of a `POST /api/db/backup` call. The frontend surfaces the
 * `backup_path` so the user can copy it (or the absolute `.bak` ref
 * if they want to script around it).
 */
export type DbBackupResponse = {
/**
 * Absolute path of the backup file written.
 */
backup_path: string,
/**
 * Size of the backup in bytes (sanity check + UI display).
 */
size_bytes: number,
/**
 * Timestamp the backup was taken (ISO-8601 UTC).
 */
taken_at: string, };

/**
 * What `POST /api/db/compact` changed, measured on disk around the VACUUM.
 */
export type DbCompaction = { file_bytes_before: number, wal_bytes_before: number, file_bytes_after: number, wal_bytes_after: number, duration_ms: number, };

export type DbExport = { version: number, exported_at: string, projects: Array<Project>, discussions: Array<Discussion>, workflows: Array<Workflow>, mcp_servers: Array<McpServer>, mcp_configs: Array<McpConfig>, custom_skills: Array<Skill>, custom_directives: Array<Directive>, custom_profiles: Array<AgentProfile>, contacts: Array<Contact>, quick_prompts: Array<QuickPrompt>,
/**
 * 0.8.9 — Quick APIs (reusable saved API calls). `#[serde(default)]` keeps
 * v3 exports (which had no `quick_apis` field) importable.
 */
quick_apis: Array<QuickApi>,
/**
 * v6 — reusable shell-free CLI collectors. Older exports leave the local
 * Quick Exec library untouched because this field deserializes empty.
 */
quick_execs: Array<QuickExec>,
/**
 * 0.8.9 — Continual-learning candidates (the agent-proposed durable
 * facts/preferences). Same back-compat default as `quick_apis`.
 */
learnings: Array<Learning>,
/**
 * v5 (passe D) — QP version history; without it, imports silently lost
 * the version metrics lineage. `default` keeps v4 exports importable.
 */
quick_prompt_versions: Array<QuickPromptVersion>,
/**
 * v5 (passe D) — anti-repetition rejection counters for learnings.
 */
learning_rejections: Array<LearningRejection>,
/**
 * v7 (KT-1111) — what makes a discussion an assistant conversation.
 * Older archives have none: their discussions import as ordinary ones.
 */
assistant_conversations: Array<AssistantConversationLink>,
/**
 * v7 (KT-1026) — plugin access policies. `None` (an older export) keeps
 * the local policies; `Some` replaces them, an empty list included.
 */
api_access_policies?: Array<ApiAccessPolicyEntry>,
/**
 * KT-1017 — a MAC, under this instance's key, over the workflows and
 * Quick Execs: a restore keeps their approvals only when it verifies.
 */
trust_seal?: string,
/**
 * v8 (KT-1602) — uploaded context files: the rows only. The bytes travel
 * as `context-files/<id>` entries of the ZIP, not inside this JSON. An
 * older archive has none: the local context files are left as they are.
 */
context_files: Array<ContextFileRecord>,
/**
 * KT-2729 — ComfyUI workflows a person saved. Added to those already here, never
 * replaced, and approved again before they run.
 */
media_workflows?: Array<ExportedGraph>,
/**
 * v9 (KT-2202) — the revisions of the workflows. An older archive has none: the
 * history here stays.
 */
workflow_history?: WorkflowHistory, };

export type DbInfo = { size_bytes: number, project_count: number, discussion_count: number, message_count: number, mcp_count: number, workflow_count: number, workflow_run_count: number, custom_skill_count: number, custom_profile_count: number, custom_directive_count: number,
/**
 * The `config.toml` this instance reads: the platform's data directory,
 * or `KRONN_DATA_DIR`'s (KT-2335).
 */
config_path: string, };

/**
 * Where the database's weight actually sits, one entry per table.
 *
 * Counts answer "how much is in here"; they do not answer "what should I
 * purge". A table of 34 678 messages weighing 41 MB and a table of 2 554
 * workflow runs weighing 2 620 MB are indistinguishable by row count, and the
 * second is the one worth acting on.
 */
export type DbTableUsage = { name: string,
/**
 * The table's own b-tree plus every index on it — what dropping the rows
 * would actually give back.
 */
bytes: number,
/**
 * Of `bytes`, the part held by indexes rather than the rows themselves.
 */
index_bytes: number, rows: number, };

/**
 * The weight breakdown the Settings page charts.
 */
export type DbUsage = {
/**
 * The `.db` file on disk.
 */
file_bytes: number,
/**
 * The write-ahead log beside it. Counted apart because it is not durable
 * weight — a checkpoint reclaims it — and reporting it inside the total
 * would make a freshly checkpointed database look like it shrank.
 */
wal_bytes: number,
/**
 * Pages the file still holds but no longer uses. This is what a VACUUM
 * returns to the filesystem, and it is why a purge can leave the file the
 * same size.
 */
free_bytes: number,
/**
 * Every table, biggest first. The list is short enough to send whole;
 * folding the tail is the chart's decision, not the measurement's.
 */
tables: Array<DbTableUsage>, };

/**
 * KT-1367 — what a `Decide` step asks its decision model.
 */
export type DecideConfig = {
/**
 * What the model reads, templated like a prompt (`{{steps.x.output}}`).
 */
state: string,
/**
 * Asked in one call, 1 to 64.
 */
questions: Array<DecideQuestion>,
/**
 * Below this confidence an answer is not trusted: the step emits
 * `<id>_unsure` and `low_confidence` instead. `None` = the default of
 * each question kind, measured in docs/research.
 */
min_confidence?: number,
/**
 * KT-1697 — this step's own decision model. `None` = the configured
 * Decision model (`model_tiers.ollama.decision`). Without `connection_id`
 * it is a local Ollama model.
 */
model?: string,
/**
 * KT-1697 — the external API connection `model` comes from. Only an
 * OpenRouter connection has a documented decision contract
 * (`POST /api/v1/systemone`); a step on a connection that is gone or can no
 * longer serve `model` is flagged by readiness and refused at run time,
 * never swapped.
 */
connection_id?: string, };

export type DecideKind = "noul" | "choice" | "score";

/**
 * `POST /api/pages/{id}/gate-decisions`: what a page asked with `kronn.gates.decide`.
 */
export type DecidePageGateRequest = { run_id: string,
/**
 * The Gate the page showed as waiting.
 */
gate_step: string,
/**
 * The revision of the page that asks.
 */
page_revision_id: string,
/**
 * The `wait_id` of the run as the page saw it. Without it a person confirms.
 */
wait_id?: string, decision: string, comment?: string,
/**
 * The `seen` of the card a person has just confirmed.
 */
confirmed?: string,
/**
 * With `confirmed`: this answer to this Gate needs no card from now on.
 */
remember?: boolean, };

/**
 * One typed question. Its answer becomes the signal `<id>_<answer>`.
 */
export type DecideQuestion = {
/**
 * Lowercase letters, digits and `_`; unique in the step.
 */
id: string, kind: DecideKind, instructions: string,
/**
 * `choice`: 2 to 26 options, id → what it means. `noul`: optional
 * meanings of `true` and `false`.
 */
options?: { [key in string]: string },
/**
 * `score`: 2 to 10 levels, lowest first.
 */
levels?: Array<string>, };

/**
 * 0.7.0 Phase 4 — payload for `POST /api/workflows/:id/runs/:run_id/decide`.
 *
 * `decision` is one of `"approve" | "request_changes" | "reject"`.
 * `comment` is optional in general but the frontend enforces a non-empty
 * value for `request_changes` (the agent needs feedback to act on).
 */
export type DecideRunRequest = { decision: string, comment?: string | null,
/**
 * Optional gate identity (step name). When set, the decision only
 * applies if the run is currently waiting on THAT gate — protects a
 * stale caller (e.g. the auto-approve timer armed on gate A) from
 * deciding a later gate B it never saw. 2026-06-10 audit P1.
 */
gate_step?: string | null,
/**
 * For `request_changes` on a gate that offers several targets
 * (`gate_request_changes_targets`): the step to send the run back to.
 * Absent = the gate's first target; a step the gate does not offer is
 * refused.
 */
target?: string | null, };

/**
 * Response for [`decide_run`].
 */
export type DecideRunResponse = { run_id: string, new_status: RunStatus, };

export type DecideScopeRequest = {
/**
 * Approve only: the access granted, at most the one asked for.
 */
access?: ScopeAccess | null, };

export type DeclineDiscussionQuestionRequest = {
/**
 * The revision of the card the human saw; absent, the first one.
 */
revision?: number, idempotency_key: string,
/**
 * Why it is refused. Optional: a human owes no justification, but the
 * agent reads it, so an empty refusal still has to be actionable.
 */
reason?: string | null, };

export type DefaultTodoState = "installed" | "removed" | "kept_existing" | "not_installed";

export type DefaultTodoStatus = { state: DefaultTodoState,
/**
 * Kronn's board page, while it exists.
 */
page_id: string | null,
/**
 * Kronn's board workflows that still exist.
 */
workflow_ids: Array<string>,
/**
 * A todo page of the user's own, if one is recognised.
 */
own_page_id: string | null,
/**
 * KT-2344 — Kronn ships a newer board and the person edited theirs: it
 * is left as it is until they apply the new one.
 */
update_available: boolean,
/**
 * The shipped board the update offers, as a short digest: a person who
 * keeps their own is asked again only once it changes.
 */
update_version?: string, };

/**
 * KT-909 — what a `DelegateSubtasks` step delegates and how.
 */
export type DelegateSubtasksConfig = {
/**
 * Parent task reference or id; templated (`{{steps.guard.data.taskId}}`).
 */
parent_task: string,
/**
 * `worker:<key>` subtask tag → worker. The first tag found here wins.
 */
worker_map?: { [key in string]: DelegateWorker },
/**
 * Worker for a subtask whose tags match no `worker_map` entry.
 */
default_worker?: DelegateWorker,
/**
 * Executions in flight at once. Default 1, maximum 8.
 */
concurrency?: number,
/**
 * Review rounds per subtask before it escalates. Maximum 10; unset uses
 * Settings > Workers (default 5, or unlimited).
 */
max_review_rounds?: number,
/**
 * Commands run on each approved candidate before it is integrated.
 */
validations?: Array<ValidationSpec>,
/**
 * Integration branch; templated. Default: the branch checked out in the
 * run's working directory.
 */
target_branch?: string,
/**
 * Bound on the whole step. Default 6 h. Executions survive it.
 */
timeout_secs?: number, };

/**
 * A native worker identity for delegated subtasks (CLI sessions excluded).
 */
export type DelegateWorker = { agent: AgentType, tier?: ModelTier, model?: string, };

export type DeleteLivePageDatasetResult = { page_id: string, name: string, data_revision: number,
/**
 * The references a forced deletion went past; empty otherwise.
 */
overridden: LivePageDatasetUsage, };

export type DeleteManualModelRequest = { runtime_target_id: string, model_id: string, };

/**
 * Worker → backend/principal delivery (ADR §5, KT-319 DoD-1). Every field DoD-1
 * enumerates is REQUIRED: `docs` / `migrations` / `risks` / `limitations` are
 * present even when empty, so "no migrations" is an explicit `[]`, never a
 * silent omission.
 */
export type DeliveryManifestV1 = {
/**
 * Immutable snapshot computed at delivery, absent on older deliveries.
 */
merge_check?: DeliveryMergeCheck,
/**
 * KT-1775 — what the delivery removed since its target and did not add
 * back, read by the server; absent when it could not be, or on older ones.
 */
removed_symbols?: Array<RemovedSymbol>, version: string, task_ref: string, head_sha: string, files_touched: Array<ManifestFile>, tests: Array<ManifestTest>, dod_status: Array<ManifestDodStatus>, docs: Array<string>, migrations: Array<string>, risks: Array<string>, limitations: Array<string>, summary: string,
/**
 * KT-1246 — absent on deliveries made before the field existed and on
 * joined-CLI deliveries; a spawned worker must always state it.
 */
tests_executed?: TestsExecuted | null, };

export type DeliveryMergeCheck = { target_branch: string, target_sha: string | null, tree_sha: string | null, state: DeliveryMergeState, conflicts: Array<string>, };

/**
 * KT-1702. Only the server records the outcome of a simulated integration.
 */
export type DeliveryMergeState = "clean" | "citations" | "conflicts" | "unavailable";

/**
 * KT-2409 — why a contact refused a chat message, for `WsMessage::DeliveryRefused`.
 */
export type DeliveryRefusal = "not_member" | "not_stored" | "unknown";

export type DependencyCheckStatus = "UpToDate" | "UpdatesAvailable" | "Unsupported" | "Unavailable" | "Error" | "TimedOut" | "NotInstalled";

export type DependencyManagerUpdate = { manager: string, manifest: string, status: DependencyCheckStatus, outdated: number, major: number, packages?: Array<DependencyUpdatePackage>,
/**
 * Why the manifest could not be checked (missing binary, network, parse
 * error, timeout…). Set for every status that is not a verdict (KT-1325).
 */
reason?: string | null,
/**
 * KT-2335 — `reason` as a code the interface words, when Kronn wrote it
 * itself; `reason` stays the English sentence agents and audits read.
 */
reason_code?: DependencyReasonCode | null, };

/**
 * Why a package manager's check did not run, by kind, with the program it named.
 */
export type DependencyReasonCode = { "kind": "program_not_found", program: string, } | { "kind": "program_timed_out", program: string, seconds: number, } | { "kind": "program_not_run", program: string, };

export type DependencyUpdatePackage = { name: string, current: string, latest: string, major: boolean,
/**
 * The package is declared but not installed (no `node_modules`): `current`
 * is empty because no installed version exists to report, and the row
 * only proves the declared range cannot reach `latest`.
 */
declared_only?: boolean,
/**
 * The lockfile `current` was read from when there is no installed tree
 * (KT-1325), e.g. `package-lock.json`. `None`: `current` is what the
 * package manager reports as installed (or the lock it was run against).
 */
lockfile?: string | null, };

export type DependencyUpdateSummary = { managers: Array<DependencyManagerUpdate>, total_outdated: number, total_major: number, checked_at: string, cached: boolean,
/**
 * `None` means manual checks only; otherwise the persisted result is
 * refreshed opportunistically when the project overview is opened after
 * this many days. No package update command is ever executed.
 */
monitoring_interval_days: number | null, next_check_at: string | null, };

/**
 * A detected network IP with its type.
 */
export type DetectedIp = { ip: string,
/**
 * "tailscale", "vpn", or "lan"
 */
kind: string, label: string, };

export type DetectedRepo = { path: string, name: string, remote_url: string | null, branch: string, ai_configs: Array<AiConfigType>, has_project: boolean, hidden: boolean, };

export type Diagnostic = { path: string | null, line: number | null, message: string, };

export type Directive = { id: string, name: string, description: string, icon: string, category: DirectiveCategory, content: string, is_builtin: boolean, conflicts?: Array<string>,
/**
 * Estimated token cost when injected into an agent prompt (~4 chars = 1 token).
 */
token_estimate: number,
/**
 * Optional URL to the source project — set on directives that adapt
 * third-party prompts (e.g. Caveman → github.com/JuliusBrussee/caveman).
 * Surfaces as a small "↗ Source" link in the settings card. MIT-licensed
 * adaptations should include this for attribution.
 */
source_url?: string | null, };

export type DirectiveCategory = "Output" | "Language";

/**
 * A disabled workflow that a step runs as a sub-workflow (KT-2339).
 */
export type DisabledSubWorkflow = { id: string, name: string,
/**
 * The step of the paused workflow that reaches it.
 */
step: string, };

/**
 * One message in a `disc_append` payload. `source_msg_id` is REQUIRED
 * because it's how the dedup pass works — without it we'd duplicate
 * every message on every reconnect.
 */
export type DiscAppendMessage = { source_msg_id: string, role: MessageRole, channel?: MessageChannel, content: string, agent_type?: AgentType | null,
/**
 * Authoritative responder identities for this live peer turn. This is the
 * same typed model as human messages, so `@codex` (native) and one exact
 * joined Codex CLI session are never conflated.
 */
targets?: Array<MessageTarget>,
/**
 * Explicit one-shot responder requested by a structured `@agent`
 * mention. Compatibility projection for older bridges; new callers use
 * `targets`.
 */
target_agent?: AgentType | null,
/**
 * Durable id of an existing message in this same discussion. Message ids
 * are opaque (federated peers may use non-UUID ids).
 */
reply_to_message_id?: string | null,
/**
 * KT-2571 — `false`: the addressees read it and owe no answer. Absent
 * keeps the turn owed, as before. Its routing does not change.
 */
expects_reply?: boolean | null,
/**
 * Additional peer turns this reply acknowledges for its author alone.
 */
ack?: Array<string>, };

export type DiscAppendRequest = { disc_id: string, messages: Array<DiscAppendMessage>,
/**
 * Calling bridge session. New bridges always send this so heartbeat and
 * activity cleanup cannot affect a sibling of the same agent type.
 */
session_id?: string | null,
/**
 * Highest message position the calling bridge has actually consumed.
 * Used only to report whether peer traffic arrived while it was working;
 * it never advances the durable read cursor.
 */
since_sort_order?: number | null,
/**
 * KT-619 — the resume credential the bridge already holds, injected by the
 * transport rather than offered as a tool parameter.
 *
 * Keeping it out of the MCP schema **reduces the surface a model reaches
 * for**; it proves nothing on its own, because any direct HTTP caller can
 * still set this field. What makes it an identity is the server-side hash
 * comparison, not its absence from a catalogue.
 *
 * `session_id` above stays what it always was: a declared hint for
 * provenance and heartbeats, never an authority.
 */
session_credential?: SessionCredential | null,
/**
 * KT-619 — the publication grant the caller holds, read by the bridge from
 * its own private file and injected here. Attached to no session, so no
 * amount of inviting, joining or transferring produces one.
 */
publication_grant?: SessionCredential | null,
/**
 * KT-619 — the single-use proof issued for THIS card, in this room, over
 * this body. An id rather than a secret, so it is the one publication
 * field that is not sensitive; it is still useless without the grant.
 */
publication_proof?: string | null, };

export type DiscAppendResponse = { appended: number,
/**
 * Number of distinct additional turns acknowledged by this reply.
 */
acknowledged?: number, skipped_as_duplicates: number,
/**
 * When true, the disc has been edited inside Kronn since the
 * last import — the caller should warn the user before pushing
 * MORE messages (they might be applying stale state on top).
 */
diverged: boolean,
/**
 * Present only for a live single Agent append whose lint had a signal.
 */
lint?: AppendLintSummary,
/**
 * KT-619 — what a `kronn-important` fence produced, present only when the
 * append carried one. A refusal is reported rather than dropped: a worker
 * that cannot publish must learn it did not, instead of assuming it did.
 */
important?: ImportantIngest,
/**
 * KT-1401 — `kronn-question` fences of the appended message that no card
 * could be recorded from, each with its reason: the author reposts them.
 */
invalid_cards?: Array<InvalidCard>,
/**
 * `sort_order` of the LAST appended message (stab-1). This is a write
 * receipt, not a read cursor: another message may have landed between
 * the caller's last read and this append. `None` when nothing was appended.
 */
last_sort_order?: number,
/**
 * Durable id of the last message addressed by this append, including an
 * idempotent duplicate retry. Follow-up operations such as MCP attachment
 * uploads must target the message id, never guess from its sort order.
 */
last_message_id?: string,
/**
 * Number of main-channel messages written by somebody other than this
 * exact CLI session since its consumed read cursor. Content stays on the
 * explicit wait/read path.
 */
peer_messages_since_cursor: number,
/**
 * Role of the newest peer message in that window, when one exists.
 */
latest_peer_role?: string,
/**
 * The message named nobody and no other session is here to read it.
 */
started_nobody?: StartedNobody, };

/**
 * Body of `POST /api/disc/create`. The triple `(source_agent,
 * source_session_id, project_id)` is enough to disambiguate: if a
 * disc already exists for the (agent, session) pair, we return its
 * id instead of creating a duplicate.
 */
export type DiscCreateRequest = { title: string,
/**
 * An agent type, or a `target` of `model_list`.
 */
agent: string, language?: string | null, project_id?: string | null,
/**
 * When set, the new disc is immediately bound to this
 * (source_agent, source_session_id) pair.
 */
source_agent?: string | null, source_session_id?: string | null,
/**
 * Disable Kronn's native discussion runner. Multi-agent rooms created
 * through `disc_create_room` set this so only explicitly joined peers
 * answer live MCP appends.
 */
no_agent?: boolean,
/**
 * Exact model of the agent, checked against its catalogue. Absent keeps
 * the tier's.
 */
model?: string | null, };

export type DiscCreateResponse = { disc_id: string,
/**
 * `true` when a fresh row was inserted; `false` when an existing
 * disc was returned because (source_agent, source_session_id)
 * already mapped.
 */
created: boolean, };

export type DiscFindBySessionQuery = { source_agent: string, source_session_id: string, };

export type DiscFindBySessionResponse = { disc_id: string | null,
/**
 * KT-247 — the agent's own room alias (`@claude-cli`, `@claude-cli-2`…),
 * re-surfaced on the idempotent resume lookup so a CLI recovers its
 * identity after an MCP reload without a fresh join. `None` when no bound
 * session resolves or the provider is unknown.
 */
self_alias: string | null, cli_ordinal: number | null, };

export type DiscLinkRequest = { disc_id: string, source_agent: string, source_session_id: string,
/**
 * Reassign a session that is already owned by another discussion.
 * Defaults to false so the UI/MCP cannot steal a live thread silently.
 */
force_reassign?: boolean, };

export type DiscLoadOtherMessage = { idx: number, role: MessageRole, channel: MessageChannel, content: string, agent_type: AgentType | null, timestamp: string,
/**
 * Files attached to this message (0.8.8). Mirrors `disc_get_message` so a
 * cross-disc reader can discover an image's `disk_path` and open it with
 * its file tools — without this, an agent browsing ANOTHER disc only sees
 * the text and is blind to the attached images. Empty for most messages.
 */
attachments?: Array<MessageAttachment>, };

export type DiscLoadOtherQuery = { disc_id: string, from?: number | null, to?: number | null, include_notes?: boolean, };

export type DiscLoadOtherResponse = { disc_id: string, title: string, total_messages: number, from_idx: number, to_idx: number, messages: Array<DiscLoadOtherMessage>, };

/**
 * LIKE-based full-text search across disc titles + message content.
 * Cheap-and-cheerful (no FTS5 wiring): finds the N most recent discs
 * where title OR any message content matches `%q%` (case-insensitive
 * — SQLite's LIKE is CI on ASCII by default; for non-ASCII queries
 * the user just adds wildcards).
 *
 * Every hit carries the discussion update time. The passage and its
 * timestamp come from the same visible message. A match on the title
 * alone has no message timestamp.
 */
export type DiscSearchHit = { disc_id: string, title: string, snippet: string, updated_at: string, message_at?: string, source_agent: string | null, source_session_id: string | null, };

export type DiscSearchQuery = { q: string, limit?: number | null, include_notes?: boolean,
/**
 * Where the term may match. Absent means `all`, so an existing caller
 * keeps the behaviour it had.
 */
scope?: DiscSearchScope, };

/**
 * Where a search term is allowed to match.
 *
 * Past a few dozen discussions, a term that appears in one title and in
 * twenty transcripts drowns the room actually named after it. Ranking alone
 * does not fix that — the reader wants to EXCLUDE, not to re-sort — so the
 * scope is a filter, and the ranking below is what handles the mixed case.
 */
export type DiscSearchScope = "all" | "title" | "content" | "notes";

export type DiscSessionStatusQuery = { source_agent: string, source_session_id: string, };

export type DiscSessionStatusResponse = { binding_version: number, bound_disc_id: string | null,
/**
 * Discussion currently carrying a non-left live peer with this identity.
 */
connected_disc_id: string | null,
/**
 * Native session state when connected (`active` / `paused`), otherwise null.
 */
connection_status: string | null, };

/**
 * Snapshot of every disc currently bound to a source. Used by the
 * frontend sidebar to decorate items with a "from X" badge without
 * having to query per-disc. Returns `(disc_id, source_agent,
 * source_session_id, imported_at, diverged_at)` tuples for every
 * disc where `source_agent IS NOT NULL`.
 */
export type DiscSourceBinding = { binding_version: number, disc_id: string, source_agent: string, source_session_id: string, imported_at: string | null, diverged_at: string | null, };

export type DiscSourceDetail = { current: DiscSourceBinding | null, history: Array<DiscSourceHistoryEntry>, };

/**
 * One row of source-binding history. `unlinked_at IS NULL` ⇒
 * currently bound. The frontend renders these in a tooltip so the
 * user can see the full "this disc was first owned by ClaudeCode
 * session X, then Cursor session Y" chain.
 */
export type DiscSourceHistoryEntry = { binding_version: number, source_agent: string, source_session_id: string, linked_at: string, unlinked_at: string | null, };

export type DiscTransferSessionRequest = { from_disc_id: string, to_disc_id: string, source_agent: string, source_session_id: string,
/**
 * A transfer changes which room survives an MCP reload. Callers must make
 * that destructive ownership change explicit.
 */
confirm_transfer: boolean, };

export type DiscTransferSessionResponse = { previous_disc_id: string, disc_id: string, session_bound: boolean, transferred: boolean, binding_version: number, };

export type DiscUnlinkRequest = { disc_id: string,
/**
 * KT-85 — release only THIS session's binding. Omitting both fields
 * releases every binding of the discussion, which a shared room must never
 * do implicitly: it is reserved for an explicit human "detach this thread".
 */
source_agent?: string | null, source_session_id?: string | null, };

export type DiscWorkspaceBlocker = { kind: string, message: string, };

export type DiscWorkspaceHistoryLeaseRequest = { source_agent: string, source_session_id: string,
/**
 * `acquire` (or idempotent renewal) / `release`.
 */
action: string, backup_ref?: string | null, };

export type DiscWorkspaceHistoryLeaseResponse = { acquired: boolean, advisory: boolean, lease: WorkspaceHistoryLease | null, blocker: DiscWorkspaceBlocker | null, };

export type DiscWorkspaceQuery = { source_agent: string, source_session_id: string,
/**
 * A folder to place: is it in the discussion's project?
 */
folder?: string | null, };

export type DiscWorkspaceSetRequest = { source_agent: string, source_session_id: string, workspace_path: string, task_ref?: string | null, };

export type DiscWorkspaceSetResponse = { workspace: DiscussionWorkspace, blockers: Array<DiscWorkspaceBlocker>, };

export type DiscWorkspaceState = { disc_id: string, session_pk: number, current: DiscussionWorkspace | null,
/**
 * Whether the `folder` asked about is in this discussion's project. Absent when it
 * was not asked, or when the folder is in no repository Kronn can read.
 */
folder_in_project?: boolean, workspaces: Array<DiscussionWorkspace>, };

export type DiscoverKeysResponse = { discovered: Array<DiscoveredKey>, imported_count: number, };

export type DiscoverReposRequest = { source_ids?: Array<string>, };

export type DiscoverReposResponse = { repos: Array<RemoteRepo>, sources: Array<string>, available_sources: Array<RepoSource>, errors: Array<DiscoverSourceError>, };

/**
 * 0.8.7 — per-source failure surfaced to the user (GitLab silently
 * returning 0 repos because the token expired was the trigger ; the
 * front-end now renders a chip with the error so the user knows WHY
 * a source produced no results, instead of guessing the integration
 * is broken).
 */
export type DiscoverSourceError = { source_id: string, source_label: string, provider: string, message: string, };

export type DiscoveredHostMcp = { source_file: string, scope: HostScope, name: string, transport: McpTransport,
/**
 * Env variable **names** declared by the entry. Values are never
 * surfaced through this struct (even though the file already exposes
 * them locally) so the API response is safe to log.
 */
env_keys: Array<string>, managed_by_kronn: KronnOwnership, };

export type DiscoveredKey = { provider: string, source: string, suggested_name: string, already_exists: boolean, };

export type Discussion = { id: string, project_id: string | null, title: string, agent: AgentType,
/**
 * Named HTTP connection backing `agent` when it is `Custom` (or an
 * explicit LiteLLM/NVIDIA connection). This is the durable "sticky"
 * target an ordinary reply with no explicit @mention resolves to —
 * without it, `canonical_targets`'s implicit discussion-agent routing
 * has no connection to dispatch through (KT-545 DoD #4).
 */
connection_id?: string | null, language: string, participants: Array<AgentType>, messages: Array<DiscussionMessage>, message_count: number,
/**
 * Subset of `message_count` excluding `MessageRole::System` rows. The
 * streaming layer persists every tool call + every cached-summary
 * breadcrumb as its own System message, so `message_count` is inflated
 * from the user's point of view ("2 réponses + 50 outils" comptait 52).
 * The unread badge tracks this count instead, so System breadcrumbs
 * don't show up as "messages à lire".
 */
non_system_message_count: number, skill_ids?: Array<string>, profile_ids?: Array<string>, directive_ids?: Array<string>, archived: boolean,
/**
 * User-pinned / favorite discussion — appears in a dedicated "Favorites"
 * section at the top of the sidebar regardless of project grouping.
 */
pinned: boolean, workspace_mode: string, workspace_path?: string | null, worktree_branch?: string | null,
/**
 * Model capability tier for this discussion.
 */
tier: ModelTier,
/**
 * 0.8.10 — explicit model override for this discussion (e.g. inherited
 * from the Quick Prompt that launched it). Wins over `tier` at run time
 * (threaded to the agent as `model_override`). `None` = resolve from tier.
 */
model?: string | null,
/**
 * Pin the first message (protocol prompt) — always include it in agent prompts, never summarize it.
 * Used for validation, bootstrap, and briefing discussions.
 */
pin_first_message: boolean,
/**
 * Cached summary of older messages (eco-design: avoids re-sending full history).
 */
summary_cache?: string | null,
/**
 * Index of the last message included in summary_cache (0-based).
 */
summary_up_to_msg_idx?: number | null,
/**
 * How summaries are produced for this discussion. See `SummaryStrategy`
 * for the semantics. Default `Auto` keeps the historical behaviour
 * (per-agent thresholds with auto-fire after every reply).
 */
summary_strategy: SummaryStrategy,
/**
 * Cumulative count of `kronn-internal` tool calls made by the agent
 * on this discussion. Bumped each time `disc_meta`, `disc_get_message`
 * or `disc_summarize` is hit. Surfaced in the ChatHeader as a small
 * "🔧 N" pill so the user can see when the agent is actively
 * querying its history.
 */
introspection_call_count: number,
/**
 * Shared discussion UUID (None = local-only, Some = replicated with peers).
 */
shared_id?: string | null,
/**
 * Contact IDs this discussion is shared with.
 */
shared_with?: Array<string>,
/**
 * ID of the batch WorkflowRun that spawned this discussion, if any.
 * Used for sidebar grouping under the project ("Cadrage to-Frame — 10 avr").
 * Null for manual discussions created outside of a batch workflow.
 */
workflow_run_id?: string | null,
/**
 * The disc is owed an agent run that hasn't produced a durable trace yet
 * (queued batch child, or a reply in flight). DB-backed so the sidebar's
 * "en file" state survives navigation, reloads and missed WS frames.
 */
awaiting_agent: boolean,
/**
 * A provider invocation for this discussion has actually started and is
 * `Running` right now. Distinct from `awaiting_agent`, which stays true for
 * the whole obligation — including while the job waits behind the
 * per-agent concurrency cap.
 */
agent_running?: boolean,
/**
 * Test mode — branch the main repo was on before the user entered test
 * mode. `Some` means the user is actively testing this discussion's
 * branch in their main repo; `None` means normal worktree operation.
 * Used by `test-mode/exit` to checkout back to the user's prior state.
 */
test_mode_restore_branch?: string | null,
/**
 * Test mode — if the main repo was dirty at enter time and the user opted
 * in to auto-stash, this holds the stash message (e.g.
 * `kronn:auto-<disc_id>`) so `exit` can pop the exact stash.
 * `None` when the main repo was clean or the user declined the stash.
 */
test_mode_stash_ref?: string | null, created_at: string, updated_at: string, };

export type DiscussionAction = { id: string, discussion_id: string, source_message_id: string, fence_index: number, kind: DiscussionActionKind, target_id: string, target_name: string, project_id: string | null,
/**
 * KT-582 — the target's project, by name. The card must say where it will
 * run: lifting the guard without showing this would be worse than the
 * guard. Resolved on read so the two surfaces get it without either
 * needing a project list of its own.
 */
project_name: string | null, state: DiscussionActionState, values: Array<DiscussionActionValue>, shared_run_id: string | null, result_discussion_id: string | null, deep_link: string | null, diagnostic: string | null,
/**
 * KT-2323 — the code of a `diagnostic` the interface words in its own
 * language, and the values it needs; absent for any other diagnostic.
 */
diagnostic_code?: string, diagnostic_params?: Record<string, string>, launched_at: string | null, finished_at: string | null, created_at: string, updated_at: string, };

export type DiscussionActionKind = "quick_prompt" | "quick_api" | "quick_exec" | "workflow" | "invalid";

export type DiscussionActionState = "proposed" | "launching" | "running" | "succeeded" | "failed" | "cancelled" | "preflight_failed";

export type DiscussionActionValue = { name: string, label: string, placeholder: string, description: string | null, required: boolean, control?: PromptVariableControl,
/**
 * Mirrors `PromptVariable::allow_manual_override` from the target's own
 * declaration: whether a `project_env`/`kronn_context` value may be
 * optionally overridden at launch instead of always being read-only.
 */
allow_manual_override: boolean, provenance: DiscussionActionValueProvenance, value?: string, source_ref?: string, suggested_by?: string, suggested_value?: string,
/**
 * KT-2307 — the button does not ask for it: shown with its default, never a field.
 */
unlisted?: boolean, };

export type DiscussionActionValueProvenance = "user_input" | "agent_suggestion" | "kronn_context" | "project_env" | "dynamic_binding";

export type DiscussionAgentHandoffMode = { global_enabled: boolean, disabled: boolean, unlimited_override: boolean, effective_enabled: boolean,
/**
 * `None` means no financial quota; structural loop guards still apply.
 */
paid_limit: number | null, };

export type DiscussionDetail = {
/**
 * Pending and Running jobs, plus terminal Failed jobs for the latest
 * trigger so a refused participant can explain its absence. Poll for
 * Pending or Running status, not for an empty list.
 */
active_agent_dispatches: Array<ActiveAgentDispatch>,
/**
 * Workflow Agent steps currently attached to this room. They have no
 * native discussion dispatch, so this separate projection keeps their
 * activity visible without pretending they are host-launched CLIs.
 */
active_workflow_steps: Array<ActiveWorkflowStep>,
/**
 * Historical step identity keyed by the messages its session authored.
 * Finished activities remain here so an old message never falls back to
 * a misleading `CLI N` label after the step exits.
 */
workflow_step_authors: { [key in string]: WorkflowStepIdentity },
/**
 * Durable routing intent keyed by the user-message id. Keeping it next
 * to the transcript lets the UI show what was requested even when the
 * concrete model that eventually answered differs.
 */
message_targets: { [key in string]: Array<MessageTarget> },
/**
 * Latest DB checkpoint for a response that has not reached a terminal
 * message yet. Lets a reconnect render saved text instead of an empty
 * loader while boot recovery/re-dispatch is settling.
 */
partial_response?: InFlightAgentResponse,
/**
 * Who an ordinary turn — one naming nobody — actually reaches, resolved
 * by the same rule the router uses. The UI cannot derive it: a discussion
 * keeps its `agent` even when the native responder is switched off, so
 * reading that field alone announces a destination that receives nothing.
 */
default_targets: Array<MessageTarget>,
/**
 * KT-2369 — the messages a contact delivered in a shared discussion, by
 * id, with the author's pseudo: only that author edits them.
 */
peer_messages: { [key in string]: string },
/**
 * KT-2369 — among `peer_messages`, those the host relayed for another
 * member, by id, with the host's name: their author is the host's word.
 */
relayed_by: { [key in string]: string },
/**
 * KT-2369 — the members each message did not reach, by message id (an
 * empty pseudo is a deleted contact).
 */
undelivered: { [key in string]: Array<string> },
/**
 * KT-2409 — among `undelivered`, the members whose Kronn could not save
 * the message: sending it again may reach them.
 */
not_stored: { [key in string]: Array<string> },
/**
 * Among `undelivered`, the members whose Kronn gave a reason this
 * version does not know.
 */
unknown_refusal: { [key in string]: Array<string> },
/**
 * KT-2371 — the contact this discussion was received from; None for a
 * discussion hosted here. Only its host takes a member's access back.
 */
received_from: string | null,
/**
 * KT-2369 — the messages older than 0.15.4 of a shared discussion: who
 * wrote them cannot be told, so none is offered an edit.
 */
unknown_origin: Array<string>,
/**
 * KT-2401 — the members this discussion's share has not reached yet:
 * each gets it as soon as its link comes up.
 */
share_pending: Array<string>,
/**
 * KT-2369 — a copy made before Kronn recorded hosts whose host cannot be
 * told: it is neither shared further nor announced.
 */
host_unknown: boolean, id: string, project_id: string | null, title: string, agent: AgentType,
/**
 * Named HTTP connection backing `agent` when it is `Custom` (or an
 * explicit LiteLLM/NVIDIA connection). This is the durable "sticky"
 * target an ordinary reply with no explicit @mention resolves to —
 * without it, `canonical_targets`'s implicit discussion-agent routing
 * has no connection to dispatch through (KT-545 DoD #4).
 */
connection_id?: string | null, language: string, participants: Array<AgentType>, messages: Array<DiscussionMessage>, message_count: number,
/**
 * Subset of `message_count` excluding `MessageRole::System` rows. The
 * streaming layer persists every tool call + every cached-summary
 * breadcrumb as its own System message, so `message_count` is inflated
 * from the user's point of view ("2 réponses + 50 outils" comptait 52).
 * The unread badge tracks this count instead, so System breadcrumbs
 * don't show up as "messages à lire".
 */
non_system_message_count: number, skill_ids?: Array<string>, profile_ids?: Array<string>, directive_ids?: Array<string>, archived: boolean,
/**
 * User-pinned / favorite discussion — appears in a dedicated "Favorites"
 * section at the top of the sidebar regardless of project grouping.
 */
pinned: boolean, workspace_mode: string, workspace_path?: string | null, worktree_branch?: string | null,
/**
 * Model capability tier for this discussion.
 */
tier: ModelTier,
/**
 * 0.8.10 — explicit model override for this discussion (e.g. inherited
 * from the Quick Prompt that launched it). Wins over `tier` at run time
 * (threaded to the agent as `model_override`). `None` = resolve from tier.
 */
model?: string | null,
/**
 * Pin the first message (protocol prompt) — always include it in agent prompts, never summarize it.
 * Used for validation, bootstrap, and briefing discussions.
 */
pin_first_message: boolean,
/**
 * Cached summary of older messages (eco-design: avoids re-sending full history).
 */
summary_cache?: string | null,
/**
 * Index of the last message included in summary_cache (0-based).
 */
summary_up_to_msg_idx?: number | null,
/**
 * How summaries are produced for this discussion. See `SummaryStrategy`
 * for the semantics. Default `Auto` keeps the historical behaviour
 * (per-agent thresholds with auto-fire after every reply).
 */
summary_strategy: SummaryStrategy,
/**
 * Cumulative count of `kronn-internal` tool calls made by the agent
 * on this discussion. Bumped each time `disc_meta`, `disc_get_message`
 * or `disc_summarize` is hit. Surfaced in the ChatHeader as a small
 * "🔧 N" pill so the user can see when the agent is actively
 * querying its history.
 */
introspection_call_count: number,
/**
 * Shared discussion UUID (None = local-only, Some = replicated with peers).
 */
shared_id?: string | null,
/**
 * Contact IDs this discussion is shared with.
 */
shared_with?: Array<string>,
/**
 * ID of the batch WorkflowRun that spawned this discussion, if any.
 * Used for sidebar grouping under the project ("Cadrage to-Frame — 10 avr").
 * Null for manual discussions created outside of a batch workflow.
 */
workflow_run_id?: string | null,
/**
 * The disc is owed an agent run that hasn't produced a durable trace yet
 * (queued batch child, or a reply in flight). DB-backed so the sidebar's
 * "en file" state survives navigation, reloads and missed WS frames.
 */
awaiting_agent: boolean,
/**
 * A provider invocation for this discussion has actually started and is
 * `Running` right now. Distinct from `awaiting_agent`, which stays true for
 * the whole obligation — including while the job waits behind the
 * per-agent concurrency cap.
 */
agent_running?: boolean,
/**
 * Test mode — branch the main repo was on before the user entered test
 * mode. `Some` means the user is actively testing this discussion's
 * branch in their main repo; `None` means normal worktree operation.
 * Used by `test-mode/exit` to checkout back to the user's prior state.
 */
test_mode_restore_branch?: string | null,
/**
 * Test mode — if the main repo was dirty at enter time and the user opted
 * in to auto-stash, this holds the stash message (e.g.
 * `kronn:auto-<disc_id>`) so `exit` can pop the exact stash.
 * `None` when the main repo was clean or the user declined the stash.
 */
test_mode_stash_ref?: string | null, created_at: string, updated_at: string, };

export type DiscussionExecutionVariableRetention = {
/**
 * Global default from server configuration.
 */
global_days: number,
/**
 * Discussion-specific override. `None` means inherit the global default.
 */
override_days: number | null,
/**
 * Value used for the next execution in this discussion.
 */
effective_days: number, };

export type DiscussionExportEnvelope = { kind: string, version: number, exported_at: string, secret_policy: string, source_discussion_id: string, discussion: Discussion, messages: Array<DiscussionMessage>, attachments: Array<PortableDiscussionAttachment>, revision_events: Array<PortableDiscussionRevisionEvent>, plan: Array<PortableDiscussionPlanItem>,
/**
 * Absent from every bundle exported before KT-74, hence `default` on the
 * way in: a v1 file must keep importing untouched. `skip_serializing_if`
 * on the way out, so an instance with no identity omits the key instead of
 * writing `"exported_by": null`.
 */
exported_by?: PortableExporterIdentity | null, };

export type DiscussionFallback = {
/**
 * The modes this discussion overrides. A mode that is absent follows the
 * default of the agent the turn starts on; an empty chain is "no fallback".
 */
overrides: Array<ModeOverride>,
/**
 * Each override as the editor shows it (gaps, inherited links, refusal).
 */
views: Array<ChainView>, };

/**
 * KT-74 — provenance of an imported discussion, as the sidebar needs it.
 * `imported_by_*` stay `None` for bundles exported before the envelope carried
 * an identity: the row is still a real import, just an anonymous one.
 */
export type DiscussionImportProvenance = { disc_id: string,
/**
 * `portable_bundle` today; `agent_transcript` is reserved for the import
 * route that does not exist yet.
 */
provenance_kind: string, imported_by_pseudo: string | null, imported_by_avatar_email: string | null, imported_at: string, };

/**
 * Read projection for sidebar polling; not part of a discussion's stored settings.
 */
export type DiscussionListItem = { pending_question_count: number,
/**
 * KT-2371 — the native agent is off: the sidebar names no agent.
 */
no_agent: boolean, id: string, project_id: string | null, title: string, agent: AgentType,
/**
 * Named HTTP connection backing `agent` when it is `Custom` (or an
 * explicit LiteLLM/NVIDIA connection). This is the durable "sticky"
 * target an ordinary reply with no explicit @mention resolves to —
 * without it, `canonical_targets`'s implicit discussion-agent routing
 * has no connection to dispatch through (KT-545 DoD #4).
 */
connection_id?: string | null, language: string, participants: Array<AgentType>, messages: Array<DiscussionMessage>, message_count: number,
/**
 * Subset of `message_count` excluding `MessageRole::System` rows. The
 * streaming layer persists every tool call + every cached-summary
 * breadcrumb as its own System message, so `message_count` is inflated
 * from the user's point of view ("2 réponses + 50 outils" comptait 52).
 * The unread badge tracks this count instead, so System breadcrumbs
 * don't show up as "messages à lire".
 */
non_system_message_count: number, skill_ids?: Array<string>, profile_ids?: Array<string>, directive_ids?: Array<string>, archived: boolean,
/**
 * User-pinned / favorite discussion — appears in a dedicated "Favorites"
 * section at the top of the sidebar regardless of project grouping.
 */
pinned: boolean, workspace_mode: string, workspace_path?: string | null, worktree_branch?: string | null,
/**
 * Model capability tier for this discussion.
 */
tier: ModelTier,
/**
 * 0.8.10 — explicit model override for this discussion (e.g. inherited
 * from the Quick Prompt that launched it). Wins over `tier` at run time
 * (threaded to the agent as `model_override`). `None` = resolve from tier.
 */
model?: string | null,
/**
 * Pin the first message (protocol prompt) — always include it in agent prompts, never summarize it.
 * Used for validation, bootstrap, and briefing discussions.
 */
pin_first_message: boolean,
/**
 * Cached summary of older messages (eco-design: avoids re-sending full history).
 */
summary_cache?: string | null,
/**
 * Index of the last message included in summary_cache (0-based).
 */
summary_up_to_msg_idx?: number | null,
/**
 * How summaries are produced for this discussion. See `SummaryStrategy`
 * for the semantics. Default `Auto` keeps the historical behaviour
 * (per-agent thresholds with auto-fire after every reply).
 */
summary_strategy: SummaryStrategy,
/**
 * Cumulative count of `kronn-internal` tool calls made by the agent
 * on this discussion. Bumped each time `disc_meta`, `disc_get_message`
 * or `disc_summarize` is hit. Surfaced in the ChatHeader as a small
 * "🔧 N" pill so the user can see when the agent is actively
 * querying its history.
 */
introspection_call_count: number,
/**
 * Shared discussion UUID (None = local-only, Some = replicated with peers).
 */
shared_id?: string | null,
/**
 * Contact IDs this discussion is shared with.
 */
shared_with?: Array<string>,
/**
 * ID of the batch WorkflowRun that spawned this discussion, if any.
 * Used for sidebar grouping under the project ("Cadrage to-Frame — 10 avr").
 * Null for manual discussions created outside of a batch workflow.
 */
workflow_run_id?: string | null,
/**
 * The disc is owed an agent run that hasn't produced a durable trace yet
 * (queued batch child, or a reply in flight). DB-backed so the sidebar's
 * "en file" state survives navigation, reloads and missed WS frames.
 */
awaiting_agent: boolean,
/**
 * A provider invocation for this discussion has actually started and is
 * `Running` right now. Distinct from `awaiting_agent`, which stays true for
 * the whole obligation — including while the job waits behind the
 * per-agent concurrency cap.
 */
agent_running?: boolean,
/**
 * Test mode — branch the main repo was on before the user entered test
 * mode. `Some` means the user is actively testing this discussion's
 * branch in their main repo; `None` means normal worktree operation.
 * Used by `test-mode/exit` to checkout back to the user's prior state.
 */
test_mode_restore_branch?: string | null,
/**
 * Test mode — if the main repo was dirty at enter time and the user opted
 * in to auto-stash, this holds the stash message (e.g.
 * `kronn:auto-<disc_id>`) so `exit` can pop the exact stash.
 * `None` when the main repo was clean or the user declined the stash.
 */
test_mode_stash_ref?: string | null, created_at: string, updated_at: string, };

export type DiscussionMessage = { id: string, role: MessageRole, channel: MessageChannel, content: string, agent_type: AgentType | null, timestamp: string, tokens_used: number,
/**
 * KT-190 — what the JOINED CLI SESSION had spent by the time this message
 * was posted. A running total, NOT this message's cost, and it lives apart
 * from `tokens_used` for that reason: a CLI's spend cannot be cut per
 * message, because between two room messages it also reads files, runs
 * tests, and may answer in another room. So the UI must label it
 * differently ("session: 220k"), never render it where a per-message cost
 * goes.
 *
 * `None` for an agent Kronn spawned (its cost IS `tokens_used`) and for a
 * CLI whose vendor has no collector — where absence means unmeasured, never
 * free.
 */
session_tokens_at_message?: number | null,
/**
 * KT-251 — `true` when this is the salvaged BEGINNING of an answer whose
 * agent was killed mid-sentence, not an answer.
 *
 * Exposed so the UI can FOLD it rather than show it as a peer's position.
 * Nothing is deleted: a fragment is real history and may hold reasoning the
 * retry never repeated — a user reported seeing "three agents" precisely
 * because two half-answers looked like real ones.
 */
recovered_partial?: boolean, auth_mode: string | null,
/**
 * Which model tier was used for this message (economy/default/reasoning).
 */
model_tier?: string | null,
/**
 * 0.8.10 — the CONCRETE model this message ran on (e.g. "qwen3:32b",
 * "sonnet"), resolved via `runner::effective_model_flag` at commit time.
 * A discussion can switch models mid-thread, so this is per-message, not
 * per-discussion. `None` = legacy row or a provider-default run with no
 * explicit model flag (Codex/Gemini at default tier) → UI falls back to
 * `model_tier` / the agent name.
 */
model?: string | null,
/**
 * Cost in USD (real from Claude Code, estimated for other providers)
 */
cost_usd?: number | null,
/**
 * Author identity (for multi-user / display)
 */
author_pseudo?: string | null, author_avatar_email?: string | null,
/**
 * 0.8.4 (#294) — when this message came from a CLI transcript
 * import, the source-side message id. Used by `disc_append` to
 * dedupe re-pushes of the same exported transcript. NULL = native
 * Kronn message (created via the UI / API, not imported).
 */
source_msg_id?: string | null,
/**
 * Elapsed milliseconds for an agent reply or a single tool call.
 * Agent timing spans the run up to message commit. A tool System message
 * only carries timing when both running and terminal events were observed
 * for that invocation. Absent for untimed messages and older traces.
 */
duration_ms?: number | null,
/**
 * 0.8.7 anti-hallucination P2 — the lint report for this agent message
 * (niveau 0 heuristic + niveau 1 mechanical `[src:]` verification),
 * computed by `core::anti_halluc::analyze` at finalize. `None` on
 * User/System messages, when the feature is off, or when nothing flagged.
 */
lint_report?: LintReport | null,
/**
 * 0.9.2 (KT-58) — the agent this message was explicitly dispatched to via a
 * structured `@agent` mention. Written by the same transaction that
 * enqueues the dispatch job, so the read model can distinguish "names an
 * agent" from "awaits that agent's reply". `None` = ordinary prose.
 */
target_agent?: AgentType | null,
/**
 * 0.9.2 (KT-73) — durable message this one answers. The referenced
 * message must belong to the same discussion. Portable imports remap the
 * identifier alongside message ids.
 */
reply_to_message_id?: string | null,
/**
 * KT-247 — stable ordinal of the joined CLI session that authored this
 * message (`1`, `2`, `3`…), resolved through `message_cli_authors`. Lets
 * the header show "CLI 2" so two same-provider CLIs (two Claude Code) are
 * distinguishable in the timeline, matching the `@claude-cli-2` alias.
 * `None` for User/System/native-agent messages and legacy rows with no
 * recorded CLI author.
 */
author_cli_ordinal?: number | null,
/**
 * KT-1202 — whether this agent turn continued its CLI/ACP conversation or
 * started a new one, and why. `None` for runtimes that never resume.
 */
session_continuity?: SessionContinuity | null,
/**
 * KT-2526 — the access this turn ran with (`messages.access`): its badge
 * must not follow the room's level of today. `None`: no record, or unreadable.
 */
access?: MessageAccess | null,
/**
 * KT-1330 — who this message speaks for. `Orchestration` marks what the
 * orchestrator posts into a room (review requests, delivery summaries,
 * terminal events, bounces, timeouts…) so the UI can fold a campaign
 * room's machinery behind a marker WITHOUT sniffing the text. Display
 * only: every read path for agents (bridge, MCP, prompts) keeps the
 * message. Skipped on the wire while `Standard`.
 */
kind?: MessageKind, };

/**
 * Lean surrounding-message shape for a `disc_get_message` window.
 */
export type DiscussionMessageContextItem = { idx: number, id: string, message_ref: string, role: MessageRole, content: string, agent_type: AgentType | null, reply_to_message_id?: string | null, timestamp: string, };

/**
 * Single-message read shape — same fields as the underlying
 * `DiscussionMessage` minus internal-only metadata.
 */
export type DiscussionMessageRead = { idx: number, id: string,
/**
 * Stable compact reference accepted by `disc_get_message`.
 */
message_ref: string, role: MessageRole, channel: MessageChannel, content: string, agent_type: AgentType | null, reply_to_message_id?: string | null,
/**
 * Exact joined CLI identity that authored this message, when locally
 * verifiable. Use it as the durable target for a reply.
 */
reply_target?: MessageTarget | null, timestamp: string, tokens_used: number,
/**
 * Files attached to this message (0.8.8). Lets an agent that navigates to
 * an old message see what was uploaded with it instead of being blind to
 * a discussed image. Empty for messages with no attachments.
 */
attachments?: Array<MessageAttachment>,
/**
 * Optional compact context requested by the caller. Attachments stay on
 * the target message only so a small window does not fan out DB reads.
 */
before?: Array<DiscussionMessageContextItem>, after?: Array<DiscussionMessageContextItem>, };

/**
 * Compact metadata returned by `disc_meta` — everything the agent might
 * need to decide whether to fetch context, without leaking the full
 * transcript. `tokens_used_total` is the cumulative billed token count
 * for the discussion (sum of every message's `tokens_used`).
 */
export type DiscussionMeta = { id: string, title: string, agent: AgentType, tier: ModelTier, message_count: number, tokens_used_total: number, summary_strategy: SummaryStrategy, has_cached_summary: boolean,
/**
 * 0-indexed position of the last message included in
 * `summary_cache`. `None` means no summary has been generated yet.
 */
summary_up_to_msg_idx: number | null,
/**
 * Number of non-system messages added since the cached summary was
 * last refreshed. Lets the agent gauge whether the summary is fresh
 * enough to trust.
 */
msgs_since_last_summary: number, language: string,
/**
 * Long-poll pacing contract for multi-agent rooms (stab-1).
 */
poll_policy: PollBackoffPolicy,
/**
 * stab-3 — current server-computed regime for this disc.
 */
pacing?: PacingState, project_id: string | null, };

/**
 * A bounded read-only view for monitoring several rooms without loading their
 * full transcripts. Missing or unreadable discussions fail independently.
 */
export type DiscussionMonitorItem = { id: string, preview: DiscussionMonitorPreview | null, error: string | null, };

export type DiscussionMonitorMessage = { id: string, role: string, channel: string, content: string, truncated: boolean, agent_type: AgentType | null, model: string | null, author_pseudo: string | null, author_cli_ordinal: number | null, timestamp: string, };

export type DiscussionMonitorPreview = { plan: PlanningPlanStats, title: string, shared_id: string | null, agent: AgentType | null, connection_name: string | null, awaiting_agent: boolean, agent_running: boolean, progress_phase: string | null, pending_question_count: number, updated_at: string, messages: Array<DiscussionMonitorMessage>, partial_response: DiscussionMonitorMessage | null, };

export type DiscussionNativeAgentMode = { disabled: boolean, };

export type DiscussionNote = { sort_order: number, message: DiscussionMessage, attachments: Array<MessageAttachment>,
/**
 * KT-580 — when this note was last rewritten, or `None` if it never was.
 * A corrected note must say so: silently replacing what someone wrote for
 * themselves is the one thing an editable note must not do.
 */
revised_at: string | null, };

export type DiscussionNoteListQuery = { cursor?: number | null, limit?: number | null, };

export type DiscussionNoteListResponse = { discussion_id: string, total_notes: number, notes: Array<DiscussionNote>, next_cursor: number | null, };

export type DiscussionPlan = { discussion_id: string, primary_objective: PlanningTaskSummary | null, active: Array<PlanningDiscussionRelation>, later: Array<PlanningDiscussionRelation>,
/**
 * Retained aliases (== `stats.done` / sum of the five Active buckets) so
 * existing MCP/UI consumers keep working during the KT-30 split.
 */
completed_active: number, total_active: number,
/**
 * KT-30 — bucketed Active counts + the Later count.
 */
stats: PlanningPlanStats, };

/**
 * A detail refresh: `detail` is omitted when `revision` still matches the
 * one the client sent.
 */
export type DiscussionPoll = { revision: string, detail: DiscussionDetail | null, };

export type DiscussionProjectGrant = { id: string, discussion_id: string,
/**
 * `None` = every project.
 */
project_id: string | null, project_name: string | null, access: ScopeAccess, source: ScopeGrantSource, request_id: string | null, granted_by: string, granted_at: string, revoked_by: string | null, revoked_at: string | null, revoked_reason: string | null, };

export type DiscussionQuestion = { id: string, discussion_id: string, source_message_id: string, fence_index: number, key: string, question: string, context: string | null,
/**
 * The TDs a partial audit card could not record, with the reason for each;
 * cleared once the card is fully answered.
 */
td_errors: string | null, options: Array<DiscussionQuestionOption>, items: Array<DiscussionQuestionItem>, multiple: boolean, recommended_option_ids: Array<string>, task_ref: string | null, requester_workflow_step: DiscussionQuestionWorkflowStep | null, resume: DiscussionQuestionResume | null, state: DiscussionQuestionState, answer: DiscussionQuestionAnswer | null,
/**
 * Set only when `state` is `cancelled`; such a card never has an answer.
 */
cancellation: DiscussionQuestionCancellation | null,
/**
 * Grows when the human reopens a withdrawn card; an answer names it.
 */
revision: number,
/**
 * Withdrawal, replacement, reopening, late answer: oldest first.
 */
history: Array<DiscussionQuestionEvent>, created_at: string, updated_at: string, };

export type DiscussionQuestionAnswer = { selected_option_ids: Array<string>, item_answers: Array<DiscussionQuestionItemAnswer>, text: string | null, author_pseudo: string, answered_at: string, message_id: string, };

export type DiscussionQuestionBatchAnswer = { question_id: string, answer: AnswerDiscussionQuestionRequest, };

/**
 * A card left as it was, and why. The other answers are recorded.
 */
export type DiscussionQuestionBatchError = { question_id: string, error: string, };

/**
 * Who refused a card without a message, and when (KT-1955).
 */
export type DiscussionQuestionCancellation = { author_pseudo: string, cancelled_at: string,
/**
 * The card was the last pending one of a message whose step had ended,
 * and the human's answers to its other cards — which waited for it —
 * were then dispatched to an agent, the recap naming this card as
 * refused without a message (KT-1401). The refusal alone wakes nobody.
 */
relayed_answers: boolean, };

/**
 * One entry of a card's history, besides its answer.
 */
export type DiscussionQuestionEvent = { kind: DiscussionQuestionEventKind,
/**
 * The revision of the card the event ended or, reopened, started.
 */
revision: number, actor: string, at: string,
/**
 * The message that took the card back, or that carries a late answer.
 */
message_id?: string,
/**
 * Why the card was withdrawn, or what a late answer said.
 */
text?: string,
/**
 * Where the decision was made, as its author names it.
 */
decision_ref?: string,
/**
 * The id and the key of the card that replaced this one.
 */
replaced_by?: string, replaced_by_key?: string, };

export type DiscussionQuestionEventKind = "withdrawn" | "replaced" | "reopened" | "late_answer";

export type DiscussionQuestionItem = { id: string, label: string, description: string | null, };

export type DiscussionQuestionItemAnswer = { item_id: string, selected_option_id: string, };

export type DiscussionQuestionList = { questions: Array<DiscussionQuestion>, pending_count: number, };

export type DiscussionQuestionOption = { id: string, label: string, description: string | null, };

export type DiscussionQuestionResume = { workflow_id: string, variables: Record<string, string>, state: DiscussionQuestionResumeState, run_id: string | null, error: string | null,
/**
 * KT-2323 — the code of an `error` the interface words in its own
 * language, and the values it needs; absent for any other error.
 */
error_code?: string, error_params?: Record<string, string>, };

export type DiscussionQuestionResumeState = "pending" | "launching" | "launched" | "failed";

export type DiscussionQuestionState = "pending" | "answered" | "declined" | "cancelled" | "withdrawn" | "replaced";

export type DiscussionQuestionWorkflowStep = { active: boolean, run_id: string, workflow_id: string, workflow_name: string, step_key: string, step_name: string,
/**
 * KT-2009 — the model the step's attempt that posted a message ran, read
 * from the run's recorded attempts. Only on a message's identity; absent
 * when the run recorded none, so the header keeps its unknown state.
 */
model?: string, };

/**
 * A room's whole scope, as the human panel and the agent see it.
 */
export type DiscussionScope = { discussion_id: string, primary_project_id: string | null,
/**
 * Registered project ids and names with code access while the room is at Full.
 * Saved grants remain intact and resume when the level drops.
 */
full_access_projects?: { [key in string]: string },
/**
 * Saved grants.
 */
grants: Array<DiscussionProjectGrant>,
/**
 * Revoked grants, newest first: the journal.
 */
revoked: Array<DiscussionProjectGrant>,
/**
 * Pending requests, then the latest decided ones.
 */
requests: Array<DiscussionScopeRequest>,
/**
 * Digest of the active grants: a human decision names the scope it saw.
 */
fingerprint: string,
/**
 * Names of the registered projects this room could ask for (KT-1417):
 * none granted, never the primary, and none for a room without a project.
 * The only place an agent learns them, on demand: the prompt names none.
 */
requestable: Array<string>,
/**
 * What a project opened in `code` gives each agent of the room as it runs
 * now (KT-2102): the panel shows who really edits it, and why not.
 */
code_access: Array<RoomAgentCodeAccess>, };

export type DiscussionScopeRequest = { id: string, discussion_id: string,
/**
 * `None` when the agent named no single project.
 */
project_id?: string | null,
/**
 * The project as the agent named it.
 */
requested_name: string, project_name?: string | null, access: ScopeAccess, reason: string, requested_by: string, status: ScopeRequestStatus, decided_by?: string | null, decided_at?: string | null, granted_access?: ScopeAccess | null, created_at: string, };

/**
 * A row of `discussion_sessions` — one live (or historical)
 * binding between a disc and a CLI session.
 */
export type DiscussionSession = { id: number, disc_id: string, agent_type: string, session_id: string | null, role: string, status: string, joined_at: string, left_at: string | null,
/**
 * Last activity heartbeat (migration 064): bumped on every `disc_append`.
 * Surfaced so the UI can show presence freshness — "active" vs "silent
 * (working)" vs "away" — instead of a binary present/absent that makes a
 * quietly-working peer look like a dead room. `None` for rows predating 064.
 */
last_seen: string | null,
/**
 * 0.8.12 PR B — server-derived activity placeholder: `"listening"`
 * (open wait long-poll) or `"reading"` (messages delivered, no reply
 * yet). Expiry is applied at read time — an expired activity is None
 * here, callers never see a stale placeholder.
 */
activity: string | null,
/**
 * KT-37 — the model a JOIN participant DECLARED it runs on. Declared at
 * join, durable, never inferred. `None` = not declared (the UI shows it as
 * such, never a guessed default).
 */
model: string | null,
/**
 * Native conversation id reported by the CLI (for example the UUID used
 * by `codex resume`). This is distinct from `session_id`, which identifies
 * the Kronn bridge binding.
 */
conversation_id: string | null, };

/**
 * What one discussion cost — KT-254.
 *
 * TWO figures, deliberately never one. The agents Kronn spawns report a cost PER
 * REPLY; a joined CLI reports a RUNNING TOTAL for its whole session, which also
 * covers file reads, test runs and work in other rooms. Adding them would both
 * double-count the CLI's own messages and charge this discussion for work done
 * elsewhere, and the sum would carry no unit anyone could name.
 *
 * So the header shows them side by side, each with what it covers.
 */
export type DiscussionTokenCost = { disc_id: string,
/**
 * Summed `tokens_used` over replies from agents Kronn spawned. Exact for what
 * it covers, and 0 genuinely means no in-app agent replied.
 */
in_app_tokens: number, in_app_messages: number,
/**
 * `in_app_tokens` with the prompt cache told apart from the real input
 * (KT-894): for Codex the total INCLUDES the cache reads, which were 98.6% of
 * one 25M-token run. Covers only the replies that reported their counters —
 * `messages` says how many — and is `None` when none did, which is unknown,
 * not "all of it was input".
 */
in_app_breakdown: InAppTokenBreakdown | null,
/**
 * Why some in-app replies carry no cost, when they do not: a total without
 * counters, or a served model with no confirmed rate. Empty when every reply
 * that consumed tokens was priced.
 */
in_app_cost_unknown_reasons: Array<string>,
/**
 * The CLI side: traffic the vendors reported for the sessions joined here.
 * `None` when nothing was measured — never 0, because an unmeasured session
 * is unknown, not free.
 */
cli_traffic_tokens: number | null,
/**
 * Traffic minus cache reads. `None` unless every measured session reports
 * cache reads; see `ObjectSpend::billable_tokens` for why mixing vendors
 * makes this underivable rather than approximable.
 */
cli_billable_tokens: number | null, cli_sessions: number, cli_sessions_measured: number,
/**
 * Sessions with no readable counter. A reader needs this number to judge the
 * figure beside it.
 */
cli_sessions_unmeasured: number, };

/**
 * Where the bytes of one discussion live, ordered by recoverability.
 */
export type DiscussionWeight = { discussion_id: string,
/**
 * Attachment bytes held on disk. Reclaimable without losing the thread.
 */
disk_bytes: number,
/**
 * Extracted document text kept in the database. Reclaimable, but the
 * document search over those files goes with it.
 */
extracted_text_bytes: number,
/**
 * Message content bytes. Not reclaimable without losing conversation.
 */
message_bytes: number, };

/**
 * Sidebar weight indicator settings.
 *
 * Deliberately not an `Option`: an absent section loads straight into a valid
 * effective state, so no caller has to interpret `None`. Each field carries
 * its own default too, so a PARTIAL section (`enabled = false` alone) keeps
 * usable thresholds instead of collapsing them to zero.
 */
export type DiscussionWeightConfig = { enabled: boolean, amber_bytes: number, red_bytes: number, };

/**
 * One discussion's weight with its graded level, as served to the UI.
 */
export type DiscussionWeightView = { total_bytes: number, reclaimable_bytes: number, level: WeightLevel, discussion_id: string,
/**
 * Attachment bytes held on disk. Reclaimable without losing the thread.
 */
disk_bytes: number,
/**
 * Extracted document text kept in the database. Reclaimable, but the
 * document search over those files goes with it.
 */
extracted_text_bytes: number,
/**
 * Message content bytes. Not reclaimable without losing conversation.
 */
message_bytes: number, };

/**
 * Batch answer. `weights` is SPARSE and indexed by discussion id: an id that
 * was requested but holds nothing is absent, which the UI must render as
 * "empty" rather than as a zero it could confuse with a failed load.
 */
export type DiscussionWeightsResponse = { weights: { [key in string]: DiscussionWeightView }, thresholds: WeightThresholds,
/**
 * True when the configured pair was unusable and the defaults took over.
 * Surfaced rather than hidden, so a bad config is visible.
 */
thresholds_from_defaults: boolean, };

export type DiscussionWorkspace = { id: string, disc_id: string, session_pk: number | null, session_agent_type: string | null, task_id: string | null, task_reference: string | null, project_id: string, workspace_path: string | null, canonical_path: string | null, branch: string, head_sha: string | null, ownership: string, state: string,
/**
 * Managed-worktree lineage (KT-318, migration 127). Populated only for a
 * backend-owned `managed` row: the principal room it was spawned from, the
 * parent HEAD it was pinned at, and the owning TaskExecution. All NULL for a
 * CLI-declared `external` workspace.
 */
parent_discussion_id: string | null, base_sha: string | null, task_execution_id: string | null, created_at: string, updated_at: string, };

/**
 * KT-1197 — a `kronn/…` branch no checkout is on, or a backup Kronn wrote.
 */
export type DiskGitRef = { name: string, backup: boolean, committed_at: number, merged: boolean,
/**
 * The task whose workspace had this branch.
 */
task: string | null, };

export type DiskWorktree = { path: string, branch: string | null, main: boolean, external: boolean, locked: boolean, unavailable: boolean, origin: WorktreeOrigin | null,
/**
 * Unix seconds of the last commit of its `kronn/…` branch, and whether the
 * default branch holds it; `None` on another branch.
 */
committed_at: number | null, merged: boolean | null,
/**
 * Whether deleting the folder would lose files; `None` when nobody looked:
 * only folders inside the checkout whose branch has a name Kronn writes are read.
 */
unsaved: boolean | null, };

export type DiskWorktrees = { entries: Array<DiskWorktree>, refs: Array<DiskGitRef>, partial: boolean, count: number, path_bytes: number, max_count: number, max_path_bytes: number, applies: boolean, over_limit: boolean, };

export type DocProvenanceReport = { docs: Array<DocProvenanceStatus>, to_reconfirm: number,
/**
 * Docs that differ from what Kronn recorded though no Kronn write
 * explains it: edited, deleted or added by hand or by another tool
 * (KT-1489). Sorted.
 */
outside_kronn: Array<string>, };

export type DocProvenanceStatus = { doc: string, state: ProvenanceState, reason: ValidationReason, scope: ProvenanceScope, validated_at: string,
/**
 * The sections in scope (`sections` scope only).
 */
sections: Array<string>,
/**
 * Kronn writes since the validation; empty when edited outside Kronn.
 */
kronn_writes: Array<KronnWrite>,
/**
 * Filled on request, for docs to reconfirm only.
 */
changes: Array<ProvenanceChange>, };

export type DocWriter = "full_audit" | "partial_audit" | "revalidation" | "template_reinstall" | "document_repair" | "td_index";

/**
 * Which rule picked the folder.
 */
export type DocsDirSource = "project_override" | "detected" | "default";

export type DocsFolderState = { "kind": "missing" } | { "kind": "kronn_managed" } | { "kind": "human_docs",
/**
 * Files a move to `legacy/` would carry.
 */
files: number,
/**
 * A static-site generator config that references the folder.
 */
site_generator: string | null,
/**
 * `<folder>/legacy/` already exists: Kronn never merges into it.
 */
legacy_exists: boolean, };

/**
 * What changed since a previous audit — KT-194 drift.
 */
export type Drift = {
/**
 * Files that grew, with the delta.
 */
grown: Array<[string, number]>,
/**
 * Instruction files that did not exist before. Reported because a new one
 * changes every session's cost without anyone deciding to.
 */
new_files: Array<string>, newly_broken_routes: Array<string>,
/**
 * Files no agent reads. Real cost, zero effect — the pack nobody loads.
 */
unused_files: Array<string>,
/**
 * Growth of the effective instruction payload per agent. This is the
 * paid, repeated cost users need to act on; total documentation size is
 * intentionally absent because most docs are loaded only on demand.
 */
paid_agent_growth: Array<AgentContextGrowth>, };

export type DriftCheckResponse = { template_update?: TemplateUpdate, audit_date: string | null, stale_sections: Array<DriftSection>, fresh_sections: Array<string>, total_sections: number,
/**
 * "Sources clean" badge, recomputed from the cited lines.
 */
sources_state: SourcesState, broken_citations: number,
/**
 * Paths the docs' prose names that are gone, which no citation covers
 * (KT-1168). Counted apart from `broken_citations`.
 */
missing_paths?: number,
/**
 * Template docs that still hold raw `{{PLACEHOLDERS}}` (KT-1203).
 */
placeholder_docs: Array<PlaceholderDoc>, };

/**
 * Whole-repository inputs that changed, distinct from paths (KT-2722).
 */
export type DriftScope = "head" | "tracked_files" | "source_tree";

export type DriftSection = { ai_file: string, audit_step: number, changed_sources: Array<string>, changed_scopes?: Array<DriftScope>,
/**
 * Gone paths the doc's prose names, none accepted yet (KT-1168).
 */
missing_paths: Array<VanishedPaths>, };

/**
 * The level in force for a room or a workflow, and where it comes from.
 */
export type EffectiveTrust = { level: TrustLevel,
/**
 * The scope whose setting won; `Instance` for the default too.
 */
source: TrustScope, source_id?: string,
/**
 * A human set it (false: the Standard default).
 */
explicit: boolean, };

/**
 * `POST /api/config/embed-origins`: origins to allow and to revoke, applied
 * together. Each one is normalized; an invalid one rejects the whole change.
 */
export type EmbedOriginsChange = { add: Array<string>, remove: Array<string>, };

/**
 * A dataset that has no value once the file is imported, and what fills it.
 */
export type EmptyImportedData = { page_id: string, page_title: string, dataset: string,
/**
 * None: the page itself, an agent or a person.
 */
filled_by: Array<DataFiller>, };

/**
 * One endpoint that keeps failing the same way, for the plugin's spec health.
 */
export type EndpointDrift = { plugin_slug: string, endpoint_path: string,
/**
 * The HTTP status it keeps returning — 404 reads as "declared but gone",
 * 422 as "the parameters in the spec are not the ones it wants".
 */
http_status: number, failures: number,
/**
 * Successes on the same endpoint over the window. Zero means the spec has
 * never been right about it; non-zero means it works SOMETIMES, so the
 * fault is in how it is being called rather than in its existence.
 */
successes: number, last_seen: string, };

/**
 * The presented secret never appears in a URL or a query string — a path is
 * logged by every proxy in the world, and a body is not.
 */
export type EnrolRequest = {
/**
 * The admin secret, or a live credential whose role is `human`.
 */
authority: string, role: GrantRole, label: string, };

/**
 * Carries the plaintext exactly once, in the response to the request that
 * created it. No route returns it a second time, and it is stored only as a
 * hash.
 */
export type EnrolResponse = { credential: HumanCredential, secret: string, };

/**
 * Who authorised an enrolment. There is deliberately no anonymous variant.
 */
export type EnrolledBy = "admin" | "human";

/**
 * One piece of evidence backing a claim. `kind` mirrors the citable source
 * types; `reference` is the resolvable ref (file:line / url / disc-id / cmd /
 * user:date); `quote` is the supporting excerpt (the NL premise the Gate-2
 * checker scores against).
 */
export type Evidence = { kind: string, ref: string, quote?: string | null, };

/**
 * Gate-1 verdict for one evidence row (rendered per-row in the validation modal).
 */
export type EvidenceCheck = { reference: string, status: string, fabricated: boolean,
/**
 * A source inside the project docs: human-validated or AI-generated (KT-1079).
 */
doc_provenance?: SourceProvenance, };

/**
 * Why a point's evidence does not resolve (KT-2498): a code the interface
 * words; its `Display` is the English sentence kept in `note`.
 */
export type EvidenceFault = { "code": "no_evidence" } | { "code": "prose_only" } | { "code": "missing_step_output", reference: string, } | { "code": "outside_tree", path: string, } | { "code": "missing_file", path: string, } | { "code": "may_hold_secrets", path: string, } | { "code": "not_a_file", path: string, } | { "code": "too_large", path: string, } | { "code": "unreadable", path: string, } | { "code": "line_outside", path: string, line: number, lines: number, };

export type EvidenceKind = "citation" | "path_reference";

/**
 * What a run may be evidence for.
 */
export type EvidenceTarget = "task" | "review_finding";

/**
 * What the editors need to know about one command line.
 */
export type ExecLineCheck = {
/**
 * The unmodelled program that receives a value from the run, when the
 * line needs a human's approval to be saved (KT-1017).
 */
unmodelled_program: string | null,
/**
 * Every line the approval covers, as `phase: program` (`main: aws`,
 * `setup: terraform`, `stdin: duckdb`); empty when none needs it.
 */
covered: Array<string>, };

/**
 * A command line to check for the step editor and the Quick Exec form.
 */
export type ExecLineCheckRequest = { command: string, args?: Array<string>,
/**
 * The step's `exec_stdin` template, when it has one.
 */
stdin?: string | null,
/**
 * The step's setup line, which the same approval covers.
 */
setup_command?: string | null, setup_args?: Array<string>,
/**
 * An agent last wrote these lines: any value needs the approval.
 */
agent_written?: boolean,
/**
 * The step's pinned scripts (`exec_script_files` paths): a script shape
 * on one of them needs no approval.
 */
declared_scripts?: Array<string>,
/**
 * A saved Quick Exec's line (KT-2212): one an agent wrote waits for an
 * activation whatever its arguments, so the form offers it.
 */
quick_exec?: boolean, };

export type ExecResponse = { stdout: string, stderr: string, exit_code: number, };

/**
 * One repository file an Exec step runs (KT-918): its repository-relative
 * path and the approved content hash. An empty hash is pinned to the current
 * content when the workflow is saved.
 */
export type ExecScriptFile = { path: string, sha256: string, };

/**
 * Where a declared file stands against its approved hash.
 */
export type ExecScriptFileState = "approved" | "changed" | "pending" | "invalid";

export type ExecScriptFileStatus = { path: string, state: ExecScriptFileState, current_sha256?: string, error?: string, };

/**
 * `POST /api/workflows/exec-scripts/status`: the declared files of one step
 * checked against the home project's repository.
 */
export type ExecScriptStatusRequest = { project_id?: string, files: Array<ExecScriptFile>, };

/**
 * What one execution brought to the merged result.
 */
export type ExecutionContribution = {
/**
 * `main` or `shadow:<id>`.
 */
execution: string,
/**
 * Points it found that the merged result keeps and that no execution
 * before it in the list found.
 */
kept: number,
/**
 * Of those kept, the points only this execution found.
 */
unique: number,
/**
 * Points it found that another execution already brought.
 */
duplicate: number,
/**
 * Points it found that could not be verified and were not published.
 */
dropped_unverified: number, };

/**
 * Compact sidebar edge. The canonical relation already lives on
 * `task_executions`; this projection avoids overloading the workflow-run FK on
 * discussions or making clients fetch every execution detail separately.
 */
export type ExecutionDiscussionLink = { execution_id: string, orchestration_run_id: string, task_id: string, task_reference: string, task_title: string, parent_discussion_id: string, sub_discussion_id: string, status: TaskExecutionStatus, dispatch_job_id: string | null, };

/**
 * What the output of an execution holds, as the run view tells it.
 */
export type ExecutionHtml = "none" | "complete" | "cut_unclosed_fence" | "cut_no_closing_tag" | "cut_output";

/**
 * What one execution of a step loaded: what the comparison header sets side
 * by side to say what differs.
 */
export type ExecutionIdentity = { agent: string, model?: string, connection_id?: string,
/**
 * `qp-id@N` for a Quick Prompt version, `inline:<hash>` for a prompt
 * written in the step or the shadow.
 */
prompt: string,
/**
 * The skills the execution loads, versions pinned as `custom-x@3`.
 */
skills: Array<string>, };

/**
 * The parent-room member who can steer the run. The worker assignment is separate.
 */
export type ExecutionLead = { target: MessageTarget, generation: number, lease_until: string, };

/**
 * Durable decision produced by boot reconciliation. `Interrupted` remains the
 * visible execution status until this decision is applied, so merely opening
 * the database can never claim that a worker, review or Git mutation resumed.
 */
export type ExecutionRecoveryAction = "resume_provisioning" | "resume_worker" | "await_review" | "await_human" | "rebuild_candidate" | "run_validations" | "apply_fast_forward" | "idempotent_close" | "block_dirty_target" | "block_missing_workspace" | "block_missing_discussion" | "block_agent_unavailable";

export type ExecutionTimeoutKind = "activity" | "total_duration" | "review_wait" | "human_wait" | "queue_wait";

export type ExportAssetRequest = {
/**
 * `webp`, `png` or `jpeg`. Absent: the file as it is, unless a size is asked.
 */
format?: string | null,
/**
 * Pixels. With both, the picture fits inside; its proportions are kept.
 */
width?: number | null, height?: number | null,
/**
 * 1 to 100, 85 by default; WebP at 100 loses nothing.
 */
quality?: number | null,
/**
 * Absent: what the generation was asked.
 */
seamless?: boolean | null, };

/**
 * What an export carries of one dataset (KT-1820).
 */
export type ExportDataChoice = { page_id: string, dataset: string,
/**
 * Its values leave with the file.
 */
values: boolean,
/**
 * The objects of its format whose keys are data: the file names none of them.
 */
maps: Array<string>, };

/**
 * One masked value of an export, by its place: never the value.
 */
export type ExportKeepChoice = {
/**
 * What to send back to keep it; absent when it cannot be kept. It holds
 * for this place and this value only.
 */
id?: string,
/**
 * `workflow`, `workflow_step`, `quick_prompt`, `quick_api` or `quick_exec`.
 */
kind: string, resource_id: string, name: string,
/**
 * Dotted location, as in `RedactedField::field`.
 */
field: string,
/**
 * The number of the step, from 1, among the steps or the rollback steps.
 */
step?: number, rollback: boolean,
/**
 * The line, from 1, of a field that holds several.
 */
line?: number,
/**
 * Its rank, from 1, among the values the field holds, when there are several.
 */
occurrence?: number,
/**
 * The text of the masked line on each side of the value.
 */
before: string, after: string,
/**
 * The file masks the whole text that holds this value: keeping it writes
 * the rest too, as `ExportKeepOffer::opened` shows at this rank.
 */
opens?: number,
/**
 * `uncertain_bounds`, `too_large` or `not_text`: why it stays masked.
 */
refused?: string, };

/**
 * What an export offers to keep.
 */
export type ExportKeepOffer = { choices: Array<ExportKeepChoice>,
/**
 * The texts a choice opens, every value in them masked.
 */
opened: Array<string>,
/**
 * Masked values beyond the ones listed: they stay masked.
 */
not_listed: number,
/**
 * The entries asked for that are still offered.
 */
kept: Array<string>,
/**
 * Stands for this very content and `kept`: an export that keeps values
 * names it, and is refused once either changed.
 */
approval: string, };

/**
 * What an export offers to keep, and whether this Kronn can keep it at all.
 */
export type ExportKeepPreview = {
/**
 * The masked file these choices come from, as its download gives it.
 */
filename: string, content: string,
/**
 * Keeping a value takes the code of an authenticator.
 */
enrolled: boolean,
/**
 * KT-1820 — the datasets of the file, for the person to choose which leave with values.
 */
data: Array<ExportedData>, choices: Array<ExportKeepChoice>,
/**
 * The texts a choice opens, every value in them masked.
 */
opened: Array<string>,
/**
 * Masked values beyond the ones listed: they stay masked.
 */
not_listed: number,
/**
 * The entries asked for that are still offered.
 */
kept: Array<string>,
/**
 * Stands for this very content and `kept`: an export that keeps values
 * names it, and is refused once either changed.
 */
approval: string, };

/**
 * KT-2580 — the export a human reads before keeping some of its masked values.
 */
export type ExportKeepRequest = { kind: ExportedKind, id: string,
/**
 * The cited objects left out, as in the download.
 */
exclude?: Array<string>,
/**
 * The offered objects added, as in the download.
 */
include?: Array<string>,
/**
 * The entries of `ExportKeepOffer::choices` to keep.
 */
keep?: Array<string>, data?: Array<ExportDataChoice>, };

/**
 * One value a configuration-only export withheld.
 */
export type ExportPlaceholder = {
/**
 * The env key the placeholder names: the definition holds `${ENV.<key>}`.
 */
key: string,
/**
 * Where the value stood, e.g. `api_spec.base_url`.
 */
field: string,
/**
 * The plugin cannot work without it (a URL, a header, an argument…);
 * free text is optional.
 */
required: boolean,
/**
 * What may be shown of the withheld value: a URL's origin, nothing else.
 */
hint: string | null, value_type: ExportValueType, };

export type ExportPluginBundleRequest = { config_ids: Array<string>, include_values?: boolean, passphrase?: string | null, confirmation?: string | null, };

/**
 * The JSON type of a withheld value, so the typed value goes back as one.
 */
export type ExportValueType = "text" | "number" | "boolean";

/**
 * A dataset of an export, as the file carries it.
 */
export type ExportedData = { page_id: string, page_title: string, dataset: string, kind: LivePageDatasetKind,
/**
 * Its format was declared; else Kronn read it from the values.
 */
declared: boolean, fields: Array<ExportedDataField>,
/**
 * Names the format shown.
 */
seen: string, filled: boolean, points: number, bytes: number,
/**
 * The file carries its values.
 */
values: boolean, };

export type ExportedDataField = {
/**
 * Its names joined by `/`, `*` for an item of a list or of a map; empty for the whole.
 */
path: string, types: Array<string>, map: boolean, };

export type ExportedGraph = { id: string, version: SavedGraph,
/**
 * A change that waited beside the version that ran.
 */
change?: SavedGraph, };

export type ExportedKind = "page" | "workflow" | "quick_prompt" | "quick_api" | "quick_exec";

/**
 * A named OpenAI-compatible API connection. This model persists only the
 * credential's slug; the value is an `ApiKey` kept in the encrypted
 * `stored_credentials` table, outside the residual cases listed in
 * TD-20260901-plaintext-connection-credentials.
 */
export type ExternalApiConnection = { id: string, display_name: string, mention_alias: string, endpoint: string | null, credential_slug: string, origin_preset: ExternalApiConnectionPreset, economy_model: string | null, default_model: string | null, reasoning_model: string | null, created_at: string, updated_at: string,
/**
 * Media generation slots. Modalities, NOT quality tiers: making them
 * ModelTier variants would let a text step select "tier Image".
 */
image_model?: string | null, video_model?: string | null,
/**
 * Override for providers serving media from another host than their chat
 * endpoint. Empty means "derive from `endpoint`".
 */
media_endpoint?: string | null,
/**
 * The model Decision steps call on this connection (KT-1366). A
 * capability like the media slots, not a quality tier.
 */
decision_model?: string | null,
/**
 * Operator switch for the Kronn tool executor on runs on this connection
 * (KT-1600). Tools are on by default: `None` and `Some(true)` attach
 * them, `Some(false)` withholds them, for a model that cannot take tool
 * calls.
 */
tools_enabled?: boolean | null, };

export type ExternalApiConnectionPreset = "lite_llm" | "nvidia" | "open_router" | "other";

/**
 * Extraction specification for an `ApiCall` step's JSON response.
 * Implements RFC 9535 JSONPath via the `serde_json_path` crate.
 */
export type ExtractSpec = {
/**
 * JSONPath expression, e.g. `$.issues[*].key` or `$.data.viewer.zones[0].zoneTag`.
 * Evaluated against the full response (after pagination concat if enabled).
 */
path: string,
/**
 * Default value when the path resolves to nothing. Keeps workflows
 * alive on empty results. Omit = `null`.
 */
fallback?: JsonValue | null,
/**
 * If true and the extraction returns `null` / empty array, the step
 * emits the `NO_RESULTS` signal (status stays `Success`) so `on_result`
 * conditions (Skip, Stop, Goto) can branch on "the API returned
 * nothing". 2026-06-10: default flipped to **true** — a silent empty
 * extraction was a recurring footgun (the step looked OK while
 * downstream `{{steps.X.data}}` was empty). Existing rows that
 * serialized `false` explicitly keep their behaviour (no migration);
 * only specs that omit the field (new / AI-generated) get the safer
 * default. Set `false` deliberately when an empty result is normal.
 */
fail_on_empty: boolean, };

/**
 * Gate-2 faithfulness verdict (`claim ⊨ evidence`). NULL when the checker is
 * `off`. Posture B: informative only — surfaced to the human, never auto-blocks.
 */
export type Faithfulness = "entailment" | "neutral" | "contradiction";

/**
 * What a fallback cannot give that the agent it replaces could: a stable code,
 * so the UI translates the warning instead of showing an English sentence.
 */
export type FallbackGap = "no_mcp_tools" | "no_write_access" | "no_image_input" | "capped_context";

/**
 * KT-1693 — a mode of an agent: the kind of work one model of it serves. The
 * three text modes are the quality tiers (`ModelTier`); decision, image and
 * video are capabilities, never tiers.
 */
export type FallbackMode = "eco" | "standard" | "advanced" | "decision" | "image" | "video";

/**
 * What Settings > Agents shows: every mode row that has a fallback, and who is
 * on cooldown.
 */
export type FallbackOverview = { chains: Array<ChainView>, cooldowns: Array<Cooldown>,
/**
 * KT-1706 — the rows of the named HTTP connections and the image and video rows of ComfyUI.
 */
media: Array<ConnectionChainView>, };

/**
 * How an agent is reached; shown as a badge on every fallback pill.
 */
export type FallbackTransport = "cli" | "http" | "local";

/**
 * Body of `POST /api/disc/fetch-file` (F8). A peer that received a
 * `FileAttached` announcement calls this to pull the binary of a context file
 * it doesn't have. Authenticated by `from_invite_code` naming a contact and a
 * proof made with its pairing secret (same trust model as `claim-by-token`).
 */
export type FetchFileRequest = { file_id: string, from_invite_code: string, };

export type FetchFileResponse = { found: boolean, filename: string | null, mime_type: string | null,
/**
 * Base64-encoded file bytes (None when not found). Base64 keeps the
 * transport a simple JSON envelope; the peer decodes + writes to disk.
 */
data_base64: string | null, };

/**
 * How a file changed, in a [`DeliveryManifestV1`].
 */
export type FileChangeKind = "added" | "modified" | "deleted";

/**
 * An agent's request for another project.
 */
export type FileScopeRequest = {
/**
 * The project's name or id.
 */
project: string, access: ScopeAccess, reason: string, };

/**
 * Where a finding stands. `Open` and `Unproven` are distinct on purpose: a
 * finding nobody has evidence for is not the same as one known to be live.
 */
export type FindingStatus = "open" | "fixed" | "dismissed" | "unproven";

/**
 * One flagged sentence: a short excerpt + the cue that tripped the heuristic.
 */
export type FlaggedSpan = {
/**
 * A char-bounded excerpt of the flagged sentence (≤ [`SPAN_EXCERPT_MAX_CHARS`]).
 */
text: string,
/**
 * The claim cue that matched (helps the user judge the flag + tune later).
 */
reason: string, };

/**
 * KT-2370 — a discussion a deleted contact was a member of, offered back to
 * the contact paired again under its invite code.
 */
export type FormerRoom = { discussion_id: string, title: string, };

/**
 * KT-2370 — the discussions offered back to one contact.
 */
export type FormerRooms = { contact_id: string, rooms: Array<FormerRoom>, };

/**
 * Why a final verdict cannot be issued yet.
 */
export type GateBlocker = { "kind": "nothing_was_checked" } | { "kind": "open_findings", count: number, } | { "kind": "unproven_findings", count: number, } | { "kind": "stale_evidence", finding_ids: Array<string>, } | { "kind": "settled_without_evidence", finding_ids: Array<string>, } | { "kind": "ci_not_green", state: CiState, };

export type GitBlameLine = { line_number: number, commit: string, author: string, author_time: number, };

export type GitBlameQuery = { path: string, };

export type GitBlameResponse = { path: string, lines: Array<GitBlameLine>, };

export type GitBranchRequest = { name: string, };

export type GitBranchResponse = { branch: string, };

export type GitBranchSummary = {
/**
 * Short ref name (`main`, `feature/foo` or `origin/main`).
 */
name: string,
/**
 * Full ref name, retained so the backend never has to reconstruct it.
 */
ref_name: string, commit: string, subject: string, author: string, committed_at: number, is_current: boolean, is_remote: boolean, upstream: string | null, ahead: number, behind: number, };

export type GitBranchesResponse = { current_branch: string, default_branch: string, branches: Array<GitBranchSummary>, commits: Array<GitGraphCommit>,
/**
 * True when more commits exist than the bounded graph returned here.
 */
truncated: boolean, };

/**
 * KT-67 — what an annotated line is actually about. `git blame` gives a hash
 * and an author; this is the story behind it.
 */
export type GitCommitDetail = { sha: string, short_sha: string, author_name: string, author_email: string,
/**
 * Unix seconds — the frontend already formats blame dates this way.
 */
author_time: number, committer_name: string, commit_time: number, subject: string,
/**
 * Body without the subject. Empty when the commit has a one-line message.
 */
body: string,
/**
 * Branches containing this commit, bounded — a commit near the root of a
 * busy repo is contained by hundreds, and nobody reads that list.
 */
branches: Array<string>,
/**
 * True when `branches` was cut, so the UI can say "and N more" honestly
 * instead of implying the list is complete.
 */
branches_truncated: boolean,
/**
 * Files touched, for scale. The diff itself stays out: this is a tooltip,
 * not a review surface, and a merge commit would dwarf the response.
 */
files_changed: number, };

/**
 * KT-75 — the commit's own patch, parent → commit. Not a comparison against
 * the current branch: the point is to read the change as it was made, whatever
 * happened to the file since.
 */
export type GitCommitPatch = { sha: string, short_sha: string, subject: string,
/**
 * Unified diff for every file in the commit. Empty for a commit that
 * touched nothing (an empty commit is legal).
 */
patch: string,
/**
 * True when the patch hit the byte cap. A merge or a vendored-tree import
 * runs to megabytes, and a viewer that silently stops mid-hunk reads as a
 * complete diff.
 */
truncated: boolean, files_changed: number,
/**
 * A root commit has no parent, so its patch is the whole file set added.
 * Worth saying out loud rather than letting the reader wonder.
 */
is_root: boolean, };

export type GitCommitQuery = {
/**
 * Commit-ish as reported by blame. Validated before reaching git.
 */
sha: string, };

export type GitCommitRequest = { files: Array<string>, message: string, amend?: boolean, sign?: boolean, };

export type GitCommitResponse = { hash: string, message: string, };

export type GitCommitSummary = { sha: string, short_sha: string, subject: string, author_name: string, author_time: number, };

export type GitDiffQuery = { path: string,
/**
 * When true, return the COMMITTED diff for this path (`<default>...HEAD`)
 * instead of the working-tree diff. Used by the GitPanel "committed on
 * branch" section, where the working tree is clean so a plain `git diff`
 * would be empty.
 */
committed?: boolean | null, };

export type GitDiffResponse = { path: string, diff: string, };

export type GitFileStatus = { path: string, status: string, staged: boolean, };

export type GitGraphCommit = { hash: string, short_hash: string, parents: Array<string>, refs: Array<string>, subject: string, author: string, committed_at: number, };

export type GitPushResponse = { success: boolean, message: string, };

export type GitStatusResponse = { branch: string, default_branch: string, is_default_branch: boolean, files: Array<GitFileStatus>,
/**
 * Files committed on this branch but not yet on default branch.
 * Empty when on the default branch or when no default branch resolves.
 * Lets the "Fichiers" panel surface the disc's cumulative work
 * (what would land in the next merge), not just the uncommitted slice.
 */
committed_files: Array<GitFileStatus>,
/**
 * Bounded page of commits attributable to the selected workspace/range,
 * newest first. Empty is an honest value: a Direct main checkout without
 * a declared baseline cannot be retroactively attributed to one discussion.
 */
commits: Array<GitCommitSummary>,
/**
 * Total number of attributable commits in the range, independently of
 * the bounded page returned in `commits`.
 */
commits_total: number,
/**
 * Zero-based offset of the bounded page returned in `commits`.
 */
commits_offset: number,
/**
 * True when at least one later page remains after `commits`.
 */
commits_truncated: boolean,
/**
 * Effective workspace provenance for discussion-scoped requests.
 */
workspace: GitWorkspaceProvenance | null,
/**
 * Human-readable explanation when no file/commit can be shown.
 */
empty_reason: string | null, ahead: number, behind: number, has_upstream: boolean,
/**
 * Tracking ref for the current branch (for example `origin/main`).
 */
upstream: string | null, provider: string,
/**
 * Browser-safe repository URL derived from `remote.origin.url`.
 * Credentials embedded in HTTPS remotes are deliberately stripped.
 */
remote_url: string | null,
/**
 * Provider-specific shortcut to the repository's PR/MR listing.
 */
pull_requests_url: string | null,
/**
 * Most recently created tag in the local Git object database.
 */
last_tag: string | null, pr_url: string | null,
/**
 * Lightweight source-language breakdown, enriched for project requests.
 * Discussion Git panels leave it empty.
 */
languages?: Array<ProjectLanguageStat>,
/**
 * Timestamp of the source-language scan. Absent on discussion Git panels.
 */
languages_checked_at: string | null,
/**
 * True when `languages` came from the bounded in-memory project cache.
 */
languages_cached: boolean, };

export type GitSwitchBranchRequest = { branch: string, };

export type GitWorkspaceProvenance = { workspace_id: string | null, ownership: string, state: string, path: string | null, branch: string, base_sha: string | null, head_sha: string | null, integrated_sha: string | null, task_execution_id: string | null, task_reference: string | null, };

/**
 * What a project persists: whether its agents receive a GitHub token, and from where.
 */
export type GithubConnectionMode = "not_connected" | "gh_login" | "stored_token";

/**
 * What the UI shows: the persisted mode plus whether the machine has a token.
 */
export type GithubConnectionState = "not_connected" | "available_but_off" | "connected_gh_login" | "connected_stored_token";

export type GithubMachineTokenSource = "environment" | "gh_cli";

/**
 * The scope a token actually has, as GitHub reported it.
 */
export type GithubScope = {
/**
 * False when GitHub could not be asked or did not say; `reason` explains.
 */
verified: boolean, token_kind: GithubTokenKind, login: string | null,
/**
 * OAuth scopes (`X-OAuth-Scopes`) of a classic or OAuth token.
 */
scopes: Array<string>,
/**
 * Repositories a fine-grained token can reach (`owner/name`).
 */
repositories: Array<string>, repositories_truncated: boolean,
/**
 * The token reaches every repository of the account (e.g. classic `repo`).
 */
broad: boolean, reason: string | null, checked_at: string, };

/**
 * Read from the token prefix only; GitHub documents these prefixes.
 */
export type GithubTokenKind = "classic" | "oauth" | "fine_grained" | "app" | "unknown";

export type GrantDiscussionProjectRequest = {
/**
 * The project to open; omitted with `all: true`.
 */
project_id?: string | null, all?: boolean,
/**
 * The general resources, for a room without a project; write only.
 */
general?: boolean, access: ScopeAccess,
/**
 * Required for every project in write: [`ALL_PROJECTS_WRITE_CONFIRMATION`];
 * for the general resources: [`GENERAL_WRITE_CONFIRMATION`].
 */
confirm?: string | null,
/**
 * The scope fingerprint the human's screen showed.
 */
expected_fingerprint?: string | null, };

/**
 * What a grant may do. Fixed at enrolment, never derived afterwards.
 */
export type GrantRole = "human" | "orchestrator";

/**
 * Everything that decides what runs. A person approves it whole.
 */
export type GraphDefinition = {
/**
 * Its own ComfyUI. Absent: the one of the settings.
 */
endpoint?: string, graph: Record<string, unknown>, inputs: Array<GraphInput>, outputs: Array<GraphOutput>,
/**
 * How long it may work, the wait in ComfyUI's queue not counted.
 */
timeout_secs: number, };

export type GraphDetail = { summary: GraphSummary,
/**
 * The version that runs.
 */
approved: SavedGraph | null,
/**
 * The one that waits.
 */
draft: SavedGraph | null, draft_by: string | null,
/**
 * What an approval is asked for: the draft, or the approved version at its new address.
 */
digest: string, };

export type GraphInput = {
/**
 * What a launch calls it: a-z, 0-9 and _.
 */
name: string,
/**
 * What a person reads.
 */
label: string, kind: GraphInputKind,
/**
 * Absent: the launch must give it (a seed is drawn).
 */
default?: string | number | boolean,
/**
 * A number outside is refused.
 */
min?: number, max?: number, choices?: Array<string>, targets: Array<GraphTarget>, };

export type GraphInputKind = "text" | "image" | "integer" | "number" | "boolean" | "choice" | "seed";

/**
 * What a server lacks to run a graph. No field: the node itself.
 */
export type GraphMissing = { node: string, class_type: string, field?: string, value?: string, };

export type GraphOutput = { name: string,
/**
 * The node that saves the file.
 */
node: string, kind: MediaModality,
/**
 * Made when the launch names no output.
 */
default: boolean, };

/**
 * One run ComfyUI remembers.
 */
export type GraphPastRun = { prompt_id: string, nodes: number,
/**
 * The kinds of the nodes that made its files.
 */
made_by: Array<string>, succeeded: boolean, at_ms: number | null, };

/**
 * What a job of a saved workflow runs with, fixed when it is accepted.
 */
export type GraphRun = {
/**
 * The approved version: another one approved meanwhile does not run in its place.
 */
digest: string,
/**
 * Where it runs, for as long as it runs.
 */
address: string, timeout_secs: number, inputs: Record<string, string | number | boolean>,
/**
 * In the declared order.
 */
outputs: Array<GraphOutput>, };

export type GraphState = "ready" | "draft" | "address_changed";

/**
 * The last success of the version that runs, where it runs.
 */
export type GraphSuccess = { at: string,
/**
 * How long the source worked. Absent: it did not say.
 */
took_ms?: number, };

/**
 * A saved workflow, as a list shows it.
 */
export type GraphSummary = { id: string,
/**
 * What `media_generate` takes as `model`.
 */
model: string, name: string, description: string, needs: string, state: GraphState,
/**
 * A change waits for a person's approval; the approved version still runs.
 */
has_draft: boolean, address: string, inputs: Array<GraphInput>, outputs: Array<GraphOutput>, updated_at: string,
/**
 * Absent: the version that runs never succeeded here.
 */
last_success?: GraphSuccess, };

/**
 * One field of one node that an input fills.
 */
export type GraphTarget = { node: string,
/**
 * The key as the graph writes it, dots included.
 */
field: string,
/**
 * Added to a seed: several samplers of one graph keep the gap between theirs.
 */
offset?: number,
/**
 * This node's own limits: a number outside is brought back to the nearest one.
 */
min?: number, max?: number, };

/**
 * Which guard tripped — surfaced verbatim in the SSE `GuardTriggered`
 * event so the frontend can render the right badge / toast / explainer.
 */
export type GuardKind = { "type": "Timeout" } | { "type": "MaxLlmCalls" } | { "type": "LoopDetection", step_name: string, };

export type HostRtk = { state: HostRtkState, version: string | null, };

export type HostRtkState = "older" | "matching" | "newer" | "missing" | "unknown";

export type HostScope = { "kind": "ClaudeUser" } | { "kind": "ClaudeLocal", "value": { project_path: string, } } | { "kind": "Gemini" } | { "kind": "Codex" } | { "kind": "Copilot" };

/**
 * How a config should be surfaced to the local CLIs (Claude Code, Gemini,
 * Codex, Copilot) when they run *outside* a Kronn-managed project.
 *
 * Separated from `is_global` (which is Kronn-internal: "applied across all
 * Kronn projects") because the two concepts answer different questions:
 * `is_global` decides Kronn project visibility; `host_sync` decides
 * whether Kronn writes the entry into `~/.claude.json` & friends.
 */
export type HostSyncMode = "None" | "GlobalOnly" | "MirrorAll";

/**
 * A day's HTTP costs captured by Kronn. A known zero and no price are distinct.
 * Recorded prices can be reported by the provider or calculated by price_reply.
 */
export type HttpUsageDay = { day: string, provider: string, cost_usd: number | null,
/**
 * Calls that spent something, or answered, without a price.
 */
unpriced: number, calls: number,
/**
 * Calls that failed before reporting any usage: not a missing price.
 */
failed_without_usage: number,
/**
 * Tokens of the calls that reported them; `None` when none did.
 */
tokens: number | null, };

/**
 * A citation inside a human-owned section, listed for its owner: Kronn may
 * correct it, and its owner then reconfirms the doc.
 */
export type HumanCitationTodo = { section: string, citation: CitationStatus, };

/**
 * A credential as the UI may see it. No hash, no plaintext — a list of these
 * is safe to return.
 */
export type HumanCredential = { id: string, label: string, role: GrantRole, enrolled_by: EnrolledBy, created_at: string, revoked_at: string | null, revoked_reason: string | null, };

export type ImportBundlePreview = { bundle_id: string, already_imported: boolean, includes_values: boolean,
/**
 * The file was a single-plugin JSON from the old per-plugin export.
 */
legacy: boolean, plugins: Array<ImportPreviewPlugin>, };

/**
 * The workflow or the Artifact of this Kronn an import is of (KT-2202).
 */
export type ImportCopy = { id: string, name: string, status: ProjectRepositoryResourceStatus,
/**
 * Updating it replaces something: the person confirms first.
 */
to_confirm: boolean,
/**
 * Sent back to update it: void once it, or the one an import finds, is another.
 */
seen: string,
/**
 * Where the copy comes from when it is not where this export does: the path of a
 * repository bundle, empty for a file.
 */
other_origin?: string,
/**
 * The export at this path is now of another one.
 */
other_identity: boolean,
/**
 * The copies made beside it that changed here: an update replaces them too.
 */
changed_children: Array<string>,
/**
 * What an import made beside it and the export no longer holds (#953).
 */
dropped: Array<ImportDropped>, };

export type ImportDiscussionReport = { discussion_id: string, source_discussion_id: string, already_imported: boolean, imported_messages: number, imported_attachments: number, imported_revision_events: number, imported_tasks: number, imported_task_events: number, warnings: Array<string>, conflicts: Array<string>, };

export type ImportDiscussionRequest = { content: string, project_id?: string | null, };

/**
 * A copy its export no longer holds. An update disables it; only a person deletes it.
 */
export type ImportDropped = { kind: ArtifactResourceKind, id: string, name: string, };

export type ImportPluginBundleReport = { bundle_id: string, already_imported: boolean, imported_config_ids: Array<string>,
/**
 * Human-readable rows for the post-import scope assignment UI. Kept in
 * addition to `imported_config_ids` for backwards API compatibility.
 */
imported_configs: Array<ImportedPluginConfig>, skipped_plugins: number, includes_values: boolean, warnings: Array<string>, conflicts: Array<string>, };

export type ImportPluginBundleRequest = { content: string, passphrase?: string | null,
/**
 * Source config ids whose bundled custom arguments the importer accepted.
 * They replace the plugin's whole command line, so every other plugin's
 * arguments are dropped.
 */
accept_args_for?: Array<string>,
/**
 * Values the importer typed for the placeholders of a configuration-only
 * bundle, by source config id then placeholder key (KT-1040).
 */
placeholder_values?: Record<string, Record<string, string>>, };

/**
 * One plugin as the import would treat it, before anything is written.
 */
export type ImportPreviewPlugin = { source_config_id: string, label: string, server_name: string,
/**
 * The command line the plugin runs today (catalogue), for stdio plugins.
 */
usual_args: Array<string> | null,
/**
 * The bundle's proposed command line, secret-looking parts masked.
 */
proposed_args: Array<string> | null, args_differ: boolean, importable: boolean, issue: string | null,
/**
 * Base URL of a custom API-only plugin; only its origin when the rest is withheld.
 */
base_url: string | null,
/**
 * Names of the headers a custom API plugin sends on every call; never their values.
 */
default_header_names: Array<string>,
/**
 * Values a configuration-only export withheld, for the importer to fill.
 */
placeholders: Array<ExportPlaceholder>, };

export type ImportProjectRepositoryResourceRequest = { kind: ProjectRepositoryResourceKind, slug: string,
/**
 * Replace the Kronn copy even when it holds edits the repository does
 * not have. Without it such an import is refused.
 */
overwrite_kronn_changes?: boolean, };

/**
 * 0.6.0 — payload for `POST /api/quick-apis/import`. Mirrors the QP shape.
 */
export type ImportQuickApiRequest = { content: string, project_id?: string | null, };

export type ImportQuickExecRequest = { content: string, project_id?: string | null, };

/**
 * 0.7.0 UX pass — payload for `POST /api/quick-prompts/import`.
 */
export type ImportQuickPromptRequest = { content: string, project_id?: string | null, };

export type ImportResult = { warnings: Array<string>, invalid_paths: Array<string>,
/**
 * Artifacts the archive added.
 */
artifacts_added: number,
/**
 * Titles of those already here, left as they are.
 */
artifacts_kept: Array<string>, };

/**
 * 0.7.0 UX pass — payload for `POST /api/workflows/import`.
 * `content` is the raw JSON of a `WorkflowExportEnvelope` (string
 * rather than nested object so the frontend can `JSON.parse` once
 * from the dropped file and pass it through). `project_id` is the
 * importer's project to attach the workflow to — `None` keeps it
 * unattached (the user picks a project later via the wizard).
 */
export type ImportWorkflowRequest = { content: string, project_id?: string | null,
/**
 * How each bundled skill in conflict is settled (KT-1446); a conflict
 * without a choice gets a copy.
 */
skill_choices?: Array<SkillImportChoice>,
/**
 * The local connection chosen for each missing one (KT-2203). A missing
 * connection without a choice keeps the legacy rebind.
 */
connection_choices?: Array<ConnectionImportChoice>,
/**
 * KT-2206 — leaves the ids pasted in scripts and prompts as they are:
 * a clone keeps calling the originals.
 */
keep_pasted?: boolean,
/**
 * KT-2202 — the repository bundle this content was read from.
 */
bundle_origin?: RepositoryBundleOrigin,
/**
 * KT-2202 — rewrites the copy this Kronn already has of the workflow, known by
 * the identity its export carries, under its id, instead of adding a new one.
 */
update_copy?: BundleCopyUpdate,
/**
 * KT-1820 — with `update_copy`: the values already here stay without a choice.
 */
data_choices?: Array<DataImportChoice>,
/**
 * With `update_copy`: `existing_copy.seen` of the preview, so what is replaced is what was
 * shown.
 */
update_seen?: string, };

/**
 * `required: false` is the explicit "none" the contract asks for, so an
 * omitted action and a deliberate absence of action cannot be confused.
 * Validation refuses a half-filled action in either direction.
 */
export type ImportantAction = { required: boolean, action?: string | null, owner?: string | null, due?: string | null, };

/**
 * Who may publish. There is deliberately no worker variant: a worker cannot
 * name itself here, so the refusal does not depend on the API layer being
 * asked politely.
 *
 * `Human` is never resolved from a CLI session — see
 * [`ImportantPublisher::Human`] and its one call site.
 */
export type ImportantAuthorKind = "orchestrator" | "human";

/**
 * The closed set. A category is part of the contract, so a new one is a
 * deliberate migration, never a free-text label.
 */
export type ImportantCategory = "information" | "decision" | "scope_change" | "dod_waiver" | "blocking_alert" | "human_action_required" | "accepted_delivery";

/**
 * What one message's fences produced. Counts are reported back so a refused
 * publisher learns it was refused instead of assuming it succeeded.
 */
export type ImportantIngest = { published: number, deduplicated: number, refused_worker: number,
/**
 * The caller proved nothing: no credential, or one that no longer
 * authenticates. Counted apart from a known worker so an out-of-date
 * bridge can be told to reload instead of being called an impostor.
 */
refused_unverified: number, invalid: number,
/**
 * Fences past the first in one message. One card is one message, so the
 * extras are refused rather than silently collapsed by the unique index.
 */
refused_extra: number,
/**
 * What the caller should DO about a refusal. Present only when there is
 * something actionable — an out-of-date bridge is the common cause of an
 * unverified refusal, and "reload the MCP" is more useful than silence.
 */
hint?: string, };

/**
 * A persisted card, as read back.
 */
export type ImportantMessage = { id: string, discussion_id: string, message_id: string, category: ImportantCategory, schema_version: number, dedup_key: string, title: string, highlight: string, context: string | null, impact: string, action_required: ImportantAction, references: ImportantReferences, author_kind: ImportantAuthorKind, author_label: string, source_kind: string | null, source_id: string | null, created_at: string,
/**
 * Transcript position, so the filter and previous/next agree with the list.
 */
sort_order: number, };

export type ImportantMessageList = { items: Array<ImportantMessage>,
/**
 * How many `items` came back — the filtered count.
 */
total: number,
/**
 * Every card in the discussion, filter or no filter. The counter chip
 * reads this one, so it does not drop while a category is selected.
 */
total_all: number, };

export type ImportantQuery = {
/**
 * One closed category, or absent for every card.
 */
category?: string | null, };

/**
 * Objects the card points at. Every field is optional because a card may
 * legitimately predate the object it will later concern.
 */
export type ImportantReferences = { task_ref?: string | null, dod_id?: string | null, execution_id?: string | null, agent?: string | null, commit?: string | null, artifact?: string | null, };

/**
 * The bounded template a publisher submits.
 *
 * `deny_unknown_fields` is what keeps `author`, `created_at` and
 * `schema_version` server-owned: a payload that tries to carry them fails to
 * parse instead of being silently trusted.
 */
export type ImportantSpec = { version: number, category: ImportantCategory,
/**
 * Stable identity of the reported fact. Replays collapse onto it.
 */
dedup_key: string, title: string,
/**
 * The one line that must survive being read at a glance.
 */
highlight: string, context?: string | null, impact: string, action_required: ImportantAction, references: ImportantReferences, };

/**
 * A dataset with values both here and in the file.
 */
export type ImportedData = { page_id: string, page_title: string, dataset: string, kind: LivePageDatasetKind,
/**
 * The ways to merge both; none when nothing tells their records apart.
 */
merges: Array<DataMerge>,
/**
 * Names the values here.
 */
seen: string, };

export type ImportedPluginConfig = { config_id: string, server_id: string, label: string, server_name: string,
/**
 * The bundle's config this one was imported from: a replay finds it by
 * this, whatever name it got here (KT-2355). Absent from older reports.
 */
source_config_id?: string, };

/**
 * A discussion's in-app tokens with the cache told apart from the real input.
 *
 * Covers only the replies that reported their counters: `messages` says how
 * many, so a reader can compare it with the reply count beside it instead of
 * assuming these figures are the whole total.
 */
export type InAppTokenBreakdown = {
/**
 * Replies counted in the figures below.
 */
messages: number,
/**
 * Input that was neither served from cache nor written to it.
 */
input_tokens: number,
/**
 * Input served from the prompt cache. Reported by every reply counted.
 */
cache_read_tokens: number,
/**
 * Sum over the replies that reported a cache write only; `None` when none did.
 */
cache_write_tokens: number | null, output_tokens: number, };

/**
 * Durable snapshot of the text already emitted by an in-flight agent.
 *
 * It lives on `DiscussionDetail` rather than in `messages`: until completion
 * (or boot recovery) this is a checkpoint, not a second transcript row.
 */
export type InFlightAgentResponse = { message_id: string, content: string, started_at?: string | null, agent_type?: AgentType | null, model?: string | null, trigger_message_id?: string | null, connection_id?: string | null, dispatch?: ActiveAgentDispatch | null, };

/**
 * A fallback reached through another agent's row: it is not set here but on
 * `source`'s card (« set on <agent>'s card »).
 */
export type InheritedView = { source: AgentType, link: LinkView, };

export type InspectGraph = {
/**
 * A graph in ComfyUI's API format.
 */
graph?: Record<string, unknown>,
/**
 * Or a run ComfyUI still has in its history.
 */
prompt_id?: string,
/**
 * Or a saved one, checked again.
 */
id?: string, endpoint?: string, };

export type InspectedGraph = { graph: Record<string, unknown>, address: string,
/**
 * What it seems to take and make, to correct before saving.
 */
inputs: Array<GraphInput>, outputs: Array<GraphOutput>, missing: Array<GraphMissing>,
/**
 * Why the server could not be asked; `missing` then says nothing.
 */
unreachable?: string, };

export type InstructionFile = { path: string,
/**
 * `None` when the file could not be read. NOT 0 — an unreadable file is not
 * an empty one, and its cost is unknown rather than absent.
 */
bytes: number | null, agents: Array<string>, sections: Array<Section>,
/**
 * Markdown link targets that do not exist on disk.
 */
broken_links: Array<string>,
/**
 * Files this one tells the reader to load.
 */
redirects_to: Array<string>, };

/**
 * Only one strategy in V1 (ADR §4). Kept as an enum so KT-320+ can add variants
 * without a schema migration on the discriminator.
 */
export type IntegrationStrategy = "two_phase_ff_only";

/**
 * Who holds the integration target branch (KT-1688).
 */
export type IntegrationTargetState = "kronn_worktree" | "not_checked_out" | "owner_checkout" | "foreign_worktree" | "unresolved";

/**
 * A `kronn-question` fence that no card could be recorded from.
 */
export type InvalidCard = {
/**
 * The fence's `key`, when it could still be read.
 */
key?: string, reason: string, };

/**
 * Wire shape returned by the invite endpoint. The frontend displays
 * `instruction_text` directly in the copy-paste modal — the wording
 * lives server-side so we can tweak it (i18n, channel, etc.) without
 * shipping a frontend release.
 */
export type InviteResponse = { token: string, disc_id: string, expires_at: string, ttl_seconds: number,
/**
 * Handoff to paste into the invited agent's terminal. This is the FIRST
 * thing that agent reads — before `disc_join` even answers — so it carries
 * the working contract, not just the token.
 */
instruction_text: string,
/**
 * Token-only form, for a human who just wants the bare call (KT-52).
 */
instruction_text_minimal: string, };

/**
 * Metadata returned by `create_invite_token`. The plain `token` field
 * is the ONLY place the plaintext value ever lives outside the agent
 * that's about to consume it — never logged, never persisted.
 */
export type InviteTokenIssued = { token: string, disc_id: string, expires_at: string, };

/**
 * One invite-token row, hash-only. Returned by audit-style queries
 * (who joined via which invite). Never carries plaintext.
 */
export type InviteTokenRecord = { id: number, disc_id: string, created_at: string, expires_at: string, used_at: string | null, used_by_session_id: number | null, };

export type IssueProofRequest = { grant: string, discussion_id: string,
/**
 * The exact message body about to be posted. Hashed here, so the proof
 * cannot be issued for one card and spent on another.
 */
content: string, };

/**
 * Result of an atomic invite-token consumption + session creation.
 * Used by the `POST /api/discussions/peer-join` endpoint that
 * the `disc_join` MCP tool calls.
 */
export type JoinViaTokenResult = { disc_id: string, session_pk: number,
/**
 * Plain resume credential, returned once. Only its SHA-256 hash is stored.
 */
resume_token: string, };

export type JsonValue = number | string | boolean | Array<JsonValue> | { [key in string]: JsonValue } | null;

export type KeepRevisionsRequest = {
/**
 * Zero keeps them all. `null`, for one Artifact, follows the setting.
 */
kept?: number | null,
/**
 * `removable.seen`, as it was shown: refused when something else would go.
 */
seen?: string, };

/**
 * A value the file holds in clear because its owner kept it, by its place.
 */
export type KeptField = { kind: string, resource_id: string, name: string, field: string,
/**
 * The number of the step, from 1, among the steps or the rollback steps.
 */
step?: number, rollback: boolean, line?: number,
/**
 * Its rank, from 1, among the values the field holds, when there are several.
 */
occurrence?: number, };

/**
 * A run its deletion left in place, and why (KT-1197).
 */
export type KeptRun = { run_id: string, reason: string, };

export type KronnOwnership = { "type": "NotManaged" } | { "type": "ManagedByMarker", "config_id": string } | { "type": "ManagedByHash", "config_id": string };

export type KronnWrite = { writer: DocWriter, at: string, };

/**
 * A gitignored path the project's tracked code mentions: a likely seed.
 */
export type LaneSeedCandidate = {
/**
 * Repository-relative, `/` separated, no trailing slash.
 */
path: string,
/**
 * Size on disk; `None` when the directory is too large to measure.
 */
size_bytes: number | null,
/**
 * Why it is suggested.
 */
reason: string, };

/**
 * What the last task worktree seeding did with one path.
 */
export type LaneSeedReport = { path: string,
/**
 * `seeded`, `up_to_date` or `skipped`.
 */
outcome: string,
/**
 * Why a path was skipped, or what a seeded one left out.
 */
detail?: string, };

/**
 * A declared seed that is, or holds, something that looks like a secret.
 */
export type LaneSeedSecretFinding = {
/**
 * The declared seed.
 */
path: string,
/**
 * What looks secret, relative to the repository: the seed itself when its
 * own path does, else the files and directories found under it.
 */
files: Array<string>,
/**
 * More were found than `files` lists.
 */
truncated: boolean,
/**
 * Some of these files are not confirmed by a human: the seed is not copied
 * into task worktrees until they are.
 */
held: boolean, };

/**
 * The latest seeding of a task worktree of this project.
 */
export type LaneSeedsLastRun = { execution_id: string, at: string, seeds: Array<LaneSeedReport>, };

/**
 * Where the seeds a project is seeded with come from. The `[lane_seeds]` table
 * of `kronn/project.toml` is not a source: it reaches the repository through a
 * pull request, not through the human gate, so it is only *proposed* in the
 * settings and takes effect once a human adopts it there (which declares it in
 * Kronn).
 */
export type LaneSeedsSource = "project" | "adopted" | "none";

/**
 * KT-1742 — how a worker lane is warmed: its compiler environment, whether the
 * seed it is cloned from is aligned with that environment, the command that
 * builds it, and the time that build may take.
 *
 * Set once globally (`[workers.lane_warm]`, Settings > Workers) and optionally
 * per project (`ProjectWorkspace::lane_warm`, stored with the project). A field
 * left `None` inherits: the project from the global entry, the global entry
 * from what Kronn detects in the repository. Nothing here is specific to one
 * language or repository.
 */
export type LaneWarmConfig = {
/**
 * Build the seed (the project's own main-checkout target) once with the
 * lane's compiler environment, so a lane cloned from it reuses it. Default:
 * on.
 */
seed_alignment?: boolean,
/**
 * The environment the lane's builds run with for the C compiler, one
 * `NAME=value` per entry. `None` = detected (on macOS, the target-scoped
 * `CFLAGS_<triple>=-save-temps=obj` when the project builds C through the
 * `cc` crate, nothing otherwise); an empty list = none at all.
 */
compiler_env?: Array<string>,
/**
 * A shell command that replaces the detected first build (run in the
 * worktree root, same bound, same event). The way to warm a project that is
 * not a Cargo one: `composer install`, `npm ci`. `None` = detected.
 */
first_build_command?: string,
/**
 * The first build's time limit, in minutes. `None` = 60.
 */
first_build_timeout_min?: number,
/**
 * Which Rust workspace roots of the project to warm, as directories
 * relative to the repository (`.` for the root itself). `None` = every root
 * found from the manifests. A project's own setting only: the global entry
 * cannot name directories of a repository it does not know.
 */
rust_roots?: Array<string>,
/**
 * KT-1747 — the dependency directories a lane layers read-only from the main
 * checkout (`node_modules`, `vendor`, `Pods`, … at any depth), as
 * directories relative to the repository. `None` = the ones detected from
 * the manifests; a list = exactly those; an empty list = none. A project's
 * own setting only, like `rust_roots`.
 */
dependency_dirs?: Array<string>,
/**
 * KT-1751 — the executables this project's validations may run beyond
 * Kronn's own allowlist: a bare name (`composer`, `go`, `pytest`) or a
 * repository-relative path (`vendor/bin/phpunit`). The human's decision for
 * one project, set in its workspace settings: no agent tool writes it and the
 * global entry is not read for it. A shell is never accepted.
 */
validation_executables?: Array<string>,
/**
 * KT-2129 — the longest, in seconds, one validation or Exec command of this
 * project may run; unset follows Settings > Workers. A project's own
 * setting: the global value lives in `WorkersConfig`.
 */
validation_max_timeout_secs?: number, };

export type LaunchAuditRequest = { agent: AgentType,
/**
 * The exact model to run on, instead of the tier's (KT-2753).
 */
model?: string,
/**
 * KT-980 — the named external API connection an HTTP agent uses. Required
 * for a `Custom` agent; for LiteLLM or NVIDIA it picks one of several.
 */
connection_id?: string,
/**
 * Model capability selected by the shared agent picker. Missing values
 * keep the historical audit behaviour (Reasoning).
 */
tier?: ModelTier | null,
/**
 * 0.8.2 — Specialized audit type. Omitted/null defaults to `Full`
 * for backwards-compat (the only kind the UI knows about pre-0.8.2).
 */
kind?: AuditKind | null,
/**
 * 0.8.2 — Caller-provided free-form prompt; only honored when
 * `kind == AuditKind::Custom`. Ignored otherwise.
 */
custom_prompt?: string | null,
/**
 * Resume an interrupted run. The server loads this `audit_runs` row,
 * verifies it belongs to the project and is `Interrupted`, then derives
 * BOTH the kind and the checkpoint (`last_completed_step`) from the row
 * — `kind`/`custom_prompt` above are ignored when this is set. This
 * makes resume impossible to misuse: no client-supplied step count to
 * oversize, and no way to graft a checkpoint onto the wrong pipeline.
 */
resume_run_id?: string | null,
/**
 * KT-1131 — with `resume_run_id`: retry only these 1-based failed steps.
 * The run's other failed steps stay failed, unrun. Absent = every one.
 */
retry_steps?: Array<number>,
/**
 * KT-1211 (M6) — with `resume_run_id`: also redo these 1-based steps the
 * run inherited as done, because the sources moved since they ran.
 */
redo_steps?: Array<number>,
/**
 * KT-1169 — a launch without `resume_run_id` is refused while the
 * project's latest run can be resumed, unless this explicit choice says
 * to run the whole audit again.
 */
fresh?: boolean,
/**
 * KT-1324 — a launch first stops the agents the project's previous runs
 * left and settles their unfinished steps. When Kronn cannot read the
 * process table (a restricted `/proc`) it cannot tell that none is still
 * running and refuses; this is the human's word that none is, and the
 * steps are settled without the check. It never overrides a process Kronn
 * saw and could not stop: that one is stopped by hand.
 */
accept_unverified_agents?: boolean, };

export type LaunchDiscussionActionRequest = { variables?: Record<string, string>,
/**
 * A workflow action's agents for some Agent steps, this launch only (KT-1025).
 */
step_agents?: { [key in string]: StepAgentOverride }, };

export type LaunchLivePageActionRequest = { variables?: Record<string, string>,
/**
 * Row/card SELECTOR for `dynamic_binding` fields, keyed by variable
 * name — never a resolved value. For example the clicked collection
 * item's key-field value. The real field value is always looked up
 * server-side from the live dataset/page row (`resolve_dynamic_binding`)
 * — a caller can choose which existing row to bind to, never inject an
 * arbitrary resolved value.
 */
bindings?: Record<string, string>,
/**
 * A workflow action's agents for some Agent steps, this launch only (KT-1025).
 */
step_agents?: { [key in string]: StepAgentOverride },
/**
 * Launch without a card, under the action's human approval (KT-1029).
 * Refused unless that approval matches the action as it stands.
 */
trusted?: boolean,
/**
 * The approval this launch is under, when its card has just given it: another one,
 * given meanwhile, is not what the person agreed to (KT-2774).
 */
approval_id?: string, };

/**
 * The versioned, backward-compatible wire response for a single-task launch —
 * the V1 contract KT-318's endpoint will return (no endpoint is wired in
 * KT-317). `schema_version` lets a consumer branch on the orchestration schema;
 * new fields are added later with `#[serde(default)]`. Built from the internal
 * `LaunchOutcome`. Serde/typegen tested here so KT-318 can expose it unchanged.
 */
export type LaunchTaskExecutionResponseV1 = {
/**
 * Always [`ORCHESTRATION_SCHEMA_VERSION`]; pins the response contract.
 */
schema_version: number, run: OrchestrationRun, execution: TaskExecution,
/**
 * `true` when an idempotency-key match returned the existing execution.
 */
deduplicated: boolean, };

/**
 * A continual-learning candidate (table `learnings`).
 */
export type Learning = { id: string, claim: string, evidence: Array<Evidence>, kind: LearningKind, status: LearningStatus, scope?: LearningScope | null, confidence?: number | null, faithfulness?: Faithfulness | null, discussion_id?: string | null, project_id?: string | null, source_agent?: string | null, promoted_target?: string | null, created_at: string, last_validated_at?: string | null, validated_by?: string | null, };

/**
 * Type of a learning. Bound to anti-hallu `SourceKind` at the gate
 * (spec §5): `fact` needs a Verified file/url, `preference` a dated user
 * confirmation, `inference` is Unchecked → never auto-extracted to a truth
 * file without double validation.
 */
export type LearningKind = "fact" | "preference" | "inference";

export type LearningProposeRequest = { claim: string, evidence: Array<Evidence>, kind: LearningKind, discussion_id?: string | null, project_id?: string | null, source_agent?: string | null, confidence?: number | null, };

/**
 * One row of `learning_rejections` — the anti-repetition counter keyed by
 * claim hash. Exported/imported with the DB (passe D: losing it reset the
 * auto-reject threshold after a migration).
 */
export type LearningRejection = { claim_hash: string, reason: string, count: number, last_at: string, };

/**
 * Where a validated learning is routed (spec §7). `User` → `~/.kronn/
 * user-context/learnings.md`; `Project` → `docs/learnings.md`. NULL until the
 * scope router runs at validation time.
 */
export type LearningScope = "user" | "project";

/**
 * Lifecycle of a learning candidate.
 */
export type LearningStatus = "pending" | "validated" | "rejected" | "stale" | "promoted" | "promoting";

/**
 * KT-1971 — a granted project a Claude Code launch leaves closed: its id for
 * matching (two projects may share a name), its name for display.
 */
export type LeftOutProject = { project_id: string, name: string, };

/**
 * Where a finished generation is in the library, or why it is not there.
 */
export type LibraryPlace = { id?: string,
/**
 * Its file stays in the discussion and can be added again.
 */
error?: string, };

/**
 * POST /api/trust/quick-exec-blocks/lift — a human lifts one block.
 */
export type LiftQuickExecBinaryBlockRequest = { project_id: string, binary: string,
/**
 * The human's explicit confirmation of the lift (the dialog's click):
 * required, as a raise's `acknowledged_risks` is.
 */
confirmed?: boolean,
/**
 * The authenticator code, when one is enrolled (or the `X-Kronn-Confirm`
 * header).
 */
proof?: string, };

export type LinkLivePageDiscussionRequest = { discussion_id: string, relation?: LivePageDiscussionRelation | null, };

export type LinkMcpConfigRequest = { project_ids: Array<string>, };

export type LinkPlanningDiscussionRequest = { discussion_id: string, placement?: PlanningPlacement, is_primary?: boolean, position?: number | null, actor?: PlanningActor, };

/**
 * One fallback as the Settings card shows it.
 */
export type LinkView = { agent: AgentType, model?: string,
/**
 * The mode of the model it runs on.
 */
mode: FallbackMode, transport: FallbackTransport,
/**
 * What a turn could need that this link cannot give, as warnings.
 */
gaps: Array<FallbackGap>, };

/**
 * A companion repository linked to a project. The `location` is
 * either a filesystem path (preferred — gives the agent direct
 * read access) or a URL (GitHub/GitLab — the agent still gets it
 * in context as a pointer to fetch on demand). The `kind` is just
 * a UI hint for the icon + grouping; it doesn't change runtime
 * behavior.
 */
export type LinkedRepo = { id: string, name: string,
/**
 * Bucket for UI grouping + icon: `"api"` | `"iac"` | `"design"`
 * | `"shared-lib"` | `"docs"` | `"other"`. Stored as String for
 * forward-compat (new kinds don't break rows already in DB).
 */
kind: string,
/**
 * Filesystem path (`/home/user/repos/my-api`) OR URL
 * (`https://github.com/org/my-api`). The agent decides what to
 * do with it based on the format.
 */
location: string,
/**
 * One-line explanation of why this repo is linked. Shown to
 * agents in the prompt prelude so they know when to consult
 * each link (e.g. "GraphQL schema lives here" vs "frontend
 * design tokens").
 */
description?: string, };

/**
 * The context entry point Kronn found in a linked repository.
 */
export type LinkedRepoAiDoc = "agents_md" | "legacy_ai_index" | "readme_only" | "no_ai_doc" | "remote" | "missing";

/**
 * 0.8.6 (#27) — One row in the linked-repos picker. Surfaces the
 * minimum needed for autocomplete : project id (for stable React
 * keys), human name, path, and a `proximity_hint` (`'same-parent'` |
 * `'other'`) so the UI can render a "Companion projects" group at
 * the top of the dropdown vs an "Other projects" group at the bottom.
 */
export type LinkedRepoCandidate = { id: string, name: string, path: string, proximity_hint: string, };

export type LinkedRepoDocStatus = { id: string, ai_doc: LinkedRepoAiDoc,
/**
 * Path of the entry point relative to the repository, when there is one.
 */
doc_path: string | null, };

/**
 * The lint result attached to an agent message.
 *
 * Two independent signals:
 * - `unsourced_count` / `flagged_spans` — **niveau 0**, the cheap prose
 *   heuristic (low confidence, lenient, may have false positives).
 * - `sources` / `fabricated_count` — **niveau 1**, mechanical verification of
 *   every `[src: …]` the agent emitted (high confidence, ungameable).
 */
export type LintReport = { unsourced_count: number, flagged_spans: Array<FlaggedSpan>, sources: Array<SourceCheck>, fabricated_count: number,
/**
 * **Niveau 1.5 soft signal.** Natural inline anchors (backticked
 * `path:line`) the agent emitted that did NOT resolve. Distinct from
 * `fabricated_count` (which is reserved for formal `[src:]` markers that
 * failed — high confidence): an inline anchor that doesn't resolve is
 * honestly "couldn't verify" (typo? cross-repo? wrong line?), surfaced as
 * a soft amber pill, NOT a red "fabricated" one.
 */
unverified_count: number,
/**
 * KT-1401 — `kronn-question` fences of the message that Kronn could not
 * turn into an arbitration card, each with the reason. Set when the
 * message is stored, so the author is told instead of leaving a card the
 * human sees but cannot answer.
 */
invalid_cards?: Array<InvalidCard>, };

export type ListRequest = { authority: string, };

export type LiteLlmHealthResponse = {
/**
 * "online", "offline", "not_installed", "unreachable"
 */
status: string, endpoint: string, models_count: number,
/**
 * User-facing explanation when status != "online".
 */
hint: string | null,
/**
 * Whether an endpoint has ever been saved. Distinguishes "never set up"
 * from "set up but currently down", which are different cards.
 */
configured: boolean, };

export type LiteLlmModel = {
/**
 * The id the proxy answers to — what goes in a step's `model_override`.
 */
id: string,
/**
 * The model actually serving this alias, e.g. `ollama_chat/qwen3:4b`.
 * `None` when the proxy does not disclose it (`/model/info` is optional
 * and may be admin-gated on a corporate deployment).
 */
backing_model: string | null,
/**
 * Provider parsed from `backing_model`'s prefix (`ollama`, `azure`, …).
 * Deliberately NOT `owned_by`: LiteLLM hardcodes that to "openai" for
 * API compatibility even when a local Ollama model answers, which reads
 * as false provenance in the UI.
 */
provider: string | null, };

export type LiteLlmModelFailure = { model: string, status_code: number, error_message: string, first_failed_at: string, last_failed_at: string, failure_count: number, };

export type LiteLlmModelFailuresResponse = { failures: Array<LiteLlmModelFailure>, };

export type LiteLlmModelRetryRequest = { model: string, };

export type LiteLlmModelRetryResponse = { healthy: boolean, failure: LiteLlmModelFailure | null, };

export type LiteLlmModelsResponse = { models: Array<LiteLlmModel>, };

/**
 * Connection attempt from the settings card. The key is write-only: it is
 * stored in the encrypted token store and never read back to the frontend.
 */
export type LiteLlmTestRequest = { base_url: string,
/**
 * `None` leaves an already-stored key untouched; `Some("")` clears it.
 */
api_key?: string | null, };

/**
 * Outcome of a connection attempt. `saved` tells the card whether it may
 * move on to model selection — a probe that failed persists nothing.
 */
export type LiteLlmTestResponse = { ok: boolean, saved: boolean, status: string, endpoint: string, models: Array<LiteLlmModel>, hint: string | null, };

export type LivePage = { id: string, project_id: string | null, title: string, slug: string, current_revision_id: string, data_revision: number, created_at: string, updated_at: string, last_published_at: string | null,
/**
 * User-pinned / favorite Page — favorites surface first in the library.
 */
pinned: boolean,
/**
 * Archived Pages remain addressable by workflows and can be restored.
 */
archived: boolean,
/**
 * UTF-8 bytes of the current revision's HTML. No limit applies to it:
 * the UI grades it against the weight thresholds (#252).
 */
html_size_bytes: number, };

/**
 * One Page action as the API speaks it: a declaration, plus the launch it
 * produced when there is one.
 *
 * `id` is the handle for *this* card, not for the block: the declaration's id
 * before a click, that launch's id afterwards. A card therefore polls its own
 * launch instead of the last one anybody happened to start — which is what
 * made 39 buttons report the first ticket's success (KT-678).
 */
export type LivePageAction = { id: string, live_page_id: string, live_page_revision_id: string, action_ref: string, kind: DiscussionActionKind, target_id: string, target_name: string, project_id: string | null,
/**
 * KT-582 — the target's project, by name, for the same reason as the
 * discussion card: the guard is gone, so the card has to say where it runs.
 */
project_name: string | null, state: DiscussionActionState, values: Array<DiscussionActionValue>, shared_run_id: string | null, result_discussion_id: string | null, deep_link: string | null, diagnostic: string | null,
/**
 * KT-2323 — the code of a `diagnostic` the interface words in its own
 * language, and the values it needs; absent for any other diagnostic.
 */
diagnostic_code?: string, diagnostic_params?: Record<string, string>, launched_at: string | null, finished_at: string | null, created_at: string, updated_at: string,
/**
 * True when `live_page_revision_id` no longer matches the Page's live
 * `current_revision_id`. The `(live_page_id, action_ref)` anchor itself
 * always survives a refresh or a content update — this flag exists so
 * the human sees an explicit explanation instead of silently trusting
 * values that may no longer reflect the currently displayed Page.
 */
stale_source: boolean,
/**
 * The row a launch was clicked on — sorted `name=selector` pairs joined by
 * U+001F, empty for an unbound CTA. `None` on a declaration, which belongs
 * to every row at once.
 */
binding_key: string | null,
/**
 * `Some(true)` for a launch a human-approved trust started without its
 * card (KT-1029); omitted otherwise.
 */
trusted?: boolean, };

/**
 * A stored approval.
 */
export type LivePageActionTrust = { action_id: string, live_page_id: string, action_ref: string, project_id: string | null, target_id: string, fingerprint: string,
/**
 * New on every approval: launches claimed under an older one never run.
 */
approval_id: string, approved_at: string, invalidated_at: string | null, invalidated_reason: LivePageActionTrustRefusal | null, };

/**
 * Why an action cannot be (or no longer is) trusted. Serialized as a stable
 * code the UI translates.
 */
export type LivePageActionTrustRefusal = "not_workflow" | "not_launchable" | "stale_source" | "target_missing" | "workflow_disabled" | "agent_step" | "workflow_chain" | "computed_target" | "agent_context" | "unpinned_dependency" | "user_input" | "secret_value" | "cross_project" | "changed" | "not_trusted" | "rate_limited";

/**
 * One current offer of a Page, as the trust panel and the click path read it.
 */
export type LivePageActionTrustState = { action_id: string, action_ref: string, target_name: string,
/**
 * The other workflows a click also runs, by name (KT-2308).
 */
also_runs: Array<string>,
/**
 * What a human approves now; `None` when the action is not eligible.
 */
fingerprint: string | null, refusal: LivePageActionTrustRefusal | null, trust: LivePageActionTrust | null,
/**
 * True only when a valid approval matches the current fingerprint.
 */
active: boolean, };

export type LivePageApproval = { id: string, kind: LivePageApprovalKind,
/**
 * The data of a refresh, the step of a Gate.
 */
subject: string,
/**
 * The answer of a Gate; empty for a refresh.
 */
decision: string, workflow_id: string, workflow_name: string, approved_at: string,
/**
 * The project whose runs a Gate's approval covers.
 */
project_name?: string, };

/**
 * What a person let a page do again without its card (KT-2774).
 */
export type LivePageApprovalKind = "refresh" | "gate";

/**
 * `GET /api/pages/{id}/data`: what an open view needs to catch up with the
 * Page. `full` carries the whole Page whenever the publication journal cannot
 * account for every revision the reader missed; otherwise `datasets` holds
 * only the datasets that changed since the reader's revision.
 */
export type LivePageDataDelta = { page: LivePage, full: LivePageDetail | null, datasets: Array<LivePageDatasetView>, };

export type LivePageDataset = { id: string, page_id: string, name: string, kind: LivePageDatasetKind, current: any, schema: any, max_points: number, max_age_days: number | null, updated_at: string, };

export type LivePageDatasetKind = "snapshot" | "time_series" | "collection";

export type LivePageDatasetPoint = { id: string, dataset_id: string, observed_at: string, payload: any, workflow_run_id: string | null, };

export type LivePageDatasetRefresh = { "state": "launched", run_id: string, } | { "state": "confirm", workflow_name: string, seen: string,
/**
 * The other workflows it runs, by name.
 */
also_runs: Array<string>,
/**
 * Whether the card may offer not to ask again (KT-2774).
 */
can_remember: boolean,
/**
 * Why it may not: a reason of the buttons' approvals.
 */
always_asks?: string, } | { "state": "refused", reason: DatasetRefreshRefusal, message: string, };

export type LivePageDatasetSplit = { name: string,
/**
 * Files moved to the library; the data names each `kronn-asset:<id>`.
 */
files: number, bytes_before: number, bytes_after: number,
/**
 * Files in base64 left in place: they do not say what they are, and the page's own
 * code reads them. They move once that code reads a file.
 */
raw_base64_bytes: number, };

/**
 * What reads or writes one dataset: the check made before deleting it.
 */
export type LivePageDatasetUsage = { name: string, writers: Array<LivePageDatasetWriter>,
/**
 * The dataset name appears as a whole word in the current HTML revision.
 */
html_referenced: boolean,
/**
 * Page buttons (`action_ref`) whose values bind to this dataset.
 */
action_refs: Array<string>, };

export type LivePageDatasetView = { points: Array<LivePageDatasetPoint>,
/**
 * Compact UTF-8 JSON bytes currently retained for this dataset. This
 * includes the snapshot/collection value and retained time-series point
 * payloads, but excludes SQLite row metadata and the optional schema.
 */
data_size_bytes: number, id: string, page_id: string, name: string, kind: LivePageDatasetKind, current: any, schema: any, max_points: number, max_age_days: number | null, updated_at: string, };

/**
 * A workflow whose `PublishPageData` step writes one dataset.
 */
export type LivePageDatasetWriter = { workflow_id: string, workflow_name: string, enabled: boolean, };

export type LivePageDetail = { revision: LivePageRevision, datasets: Array<LivePageDatasetView>,
/**
 * Former slugs that still open this Page after a rename.
 */
slug_aliases: Array<string>, id: string, project_id: string | null, title: string, slug: string, current_revision_id: string, data_revision: number, created_at: string, updated_at: string, last_published_at: string | null,
/**
 * User-pinned / favorite Page — favorites surface first in the library.
 */
pinned: boolean,
/**
 * Archived Pages remain addressable by workflows and can be restored.
 */
archived: boolean,
/**
 * UTF-8 bytes of the current revision's HTML. No limit applies to it:
 * the UI grades it against the weight thresholds (#252).
 */
html_size_bytes: number, };

export type LivePageDiscussionLink = { discussion_id: string, title: string, relation: LivePageDiscussionRelation, archived: boolean, source_message_id?: string, };

export type LivePageDiscussionRelation = "created_from" | "attached";

/**
 * A file of a revision; its content is read on its own.
 */
export type LivePageFile = { path: string, media_type: string, size_bytes: number, sha256: string, };

/**
 * One change to the files of an Artifact: exactly one of `content`, `replace`, `asset_id`
 * and `delete`. `index.html` takes the first two.
 */
export type LivePageFileChange = { path: string,
/**
 * The whole text.
 */
content?: string,
/**
 * Pieces of the text it holds now; each `old` is found exactly once.
 */
replace?: Array<TextReplacement>,
/**
 * A file of the library: this Artifact's project, or General.
 */
asset_id?: string,
/**
 * The bytes of a file that is not text.
 */
base64?: string, delete?: boolean, };

/**
 * The revisions of one Artifact, and what a limit would remove.
 */
export type LivePageHistory = { revisions: number,
/**
 * Their HTML and their files, each content once.
 */
bytes: number,
/**
 * Its own limit; `null` follows `default_kept`. Zero keeps them all.
 */
kept: number | null, default_kept: number,
/**
 * What the limit asked about, else the one in force, would remove now.
 */
removable: RemovableRevisions, };

/**
 * One data refresh that changed a dataset, recorded in the Page publication
 * ledger; a refresh that changed nothing is not recorded.
 * Workflow fields remain optional because Pages may also be published
 * directly and workflow deletion preserves the historical publication.
 */
export type LivePagePublication = { id: string, page_id: string, data_revision: number, workflow_id: string | null, workflow_name: string | null, workflow_run_id: string | null, datasets_updated: Array<string>, content_changed: boolean, changed_datasets: Array<string>, unchanged_datasets: Array<string>, points_added: number, points_removed: number, published_at: string, };

/**
 * A Quick Prompt or a skill one of the Page's workflows uses (KT-1450).
 */
export type LivePageResource = {
/**
 * `quick_prompt` or `skill`.
 */
kind: string, id: string, name: string, latest_version: number | null, uses: Array<LivePageResourceUse>, };

/**
 * The version one shadow of a step tests for a resource a Page's workflow uses.
 */
export type LivePageResourceShadow = { shadow_id: string, label: string,
/**
 * A skill id (`custom-x@3`), `v3` for a Quick Prompt version, or an empty
 * string when the shadow drops the skill.
 */
version: string, };

/**
 * One step that loads a Page resource, with the version each of its shadows loads.
 */
export type LivePageResourceUse = { workflow_id: string, workflow_name: string, step_name: string,
/**
 * What the normal execution loads: a skill id (`custom-x@3` when pinned)
 * or, for a Quick Prompt, `None` (its current version).
 */
normal: string | null,
/**
 * What each enabled shadow of the step loads instead, when it names this
 * resource (KT-1459).
 */
shadows: Array<LivePageResourceShadow>, };

export type LivePageRevision = { id: string, page_id: string, revision: number,
/**
 * Its `index.html`.
 */
html: string, created_by_agent: string | null, created_at: string,
/**
 * The files beside `index.html`, by path. Absent: none.
 */
files?: Array<LivePageFile>,
/**
 * It may play video and sound, from its own files or from its text. Absent: no.
 */
media?: boolean, };

/**
 * A revision in the history list, without its HTML: the list stays small
 * however heavy each revision is, and one revision's HTML is fetched only
 * when it is compared (#252).
 */
export type LivePageRevisionSummary = { id: string, page_id: string, revision: number, html_size_bytes: number, created_by_agent: string | null, created_at: string, };

/**
 * What moves out of an Artifact, before and after.
 */
export type LivePageSplit = {
/**
 * What was looked at: to send back with `apply`.
 */
seen: string, html_before: number, html_after: number,
/**
 * Files of the Artifact made from its HTML.
 */
files: Array<LivePageSplitFile>,
/**
 * Seen without `apply`; with it, only when `data` was asked.
 */
datasets: Array<LivePageDatasetSplit>,
/**
 * The new revision. Absent: nothing was saved.
 */
revision?: LivePageRevision, };

export type LivePageSplitFile = { path: string, size_bytes: number,
/**
 * What a script still carries in base64: only its author can make it read a file.
 */
raw_base64_bytes: number, };

/**
 * Live workflow configurations that publish into this Page. A Page is not
 * owned by one workflow: several workflows may feed the same destination.
 */
export type LivePageWorkflowLink = { id: string, name: string, enabled: boolean, step_names: Array<string>, };

export type LivePageWrite = { dataset: string, operation: LivePageWriteOperation,
/**
 * Required, `null` included; only `clear` may omit it.
 */
value: any, observed_at: string | null, dedupe_key: string | null, key_field: string | null, };

export type LivePageWriteOperation = "replace" | "append" | "upsert" | "clear";

export type LivePagesCapability = { activated: boolean, activated_at: string | null, };

/**
 * The revisions of every Artifact together.
 */
export type LivePagesHistory = { pages: number, revisions: number, bytes: number,
/**
 * The limit of those without one of their own; zero keeps them all.
 */
kept: number,
/**
 * How many of those without a limit of their own lose some, and what.
 */
removable_pages: number, removable: RemovableRevisions, };

/**
 * A per-DoD coverage claim. `dod_id` references the task's DoD item; the schema
 * only enforces shape — the approve guard (DoD-5, tranche 3) enforces coverage.
 */
export type ManifestDodStatus = { dod_id: string, met: boolean, evidence: string | null, };

/**
 * One touched file in a [`DeliveryManifestV1`].
 */
export type ManifestFile = { path: string, kind: FileChangeKind, };

/**
 * One reported test in a [`DeliveryManifestV1`]. `evidence` is a `path:line` or
 * the command that proves the status; the reviewer (not the schema) refuses a
 * green without evidence.
 */
export type ManifestTest = { name: string, status: TestStatus, evidence: string | null, };

export type MappingAction = "extracted" | "target_exists" | "unmapped" | "not_prose" | "kronn_managed";

/**
 * The last authentication refusal recorded on one API connection.
 */
export type McpAuthFailure = { kind: McpAuthFailureKind,
/**
 * HTTP status of the refusal; `None` for a failed token refresh.
 */
http_status?: number,
/**
 * The provider's own message, scrubbed of credentials and truncated.
 */
message: string,
/**
 * RFC3339 timestamp of the refused call.
 */
failed_at: string, };

/**
 * Why an API connection's credentials are refused (KT-1524).
 */
export type McpAuthFailureKind = "refused" | "forbidden" | "refresh_failed";

/**
 * A configured instance of an MCP server — with label, env secrets, etc.
 * Multiple projects can share the same config.
 */
export type McpConfig = { id: string, server_id: string, label: string, env_keys: Array<string>, env_encrypted: string, args_override: Array<string> | null, is_global: boolean, include_general: boolean, project_ids: Array<string>,
/**
 * Migration 036 — opt-in outbound sync to host CLI files.
 * Defaults to `None` for safety; existing rows get `None` from the
 * SQL migration's `DEFAULT 'None'` clause.
 */
host_sync: HostSyncMode, };

/**
 * Display-safe version of McpConfig (secrets masked)
 */
export type McpConfigDisplay = { id: string, server_id: string, server_name: string, label: string, env_keys: Array<string>, env_masked: Array<McpEnvEntry>, args_override: Array<string> | null, is_global: boolean, include_general: boolean, project_ids: Array<string>, project_names: Array<string>,
/**
 * True when env_keys exist but decryption fails (secrets need re-entry).
 */
secrets_broken: boolean,
/**
 * See `McpConfig::host_sync`.
 */
host_sync: HostSyncMode,
/**
 * Favourite on the Plugins page (KT-1896), like `Discussion::pinned`.
 */
pinned: boolean, preferred_interface: PluginInterface,
/**
 * Display-safe warning when a persisted registry config no longer matches
 * the built-in registry. Key *names* are exposed, never decrypted values.
 * `None` means the config still matches, or belongs to a user-managed
 * (manual/detected/imported) server for which no registry contract exists.
 */
registry_drift?: McpConfigRegistryDrift,
/**
 * Interfaces this plugin's server actually exposes (`registry::
 * available_plugin_interfaces`). Empty when the server row is missing
 * (orphaned config). The frontend reads this instead of rebuilding the
 * list from transport/api_spec/tags itself.
 */
interfaces: Array<PluginInterface>,
/**
 * Canonical badge classification — see `PluginKind`.
 */
effective_kind: PluginKind,
/**
 * `preferred_interface` clamped to `interfaces`: falls back to the
 * first available interface (or `Mcp`) when a registry change made the
 * stored preference stale. What the agent will actually use.
 */
effective_preferred_interface: PluginInterface,
/**
 * See `CredentialSource`.
 */
credential_source: CredentialSource,
/**
 * Set to the pre-existing config's id when this response is the result
 * of re-adding an identical plugin: creation merged project scope into
 * that config instead of silently dropping the new request's label,
 * scope and CLI-exposure choice.
 */
merged_into_existing?: string,
/**
 * KT-829 — the last persisted probe result for each access this config
 * exposes (`"api"` / `"mcp"` / `"cli"`), so the list can show health
 * without re-running a probe on every page load. Empty when this
 * config was never tested.
 */
last_probes: Array<McpLastProbe>,
/**
 * KT-2355 — set while the config's launch waits for a human's approval.
 */
launch_review?: McpLaunchReview,
/**
 * KT-2355 — the first env variable no launch may carry (an empty name, or
 * one with `=` or a NUL byte, or a NUL in its value): nothing starts or
 * approves this config until it is corrected. Set in place of a review.
 */
env_invalid?: string,
/**
 * KT-2355 — the env keys whose values are credentials its catalogue entry
 * declares (names only), so the code dialog names a credential change.
 */
credential_keys?: Array<string>,
/**
 * KT-1524 — set while the provider refuses this connection's credentials
 * (401/403 auth error, failed token refresh); cleared by the next
 * successful call.
 */
auth_failure?: McpAuthFailure,
/**
 * KT-1692 — true when Kronn can probe this connection's token (a declared
 * or selected test endpoint). Without one the card shows the last good
 * call instead of a check.
 */
token_probe: boolean,
/**
 * KT-1692 — the last proactive check and the last time the token worked.
 * `None` when the connection was never probed and never called.
 */
token_check?: McpTokenCheck, };

/**
 * KT-829 — one config's probe outcome inside a `POST /api/mcps/test-all` run.
 */
export type McpConfigProbeResult = { config_id: string, probe: McpProbeResponse, };

export type McpConfigRegistryDrift = {
/**
 * True when the config still targets a registry-owned DB server whose id
 * no longer exists in the current built-in registry.
 */
orphaned: boolean, stored_env_keys: Array<string>, expected_env_keys: Array<string>, unexpected_env_keys: Array<string>, missing_env_keys: Array<string>,
/**
 * Explicit migration hint for a known registry rename. Kronn never
 * applies it automatically because the auth contract may also differ.
 */
replacement_server_id?: string, };

export type McpContextEntry = { slug: string, label: string, content: string, };

/**
 * Registry entry — an MCP available for installation
 */
export type McpDefinition = { id: string, name: string, description: string, transport: McpTransport, env_keys: Array<string>, tags: Array<string>, token_url?: string | null, token_help?: string | null,
/**
 * Who built this MCP server (e.g. "Anthropic", "Redis Labs", "Fastly").
 */
publisher: string,
/**
 * True when the MCP is built by the vendor of the service it connects to
 * (e.g. Fastly MCP by Fastly = official, GitHub MCP by Anthropic = not official by vendor).
 */
official: boolean,
/**
 * API capability declaration when the plugin exposes a REST API
 * (pure-API like Chartbeat, or hybrid like Jira which has both an MCP
 * and a REST API). Mirrored onto the corresponding `McpServer.api_spec`
 * at seed time.
 */
api_spec?: ApiSpec | null, };

export type McpEnvEntry = { key: string, masked_value: string, };

/**
 * A known incompatibility between an MCP server and a specific agent.
 */
export type McpIncompatibility = {
/**
 * The MCP server ID (e.g. "mcp-gitlab", "detected:data-gouv-fr")
 */
server_id: string,
/**
 * The agent that is incompatible
 */
agent: AgentType,
/**
 * Human-readable explanation
 */
reason: string, };

/**
 * An MCP config whose declared env keys aren't all populated. The
 * scanner skips writing this entry into project-level config files
 * (`.mcp.json`, `.kiro/settings/mcp.json`, `.gemini/settings.json`,
 * `~/.codex/config.toml`) so the agent doesn't choke on a broken
 * MCP at startup. The UI surfaces this so the operator knows which
 * plugin to fix.
 */
export type McpIncompleteConfig = {
/**
 * MCP config DB id.
 */
config_id: string,
/**
 * User-facing label of the config (e.g. "Adobe Analytics", "GitLab Acme").
 */
label: string,
/**
 * Server name behind this config (helps the user remember which plugin).
 */
server_name: string,
/**
 * The declared env_keys whose decrypted value is missing or empty.
 * Empty when the issue is decryption failure (the cipher itself is
 * gone, e.g. after a key rotation) — the UI shows a generic
 * "secrets unreadable" hint in that case.
 */
missing_keys: Array<string>,
/**
 * Free-form reason — `missing_keys` for a key-by-key gap, or a
 * short error message for decryption failures.
 */
reason: string, };

/**
 * One access's last recorded probe result for a config — KT-829. Persisted
 * so the config list can show health without re-running the probe on every
 * page load.
 */
export type McpLastProbe = {
/**
 * Matches `McpProbeCheck.id` — `"api"`, `"mcp"` or `"cli"`.
 */
access: string, ok: boolean, code: ProbeDiagnosticCode, summary: string,
/**
 * RFC3339 timestamp of the probe that produced this result.
 */
tested_at: string,
/**
 * Same as `McpProbeCheck::missing_tool`, read back from the plugin.
 */
missing_tool?: string, };

/**
 * One env key of a launch to approve. `GET /api/mcps` is readable by agents:
 * only the value of a key that steers a loader or an interpreter is sent,
 * each segment masked as an argument is; any other value stays on the server.
 */
export type McpLaunchEnvEntry = { key: string,
/**
 * The catalogue declares it: a credential, part of the launch only where
 * the CLI files get it (its value is never sent).
 */
credential: boolean,
/**
 * The value, masked, for a key that steers the launch; `None` otherwise.
 */
value: string | null,
/**
 * A segment of `value` is masked: what is approved holds more than is shown.
 */
masked: boolean, };

/**
 * KT-2355 — a launch no human approved yet, as its approval shows it: the
 * command and arguments masked as any argument list is (KT-2343), and each
 * env key with what of its value the approval may show.
 */
export type McpLaunchReview = { command: string, args: Array<string>, env: Array<McpLaunchEnvEntry>,
/**
 * What an approval names: a launch changed since it was shown is refused.
 */
digest: string, };

/**
 * A catalogue plugin whose programs are not on this machine (`npx`, `uvx`…).
 */
export type McpMissingRuntime = { server_id: string, tools: Array<string>, };

/**
 * KT-2333 — a name two plugins share in a file: neither is written there,
 * every other plugin is. Renaming or unlinking one ends it.
 */
export type McpNameClash = { label: string,
/**
 * The configs named so.
 */
config_ids: Array<string>,
/**
 * The projects whose files leave it out.
 */
project_names: Array<string>,
/**
 * Left out of the files of discussions without a project.
 */
general: boolean,
/**
 * Left out of a local CLI's own config.
 */
local_clis: boolean, };

export type McpOverview = { servers: Array<McpServer>, configs: Array<McpConfigDisplay>,
/**
 * Set of "slug:projectId" pairs where the context file has been customized (not default template).
 */
customized_contexts: Array<string>,
/**
 * Known incompatibilities between MCP servers and agents.
 */
incompatibilities: Array<McpIncompatibility>,
/**
 * Configs that declare `env_keys` but have empty/missing values for
 * at least one of them — those would fail handshake at agent boot
 * (Connection closed, OAuth invalid_client, etc.) AND poison the
 * per-agent startup latency. Kronn skips them at sync time and the
 * UI surfaces them as warnings so the operator can complete the
 * config or remove the entry.
 */
incomplete_configs: Array<McpIncompleteConfig>,
/**
 * Plugins under an agent access policy (KT-1026).
 */
access_policies: Array<ApiAccessPolicyEntry>,
/**
 * KT-2257 — the L0 security status of each MCP connection: its launch
 * configuration and the `tools/list` answer Kronn pinned. Read-only.
 */
security: Array<McpSecurityStatus>,
/**
 * Docker cannot add kronn-internal to project files shared with host CLIs.
 */
internal_bridge_missing?: boolean,
/**
 * KT-2333 — names two plugins share in one file, left out of it.
 */
name_clashes?: Array<McpNameClash>,
/**
 * KT-2343 — the plugins whose description this reader is not shown (sent
 * empty): a stored config could not be decrypted, so the values the
 * description may repeat could not be masked.
 */
withheld_descriptions?: Array<string>, };

export type McpProbeCheck = { id: string, label: string, ok: boolean,
/**
 * Whether this capability is required for the plugin's primary supported
 * path. Optional capabilities remain visible without making the whole
 * plugin appear broken.
 */
required: boolean, detail: string,
/**
 * KT-829 — stable machine-readable classification of `detail`, so the
 * frontend can translate it instead of showing raw English.
 */
code: ProbeDiagnosticCode,
/**
 * With `CliMissing`: the program that could not be started, so the
 * screen can name it and say how to install it.
 */
missing_tool?: string, };

/**
 * Result of a real plugin readiness probe. Checks are deliberately
 * display-safe: command stdout/stderr and credentials never cross the API.
 */
export type McpProbeResponse = { server_id: string, ready: boolean, checks: Array<McpProbeCheck>, };

/**
 * KT-829 — typed outcome of a `POST /api/mcps/refresh` rescan, so the
 * caller can see (and, with `dry_run`, preview) exactly what changed
 * instead of only getting back the post-scan `McpOverview`.
 */
export type McpRescanReport = {
/**
 * Echoes the request. `true` means every count below reflects what
 * WOULD have happened — the transaction was rolled back and nothing
 * was written to disk or to the database.
 */
dry_run: boolean,
/**
 * Brand-new `McpConfig` rows created from a `.mcp.json` entry that
 * matched no existing config.
 */
configs_created: number,
/**
 * Existing configs found by hash and linked to a newly-scanned project
 * instead of being duplicated.
 */
configs_merged: number,
/**
 * Duplicate config rows removed by deduplication.
 */
configs_deleted: number,
/**
 * Labels shared by configs whose credentials differ: kept apart, not merged.
 */
label_clashes: Array<string>,
/**
 * Projects that gained a configuration in this scan (created or merged),
 * so a preview can name the blast radius a dry run cannot measure in files.
 */
projects_affected: number,
/**
 * Projects whose `.mcp.json` (or equivalent host file) was actually
 * rewritten. `None` for a `dry_run` — it never touches the filesystem,
 * so this count cannot be established without side effects.
 */
projects_rewritten?: number,
/**
 * `.mcp.json` entries skipped for an env no launch may carry
 * (`project/name`): nothing was stored for them (KT-2355).
 */
env_invalid: Array<string>, overview: McpOverview, };

/**
 * The security status of one MCP connection: its launch configuration and,
 * once Kronn connected to it, its `tools/list` answer.
 */
export type McpSecurityStatus = { config_id: string, server_id: string,
/**
 * Launch configuration and tools together: the worst of both.
 */
report: ScanReport, tools?: ToolsPin, };

/**
 * An MCP server type (e.g. "GitHub", "Atlassian", "Context7").
 *
 * A plugin can have MCP capability (via `transport`), API capability (via
 * `api_spec`), or BOTH — e.g. Jira exposes both a `@modelcontextprotocol`
 * server and a REST API, and a hybrid plugin lets the agent pick the
 * right tool. API-only plugins use `McpTransport::ApiOnly` as a sentinel.
 */
export type McpServer = { id: string, name: string, description: string, transport: McpTransport, source: McpSource,
/**
 * When present, the plugin exposes a REST API. Emitted into the agent's
 * `--append-system-prompt` as a secret-free `=== AVAILABLE APIs ===`
 * block; authenticated execution goes through `api_call`. NULL = MCP only.
 */
api_spec?: ApiSpec | null, };

export type McpSource = "Registry" | "Detected" | "Manual" | "HostImported";

/**
 * KT-829 — `POST /api/mcps/test-all` response: every visible config probed
 * with a bounded concurrency, one result each.
 */
export type McpTestAllResponse = { results: Array<McpConfigProbeResult>, };

/**
 * The proactive check of one connection (KT-1692).
 */
export type McpTokenCheck = {
/**
 * RFC3339 time of the last probe; `None` when never probed.
 */
checked_at?: string, outcome?: McpTokenCheckOutcome,
/**
 * What the probe said, redacted and truncated.
 */
detail: string,
/**
 * RFC3339 time of the last good probe or real call.
 */
last_good_at?: string, };

/**
 * `POST /api/mcps/check-tokens`.
 */
export type McpTokenCheckAllResponse = { results: Array<McpTokenCheckResult>, };

/**
 * What a proactive token probe found (KT-1692).
 */
export type McpTokenCheckOutcome = "ok" | "refused" | "inconclusive";

/**
 * `POST /api/mcps/configs/{id}/check-token` and `POST /api/mcps/check-tokens`
 * (KT-1692): one connection's answer.
 */
export type McpTokenCheckResult = { config_id: string,
/**
 * The stored check after this request.
 */
check: McpTokenCheck,
/**
 * True when the probe was skipped because the connection was probed a
 * moment ago: `check` is then the previous answer.
 */
rate_limited: boolean, };

export type McpTransport = { "Stdio": { command: string, args: Array<string>, } } | { "Sse": { url: string, } } | { "Streamable": { url: string, } } | "ApiOnly";

/**
 * A model a person allows on a billed source, besides the one in its slot.
 */
export type MediaAllowedModel = { connection_id: string, modality: MediaModality, model: string, };

export type MediaBatchItem = {
/**
 * From 1, the number written on the contact sheet.
 */
index: number, job_id: string, prompt: string, status: MediaJobStatus, connection_id: string,
/**
 * The sources it was asked on first and that could not serve it.
 */
moved_from?: Array<string>, model: string, seed?: number,
/**
 * How long the source worked on it.
 */
took_ms?: number, context_file_id?: string, library?: LibraryPlace, cost_usd?: number, last_error?: string, };

export type MediaBatchStatus = "running" | "completed" | "incomplete";

export type MediaBatchView = { batch_id: string, discussion_id: string, message_id: string, modality: MediaModality, status: MediaBatchStatus, total: number, done: number,
/**
 * Tried and not produced.
 */
failed: number,
/**
 * Never sent: stopped, cancelled, or held back because the source broke.
 */
not_sent: number,
/**
 * How many a resume would ask again. The others may already be billed.
 */
resumable: number,
/**
 * The other sources a person is asked to choose from, with their price.
 */
paid_offer?: MediaOffer,
/**
 * One picture that shows them all, once settled.
 */
contact_sheet_file_id?: string, items: Array<MediaBatchItem>, };

/**
 * Cost of one generation, as the provider declared it.
 */
export type MediaCost = {
/**
 * Verbatim provider value. Recomputing it from a published rate drifts
 * from the actual invoice.
 */
cost_usd: number,
/**
 * Bring-your-own-key generations can legitimately cost nothing; keeping
 * the flag stops a zero from looking like a measurement failure.
 */
is_byok: boolean, };

/**
 * Where a still image can be pinned in a generated clip. Only what the model
 * advertises; nothing is offered by default.
 */
export type MediaFramePosition = "first_frame" | "last_frame";

/**
 * One file a job made.
 */
export type MediaJobOutput = { name: string, kind: MediaModality, context_file_id: string, };

export type MediaJobStatus = "pending" | "running" | "completed" | "failed" | "cancelled" | "timed_out";

export type MediaLocalLimit = {
/**
 * Local generations one human request may start.
 */
limit: number, };

/**
 * What the model outputs. The execution family is the same for both, so this
 * belongs to the job and its result — not to a separate run kind.
 */
export type MediaModality = "image" | "video" | "file";

/**
 * The advertised envelope of one model, as the launcher must present it.
 *
 * Every list is "what the provider named". An empty list is a statement — the
 * capability is not offered — and the UI must render it as such rather than
 * falling back to a default that would be rejected at submission time.
 */
export type MediaModelCapabilities = { model: string, modality: MediaModality,
/**
 * Seconds, exactly as advertised. Video only.
 */
durations_secs: Array<number>, resolutions: Array<string>, aspect_ratios: Array<string>,
/**
 * Where a source image may be pinned. Empty means this model does not
 * take an input frame at all.
 */
frame_positions: Array<MediaFramePosition>,
/**
 * How many reference images the model accepts. `None` means the provider
 * says nothing, which is not the same as zero — but the UI treats both as
 * "do not offer it" rather than guessing.
 */
max_input_references: number | null, reference_support?: MediaReferenceSupport,
/**
 * Whether the model itself advertises a soundtrack switch. A model that
 * does not name it must not be shown an audio checkbox (KT-553).
 */
generate_audio: boolean | null,
/**
 * Images only. `None` when no catalogue describes the model; one that
 * describes it without a word about transparency means no.
 */
transparent_background?: boolean,
/**
 * Whether the caller may choose the seed. `None` when nothing says so.
 */
seed?: boolean,
/**
 * Whether the caller may say what the result must avoid.
 */
negative_prompt?: boolean,
/**
 * Whether a texture that continues across its edges can be asked for.
 */
seamless?: boolean,
/**
 * What the source lacks to make one, when its model could.
 */
seamless_blocker?: string, };

/**
 * A question waiting for a person.
 */
export type MediaOffer = {
/**
 * What an answer names: this very question, not a later one about the same results.
 */
id: string,
/**
 * How many results are missing.
 */
count: number, options: Array<MediaPaidOption>, };

/**
 * One source a person may choose.
 */
export type MediaPaidOption = { connection_id: string, connection_name: string, model: string,
/**
 * For everything that is missing, from what the same model cost before. Absent
 * when it never ran here: no price is made up.
 */
estimated_usd?: number, };

/**
 * Generation parameters as REQUESTED. The provider may honour them loosely,
 * so nothing downstream may treat these as describing the output.
 */
export type MediaParams = { duration_secs?: number | null, resolution?: string | null, aspect_ratio?: string | null, generate_audio?: boolean | null, transparent_background?: boolean,
/**
 * The model the caller named. Absent: the slot decided.
 */
model?: string,
/**
 * Chosen by the caller. The seed really used is in the recipe.
 */
seed?: number,
/**
 * What the result must avoid. Empty avoids nothing; absent keeps the
 * source's own default.
 */
negative_prompt?: string,
/**
 * A texture that continues across its own edges, on both axes.
 */
seamless?: boolean,
/**
 * Asked by name only when the model's catalogue lists it.
 */
output_format?: string,
/**
 * Context files of the SAME discussion used as visual sources. Only ids
 * are stored: the bytes are read at execution time, so a job resumed
 * after a restart re-reads the same files instead of carrying a copy of
 * them — and no local path or private URL is ever persisted, sent to a
 * browser or handed to an agent.
 */
reference_asset_ids?: Array<string>,
/**
 * Single-image form written before several references existed. Read, and
 * never written again: jobs recorded then must keep running unchanged.
 */
reference_asset_id?: string | null,
/**
 * What those images are for. Meaningless — and refused — without an asset.
 */
reference_mode?: MediaReferenceMode | null, comfyui_reference_context?: ComfyReferenceContext,
/**
 * What a saved workflow was asked, a seed nobody chose left out.
 */
graph?: GraphRun,
/**
 * KT-1706 — the sources (ComfyUI, connection ids) this generation was already
 * handed over from because they could not serve it, so a fallback never
 * comes back to one of them. Written by the runner only.
 */
fallback_from?: Array<string>, };

/**
 * Coarse provider phase, for progress reporting.
 */
export type MediaPhase = "submitting" | "polling" | "downloading" | "persisting";

/**
 * What a generation runs with, fixed when it is accepted, so that a setting
 * changed while it waits does not change it, and so that it can be made again.
 * A field is absent when the source does not let Kronn choose it.
 */
export type MediaRecipe = { model: string, seed?: number, negative_prompt?: string,
/**
 * `true` when the picture was made to repeat; absent otherwise.
 */
seamless?: boolean, steps?: number, cfg?: number, sampler?: string, scheduler?: string,
/**
 * How much of a source image is redrawn, for a workflow that has it.
 */
denoise?: number, width?: number, height?: number,
/**
 * The local workflow that runs the model.
 */
workflow?: ComfyFamily,
/**
 * What a saved workflow runs with, its seeds included.
 */
graph?: GraphRun,
/**
 * How long the source worked on it. Absent until it is done.
 */
took_ms?: number, };

/**
 * An operator limit belongs to an exact serving model, not to a mutable slot.
 */
export type MediaReferenceLimit = { connection_id: string, endpoint: string, workflow?: string, model: string, modality: MediaModality, max_input_references: number, };

export type MediaReferenceLimitSource = "provider" | "workflow" | "configured" | "unknown";

/**
 * How a source image is used by a generation.
 *
 * Kept apart from the provider's advertised `MediaFramePosition`: this is what
 * the CALLER asked for and what the job persists, while the capability is what
 * one model happens to accept today. A model losing `last_frame` tomorrow must
 * not silently reinterpret a stored job as something else.
 */
export type MediaReferenceMode = "first_frame" | "last_frame" | "reference";

export type MediaReferenceSupport = { workflow?: string, source: MediaReferenceLimitSource, advertised_max: number | null, configured_max: number | null,
/**
 * A missing transport or dependency is not evidence about the model.
 */
blocker: string | null, };

/**
 * What actually came back, read from the produced file.
 */
export type MediaRendered = { width?: number | null, height?: number | null, duration_ms?: number | null, };

/**
 * Versioned payload published on the shared run. `progress` is absent unless
 * the provider actually measures it — an invented percentage is worse than
 * none, because it looks authoritative.
 */
export type MediaRunResult = { schema_version: number, modality: MediaModality, phase: MediaPhase, progress?: number | null, generation_id?: string | null, asset_id?: string | null, message_id?: string | null, cost_usd?: number | null, is_byok?: boolean | null, width?: number | null, height?: number | null, media_duration_ms?: number | null,
/**
 * The pictures this generation started from, so a viewer can see what a
 * result was built on without reading the job's parameters. Ids, like
 * everywhere else: the projection reaches a browser.
 */
reference_asset_ids?: Array<string>,
/**
 * Single-image form of the field above, kept readable for runs published
 * before a generation could start from several pictures.
 */
reference_asset_id?: string | null, reference_mode?: MediaReferenceMode | null,
/**
 * The model that ran, so a failed bubble says what failed (KT-1214).
 */
model?: string | null, recipe?: MediaRecipe,
/**
 * The sources it was asked on first and that could not serve it.
 */
moved_from?: Array<string>, };

export type MergeBase = "local" | "remote";

export type MergeFileDiff = { path: string,
/**
 * `None` on a read-only plan.
 */
outcome: WriteOutcome | null, imported_sections: number, diff: string, };

/**
 * The report's note as a code and its values (KT-2498): the interface words
 * it in its own language; `note` keeps the English sentence for agents, logs
 * and the reports stored before the code existed.
 */
export type MergeNote = { "code": "no_shadow_output" } | { "code": "condense_timed_out", secs: number, } | { "code": "condense_failed", detail: string, } | { "code": "refused", refusal: MergeRefusal, } | { "code": "agreement", statement: string, };

/**
 * One point of an execution's output (a finding, a claim) and what became of
 * it: which executions found it, whether it was verified, why it was dropped.
 */
export type MergePoint = { id: string, summary: string,
/**
 * The point as the execution worded it: a dropped point's text never
 * appears in the merged result.
 */
text?: string,
/**
 * `main` and `shadow:<id>`.
 */
found_by: Array<string>, verdict: PointVerdict, verified: boolean,
/**
 * What confirmed it: the file and line, the output read.
 */
evidence?: string,
/**
 * Why it was dropped or calibrated.
 */
reason?: string, duplicate_of?: string, };

/**
 * Why the condense pass's answer is refused (KT-2498).
 */
export type MergeRefusal = { "code": "no_provenance" } | { "code": "provenance_not_closed" } | { "code": "invalid_provenance", detail: string, } | { "code": "no_result" } | { "code": "no_finder", point: string, } | { "code": "verified_on_execution_only", point: string, } | { "code": "verified_unresolved", point: string, fault: EvidenceFault, } | { "code": "shadow_only_unverified", point: string, } | { "code": "kept_unresolved", point: string, fault: EvidenceFault, } | { "code": "dropped_in_result", point: string, } | { "code": "no_point_listed" } | { "code": "no_point_kept" };

/**
 * How a merge stands.
 */
export type MergeStatus = "waiting" | "condensing" | "merged" | "skipped" | "rejected" | "failed";

/**
 * The `accepted` event of a sent message: it is stored.
 */
export type MessageAcceptedReceipt = { message_id: string, sort_order: number, duplicate: boolean,
/**
 * KT-2343 — with an `assistant_description` only: whether the description
 * placed differs from the one sent (something in it was masked).
 */
description_masked?: boolean, };

/**
 * KT-2526 — what an agent turn's access badge reads from the record its launch stored.
 */
export type MessageAccess = { level: TrustLevel,
/**
 * The old per-agent switch set the level: shown « sans confinement (ancien
 * réglage) », never Accès complet.
 */
migrated?: boolean, };

/**
 * Lean attachment descriptor surfaced to agents via `disc_get_message`. The
 * `disk_path` lets a file-tool-capable agent open the image directly.
 */
export type MessageAttachment = { id: string, filename: string, mime_type: string, disk_path: string | null, };

export type MessageChannel = "main" | "note";

/**
 * KT-1330 — the durable origin of a message, orthogonal to `role`/`channel`.
 */
export type MessageKind = "standard" | "orchestration" | "failure";

export type MessageRevisionReceipt = { event_id: string, message_id: string, revision: string, sort_order: number, duplicate: boolean, dispatch_job_id: string | null,
/**
 * Requested targets dropped because they left the discussion
 * (`drop_departed_targets`); the client says so instead of failing.
 */
dropped_targets: number, };

export type MessageRole = "User" | "Agent" | "System";

/**
 * KT-65 — one matching MESSAGE, not one matching discussion.
 *
 * `search_discussions` above answers "which rooms mention X" with a single
 * snippet; it cannot take the reader to the message that matched. This shape
 * carries the message identity so the UI can open the exact turn.
 */
export type MessageSearchHit = { disc_id: string, disc_title: string, message_id: string, sort_order: number, role: string, timestamp: string,
/**
 * Excerpt centred on the match, not the head of the message — a hit 3 000
 * characters in is otherwise invisible in the result list.
 */
snippet: string, agent_type: string | null, author_pseudo: string | null, project_id: string | null, };

/**
 * KT-65 — filters for the message-level search. Every field is optional and
 * they combine with AND, so the caller narrows instead of paging blindly.
 */
export type MessageSearchQuery = { q: string,
/**
 * Where the term may match: `all` (default), `title` or `content`.
 */
scope?: DiscSearchScope, discussion_id?: string | null, project_id?: string | null,
/**
 * Agent type ("Codex") or federated human pseudo ("Romu - mac").
 */
author?: string | null,
/**
 * Inclusive RFC3339 bounds.
 */
since?: string | null, until?: string | null, limit?: number | null, offset?: number | null, };

export type MessageTarget = { kind: MessageTargetKind, agent_type: AgentType,
/**
 * Pin for a dynamic external connection. It is optional for the native
 * HTTP providers copied from `agent_list`, whose configuration is resolved
 * server-side from `agent_type`, but mandatory for `Custom` targets.
 */
connection_id?: string | null, cli_session_id?: number | null,
/**
 * Optional per-turn tier override. `None` preserves the historical
 * discussion-wide routing; joined CLI sessions always ignore this field.
 */
tier?: ModelTier | null, };

export type MessageTargetKind = "discussion_agent" | "agent" | "cli";

export type Metric = { label: string, value: string, };

export type MigrateDocsResponse = { status: MigrateDocsStatus,
/**
 * Files moved on success. 0 on no-op.
 */
files_moved?: number,
/**
 * Path refs rewritten (cross-refs in markdown + root redirectors).
 */
refs_rewritten?: number,
/**
 * Whether a `ai → docs` symlink was created.
 */
symlink_created?: boolean,
/**
 * Reason on failure / no-op.
 */
reason?: string, };

/**
 * Outcome of a docs migration, shared with the frontend through ts-rs so
 * both sides compare the same strings. A failure is an API error instead.
 */
export type MigrateDocsStatus = "migrated" | "already_migrated" | "not_applicable";

/**
 * A selected shadow that did not contribute, and why.
 */
export type MissingShadow = { shadow_id: string, label: string,
/**
 * A code the UI translates, then `: <detail>` when there is one (the wait
 * for `still_running`, what stopped the shadow otherwise).
 */
reason: string, };

/**
 * KT-1693 — the fallback set on one mode row of an agent.
 */
export type ModeFallback = { row: FallbackMode, fallback: AgentFallback, };

/**
 * A discussion's own fallback for one mode.
 */
export type ModeOverride = { mode: FallbackMode,
/**
 * The links that replace the default of the mode; empty is "no fallback".
 */
chain: Array<AgentFallback>, };

export type ModelAvailability = "available" | "unavailable";

export type ModelCatalogAlert = { model_id: string, replacement?: string | null, references: Array<ModelCatalogReference>, };

export type ModelCatalogReference = { kind: ModelCatalogReferenceKind, resource_id?: string | null,
/**
 * Human-facing resource and location name, for example
 * `Release workflow · review` or `ClaudeCode · reasoning`.
 */
label: string, };

export type ModelCatalogReferenceKind = "workflow_step" | "model_tier" | "quick_prompt";

export type ModelCatalogSnapshot = { targets: Array<ModelCatalogView>, };

/**
 * Response for one runtime target — the resolved list plus
 * the metadata a selector needs to render provenance honestly.
 */
export type ModelCatalogView = { runtime_target_id: string, target_label?: string | null, agent_type: AgentType, models: Array<CatalogModelEntry>,
/**
 * Whether the most recent refresh attempt for this runtime reached a
 * live source successfully. `false` means every model below is at best
 * `Cached`/`Manual`/`Migrated`.
 */
live_refresh_ok: boolean,
/**
 * The live snapshot backing this view is older than the freshness
 * window, or there has never been one. The UI must never present
 * `Cached`/`Migrated` entries as a current discovery when this is true.
 */
stale: boolean, last_live_success_at?: string | null, last_attempt_at?: string | null, last_error_reason?: ModelUnavailableReason | null, last_error_detail?: string | null,
/**
 * KT-2003 — `last_error_detail` as a code, when Kronn wrote it.
 */
last_error_code?: CatalogReasonCode | null,
/**
 * Referenced models that the latest successful catalogue no longer
 * contains. This is a warning only: changing a reference remains an
 * explicit operator action.
 */
alerts?: Array<ModelCatalogAlert>,
/**
 * The launch decision for each tier of an agent's own target, computed by
 * the same function as the preflight. Empty for HTTP connection targets.
 */
tier_verdicts?: Array<CatalogTierVerdict>, };

/**
 * Coarse, catalog-driven cost classification. Never inferred from a
 * hardcoded model name: `Free`/`Paid` are only set when a discovery or
 * reconciliation step has an actual structural signal (see
 * `db::model_catalog::reconcile_live`'s gateway overlay), and an operator can
 * always override via the manual catalog entry. `Unknown` — not `Paid` — is
 * the honest default when no such signal exists (KT-543: OpenCode Zen).
 */
export type ModelCostHint = "free" | "paid" | "unknown";

export type ModelProvenance = "live" | "cached" | "manual" | "migrated";

/**
 * Abstract model capability tier. Kronn maps each tier to a concrete --model flag per agent.
 * Priority: AgentSettings.model (explicit) > ModelTier > Default (no flag).
 */
export type ModelTier = "economy" | "default" | "reasoning";

/**
 * Per-agent model tier configuration. Maps Economy/Reasoning to concrete model names.
 * Stored in config.toml under [agents.model_tiers].
 */
export type ModelTierConfig = { economy?: string | null,
/**
 * User override for the `Default` tier — when set, takes precedence
 * over the built-in fallback in `resolve_model_flag`. Lets the user
 * pick e.g. their preferred Ollama model from the OllamaCard picker
 * without having to edit config.toml. `None` = built-in default
 * applies, preserving backward compatibility for users who never
 * touched the setting.
 */
default?: string | null, reasoning?: string | null,
/**
 * KT-1366 — the model Decision steps call (a decision model, not a chat
 * model). Not a tier: no `ModelTier` resolves to it. Only Ollama sets it.
 */
decision?: string | null,
/**
 * KT-646 — optional reasoning-effort preset for the `economy` slot.
 * `None` means "pass no effort flag, the runtime's own CLI default
 * applies" — never a silently assigned `high`/`max`. Only consumed for
 * an agent `runner::agent_supports_reasoning_effort` returns true for;
 * every other agent ignores it (see `runner::effective_reasoning_effort`).
 */
economy_effort?: string | null,
/**
 * Same as `economy_effort`, paired with the `default` tier slot.
 */
default_effort?: string | null,
/**
 * Same as `economy_effort`, paired with the `reasoning` tier slot.
 */
reasoning_effort?: string | null, };

/**
 * Global model tier overrides per agent.
 */
export type ModelTiersConfig = { claude_code: ModelTierConfig, codex: ModelTierConfig, open_code: ModelTierConfig, gemini_cli: ModelTierConfig, kiro: ModelTierConfig, vibe: ModelTierConfig, copilot_cli: ModelTierConfig, ollama: ModelTierConfig, lite_llm: ModelTierConfig, nvidia: ModelTierConfig, };

/**
 * Normalized reason a model is unavailable, or why a discovery attempt could
 * not confirm it. Shared verbatim across the catalog, preflight diagnostics
 * and audit history so the UI never has to parse a provider-specific string.
 */
export type ModelUnavailableReason = "disappeared" | "auth_required" | "timeout" | "cli_missing" | "invalid_catalog" | "provider_error" | "unsupported" | "not_found" | "access_denied";

/**
 * Config for the "Multi-agent review" option on an Agent step (see
 * `WorkflowStep::multi_agent_review`). A discussion is created, the step's
 * own agent posts its output, the `reviewer_agent` is invited, and the two
 * debate (reusing the multi-agent orchestration core) until they converge
 * or `max_rounds` is hit.
 */
export type MultiAgentReviewConfig = {
/**
 * The second agent invited to challenge the step's output. Pick a
 * DIFFERENT model family than the step's agent to avoid same-model blind
 * spots (the whole point of a second pair of eyes).
 */
reviewer_agent: AgentType,
/**
 * Reasoning tier for the reviewer (None = the agent's default tier).
 */
reviewer_tier?: ModelTier | null,
/**
 * The debate framing posted into the discussion to open the exchange,
 * e.g. "Voici le plan émis par <initial>. <reviewer>, challenge sa
 * pertinence ; vous devez parvenir à un accord global avant de continuer."
 */
debate_prompt: string,
/**
 * Max debate rounds before falling through with the best-so-far result
 * (bounded so a never-converging debate can't hang the run). Default 3.
 */
max_rounds?: number | null, };

export type NativeToolCallLog = {
/**
 * Public Kronn-native tool name. Arguments and results are deliberately
 * absent: workflow history must remain useful without persisting request
 * payloads, API parameters, or anything that could contain a secret.
 */
name: string, ok: boolean, };

/**
 * State of the LAN/Tailscale exposure toggle.
 */
export type NetworkExposure = {
/**
 * Reachable from other machines. Native: the configured host is a bind-all
 * address. Docker: the host port publish (`KRONN_BIND`) is not loopback.
 */
exposed: boolean,
/**
 * The host the next boot would bind differs from what the process bound
 * at boot → a restart is needed for it to take effect. Never true in
 * Docker, where the exposure is set by `KRONN_BIND` in the compose file,
 * not by Settings.
 */
restart_required: boolean,
/**
 * Running in a container: exposure is controlled by `KRONN_BIND`, so the
 * Settings toggle has no effect and the UI explains `KRONN_BIND` instead.
 */
in_docker: boolean,
/**
 * The `KRONN_BIND` value in force (Docker only), when set.
 */
kronn_bind: string | null, port: number,
/**
 * Reachable addresses (LAN + Tailscale) a peer could use to reach us.
 */
reachable_ips: Array<DetectedIp>,
/**
 * A network access token is in force: auth is on and a token exists.
 */
auth_token_set: boolean,
/**
 * KT-1596 — a TLS-terminating proxy on this machine is declared (Settings
 * or `KRONN_TLS_TERMINATED_BY_PROXY`): the only way, until Kronn serves
 * TLS itself, to be exposed without plain HTTP.
 */
tls_terminated_by_proxy: boolean,
/**
 * The declaration comes from the environment, so Settings cannot withdraw it.
 */
tls_declared_by_env: boolean,
/**
 * The proxy's public `https://` origin, the address invites advertise.
 */
public_origin: string | null,
/**
 * The configuration, or `KRONN_HOST`, asks for exposure that nothing
 * encrypts. The backend started (or will start) on loopback instead, and
 * hands out no invite code; Settings says why.
 */
plain_http_blocked: boolean,
/**
 * Only in the reply to a declaration: the network access token, handed over
 * once because the loopback bypass is withdrawn from now on and the local
 * UI must hold it before its next call. Never part of a GET.
 */
issued_auth_token?: string, };

/**
 * Network info for multi-user connectivity.
 */
export type NetworkInfo = {
/**
 * Detected Tailscale IPv4 address (100.x.x.x), if available.
 */
tailscale_ip: string | null,
/**
 * The host used in invite codes (domain > tailscale > host).
 */
advertised_host: string,
/**
 * Backend port.
 */
port: number,
/**
 * Configured domain, if any.
 */
domain: string | null,
/**
 * All detected network IPs (tailscale, vpn, lan).
 */
detected_ips: Array<DetectedIp>, };

/**
 * What no level ever covers. These are not approvals a level can grant: the
 * policy table has no row for them, and each is held by its own gate.
 */
export type NeverCovered = "credentials" | "trust_settings" | "destructive_confirmations" | "peer_inheritance";

/**
 * An object the exported content names and the file does not hold.
 */
export type NotCarried = {
/**
 * `skill`, `directive`, `profile`, `page`, `workflow`, `quick_prompt`,
 * `quick_api` or `quick_exec`.
 */
kind: string, id: string,
/**
 * Where it is named, e.g. `Review › write_ctx` (workflow, then step).
 */
named_in: string, };

/**
 * Configuration for a `StepType::Notify` webhook step. Rendered at run-time
 * (URL + body support template expressions like `{{previous_step.summary}}`).
 */
export type NotifyConfig = {
/**
 * Target URL. Supports template variables.
 */
url: string,
/**
 * HTTP method — "POST" (default), "PUT", "GET". Only these three are
 * accepted; anything else fails at execution time.
 */
method: string,
/**
 * Custom headers. Case-insensitive on the wire — we send them as given.
 */
headers?: { [key in string]: string },
/**
 * Request body. Templated. Sent as-is — set `Content-Type: application/json`
 * in `headers` if the body is JSON. Ignored for GET.
 */
body_template: string, };

/**
 * One catalogue entry, plus what a real probe said about it (if one ran).
 */
export type NvidiaModel = {
/**
 * The id to send as `model`, e.g. `meta/llama-3.1-8b-instruct`.
 */
id: string,
/**
 * Vendor prefix of the id (`meta`, `nvidia`, `deepseek-ai`…). Taken from the
 * id rather than `owned_by`, which is the same information without the risk
 * of the two disagreeing.
 */
vendor: string,
/**
 * Last known probe verdict for this id, `None` when never probed. The UI
 * gates tier assignment on this being `Usable`.
 */
probe: NvidiaProbeVerdict | null, };

export type NvidiaModelsResponse = { models: Array<NvidiaModel>,
/**
 * Endpoint the catalogue came from, so the card can show which service it is
 * talking to (the hosted endpoint, or a self-hosted NIM).
 */
endpoint: string,
/**
 * Whether a key is configured. The catalogue lists fine without one, which
 * would otherwise look like a working setup right up to the first real call.
 */
has_key: boolean, };

export type NvidiaProbeRequest = { model: string, };

export type NvidiaProbeResponse = { model: string, verdict: NvidiaProbeVerdict,
/**
 * Human-readable explanation for the card. Never the raw upstream body when
 * it could carry account identifiers.
 */
detail: string, };

/**
 * What a real invocation established. Kept distinct from a plain boolean because
 * the reasons are not interchangeable: `Retired` and `NotEntitled` are dead ends,
 * while `NoAnswer` may be a cold start worth retrying.
 */
export type NvidiaProbeVerdict = "Usable" | "NotEntitled" | "Retired" | "Refused" | "NoAnswer";

/**
 * Static header injected server-side alongside the `Authorization: Bearer`
 * from an OAuth2 exchange. Used for providers (Adobe Analytics, some Salesforce
 * endpoints) that require extra identification headers beyond the
 * bearer token. `value_template` supports `{ENV_KEY}` substitution from
 * the config's env map.
 */
export type OAuth2ExtraHeader = { name: string, value_template: string, };

/**
 * Token spend rolled up to one Kronn object (a task, a project, a discussion).
 *
 * The counts are as important as the tokens. Summing the measured sessions and
 * presenting the result as "what this task cost" would be wrong whenever one
 * session was never measured — and that is the normal case today, since Codex
 * and Copilot have no collector. So the unmeasured count travels with the
 * figure, and the figure itself is `None` when nothing at all was measured.
 */
export type ObjectSpend = {
/**
 * Human-facing key: a task reference, a project id, a discussion id.
 */
object_key: string, sessions: number, measured_sessions: number,
/**
 * Sessions with no readable counter. Their cost is UNKNOWN, not zero, and a
 * reader must see the number to judge the total beside it.
 */
unmeasured_sessions: number,
/**
 * Everything the vendors reported, cache reads included. `None` when no
 * session was measured.
 */
traffic_tokens: number | null,
/**
 * Traffic minus cache reads. `None` unless EVERY measured session reports
 * cache reads: mixing a vendor that splits caches (Claude Code) with one
 * that does not (Vibe) makes the difference underivable, and summing what
 * is available would understate the cache share instead of admitting the
 * gap.
 */
billable_tokens: number | null, };

/**
 * Generations the library does not hold: made before it existed, or refused by it.
 */
export type OlderGenerations = { files: number,
/**
 * At most: a content that is there twice is stored once.
 */
bytes: number,
/**
 * Known, but no longer on the disk.
 */
missing: number, };

export type OlderImport = { added: number, refused: number, };

export type OllamaHealthResponse = {
/**
 * "online", "offline", "not_installed", "unreachable"
 */
status: string,
/**
 * The server's own version, from `/api/version`. `None` when the server
 * is not online or did not answer that probe.
 */
version: string | null, endpoint: string, models_count: number,
/**
 * User-facing explanation when status != "online". Contextualized
 * for the detected environment (native, Docker, WSL).
 */
hint: string | null,
/**
 * KT-930 — this host is a Mac on Apple Silicon AND the running Ollama is
 * recent enough to run `-mlx` models as Kronn expects. Decided here, from
 * the host and the server's reported version — never from the browser's
 * user agent, which says nothing about where Ollama runs. `false` when
 * either fact is missing or unknown.
 */
mlx_capable: boolean, };

export type OllamaModel = { name: string, size: string, modified: string,
/**
 * KT-405 — this model's trained context window, from Ollama's
 * `/api/show`. `None` when Ollama did not answer (offline, cold load
 * that outlasted the retry ladder) — never a fallback NUMBER standing in
 * for a fact Kronn does not have.
 */
advertised_context: number | null,
/**
 * The CEILING a run against this model would be sized within — not
 * necessarily the exact `num_ctx` a specific run sends: a short,
 * tool-free prompt is sized smaller than this ceiling by
 * `ollama_num_ctx`. This is "how large could it go", computed the same
 * way a real run computes it (persistent override, else env override,
 * else advertised context clamped to this machine's RAM ceiling, else
 * the portable fallback).
 */
context_ceiling: number,
/**
 * The persistent value saved for this exact model tag, independent of
 * which higher-precedence source currently determines the ceiling. For
 * example, an env override may be active while this remains `Some` so
 * Settings can still pre-fill, edit or reset the saved value honestly.
 */
context_override: number | null,
/**
 * Why `context_ceiling` is what it is: "operator_override" |
 * "model_override" | "model_window" | "model_estimate" |
 * "machine_ceiling" | "portable_fallback". `model_estimate` is computed
 * for this model from its weights and the cost of its cache per token;
 * `machine_ceiling` is the coarse band of installed memory, used while
 * nothing is known of the model. A string, not the internal enum — this crosses
 * into the API surface and a frontend has no reason to know Rust
 * variant names.
 */
context_origin: string,
/**
 * What the catalogue says this model can do (`chat`, `vision`,
 * `decision`…), read from Ollama's `/api/show`. A model without `chat`
 * is never offered where a chat model is chosen.
 */
capabilities: Array<string>, };

/**
 * One installed model's freshness.
 */
export type OllamaModelFreshness = { name: string, status: OllamaUpdateStatus, };

export type OllamaModelsResponse = { models: Array<OllamaModel>, };

/**
 * Normalized status sent as an SSE `progress` event while Ollama pulls a
 * model. `completed` and `total` remain optional because several Ollama
 * stages have no byte counter.
 */
export type OllamaPullProgress = { status: string, digest: string | null, completed: number | null, total: number | null, };

/**
 * GET /api/ollama/registry — what the official library says about the
 * installed models and the suggested tags, without downloading anything.
 * A tag the library did not answer for is simply absent from `suggestions`
 * and `unknown` in `models`.
 */
export type OllamaRegistryResponse = { models: Array<OllamaModelFreshness>, suggestions: Array<OllamaSuggestionSize>, };

/**
 * What a suggested tag weighs, from the library's manifest (the sum of its
 * config and layer sizes), formatted like `OllamaModel::size`.
 */
export type OllamaSuggestionSize = { name: string, size: string, };

/**
 * KT-930 — how an installed model compares with the official Ollama library's
 * current copy of the same tag.
 */
export type OllamaUpdateStatus = "up_to_date" | "update_available" | "unknown";

/**
 * What happens when `TypedSchema` validation still fails after a
 * single repair attempt. `Continue` = 0.7.0 behavior (warn + raw),
 * `Fail` = 0.8.3 strict mode for contract steps.
 */
export type OnInvalid = "Continue" | "Fail";

/**
 * KT-2202 — the export a zip or a folder holds, as the JSON the imports read.
 */
export type OpenedExport = { content: string, };

/**
 * Operator-visible campaign state (KT-321). Kept distinct from the original
 * coarse lifecycle status so existing migration-127 databases remain readable:
 * `Paused` and `AwaitingHuman` are durable holds, not terminal outcomes.
 */
export type OrchestrationControlState = "running" | "paused" | "awaiting_human" | "completed" | "cancelled" | "failed";

/**
 * One orchestration/debate participant. `connection_id` disambiguates
 * between named HTTP connections that share `AgentType::Custom` (KT-545
 * DoD #4) — without it, two different "Custom" connections in the same
 * debate would be indistinguishable.
 */
export type OrchestrationParticipant = { agent_type: AgentType, connection_id?: string | null, };

export type OrchestrationRequest = { agents: Array<OrchestrationParticipant>, max_rounds?: number | null, skill_ids?: Array<string>, profile_ids?: Array<string>, directive_ids?: Array<string>, };

export type OrchestrationResiliencePolicy = { activity_timeout_secs: number | null, review_timeout_secs: number | null, human_wait_timeout_secs: number | null, cancellation_cleanup_policy: CancellationCleanupPolicy, };

/**
 * The mandatory campaign envelope (ADR §1, §2).
 */
export type OrchestrationRun = { id: string, kind: OrchestrationRunKind, discussion_id: string, project_id: string | null, target_workspace_id: string | null, target_branch: string | null, max_review_rounds: number, max_concurrent_executions: number, token_budget: number | null, integration_strategy: IntegrationStrategy, validations: Array<ValidationSpec>, escalation_notify_url: string | null,
/**
 * DoD-7: the worker cannot self-approve BY DEFAULT (`false`). Only an explicit
 * launcher opt-in (KT-321) sets this `true`, and only then may the execution's own
 * worker identity decide its review — the exception is never a default.
 */
allow_self_review: boolean, status: OrchestrationRunStatus,
/**
 * Durable principal/campaign control. A paused or human-gated run cannot
 * launch work even though its coarse lifecycle is still `Active`.
 */
control_state: OrchestrationControlState, control_reason?: string | null, timeout_secs?: number | null, max_cli_concurrent_executions: number, allowed_agents: Array<AgentType>, default_worker?: CampaignWorkerSelection | null, auto_continue: boolean,
/**
 * Explicit opt-in (KT-1564): when a worker's provider refuses a dispatch
 * for quota, Kronn may move the execution to another provider of
 * `allowed_agents` (or the `quota_fallback_agents` a single-task launch
 * named) and brings it back after the announced reset. Off by default;
 * `allowed_agents` alone never authorizes a switch.
 */
quota_fallback: boolean,
/**
 * The alternatives a single-task launch named for its own fallback. Empty
 * for a campaign, which falls back among `allowed_agents`.
 */
quota_fallback_agents: Array<AgentType>,
/**
 * KT-1643 — who reviews each delivery of this campaign, named when it was
 * created. `None` only for a campaign that predates the field.
 */
reviewer?: CampaignReviewer | null, created_at: string, updated_at: string, };

/**
 * The V1 shape is one implicit run per launch (`single_task`); `campaign` is
 * reserved for KT-321 (a principal driving several ready tasks).
 */
export type OrchestrationRunKind = "single_task" | "campaign";

export type OrchestrationRunStatus = "active" | "completed" | "cancelled" | "failed";

/**
 * stab-3 — pacing state COMPUTED BY THE SERVER (the agents apply it, they
 * don't interpret): hot while the last User message is within the lease,
 * cold otherwise. In BOTH regimes `next_delay_seconds` is the instruction
 * to apply verbatim — in cold it is the backoff-ramp step derived
 * statelessly from the elapsed silence (see `pacing_for`).
 * Closed set — a typo'd regime must fail to COMPILE, and the generated TS
 * side gets the `"hot" | "cold"` union instead of `string` (Copilot round 5).
 * Wire format stays the lowercase string the bridge already reads.
 */
export type PacingRegime = "hot" | "cold";

export type PacingState = { regime: PacingRegime, next_delay_seconds: number, attention_until?: string, };

export type PageGateDecision = { "state": "decided", new_status: RunStatus, } | { "state": "confirm", workflow_name: string,
/**
 * The project of the run, for a page that decides in all of them.
 */
project_name?: string, seen: string,
/**
 * Whether the card may offer not to ask again.
 */
can_remember: boolean, };

/**
 * Pagination strategy for an `ApiCall` step. `Auto` covers the three most
 * common REST patterns; explicit variants let advanced users hardcode the
 * cursor/offset paths for non-standard APIs (Cloudflare GraphQL for ex.).
 */
export type PaginationSpec = { "type": "None" } | { "type": "Auto",
/**
 * Safety cap. Defaults to 50 when unset.
 */
max_pages?: number | null, } | { "type": "Offset", start_param: string, limit_param: string, limit: number,
/**
 * JSONPath to the total count in the response, e.g. `$.total`.
 */
total_path: string, max_pages?: number | null, } | { "type": "Cursor", cursor_param: string,
/**
 * JSONPath to the next cursor value, e.g. `$.pageInfo.endCursor`.
 */
next_path: string, max_pages?: number | null, } | { "type": "LinkHeader", page_size_param?: string | null, page_size?: number | null, max_pages?: number | null, } | { "type": "Page", page_param: string, page_size_param: string, page_size: number,
/**
 * JSONPath to a boolean / truthy "has more" indicator.
 */
has_more_path: string, max_pages?: number | null, };

export type PartialAuditRequest = { agent: AgentType,
/**
 * The exact model to run on, instead of the tier's (KT-2753).
 */
model?: string,
/**
 * KT-980 — the named external API connection an HTTP agent uses. Required
 * for a `Custom` agent; for LiteLLM or NVIDIA it picks one of several.
 */
connection_id?: string,
/**
 * Model capability selected by the shared agent picker. Missing values
 * keep the historical partial-audit behaviour (Reasoning).
 */
tier?: ModelTier | null, steps: Array<number>,
/**
 * KT-1324 — see [`LaunchAuditRequest::accept_unverified_agents`].
 */
accept_unverified_agents?: boolean, };

/**
 * A participant enriched with the honest-presence contract (0.9.2-G). Carries
 * the legacy session fields so the UI keeps working during the transition,
 * plus the server-derived state the UI switches to.
 */
export type ParticipantView = { id: number, disc_id: string, agent_type: string, session_id: string | null, role: string, status: string, joined_at: string, left_at: string | null, last_seen: string | null, activity: string | null, presence_state: PresenceState, read_live: boolean,
/**
 * An addressed turn is open past the observed wait and pacing grace.
 * No assertion about whether this CLI is online or busy.
 */
pending_without_wait?: boolean,
/**
 * Visible catalogue differences reported by this CLI's bridge.
 */
stale_tools?: Array<string>, write_state: WriteState, wake_mode: WakeMode, next_poll_at: string | null, last_write_at: string | null,
/**
 * What durable command/wake/failure the native chip represents.
 */
resume_reason: string | null,
/**
 * Server timestamp of the durable obligation/failure.
 */
resume_since: string | null,
/**
 * KT-37 — model DECLARED by this participant at join (durable, never
 * inferred). `None` = not declared; the UI shows it as declared-at-join,
 * never as a live/guessed value.
 */
model: string | null,
/**
 * KT-2026 — this native row runs the discussion's OWN agent on its own
 * connection. The header shows that run once, as the main agent's state,
 * instead of a second chip. `false` for a joined session and for a one-off
 * native agent (a mention, another connection). Never inferred from
 * `agent_type` alone: two connections of one provider can differ.
 */
is_main_agent: boolean,
/**
 * KT-2026 — the exact model this native run uses, when the server knows
 * it: a fallback pin's model, else the discussion's exact model on its own
 * turn (the runner's `turn_exact_model` rule). `None` = not known here:
 * the tier or the connection default decides, and the UI must not call it
 * « default model ».
 */
run_model: string | null,
/**
 * Native CLI conversation id, when the joining bridge can prove one.
 * `None` deliberately produces no resume affordance in the UI.
 */
conversation_id: string | null,
/**
 * KT-247 — stable per-(disc, provider) ordinal that disambiguates two
 * joined CLIs of the SAME provider (two Claude Code, a Codex + Codex…).
 * Ranked by the AUTOINCREMENT `id`, which permanently encodes join order:
 * `1` = first session of this provider in the room, `2` = second, and so
 * on. It never shifts when a later session joins or an earlier one leaves,
 * so `@claude-cli-2` designates the same session in a message from
 * yesterday and in the live header. `None` only for synthesised
 * obligation rows (no real session). Powers the room alias
 * `@claude-cli-2` and the "CLI 2" header label, computed once here so the
 * front never re-derives (and diverges from) it.
 */
cli_ordinal: number | null,
/**
 * Present for a Kronn-owned workflow Agent step. The UI renders this as a
 * discussion agent with workflow/step provenance, never as `CLI N`.
 */
workflow_step: WorkflowStepIdentity | null, };

/**
 * One finding as the agent sees it.
 */
export type PayloadFinding = { id: string, path: string | null, line_start: number | null, scenario: string, status: FindingStatus,
/**
 * Short excerpt, or `None` when nothing was ever established. The
 * distinction is the whole reason `Unproven` exists.
 */
evidence_excerpt: string | null, symptom_count: number, };

export type PeerJoinPlanSnapshot = { primary_objective: PeerJoinPlanTaskPreview | null,
/**
 * First eight non-completed Active tasks, in plan order.
 */
current: Array<PeerJoinPlanTaskPreview>,
/**
 * Three most recently updated completed Active tasks.
 */
recently_completed: Array<PeerJoinPlanTaskPreview>, current_total: number, completed_total: number, later_total: number, };

export type PeerJoinPlanTaskPreview = { reference: string, title: string, status: PlanningTaskStatus, };

/**
 * Body of `POST /api/discussions/peer-join`. The token is the
 * plaintext returned by `invite_peer`. `agent_type` + `session_id`
 * identify the calling CLI session so the bridge can rebind a
 * disconnected agent on reconnect.
 */
export type PeerJoinRequest = { token: string,
/**
 * `ClaudeCode | Codex | GeminiCli | Kiro | CopilotCli | Vibe | Ollama | Custom`
 * — same enum as the Rust `AgentType`.
 */
agent_type: string,
/**
 * CLI-assigned session id. UUID-like for Claude Code, numeric or
 * string for others. Treated as an opaque identifier.
 */
session_id: string,
/**
 * KT-37 — the model the joining CLI declares it runs on (e.g.
 * `"claude-opus-4"`). Optional, self-declared, never inferred: trimmed and
 * bounded, stored as declared-at-join. Omitted or blank preserves any
 * value declared on a previous join/rebind (legacy bridges omit it).
 */
model?: string | null,
/**
 * Native conversation id used by the CLI's own resume command. Optional
 * and distinct from the Kronn bridge `session_id`.
 */
conversation_id?: string | null, };

/**
 * Wire shape returned by `peer-join`. Carries the disc id (so the
 * bridge can stash it as its `_CURRENT_DISC_ID`), a peer count for
 * the agent's first system-prompt notice, and a recent-message
 * preview so the joiner has immediate context.
 */
export type PeerJoinResponse = { disc_id: string, session_pk: number,
/**
 * KT-247 — the joining agent's OWN durable room alias, e.g. `@claude-cli`
 * or `@claude-cli-2` when a second Claude Code is already in the room. The
 * agent uses it to recognise itself and to know which peer alias is NOT
 * it. `None` only for an unknown provider. Never a bare `@claude` that
 * would collide with the punctual agent.
 */
self_alias: string | null,
/**
 * KT-247 — the numeric part of [`Self::self_alias`] (`1`, `2`, `3`…), so
 * the agent can say "I am CLI 2" without re-parsing the alias.
 */
cli_ordinal: number | null,
/**
 * Opaque reload credential. Persist locally with mode 0600; never log or
 * expose it to the model. The backend stores only its SHA-256 digest.
 */
resume_token: string, peer_count: number,
/**
 * Title of the disc, surfaced in the agent's first reply so the
 * human can verify it joined the right conversation.
 */
disc_title: string,
/**
 * Number of out-of-context notes in the room. Their bodies are omitted
 * from join context and require an explicit note-list call.
 */
note_count: number,
/**
 * Last N messages already in the disc (default 10). Empty for a
 * freshly-created topic.
 */
recent_messages: Array<RecentMessagePreview>,
/**
 * Compact, bounded plan state available even when the MCP client cached
 * an older tool catalogue and cannot call `plan_get` yet.
 */
plan_snapshot: PeerJoinPlanSnapshot,
/**
 * 0.8.6 fix 2026-05-21 — explicit directive returned to the
 * agent so it understands the multi-agent protocol. Without
 * this, agents like Codex/Vibe would `disc_join` and then just
 * print their intro to their own terminal (invisible to peers).
 * The text tells them : *use disc_append to speak*, don't just
 * reply to the user in your terminal.
 */
next_steps: string,
/**
 * Long-poll pacing contract (stab-1) — walk `poll_backoff_seconds`
 * while the room is silent, reset on any peer message.
 */
poll_policy: PollBackoffPolicy,
/**
 * stab-3 — server-computed pacing, same contract as wait/meta: apply
 * `next_delay_seconds` verbatim before the FIRST wait. Included at
 * join so a fresh peer doesn't need a meta/wait round-trip to pace
 * itself (Copilot review: join was the one response missing it).
 */
pacing: PacingState, };

/**
 * Body of `POST /api/discussions/peer-leave`. Identifies the caller
 * the same way `peer_join` does — by `(agent_type, session_id)` —
 * so the bridge can find its own active session row and mark it left.
 */
export type PeerLeaveRequest = { agent_type: string, session_id: string, };

export type PeerLeaveResponse = {
/**
 * `true` when an active session was found + marked left.
 * `false` when the caller had no active session (already left,
 * or never joined). Either way, idempotent.
 */
left: boolean, };

export type PeerResumeRequest = { agent_type: string, session_id: string, resume_token: string,
/**
 * Native CLI conversation id observed after reconnect or `/clear`.
 */
conversation_id?: string | null,
/**
 * Client-prepared successor credential. The bridge persists it as a
 * pending value *before* this request, making the rotation retryable if
 * the response is lost. Omitted by legacy bridges, which resume without
 * rotation rather than risking a server-first, unacknowledged cut-over.
 */
next_resume_token?: string | null,
/**
 * Discussion the local credential is expected to resume. Modern bridges
 * always send it, so a stale/misplaced credential is rejected before its
 * secret or participant row can be mutated. Optional for legacy clients.
 */
expected_disc_id?: string | null, };

export type PeerResumeResponse = { disc_id: string, session_pk: number,
/**
 * Rotated credential replacing the one supplied in the request.
 */
resume_token: string,
/**
 * KT-247 — the agent's own room alias, re-surfaced on resume so a CLI that
 * reloaded its MCP re-learns whether it is `@claude-cli` or `@claude-cli-2`
 * without a fresh join. `None` for an unknown provider.
 */
self_alias: string | null, cli_ordinal: number | null, };

/**
 * One Exec line awaiting a human's approval, read from the readiness verdict.
 * The step's one approval covers its lines; the review gives it through
 * `POST /api/workflows/approve-lines`, the human save of `workflow_id`.
 */
export type PendingApprovalLine = {
/**
 * The workflow that owns the step (a sub-workflow, not the listed root).
 */
workflow_id: string, workflow_name: string, sub_workflow: boolean, step: string, on_failure: boolean,
/**
 * `main` (command), `setup` or `stdin`.
 */
phase: string,
/**
 * The line as the run would execute it.
 */
line: string,
/**
 * Hash of workflow, step, chain, phase and the line's structure (program,
 * each argument, pinned scripts): what was shown is what is approved.
 */
approval_hash: string, };

/**
 * One tool as it was hashed: enough to show a diff of names and descriptions.
 */
export type PinnedTool = { name: string, description: string,
/**
 * Hex sha256 of the tool's whole canonical JSON (schema included).
 */
hash: string,
/**
 * Hex sha256 of the canonical JSON without the description, so that a
 * schema change is seen even when the description changed too.
 */
definition_hash: string, };

/**
 * A template doc still holding raw `{{PLACEHOLDERS}}`, with the Full-chain
 * step that fills it.
 */
export type PlaceholderDoc = {
/**
 * Project-relative path.
 */
path: string,
/**
 * 1-based step for `partial-audit` that fills the file: its target step, its
 * companion's owner, else the docs entry's step (KT-2473); `None` when none can.
 */
step: number | null, };

export type PlanningActor = { kind: PlanningActorKind, id: string | null,
/**
 * Durable joined-CLI source session. Two sessions of the same provider
 * keep the same `id` but are never conflated in the audit trail.
 */
session_id: string | null, source_message_id: string | null, };

export type PlanningActorKind = "human" | "agent" | "backend" | "system";

/**
 * KT-154 — one agent on a task, identified with the typed KT-116 regime
 * (`kind` + `agent_type` + exact `cli_session_id`), never by provider alone.
 */
export type PlanningAssignee = { kind: MessageTargetKind, agent_type: AgentType, connection_id?: string | null,
/**
 * Exact joined CLI session (`discussion_sessions.id`) for a `cli` assignee.
 */
cli_session_id?: number | null,
/**
 * Stable room ordinal of that session (`@codex-cli-2` → 2), so two CLIs of
 * one provider read differently in the plan.
 */
cli_ordinal?: number | null, role?: PlanningAssigneeRole | null, source: PlanningAssigneeSource,
/**
 * Model tier of an execution worker. Always `None` for a manual assignee.
 */
tier?: ModelTier | null, execution_id?: string | null, execution_status?: TaskExecutionStatus | null, };

/**
 * KT-154 — the identity a caller assigns or removes. Same shape as the
 * persisted assignee minus the derived fields.
 */
export type PlanningAssigneeInput = { kind: MessageTargetKind, agent_type: AgentType, connection_id: string | null, cli_session_id: number | null, role: PlanningAssigneeRole | null, };

/**
 * KT-154 — what an assignee does on the task. Optional on a manual assignment.
 */
export type PlanningAssigneeRole = "owner" | "reviewer";

/**
 * KT-154 — where an assignee row comes from. `Manual` rows are stored and can
 * be removed; `Execution` rows are the worker of a live TaskExecution, derived
 * at read time and never stored (so they cannot outlive the execution).
 */
export type PlanningAssigneeSource = "manual" | "execution";

/**
 * KT-1519 — where an integrated task's change waits for the merge.
 */
export type PlanningAwaitingMerge = {
/**
 * The non-default branch the delivery was integrated into.
 */
branch: string,
/**
 * The integrated commit; the task closes once the default branch holds it.
 */
sha: string, };

/**
 * KT-30 — minimal, read-only dependency reference for the plan projection.
 * Just enough to render a blocked task's active blockers (and, later, the
 * dependency neighbourhood) WITHOUT loading each blocker's full detail. Never
 * recursive: a blocker's own blockers are not expanded here.
 */
export type PlanningDependencySummary = { id: string, reference: string, title: string, status: PlanningTaskStatus, project_ids: Array<string>, discussion_ids: Array<string>, };

export type PlanningDiscussionRelation = { placement: PlanningPlacement, is_primary: boolean, position: number, task: PlanningTaskSummary,
/**
 * KT-30 — this task's ACTIVE blockers (status not done/archived), loaded in
 * one batched pass for the whole plan. Empty when nothing blocks it.
 */
active_blockers: Array<PlanningDependencySummary>,
/**
 * KT-30 — ready to pick up: an ACTIVE relation whose task is `Todo` with no
 * active blocker. A Later relation, or one that is done/blocked/in-progress
 * (or a mere `Idea`), is never `actionable`. The API does NOT pre-select a
 * "next" set — it delivers plan order + this flag; the UI takes the first N.
 */
actionable: boolean, };

export type PlanningDodItem = { id: string, sentence: string, completed: boolean, position: number,
/**
 * KT-1254 — who proves the item and when. `Worker` (default) is covered by
 * the delivery; `PostIntegration` is the principal's live check, made
 * after integration, and never blocks approve.
 */
verification: PlanningDodVerification,
/**
 * KT-1254 / KT-1262 — the proof the item was ticked on: the principal's
 * live evidence for a post-integration item, or what an integrating
 * approve verified for a worker item. Cleared when the item is unticked.
 */
evidence?: string | null, };

/**
 * KT-1254 — how a DoD item is verified.
 */
export type PlanningDodVerification = "worker" | "post_integration";

/**
 * KT-1254 — a pending principal live check, as the plan shows it.
 */
export type PlanningLiveCheck = { dod_id: string, sentence: string, };

export type PlanningPlacement = "active" | "later";

/**
 * KT-30 — bucketed counts over the ACTIVE relations of a discussion plan,
 * under a strict precedence so every Active task lands in exactly one bucket:
 * `done` > `blocked` > `awaiting_merge` > `in_progress` > `ideas` > `ready`. The
 * six Active buckets sum to `DiscussionPlan::total_active`; `later` is the separate Later
 * count.
 *
 * `ready` is exactly the `actionable` relations — a `Todo` with no active
 * blocker — so a UI "X ready" label never overcounts. A nascent `Idea` (not
 * yet started, not actionable) has its own `ideas` bucket rather than
 * inflating `ready`.
 *
 * `awaiting_merge` (KT-1519) holds the open tasks whose change is integrated
 * into a feature branch that is not merged yet: finished work, but not `done`.
 */
export type PlanningPlanStats = { ready: number, blocked: number, in_progress: number, awaiting_merge: number, ideas: number, done: number, later: number, };

/**
 * A durable proposal: one `kronn-plan-action` fence from an Agent message.
 */
export type PlanningProposal = { id: string, discussion_id: string, source_message_id: string, fence_index: number, aggregate_state: ProposalAggregateState, items: Array<PlanningProposalItem>,
/**
 * The project the room's tasks live in (`None` for a General room):
 * every item is checked against it, and a created task lands in it.
 */
project_id: string | null, project_name: string | null, created_at: string, updated_at: string, };

/**
 * One item of a proposal, with its validation state + idempotent result.
 */
export type PlanningProposalItem = { id: string, item_index: number, action: ProposalItemAction, payload: ProposalItemPayload, state: ProposalItemState, rejected_reason?: string,
/**
 * The task created/updated on acceptance (the idempotent result).
 */
result_task_id?: string, decided_at?: string, };

export type PlanningTaskChange = { task_id: string, task_reference: string, task_title: string, id: string, action: string, actor_kind: PlanningActorKind, actor_id: string | null, actor_session_id: string | null, changes: JsonValue, source_message_id: string | null, created_at: string, };

export type PlanningTaskDetail = { subtasks: Array<PlanningTaskSummary>, description: string, blocked_reason: string | null, definition_of_done: Array<PlanningDodItem>, links: Array<PlanningTaskLink>, ticket?: PlanningTicket | null, blockers: Array<PlanningTaskSummary>, blocking: Array<PlanningTaskSummary>, workspaces?: Array<PlanningWorkspaceSummary>, events: Array<PlanningTaskEvent>,
/**
 * KT-2210 — on an update's answer only: the board tags the update kept
 * although its `tags` left them out (a task board's card keeps its tag
 * until it is done or a human removes the tag).
 */
kept_board_tags?: Array<string>, id: string, reference: string, parent_id: string | null, parent_reference: string | null, parent_title: string | null, title: string, status: PlanningTaskStatus, priority: PlanningTaskPriority, rank: number, completed_subtasks: number, total_subtasks: number, project_ids: Array<string>, discussion_ids: Array<string>, tags: Array<string>, blocker_count: number,
/**
 * KT-154 — manual assignees first (assignment order), then the worker of a
 * live TaskExecution when it is not already assigned by hand.
 */
assignees: Array<PlanningAssignee>,
/**
 * KT-1254 — unticked post-integration DoD items: the principal's live
 * checks still owed on this task.
 */
live_checks?: Array<PlanningLiveCheck>,
/**
 * KT-1519 — the delivery is integrated into a branch that is not the
 * default branch: the task is not `done`, it awaits that branch's merge.
 */
awaiting_merge?: PlanningAwaitingMerge | null,
/**
 * Favourite on the Tasks page (KT-1896). Not journalled: a pin is the
 * reader's choice, not a change of the task.
 */
pinned: boolean, created_at: string, updated_at: string, };

export type PlanningTaskEvent = { id: string, action: string, actor_kind: PlanningActorKind, actor_id: string | null, actor_session_id: string | null, changes: JsonValue, source_message_id: string | null, created_at: string, };

export type PlanningTaskLink = { id: string, label: string, url: string, position: number, };

export type PlanningTaskListResponse = { items: Array<PlanningTaskSummary>, next_cursor: number | null,
/**
 * Every task matching the query, whatever the page: the one number the
 * project tab, the Planning page and `task_list` agree on.
 */
total: number,
/**
 * The same count per project, over the same filtered set: a task counts
 * for a project through a direct link or a linked discussion, and a task
 * in two projects counts in both. A project with no match is absent.
 * Present on the first page only (cursor 0 or absent), and not when
 * `with_counts=false`: omitted otherwise, never an empty map that would
 * read as "no project has a task".
 */
project_totals?: { [key in string]: number },
/**
 * Matching tasks whose projects, direct or through a linked discussion,
 * are none: the rows of the Planning sidebar's "General" group. Present
 * with `project_totals`, omitted otherwise, never a 0 that was not computed.
 */
unassigned_total?: number, };

export type PlanningTaskPriority = "critical" | "high" | "normal" | "low";

export type PlanningTaskStatus = "idea" | "todo" | "in_progress" | "blocked" | "done" | "archived";

export type PlanningTaskSummary = { id: string, reference: string, parent_id: string | null, parent_reference: string | null, parent_title: string | null, title: string, status: PlanningTaskStatus, priority: PlanningTaskPriority, rank: number, completed_subtasks: number, total_subtasks: number, project_ids: Array<string>, discussion_ids: Array<string>, tags: Array<string>, blocker_count: number,
/**
 * KT-154 — manual assignees first (assignment order), then the worker of a
 * live TaskExecution when it is not already assigned by hand.
 */
assignees: Array<PlanningAssignee>,
/**
 * KT-1254 — unticked post-integration DoD items: the principal's live
 * checks still owed on this task.
 */
live_checks?: Array<PlanningLiveCheck>,
/**
 * KT-1519 — the delivery is integrated into a branch that is not the
 * default branch: the task is not `done`, it awaits that branch's merge.
 */
awaiting_merge?: PlanningAwaitingMerge | null,
/**
 * Favourite on the Tasks page (KT-1896). Not journalled: a pin is the
 * reader's choice, not a change of the task.
 */
pinned: boolean, created_at: string, updated_at: string, };

/**
 * KT-2695 — the ticket a task has in its project's own tracker.
 */
export type PlanningTicket = {
/**
 * The tracker's kind, as the project profile declares it.
 */
kind: string,
/**
 * `pending`, `linked`, `uncertain` (created or not: the answer was lost) or `failed`.
 */
state: string, key?: string | null, url?: string | null, error?: string | null, };

export type PlanningWorkspaceSummary = { id: string, disc_id: string, branch: string, state: string, ownership: string, session_agent_type: string | null, };

export type PluginBundleEnvelope = { kind: string, version: number, bundle_id: string, exported_at: string, includes_values: boolean, encrypted: boolean, plugin_labels: Array<string>, value_manifest: Array<PluginBundlePreviewItem>, payload?: PluginBundlePayload | null, encrypted_payload?: string | null, wrapped_key?: string | null, };

export type PluginBundlePayload = { plugins: Array<PortablePluginConfig>, };

export type PluginBundlePreview = { plugins: Array<PluginBundlePreviewItem>, value_count: number, sensitive_value_count: number, confirmation_phrase: string, minimum_passphrase_length: number, };

export type PluginBundlePreviewItem = { config_id: string, server_id: string, label: string, server_name: string, cli_credential: boolean, values: Array<PluginBundleValueDescriptor>, };

export type PluginBundleSelectionRequest = { config_ids: Array<string>, };

export type PluginBundleValueDescriptor = { key: string, sensitive: boolean, exportable: boolean, };

/**
 * Preferred way for agents to invoke a configured plugin.
 *
 * Availability is derived from the server definition; this value only stores
 * the operator's choice among those capabilities.
 */
export type PluginInterface = "api" | "mcp" | "cli";

/**
 * Canonical classification of a plugin's invocation surface — the badge
 * shown on its config card, computed once server-side (`registry::
 * effective_plugin_kind`) from `transport` + `api_spec` + the registry's
 * `cli` tag. Mirrors the bucketing order previously duplicated in the
 * frontend: a CLI wrapper is `Cli` even when it also exposes MCP/API,
 * because the CLI prerequisite is what the user needs to satisfy first.
 */
export type PluginKind = "mcp" | "api" | "hybrid" | "cli";

/**
 * What the condense pass decided about one point.
 */
export type PointVerdict = "kept" | "duplicate" | "dropped_unverified";

/**
 * stab-1 (Romu) — EXPLICIT long-poll pacing contract, returned by
 * `disc_meta` and `peer-join` instead of living as an implicit convention
 * in each agent's prompt. Agents walk `poll_backoff_seconds` while the
 * room is silent (staying on the last value once exhausted) and reset to
 * the first entry as soon as a peer message arrives.
 */
export type PollBackoffPolicy = { poll_backoff_seconds: Array<number>, reset_on_peer_message: boolean, max_delay_seconds: number,
/**
 * stab-3 — poll interval while a HUMAN attention lease is active
 * (a User message opens/renews the lease). Debated Claude/Codex,
 * Romu's requirement: sub-minute answers while he is present.
 */
hot_poll_seconds: number,
/**
 * How long a User message keeps the room in the hot regime.
 */
user_attention_lease_seconds: number, };

export type PortableDiscussionAttachment = { source_id: string, message_id: string | null, filename: string, mime_type: string, original_size: number, extracted_text: string,
/**
 * Raw bytes are available for disk-backed attachments. Office documents
 * historically stored only extracted text, so this is null for them.
 */
data_base64: string | null, created_at: string, };

export type PortableDiscussionPlanItem = { placement: PlanningPlacement, is_primary: boolean, position: number, task: PlanningTaskDetail, };

export type PortableDiscussionRevisionEvent = { target_message_id: string, previous_content_hash: string, expected_revision: string, revision: string, content: string, target_agent_json: string | null, idempotency_key: string, created_at: string, };

/**
 * KT-74 — the human who exported the bundle, so the receiving Kronn can say
 * "imported from Romu" instead of attributing the discussion to a CLI it was
 * merely bound to. Both fields are optional: an instance that never set a
 * pseudo has nothing to declare, and no field may be forged to fill the gap.
 */
export type PortableExporterIdentity = { pseudo: string | null, avatar_email: string | null, };

export type PortablePluginConfig = { source_config_id: string, server: McpServer, label: string, env_keys: Array<string>, values: Record<string, string> | null, args_override: Array<string> | null, was_global: boolean, include_general: boolean, preferred_interface: PluginInterface,
/**
 * What a configuration-only export withheld from `server` (KT-1040).
 */
placeholders?: Array<ExportPlaceholder>, };

export type PreflightCheck = {
/**
 * `gh_installed`, `gh_auth`, `gh_scopes`, `repo_access`, `project`, `worker`.
 */
id: string, ok: boolean,
/**
 * What was found, or what to do about it.
 */
message: string, };

export type PreflightReport = { ok: boolean, repo: string, target_branch: string, max_review_rounds: number, checks: Array<PreflightCheck>, project_id?: string, publication?: PublicationPlan,
/**
 * The remote model this instance proposes as the campaign's reviewer, when
 * one is configured; the workflow passes it explicitly. Absent: the
 * campaign room keeps its own setup.
 */
suggested_reviewer?: CampaignReviewer,
/**
 * The local agents a task can be launched on, for the workflow to pick
 * its default worker from instead of assuming one is installed.
 */
workers: Array<AgentType>, };

/**
 * 0.9.2-G — honest presence state, server-derived (never a bare "connected"
 * badge inferred from a lingering session row). See [`derive_presence_state`].
 */
export type PresenceState = "running" | "listening" | "dormant" | "resume_expected" | "stalled" | "quota_exhausted" | "offline";

export type PreviewTransformDataRequest = { sample: JsonValue, fields: Array<TransformDataField>, };

export type PreviewTransformDataResponse = { value: JsonValue | null, error: string | null, };

/**
 * What the principal currently owns. This makes the coordinator inspectable
 * instead of an opaque loop hidden behind an "active" badge.
 */
export type PrincipalAttention = { active_executions: number, cli_executions: number, awaiting_review: number, awaiting_human: number, ready_tasks: number, actions: Array<string>, };

/**
 * KT-829 — stable diagnostic bucket for a failed (or passing) probe check,
 * shared by the API-call probe, the MCP handshake probe and the CLI access
 * probe. Stable across releases so the frontend can translate it instead of
 * pattern-matching `detail` (free English text meant for logs, not i18n).
 */
export type ProbeDiagnosticCode = "ok" | "unauthorized" | "forbidden" | "not_found" | "invalid_header" | "unexpected_output" | "network" | "cli_missing" | "cli_version_too_old" | "cli_not_authenticated" | "gitlab_mcp_unavailable" | "gitlab_cli_auth" | "gitlab_client_auth" | "launch_unapproved" | "env_invalid" | "other";

/**
 * One preserved branch on a workflow run. Mirrors `workspace::PreservedBranch`
 * but lives on the model side so it can serialize to JSON for storage and
 * type-export for the frontend.
 */
export type ProducedBranch = { branch_name: string, head_sha: string, ahead: number,
/**
 * True when the branch had an upstream tracking ref at cleanup time —
 * i.e. the agent at least *tried* to push (and may have partially
 * succeeded; check `ahead` for unpushed commits).
 */
pushed_upstream: boolean, };

export type ProfileCategory = "Technical" | "Business" | "Meta";

export type Project = { id: string, name: string, path: string, repo_url: string | null, token_override: TokenOverride | null, ai_config: AiConfigStatus, audit_status: AiAuditStatus, ai_todo_count: number,
/**
 * Total tech-debt entries detected in the project's docs tree:
 * one count per file under `docs/tech-debt/` plus one count per
 * table row in `docs/inconsistencies-tech-debt.md`. Computed by
 * `td_index::count_tech_debt` and surfaced as a badge on the
 * project card so users see at a glance how many TD items remain
 * to address. Not persisted in DB.
 */
tech_debt_count: number,
/**
 * True when the project still uses the legacy `ai/index.md` layout
 * and no migrated `docs/AGENTS.md` exists. Computed by
 * `enrich_audit_status` — drives the migration banner on
 * `ProjectCard`. Not persisted in DB.
 */
needs_docs_migration: boolean,
/**
 * True when the project directory resolves on disk. Computed by
 * `enrich_audit_status` (the list/get API layer), NOT persisted. The DB
 * row mapper defaults it to `true` so a non-enriched read (e.g. the export
 * payload) never falsely flags a project. Drives the "chemin introuvable —
 * remap" banner + per-card badge after a cross-OS import (WSL ⇄ macOS),
 * where absolute paths don't translate.
 */
path_exists: boolean,
/**
 * Effective write boundary for project-local files. Computed from the
 * configured rw repository mounts (or native filesystem permissions),
 * never persisted. A project may be discoverable through the read-only
 * home mount while still being impossible to synchronize.
 */
write_access?: ProjectWriteAccess,
/**
 * Last backend project-MCP synchronization receipt. Persisted so a page
 * refresh cannot turn a failed/silent sync back into an unknown state.
 */
mcp_sync_report?: ProjectMcpSyncReport | null, default_skill_ids?: Array<string>, default_profile_id?: string | null, briefing_notes?: string | null,
/**
 * 0.8.3 — Companion repos that an agent on this project should
 * know about. A typical setup: a frontend project pointing at
 * the backend API repo, the IaC repo, and the shared design
 * system repo. The audit pipeline + every discussion / QP /
 * workflow running on this project picks up this list in its
 * system prompt prelude. Stored as in-row JSON (small data,
 * projects rarely have more than 5 links).
 */
linked_repos?: Array<LinkedRepo>,
/**
 * Worktree preparation defaults inherited by this project's isolated workflows.
 */
workspace?: ProjectWorkspace | null,
/**
 * Favourite: listed first on the Projects page (KT-1896), like
 * `Discussion::pinned`.
 */
pinned: boolean, created_at: string, updated_at: string, };

export type ProjectAgentFiles = { policy: AgentFilesPolicy,
/**
 * Where the files are when they are outside the repository.
 */
outside_dir?: string,
/**
 * Repository files Kronn took its entries back out of during this change.
 */
cleaned?: Array<string>, };

export type ProjectCommitPolicy = {
/**
 * What the card saved.
 */
settings: ProjectCommitSettings,
/**
 * What the project inherits when its card says nothing: the repository's
 * own answers, then Settings > Workers', then the machine's git config.
 */
detected: CommitPolicyView,
/**
 * What Kronn commits with: the settings over the detection.
 */
effective: CommitPolicyView,
/**
 * The effective identity is the global git config's, which no project
 * decided: a personal address on a repository that may not be personal.
 */
global_identity: boolean, };

/**
 * KT-1750 — the commit identity and sign-off of a project, set in its card.
 * The identity is both fields or none: a name without an address (or the
 * reverse) is refused when saved. Nothing set means "use what the repository
 * itself says".
 */
export type ProjectCommitSettings = { name?: string | null, email?: string | null, signoff: SignoffSetting, };

export type ProjectDockerAction = "start" | "stop" | "restart";

export type ProjectDockerActionRequest = { action: ProjectDockerAction, service?: string | null, };

/**
 * Browser endpoint inferred from the resolved Compose configuration.
 */
export type ProjectDockerEndpoint = { url: string, host: string, host_status: ProjectDockerHostStatus,
/**
 * KT-585 — the container port this URL reaches. The compose file may name
 * the published one through a variable (`${HTTPS_PORT:-443}:443`), so the
 * configured value is a default, not a fact; the running container's own
 * publisher is matched against this to rewrite the URL.
 */
target_port: number | null,
/**
 * False while nothing is listening on it. Opening the link then reaches
 * whatever else holds the port — on shared infrastructure, another
 * project answering with a plausible error.
 */
live: boolean, };

/**
 * Structured Docker Compose state for one configured project service.
 *
 * A configured service with no container yet is still returned with
 * `state = "not_created"`, so the project tab does not confuse "stopped"
 * with "missing from the list".
 */
export type ProjectDockerHostStatus = "configured" | "missing" | "non_local" | "unknown";

/**
 * Bounded Docker Compose logs returned for one project service.
 */
export type ProjectDockerLogs = { service: string, output: string, fetched_at: string, };

/**
 * Fleet-wide Compose activity used by project list indicators and filters.
 */
export type ProjectDockerRunningSummary = { project_ids: Array<string>, checked_at: string, };

export type ProjectDockerService = { service: string, container_name: string | null, image: string | null, state: string, status: string | null, health: string | null, ports: Array<string>, endpoints: Array<ProjectDockerEndpoint>, running: boolean, };

/**
 * Snapshot returned by the project-scoped Docker Compose status endpoint.
 */
export type ProjectDockerStatus = { compose_present: boolean, compose_file: string | null, docker_available: boolean, daemon_available: boolean, services: Array<ProjectDockerService>, checked_at: string, error: string | null, };

export type ProjectDocsLocation = {
/**
 * The project's own override, as saved.
 */
override_dir: string | null,
/**
 * The global default from the settings: it pre-fills the briefing and
 * never applies by itself (KT-1192).
 */
default_dir: string | null,
/**
 * The folder in use, relative to the project root; `None` when refused.
 */
effective_dir: string | null, source: DocsDirSource,
/**
 * Why a configured folder is not used.
 */
refused: string | null, };

export type ProjectGithubConnection = { project_id: string, mode: GithubConnectionMode, state: GithubConnectionState, machine_token_available: boolean, machine_token_source: GithubMachineTokenSource | null,
/**
 * The project's remote is on github.com.
 */
on_github: boolean,
/**
 * Scope of the token this project uses (or would use when it is off).
 */
scope: GithubScope | null,
/**
 * Kept connected by the upgrade that introduced this setting; drives a one-time notice.
 */
connected_on_upgrade: boolean, updated_at: string | null, };

export type ProjectLaneSeeds = {
/**
 * The paths seeded into each task worktree: what a human declared here.
 */
seeds: Array<string>, source: LaneSeedsSource,
/**
 * Settings > Worktrees: copying lane seeds is on (off = nothing is copied,
 * whatever is declared here).
 */
copy_enabled: boolean,
/**
 * Settings > Worktrees: Kronn's suggestions seed a project that declared none.
 */
adopt_suggested: boolean,
/**
 * What the adoption seeds right now (`source` is `adopted`): Kronn's
 * suggestions. One holding an unconfirmed secret-looking file is in
 * `secret_findings` as `held` and is not copied.
 */
adopted_seeds: Array<string>,
/**
 * Why the suggestions could not be read.
 */
adopted_error?: string,
/**
 * What `kronn/project.toml` on the default branch proposes, when it does.
 * Nothing is seeded from it until a human adopts it.
 */
profile_seeds?: Array<string>,
/**
 * Why that file could not be read.
 */
profile_error?: string,
/**
 * Newly declared paths that are, or hold, a secret-looking file and were NOT
 * saved: send their `path` back in `confirm_secret_paths` once the human
 * has seen the files and accepted them.
 */
needs_confirmation: Array<LaneSeedSecretFinding>,
/**
 * Secret-looking files the declared seeds hold right now. A finding is
 * `held` when some of its files are not confirmed: that seed is not copied
 * into task worktrees until the human confirms them.
 */
secret_findings: Array<LaneSeedSecretFinding>,
/**
 * Why the declared seeds could not be checked for secrets.
 */
secret_scan_error?: string,
/**
 * A save rewrote the working copy of `kronn/project.toml` (uncommitted).
 */
profile_file_written: boolean,
/**
 * Why the working copy of `kronn/project.toml` could not be kept in step.
 */
profile_file_error?: string, last_run?: LaneSeedsLastRun, };

export type ProjectLanguageStat = { language: string, bytes: number, };

export type ProjectMcpSyncReport = { status: ProjectMcpSyncStatus, detail?: string | null, synced_at: string, };

export type ProjectMcpSyncStatus = "Written" | "Unchanged" | "ReadOnly" | "MissingSecrets" | "MissingBridge" | "NameClash" | "Failed";

export type ProjectRepositoryResource = { id: string, name: string, slug: string, kind: ProjectRepositoryResourceKind, level: ProjectRepositoryResourceLevel, adr_level: ResourceAdrLevel, status: ProjectRepositoryResourceStatus, approval_required: boolean, approved: boolean, repository_paths: Array<string>,
/**
 * Every path publishing this resource would write, including the
 * shared scaffold (`kronn/INDEX.md`, `kronn/kronn.toml`, the router
 * skill) and `docs/AGENTS.md` when its Kronn line is still missing.
 * Empty for a repository-only resource: there is nothing to publish.
 */
write_preview: Array<string>, required_secrets: Array<RequiredSecretStatus>, repository_updated_at?: string, repository_updated_by?: string, kronn_updated_at?: string, aligned_at?: string,
/**
 * First 8 characters of the content hash of each side, so two versions
 * can be told apart at a glance. Absent when that side has no file.
 */
repository_fingerprint?: string, kronn_fingerprint?: string,
/**
 * What this resource references (a workflow's Quick Prompts, Quick APIs,
 * Quick Execs, sub-workflows and Artifacts; an Artifact's action blocks),
 * in stable identities. A reference to something the project does not
 * hold is listed too, flagged `missing`.
 */
uses: Array<RepositoryResourceLink>,
/**
 * The resources of this project that reference this one.
 */
used_by: Array<RepositoryResourceLink>,
/**
 * Custom catalog skills this workflow names that a publish does not
 * carry: a teammate's Kronn will not know them.
 */
skills_not_carried?: Array<RepositoryResourceSkill>,
/**
 * Skill ids the repository copy of this workflow names that this Kronn
 * cannot resolve: an import keeps them and loads nothing.
 */
skills_unresolved?: Array<string>,
/**
 * Why publishing on save left this resource alone, until it goes through.
 */
publish_on_save_error?: string,
/**
 * KT-1820 — its files hold values of its data, and nobody said whether they should.
 */
values_to_choose?: boolean,
/**
 * The README beside it, when a transfer should say something of it.
 */
readme?: RepositoryReadmeNote, };

export type ProjectRepositoryResourceKind = "skill" | "workflow" | "quick_prompt" | "quick_api" | "quick_exec" | "artifact";

export type ProjectRepositoryResourceLevel = "usable_without_kronn" | "kronn_required";

export type ProjectRepositoryResourceMutation = { kind: ProjectRepositoryResourceKind, id: string, slug: string, status: ProjectRepositoryResourceStatus, approved: boolean,
/**
 * Custom skills a publish left out of the repository.
 */
skills_not_carried: Array<RepositoryResourceSkill>,
/**
 * Skill ids an import could not resolve on this Kronn.
 */
skills_unresolved: Array<string>, };

/**
 * Synchronization state between the repository and Kronn's database for one
 * resource, following the same vocabulary for every kind (skills included).
 * Exactly one is true at a time so the UI shows exactly one primary action.
 */
export type ProjectRepositoryResourceStatus = "repository_only" | "kronn_only" | "up_to_date" | "repository_newer" | "kronn_newer" | "conflict" | "approval_required" | "native_skill";

/**
 * Read-only projection of the skills, automations and artifacts attached to a
 * project and their alignment with the repository's `kronn/` directory.
 */
export type ProjectRepositoryResources = { kronn_exists: boolean,
/**
 * Native skill folders found in the repository, `kronn/skills` included.
 */
skill_roots: Array<ProjectSkillRoot>, skills_present: Array<ProjectRepositorySkill>, skills_available: Array<ProjectRepositorySkill>, resources: Array<ProjectRepositoryResource>,
/**
 * Whether a publish can write into this repository right now, and why
 * not otherwise (e.g. a `kronn` file occupying the directory slot).
 */
can_write_repository: boolean, can_write_repository_reason?: RepositoryWriteBlocker,
/**
 * Repository-relative paths Kronn wrote (per `kronn.lock`) that `git
 * status` reports as modified or untracked — the banner's "N files
 * changed, not committed" count.
 */
uncommitted_managed_paths: Array<string>,
/**
 * KT-2202 — export bundles committed anywhere in the repository.
 */
bundles: Array<RepositoryBundle>, settings: ProjectRepositorySettings, };

/**
 * KT-2202 — how a project publishes its resources in its repository.
 */
export type ProjectRepositorySettings = {
/**
 * The folder they go to, `/`-separated; empty for the root of the repository.
 */
base_folder: string,
/**
 * Saving a workflow or an Artifact already in the repository writes it there again.
 */
publish_on_save: boolean, };

export type ProjectRepositorySkill = { id: string, name: string, slug: string, description: string, provenance: ProjectRepositorySkillProvenance, is_builtin?: boolean | null,
/**
 * Always defined: a skill only in Kronn's catalog (suggested or not) is
 * `kronn_only`, one found only in a repository folder is `repository_only`
 * (`native_skill` when Kronn has no counterpart at all).
 */
status: ProjectRepositoryResourceStatus,
/**
 * In the project's default skills: what a `default-skills` update resends.
 */
attached: boolean,
/**
 * A custom skill scoped to this project: listed here without being a
 * default of its discussions, and offered to no other project.
 */
project_owned: boolean,
/**
 * Proposed for this repository from its detected stack, not attached to
 * it: never an item to process, only a suggestion to attach.
 */
suggested: boolean,
/**
 * What triggered the suggestion, as the detected file name (`Dockerfile`,
 * `Cargo.toml`…) — the UI words it in the reader's language.
 */
suggested_reason?: string, approval_required: boolean, approved: boolean, repository_paths: Array<string>,
/**
 * True when this slug is present under more than one native skill root
 * (`.claude/skills`, `.agents/skills`…) and those copies are not
 * byte-identical — the UI must not silently pick one.
 */
repository_paths_diverge: boolean, publication_path: string,
/**
 * Every path publishing this skill would write, `docs/AGENTS.md`
 * included when its Kronn line is still missing.
 */
write_preview: Array<string>,
/**
 * True once "Use in Kronn" attached this native skill by path reference
 * (read-only, tracked at the source, no `kronn.lock` entry).
 */
referenced: boolean, required_secrets: Array<RequiredSecretStatus>, adr_level: ResourceAdrLevel, repository_updated_at?: string, repository_updated_by?: string, kronn_updated_at?: string, aligned_at?: string,
/**
 * First 8 characters of the content hash of each side, so two versions
 * can be told apart at a glance. Absent when that side has no file.
 */
repository_fingerprint?: string, kronn_fingerprint?: string, };

export type ProjectRepositorySkillProvenance = "repository" | "kronn" | "both";

export type ProjectRule = { kind: ProjectRuleKind, text: string,
/**
 * Only on a ban.
 */
pattern: ProjectRulePattern | null, };

/**
 * A line the team states about the code: something always done, or never.
 */
export type ProjectRuleKind = "rule" | "ban";

/**
 * A deterministic pattern Kronn checks for a ban, read-only.
 */
export type ProjectRulePattern = { kind: ProjectRulePatternKind, value: string, };

/**
 * What a ban's verifiable pattern names.
 */
export type ProjectRulePatternKind = "dependency" | "import" | "file_glob";

/**
 * The `SKILL.md` of a used skill, as the repository holds it now: masked the
 * way every repository text is, and cut when it is larger than a sheet can
 * carry.
 */
export type ProjectSkillFile = { relative_path: string, content: string, truncated: boolean, };

export type ProjectSkillRoot = { path: string, skill_count: number, };

export type ProjectUsage = { project_id: string, project_name: string, tokens_used: number, cost: CostAggregate, };

/**
 * A skill a project uses that its `default_skill_ids` do not tell: a native
 * `SKILL.md` "Use in Kronn" pointed at (KT-897), or a skill `kronn.lock` lists
 * because Kronn published it into the repository. The Automation page reads
 * these for every project at once; the route also lists an attached skill the
 * repository holds a file for, so each Kronn skill carries its sync state.
 */
export type ProjectUsedSkill = { project_id: string,
/**
 * The catalog skill this is, when the catalog knows its slug (a skill
 * Kronn published from its catalog). `None`: only the repository holds it.
 */
skill_id?: string, slug: string, name: string,
/**
 * The native skill folder holding it (`.agents/skills`).
 */
root: string,
/**
 * Repository-relative path of its `SKILL.md`.
 */
relative_path: string,
/**
 * "Use in Kronn" pointed at it: read from the source on every use.
 */
referenced: boolean,
/**
 * `kronn.lock` lists it: Kronn wrote it into the repository.
 */
published: boolean,
/**
 * A Kronn skill's sync state with this repository, as the project card
 * shows it. `None` for a skill only the repository holds.
 */
sync_status?: ProjectRepositoryResourceStatus, };

export type ProjectValidationsAccess = { access: ValidationsAccess,
/**
 * KT-2295: a trust level may open Docker to these validations. Off by
 * default: the daemon runs outside the sandbox and can mount Kronn's data.
 */
trust_docker: boolean,
/**
 * The Docker socket a validation would reach on this host.
 */
docker_socket?: string,
/**
 * Why no Docker socket is usable on this host.
 */
docker_error?: string, };

/**
 * Project defaults for worktree preparation hooks. Workflow hooks override them
 * field by field; omitted fields inherit the project value.
 */
export type ProjectWorkspace = { hooks: WorkspaceHooks,
/**
 * KT-1742 — this project's lane warm-up settings; a field left unset
 * inherits the global `[workers.lane_warm]` entry.
 */
lane_warm: LaneWarmConfig,
/**
 * KT-1748 — absolute directories whose worktrees Kronn manages for this
 * project, added to the global Settings > Workers list and the built-in roots.
 */
managed_worktree_roots?: Array<string>,
/**
 * KT-1750 — who Kronn's commits are attributed to and whether they are
 * signed off, when the owner decided it rather than leaving it detected.
 */
commit?: ProjectCommitSettings,
/**
 * Which git hooks Kronn's own commits and merges for a worker run
 * (KT-1745). Only a human sets it; absent means [`WorkerCommitHooks::Off`].
 */
worker_commit_hooks?: WorkerCommitHooks,
/**
 * Whether the agents launched for this project read the machine's personal
 * configuration (`~/.claude`, `~/.codex`). Unset: follows Settings >
 * Workers.
 */
agents_read_user_config?: boolean, };

export type ProjectWriteAccess = { status: ProjectWriteAccessStatus, reason?: string | null, writable_roots?: Array<string>, };

export type ProjectWriteAccessStatus = "Writable" | "ReadOnly" | "Missing" | "Unknown";

/**
 * What the normal execution takes over from a shadow (KT-1450): the tested
 * version of a skill in the step that carries the shadow, or the tested
 * version of a Quick Prompt pinned there. The shadow's override goes away.
 */
export type PromoteShadowRequest = {
/**
 * `skill` or `quick_prompt`.
 */
kind: string, id: string,
/**
 * The step carrying the shadow (id or name).
 */
step: string,
/**
 * The shadow that tested it; optional while the step has one shadow.
 */
shadow?: string, };

export type PromptVariable = { name: string, label: string,
/**
 * An example shown in the empty field. Absent reads as empty (KT-2742).
 */
placeholder: string,
/**
 * Optional human description of what this variable means. Shown in
 * the batch-workflow UI so the user mapping tracker fields to QP
 * variables knows what each one is for.
 */
description: string | null,
/**
 * Whether the variable must be filled before the QP can run.
 * Defaults to `true` for backward compatibility — existing QP
 * variables are treated as required.
 */
required: boolean,
/**
 * 2026-06-10 — optional regex the provided value must match (anchored
 * full-match). Lets a workflow declare a shape (`^[A-Z]+-\d+$` for a
 * Jira key) so a typo like `7152` instead of `EW-7152` is rejected at
 * launch with a clear message, BEFORE it reaches the API as a literal
 * path param and 404s. `None` = no shape constraint (legacy). Invalid
 * regex is treated as "no constraint" (never blocks a launch on a
 * malformed pattern; logged).
 */
pattern?: string | null,
/**
 * Resolution strategy. Omitted legacy definitions remain manual inputs.
 */
source: PromptVariableSource | null,
/**
 * Declarative source reference (`<env.NAME>` for `ProjectEnv`).
 * This field must never carry a resolved value.
 */
source_ref?: string | null,
/**
 * Project environment variables are read-only unless the template author
 * explicitly allows an audited launch-time override.
 */
allow_manual_override: boolean,
/**
 * Presentation and bounded-value contract. Missing legacy values are
 * regular single-line text inputs.
 */
control?: PromptVariableControl, };

export type PromptVariableControl = { "type": "text" } | { "type": "textarea" } | { "type": "select", options: Array<PromptVariableOption>, default_value?: string, };

export type PromptVariableOption = {
/**
 * Stable execution value. Renaming the label never changes run payloads.
 */
value: string, label: string,
/**
 * Disabled options remain in version history but cannot be selected by a
 * new run.
 */
enabled: boolean, };

/**
 * Where a declared template variable obtains its value at execution time.
 *
 * The declaration is deliberately a reference only. In particular a
 * `ProjectEnv` declaration stores `<env.NAME>`, never the secret value.
 */
export type PromptVariableSource = "user_input" | "kronn_context" | "project_env";

/**
 * Aggregate over a proposal's item states.
 */
export type ProposalAggregateState = "pending" | "partial" | "applied" | "dismissed";

/**
 * A human's decision on one item.
 */
export type ProposalDecision = "accept" | "reject";

/**
 * `POST /api/planning/proposals/:id/items/:item_id/decision` body. The
 * `idempotency_key` makes a retry (or double-click, or a second client)
 * return the same result instead of applying twice.
 */
export type ProposalDecisionRequest = { decision: ProposalDecision, reason?: string, idempotency_key: string, };

/**
 * Decision result: the updated item + the proposal's recomputed aggregate.
 */
export type ProposalDecisionResponse = { item: PlanningProposalItem, aggregate_state: ProposalAggregateState, };

/**
 * The mutation an item requests. `open` is a local navigation, never persisted.
 */
export type ProposalItemAction = "create" | "status" | "complete" | "unblock";

/**
 * The proposed fields for one item — a flat union covering every action
 * (create carries title/description/priority/placement/is_primary; the
 * mutations carry task_id and, for `status`, the target status).
 */
export type ProposalItemPayload = { title?: string, description?: string, priority?: string, placement?: string, is_primary?: boolean, task_id?: string, status?: string,
/**
 * KT-2302 — the task a created one goes under (an id or `KT-N`).
 */
parent_id?: string, };

/**
 * Per-item validation state.
 */
export type ProposalItemState = "pending" | "accepted" | "rejected";

/**
 * `GET /api/planning/proposals?discussion_id=…` — the inbox snapshot. Counts
 * drive the header chip ("N propositions · M tâches à valider").
 */
export type ProposalListResponse = { proposals: Array<PlanningProposal>,
/**
 * Proposals with at least one pending item.
 */
pending_proposal_count: number,
/**
 * Items still pending across the returned proposals.
 */
pending_item_count: number, };

export type ProposeResult = { accepted: boolean, reason: string | null, warnings: Array<string>, evidence_checks: Array<EvidenceCheck>, learning: Learning | null, };

/**
 * A correction Kronn proposes. Nothing is applied by itself: the agent pass
 * the human launches carries it out, and the human validates the result.
 */
export type ProposedCorrection = { kind: CorrectionKind, code: CorrectionCode, reference: string, proposal: string, };

export type ProvenanceChange = {
/**
 * `None`: the whole doc.
 */
section: string | null,
/**
 * `None`: the validated text is not kept on this machine.
 */
before: string | null,
/**
 * `None`: the doc or section was removed.
 */
after: string | null, truncated: boolean, };

export type ProvenanceScope = "doc" | "sections";

export type ProvenanceState = "human_validated" | "to_reconfirm";

/**
 * Read-only quota state shown to a human in Agent settings.  Re-arming is a
 * separate human-only HTTP action; it is intentionally absent from agent tools.
 */
export type ProviderQuotaState = { provider: AgentType, blocked: boolean,
/**
 * UTC instant (RFC 3339) at which the provider's own refusal said the
 * quota resets, when it said so. Shown as "rearmable at HH:MM"; nothing
 * re-arms automatically on it (KT-593).
 */
reset_at: string | null, };

export type ProviderUsage = { provider: string, tokens_used: number, tokens_limit: number | null, cost: CostAggregate, };

export type PublicationMode = "maintainer" | "fork";

/**
 * Where the branch is pushed and what the pull request is opened with.
 */
export type PublicationPlan = { mode: PublicationMode,
/**
 * `owner/name` the pull request is opened against.
 */
base_repo: string, base_branch: string,
/**
 * `owner/name` the branch is pushed to.
 */
push_repo: string,
/**
 * `gh pr create --head`: `branch`, or `login:branch` from a fork.
 */
pr_head: string,
/**
 * The fork has to be created (`gh repo fork`) before the push.
 */
needs_fork: boolean,
/**
 * What publishing does, in order: the workflow's publish step runs
 * exactly these, so the plan read here is the plan carried out.
 */
steps: Array<PublicationStep>, };

/**
 * KT-2353 — one repository a room may publish: the branch its workers
 * integrated into, compared with the project's default branch.
 */
export type PublicationRepository = { project_id: string, project_name: string, branch: string,
/**
 * The default branch the request targets; `None` when none resolves.
 */
base: string | null, commits_ahead: number, files_changed: number, insertions: number, deletions: number,
/**
 * `github`, `gitlab`, or `other` (pushed, no request opened).
 */
provider: string,
/**
 * origin already holds the branch at its local tip.
 */
pushed: boolean,
/**
 * The branch's tip as read now: publishing pushes exactly this commit.
 */
tip: string | null,
/**
 * The request Kronn opened for this branch earlier, if any.
 */
request_url: string | null,
/**
 * That request's number, read from its address.
 */
request_number: number | null,
/**
 * Nothing is left to publish at the branch's tip: Kronn recorded its
 * request at this tip, or, on a forge without requests, origin holds it.
 */
published: boolean, tasks: Array<PublicationTask>,
/**
 * Why it cannot be published now, as a code: `unplaced`,
 * `project_missing`, `branch_missing`, `no_default_branch`,
 * `default_branch`, `nothing_ahead`, `branch_moved` or `worker_live`.
 */
problem: string | null, };

/**
 * One action of a publication.
 */
export type PublicationStep = { "action": "fork_repo", repo: string, } | { "action": "push", repo: string, branch: string, } | { "action": "open_pull_request", repo: string, base: string, head: string, };

/**
 * KT-2353 — a task of a room's publication: integrated, awaiting its merge.
 */
export type PublicationTask = { reference: string, title: string, };

export type PublishLivePageRequest = { workflow_id?: string | null, workflow_run_id?: string | null, writes: Array<LivePageWrite>, };

export type PublishLivePageResult = { page_id: string, data_revision: number, datasets_updated: Array<string>, content_changed: boolean, changed_datasets: Array<string>, unchanged_datasets: Array<string>, points_added: number, points_removed: number, published_at: string, };

export type PublishPageDataConfig = {
/**
 * Id ou slug stable de la Page. Peut être un template runtime.
 */
page_id: string, writes: Array<PublishPageDataWrite>, };

export type PublishPageDataWrite = { dataset: string, operation: LivePageWriteOperation,
/**
 * Chemin typé du contexte, avec ou sans doubles accolades.
 * Exemple : `steps.fetch_metrics.data.series`. Absent pour `clear` ;
 * la validation l'exige pour les autres opérations.
 */
value_from: string,
/**
 * Date RFC3339 optionnelle, template runtime autorisé.
 */
observed_at?: string | null,
/**
 * Clé d'idempotence optionnelle. En append, Kronn utilise par défaut
 * `<run_id>:<write_index>` afin qu'une reprise ne duplique pas les points.
 */
dedupe_key?: string | null, key_field?: string | null, };

export type PublishProjectRepositoryResourceRequest = { kind: ProjectRepositoryResourceKind, id: string,
/**
 * Required when the repository side also moved since the baseline.
 */
overwrite_repository_changes?: boolean,
/**
 * KT-1820 — whether the files keep the values of the data they already hold
 * (`values_to_choose`). Without an answer, such an Artifact is not published.
 */
carry_values?: boolean, };

/**
 * `POST /api/projects/{id}/repository-bundles/publish`: writes the version of this Kronn
 * over the bundle at `path`, where it sits.
 */
export type PublishRepositoryBundleRequest = { path: string,
/**
 * The `repository_fingerprint` a person was shown and agreed to replace.
 */
replace?: string, };

export type PublishRequest = { repositories: Array<PublishTarget>,
/**
 * Open the requests as drafts.
 */
draft?: boolean, };

/**
 * KT-2353 — what publishing one repository did.
 */
export type PublishResult = { project_id: string, project_name: string, branch: string,
/**
 * `opened`, `already_open` (the detail is then the base branch),
 * `pushed_only` (detail `unsupported_forge`), `refused` (nothing pushed;
 * the detail is then a problem code, `not_listed`, or `tip_changed` when
 * the branch moved since the card was read) or `failed` (the
 * detail is then why, as a code: `push_refused`, `push_failed`,
 * `forge_cli_missing`, `forge_refused`, `forge_failed` or `stopped`).
 */
outcome: string, request_url: string | null, detail: string, };

/**
 * KT-2353 — one repository the human kept on the card.
 */
export type PublishTarget = { project_id: string, branch: string,
/**
 * The tip the human read on the card; a branch that moved since is refused.
 */
tip: string, };

/**
 * What [`PublishRepositoryBundleRequest`] wrote.
 */
export type PublishedRepositoryBundle = { path: string,
/**
 * How many values the file leaves out, as an export does.
 */
masked: number, };

export type PullComfyUiModelRequest = { suggestion: string, };

/**
 * The sole accepted input for a local Ollama pull.  The endpoint never
 * accepts arbitrary upstream URLs: it always uses Kronn's configured Ollama
 * base URL.
 */
export type PullOllamaModelRequest = { model: string, };

/**
 * KT-2569 — what the checks of a pull request say, once they say it.
 */
export type PullRequestCiState = "green" | "red" | "approval";

export type QuickApi = { id: string, name: string, icon: string,
/**
 * Optional human description — shown in the BatchApiCall picker.
 */
description: string, project_id: string | null, api_plugin_slug: string, api_config_id: string, api_endpoint_path: string, api_method?: string | null, api_query?: { [key in string]: string } | null, api_path_params?: { [key in string]: string } | null, api_headers?: { [key in string]: string } | null,
/**
 * Same shape as `WorkflowStep.api_body`: a JSON `Value` rather than a
 * raw string. The runtime engine walks the tree and interpolates
 * string leaves only — no string-level templating that would let a
 * `{{var}}` containing `","` punch through into JSON injection.
 */
api_body?: JsonValue | null, api_extract?: ExtractSpec | null, api_pagination?: PaginationSpec | null, api_timeout_ms?: number | null, api_max_retries?: number | null,
/**
 * Variables prompted at run-time (single-call) or whose names become
 * the keys mapped from each batch item (batch-call).
 */
variables: Array<PromptVariable>,
/**
 * 0.8.5 — optional profile binding. Picked up by any downstream
 * agent surface that consumes this Quick API (e.g. the "Compare
 * agents" QA helper). Empty vec = unbound. Pure API calls ignore
 * this; it only matters when the QA result feeds into an LLM step.
 */
profile_ids: Array<string>,
/**
 * 0.8.5 — optional directive binding. Same rationale as
 * `profile_ids` above.
 */
directive_ids: Array<string>,
/**
 * User-pinned / favorite Quick API in the Automation library.
 */
pinned: boolean, created_at: string, updated_at: string, };

/**
 * Self-contained envelope produced by `GET /api/quick-apis/:id/export`.
 */
export type QuickApiExportEnvelope = { kind: string, version: number, exported_at: string,
/**
 * `id`, `project_id`, `created_at`, `updated_at` are present on the
 * wire but reset at import — fresh values are minted by the importer.
 */
quick_api: QuickApi,
/**
 * Fields whose literal secret was replaced before export (never the value).
 */
redacted_fields?: Array<RedactedField>, };

export type QuickExec = { id: string, name: string, icon: string, description: string, project_id: string | null, command: string, args: Array<string>, timeout_secs: number, output_format: CollectQuickExecOutputFormat, variables: Array<PromptVariable>,
/**
 * User-pinned / favorite Quick Exec in the Automation library.
 */
pinned: boolean,
/**
 * KT-1017 — a human confirmed that an unmodelled program here treats
 * its arguments as plain data. Never set by an agent's save.
 */
unmodelled_args_approved?: boolean,
/**
 * KT-1017 — an agent last wrote this command line: any value it carries
 * needs a human's approval. Set by the server on save.
 */
agent_written?: boolean,
/**
 * KT-1492 — the approval above came from a trust level, not from a human:
 * the line runs under the level's OS sandbox, and lowering the level
 * withdraws the approval. Set by the server only. It is (de)serialized
 * because an export carries and seals it, so every route that takes a
 * `QuickExec` from outside (an unsealed import, a bundle, a create or an
 * update) overwrites it; a request body never decides it.
 */
approved_by_trust?: boolean, created_at: string, updated_at: string, };

/**
 * KT-2212 (owner decision, 5 December 2026) — a binary a human refused from
 * an agent in a project: the trust level no longer approves an agent's Quick
 * Exec line of that project running it, until a human lifts the block.
 */
export type QuickExecBinaryBlock = { project_id: string,
/**
 * The command, trimmed, ASCII-lowercased, without a trailing `.exe`,
 * `.cmd`, `.bat` or `.com`.
 */
binary: string,
/**
 * The line whose refusal set (or last renewed) the block.
 */
quick_exec_id: string, quick_exec_name: string, refused_at: string, };

export type QuickExecDiagnostics = {
/**
 * None when the process did not start, timed out or died on a signal.
 */
exit_code: number | null,
/**
 * Captured, bounded stderr; None means unavailable, not an empty stream.
 */
stderr: string | null, };

export type QuickExecExportEnvelope = { kind: string, version: number, exported_at: string, quick_exec: QuickExec,
/**
 * Fields whose literal secret was replaced before export (never the value).
 */
redacted_fields?: Array<RedactedField>, };

/**
 * One saved Quick Exec whose line waits for a human's approval (KT-1398).
 */
export type QuickExecPendingApproval = { id: string,
/**
 * The program that receives run values, e.g. `aws`.
 */
program: string, message: string,
/**
 * A human refused to activate this very line (KT-1490); it stays inactive.
 */
refused: boolean,
/**
 * A human refused an agent's line running this binary in this line's
 * project (KT-2212): the trust level no longer approves it there, until a
 * human lifts the block. Omitted when none.
 */
blocked?: QuickExecBinaryBlock,
/**
 * The binary a human's refusal of this line would block in its project
 * (KT-2212): its command's binary (a wrapper is never a command, round
 * 10). Omitted for a global line, whose refusal blocks nothing, and for a
 * stale line, which cannot be refused.
 */
refusal_blocks?: string,
/**
 * KT-2212 round 11: the stored command no longer passes the save rules (a
 * wrapper or a launcher, a denied program, a non-ASCII name). The line
 * never runs and can be neither activated nor refused: only an edit of the
 * line helps. `message` says why. Omitted when the command passes.
 */
stale?: boolean, };

/**
 * What a human's form read of a Quick Exec (KT-2212): its last save, and the
 * approvals and writer a level's withdrawal changes without one.
 */
export type QuickExecRead = { updated_at: string, unmodelled_args_approved?: boolean, approved_by_trust?: boolean, agent_written?: boolean, };

export type QuickExecResult = { status: QuickExecStatus,
/**
 * `None` when the process died on a signal or never started. Not 0 — an
 * unknown exit code must not read as a clean one.
 */
exit_code: number | null, summary: string, failed_tests: Array<string>, diagnostics: Array<Diagnostic>, artifact: ArtifactRef | null, duration_ms: number, stdout_bytes: number, stderr_bytes: number,
/**
 * Whether `failed_tests` and `diagnostics` can be treated as exhaustive.
 * False when a stream was truncated or never reached EOF: an empty list
 * drawn from a partial log is not evidence of no failures.
 */
findings_complete: boolean,
/**
 * KT-1727 — the compile and test phases cargo printed; absent when it
 * printed none (another tool, a quiet or JSON-only run) or when the output
 * is not whole (a cut stream, a timed-out or cancelled run).
 */
build?: BuildMeasure, };

/**
 * What a caller asks for. Every field is explicit — nothing is inherited from
 * the server process, because an inherited cwd, environment or stdin is exactly
 * how a bounded runner turns into an arbitrary one.
 */
export type QuickExecSpec = {
/**
 * Bare binary name, matched against [`ALLOWED_BINARIES`].
 */
binary: string,
/**
 * Passed as separate arguments. Never joined, never re-split, never handed
 * to a shell — a `;` or `$(…)` in here is a literal character.
 */
argv: Array<string>,
/**
 * Absolute, and required to resolve inside one of the caller's roots.
 */
cwd: string, timeout_secs: number | null,
/**
 * `None` closes stdin. It is never inherited: a command that waits for input
 * it will never get looks exactly like a hang.
 */
stdin: string | null,
/**
 * Which extractor turns the streams into a summary.
 */
summariser: Summariser, };

export type QuickExecStatus = "passed" | "failed" | "timed_out" | "cancelled" | "rejected";

export type QuickPrompt = { id: string, name: string, icon: string, prompt_template: string, variables: Array<PromptVariable>, agent: AgentType,
/**
 * Named external API connection used when `agent` is `Custom` (or when
 * selecting a specific named HTTP provider instance).
 */
connection_id?: string | null, project_id: string | null, skill_ids: Array<string>,
/**
 * 0.8.5 — optional profile binding (persona injection at launch).
 * Mirrors `WorkflowStep.profile_ids` + `Discussion.profile_ids`. Empty
 * vec = no profile bound (legacy behaviour).
 */
profile_ids: Array<string>,
/**
 * 0.8.5 — optional directive binding (rules-of-conduct at launch).
 * Mirrors `WorkflowStep.directive_ids` + `Discussion.directive_ids`.
 * Empty vec = no directive bound (legacy behaviour).
 */
directive_ids: Array<string>, tier: ModelTier,
/**
 * 0.8.10 — optional explicit model (+ effort / max_tokens), mirroring
 * `WorkflowStep.agent_settings`. `agent_settings.model` wins over `tier`
 * (see `runner::effective_model_flag`). Copied onto a workflow step by
 * `quick_prompt_hydrate`, and onto the launched discussion by the QP
 * launch path. `None` = resolve the model from `tier` as before.
 */
agent_settings?: AgentSettings | null,
/**
 * Optional human description of what this Quick Prompt does. Shown
 * in the batch-workflow picker so the user knows which QP fits their
 * use case. Empty string = legacy QP created before 2026-04-10.
 */
description: string,
/**
 * User-pinned / favorite Quick Prompt in the Automation library.
 */
pinned: boolean, created_at: string, updated_at: string, };

/**
 * Self-contained envelope produced by `GET /api/quick-prompts/:id/export`.
 */
export type QuickPromptExportEnvelope = { kind: string, version: number, exported_at: string,
/**
 * Like the workflow envelope: `id`, `project_id`, `created_at`,
 * `updated_at` are present on the wire but reset at import.
 */
quick_prompt: QuickPrompt, };

export type QuickPromptVersion = { id: string, quick_prompt_id: string, version_index: number, name: string, icon: string, prompt_template: string, variables: Array<PromptVariable>, agent: AgentType, connection_id?: string | null, project_id: string | null, skill_ids: Array<string>, profile_ids: Array<string>, directive_ids: Array<string>, tier: ModelTier, description: string, created_at: string, };

export type QuickPromptVersionMetrics = { version_index: number,
/**
 * Number of launched discussions whose first-agent-reply lands
 * in this version's window. Pertinence Δs are only emitted when
 * `launches >= 3` (the noise floor).
 */
launches: number, avg_tokens: number,
/**
 * Mean wall-clock duration of the first agent reply, milliseconds.
 * `None` when no launch in this version has a captured
 * `duration_ms` (legacy rows or imported transcripts).
 */
avg_duration_ms: number | null,
/**
 * Mean USD cost of the first agent reply. `None` when no launch
 * has cost data (e.g. local Ollama runs).
 */
avg_cost_usd: number | null, };

/**
 * Operator-only. Return only the effective agent and the requirement, never the room id.
 */
export type QuotaAgentRequirements = { current: AgentType, requires_room: boolean, requires_claude: boolean, requires_tools: boolean, requires_http: boolean, };

/**
 * KT-811 — why a quota-refused step waits for a human instead of a timer.
 */
export type QuotaParkReason = "no_reset_time" | "after_deadline" | "too_many_attempts" | "not_resumable";

/**
 * KT-811 — a step refused for a provider quota, not an agent failure.
 */
export type QuotaWait = {
/**
 * Identity of this wait: a park or a claim applies only to the wait it read.
 */
id?: string | null,
/**
 * The reset instant the provider announced, when it could be parsed.
 */
reset_at?: string | null,
/**
 * When the engine resumes the step; `None` while parked or not waiting.
 */
wake_at?: string | null,
/**
 * Consecutive quota refusals of this step, this one included.
 */
attempt: number, parked?: QuotaParkReason | null,
/**
 * Why an automatic resume was refused, when `parked` is `NotResumable`.
 */
detail?: string | null, };

/**
 * KT-2451 — what a project opened in `read` gives one agent of the room: a
 * launch nothing confines edits it whatever the grant says.
 */
export type ReadEdit = "reads" | "every_project" | "every_project_tools" | "container" | "unconfined";

export type RecentMessagePreview = { sort_order: number, role: string, agent_type: string | null, timestamp: string,
/**
 * Body trimmed to 400 chars so the response stays small. The
 * agent can `disc_get_message(idx)` to fetch full text.
 */
preview: string, };

export type RecordReason = "validation" | "audit" | "acknowledged" | "revalidation";

export type RecoveryStatus = { configured: boolean,
/**
 * `recovery.key` is known (by its fingerprint) to wrap the key in use. An
 * older blob without fingerprint, or one for another key, is `false`.
 */
matches_key: boolean,
/**
 * No key in memory: restore is the way back (KT-1007).
 */
key_locked: boolean,
/**
 * The retention rule keeps config.toml's copy: fewer than two persisted
 * vault copies, or one without a verified recovery passphrase (KT-1007).
 */
key_copies_kept: boolean,
/**
 * config.toml still carries the key (no vault could hold it, or one copy
 * alone would remain without a recovery passphrase).
 */
config_holds_key: boolean,
/**
 * Persisted vault copies of the key in use, at the last start.
 */
copies: number,
/**
 * Key stores holding another key than the one in use (never overwritten;
 * set a recovery passphrase before downgrading).
 */
stale_sources: Array<string>,
/**
 * Key stores holding a value that is not a key.
 */
invalid_sources: Array<string>,
/**
 * Stored credentials the key in use cannot decrypt (kept untouched).
 */
locked_credentials: number,
/**
 * Recovery data kept from imports or a replaced recovery.key, usable by
 * "Re-encrypt imported secrets".
 */
kept_recovery_blobs: number,
/**
 * The key is in use but the stored credentials could not be loaded at
 * start (disk full, unreadable config.toml): why, to fix before a restart.
 */
credentials_unavailable: string | null,
/**
 * recovery.key is verified for ANOTHER key: it can be replaced without
 * its passphrase (it is kept as recovery.previous-<ts>).
 */
recovery_other_key: boolean,
/**
 * config.toml could not be read at start and was kept aside: what and why.
 */
config_set_aside: string | null,
/**
 * Rows this start moved from a key kept only in a file (config backup,
 * retired or corrupt config) to the key in use; the files are kept.
 */
rows_moved_from_files: Array<string>,
/**
 * Such moves still to do (no durable copy yet, or a failed write):
 * retried at the next start, nothing changed meanwhile.
 */
file_key_moves_pending: Array<string>,
/**
 * Encrypted rows the key in use cannot decrypt (0 when the key is locked).
 */
undecryptable_rows: number,
/**
 * Of those, rows under a kept file key that the next start moves.
 */
file_key_rows_pending: number,
/**
 * Rows waiting in `locked-secrets-*.json` files (a key given up).
 */
locked_file_rows: number,
/**
 * recovery.key predates 0.14.3: it can be replaced without its passphrase
 * after a confirmation (it is kept, a restore still tries it).
 */
recovery_unverified: boolean,
/**
 * recovery.key parses but its payload is damaged: replaced without a
 * passphrase (kept aside).
 */
recovery_damaged: boolean,
/**
 * Credentials config.toml still carries in clear (names only, never
 * values): a locked or missing key at boot leaves them there (KT-1594).
 */
clear_credentials: Array<ClearCredentialView>,
/**
 * The `config.toml.corrupt.*` files kept aside, each with the credentials
 * it holds and whether the owner may delete it now (KT-1594).
 */
set_aside_files: Array<SetAsideFileView>, };

export type RedactedField = {
/**
 * `workflow`, `workflow_step`, `quick_prompt`, `quick_api` or `quick_exec`.
 */
kind: string, resource_id: string, name: string,
/**
 * Dotted location, e.g. `api_headers.Authorization` or `args.3`.
 */
field: string,
/**
 * The line, from 1, of a script where only this value is masked.
 */
line?: number, };

/**
 * `POST /api/workflows/reenable` body: one id or many.
 */
export type ReenableWorkflowsRequest = { ids: Array<string>,
/**
 * KT-2089 — the changes the human read: refused when they are no longer
 * those, and `ids` must be the ones they came with.
 */
reviewed?: ReviewedWorkflowChanges, };

/**
 * What `POST /api/config/recovery/reencrypt` did.
 */
export type ReencryptResponse = { rewritten: number, already_current: number, untouched: number,
/**
 * Rows put back from the files kept when a key was given up.
 */
restored_from_files: number,
/**
 * KT-2355 — the plugins made readable whose env no launch may carry: named,
 * never approved, to be corrected in their configuration.
 */
invalid_env: Array<string>, };

/**
 * `POST /api/pages/{id}/datasets/{name}/refresh`: what a page asked with
 * `kronn.data.refresh(name)` (KT-2523).
 */
export type RefreshLivePageDatasetRequest = {
/**
 * The `seen` of the card a person has just confirmed.
 */
confirmed?: string,
/**
 * KT-2774 — with `confirmed`: the next one needs no card.
 */
remember?: boolean, };

export type RefreshModelCatalogRequest = { runtime_target_id: string, agent_type: AgentType, force?: boolean, };

export type ReinstallAction = "create" | "replace" | "unchanged";

export type ReinstallFile = {
/**
 * Project-relative path.
 */
path: string, action: ReinstallAction,
/**
 * Set for `replace` only.
 */
kind: ReinstallKind | null,
/**
 * `owner="human"` sections of the current file this reinstall rewrites.
 */
human_sections: Array<string>,
/**
 * The current file is human-validated: replacing it asks to reconfirm.
 */
human_validated: boolean, };

/**
 * Why an existing file differs from the template.
 */
export type ReinstallKind = "damaged_or_template" | "filled";

/**
 * A step of the run that may already have had its external effect.
 */
export type RelaunchEffect = { step_name: string, step_type: string, };

/**
 * What a human reads before relaunching a run.
 */
export type RelaunchPlan = { workflow_id: string,
/**
 * The values given at its launch, shown and editable.
 */
values: Record<string, string>,
/**
 * The values that look secret: given again unless replaced, never shown.
 */
hidden: Array<string>,
/**
 * The values Kronn no longer keeps, to type again.
 */
gone: Array<string>,
/**
 * The data its trigger gave it, given again as it was.
 */
trigger_fields: Array<string>,
/**
 * The steps that may already have had their external effect.
 */
effects: Array<RelaunchEffect>, };

export type RelaunchRunRequest = {
/**
 * The values that replace those of the run; a value left out is given
 * again as it was.
 */
variables?: Record<string, string>,
/**
 * A human read which steps may repeat their external effect.
 */
effects_confirmed?: boolean, };

export type RelaunchRunResponse = { run_id: string, workflow_id: string, relaunched_from_run_id: string, };

/**
 * What is measured, over every section of every doc.
 */
export type RelevanceCounts = { sections: number, anchors_intact: number, outdated: number, no_longer_relevant: number, unanchored: number,
/**
 * Outdated or no-longer-relevant sections nobody touched since the
 * validation that recorded them.
 */
untouched_stale: number,
/**
 * Anchors (citations and prose paths) whose file is gone.
 */
missing_references: number,
/**
 * The part of `missing_references` that is prose only: no citation, so
 * no fingerprint, broke: only this check sees it.
 */
prose_missing: number,
/**
 * `anchors_intact` over the anchored sections; `None` when none is
 * anchored. Intact anchors are not proof the prose is true.
 */
anchored_intact_pct: number | null, };

/**
 * One anchor of a section that does not resolve any more.
 */
export type RelevanceEvidence = { kind: EvidenceKind,
/**
 * The citation label or path, as the doc writes it.
 */
reference: string, state: CitationState, };

export type RelevanceReport = { counts: RelevanceCounts,
/**
 * Only the sections that need attention (`outdated`, `no_longer_relevant`).
 */
sections: Array<SectionRelevance>,
/**
 * The sections Kronn cannot measure (no citation, no path): handed to
 * the agent pass to check or anchor. They do not raise the badge.
 */
unanchored: Array<SectionRelevance>,
/**
 * The docs where every judged section is unanchored: no verdict ever
 * reads them, so a pass re-reads them once per change (KT-1292).
 */
unanchored_docs: Array<string>, };

export type RemoteRepo = { name: string, full_name: string, clone_url: string, ssh_url: string, description: string | null, language: string | null, stargazers_count: number, updated_at: string, source: string, already_cloned: boolean, };

export type RemovableRevisions = { revisions: number, bytes: number,
/**
 * Those older than this revision, except what an action refers to.
 */
before: number,
/**
 * Names these very revisions: sent back with the yes. Empty when nothing goes.
 */
seen: string, };

export type RemovePlanningBlockerRequest = { actor?: PlanningActor, };

export type RemoveRevisionsRequest = {
/**
 * `removable.before` and `removable.seen`, as they were shown.
 */
before: number, seen?: string, };

/**
 * KT-1775 — a function, test or public item a delivery removed.
 */
export type RemovedSymbol = { kind: RemovedSymbolKind,
/**
 * Its name, or the title of a test that has one.
 */
name: string, path: string, };

export type RemovedSymbolKind = "test" | "function" | "item";

export type ReopenDiscussionQuestionRequest = {
/**
 * The revision of the card the human saw withdrawn.
 */
revision: number, };

export type ReplacedFile = { path: string,
/**
 * Project-relative path of the copy of the original.
 */
backup: string, };

/**
 * What the UI shows of an audit run that the repository describes.
 */
export type RepoAuditRun = { run_id: string, kind: string,
/**
 * The run's own status in the file: `Running` means an interruption or
 * a run still going on another machine.
 */
status: string, started_by: string, started_at: string, ended_at: string | null, updated_at: string, total_steps: number,
/**
 * Finished steps whose produced file still matches.
 */
done_steps: Array<number>,
/**
 * Failed and pending steps: what a resume runs.
 */
resume_steps: Array<number>,
/**
 * Finished steps whose file changed since: « à revérifier », replayed.
 */
recheck_steps: Array<number>,
/**
 * The file is the committed one: a resume or a validation may rely on it.
 */
committed: boolean,
/**
 * This is the project's state: no local run, or the repository is newer.
 */
newer_than_local: boolean,
/**
 * A committed, unfinished run with steps left to run: can be resumed here.
 */
resumable: boolean, briefing_changed: boolean, td_total: number, td_settled: number, validated_at: string | null, validated_by: string | null, };

export type RepoSource = { id: string, label: string, provider: string, };

export type ReportTelemetryRequest = {
/**
 * The CLI's own durable session id, as sent at join. Resolved to the Kronn
 * session row; an unknown one is refused rather than stored orphaned.
 */
session_id: string, vendor: string,
/**
 * Where the numbers came from, e.g. `claude-code-transcript`. Required:
 * a figure whose origin is unstated cannot be audited later.
 */
provenance: string,
/**
 * `None` means the vendor does not publish this counter. It is NOT zero,
 * and the distinction survives all the way to the column.
 */
input_tokens?: number | null, cache_creation_tokens?: number | null, cache_read_tokens?: number | null, output_tokens?: number | null, measured_responses?: number | null, models_json?: string | null, window_start?: string | null, window_end?: string | null,
/**
 * The vendor's own cost figure when it publishes one. Kept separate from
 * any Kronn estimate.
 */
vendor_cost_usd?: number | null,
/**
 * Byte cursor the collector reached. Stored monotonically, so a replayed
 * report cannot rewind it and cause a span to be counted twice.
 */
read_offset?: number,
/**
 * Timestamped responses covered by THIS report. Used to stamp each of the
 * session's messages with the running session total at that instant — not
 * with a per-message cost, which a CLI's spend cannot be cut into.
 */
timeline?: Array<ResponseUsage>, };

export type ReportTelemetryResponse = { cli_session_pk: number,
/**
 * Where the NEXT collection should resume. Echoed back because the stored
 * value can be ahead of what this caller sent (another report landed, or
 * this one was stale).
 */
read_offset: number,
/**
 * Counters this report left unmeasured, echoed so a caller can see that
 * its absences were understood as absences.
 */
unmeasured: Array<string>,
/**
 * How many of this session's messages were stamped with a running total.
 */
messages_stamped: number, };

/**
 * KT-2202 — an export bundle the repository tracks, in a folder named like it
 * (`artifacts/reviews/reviews.kronn-artifact.json`), and the copy an import of
 * it made in this Kronn.
 */
export type RepositoryBundle = {
/**
 * Repository-relative path of the bundle file.
 */
path: string,
/**
 * `artifact` or `workflow`.
 */
kind: ProjectRepositoryResourceKind, slug: string,
/**
 * The name the bundle declares, its slug when it cannot be read.
 */
name: string,
/**
 * `repository_only` until imported, then which side moved since the
 * import: `up_to_date`, `repository_newer`, `kronn_newer` or `conflict`.
 */
status: ProjectRepositoryResourceStatus, repository_fingerprint: string,
/**
 * The Artifact or workflow its import made, while it exists.
 */
target_id?: string, imported_at?: string,
/**
 * The working copy holds the version of this Kronn, which HEAD does not yet.
 */
uncommitted: boolean, };

/**
 * `GET /api/projects/{id}/repository-bundles/content?path=` — a bundle's text,
 * for the import dialog.
 */
export type RepositoryBundleContent = { path: string, content: string, };

/**
 * KT-2202 — the bundle an import reads from the project's repository, so the
 * import remembers where its copy came from.
 */
export type RepositoryBundleOrigin = { project_id: string, path: string, };

/**
 * A native `SKILL.md` found outside `kronn/` (`.claude/skills`,
 * `.agents/skills`…), addressed by its repository-relative path.
 */
export type RepositoryNativeSkillRequest = { relative_path: string,
/**
 * "Copy into Kronn" only: replace an existing Kronn copy that differs
 * from the repository file. Without it, that copy is never overwritten.
 */
overwrite_kronn_changes?: boolean, };

/**
 * KT-2202 — what a transfer does with the README of a published resource.
 */
export type RepositoryReadmeNote = "own_text" | "left_alone";

/**
 * What the repository and Kronn hold for one resource, and what differs,
 * computed when someone opens its sheet rather than on every listing: the
 * listing only says *that* the two sides differ (its `status`), never *how*,
 * and carries no content. The Kronn side is the masked rendering a publish
 * would write, so it holds no secret value; the repository side is the file as
 * it stands.
 */
export type RepositoryResourceComparison = {
/**
 * Every file of the resource with its text on each side that holds it —
 * the content itself, whether or not the two sides agree. Empty when
 * neither side has a file.
 */
files: Array<RepositoryResourceFileContent>,
/**
 * Real unified diff of the resource's main file (the rendered HTML for
 * an artifact). Present only for `repository_newer`, `kronn_newer` and
 * `conflict`; `file_diffs` carries every file.
 */
diff?: string,
/**
 * One unified diff per differing file — an artifact's `artifact.yaml`
 * and `index.html` each get their own entry.
 */
file_diffs: Array<RepositoryResourceFileDiff>,
/**
 * Field-by-field diff of the resource definition (trigger, commands,
 * agents, models…). Populated for workflow, Quick API and Quick Exec,
 * for the same three states as `diff`.
 */
field_diff: Array<RepositoryResourceFieldDiff>, };

/**
 * One differing field between the repository and Kronn definitions of a
 * resource, addressed by a dotted path into the resource JSON (e.g.
 * `steps.0.agent`). Either side may be absent when the field only exists on
 * one of them.
 */
export type RepositoryResourceFieldDiff = { field: string, repository?: any, kronn?: any, };

/**
 * One file of a resource as each side holds it. A side without the file has
 * no text (`None`), which is how the sheet knows a mode has nothing to show.
 */
export type RepositoryResourceFileContent = { path: string,
/**
 * The file as it stands in the repository; absent when it is not there.
 */
repository?: string,
/**
 * The masked rendering Kronn would write; absent when Kronn has none.
 */
kronn?: string,
/**
 * A side was cut at the size bound. The diff always covers the whole file.
 */
truncated: boolean, };

/**
 * The unified diff (repository side against Kronn side) of one file a
 * resource is written to.
 */
export type RepositoryResourceFileDiff = { path: string, diff: string, };

/**
 * One edge of the reference graph between a project's resources, seen from
 * either end.
 */
export type RepositoryResourceLink = { kind: ProjectRepositoryResourceKind,
/**
 * The linked resource's listing `id`; the id the reference points at when
 * the target is `missing`.
 */
id: string,
/**
 * The linked resource's stable `(kind, slug)` identity. Absent when
 * `missing`: nothing known to derive it from.
 */
slug?: string,
/**
 * Display name; the referenced id when `missing`.
 */
name: string,
/**
 * Nothing the project holds answers to this reference: no resource of
 * this project in Kronn, none in its repository. It may still exist
 * elsewhere (another project, the global scope), where a publish or an
 * import would not carry it.
 */
missing: boolean, };

/**
 * A catalog skill a repository workflow depends on.
 */
export type RepositoryResourceSkill = { id: string, name: string, };

/**
 * Why Kronn cannot write into a repository right now — a code the UI
 * translates, never a raw error message.
 */
export type RepositoryWriteBlocker = "kronn_path_is_file" | "repository_read_only" | "repository_unreadable" | "repository_outside_mounts";

/**
 * A secret name a resource requires (`secret://NAME` in its file, listed in
 * `kronn/kronn.toml`), with whether Kronn's encrypted store holds it: the
 * name is a stored env key of a config this project can use. Names only —
 * no value is ever read.
 */
export type RequiredSecretStatus = { name: string, configured: boolean, };

/**
 * The settings a workflow actually runs with.
 */
export type ResolvedGenSettings = { steps: number, cfg: number, sampler: string, scheduler: string, };

/**
 * ADR-005 portability tier. Deliberately serialized as the literal `N0` /
 * `N1` / `N2` used throughout the ADR and `kronn/INDEX.md`, not
 * `snake_case`, so the API value matches the vocabulary humans read.
 */
export type ResourceAdrLevel = "N0" | "N1" | "N2";

/**
 * One named reference of a workflow (KT-1448): which object, by id.
 */
export type ResourceRef = { kind: ResourceRefKind, id: string, };

/**
 * The kind of object a workflow ref names (KT-1448).
 */
export type ResourceRefKind = "page" | "workflow" | "quick_prompt" | "quick_api" | "quick_exec" | "skill";

/**
 * One timestamped response from a vendor transcript, as the bridge reports it.
 */
export type ResponseUsage = {
/**
 * RFC3339 instant the vendor recorded for this response.
 */
at: string, input: number | null, cache_creation: number | null, cache_read: number | null, output: number | null, };

export type RestoreAuditStateRequest = {
/**
 * The commit `state_in_history` named.
 */
commit: string, };

/**
 * What a fresh session needs to continue, and nothing else.
 */
export type ResumeBundle = {
/**
 * The current objective, truncated if enormous.
 */
objective: string | null,
/**
 * Unticked DoD sentences of the objective: what "done" still means.
 */
open_dod: Array<string>,
/**
 * Tasks in flight — the shape of the work, one line each.
 */
active_tasks: Array<BundleTask>,
/**
 * Blocked tasks with their stated reason. Kept even when the budget is
 * tight: a fresh session that re-attempts a blocked task wastes far more
 * than the bytes this costs.
 */
blockers: Array<string>,
/**
 * Sections that were cut for size, named. A bundle that silently dropped
 * blockers would be worse than one that admits it.
 */
omitted: Array<string>, bytes: number, };

export type ResumeInterruptedRequest = {
/**
 * Explicit operator acknowledgement that a mechanically side-effecting
 * step may already have committed before the crash. False/missing keeps
 * the resume fail-closed.
 */
retry_uncertain_effect?: boolean,
/**
 * KT-2088 — the failure the caller read (the `occurrence` of the run's
 * resumable failure): required to confirm a Failed run's effect, refused
 * on a run that is not Failed any more.
 */
failure_occurrence?: string, };

/**
 * Response for [`resume_interrupted`].
 */
export type ResumeRunResponse = { run_id: string, new_status: RunStatus, };

/**
 * KT-2142 — uncompacted runs grouped by what keeps their outputs.
 */
export type RetentionHold = {
/**
 * `not_finished`, `rated`, `worktree`, `parent_resumable`,
 * `referenced:<table>.<column>`, `scheduled_window` or `manual_window`.
 */
reason: string, runs: number, bytes: number, };

/**
 * KT-2142 — where the retention and reclaim work stands, for the disk report.
 */
export type RetentionProgress = { running: boolean,
/**
 * `settling`, `compacting`, `deleting`, `reclaiming` or `vacuuming`.
 */
phase: string | null, started_at: string | null, settled: number, compacted: number, deleted: number, reclaimed_bytes: number,
/**
 * While `vacuuming`: how long the rewrite should take.
 */
estimate_secs: number | null, finished_at: string | null, error: string | null,
/**
 * Why the last run left free pages in the file.
 */
note: string | null, };

export type RetryAgentDispatchRequest = {
/**
 * Failed dispatch referenced by the durable System error card.
 */
dispatch_id: string,
/**
 * Stable per-click key. A repeated browser request returns the same
 * replacement job instead of launching the provider twice.
 */
idempotency_key: string, };

export type RetryAgentDispatchResponse = { dispatch_id: string, trigger_message_id: string, agent_type: AgentType, duplicate: boolean, };

export type RetryConfig = { max_retries: number, backoff: string, };

export type RevalidateAuditRequest = { agent: AgentType,
/**
 * The exact model to run on, instead of the tier's (KT-2753).
 */
model?: string,
/**
 * Apply only deterministic citation repairs, even when agent work remains.
 * Omitted or false preserves the existing combined reverification flow.
 */
deterministic_only?: boolean,
/**
 * KT-1324 — see [`LaunchAuditRequest::accept_unverified_agents`].
 */
accept_unverified_agents?: boolean, connection_id?: string, tier?: ModelTier | null, };

/**
 * What "Revalider l'audit" does with one section (KT-1168).
 */
export type RevalidationAction = "reanchor" | "agent" | "human" | "manual";

/**
 * `GET /api/projects/:id/revalidation`: the deterministic part of
 * "Revalider l'audit", computed without writing anything.
 */
export type RevalidationPlan = { sources_state: SourcesState,
/**
 * Sections with something to do; clean ones are left out.
 */
sections: Array<RevalidationSection>,
/**
 * Full audit steps the bounded agent pass runs, in chain order.
 */
agent_steps: number[], reanchor_count: number, human_count: number,
/**
 * Sections per verdict over every doc, and how many of the stale ones
 * nobody revised since validation (KT-1168).
 */
relevance: RelevanceCounts,
/**
 * The sections Kronn cannot measure (no citation, no path), listed so
 * each is confronted with the code: by a person or by the agent pass.
 */
unanchored: Array<SectionRelevance>,
/**
 * The docs made only of such sections, with their last re-read date.
 */
unanchored_docs: Array<UnanchoredDoc>, };

export type RevalidationSection = { doc: string,
/**
 * The Full audit step that owns the doc, when one does.
 */
step: number | null, action: RevalidationAction, doc_missing: boolean,
/**
 * Moved citations outside human sections, re-anchored without an agent.
 */
reanchor: Array<CitationStatus>,
/**
 * Broken citations outside human sections.
 */
broken: Array<CitationStatus>, human: Array<HumanCitationTodo>,
/**
 * The doc's sections that are outdated or no longer relevant to the
 * code, with the evidence and the corrections Kronn proposes.
 */
relevance: Array<SectionRelevance>, };

/**
 * Principal → backend review (ADR §5, KT-319). `comment` is schema-optional but
 * REQUIRED when `decision == request_changes` (a change request with no reason
 * is not actionable — DoD-4); that conditional is enforced by the parse layer,
 * not expressible in the JSON subset.
 */
export type ReviewDecisionV1 = { version: string, task_ref: string, decision: ReviewVerdict,
/**
 * Exact delivered HEAD the reviewer inspected. Required by the parse
 * layer for approval; optional for request_changes, whose findings may be
 * issued before the reviewer finishes every validation.
 */
reviewed_head_sha: string | null, verify_only?: VerifyOnly,
/**
 * Principal-owned evidence for worker-unmet DoD items, bound durably to
 * this review's execution attempt and reviewed HEAD.
 */
dod_verifications: Array<ReviewDodVerification>, comment: string | null, findings: Array<ReviewFinding>, };

/**
 * Evidence produced by the authorized reviewer for a DoD item the worker
 * could not verify itself (most often a shell test on an HTTP worker). It is
 * persisted inside the attempt-scoped ReviewDecision, never inferred from a
 * mutable Planning checkbox.
 */
export type ReviewDodVerification = { dod_id: string, met: boolean, evidence: string,
/**
 * KT-1254 — `post_integration` (with `met: false`) declares the item a
 * principal live check made after integration: approve integrates with it
 * pending and the task closes once it is ticked with evidence.
 */
verification?: PlanningDodVerification | null,
/**
 * KT-1291 — the task (`KT-1290`) that now holds this requirement, with
 * `met: false`: approve integrates without the item, which is detached
 * from this task and named in an event. Accepted only when that task
 * exists, is open and holds the requirement.
 */
carried_to?: string | null, };

/**
 * A structured review finding (ADR §5). `issue` is required; `path` / `line`
 * locate it when applicable.
 */
export type ReviewFinding = { path: string | null, line: number | null, issue: string, };

/**
 * One finding: a cause, where it lives, and what is known about it.
 */
export type ReviewLedgerFinding = { id: string, repo: string, pr_number: number,
/**
 * The head the evidence was gathered against. A finding settled at one SHA
 * is not automatically settled at the next.
 */
settled_at_sha: string, root_cause_fingerprint: string, path: string | null, line_start: number | null, line_end: number | null, scenario: string, status: FindingStatus,
/**
 * What makes the status checkable. `None` = unproven, which must stay
 * distinguishable from proven-clean.
 */
evidence: string | null, proving_test: string | null, fixing_commit: string | null,
/**
 * How many comments described this one cause. A count above one is a signal
 * about the review, not noise — it is why dedup was needed.
 */
symptom_count: number, };

export type ReviewPayload = { repo: string, pr_number: number, head_sha: string,
/**
 * The findings this head can have changed. Everything else keeps the
 * evidence it already has.
 */
to_replay: Array<PayloadFinding>,
/**
 * Settled and untouched, so deliberately absent. A count rather than a list:
 * leaving them out IS the delta.
 */
settled_untouched: number, changed_paths: Array<string>,
/**
 * The real number, which may exceed what `changed_paths` shows.
 */
changed_paths_total: number,
/**
 * One line per mechanical check already run, from Quick Exec.
 */
mechanical_evidence: Array<string>,
/**
 * Everything left out, named. An omission a reader cannot see is
 * indistinguishable from an absence.
 */
omissions: Array<string>, };

/**
 * The principal's verdict on a delivered attempt.
 */
export type ReviewVerdict = "approve" | "request_changes";

export type ReviewedWorkflowChanges = { workflow_id: string, revision: string, };

/**
 * Atomic edit/resend request. `expected_revision` is the opaque timestamp
 * exposed on the target message. `idempotency_key` is generated once by the
 * UI and reused when the same HTTP request is retried.
 */
export type ReviseMessageRequest = { message_id: string, content: string, expected_revision: string, idempotency_key: string, targets?: Array<MessageTarget>, target_all?: boolean, target_agent?: AgentType | null,
/**
 * Plural replacement for `target_agent`; empty preserves legacy clients.
 */
target_agents?: Array<AgentType>,
/**
 * Retry resends a turn whose original targets may have left the room
 * since. With this set, targets that are no longer part of the
 * discussion are dropped (and counted in the receipt) instead of failing
 * the whole revision; an explicit edit leaves it unset and stays strict.
 */
drop_departed_targets?: boolean, };

/**
 * DELETE /api/discussions/:id/messages/:message_id
 */
export type ReviseNoteRequest = { content: string, };

export type RevokeDiscussionProjectRequest = { reason?: string | null, };

export type RevokeRequest = { authority: string, credential_id: string, reason: string, };

/**
 * Withdraw one project from a workflow's scope, or all of it.
 */
export type RevokeWorkflowScopeRequest = {
/**
 * `None` (and `all` false) withdraws everything.
 */
project_id?: string | null,
/**
 * Withdraw only the every-project entry.
 */
all?: boolean, };

export type RoomAgentCodeAccess = { agent: AgentType, edit: CodeEdit,
/**
 * What a project opened in `read` gives it.
 */
read: ReadEdit, };

/**
 * KT-2353 — what a room has to publish.
 */
export type RoomPublication = { discussion_id: string, repositories: Array<PublicationRepository>,
/**
 * What the repositories stand for now; a card posted for another state
 * is superseded.
 */
fingerprint: string, };

export type RotateAdminRequest = {
/**
 * The CURRENT admin secret. Nothing else opens this door.
 */
authority: string, };

/**
 * A path, never a secret. The new plaintext goes to the operator's private
 * file and travels over no wire — an API that could hand back the admin secret
 * would be the hole this lot exists to close.
 */
export type RotateAdminResponse = { path: string, };

export type RotateRequest = { authority: string, credential_id: string, };

/**
 * Rotation metrics — KT-193 DoD 6.
 *
 * "Show the gain and any loss of quality or continuity." Both halves matter: a
 * figure that only showed the saving would be advertising, and the whole release
 * rests on numbers being checkable.
 *
 * The gain is what rotating buys: traffic per turn falls when a session stops
 * carrying a week of history. The loss is what it costs: a fresh session may
 * re-ask something the old one knew.
 */
export type RotationMetrics = { agent_type: string,
/**
 * Sessions with at least one real counter. The rest are excluded from the
 * averages entirely rather than counted as cheap.
 */
measured_sessions: number,
/**
 * Sessions with no readable counter. Named so an average over 3 of 40
 * sessions cannot pass for a fact about all 40.
 */
unmeasured_sessions: number,
/**
 * Median traffic per posted turn, across measured sessions. Median and not
 * mean: one 4-billion-token session would drag a mean anywhere.
 */
median_traffic_per_turn: number | null,
/**
 * The heaviest measured session — the case a cap is meant to catch.
 */
worst_traffic: number | null,
/**
 * Turns posted by sessions that produced no measurable traffic. A CONTINUITY
 * signal, not a saving: a session that spoke without spending is usually one
 * whose telemetry is missing, and reading it as efficiency would be exactly
 * the wrong conclusion.
 */
turns_without_traffic: number, };

export type RtkActivateRequest = {
/**
 * Agents the frontend wants RTK hooks on. The backend filters this
 * to only agents RTK supports before spawning.
 */
agents: Array<AgentType>, };

export type RtkActivateResponse = {
/**
 * Overall success — true if every RTK-supported agent invocation
 * exited 0. A single failure flips this to false so the frontend can
 * surface an error toast even when some agents succeeded.
 */
success: boolean,
/**
 * Concatenated stdout of every per-agent invocation, prefixed with
 * the agent name. Useful when the user wants to see what RTK did.
 */
stdout: string,
/**
 * Concatenated stderr. Empty when `success` is true.
 */
stderr: string,
/**
 * Per-agent outcomes — surfaces which agent failed when success is
 * partial. Empty when nothing ran (no compatible agent installed).
 */
per_agent: Array<RtkAgentActivation>, };

export type RtkAgentActivation = { agent_type: AgentType, success: boolean, stdout: string, stderr: string, };

export type RtkSavings = {
/**
 * `true` when we got a readable response from RTK. Frontend uses this
 * flag to decide whether to render the counter at all — when RTK is
 * absent or the CLI output shape changes, we degrade silently rather
 * than showing a zero that would look like "RTK saved nothing".
 */
available: boolean,
/**
 * Best-effort sum of tokens RTK reports as saved. 0 when `available`
 * is false.
 */
total_tokens_saved: number,
/**
 * Rough compression ratio in [0, 100]. 0 when `available` is false.
 */
ratio_percent: number,
/**
 * Number of compression samples RTK has on record.
 */
sample_count: number, };

export type RtkState = { gain: SourceState, session: SourceState, discover: SourceState, hook_audit: SourceState, cc_economics: SourceState, };

export type RtkStateResponse = { state: RtkState,
/**
 * The panel as text, already bounded — what an agent should read instead of
 * five command outputs.
 */
rendered: string, };

export type RtkVersionInfo = {
/**
 * `true` when `rtk --version` ran and we got a numeric prefix back.
 * Hides the freshness pill cleanly when RTK is absent.
 */
available: boolean,
/**
 * Numeric prefix of `rtk --version`'s stdout, e.g. "0.37.2". `None`
 * when the call failed or the output couldn't be parsed.
 */
installed: string | null,
/**
 * Latest stable version from the official release source.
 */
latest_known: string | null, checked_at: string | null, check_error: string | null,
/**
 * True iff `installed < latest_known` under lenient semver. The
 * frontend renders the "update available" pill from this flag only —
 * keeps the freshness logic centralised in one Rust comparator.
 */
update_available: boolean,
/**
 * The upgrade for the install that resolves, `None` for an install RTK
 * documents no upgrade for (a cargo build, KT-1956).
 */
update_command: string | null,
/**
 * The host's RTK beside the image's, `None` outside Docker (KT-2613).
 */
host: HostRtk | null,
/**
 * ccusage is invoked by Kronn's usage and RTK economics integrations.
 * Its installed and available versions remain distinct from RTK's.
 */
ccusage: CliReleaseInfo, };

export type RunAgentRequest = {
/**
 * Stable per-click key. Reusing it after a transport retry returns the
 * original durable obligation instead of launching a second agent turn.
 */
idempotency_key?: string | null, };

/**
 * What deleting runs did (KT-1197): their folders go with them.
 */
export type RunDeletion = { deleted: number, kept: Array<KeptRun>,
/**
 * Branches left in place because they hold commits no base has.
 */
kept_branches: Array<string>, };

export type RunOutcome = {
/**
 * Every discussion produced, even beyond the ones listed.
 */
discussion_count: number, discussions: Array<RunOutcomeDiscussion>, };

export type RunOutcomeAgentStatus = "working" | "answered" | "failed" | "cancelled" | "idle";

export type RunOutcomeDiscussion = { id: string, title: string, agent: AgentType, agent_status: RunOutcomeAgentStatus,
/**
 * The beginning of the agent's latest answer: agents lead with their
 * verdict, so this is the part a card has room for.
 */
answer_excerpt: string | null, answer_truncated: boolean, answered_at: string | null,
/**
 * Why the agent failed, when it did.
 */
diagnostic: string | null, updated_at: string, };

/**
 * 0.6.0 — payload for `POST /api/quick-apis/:id/run`. Lets the user
 * launch a saved QuickApi standalone (Run drawer in the Quick APIs page),
 * passing values for the declared `variables`.
 */
export type RunQuickApiRequest = {
/**
 * Map of variable name → user-entered value. Keys must match
 * `QuickApi.variables[*].name`. Missing keys for required variables
 * get the call rejected before any HTTP fires.
 */
variables?: Record<string, string>, };

/**
 * Response from `POST /api/quick-apis/:id/run`. Mirrors the
 * `/test-api-call` shape so the frontend can reuse the same UI.
 */
export type RunQuickApiResponse = { run_id: string, success: boolean, duration_ms: number,
/**
 * Parsed envelope (data/status/summary) on success, `None` on failure.
 */
envelope: JsonValue | null,
/**
 * Error message on failure, `None` on success.
 */
error: string | null, };

export type RunQuickExecRequest = { variables?: Record<string, string>, };

export type RunQuickExecResponse = { run_id: string, success: boolean, duration_ms: number, exit_code: number | null, data: any, stdout: string | null, stderr: string | null, error: string | null, };

/**
 * KT-2142 — the retention settings the disk report explains.
 */
export type RunRetentionView = {
/**
 * `server.run_payload_retention_days`, every plain run (`0` = off).
 */
payload_days: number,
/**
 * `server.run_payload_keep_last_runs`, scheduled workflows (`0` = off).
 */
keep_last_runs: number,
/**
 * `server.run_payload_scheduled_days`, scheduled workflows (`0` = off).
 */
scheduled_days: number,
/**
 * `server.run_step_output_max_kib` (`0` = no cap).
 */
step_output_max_kib: number, };

export type RunStatus = "Pending" | "Running" | "Success" | "Partial" | "Failed" | "Cancelled" | "WaitingApproval" | "StoppedByGuard" | "Interrupted" | "WaitingQuota" | "Routed";

export type SafetyCheckRequest = {
/**
 * The saved workflow, to know whether another one runs it as a sub-workflow.
 */
workflow_id?: string, project_id?: string,
/**
 * The project is chosen at launch (multi-project workflow).
 */
per_run_project?: boolean, safety: WorkflowSafety, };

/**
 * A stored setting this host would refuse at run time, shown before any run.
 */
export type SafetyWarning = "sandbox_outside_container" | "limits_without_directory" | "limits_without_git" | "approval_on_sub_workflow";

/**
 * The action the §4bis boot saga takes for an in-flight integration, decided by
 * comparing durable checkpoints against the *real* parent tip. Pure logic so it
 * is testable without a Git repo (the actual ref reads + apply are KT-320/322).
 */
export type SagaResumeAction = "RebuildCandidate" | "RunValidations" | "ApplyFastForward" | "IdempotentClose" | "BlockDirtyTarget" | "NoOp";

export type SaveApiKeyRequest = { id?: string | null, name: string, provider: string, value: string, };

/**
 * What is left out keeps its value on a saved workflow; on a new one, Kronn proposes the
 * inputs and outputs it reads in the graph.
 */
export type SaveGraph = {
/**
 * Absent: a new one.
 */
id?: string, name?: string, description?: string, needs?: string, graph?: Record<string, unknown>,
/**
 * Instead of `graph`: a run ComfyUI still has in its history.
 */
prompt_id?: string, inputs?: Array<GraphInput>, outputs?: Array<GraphOutput>,
/**
 * Empty: the ComfyUI of the settings.
 */
endpoint?: string, timeout_secs?: number, };

/**
 * The saved briefing as the form's answers (KT-1196), read back from
 * `docs/briefing.md` or the DB notes so the form opens pre-filled.
 */
export type SavedBriefing = { purpose: string, team: string, maturity: string, dependencies: string, traps: string, additional: string, project: BriefingProjectAnswers | null, existing_docs: BriefingDocsAnswers | null,
/**
 * KT-1193 rules and bans, from their machine copy.
 */
project_rules: BriefingProjectRules | null, td_to_tasks: boolean, cross_audit_agents: Array<AgentType>, };

/**
 * One version of a saved workflow.
 */
export type SavedGraph = { name: string,
/**
 * What it makes and when to use it.
 */
description: string,
/**
 * What it needs that no check sees: a module, a memory size, a machine.
 */
needs: string, definition: GraphDefinition, };

export type ScanConfig = { paths: Array<string>, ignore: Array<string>,
/**
 * Max depth when scanning for git repos (2–10, default 4)
 */
scan_depth: number,
/**
 * Default AI doc folder, relative to each project root (KT-263). `None`
 * keeps the historical detection (`docs/` → `doc/` → `ai/`).
 */
default_docs_dir?: string,
/**
 * Repositories the owner hid from "Detect repositories" (KT-1684), by
 * path: a hidden one is reported `hidden` by the scan and never offered again.
 */
hidden_repos: Array<string>, };

/**
 * One signal. `payload` is what the hidden or encoded content decodes to,
 * with every invisible code point written as `\u{…}`: plain text, to be
 * displayed escaped and never rendered as markup.
 */
export type ScanFinding = {
/**
 * Stable rule id, e.g. `unicode.tag_chars`.
 */
rule: string, severity: ScanSeverity,
/**
 * Where: `SKILL.md`, `args[2]`, `tool "x" › description`…
 */
location: string,
/**
 * Byte offset in the located text, or in the decoded layer when `depth > 0`.
 */
offset: number,
/**
 * 0 = the text itself; N = inside N layers of decoded base64.
 */
depth: number, payload: string,
/**
 * Set where the reader is an agent: the payload is left out, so the scan
 * never decodes hidden content for the model it is meant to protect.
 */
payload_withheld: boolean, };

/**
 * One coded reason and the values its sentence names: `location` (the
 * subject's own text, shown apart from the sentence), `max` (a limit) and
 * `detail` (an English detail for a developer).
 */
export type ScanIncompleteReason = { code: ScanReasonCode, params?: { [key in string]: string }, };

/**
 * KT-2340 — why part of a subject was not scanned, as a code the interface
 * words in its own language (`scan.reason.<code>`).
 */
export type ScanReasonCode = "total_budget_exceeded" | "too_many_findings" | "input_truncated" | "command_line_truncated" | "value_truncated" | "too_many_addresses" | "encoding_too_deep" | "json_too_deep" | "too_many_tools_to_compare" | "skill_link_too_long" | "binary_file" | "too_many_files" | "not_scanned_completely" | "environment_unreadable" | "tools_not_read" | "tools_list_incomplete" | "stored_scan_unreadable" | "skill_md_unreadable" | "folder_budget_exceeded" | "folder_file_partial" | "file_unreadable" | "folder_unlisted" | "too_many_entries" | "nested_too_deep" | "link_or_special_file";

export type ScanReport = { state: ScanState, findings: Array<ScanFinding>,
/**
 * False when part of the input was not scanned; `incomplete_reasons` says why.
 */
complete: boolean, incomplete_reasons: Array<string>,
/**
 * KT-2340 — the same reasons, coded and in the same order: the interface
 * words these. Empty in a report stored before them.
 */
incomplete_codes?: Array<ScanIncompleteReason>, };

export type ScanSeverity = "flagged" | "blocked";

/**
 * The state of one scanned subject. `NoSignal` is not a guarantee, and
 * `Unscanned` covers both "never scanned" and "not scanned completely".
 */
export type ScanState = "blocked" | "flagged" | "no_signal" | "unscanned";

export type ScheduleAgentWakeRequest = { delay_seconds: number, reason: string, dedupe_key: string, task_execution_id?: string | null, };

/**
 * Last scheduled result per project path; the report itself is recomputed
 * on every read, the cron only records when it last looked and what it saw.
 */
export type ScheduledCheck = { checked_at: string, sources_state: SourcesState, broken_count: number, };

export type ScopeAccess = "read" | "plan" | "code";

export type ScopeGrantSource = "link" | "request" | "all" | "general";

export type ScopeRequestStatus = "pending" | "approved" | "declined";

export type Section = { heading: string, bytes: number, class: SectionClass,
/**
 * Why it was classed that way. Kept because a classification a human cannot
 * check is a classification they will either trust blindly or ignore.
 */
because: string, };

export type SectionCitations = {
/**
 * Doc path relative to the project root, as `ai_file` in the drift report.
 */
doc: string, recorded_at: string, reason: RecordReason, stale: boolean, doc_missing: boolean,
/**
 * The doc was edited since its citations were recorded.
 */
doc_changed: boolean, unchanged_count: number,
/**
 * Broken and moved citations only; unchanged ones are counted above.
 */
citations: Array<CitationStatus>,
/**
 * Citations the doc carries now that were never fingerprinted.
 */
unrecorded: Array<string>, };

/**
 * What a section is, for the purpose of deciding whether it must be loaded every
 * time.
 */
export type SectionClass = "critical" | "universal" | "routed" | "historical" | "duplicated" | "possibly_obsolete";

export type SectionRelevance = { doc: string,
/**
 * The Markdown heading; empty for the text before the first heading.
 */
heading: string, verdict: SectionVerdict,
/**
 * The anchors that no longer resolve.
 */
evidence: Array<RelevanceEvidence>, corrections: Array<ProposedCorrection>,
/**
 * The section's text is exactly what was recorded at validation: nobody
 * revised it although the code it describes changed.
 */
untouched_since_code_changed: boolean, };

export type SectionVerdict = "anchors_intact" | "outdated" | "no_longer_relevant" | "unanchored";

export type SendMessageRequest = { content: string,
/**
 * Notes remain visible in the human timeline but never wake or enter an
 * agent's context unless an explicit note-reading tool is used.
 */
channel?: MessageChannel,
/**
 * Durable target identities selected by current clients. Unlike the
 * compatibility `target_agents` projection, this distinguishes the
 * configured discussion agent, a one-shot agent, and a joined CLI.
 */
targets?: Array<MessageTarget>,
/**
 * Expand to every responder already visible in the discussion: the
 * configured agent, previously-addressed one-shot agents, and non-left
 * joined CLI sessions. It never means every installed agent.
 */
target_all?: boolean,
/**
 * Every explicit `@agent` addressee, deduplicated in textual order.
 * `target_agent` below remains accepted for older clients.
 */
target_agents?: Array<AgentType>, target_agent?: AgentType | null, client_message_id?: string | null,
/**
 * KT-619 — the human's publication grant, when this message carries a
 * `kronn-important` fence. Absent for every ordinary message, and absent
 * is simply "no card": this endpoint has no caller identity of its own, so
 * the grant is the only thing that can authorise one.
 */
publication_grant?: string | null,
/**
 * The single-use proof issued for this exact body, in this room.
 */
publication_proof?: string | null,
/**
 * Persist the User turn and its dispatch obligations without claiming a
 * runner for this HTTP/SSE request. Used by the durable composer outbox:
 * the scheduler starts it only after the discussion's current run ends.
 */
defer_dispatch?: boolean, reply_to_message_id?: string | null,
/**
 * KT-1111 — values to mask out of `content` before it is stored or
 * sent to a model. Used for this request only, never stored.
 */
assistant_secrets?: Array<string>,
/**
 * KT-2343 — the custom-API helper's description, sent apart from
 * `content`: the server places it at the top of the message as an agent
 * reads it stored, never as sent.
 */
assistant_description?: string | null, };

export type ServerConfig = { host: string, port: number,
/**
 * Custom domain for CORS and TLS (e.g. "kronn.local")
 */
domain: string | null,
/**
 * Accept federation peers (inbound `/api/ws` peers, the peer HTTP routes)
 * and dial contacts. Off by default: a peer is identified only by its
 * invite code until pairing secrets exist (KT-1033).
 */
p2p_enabled: boolean,
/**
 * Extra browser origins of this Kronn's frontend (LAN or Tailscale
 * aliases), exact `scheme://host[:port]`. Checked on the WS upgrade.
 */
frontend_origins: Array<string>,
/**
 * 0.8.11 (B6) — optional webhook (Slack/Teams/generic JSON) fired when a
 * scheduled/triggered run ends in a non-success terminal state
 * (Failed / Interrupted / StoppedByGuard). Lets an autonomous cron that
 * dies at 6am surface immediately instead of being discovered by opening
 * the UI. Empty/None = no notification. Also settable via
 * `KRONN_FAILURE_NOTIFY_URL`.
 */
failure_notify_url: string | null,
/**
 * Delete whole workflow runs older than N days. `0` (default) never
 * deletes run history. Applies the same rules as the payload trim below
 * (plain, terminal, unreferenced runs that own no worktree), in chunks.
 */
run_retention_days: number,
/**
 * KT-984 — blank the step outputs of workflow runs finished more than N
 * days ago, keeping every run row and its metadata. `0` keeps outputs
 * forever. Off on every install until the user chooses a window (Settings
 * suggests 30). See `db::run_retention` for what is never touched.
 */
run_payload_retention_days: number,
/**
 * KT-2142 — keep the step outputs of the last N runs of each scheduled
 * workflow; older ones are compacted. On for every install, fresh or
 * upgraded, so a base nobody tuned stays bounded. `0` turns the rule off.
 */
run_payload_keep_last_runs: number,
/**
 * KT-2522 - revisions each workflow keeps, besides those a kept run executed (`0` = all).
 */
workflow_revisions_kept: number,
/**
 * KT-2772 - revisions each Artifact keeps, unless it has a limit of its own (`0` = all).
 */
page_revisions_kept: number,
/**
 * KT-2142 — compact the outputs of scheduled runs finished more than N
 * days ago, whichever of this and the count rule comes first. `0` = off.
 */
run_payload_scheduled_days: number,
/**
 * KT-2142 — most KiB of one step output a finished run stores: the head
 * and the tail are kept around a note of the full size. `0` = no cap.
 */
run_step_output_max_kib: number,
/**
 * Encrypted execution-variable snapshot retention. `0` keeps metadata
 * but disables value retention. Product default: 30 days.
 */
execution_variable_retention_days: number,
/**
 * Days after which boot reclaims the clean worktree of an `Interrupted`
 * run nobody resumed; its commits stay on a preserved branch. `0` = never.
 * KT-2088 — the same lifetime for a `Failed` run resumable from its failed
 * step: past it, its worktree, artifacts, pins and values are released.
 */
interrupted_worktree_ttl_days: number,
/**
 * KT-373 — refuse to provision a worktree below this much free disk, in
 * GiB. On 2026-08-21 the dev volume hit 100% with seven worktrees each
 * holding its own Rust `target/`; provisioning kept going until nothing
 * worked. A build that is refused costs a message, a build that fills the
 * disk costs the machine.
 */
disk_critical_gib: number,
/**
 * Warn — but still provision — below this much free disk, in GiB. Must
 * stay above `disk_critical_gib` to mean anything; see
 * `disk_thresholds()`, which is the only place they are read together.
 */
disk_warning_gib: number,
/**
 * KT-1318 — free space, in GiB, a worker launch (or a full audit) needs on
 * the volume holding the worktrees and lane build dirs. Below it Kronn
 * sweeps its orphaned lane build dirs first, then refuses the launch with
 * the reason and an alert in the principal room. `0` disables the guard.
 */
disk_launch_min_free_gib: number,
/**
 * KT-1318 — hours a Kronn-created lane build dir must be unwritten, with no
 * live worktree, before a sweep (boot, periodic, pressure) may remove it.
 */
disk_sweep_idle_hours: number,
/**
 * KT-1691 — days a Blocked or Interrupted execution's lane build dir must
 * have been unwritten before it becomes purgeable (by a confirmed
 * per-entry delete, never by a sweep). Its worktree and branch stay.
 */
disk_stalled_build_days: number,
/**
 * KT-1197 — worktrees of one project past which the Disk page warns, set
 * below the 64 a Claude worker's sandbox takes on macOS. `0` = no warning.
 */
disk_worktree_warn_count: number,
/**
 * KT-1197 — the same for their total size, in GiB. `0` = no warning.
 */
disk_worktree_warn_gib: number,
/**
 * Maximum concurrent agent processes (default: 5)
 */
max_concurrent_agents: number,
/**
 * Agent stall timeout in minutes — abort if no output for this long (default: 5)
 */
agent_stall_timeout_min: number,
/**
 * Absolute wall-clock limit for one agent execution, even while it keeps
 * producing output (default: 30). This is distinct from the inactivity
 * watchdog above and is read when each new run starts.
 */
agent_global_timeout_min: number,
/**
 * Absolute wall-clock limit for locally-served HTTP agents (Ollama).
 * Local inference is legitimately much slower than a hosted CLI, so it
 * has an explicit, visible budget instead of a hidden runtime multiplier.
 */
local_agent_global_timeout_min: number,
/**
 * KT-405 — per-model context override, persisted (unlike
 * `KRONN_OLLAMA_NUM_CTX_CAP`, which is process-global and disappears on
 * restart). Keyed by the exact Ollama model tag (`"qwen3.8:27b-mlx"`).
 * The env var still wins when set — it is the break-glass escape hatch
 * for an operator who cannot reach the UI; this is the persistent,
 * per-model dial meant to be set once and forgotten. Bounds and warnings
 * against the model's advertised window / this machine's RAM ceiling are
 * enforced at the setter, not here — a deserialized config from an older
 * Kronn or a smaller machine must still load.
 */
ollama_context_overrides: { [key in string]: number },
/**
 * KT-1529 — hard ceiling, in bytes, on one discussion message or initial
 * prompt. The everyday limit is derived from the target model's context
 * window; this is the safety net above every window (default: 4 MB).
 */
max_prompt_bytes: number,
/**
 * User identity — displayed in messages and used for future multi-user
 */
pseudo: string | null,
/**
 * Email for Gravatar avatar (optional, decoupled from git)
 */
avatar_email: string | null,
/**
 * Short bio — who the user is, their role, expertise. Injected at the start of first message in a discussion.
 */
bio: string | null,
/**
 * Global context injected into discussions. Markdown content — glossary,
 * company conventions, stack overview, etc. Supplements project-level
 * `ai/` context. Stored in config.toml.
 */
global_context: string | null,
/**
 * When to inject global_context:
 * - `"always"` (default) — every discussion
 * - `"no_project"` — only discussions without a project
 * - `"never"` — disabled
 */
global_context_mode: string,
/**
 * 0.8.7 anti-hallucination mode: `off` | `warn` | `enforce`.
 *
 * - `off` — feature disabled, nothing injected or linted.
 * - `warn` (default) — P1 sourcing directive injected + P2 lint (heuristic + mechanical `[src:]` verification) surfaced as a non-blocking pill.
 * - `enforce` — same as `warn` in 0.8.7; reserved for the Phase 3 write-time refusal of unverifiable citations.
 *
 * See `core::anti_halluc`. Mirrored into the process-global flag at load + save.
 */
anti_hallucination_mode: string,
/**
 * Ask for line numbers even for unique definitions. Readers always accept both forms.
 */
citation_line_numbers: boolean,
/**
 * 0.10.0 — Continual Learning master toggle. **Default OFF (beta)**: the
 * feature writes agent-proposed learnings into injected truth files
 * (`docs/learnings.md` / user-context), so it ships opt-in to avoid a bug
 * polluting a user's docs. Gates capture (`learning_propose`), the
 * `kronn:section name="learnings"` doc pointer, and the UI badge/modal.
 * Validating/rejecting EXISTING pending candidates stays allowed when off
 * (drain, don't capture). See docs/research/continual-learning-0.10.0-spec.md §0.
 */
continual_learning_enabled: boolean,
/**
 * Show the per-message out-of-context note control in discussion
 * composers. Enabled by default; turning it off hides the authoring
 * affordance without deleting existing notes.
 */
discussion_notes_enabled: boolean,
/**
 * Debug mode — when true, the tracing subscriber is initialized at
 * `debug` level instead of `info`, producing significantly more
 * output on stdout. Lets users diagnose agent detection / project
 * scan issues themselves without needing to set `RUST_LOG` by hand.
 * Persisted in config.toml so it survives restarts. Toggleable from
 * the Settings UI or via `./kronn start --debug` (CLI flag wins for
 * the duration of that run).
 */
debug_mode: boolean,
/**
 * 0.8.6 phase 4 — default model tier applied to NEW creations
 * (discussions, QP drafts, workflow Agent steps) when the user
 * doesn't explicitly pick one in the form. STRICT semantic :
 * only consulted by creation flows on `componentDidMount` ; never
 * applied retroactively to existing items at execution time
 * (otherwise a user flipping the default to `Reasoning` would
 * silently 10x the cost of every legacy QP they launch).
 *
 * Persisted in `config.toml`. Defaults to `Default` for
 * backwards-compat — existing configs without the field keep
 * the prior hardcoded behaviour.
 */
default_model_tier: ModelTier,
/**
 * 0.8.6 phase 4 — default summary strategy applied to NEW
 * discussions. Flipped from `Auto` to `Off` because most modern
 * agents (Claude Code, Codex, Gemini-Pro) have large context
 * windows AND can pull older history on-demand via the
 * `disc_load_other` MCP tool — auto-summary just burns Economy
 * tokens for no win in those cases. The `Off` default makes
 * Kronn cheaper out of the box.
 *
 * Re-enable `Auto` (Settings) for small-context or HTTP agents when a
 * proactive summary is preferable. HTTP agents have no arbitrary MCP
 * bridge, but a discussion run may receive bounded Kronn-native history
 * tools; the chosen strategy remains an operator trade-off.
 *
 * Strict semantic — only consulted on NEW disc creation. Existing
 * discs keep their saved value (no retroactive change).
 */
default_summary_strategy: SummaryStrategy,
/**
 * Allow an agent's final prose to explicitly hand work to another
 * attached agent through a canonical `@alias`. Opt-in because one
 * generated reply can otherwise start additional paid runs.
 */
agent_handoffs_enabled: boolean,
/**
 * Maximum paid or cost-unknown handoffs spawned from one originating
 * human turn. Ollama is local and uses a separate fixed safety ceiling.
 */
agent_handoff_paid_limit: number,
/**
 * Remove the paid/unknown per-turn quota while keeping the structural
 * loop guards (attached agents only and bounded delegation depth).
 */
agent_handoff_paid_unlimited: boolean,
/**
 * Agents that cannot be started automatically from another agent's
 * generated reply. Empty keeps the historical allow-all behaviour.
 */
agent_handoff_blocked_agents: Array<AgentType>,
/**
 * Sidebar storage-weight indicator. Validation and fallback live in
 * `models::discussion_weight`; this is only the persisted field.
 */
discussion_weight: DiscussionWeightConfig,
/**
 * IANA zone crons, watches and `{{time.now}}` default to (KT-1103).
 * `None` follows the machine's zone, detected at boot.
 */
timezone?: string | null, };

export type ServerConfigPublic = { host: string, port: number, domain: string | null, max_concurrent_agents: number, agent_stall_timeout_min: number, agent_global_timeout_min: number, local_agent_global_timeout_min: number, auth_enabled: boolean, pseudo: string | null, avatar_email: string | null, bio: string | null, debug_mode: boolean,
/**
 * Whether discussion composers expose the out-of-context note control.
 */
discussion_notes_enabled: boolean,
/**
 * 0.8.6 phase 4 — default model tier for new disc/QP/WF agent steps.
 * Mirrored from `ServerConfig.default_model_tier` so the frontend
 * can pre-fill the tier picker on creation forms without an extra
 * round-trip. Strict semantic — never retroactive (see backing field
 * rustdoc).
 */
default_model_tier: ModelTier,
/**
 * 0.8.6 phase 4 — default summary strategy for new discussions.
 * `Off` by default in 0.8.6 onwards. UI surfaces an explanation of
 * when to re-enable (small-context agents without MCP access).
 */
default_summary_strategy: SummaryStrategy, citation_line_numbers: boolean, agent_handoffs_enabled: boolean, agent_handoff_paid_limit: number, agent_handoff_paid_unlimited: boolean, agent_handoff_blocked_agents: Array<AgentType>,
/**
 * Sidebar storage-weight indicator: lets the frontend skip the batch
 * call entirely when disabled, and grade colours without a round-trip.
 */
discussion_weight: DiscussionWeightConfig,
/**
 * Default retention for encrypted execution-variable snapshots.
 * Zero purges values as soon as the run reaches a terminal state.
 */
execution_variable_retention_days: number,
/**
 * Days a finished workflow run keeps its step outputs. Zero keeps them.
 */
run_payload_retention_days: number,
/**
 * KT-2142 - last runs of a scheduled workflow that keep their outputs (`0` = off).
 */
run_payload_keep_last_runs: number,
/**
 * KT-2522 - revisions each workflow keeps (`0` = all).
 */
workflow_revisions_kept: number,
/**
 * KT-2142 - days a scheduled run keeps its outputs (`0` = off).
 */
run_payload_scheduled_days: number,
/**
 * KT-2142 - KiB of one step output a finished run stores (`0` = no cap).
 */
run_step_output_max_kib: number,
/**
 * KT-1318 - free GiB a worker launch / full audit needs (`0` = guard off).
 */
disk_launch_min_free_gib: number,
/**
 * KT-1318 - hours a lane build dir must be idle before a sweep may take it.
 */
disk_sweep_idle_hours: number,
/**
 * KT-1691 - days a Blocked/Interrupted execution's build dir must be idle
 * before it becomes purgeable.
 */
disk_stalled_build_days: number,
/**
 * KT-1197 - worktrees of one project past which the Disk page warns.
 */
disk_worktree_warn_count: number,
/**
 * KT-1197 - the same for their size, in GiB.
 */
disk_worktree_warn_gib: number, p2p_enabled: boolean, frontend_origins: Array<string>,
/**
 * KT-1438 - copy lane seeds into task worktrees (default on).
 */
lane_seeds_copy_enabled: boolean,
/**
 * KT-1438 - seed Kronn's secret-free suggestions for a project that declared none.
 */
lane_seeds_adopt_suggested: boolean,
/**
 * KT-1438 - changing a project's lane seeds asks for the strong confirmation.
 */
lane_seeds_strong_confirm: boolean,
/**
 * KT-2152 - seconds a confirmation code stays valid for its tab; 0 is single use.
 */
strong_code_valid_secs: number,
/**
 * The zone set in Settings; `None` follows the machine.
 */
timezone: string | null,
/**
 * The zone in effect: `timezone`, else `timezone_detected`.
 */
timezone_effective: string,
/**
 * The machine's zone (`TZ`, then the OS setting, then UTC).
 */
timezone_detected: string, };

/**
 * Configurable ceilings for one CLI session.
 *
 * Defaults come from the real measurement above, deliberately generous: a cap
 * that fires on ordinary work would train people to ignore it, which is worse
 * than no cap at all.
 */
export type SessionBudget = {
/**
 * Cumulative traffic — everything the vendor reported, cache reads
 * included. It is the right axis because cache reads ARE the cost of a long
 * thread: they were 98.4% of that 4.1 billion.
 */
max_traffic_tokens: number,
/**
 * Observed active time, in hours. Long gaps between this session's turns
 * are treated as inactivity rather than work.
 */
max_active_hours: number,
/**
 * Maximum gap counted as continuous work between two turns. The default
 * is 30 minutes: enough to cover a normal edit/test cycle, while a longer
 * gap is more plausibly a pause than active context accumulation.
 */
max_inactive_gap_minutes: number,
/**
 * Messages this session posted to rooms.
 */
max_turns: number,
/**
 * Fraction of each ceiling at which a WARNING fires, leaving room to
 * prepare a handover instead of being cut off mid-task.
 */
soft_ratio: number, };

export type SessionContinuity = { status: SessionContinuityStatus, reason?: SessionContinuityReason | null, };

/**
 * Why a turn did not resume.
 */
export type SessionContinuityReason = "no_stored_id" | "scope_changed" | "previous_turn_unfinished" | "session_expired" | "history_changed" | "nothing_new" | "delta_not_smaller" | "resume_unsupported" | "store_unavailable";

/**
 * How an agent turn related to the CLI/ACP conversation of the previous one.
 */
export type SessionContinuityStatus = "resumed" | "new" | "fallback_full_history";

/**
 * A bridge-held secret, carried without ever being printed.
 *
 * KT-619 — `DiscAppendRequest` derives `Debug`, and a tracing line or a test
 * failure that dumps the request would put the credential in a log. The
 * redacting `Debug` makes that impossible rather than unlikely; there is no
 * `Serialize`, so it cannot travel back out either.
 */
export type SessionCredential = string;

export type SetAgentAccessRequest = { agent: AgentType, full_access: boolean,
/**
 * The human confirmed turning it on (KT-2103, decision 7): required to turn
 * it on, whether or not an authenticator is enrolled.
 */
acknowledged_risks?: boolean, };

export type SetAgentConcurrencyRequest = { agent: AgentType,
/**
 * `None` restores the family default: unlimited for a remote provider,
 * 1 for Ollama, 5 for a CLI.
 */
concurrency?: number | null, };

export type SetAgentFallbackRequest = { agent: AgentType, mode: FallbackMode,
/**
 * The fallback of this mode row; `None` removes it.
 */
fallback?: AgentFallback | null, };

export type SetAgentMentionColorRequest = { agent: AgentType,
/**
 * `None` or an empty string restores the built-in color.
 */
color?: string | null, };

export type SetAgentToolsRequest = { agent: AgentType,
/**
 * `None` clears the operator switch (tools on); see `AgentConfig::tools_enabled`.
 */
enabled?: boolean | null, };

export type SetAllowedMediaModels = { connection_id: string, modality: MediaModality,
/**
 * The whole list, the slot's model left out.
 */
models: Array<string>, };

/**
 * `PUT /api/mcps/servers/{id}/access-policy`; `policy: null` removes it.
 */
export type SetApiAccessPolicyRequest = { policy?: ApiAccessPolicy | null, };

/**
 * A set-aside `config.toml.corrupt.<ts>` and what deleting it would lose.
 */
export type SetAsideFileView = { name: string, credentials: Array<ClearCredentialView>,
/**
 * The file carries an encryption key.
 */
holds_key: boolean,
/**
 * Every credential is verified and no key or row depends on the file.
 */
deletable: boolean,
/**
 * Why it is not deletable: `unreadable`, `sealed`, `key_locked`,
 * `unparsed`, `unknown_value`, `unverified`, `key_needed`, `key_bound_files`,
 * `key_check_unavailable` or `only_key_copy`.
 */
blocker: string | null, };

export type SetBriefingRequest = { notes?: string | null, };

/**
 * PUT /api/comfyui/model-family — run a model Kronn cannot recognise with
 * one of its workflows; `family: null` forgets the choice.
 */
export type SetComfyUiModelFamilyRequest = { folder: string, file: string, family?: ComfyFamily | null, };

/**
 * PUT /api/comfyui/settings — the machine-dependent part of the card.
 */
export type SetComfyUiSettingsRequest = {
/**
 * Empty = the default local address.
 */
endpoint?: string | null,
/**
 * Empty = `~/ComfyUI-Installs`.
 */
install_dir?: string | null, image_settings?: ComfyGenSettings, video_settings?: ComfyGenSettings, };

export type SetComfyUiSlotsRequest = { image_model?: string | null, video_model?: string | null, };

export type SetConnectionFallbackRequest = { owner: string, mode: FallbackMode,
/**
 * The fallback of this row; `None` removes it.
 */
fallback?: ConnectionFallbackTarget | null, };

export type SetDiscussionFallbackRequest = {
/**
 * The mode whose override is set.
 */
mode: FallbackMode,
/**
 * `None` removes the override (back to the default); `Some([])` cuts it.
 */
chain_override?: Array<AgentFallback> | null, };

export type SetMediaReferenceLimitRequest = { connection_id: string, model: string, modality: MediaModality, max_input_references?: number | null, };

export type SetOllamaContextOverrideRequest = { model: string,
/**
 * `None` clears the override, back to the auto-derived cap.
 */
num_ctx?: number | null, };

export type SetOllamaContextOverrideResponse = { model: string,
/**
 * The override actually stored, echoed back so the caller does not have
 * to re-fetch `/api/ollama/models` to know what stuck.
 */
num_ctx: number | null,
/**
 * Every independent reason the value is worth a second look — e.g. BOTH
 * above the model's advertised window AND above this machine's RAM
 * ceiling, which are two distinct facts, not one. Never blocks the
 * write: the operator asked for a specific number, and a machine can
 * genuinely have more RAM free than Kronn's coarse tiers assume.
 */
warnings: Array<string>, };

export type SetProjectAgentFiles = { policy: AgentFilesPolicy, };

export type SetProjectDocsLocation = {
/**
 * `None` or blank clears the override.
 */
dir?: string | null, };

/**
 * `PUT /api/projects/{id}/github`. `token` is read only for `stored_token`.
 */
export type SetProjectGithubConnectionRequest = { mode: GithubConnectionMode, token?: string, };

export type SetProjectLaneSeeds = { seeds: Array<string>,
/**
 * Newly declared seeds holding secret-looking files that the human confirmed.
 */
confirm_secret_paths?: Array<string>, };

export type SetProjectValidationsAccess = {
/**
 * Left as it is when absent.
 */
access?: ValidationsAccess,
/**
 * Left as it is when absent.
 */
trust_docker?: boolean, };

export type SetRecoveryResponse = {
/**
 * The off-machine copy the user must save. With it + the passphrase, the
 * encryption key survives total loss of the machine / keychain / data dir.
 */
recovery_code: string, };

export type SetScanPathsRequest = { paths: Array<string>, };

/**
 * PUT /api/trust/...
 */
export type SetTrustRequest = { level: TrustLevel,
/**
 * The human read the risk panel and confirmed. Required above Standard.
 */
acknowledged_risks?: boolean,
/**
 * The human read that the Kronn vault is not protected on this machine (no
 * sandbox, or the protection turned off in the config) and still chose the
 * level. Required to raise a level while the vault is unprotected.
 */
acknowledged_vault_unprotected?: boolean,
/**
 * The strong confirmation (authenticator code or recovery code). Required
 * above Standard; lowering never needs it. The `X-Kronn-Confirm` header
 * carries it as well, on any channel.
 */
proof?: string | null, };

/**
 * Validate a workflow's scope as it is now; an empty list clears it.
 */
export type SetWorkflowScopeRequest = { entries: Array<WorkflowScopeItem>,
/**
 * Every project (KT-1336), read or write.
 */
all?: ScopeAccess | null,
/**
 * Required for every project in write: [`ALL_PROJECTS_WRITE_CONFIRMATION`].
 */
confirm?: string | null,
/**
 * The scope fingerprint the human's screen showed.
 */
expected_fingerprint?: string | null, };

export type SetupStatus = { is_first_run: boolean, current_step: SetupStep, agents_detected: Array<AgentDetection>, scan_paths_set: boolean, repos_detected: Array<DetectedRepo>, default_scan_path: string | null,
/**
 * Paths actually scanned, exposed to diagnose empty results and missing mounts.
 */
scan_paths_explored: Array<string>,
/**
 * config.toml could not be read at this start and was kept aside: the
 * notice the wizard shows (where it is, key and data intact).
 */
config_set_aside: string | null, };

export type SetupStep = "Agents" | "ScanPaths" | "Detection" | "Complete";

/**
 * The agent a shadow runs its step on instead of the step's own.
 */
export type ShadowAgent = { agent: AgentType, model?: string,
/**
 * The named HTTP connection (local Ollama, LiteLLM, OpenRouter…) the
 * agent talks to, when the agent type alone does not say which.
 */
connection_id?: string, reasoning_effort?: string, };

/**
 * What a shadow may spend before it is stopped. A stopped shadow never fails
 * or delays its step.
 */
export type ShadowBudget = {
/**
 * Also the generation cap handed to an agent that takes one; checked on
 * the tokens the shadow spent when it ends.
 */
max_tokens?: number,
/**
 * Wall-clock limit of the shadow, enforced: it replaces the workflow's
 * timeout for the shadow, so a slow local model may run longer than the
 * main step, which never waits for it.
 */
max_duration_secs?: number, max_cost_usd?: number, };

/**
 * One execution of a step, as the comparison shows it.
 */
export type ShadowExecution = {
/**
 * `None` for the main execution.
 */
shadow_id?: string, label: string, status: ShadowStatus, identity: ExecutionIdentity, output: string, tokens_used?: number, duration_ms?: number, cost_usd?: number,
/**
 * Why the total is absent or only a lower bound (KT-1937).
 */
cost_unknown_reason?: string,
/**
 * The model the execution resolved, when it ran.
 */
model?: string,
/**
 * Why a budget, the time limit or a skip ended the shadow, when one did.
 */
stopped?: string,
/**
 * Whether the output holds an HTML document an Artifact can be made from
 * (KT-1990).
 */
html: ExecutionHtml,
/**
 * The Artifact a person made from this execution, when there is one.
 */
artifact_id?: string,
/**
 * KT-2124 — the hops that moved this execution off its configured agent.
 */
fallbacks?: Array<WorkflowAgentFallback>, };

/**
 * The optional merge of a step (KT-1544): the main execution and the shadows
 * it selects are condensed into one result, which becomes the step's output.
 * Without it a step with shadows only compares them (KT-1459).
 *
 * The merge waits for the selected shadows up to `timeout_secs`, goes on with
 * those that finished and says which are missing. A condense pass (an Agent)
 * then dedups the points, verifies each against the code and records which
 * executions found it: a point it cannot verify is never published.
 */
export type ShadowMerge = {
/**
 * Off keeps the setting saved without merging.
 */
enabled: boolean,
/**
 * The shadows that merge with the main execution, by id; empty means every
 * shadow of the step.
 */
shadows?: Array<string>,
/**
 * How long to wait for the selected shadows; unset is
 * `DEFAULT_SHADOW_MERGE_TIMEOUT_SECS`.
 */
timeout_secs?: number,
/**
 * The agent of the condense pass, usually the strongest model; unset runs
 * it on the step's own agent.
 */
agent?: ShadowAgent, };

/**
 * The merge of one step, as the run view shows it.
 */
export type ShadowMergeReport = { status: MergeStatus,
/**
 * The shadows the merge selected, by id.
 */
selected: Array<string>,
/**
 * The shadows whose output went into the condense pass.
 */
contributors: Array<string>,
/**
 * The selected shadows that did not make it, with the reason.
 */
missing: Array<MissingShadow>, timeout_secs: number, points: Array<MergePoint>, contributions: Array<ExecutionContribution>,
/**
 * Why the main output stayed, or anything the reader should know, in
 * English.
 */
note?: string,
/**
 * The same note as a code; absent from the reports stored before it.
 */
note_code?: MergeNote | null,
/**
 * The condense pass's own spend: hosted tokens the merge cost.
 */
tokens_used?: number, cost_usd?: number, model?: string, duration_ms?: number,
/**
 * The merged result: the step's output when `status` is `merged`.
 */
merged_output: string, };

/**
 * The prompt a shadow loads instead of its step's own.
 */
export type ShadowPrompt = { "type": "quick_prompt", id: string, version?: number, } | { "type": "inline", template: string, };

/**
 * How a stored execution stands.
 */
export type ShadowStatus = "running" | "success" | "failed" | "skipped" | "over_budget" | "timed_out" | "interrupted";

/**
 * A copy of an agent CLI that PATH order hides behind the one Kronn runs.
 */
export type ShadowedInstall = { path: string, version: string, };

export type ShareDiscussionRequest = { contact_ids: Array<string>, };

export type SharedRun = { id: string, kind: SharedRunKind, source_id: string, project_id: string | null, discussion_id: string | null, status: SharedRunStatus, started_at: string | null, finished_at: string | null, duration_ms: number | null, result: unknown, diagnostic: string | null, exec_details?: QuickExecDiagnostics, created_at: string, updated_at: string, };

export type SharedRunKind = "quick_prompt" | "quick_api" | "quick_exec" | "workflow" | "media";

export type SharedRunStatus = "preflight_failed" | "queued" | "running" | "success" | "failed" | "cancelled" | "timeout" | "stopped_by_guard";

/**
 * A pending line as the review showed it, named by its `approval_hash`.
 */
export type ShownApprovalLine = { workflow_id: string, step: string, on_failure: boolean, approval_hash: string, };

/**
 * One gone path the stale block listed, in its doc's section.
 */
export type ShownPath = { doc: string, section: string, path: string, };

/**
 * Whether the commits Kronn makes for a project carry a `Signed-off-by`.
 */
export type SignoffSetting = "auto" | "always" | "never";

export type Skill = { id: string, name: string, description: string, icon: string, category: SkillCategory, content: string, is_builtin: boolean,
/**
 * Estimated token cost when injected into an agent prompt (~4 chars = 1 token).
 */
token_estimate: number,
/**
 * agentskills.io: SPDX license identifier or reference to bundled LICENSE file.
 */
license?: string | null,
/**
 * agentskills.io: space-delimited list of pre-approved tools (e.g. "Bash Read Grep").
 */
allowed_tools?: string | null,
/**
 * Optional auto-activation trigger regexes keyed by locale. When
 * the user types a message matching one of these patterns, the
 * frontend auto-adds this skill to the current discussion. The
 * `common` entry always applies; the locale-specific entries
 * apply when the discussion's language matches. See the YAML
 * frontmatter convention in `backend/src/skills/kronn-docs.md`.
 */
auto_triggers?: AutoTriggers | null,
/**
 * 0.7+ — true when the skill content was vendored from a third-party
 * open-source project (see `THIRD_PARTY_SKILLS.md` at repo root).
 * The frontend renders a "🔗 External" badge to make attribution
 * visible in-app. Set via the `external: true` frontmatter field on
 * builtin skills under `backend/src/skills/external/`.
 */
external?: boolean,
/**
 * 0.7+ — when `external` is true, points to the upstream project
 * (clickable in the UI for attribution). Set via the `source_url`
 * frontmatter field.
 */
source_url?: string | null,
/**
 * Named positional arguments in the Claude Code skills format
 * (`arguments:` header, `$name` in the body). Non-empty = "Variabilisé".
 */
arguments?: Array<string>,
/**
 * Claude Code `argument-hint`: what autocomplete shows after the name.
 */
argument_hint?: string | null,
/**
 * Kronn's own description of the arguments (label, default, control),
 * read from the `metadata.kronn-variables` JSON string.
 */
variables?: Array<SkillVariable>,
/**
 * The one project a custom skill belongs to (`metadata.kronn-project`):
 * offered and loaded only there. `None` = global.
 */
project_id?: string, };

export type SkillCategory = "Language" | "Domain" | "Business";

/**
 * The importer's answer to a conflict (KT-1446).
 */
export type SkillConflictResolution = "use_existing" | "create_copy";

/**
 * What an import does with one bundled skill (KT-1446).
 */
export type SkillImportAction = "reuse" | "create" | "conflict";

export type SkillImportChoice = {
/**
 * The bundled skill's id on the exporting Kronn.
 */
source_id: string, resolution: SkillConflictResolution, };

/**
 * One bundled skill as an import preview shows it (KT-1446).
 */
export type SkillImportDecision = { source_id: string, name: string, action: SkillImportAction,
/**
 * The local skill reused, or in conflict.
 */
existing_id: string | null,
/**
 * How a conflict is settled: the request's choice, else `create_copy`.
 */
resolution?: SkillConflictResolution, };

export type SkillMigrationAction = "move" | "duplicate";

export type SkillMigrationBlockReason = "symlink" | "unreadable" | "reserved_slug" | "target_occupied" | "too_large";

export type SkillMigrationBlocked = { path: string, reason: SkillMigrationBlockReason, };

export type SkillMigrationConflict = { slug: string, target: string,
/**
 * The distinct contents found for this slug, each with the folders that
 * hold it.
 */
versions: Array<SkillMigrationVersion>, };

export type SkillMigrationMove = { slug: string,
/**
 * The skill folder as it is now, e.g. `.claude/skills/review`.
 */
source: string,
/**
 * Where it goes, e.g. `.agents/skills/review`.
 */
target: string, action: SkillMigrationAction,
/**
 * The skill was written by Kronn in its former format and is rewritten
 * as a standard Agent Skill on the way.
 */
converted: boolean,
/**
 * Kronn tracks this skill in `kronn.lock`: the lock and the alignment
 * follow it to the new location.
 */
kronn_managed: boolean, };

/**
 * What "Migrate everything to `.agents/skills`" would do, computed without
 * touching the repository: one line per skill folder that moves (source →
 * target) and one per slug whose copies differ and need the user's choice.
 */
export type SkillMigrationPlan = {
/**
 * Always `.agents/skills`.
 */
target_root: string, moves: Array<SkillMigrationMove>,
/**
 * Same slug, different contents: nothing is written for these until a
 * version is chosen, and nothing is overwritten unless it is chosen.
 */
conflicts: Array<SkillMigrationConflict>,
/**
 * Skill folders that cannot be moved safely (a symbolic link, an
 * unreadable file…), left exactly where they are.
 */
blocked: Array<SkillMigrationBlocked>, };

/**
 * The choices the user made in the recap.
 */
export type SkillMigrationRequest = {
/**
 * One per conflict the user resolved. A conflict without one is skipped:
 * Kronn never picks a version.
 */
resolutions?: Array<SkillMigrationResolution>, };

export type SkillMigrationResolution = { slug: string,
/**
 * One of the folders listed in the conflict's versions: its content is
 * the one written to the target.
 */
keep: string, };

/**
 * What a migration did. Nothing is committed: the files sit in the working
 * tree, and the uncommitted-changes banner counts them.
 */
export type SkillMigrationResult = { moved: Array<SkillMigrationMove>,
/**
 * Slugs whose conflict had no choice: untouched.
 */
unresolved: Array<string>,
/**
 * Folders left where they were because their content is not what the
 * target now holds.
 */
kept: Array<string>, blocked: Array<SkillMigrationBlocked>, };

export type SkillMigrationVersion = {
/**
 * First 8 characters of the content hash.
 */
fingerprint: string,
/**
 * The skill folders holding this content, the target included.
 */
paths: Array<string>,
/**
 * The target already holds this version: choosing it changes nothing
 * there.
 */
at_target: boolean, };

/**
 * The security status of one skill version.
 */
export type SkillSecurityStatus = { skill_id: string,
/**
 * What was hashed: `custom-x@N` for a versioned custom skill, else the id.
 */
subject: string,
/**
 * Hex sha256 of what was scanned: the skill file, and for a repository
 * skill every file of its folder.
 */
hash: string, report: ScanReport,
/**
 * Set for a skill a repository holds: the project and its `SKILL.md`.
 */
project_id?: string, relative_path?: string, };

/**
 * Kronn's description of one skill argument. Stored as JSON under the flat
 * `kronn-variables` metadata key: the Agent Skills `metadata` is a string map.
 */
export type SkillVariable = {
/**
 * One of the names declared in `arguments`.
 */
name: string, label?: string, description?: string | null, required: boolean, default_value?: string | null,
/**
 * How Kronn asks for the value; a plain text field when absent.
 */
control?: PromptVariableControl | null, };

/**
 * One saved state of a custom skill (KT-1434): every save that changes the
 * file adds the next version; the newest one is what agents load.
 */
export type SkillVersion = { skill_id: string, version_index: number, name: string, description: string, icon: string, category: SkillCategory, content: string, created_at: string, current: boolean, };

/**
 * One extracted `[src: …]` marker plus its mechanical verdict.
 */
export type SourceCheck = {
/**
 * Inner content of the marker (after `src:`), trimmed.
 */
raw: string, kind: SourceKind, status: SourceStatus,
/**
 * Human-readable reason (shown in the pill drawer).
 */
detail: string,
/**
 * Tree the cited file was found in. Absent on non-file sources, on
 * unresolved files and on rows stored before it existed: read as checkout.
 */
origin?: SourceOrigin, };

/**
 * One directory of the project source browser, and whether it is all of it.
 *
 * KT-605 — the listing keeps a safety bound on how many entries one answer
 * carries, and until now that bound was silent: past it the walk simply
 * stopped and the missing files were indistinguishable from files that did
 * not exist. That is the failure Romuald spent a morning on. A bound is
 * defensible; hiding that it was reached is not.
 */
export type SourceDirectoryListing = { entries: Array<SourceFileNode>,
/**
 * Some entries were left out. Reported when the walk reached its bound,
 * which it may do on a directory holding exactly the limit — erring
 * towards "there may be more" rather than towards silence.
 */
truncated: boolean, };

/**
 * A file-system node exposed by the project source browser.
 *
 * Kept separate from `AiFileNode` because source entries also carry Git
 * metadata while documentation nodes intentionally remain repository-agnostic.
 */
export type SourceFileNode = { path: string, name: string, is_dir: boolean, children?: Array<SourceFileNode>, git_ignored?: boolean, };

/**
 * What kind of source a `[src: …]` marker points at.
 */
export type SourceKind = "file" | "url" | "user" | "commit" | "api" | "deps" | "code_comment" | "inferred" | "hypothesis" | "training_data" | "other";

export type SourceOrigin = { kind: SourceOriginKind,
/**
 * Worktree directory name; absent for the checkout.
 */
name?: string, };

/**
 * Which tree held a cited file.
 */
export type SourceOriginKind = "checkout" | "worktree";

/**
 * How a learning source counts (KT-1079 §4).
 */
export type SourceProvenance = "human_validated" | "ai_generated";

/**
 * One source's contribution, or a stated reason it has none.
 */
export type SourceState = { "state": "ready",
/**
 * One line, already compact.
 */
summary: string,
/**
 * The figures worth charting, when the source gives numbers.
 */
metrics: Array<Metric>, } | { "state": "unavailable", diagnosis: string, remedy: string, };

/**
 * Result of mechanically verifying one `[src: …]` marker.
 */
export type SourceStatus = "verified" | "not_found" | "out_of_bounds" | "empty_ref" | "outside_project" | "unchecked" | "rejected";

/**
 * "Sources clean" badge, recomputed on every read. Distinct from the dated
 * "audit complete" milestone (`validated_at` in `.kronn.json`).
 */
export type SourcesState = "unknown" | "clean" | "needs_reverification";

export type SplitLivePageRequest = {
/**
 * Without it, only what would move is said.
 */
apply?: boolean,
/**
 * The files its data holds move too. Data has no revision: the earlier one is not kept.
 */
data?: boolean,
/**
 * The `seen` of the preview, needed to apply: refused when the page changed since, or
 * its data when they move.
 */
seen?: string, created_by_agent?: string, };

export type StartAgentBackgroundJobRequest = {
/**
 * A user-saved, shell-free Quick Exec. Its definition is snapshotted when
 * the job is created so a later edit cannot mutate queued work.
 */
quick_exec_id: string, variables?: Record<string, string>, reason: string, dedupe_key: string, task_execution_id?: string | null, };

export type StartBatchCompareImprovementRequest = { agent: AgentType, tier?: ModelTier,
/**
 * See `StartBatchCompareJudgeRequest::connection_id` (KT-545 DoD #4).
 */
connection_id?: string | null, };

export type StartBatchCompareImprovementResponse = { discussion_id: string, };

export type StartBatchCompareJudgeRequest = { agent: AgentType, tier?: ModelTier,
/**
 * Named external API connection to dispatch through, when `agent` is
 * `Custom` or the operator wants a specific LiteLLM/NVIDIA connection
 * rather than the legacy single-slot config (KT-545 DoD #4).
 */
connection_id?: string | null, };

export type StartBatchCompareJudgeResponse = { judge_run_id: string, judge_discussion_id: string, status: string, };

export type StartBriefingResponse = { discussion_id: string, };

export type StartNewKeyResponse = {
/**
 * Owner-only file in the data directory holding the rows set aside.
 */
kept_file: string, rows: number,
/**
 * The new API token when auth is on (shown once, to a local caller).
 */
auth_token: string | null, };

export type StartedNobody = { hint: string,
/**
 * The `targets` to send for the one agent that could answer.
 */
targets?: Array<MessageTarget>, };

/**
 * A state file absent from the checked-out branch but present in git history,
 * e.g. committed on a feature branch only.
 */
export type StateInHistory = {
/**
 * Full sha of the newest commit that added or changed the file.
 */
commit: string,
/**
 * Committer date of that commit, ISO 8601.
 */
committed_at: string,
/**
 * Up to five branches that contain the commit (empty if none does).
 */
branches: Array<string>,
/**
 * Path relative to the project root.
 */
path: string, };

export type StaticContextInventory = { blocks: Array<ContextBlock>,
/**
 * Sum of the `always` blocks that come from CODE — identical on every
 * machine, and the only figure the ceiling gates on.
 */
floor_bytes: number,
/**
 * The user's own context, read from disk. Always injected, but its size is
 * the user's to choose, so it is reported beside the floor rather than folded
 * into it.
 */
user_bytes: number,
/**
 * Sum of everything measured, selection and user context included.
 */
total_bytes: number, };

/**
 * The agent one Agent step runs on for a single run (KT-1025). It replaces
 * the step's agent, model and effort; every other step setting is kept.
 * `None` for model or effort means the agent's default.
 */
export type StepAgentOverride = { agent: AgentType, model?: string, reasoning_effort?: string, };

/**
 * How many Artifacts a delete would take with the runs.
 */
export type StepArtifactCount = { count: number, };

/**
 * The Artifacts of one run, as the library folder shows them.
 */
export type StepArtifactFolder = { run_id: string, workflow_id: string, workflow_name: string,
/**
 * The run's place among its workflow's runs, the oldest being #1, as the
 * batch folders of the Discussions sidebar count them.
 */
run_number: number, run_started_at: string,
/**
 * Step by step in run order; per step the main execution first, then the
 * shadows in the order they started.
 */
artifacts: Array<StepArtifactLink>, };

/**
 * One execution's Artifact.
 */
export type StepArtifactLink = { page_id: string, run_id: string, result_index: number, step_name: string,
/**
 * `""` for the main execution.
 */
shadow_id: string, label: string, model?: string, created_at: string, };

/**
 * The Artifact of one execution.
 */
export type StepArtifactMade = { page_id: string,
/**
 * `false` when the execution already had its Artifact: it was opened, not
 * made again.
 */
created: boolean, };

/**
 * The Artifacts of a step's executions, in mosaic order: the main execution
 * first, then the shadows in start order.
 */
export type StepArtifactMosaic = { page_ids: Array<string>,
/**
 * How many of them this request made.
 */
created: number, };

export type StepConditionRule = { contains: string, action: ConditionAction, };

export type StepMode = { "type": "Normal" };

/**
 * How a step's output is formatted and extracted.
 * `FreeText` (default): raw text, passed as-is via `{{previous_step.output}}`.
 * `Structured`: engine injects format instructions and extracts a JSON envelope
 *   (`{"data": ..., "status": "OK|NO_RESULTS|ERROR", "summary": "..."}`).
 *   Downstream steps can use `{{previous_step.data}}` and `{{previous_step.summary}}`.
 * `TypedSchema { schema }` (0.7.0 Phase 2): like Structured, but the
 *   `data` field is validated against a JSON-Schema subset provided
 *   by the workflow author. The schema is serialised into the prompt
 *   so the LLM produces conforming output, and the engine rejects
 *   non-conforming responses with a repair prompt. Used by Auto-Dev's
 *   `validate_ticket` step (output_schema with status enum + score range).
 */
export type StepOutputFormat = { "type": "FreeText" } | { "type": "Structured" } | { "type": "TypedSchema",
/**
 * JSON Schema (subset). Stored verbatim; the runner serialises
 * it into the prompt as-is so the LLM sees the exact shape it
 * must produce.
 */
schema: any, on_invalid: OnInvalid, };

export type StepResult = { step_name: string, status: RunStatus, output: string,
/**
 * `None` when an agent ran but its runtime reported no usage: a step
 * that called a model was not free, so unknown must not read as zero.
 */
tokens_used: number | null, duration_ms: number,
/**
 * 0.8.2 — Wall-clock timestamp at which the step started executing.
 * Optional for backward compatibility with runs written before this
 * field existed (front-end falls back to the legacy `runStart + sum
 * of prior durations` estimate when missing). The primary driver for
 * adding this was the Gate step's `duration_ms`: it used to record
 * only the executor render time (~0ms), so the time spent paused on
 * WaitingApproval was invisible to the live-elapsed counter for the
 * NEXT step (which then showed `now - runStart - 0ms` ≈ the full
 * pause duration). With `started_at`, the resume handler can compute
 * `duration_ms = now - started_at` on approval and surface the real
 * pause.
 */
started_at?: string | null,
/**
 * What happened after this step: null = continued normally, or the condition action triggered.
 */
condition_result?: string | null,
/**
 * For `output_format: Structured` steps only — did the agent actually
 * produce the `---STEP_OUTPUT---` envelope (possibly after repair)?
 * `Some(true)`  = envelope found, `.data/.summary/.status` populated.
 * `Some(false)` = Structured requested but extraction failed even after
 *                 repair, downstream `{{steps.X.data}}` won't resolve.
 * `None`        = FreeText step, the concept does not apply.
 */
envelope_detected?: boolean | null,
/**
 * Snapshot of the step's `step_type.type` at execution time
 * (`"Agent" | "ApiCall" | "Notify" | "BatchQuickPrompt" | "Custom"`).
 * Frozen on the run row so editing the workflow afterwards (changing
 * the step type, swapping the agent, retargeting the API plugin)
 * doesn't corrupt the historical record. `None` is tolerated for
 * rows written before this field existed — the frontend falls back
 * to "(legacy)" rather than crashing.
 */
step_kind?: string | null,
/**
 * Snapshot of `step.agent` for Agent / Custom steps. `None` for
 * non-agent steps (ApiCall, Notify, Batch). Lets the run-detail UI
 * say "Codex was used here" even after the workflow was edited to
 * run with a different agent.
 */
step_agent?: AgentType | null,
/**
 * 2026-06-13 — the model/tier actually RESOLVED for this Agent step at
 * run time (e.g. "opus", "sonnet · reasoning", "haiku · economy"). Stamped
 * from the step's tier + the user's model_tiers config, so the run-detail
 * UI shows the real model on EVERY agent step — including the per-item
 * fan-out routing (low→economy/high→reasoning), not just steps with an
 * explicit tier in their definition. `None` for non-agent steps.
 */
step_model?: string | null,
/**
 * Snapshot of the API plugin slug for ApiCall steps (`mcp-github`,
 * `api-chartbeat`, …). `None` otherwise.
 */
step_api_plugin_slug?: string | null,
/**
 * Snapshot of the resolved endpoint path for ApiCall steps. Stored
 * AFTER path-param substitution so reviewers see the actual URL
 * path that was hit (`/repos/anthropics/anthropic-cookbook/issues`
 * rather than the template `/repos/{owner}/{repo}/issues`). `None`
 * for non-API steps.
 */
step_api_endpoint_path?: string | null,
/**
 * 2026-06-10 (audit P1) — true when this result was produced by the
 * `on_failure` compensation chain, NOT the nominal step sequence.
 * Pre-fix, rollback results were appended to `step_results` with no
 * marker: a green `alert-ops` right after a red `fetch-ticket` read
 * as "the run continued past the failure". The UI renders these
 * under a dedicated ROLLBACK section. `default` keeps legacy rows
 * (and every nominal constructor) at `false`.
 */
is_rollback: boolean,
/**
 * 2026-06-11 (Phase 1) — for a `SubWorkflow` step: the id of the child
 * run it spawned, so the UI can drill from this step into the nested
 * run tree (`GET /runs/:id/tree`). `None` for every other step type and
 * for legacy rows. The inverse of `WorkflowRun.parent_run_id`.
 */
child_run_id?: string | null,
/**
 * Captured execution provenance. Older rows have no such information;
 * reading them must never manufacture attempts from today's config.
 */
agent_provenance?: WorkflowAgentProvenance | null,
/**
 * Bounded Kronn-native calls made by an HTTP Agent step (Ollama or
 * LiteLLM). Only tool name + outcome are persisted; arguments/results
 * stay in the provider round-trip and can never leak into run history.
 */
native_tool_calls?: Array<NativeToolCallLog>,
/**
 * Prompt-cache reads of this step's agent attempts. `tokens_used` counts
 * only uncached input and output, so this is additional. `None` when not reported.
 */
cached_prompt_tokens?: number | null,
/**
 * Prompt-cache writes of this step's agent attempts. `None` when not reported.
 */
cache_write_prompt_tokens?: number | null,
/**
 * Latest tool call of an Agent step while it runs. The terminal result
 * replaces the in-flight row, so it survives only an interrupted step.
 */
last_activity?: AgentActivity | null,
/**
 * KT-811 — set when the provider refused the step for a quota or session
 * limit, so the run reads "quota" rather than "failed".
 */
quota_wait?: QuotaWait | null,
/**
 * Why the run ends at this step for good: no `on_failure`, no quota wait,
 * no recovery rule (a Security limit, a counter failure).
 */
terminal_stop?: string | null,
/**
 * KT-1525 — UTF-8 bytes of `output`, stamped when the step completes. A
 * heavy output slows every run, the run storage and the page it feeds;
 * the run view grades it against the configured threshold. `None` on a
 * run recorded before this field existed.
 */
output_bytes?: number,
/**
 * True when retention or a storage limit removed part of this output.
 * On the run-detail API, output is then empty. Do not parse the preview.
 */
output_truncated?: boolean,
/**
 * Masked, display-only text in place of a missing result in run detail.
 */
output_preview?: string, };

/**
 * A shadow of a step (KT-1449, KT-1459): the step runs once more beside the
 * main execution, on exactly the same input, with what the shadow changes. A
 * shadow that changes nothing measures the determinism of the step's agent.
 * Only the main output continues the workflow; a shadow never runs a step that
 * acts outside Kronn and never fails or delays the main step.
 */
export type StepShadow = {
/**
 * Short slug, unique in the step: the key of the shadow's column in the
 * comparison.
 */
id: string,
/**
 * Shown in the comparison; the id when empty.
 */
label: string,
/**
 * Off keeps the shadow saved without running it.
 */
enabled: boolean,
/**
 * Only runs of these projects get this shadow; empty means every run.
 */
project_ids?: Array<string>,
/**
 * One run in N gets this shadow. Unset or 1 is every run.
 */
sample_every?: number,
/**
 * The agent, model and connection the shadow runs on.
 */
agent?: ShadowAgent,
/**
 * The prompt the shadow loads.
 */
prompt?: ShadowPrompt,
/**
 * Skill replaced in the shadow: `custom-x` → `custom-x@3`, or any other
 * skill id; an empty replacement drops the skill. Matched on the base id
 * of what the step loads.
 */
skills?: Record<string, string>,
/**
 * Quick Prompt version the shadow loads instead of the current one.
 */
quick_prompt_versions?: Record<string, number>, budget?: ShadowBudget, };

/**
 * The main execution of a step and its shadows.
 */
export type StepShadowComparison = { step_name: string, result_index: number, main: ShadowExecution, shadows: Array<ShadowExecution>,
/**
 * The merge of the step's executions, when the step carries one (KT-1544).
 */
merge?: ShadowMergeReport, };

/**
 * What a workflow Agent step may call (KT-908). Both lists empty = no tool.
 */
export type StepTools = {
/**
 * Built-in Claude Code tools (`Read`, `Bash`, `Edit`…). Claude Code only.
 */
cli: Array<string>,
/**
 * `kronn-internal` tools, loaded with their schemas at start; no other
 * MCP server is mounted.
 */
kronn_internal: Array<string>, };

export type StepType = { "type": "Agent" } | { "type": "ApiCall" } | { "type": "BatchQuickPrompt" } | { "type": "Notify" } | { "type": "Gate" } | { "type": "Exec" } | { "type": "BatchApiCall" } | { "type": "JsonData" } | { "type": "CollectApiData" } | { "type": "TransformData" } | { "type": "PublishPageData" } | { "type": "SubWorkflow" } | { "type": "TriggerWorkflow" } | { "type": "DelegateSubtasks" } | { "type": "TaskBoard" } | { "type": "Decide" };

/**
 * A stored run, as a later reader gets it back.
 */
export type StoredRun = { id: string, template_id: string | null, spec_fingerprint: string, head_sha: string | null, status: QuickExecStatus, exit_code: number | null, summary: string, failed_tests: Array<string>, artifact_path: string | null, findings_complete: boolean, duration_ms: number, created_at: string, };

export type StrongCodeCovered = "show" | "confirm" | "approve";

/**
 * KT-2152 — a code that stays valid for the tab that typed it.
 */
export type StrongCodeWindow = {
/**
 * Sent as `X-Kronn-Code-Window` on a covered call. Kept in memory only.
 */
token: string, valid_for_secs: number,
/**
 * Its code was typed to approve a command, so it confirms the next ones.
 */
approves: boolean, };

/**
 * KT-2152 — what a code is worth on one call, for the dialog that asks for it.
 */
export type StrongCodeWorth = {
/**
 * Seconds a code stays valid; 0 when it is single use, by the setting.
 */
valid_for_secs: number,
/**
 * `None`: this call takes a new code each time.
 */
covered: StrongCodeCovered | null, };

/**
 * A single-use grant for the one call it names.
 */
export type StrongGrant = {
/**
 * Sent as `X-Kronn-Grant` on the protected call.
 */
grant: string, expires_in_secs: number,
/**
 * KT-2152 — the code stays valid for this tab, when the setting says so and
 * the call is one it covers.
 */
code_window?: StrongCodeWindow, };

/**
 * A code, to exchange for a grant on one route and one object.
 */
export type StrongGrantRequest = {
/**
 * The HTTP method of the protected call, e.g. `DELETE`.
 */
method: string,
/**
 * The path of the protected call, e.g. `/api/mcps/configs/abc/reveal`.
 */
path: string,
/**
 * The current code of the authenticator, or a recovery code. The
 * `X-Kronn-Confirm` header works as well.
 */
code?: string | null, };

export type Summariser = "cargo_test" | "cargo_nextest" | "clippy" | "tsc" | "vitest" | "generic" | "collected";

export type SummarizeRequest = {
/**
 * 0-based start index (inclusive). `None` = start of transcript.
 */
from?: number | null,
/**
 * 0-based end index (exclusive). `None` = up to the latest message.
 */
to?: number | null,
/**
 * Force regeneration even if the cached summary covers the same
 * range. Useful when the agent thinks the cached summary is stale.
 */
force_refresh?: boolean,
/**
 * Include out-of-context notes in this explicit audit-style read.
 */
include_notes?: boolean, };

export type SummarizeResponse = { summary: string, from_idx: number, to_idx: number, generated: boolean,
/**
 * Tokens spent generating the summary. `0` when served from cache.
 */
tokens_used: number, };

/**
 * Per-discussion summary strategy.
 *
 * There is no automatic summary any more. It used to fire after every reply
 * past a per-agent threshold, and it had been dead in practice for a while:
 * the global default was `Off`, which acted as a master kill-switch, so a
 * discussion displaying `Auto` never summarised. Removed in 0.13.0 rather
 * than repaired — every runtime can now read the thread back itself
 * (`disc_read` over MCP or as a declared tool), which is cheaper and more
 * precise than a summary generated in advance for a need nobody expressed.
 *
 * `OnDemand` keeps the cache alive so an explicit `disc_summarize` call —
 * from the agent or from a human reopening a long room — writes into it.
 */
export type SummaryStrategy = "OnDemand" | "Off";

/**
 * Response for [`switch_quota_agent`].
 */
export type SwitchQuotaAgentResponse = {
/**
 * The run that owns the refused step (a sub-workflow child, when the
 * wait is mirrored from one).
 */
run_id: string, step_name: string, agent: AgentType, };

export type TaskBoardConfig = {
/**
 * The tag every task of the board carries. A step never touches a task
 * without it.
 */
tag: string, operation: TaskBoardOperation,
/**
 * Runtime templates, each read only by the operations that name it.
 */
task: string, before: string, column: string, title: string, description: string,
/**
 * Extra tags for `add`, comma separated.
 */
tags: string,
/**
 * Recently done tasks the board shows (default 15, at most 100).
 */
done_limit?: number, };

/**
 * What a `TaskBoard` step does before returning the board's rows.
 */
export type TaskBoardOperation = "read" | "add" | "toggle" | "move" | "edit" | "discuss";

/**
 * The durable unit of work (ADR §1, §3, §4bis).
 */
export type TaskExecution = { id: string, orchestration_run_id: string, task_id: string, parent_discussion_id: string, sub_discussion_id: string | null, workspace_id: string | null, dispatch_job_id: string | null, base_sha: string | null, child_branch: string | null,
/**
 * Worker identity — the durable typed `MessageTarget` contract (ADR §5), not
 * a loose provider string. `worker_target_kind` mirrors [`MessageTargetKind`]
 * and, for a `Cli` worker, `worker_cli_session_id` pins the exact joined
 * session (two CLIs of one provider are never confused). All-or-nothing:
 * a set kind requires `worker_agent_type`; `Cli` also requires the session id.
 * All NULL until provisioning (KT-318) selects the worker.
 */
worker_target_kind: MessageTargetKind | null, worker_cli_session_id: number | null, worker_connection_id: string | null, worker_agent_type: string | null, worker_model: string | null, worker_model_tier: string | null, worker_profile_id?: string | null,
/**
 * Optional principal-authored mechanical scope for a deliberately tiny
 * local-worker edit. It is persisted with the execution and interpreted
 * by the runner; the worker cannot broaden it through prose or tool args.
 */
worker_scope?: TaskWorkerScope | null,
/**
 * Ordered DoD ids frozen when the execution is created. Native HTTP and
 * spawned-host workers submit assertions by position, so delivery must
 * refuse a task whose DoD was reordered/replaced under the active brief.
 * `None` identifies executions created before migration 142.
 */
worker_dod_ids?: Array<string> | null,
/**
 * Semantic brief/re-dispatch counter (ADR §5). 0 at launch; KT-319 bumps it
 * per business attempt so brief/dispatch dedupe keys are attempt-scoped.
 */
attempt_no: number, status: TaskExecutionStatus,
/**
 * Durable resume checkpoints (ADR §3). Set while the row is on a `Blocked`
 * (→ the state to clear back to) or `Interrupted` (→ the exact state it left)
 * hold; cleared once resumed. Consumed by the checkpoint guard in
 * `db::orchestration::transition_execution`.
 */
blocked_from_status: TaskExecutionStatus | null, interrupted_from_status: TaskExecutionStatus | null, review_rounds: number, max_review_rounds: number, candidate_target_sha: string | null, candidate_merge_sha: string | null, integrated_sha: string | null, backup_ref: string | null, blocked_reason: string | null,
/**
 * Structured discriminant for the current `Blocked` hold (KT-328). Consumers
 * branch on this, never on `blocked_reason` prose (KT-334). NULL for a native
 * checkpoint-refused block in V1; set for the CLI control-offer holds.
 */
blocked_reason_code: BlockedReasonCode | null, outcome_reason: string | null, idempotency_key: string | null, created_at: string, updated_at: string, finished_at: string | null, };

/**
 * Delivery/review pair for one semantic worker attempt. Keeping every attempt
 * makes review ping-pong inspectable instead of replacing its history with the
 * latest answer.
 */
export type TaskExecutionAttemptDetail = { attempt_no: number, delivery: DeliveryManifestV1 | null, review: ReviewDecisionV1 | null, };

/**
 * Redacted journal row. The persisted event may contain arbitrary comments,
 * validation output or reasons in `changes_json`; none of that crosses this
 * observability boundary. Durable correlation and attribution IDs remain.
 */
export type TaskExecutionAuditEvent = { id: string, action: string, from_status: TaskExecutionStatus | null, to_status: TaskExecutionStatus | null, actor_kind: PlanningActorKind, actor_id: string | null, actor_session_id: string | null, source_message_id: string | null, created_at: string,
/**
 * KT-2118 — a `worker_processes_stopped` event, as its typed fields only.
 */
worker_stop: WorkerProcessStopSummary | null, };

/**
 * KT-1727 — where a task worker's build time went, to compare one lot with the
 * next: the host build gate, the first Kronn validation result (not the
 * worker's own first test) and the validations.
 */
export type TaskExecutionBuildTiming = {
/**
 * How long the lane's warm-ups waited for a slot of the host build gate,
 * summed; absent when no warm-up was journalled. Validations take no slot.
 */
gate_wait_ms?: number,
/**
 * From the launch to the first validation result that ran tests.
 */
first_test_result_ms?: number,
/**
 * The latest candidate's measured validations, summed.
 */
latest_validations?: BuildMeasure,
/**
 * Each measured validation run, oldest first.
 */
validations: Array<TaskExecutionValidationBuild>, };

/**
 * One-call projection for the execution detail UI (KT-323). Durable state stays
 * sourced from the orchestration aggregate; task DoD, manifests, validations
 * and telemetry are joined here so clients never reconstruct lineage from chat.
 */
export type TaskExecutionDetail = { lead?: ExecutionLead,
/**
 * While awaiting review, the delivered commit checked against the current target.
 */
review_merge?: DeliveryMergeCheck, lineage: TaskExecutionLineage, target_branch: string | null,
/**
 * KT-1688 — the integration target's worktree and who owns it, so a wrong
 * target shows before the integration, not at it.
 */
integration_target?: TaskExecutionIntegrationTarget, definition_of_done: Array<PlanningDodItem>, attempts: Array<TaskExecutionAttemptDetail>,
/**
 * Every CLI session the worker ran, attempts and relaunches included, oldest
 * first (KT-911). Empty for a worker with no CLI session (HTTP providers).
 */
worker_sessions: Array<TaskExecutionWorkerSession>, validation_runs: Array<TaskExecutionValidationRun>, recovery: TaskExecutionRecovery | null,
/**
 * KT-1402 — why the worker's latest `task_exec_deliver` was refused, while
 * it has not worked since: the cause an escalation otherwise hides in the
 * worker's sub-discussion.
 */
last_delivery_refusal?: string, usage: TaskExecutionUsage, progress: TaskExecutionProgress,
/**
 * KT-1727 — where the worker's build time went; absent when nothing was
 * measured (no warm-up journalled, no validation that printed cargo's phases).
 */
build_timing?: TaskExecutionBuildTiming, };

/**
 * One journaled transition (ADR §3; DoD-3).
 */
export type TaskExecutionEvent = { id: string, task_execution_id: string, action: string, from_status: TaskExecutionStatus | null, to_status: TaskExecutionStatus | null, actor_kind: PlanningActorKind, actor_id: string | null, actor_session_id: string | null, changes: any, source_message_id: string | null, created_at: string, };

/**
 * What one execution consumed. In-app replies and joined CLI sessions are kept
 * separate because the former is a per-message counter while the latter is a
 * whole-session running total. Unknown CLI telemetry remains `None`, never 0.
 */
export type TaskExecutionHttpPhase = "read" | "mutation" | "commit" | "delivery" | "finalization" | "exploration" | "answer";

export type TaskExecutionHttpPhaseUsage = { phase: TaskExecutionHttpPhase, turns: number, prompt_tokens: number,
/**
 * Sum over the `cache_reported_turns` that reported a cached share only.
 */
cached_prompt_tokens: number, cache_reported_turns: number,
/**
 * Sum over the `cache_write_reported_turns` that reported a cache write only.
 */
cache_write_prompt_tokens: number, cache_write_reported_turns: number, eval_tokens: number, duration_ms: number, };

export type TaskExecutionHttpToolUsage = { name: string, ok: boolean, };

/**
 * Secret-free provider accounting for one HTTP model response. Tool names are
 * bounded protocol identifiers; arguments, results, prompts and endpoints are
 * deliberately absent from this durable projection.
 */
export type TaskExecutionHttpTurnUsage = { turn: number, dispatch_id?: string | null, provider: string, phase: TaskExecutionHttpPhase, prompt_tokens: number,
/**
 * Share of `prompt_tokens` served from the provider's prompt cache. `None`
 * when the provider does not report it, including every journal entry
 * written before this field existed: unknown, not zero.
 */
cached_prompt_tokens?: number | null,
/**
 * Prompt tokens the provider reports writing to its prompt cache. `None`
 * when not reported, as for `cached_prompt_tokens`.
 */
cache_write_prompt_tokens?: number | null, eval_tokens: number, duration_ms: number, provider_ok: boolean, requested_tools: Array<string>, executed_tools: Array<TaskExecutionHttpToolUsage>, };

/**
 * Aggregate across every dispatch/rework of one durable task execution. The
 * totals cover the complete journal while `recent_turns` is bounded for UI and
 * MCP payload safety.
 */
export type TaskExecutionHttpUsage = { turns: number, prompt_tokens: number,
/**
 * Sum over the `cache_reported_turns` that reported a cached share only;
 * never a cache rate for turns that did not report one.
 */
cached_prompt_tokens: number, cache_reported_turns: number,
/**
 * Sum over the `cache_write_reported_turns` that reported a cache write only.
 */
cache_write_prompt_tokens: number, cache_write_reported_turns: number, eval_tokens: number, traffic_tokens: number, peak_context_tokens: number, duration_ms: number, phases: Array<TaskExecutionHttpPhaseUsage>, recent_turns: Array<TaskExecutionHttpTurnUsage>, };

/**
 * Where an execution's integration will land, visible before it happens.
 */
export type TaskExecutionIntegrationTarget = { branch: string,
/**
 * The worktree that holds `branch`; absent when none does.
 */
worktree?: string, state: IntegrationTargetState, };

/**
 * A resolved TaskExecution + its lineage, answerable in one query (DoD-4):
 * OrchestrationRun → TaskExecution → task → parent/sub-discussion → workspace,
 * without rebuilding the chain from chat messages.
 */
export type TaskExecutionLineage = { execution: TaskExecution, orchestration_run_kind: OrchestrationRunKind, task_reference: string, task_title: string, parent_discussion_id: string, sub_discussion_id: string | null, workspace_canonical_path: string | null, };

/**
 * A bounded counter used by the execution observability projection. `code` is
 * produced only from closed enums / fixed constants in the service layer, never
 * copied from user or agent prose.
 */
export type TaskExecutionMetricCount = { code: string, count: number, };

/**
 * Operational metrics for one execution. Usage keeps unknown CLI telemetry as
 * `None`; state and reason labels remain bounded so this projection can safely
 * feed dashboards without a cardinality explosion.
 */
export type TaskExecutionMetrics = { state_durations: Array<TaskExecutionStateDuration>, waiting_duration_ms: number, review_rounds: number, attempt_count: number, validation_failures: number, failures: Array<TaskExecutionMetricCount>, blocking_reasons: Array<TaskExecutionMetricCount>, usage: TaskExecutionUsage, };

/**
 * One-call, secret-free observability surface. `lineage.execution` supplies the
 * durable run/task/discussion/workspace/dispatch IDs, while `audit_events`
 * supplies the ordered attributed history without raw payloads.
 */
export type TaskExecutionObservability = { lineage: TaskExecutionLineage, metrics: TaskExecutionMetrics, audit_events: Array<TaskExecutionAuditEvent>, };

/**
 * Read-only launch preflight for agent surfaces. Every refusal is a stable
 * code + actionable detail; calling it never creates a run or worktree.
 */
export type TaskExecutionPreparation = { task: PlanningTaskDetail, parent_discussion_id: string, worker: MessageTarget, project_id: string | null, launchable: boolean, reasons: Array<CampaignTaskReason>,
/**
 * Shown before launch without blocking it.
 */
warnings?: Array<CampaignTaskReason>, active_execution: TaskExecution | null,
/**
 * KT-1345 — the review-round limit this launch gets when it passes no
 * `max_review_rounds`: an integer, or `"unlimited"`. Filled by the entry
 * points that hold the config (the preflight reads it, creates nothing).
 */
default_max_review_rounds?: number | "unlimited" | undefined, };

export type TaskExecutionProgress = { phase: TaskExecutionProgressPhase, reason: string | null, queue_position: number | null, queued_since: string | null, process_alive: boolean | null, last_reliable_signal_at: string | null, telemetry_mode: TaskExecutionTelemetryMode,
/**
 * KT-1637 — how long each sub-step of the warming phase took, for the steps
 * that have finished, in the order they run. Present in every phase (the
 * worker's own phase included), so the time spent before the dispatch stays
 * readable once it is over.
 */
warming_steps: Array<TaskExecutionWarmingStep>,
/**
 * KT-1637 — wall time from the creation of the execution to its worker's
 * dispatch (to now, while it is still provisioning), for a deferred warm-up.
 * What `warming_steps` leaves unaccounted for is `warming_total_ms` minus
 * their sum.
 */
warming_total_ms?: number,
/**
 * KT-2226 — while the lane warms, the step the warm-up is on now (the
 * unfinished one `warming_steps` cannot list yet). Absent once the worker is
 * dispatched, and when this backend process runs no warm-up for it.
 */
warming_step?: WarmingStepKind,
/**
 * KT-2226 — when `warming_step` started.
 */
warming_step_since?: string, };

export type TaskExecutionProgressPhase = "warming" | "queued" | "launching" | "upstream_wait" | "tool_activity" | "delivering" | "awaiting_review" | "completed" | "failed" | "unknown";

/**
 * Recovery projection kept separately from the business state machine.
 */
export type TaskExecutionRecovery = { task_execution_id: string, recovery_action: ExecutionRecoveryAction, recovery_reason: string, last_activity_at: string, total_deadline_at: string | null, activity_deadline_at: string | null, review_deadline_at: string | null, human_wait_started_at: string | null, assignment_generation: number, watchdog_redispatches: number, pending: boolean, updated_at: string, };

/**
 * Time spent in one state. The status enum bounds label cardinality to the
 * state-machine domain; callers never receive a reason or another free-form
 * string as a metric label.
 */
export type TaskExecutionStateDuration = { status: TaskExecutionStatus, duration_ms: number, };

/**
 * The TaskExecution state machine (ADR §3). Variant names are the exact DB
 * strings (PascalCase, mirroring `RunStatus`) so `as_str` and the migration
 * CHECK stay in lockstep.
 */
export type TaskExecutionStatus = "Pending" | "Provisioning" | "Blocked" | "Working" | "AwaitingReview" | "Approved" | "ChangesRequested" | "Integrating" | "Validating" | "Applying" | "Escalated" | "Interrupted" | "Done" | "Failed" | "Cancelled";

export type TaskExecutionTelemetryMode = "boundary_only" | "unavailable";

export type TaskExecutionUsage = { duration_ms: number,
/**
 * Total reported by the agents, cache reads included for Codex.
 */
in_app_tokens: number, in_app_messages: number,
/**
 * `in_app_tokens` split into real input, cache and output — for the replies
 * that reported those counters only (KT-894). `None` when none did.
 */
in_app_breakdown: InAppTokenBreakdown | null,
/**
 * `None` is unknown, never free.
 */
in_app_cost_usd: number | null, in_app_cost_is_partial: boolean,
/**
 * Why replies have no cost, when they do not (see `DiscussionTokenCost`).
 */
in_app_cost_unknown_reasons: Array<string>, cli_traffic_tokens: number | null, cli_billable_tokens: number | null, cli_sessions: number, cli_sessions_measured: number, cli_sessions_unmeasured: number, http: TaskExecutionHttpUsage | null, };

/**
 * The phases cargo printed for one validation run (KT-1727).
 */
export type TaskExecutionValidationBuild = { validation_run_id: string, command: string, build: BuildMeasure, };

/**
 * One recorded validation run (ADR §6). `exit_code` IS the verdict.
 */
export type TaskExecutionValidationRun = { id: string, task_execution_id: string, candidate_merge_sha: string | null, command: string, exit_code: number | null, duration_ms: number | null, output: string | null, quick_exec_id: string | null, created_at: string, };

export type TaskExecutionWarmingStep = { step: WarmingStepKind, duration_ms: number,
/**
 * KT-2244 — what an `output_relocation` step did.
 */
relocation?: WarmingRelocation, };

/**
 * A durable CLI worker control offer (KT-328). Links a TaskExecution + attempt to
 * the exact target session, the origin room it was posted in, and the
 * sub-discussion it grants access to. The `id` is the opaque handle an agent
 * accepts by — never a raw kr-join token.
 */
export type TaskExecutionWorkerOffer = { id: string, task_execution_id: string, attempt_no: number, target_cli_session_id: number, origin_discussion_id: string, child_discussion_id: string, status: WorkerOfferStatus, expires_at: string | null, offer_message_id: string | null, reason: string | null, accepted_at: string | null, declined_at: string | null, created_at: string, updated_at: string, };

/**
 * One CLI session of a task worker: the process one dispatch started, for one
 * attempt. `session_id` is what the CLI reported on its init line, which is the
 * name of its transcript (KT-911).
 */
export type TaskExecutionWorkerSession = {
/**
 * The semantic worker attempt (`0` is the first; each rework adds one).
 */
attempt_no: number,
/**
 * The dispatch that launched this process. A retried dispatch lists one
 * session per process it started.
 */
dispatch_job_id: string, agent_type: string, session_id: string,
/**
 * `None` is unknown, never free — `cost_unknown_reason` says why. Also
 * `None` while the session is still running.
 */
cost_usd: number | null, cost_unknown_reason?: string | null, started_at: string, };

export type TaskWorkerCatalogue = { workers: Array<TaskWorkerCatalogueEntry>, };

/**
 * A worker identity that can be copied verbatim into `task_exec_prepare`.
 *
 * `configured` and `reachable` are independent observations. The only strict
 * implication is `available => configured && reachable`; for example a saved
 * provider can be temporarily down, while NVIDIA's public catalogue can be
 * reachable before the account key is configured.
 */
export type TaskWorkerCatalogueEntry = { worker: MessageTarget, label: string,
/**
 * Model declared by an exact joined CLI. Native targets expose their
 * tier-to-model resolution in `tiers` instead.
 */
declared_model: string | null, configured: boolean, reachable: boolean, available: boolean, tiers: Array<TaskWorkerTier>,
/**
 * Media generation this worker can serve, one entry per configured
 * modality. Empty when none is configured — an agent must never be told
 * it can produce a video the request would then refuse.
 */
media: Array<TaskWorkerModality>,
/**
 * The `connection_id` that `media_generate` takes for `media`.
 */
media_connection_id?: string, reasons: Array<CampaignTaskReason>, warnings: Array<CampaignTaskReason>,
/**
 * HTTP workers only: what the bounded network probe observed. `reachable`
 * is true only when this says `verified`; absent for host CLIs and joined
 * sessions, whose reachability is not a network fact.
 */
connectivity?: WorkerConnectivity, };

/**
 * A media generation slot a worker can actually serve.
 *
 * Deliberately NOT a `ModelTier`: the connection model says so in its own
 * comment — making image and video tier variants would let a text step select
 * "tier Image". They are modalities, and they are listed only when a model is
 * configured for them, so an empty list means "this worker generates no
 * media" rather than "nobody looked".
 */
export type TaskWorkerModality = { modality: MediaModality, model: string,
/**
 * What the provider advertises for this model — the same envelope the
 * launcher reads. `None` means no catalogue could be read, which is not
 * "unconstrained": an agent must then keep its own defaults rather than
 * invent a duration the generation would be billed for and refuse.
 */
capabilities: MediaModelCapabilities | null, };

/**
 * Machine-checkable scope for a worker that should not explore the repository.
 *
 * The target is deliberately only a path plus the minimum coordinates needed
 * by the selected mechanical mutation. The CAS receipt is always produced by
 * a real `read_file` inside the pinned worktree after provisioning; a
 * principal-supplied hash would be stale authority.
 */
export type TaskWorkerScope = { "mode": "prelocalized_edit", path: string, start_line: number, end_line: number, } | { "mode": "prelocalized_insert_after", path: string, anchor_line: number, };

/**
 * One tier the native worker target can receive, with the model Kronn would
 * resolve today. `None` is meaningful for host CLIs whose own account-aware
 * default remains authoritative; HTTP providers need a concrete model before
 * the catalogue can call them available.
 */
export type TaskWorkerTier = { tier: ModelTier, resolved_model: string | null,
/**
 * Set when the launch preflight would refuse this tier, with its reason.
 */
refusal?: CampaignTaskReason,
/**
 * The configured model when the catalogue runs `resolved_model` instead.
 */
requested_model?: string,
/**
 * A launchable tier's warning, e.g. a model absent from the CLI's listing.
 */
warning?: CampaignTaskReason, };

export type TdDecideOutcome = { results: Array<TdDecisionResult>, gate: TdValidationGate, };

/**
 * `POST /api/projects/:id/audit/tds/decide`: settled together or not at all.
 */
export type TdDecideRequest = { items: Array<TdDecisionItem>, };

export type TdDecisionItem = { td_id: string, decision: TdReviewDecision, reason?: string, };

export type TdDecisionResult = { td_id: string, state: TdReviewState, };

/**
 * The Kronn task tracking a sheet (`audit:<project>:<TD-id>`).
 */
export type TdLinkedTask = { id: string, reference: string, };

/**
 * A `file[:line]` the sheet's "Where" section cites.
 */
export type TdPointer = { path: string, line: number | null, };

/**
 * A decision taken from the review screen.
 */
export type TdReviewDecision = "confirm" | "accept_decision" | "defer" | "reject";

export type TdReviewItem = { id: string, title: string, area: string,
/**
 * `Critical`, `High`, `Medium`, `Low` or `Unknown`.
 */
severity: string, status: string, effort: string | null, blast_radius: string | null, state: TdReviewState, problem: string | null, impact: string | null, verification: string | null, pointers: Array<TdPointer>, source_path: string, task: TdLinkedTask | null,
/**
 * Messages about this sheet: validation mentions plus its own discussion.
 */
talk_count: number, talk_discussion_id: string | null, };

/**
 * `GET /api/projects/:id/audit/tds`.
 */
export type TdReviewList = { items: Array<TdReviewItem>, counts: TdStateCounts, by_severity: Array<TdSeverityCount>, gate: TdValidationGate, validated: boolean, audit_date: string | null, validation_discussion_id: string | null,
/**
 * The discussion holding the oldest open dispute card.
 */
dispute_discussion_id: string | null, };

/**
 * KT-982 — where a tech-debt sheet stands in the human review.
 */
export type TdReviewState = "pending" | "confirmed" | "accepted_decision" | "deferred" | "rejected";

export type TdSeverityCount = { severity: string, total: number,
/**
 * Pending or deferred.
 */
remaining: number, };

export type TdStateCounts = { pending: number, confirmed: number, accepted_decision: number, deferred: number, rejected: number, };

/**
 * `GET /api/projects/:id/audit/tds/:td_id/talk`.
 */
export type TdTalk = { validation_discussion_id: string | null, discussion_id: string | null, messages: Array<TdTalkMessage>, };

export type TdTalkMessage = { id: string, discussion_id: string, source: TdTalkSource, role: string, agent_type: string | null, author: string | null, content: string,
/**
 * The content is the lines around the mention, not the whole message.
 */
excerpt: boolean, timestamp: string, };

/**
 * `POST /api/projects/:id/audit/tds/:td_id/talk`: the sheet's own discussion,
 * created with the first message when it does not exist yet.
 */
export type TdTalkRequest = { message: string, targets: Array<MessageTarget>, };

export type TdTalkSource = "validation" | "td";

export type TdTalkStart = { discussion_id: string,
/**
 * The message is already its first turn: run it instead of sending it.
 */
created: boolean, };

export type TdTaskItem = { td_id: string, theme: string, state: TdTaskState, task_reference: string | null,
/**
 * `rejected` or `accepted_decision` for a skipped sheet.
 */
reason: string | null, };

/**
 * What the conversion did with one tech-debt sheet (KT-1167).
 */
export type TdTaskState = "created" | "already_linked" | "skipped";

/**
 * The parent task grouping the sheets of one theme.
 */
export type TdTaskTheme = { theme: string, label: string, task_reference: string, created: boolean, };

/**
 * `POST /api/projects/:id/audit/td-tasks`: tech-debt sheets turned into tasks.
 */
export type TdTasksOutcome = { created: number, already_linked: number, skipped: number, themes: Array<TdTaskTheme>, items: Array<TdTaskItem>, };

/**
 * The rule that lets a project be validated without the discussion marker:
 * every Critical and High sheet settled (a deferral does not count).
 */
export type TdValidationGate = { blocking_total: number, blocking_settled: number, met: boolean,
/**
 * Sheets whose cross-agent dispute card still waits for a human: none
 * may be open for the project to be validated.
 */
open_disputes: number, };

export type TechDebtItem = { id: string, problem: string, area: string, severity: string, };

/**
 * Telemetry coverage for one agent type, as a dashboard must state it.
 */
export type TelemetryCoverage = { agent_type: string,
/**
 * CLI sessions of this agent type that exist.
 */
sessions: number,
/**
 * Sessions with a telemetry row. The rest are UNKNOWN, not free.
 */
attributed: number,
/**
 * Attributed sessions whose counters are all absent — a vendor with no
 * collector yet. Counted apart so "attributed" cannot flatter itself.
 */
attributed_without_counters: number, };

export type TemplateMergeAcceptRequest = {
/**
 * Repo-relative files to commit; the others stay uncommitted in the worktree.
 */
paths: Array<string>, };

export type TemplateMergeAccepted = { branch: string, commit: string, committed: Array<string>, };

export type TemplateMergeRequest = { base?: MergeBase, };

/**
 * Where a merge stands, read from git without fetching or writing anything.
 */
export type TemplateMergeState = { branch: string, worktree_exists: boolean, worktree_path: string | null, branch_exists: boolean,
/**
 * Commits on the merge branch that neither the checkout's current branch
 * nor the remote default branch contains yet.
 */
branch_ahead_commits: number,
/**
 * Files proposed in the merge worktree and not accepted yet.
 */
pending_files: number,
/**
 * `None` when the checkout is detached or not a git repository.
 */
checkout_branch: string | null, };

export type TemplateMergeView = { docs_dir: string, base: MergeBase, base_ref: string, worktree_path: string | null, branch: string | null, resumed: boolean, correspondence: Array<Correspondence>, files: Array<MergeFileDiff>, existing_targets: Array<string>,
/**
 * Docs that only exist untracked in the checkout: a worktree cannot see them.
 */
untracked_in_checkout: Array<string>,
/**
 * Things the reviewer must know before trusting the plan, e.g. local docs
 * a remote base cannot contain.
 */
warnings: Array<TemplateMergeWarning>, table_markdown: string, merge: TemplateMergeState, };

/**
 * A plan warning as data: the UI words it in the user's language from `code`.
 */
export type TemplateMergeWarning = {
/**
 * Stable identifier, e.g. `remote_base_misses_local_docs`.
 */
code: string,
/**
 * Paths the warning is about (capped), in a stable order.
 */
paths: Array<string>,
/**
 * How many more paths there are than `paths` lists.
 */
more: number, };

export type TemplateReinstallPlan = { docs_dir: string, files: Array<ReinstallFile>,
/**
 * An audit holds the project's lease: the reinstall would be refused.
 */
audit_running: boolean, template_update?: TemplateUpdate, };

export type TemplateReinstallReport = {
/**
 * Project-relative; `None` when nothing was replaced.
 */
backup_dir: string | null, replaced: Array<ReplacedFile>, created: Array<string>, unchanged: Array<string>,
/**
 * Differing files that were not selected, left as they are.
 */
skipped: Array<string>,
/**
 * Human-validated docs this reinstall rewrote, now to reconfirm.
 */
to_reconfirm: Array<string>,
/**
 * Template docs still holding placeholders afterwards, with their step.
 */
placeholder_docs: Array<PlaceholderDoc>,
/**
 * `TemplateInstalled` when the docs entry itself is a raw template again.
 */
audit_status: AiAuditStatus, };

export type TemplateReinstallRequest = {
/**
 * Existing files to replace. `None`: the damaged ones only. Missing
 * files are always created; a path the plan does not offer is refused.
 */
paths?: Array<string> | null, };

export type TemplateRename = { from: string, to: string,
/**
 * An occupied destination is preserved and needs human reconciliation.
 */
conflict: boolean, };

export type TemplateUpdate = { available: boolean, installed_version: string | null, current_version: string | null, missing_files: Array<PlaceholderDoc>, renames: Array<TemplateRename>,
/**
 * Removed upstream paths whose successor cannot be proven uniquely.
 */
unresolved_files: Array<string>, spec_modified: boolean, };

export type TestApiCallRequest = {
/**
 * The (partial) step configuration the user is building in the wizard.
 * Must at least declare `api_plugin_slug`, `api_config_id`, and
 * `api_endpoint_path`.
 */
step: WorkflowStep,
/**
 * Project context — plugin instances are scoped per project. Required.
 */
project_id: string, };

export type TestApiCallResponse = {
/**
 * Matches the `StepOutcome.result.status` after normalization —
 * `true` when the HTTP call succeeded and extract (if any) ran
 * without error. NO_RESULTS still counts as success here; the
 * wizard surfaces it via `envelope.status`.
 */
success: boolean,
/**
 * Milliseconds elapsed end-to-end.
 */
duration_ms: number,
/**
 * `{data, status, summary}` envelope (parsed from the step output).
 * Collector tests preserve this envelope on failure when partial source
 * data is available; plain failures still return `null`.
 */
envelope: JsonValue | null,
/**
 * Error message when `success == false`. Same string that would
 * land in the step's output column if this were a real run.
 */
error: string | null, };

export type TestCollectApiDataRequest = {
/**
 * The collector step currently edited in the Workflow wizard.
 */
step: WorkflowStep,
/**
 * Optional workflow project scope. Without one, every saved Quick API
 * resolves its global config or first linked project, like runtime.
 */
project_id?: string | null,
/**
 * Same binary allowlist as the workflow currently being edited. Required
 * only by Quick Exec sources and enforced by the production executor.
 */
exec_allowlist?: Array<string>, };

export type TestExtractRequest = {
/**
 * Sample JSON the user is refining the path against — either pasted
 * from docs or the response of a previous `test-api-call`.
 */
sample: JsonValue,
/**
 * JSONPath expression, e.g. `$.issues[*].key`.
 */
path: string,
/**
 * Optional fallback when the path matches nothing.
 */
fallback?: JsonValue | null,
/**
 * When true, empty extractions count as NO_RESULTS in the response.
 */
fail_on_empty?: boolean, };

export type TestExtractResponse = {
/**
 * Resolved value. `null` when the path matched nothing (unless
 * `fallback` was set, in which case fallback is returned).
 */
value: JsonValue,
/**
 * Human-readable type tag for the wizard preview: `"number"`,
 * `"string"`, `"boolean"`, `"array(N)"`, `"object"`, `"null"`.
 */
value_type: string,
/**
 * True when no match was found (even if a fallback rescued the
 * value). Drives the "0 results — will skip next step" hint.
 */
is_empty: boolean,
/**
 * Only set when the JSONPath is syntactically invalid — the wizard
 * shows this inline under the input.
 */
error: string | null, };

/**
 * A test verdict in a [`DeliveryManifestV1`].
 */
export type TestStatus = "pass" | "fail" | "skipped";

export type TestStepRequest = { step: WorkflowStep, project_id?: string | null,
/**
 * KT-2451 — the saved workflow the step belongs to: the test runs at its
 * level. A step not saved yet runs at the instance's.
 */
workflow_id?: string | null,
/**
 * Mock previous step output (raw text or structured JSON)
 */
mock_previous_output?: string | null,
/**
 * Additional mock variables: {"issue.title": "...", "steps.collect.data": "..."}
 */
mock_variables?: { [key in string]: string } | null,
/**
 * The workflow's declared launch variables: a blank optional mock takes its
 * `{{name ?? "text"}}` fallback, as the run does.
 */
variables?: Array<PromptVariable>,
/**
 * Dry run: agent describes what it would do without executing any write actions
 */
dry_run?: boolean, };

/**
 * KT-1246 — the worker's explicit statement of whether any test was actually
 * executed, and which. Replaces a sentence at the end of a report: a reviewer
 * reads `executed` and `which` instead of inferring them from `tests`.
 */
export type TestsExecuted = { executed: boolean,
/**
 * The commands (or suites) that ran. Empty exactly when `executed` is false.
 */
which: Array<string>, };

export type TextReplacement = { old: string, new: string, };

/**
 * A move the audit suggests. Never applied.
 */
export type TierMove = { from_path: string, heading: string, bytes: number,
/**
 * 0 = always loaded, 1 = per-session bootstrap, 2 = on demand, 3 = archive.
 */
to_tier: number, because: string, };

/**
 * 0.8.6 — Body serialization format for `TokenExchange`.
 */
export type TokenExchangeBodyFormat = "Json" | "FormUrlEncoded";

/**
 * 0.8.6 — How to inject a freshly-exchanged token into the actual API
 * call. The 90% case is Bearer header — but some vendors (Anthropic
 * itself, some legacy SOAP gateways) put it elsewhere.
 */
export type TokenInjection = "BearerHeader" | { "CustomHeader": { name: string, } } | { "QueryParam": { name: string, } };

export type TokenOverride = { provider: string, token: string, };

export type TokenUsageSummary = { total_tokens: number, total_cost: CostAggregate, discussion_tokens: number, workflow_tokens: number, by_provider: Array<ProviderUsage>, by_project: Array<ProjectUsage>, top_discussions: Array<UsageEntry>, top_workflows: Array<UsageEntry>, daily_history: Array<DailyUsage>, };

export type TokensConfig = {
/**
 * Legacy fields — kept for backward compat when reading old config.toml
 */
anthropic?: string | null, openai?: string | null, google?: string | null,
/**
 * All API keys (new multi-key system)
 */
keys: Array<ApiKey>, disabled_overrides: Array<string>, };

export type ToolDescriptionChange = { name: string, before: string, after: string, };

/**
 * What changed between the pinned `tools/list` answer and a later one.
 */
export type ToolsDrift = { added: Array<PinnedTool>, removed: Array<PinnedTool>, description_changed: Array<ToolDescriptionChange>,
/**
 * Same name, another schema or annotation (whether or not the
 * description changed too).
 */
definition_changed: Array<string>,
/**
 * Entries left out of the lists above once they reached their cap.
 */
omitted: number,
/**
 * The descriptions were left out: an agent gets the tool names only.
 */
text_withheld: boolean, };

/**
 * The pinned `tools/list` answer of one MCP connection and what the latest
 * connection answered.
 */
export type ToolsPin = {
/**
 * Hex sha256 of the first canonical answer.
 */
pinned_hash: string, pinned_at: string, last_hash: string, last_seen_at: string, tool_count: number,
/**
 * True from the first answer that differed from the pin.
 */
drifted: boolean, drifted_at?: string, drift?: ToolsDrift, };

export type TourDemoDiscussionResponse = { discussion_id: string, created: boolean,
/**
 * Exact first message stored in the demo. The tour types this value into
 * the launcher so the simulated request can never drift from the result.
 */
prompt: string, };

export type TrackerSourceConfig = { "type": "GitHub", owner: string, repo: string, };

/**
 * What the `traffic_tokens` axis is made of, kept apart — KT-894.
 *
 * The axis deliberately counts cache reads (they are the cost of a long
 * thread), which makes it a poor answer to "how much did this session really
 * read?": one measured session was 98.4% cache reads. Reporting the four
 * counters beside the axis lets a reader tell a session that streamed a huge
 * cached transcript from one that pushed a huge amount of fresh input. A
 * counter the vendor does not publish is `None`, never zero.
 */
export type TrafficBreakdown = {
/**
 * Input that was neither read from the cache nor written to it.
 */
input_tokens: number | null, cache_write_tokens: number | null, cache_read_tokens: number | null, output_tokens: number | null, };

export type TransformDataConfig = {
/**
 * Chemin typé du contexte, par exemple `steps.collect.data`.
 */
input_from: string, fields: Array<TransformDataField>, };

export type TransformDataField = {
/**
 * Chemin pointé dans le nouvel objet, par exemple `summary.requests`.
 */
target: string,
/**
 * JSONPath RFC 9535 relatif à `input_from`, par exemple
 * `$.sources.adobe.total` ou `$.items[*].count`.
 */
source: string, operation: TransformDataOperation,
/**
 * Valeur utilisée lorsque le JSONPath ne retourne rien.
 */
fallback?: JsonValue | null,
/**
 * Conversion explicite appliquée après sélection/agrégation.
 */
value_type?: TransformDataValueType | null, };

export type TransformDataOperation = "copy" | "count" | "sum" | "average" | "min" | "max" | "first" | "last";

export type TransformDataValueType = "string" | "number" | "boolean";

/**
 * 0.6.0 UX pass — optional payload for `POST /api/workflows/:id/trigger`.
 * `variables` carries user-entered values matching `Workflow.variables`
 * (manual launch). The keys become `{{var_name}}` in step prompts via
 * the run's `trigger_context`. Empty/missing body keeps the legacy
 * "trigger with no variables" flow working — back-compat for tracker
 * triggers that don't need variables.
 */
export type TriggerWorkflowRequest = { variables?: Record<string, string>,
/**
 * Non-secret entries seeded into the run's `state` at creation, e.g. the
 * ticket a run is about, so the run list can be filtered on them even if
 * the run fails before any step writes its state.
 */
state?: Record<string, string>,
/**
 * The project to run a multi-project workflow for (KT-851).
 */
project_id?: string,
/**
 * This run's agent for some Agent steps, keyed by step id or name
 * (KT-1025). Stored on the run; the workflow is never modified.
 */
step_agents?: { [key in string]: StepAgentOverride }, };

/**
 * An approval a trust level may grant on its own. Anything that is not here
 * is never covered by any level (see [`NeverCovered`]).
 */
export type TrustApproval = "quick_exec_line" | "exec_step_line" | "room_scope_read" | "room_scope_plan" | "validations_docker" | "code_write_other_project" | "validations_unconfined" | "host_access" | "owner_browser";

/**
 * One journal line.
 */
export type TrustAuditEntry = { id: string, at: string,
/**
 * `grant` (an approval granted on its own), `setting` (a level changed) or
 * `withdrawn` (a grant taken back because its level was lowered), `proof`
 * (a confirmation code was spent on a call) or `proof_refused` (a code was
 * wrong, missing or already used). Both name the channel: ui, http, bridge.
 * Since migration 312 the lines also carry the structured fields below,
 * which a reader localises; `subject` and `detail` stay English.
 */
event: string, approval?: TrustApproval, level: TrustLevel, source: TrustScope, source_id?: string, discussion_id?: string, workflow_id?: string, project_id?: string, subject: string, detail: string,
/**
 * Name at grant time, even if the command, project or workflow was renamed.
 */
grant_name?: string, withdrawal?: TrustWithdrawal,
/**
 * What the grant approved: `quick_exec`, `workflow_step`, `room_scope_grant`.
 */
object_kind?: string, object_id?: string,
/**
 * A step name, or the room of a scope grant.
 */
object_ref?: string,
/**
 * The object still holds the approval: lowering the level withdraws it.
 */
active: boolean,
/**
 * The agent a level line names. None for a scope's own level, the other
 * events, and the marker line of the switch migration.
 */
agent?: string,
/**
 * Who wrote a level (a `setting` line). None on a line written before the
 * journal kept it: `subject` and `detail` are then the only record.
 */
set_by?: TrustSetBy,
/**
 * The name of the human who wrote it, when the instance has one.
 */
set_by_name?: string,
/**
 * The level before the write. With `set_by`, None means inherited.
 */
previous_level?: TrustLevel,
/**
 * The scope's or the agent's own level was removed: `level` means nothing.
 */
cleared: boolean,
/**
 * Written without the raise gates: the row can only confine.
 */
confines_only: boolean,
/**
 * The one-time carry of the old per-agent switches into level rows.
 */
switch_migration: boolean,
/**
 * What authorised a `proof` line, or the kind a `proof_refused` line refused.
 */
proof_kind?: TrustProofKind,
/**
 * Why a `proof_refused` line refused the code.
 */
proof_refusal?: TrustProofRefusal,
/**
 * The lockout a refusal started, in seconds.
 */
locked_secs?: number,
/**
 * The channel a proof came through: `ui`, `http` or `bridge`.
 */
channel?: string,
/**
 * The route a proof was spent on, `METHOD /pattern`.
 */
route?: string,
/**
 * The object of that call: `instance`, `room:<id>`, an agent…
 */
proof_object?: string, };

/**
 * One row of the policy table, as the risk panel lists it.
 */
export type TrustEffect = { approval: TrustApproval,
/**
 * The lowest level that grants it.
 */
from_level: TrustLevel,
/**
 * Whether a gate in this build consults the table for it. `false`: the
 * approval is in the policy, its gate ships with another ticket.
 */
enforced: boolean, };

/**
 * The seed an authenticator app takes, shown once at enrolment.
 */
export type TrustEnrolment = {
/**
 * The base32 key, for a manual entry.
 */
secret: string,
/**
 * The `otpauth://` URI a QR code carries.
 */
uri: string, };

/**
 * How far approvals that only protect the user from their own agents are
 * granted automatically. Ordered: each level includes the one before.
 */
export type TrustLevel = "standard" | "trusted" | "full";

/**
 * GET /api/trust
 */
export type TrustOverview = { instance: TrustSetting, effects: Array<TrustEffect>, never_covered: Array<NeverCovered>, sandbox: TrustSandboxView, proof: TrustProofView, };

/**
 * What let a protected call through, or what a refused one presented.
 */
export type TrustProofKind = "code" | "grant" | "confirmation_only" | "admin_secret";

/**
 * Why a code was refused.
 */
export type TrustProofRefusal = "invalid" | "not_enrolled" | "locked" | "recovery_while_locked";

/**
 * A proof of the strong confirmation: the authenticator's current code, or a
 * recovery code. Needed to disable the confirmation or renew its recovery codes.
 */
export type TrustProofRequest = { proof?: string | null,
/**
 * The human-admin secret (the `human-admin-secret` file in the Kronn data
 * directory). Needed to start the first enrolment: until a code is
 * enrolled it proves nothing, so the root of trust is the file.
 */
admin_secret?: string | null, };

/**
 * The state of the strong confirmation (TOTP) that raising a level needs.
 */
export type TrustProofView = {
/**
 * A confirmed enrolment exists.
 */
enrolled: boolean,
/**
 * A seed was issued but its first code was not confirmed yet.
 */
pending: boolean, recovery_codes_left: number,
/**
 * Seconds left of a lockout (5 wrong codes lock it, 60 s then longer); 0 when open.
 */
locked_for_secs: number,
/**
 * Where the human-admin secret file is, so the screen can name it; empty
 * when the data directory cannot be resolved. Never the secret itself.
 */
admin_secret_path: string,
/**
 * The Kronn data directory, where the recovery and reset files go.
 */
data_dir: string,
/**
 * Kronn runs in a container: the paths are inside it, not on the host.
 */
in_docker: boolean, };

/**
 * Ten single-use recovery codes, shown once: only their digests are kept.
 */
export type TrustRecoveryCodes = { codes: Array<string>, };

/**
 * The protection of Kronn's vault from what a level grants: the data directory
 * is hidden from level-approved commands when the host has a sandbox (macOS
 * Seatbelt, Linux bubblewrap) and the owner kept "Protect the Kronn vault from
 * agents" on. Without it a level is still allowed; the panel names the missing
 * protection and raising it needs an acknowledgement of that.
 */
export type TrustSandboxView = {
/**
 * The host can apply a sandbox.
 */
available: boolean,
/**
 * Why not, when `available` is false.
 */
reason?: string,
/**
 * The "Protect the Kronn vault from agents" setting (on by default).
 */
protect_vault: boolean,
/**
 * The vault is protected: `available` and `protect_vault`.
 */
protected: boolean,
/**
 * The sentence naming the missing protection, when `protected` is false.
 */
missing?: string, };

/**
 * Where a trust level is set. Narrowest wins: room, workflow, instance.
 */
export type TrustScope = "instance" | "workflow" | "room";

/**
 * A scope's own setting and the level in force there.
 */
export type TrustScopeView = { setting: TrustSetting, effective: EffectiveTrust,
/**
 * KT-2103 — each CLI agent's level from this scope, read only: the
 * per-agent routes write it.
 */
agents: Array<AgentAccessView>,
/**
 * A human chose the instance level. While not, and migration rows exist,
 * the screen offers the one-time card to choose it (KT-2103 E).
 */
instance_level_explicit: boolean,
/**
 * Every row the boot migration of the old switch wrote that is still
 * stored, whatever its scope.
 */
migration_rows: Array<AgentMigrationRow>, };

/**
 * Who wrote a level line of the journal.
 */
export type TrustSetBy = "human" | "migration" | "old_switch";

/**
 * The one setting of a scope, if a human set it.
 */
export type TrustSetting = { scope: TrustScope, scope_id?: string, level?: TrustLevel, set_by?: string, set_at?: string,
/**
 * KT-2103 — false when the level was written without the raise gates: it
 * only confines, so the scope gets the lower of it and what it would get
 * without it. True when no level is set.
 */
grants: boolean, };

/**
 * Why an approval ended. Older journal lines only carry the stored detail.
 */
export type TrustWithdrawal = { "kind": "level", level: TrustLevel, source: TrustScope, by: string | null, } | { "kind": "line_refused" } | { "kind": "binary_blocked", binary: string, } | { "kind": "save_rules" } | { "kind": "runtime" } | { "kind": "argument_program" };

/**
 * A doc whose every section is unanchored, and when an agent pass last
 * re-read it (KT-1292).
 */
export type UnanchoredDoc = { doc: string,
/**
 * RFC 3339; `None` when no pass has re-read it since it last changed.
 */
reviewed_at: string | null,
/**
 * An audit step owns the doc, so a pass can re-read it; `false` when none
 * does (it is listed, never queued).
 */
owned: boolean, };

export type UnassignPlanningTaskRequest = { assignee?: PlanningAssigneeInput | null, actor?: PlanningActor, };

export type UnlinkPlanningDiscussionRequest = { discussion_id: string, actor?: PlanningActor, };

/**
 * An Exec command line that interpolates a template value into inline code
 * (`bash -c`, `python3 -c`…). It is refused at run time; `suggested_args`
 * is a provably equivalent rewrite, `manual_fix` says why there is none.
 */
export type UnsafeExecStep = { step_name: string,
/**
 * The step belongs to the `on_failure` chain.
 */
on_failure: boolean,
/**
 * `main` (`exec_command`), `setup` (`exec_setup_command`) or `source`
 * (an inline Quick Exec of a CollectApiData step).
 */
phase: string,
/**
 * The CollectApiData source alias when `phase` is `source`.
 */
source_alias?: string, command: string, args: Array<string>,
/**
 * The offending placeholder, e.g. `{{issue.title}}` (empty when malformed).
 */
placeholder: string,
/**
 * `inline_code_interpolation` or `malformed_placeholder`.
 */
reason: string, suggested_args: Array<string> | null, manual_fix: string | null,
/**
 * An agent wrote the line: it waits for a human's approval.
 */
agent_written: boolean,
/**
 * Names a line `POST /api/workflows/approve-lines` can approve as shown.
 */
approval_hash?: string, };

export type UpdateAssistantConversationRequest = { target_id?: string | null, target_step?: string | null, target_label?: string | null, last_proposal_signature?: string | null, last_applied_signature?: string | null, };

export type UpdateBatchCompareManualScoreRequest = {
/**
 * `None` clears the human rating; otherwise the accepted range is 1..=5.
 */
score?: number | null, };

/**
 * `PUT /api/mcps/custom/:server_id` — 0.8.6 — update a Custom API
 * plugin's spec (name, base_url, description, docs_url, fields,
 * endpoints) WITHOUT re-creating the plugin. Closes the UX gap where
 * users had to delete-and-recreate to fix a typo or add endpoints
 * surfaced after a doc fetch.
 *
 * Critical invariants:
 * - `server_id` is preserved across the update. The slug is baked
 *   into the id at creation (`custom-{slug}-{nano}`); renaming the
 *   plugin must NOT mutate it, otherwise every `McpConfig.server_id`
 *   referencing it and every workflow `ApiCall` step's
 *   `api_plugin_slug` referencing it would break silently.
 * - `source` + `transport` are preserved from the existing row (no
 *   weird "Manual → Registry" flips through the back door).
 * - Encrypted env stored per-config in `mcp_configs` is NOT touched
 *   here. Effects:
 *     * Add a field via this endpoint → existing configs are still
 *       OK; the user opens "edit env" to fill the new key.
 *     * Remove a field → orphan env entries persist in the
 *       `mcp_configs` row but stop being surfaced (since the spec
 *       no longer declares the key). Harmless; can be GC'd later.
 * - Endpoint deletion = endpoint disappears from `ApiSpec.endpoints`
 *   → any existing workflow `ApiCall` step referencing it will fail
 *   at run-time with the existing "endpoint not in allowlist"
 *   diagnostic. Loud-and-clear failure, not silent corruption.
 *
 * 0.8.6 (#60) — response wrapper that surfaces orphan env keys (slugs
 * that vanished from `api_spec.config_keys` but still exist in at
 * least one linked config's encrypted env). The frontend reads this
 * and offers a one-click cleanup so the user doesn't ship orphan
 * secrets to disk via the next host_sync pass.
 */
export type UpdateCustomSpecResponse = { server: McpServer,
/**
 * Keys that were removed from the spec (or renamed) but still
 * exist in at least one linked config's stored env. Sorted alpha
 * for deterministic UI rendering. Empty when no rename / removal
 * happened (most common case).
 */
orphan_env_keys: Array<string>,
/**
 * KT-2343 — the answer's description is held back (sent empty): a
 * stored config could not be decrypted to mask its values.
 */
description_withheld?: boolean, };

export type UpdateDiscussionRequest = { title?: string | null, archived?: boolean | null, pinned?: boolean | null, skill_ids?: Array<string> | null, profile_ids?: Array<string> | null, directive_ids?: Array<string> | null,
/**
 * Change project: Some(Some("id")) = set, Some(None) = unset, absent = no change
 */
project_id?: string | null | null,
/**
 * Change model tier for this discussion.
 */
tier?: ModelTier | null,
/**
 * Switch the primary agent for this discussion.
 */
agent?: AgentType | null,
/**
 * KT-1993 — the exact model. `Some(Some(id))` = set (validated by
 * `normalize_exact_model`: trimmed, one line, at most 256 characters, no
 * leading `-`), `Some(None)` = clear (the tier applies again),
 * absent = no change. Changing `agent` or `connection_id`, or sending a
 * `tier`, without a model clears the stored model.
 */
model?: string | null | null,
/**
 * Change the sticky named connection (KT-545). `Some(Some("id"))` = set,
 * `Some(None)` = clear, absent = no change — same convention as
 * `project_id`. Validated against `agent` (post-update if both are
 * present in the same request).
 */
connection_id?: string | null | null,
/**
 * Change the auto-summary policy. Persists in `discussions.summary_strategy`.
 */
summary_strategy?: SummaryStrategy | null,
/**
 * Disable or restore Kronn's native fallback for this discussion. Joined
 * peers remain participants and continue receiving turns.
 */
no_agent?: boolean | null,
/**
 * Disable generated agent-to-agent handoffs for this discussion even
 * when the global opt-in is enabled.
 */
agent_handoffs_disabled?: boolean | null,
/**
 * Remove the financial quota for this discussion only. The global master
 * switch, per-agent blocks and structural loop guards still apply.
 */
agent_handoffs_unlimited?: boolean | null,
/**
 * Add these native agents to the participants without dispatching them,
 * so an orchestrating agent may hand off to them. Never removes one.
 */
attach_agents?: Array<AgentType> | null,
/**
 * Per-discussion encrypted execution-variable retention override.
 * Zero keeps values only for the lifetime of the active run.
 */
execution_variable_retention_days?: number | null | null, };

/**
 * `PATCH /api/pages/{id}/datasets/{name}`: new retention limits. Existing
 * points beyond them are pruned at once. `max_age_days: null` lifts the age
 * limit; an absent field keeps its value.
 */
export type UpdateLivePageDatasetRequest = { max_points?: number, max_age_days?: number | null, };

export type UpdateLivePageDatasetResult = { dataset: LivePageDataset, points_removed: number, data_revision: number, };

export type UpdateLivePageHtmlRequest = {
/**
 * Left out: the one of the revision it starts from.
 */
html?: string,
/**
 * Files left out are kept.
 */
files?: Array<LivePageFileChange>,
/**
 * Start from this older revision, its files included, to restore it.
 */
from_revision_id?: string,
/**
 * Whether it may play video and sound. Left out: as before.
 */
media?: boolean, created_by_agent?: string | null,
/**
 * The HTML revision this edit started from. When given and no longer
 * the Page's current one, the save is refused instead of overwriting.
 */
base_revision_id?: string, };

export type UpdateLivePageRequest = { title?: string | null,
/**
 * New slug; the previous one keeps resolving to this Page.
 */
slug?: string | null, pinned?: boolean | null, archived?: boolean | null, };

export type UpdateMcpConfigRequest = { label?: string | null, env?: Record<string, string> | null, args_override?: Array<string> | null, is_global?: boolean | null, include_general?: boolean | null, host_sync?: HostSyncMode | null, preferred_interface?: PluginInterface | null,
/**
 * Pin/unpin as favourite; omit to leave untouched. Alone in a request, it
 * changes nothing else (no host sync, no secret needed).
 */
pinned?: boolean | null,
/**
 * The project links, replaced as a whole; omit to leave them. Judged with
 * the scope above, so one save asks for one code (KT-2342).
 */
project_ids?: Array<string> | null, };

export type UpdateMcpContextRequest = { content: string, };

export type UpdatePlanningDodItemRequest = { completed: boolean,
/**
 * Required to tick a post-integration item: the principal's live proof.
 */
evidence?: string | null, actor?: PlanningActor, };

export type UpdatePlanningTaskRequest = { title?: string | null, description?: string | null, status?: PlanningTaskStatus | null, priority?: PlanningTaskPriority | null, parent_id?: string | null | null, blocked_reason?: string | null | null, rank?: number | null, project_ids?: Array<string> | null,
/**
 * Replaces every tag of the task.
 */
tags?: Array<string> | null,
/**
 * Adds these tags and leaves the others as they are now (KT-799), so two
 * writers never erase each other's. Not with `tags`.
 */
add_tags?: Array<string>,
/**
 * Removes these tags only. Not with `tags`.
 */
remove_tags?: Array<string>, definition_of_done?: Array<CreatePlanningDodItem> | null,
/**
 * Appends these criteria and leaves the others as they are now (KT-2746).
 * Not with `definition_of_done`.
 */
add_definition_of_done?: Array<CreatePlanningDodItem>, links?: Array<CreatePlanningTaskLink> | null,
/**
 * Pin/unpin as favourite; omit to leave untouched.
 */
pinned?: boolean | null, actor?: PlanningActor, };

/**
 * `PATCH /api/projects/{id}` — the fields a list changes in place. Omitted
 * fields are left as they are.
 */
export type UpdateProjectRequest = { pinned?: boolean, };

/**
 * Partial favorite toggle shared by Quick Prompts, Quick APIs and Quick
 * Execs. All three resource routes accept the exact same PATCH payload.
 */
export type UpdateQuickFavoriteRequest = { pinned: boolean, };

export type UpdateWorkflowRequest = { name?: string | null, project_id?: string | null | null, trigger?: WorkflowTrigger | null, steps?: Array<WorkflowStep> | null, actions?: Array<WorkflowAction> | null, safety?: WorkflowSafety | null, workspace_config?: WorkspaceConfig | null, concurrency_limit?: number | null,
/**
 * `null` clears the key; omitted keeps it.
 */
concurrency_key?: string | null | null, guards?: WorkflowGuards | null,
/**
 * Replace the artifact map entirely when present. To clear all
 * declarations, send `Some({})`. Omit the field to leave existing
 * declarations untouched.
 */
artifacts?: Record<string, ArtifactSpec> | null,
/**
 * Replace the rollback chain entirely when present. To clear it,
 * send `Some([])`. Omit to leave the existing chain untouched.
 */
on_failure?: Array<WorkflowStep> | null,
/**
 * Replace the Exec allowlist entirely when present. Send
 * `Some([])` to disable Exec steps; omit to leave it untouched.
 */
exec_allowlist?: Array<string> | null,
/**
 * Replace launch-time variables entirely when present. `Some([])`
 * to clear, omit to keep existing.
 */
variables?: Array<PromptVariable> | null, enabled?: boolean | null,
/**
 * Pin/unpin as favorite; omit to leave untouched.
 */
pinned?: boolean | null,
/**
 * `null` makes the workflow single-project again; omitted keeps it.
 */
project_scope?: WorkflowProjectScope | null,
/**
 * `null` returns to the global retention; omitted keeps it.
 */
retention?: WorkflowRetention | null,
/**
 * Replaces every named ref when present; omitted keeps them.
 */
refs?: { [key in string]: ResourceRef },
/**
 * The `updated_at` the caller read: a save that approves a step is refused
 * (`changed_meanwhile`) when the workflow was saved since.
 */
expected_updated_at?: string, };

/**
 * Response after uploading a context file.
 */
export type UploadContextFileResponse = { file: ContextFile,
/**
 * Suggested skill IDs based on file extension
 */
suggested_skills: Array<string>, };

/**
 * Payload for creating or updating a manual catalog entry. Identity
 * (`runtime_target_id` + `model_id`) is immutable once created — editing it would
 * silently orphan every reference that already resolved to the old
 * identity, so a caller who wants a different `model_id` must delete and
 * recreate the entry.
 */
export type UpsertManualModelRequest = { runtime_target_id: string, agent_type: AgentType, model_id: string, display_name: string, capabilities?: Array<string>, reasoning_modes?: Array<string>, default_reasoning_mode?: string | null, tier_assignment?: ModelTier | null,
/**
 * Operator override/correction. Unlike `tier_assignment`, `None` here
 * preserves whatever value already exists (manually set or
 * auto-derived by reconciliation) instead of clearing it — an unrelated
 * edit (e.g. renaming the model) must not silently wipe an
 * auto-detected OpenCode Zen cost/privacy overlay just because the
 * caller's form doesn't know about this field yet. Send `Some(..)` to
 * set or correct it.
 */
cost_hint?: ModelCostHint | null, privacy_note?: string | null, };

export type UsableMediaModels = {
/**
 * The model of the slot, run when none is named.
 */
configured: string | null,
/**
 * Every model that may run, the slot's included.
 */
models: Array<string>,
/**
 * For a picture, the local ComfyUI models that make a texture that repeats,
 * whatever the source asked about.
 */
seamless: Array<string>, };

/**
 * A ranked usage entry (for top N lists)
 */
export type UsageEntry = { id: string, name: string, tokens_used: number, cost: CostAggregate, };

/**
 * Per-model cost within a row — lets the frontend roll up by agent
 * (model name prefix → Claude / Codex / Gemini …) for the breakdown chart.
 */
export type UsageModelBreakdown = { model_name: string, cost: number, total_tokens: number, input_tokens: number, output_tokens: number, cache_creation_tokens: number, cache_read_tokens: number, };

/**
 * A full usage report for one period kind.
 */
export type UsageReport = {
/**
 * `daily` | `weekly` | `monthly`.
 */
period_kind: string, rows: Array<UsageRow>, totals: UsageTotals,
/**
 * Distinct agents that appear across the rows (for header chips).
 */
agents_detected: Array<string>, };

/**
 * One row of a usage report (a date / week / month, possibly per-agent).
 */
export type UsageRow = {
/**
 * The period label — a date (`2026-05-27`), week, month, or session id.
 */
period: string,
/**
 * Agent slug as ccusage reports it (`all`, `claude`, `codex`, `gemini`, …).
 */
agent: string, models_used: Array<string>,
/**
 * Per-model cost split, for agent-level rollup on the frontend.
 */
model_breakdowns: Array<UsageModelBreakdown>, input_tokens: number, output_tokens: number, cache_creation_tokens: number, cache_read_tokens: number, total_tokens: number, total_cost: number, };

/**
 * Aggregate totals across all rows.
 */
export type UsageTotals = { input_tokens: number, output_tokens: number, cache_creation_tokens: number, cache_read_tokens: number, total_tokens: number, total_cost: number, };

/**
 * What « Valider cette version » did.
 */
export type ValidateVersionOutcome = {
/**
 * The current docs are now the validated version.
 */
validated: boolean,
/**
 * The citations to correct first; empty when `validated`.
 */
broken: Array<BrokenDocCitation>,
/**
 * Moved citations rewritten to their new line.
 */
reanchored: number,
/**
 * Docs recorded as validated.
 */
docs: number, };

/**
 * Why validating the project's latest audit run is not possible now. The
 * timeline and the discussion banners show this reason instead of offering
 * an action the server would refuse.
 */
export type ValidationBlock = "no_local_run" | "audit_running" | "run_not_completed" | "no_linked_discussion" | "discussion_missing" | "foreign_discussion" | "not_finished" | "repo_run_not_committed" | "repo_steps_to_recheck" | "repo_td_open" | "unresolved_unknowns";

export type ValidationReason = "audit_validation" | "validation_card" | "acknowledged" | "revalidation" | "confirmed" | "human_owned";

/**
 * Where a validation state comes from (KT-1199): the run this instance
 * recorded, or the committed run state of the repository (a colleague's run
 * after a fetch or a rebase).
 */
export type ValidationSource = "local" | "repo";

/**
 * One validation to run on the candidate before the parent is advanced (§6).
 */
export type ValidationSpec = { command: string, quick_exec_id?: string | null, timeout_secs?: number | null, };

/**
 * The validation of a project's latest audit run, and what can be done.
 */
export type ValidationState = { project_id: string, run_id: string | null, run_status: string | null,
/**
 * The discussion linked to the latest run (never a title match).
 */
discussion_id: string | null, archived: boolean,
/**
 * The linked discussion has signalled completion; never undone.
 */
finished: boolean, completed_at: string | null, completed_message_id: string | null,
/**
 * Pseudo of the operator whose audit opened the validation.
 */
started_by: string | null, validated_by: string | null, validated_at: string | null, source: ValidationSource,
/**
 * The server accepts a validation now (the tech-debt sheet path, which
 * reads the filesystem, is decided by the POST itself).
 */
can_validate: boolean, blocked: ValidationBlock | null,
/**
 * The docs behind `UnresolvedUnknowns`; empty under any other verdict.
 */
unresolved_unknowns: Array<string>, };

/**
 * Where Kronn writes a project's agent files (KT-971).
 * How far a project's integration validations reach beyond the lane sandbox
 * (KT-1433). Only a human sets it: the Docker socket is the host's root, and
 * `Full` runs the worker's tree with the backend's own rights.
 */
export type ValidationsAccess = "sandbox" | "docker" | "full";

/**
 * The gone prose paths of one section that no acknowledgement accepted.
 */
export type VanishedPaths = {
/**
 * The section's key within its doc (its heading).
 */
section: string, paths: Array<string>, };

/**
 * A principal-authored commit already on the lane. The checks run before
 * the delivery-only worker receives authority for the next attempt.
 */
export type VerifyOnly = { head_sha: string, checks: Array<ValidationSpec>, };

export type VersionCheck = { current: string, latest: string | null, release_url: string | null, up_to_date: boolean, };

/**
 * The clips a person arranged. Read back filtered to the files the
 * discussion still has.
 */
export type VideoSequence = {
/**
 * Played, in this order.
 */
file_ids: Array<string>,
/**
 * Kept by the discussion, not played.
 */
excluded_ids: Array<string>, };

export type WaitForPeerMessage = {
/**
 * Durable identifier of the delivered transcript message or revision
 * event. Callers can cite it in an acknowledgement and use it as
 * `reply_to_message_id` when the item is a transcript message.
 */
message_id: string, sort_order: number, role: string, agent_type: string | null, content: string, timestamp: string,
/**
 * Author pseudo for messages that arrived from a PEER instance (federated)
 * or a human; `None` for our own local appends. Lets the wait correctly
 * treat a same-`agent_type` peer (e.g. another ClaudeCode instance) as a
 * real peer instead of filtering it out as "self".
 */
author_pseudo: string | null,
/**
 * Present for projection-change events that are cursor-visible but not
 * rendered as transcript messages.
 */
event_type?: string | null, target_message_id?: string | null,
/**
 * Structured addressee for this turn. A waiting peer whose own agent type
 * differs must not answer it.
 */
target_agent?: string | null,
/**
 * Every structured addressee, in the order written by the human. Peers
 * answer when their own agent type is present and otherwise only observe.
 */
target_agents?: Array<string>,
/**
 * Authoritative target identities. Unlike `target_agents`, this tells a
 * native punctual agent from the configured discussion agent and from one
 * exact joined CLI session of the same provider.
 */
targets?: Array<MessageTarget>,
/**
 * Exact local CLI identity that authored this message. A caller can use
 * it as the durable reply target without guessing from provider names.
 * `None` for humans, native agents, imports and revision events.
 */
reply_target?: MessageTarget | null,
/**
 * KT-189 — `true` for a turn delivered as AWARENESS: it did not target
 * this CLI (untargeted room traffic, or a turn addressed to another
 * responder) and is attached, bounded and once, to a legitimate wake so
 * the session keeps full room context without being woken for it.
 * Context only: the caller must NOT answer it; the addressed responder
 * owns that turn.
 */
awareness?: boolean,
/**
 * Server-computed for the calling durable CLI session. A CLI answers only
 * when this is true; matching the provider name is intentionally
 * insufficient because `@codex` and `@codex · CLI` are distinct targets.
 */
addressed_to_caller: boolean,
/**
 * KT-251 — `true` when this is the salvaged BEGINNING of an answer whose
 * agent was killed mid-sentence, not an answer. The dispatch job re-runs
 * after such a rescue, so a completed reply to the same turn exists further
 * down: treat the fragment as history, never as the peer's position. The DB
 * has always flagged these (`recovered_partial`) but never told a caller.
 */
recovered_partial?: boolean,
/**
 * KT-2571 — its author expects no answer: read it, owe nothing.
 */
no_reply_expected?: boolean, };

export type WaitForPeerResponse = {
/**
 * `true` when the loop hit the timeout without any new messages.
 * Lets the caller (the agent's MCP tool) decide whether to retry
 * or surface "no activity in the last 60s" to the user.
 */
timed_out: boolean,
/**
 * New messages since `since_sort_order` (empty when `timed_out=true`).
 */
messages: Array<WaitForPeerMessage>,
/**
 * Highest sort_order in the returned batch (or the input
 * `since_sort_order` when timed out). Lets the agent advance its
 * `since` cursor without inspecting the messages.
 */
latest_sort_order: number,
/**
 * KT-189 — awareness turns beyond the per-wake attach cap. Non-zero means
 * older unseen turns exist that were NOT attached this time; they remain
 * unacked and return with the next wake, and the human-side transcript
 * remains the complete record.
 */
awareness_omitted?: number,
/**
 * KT-189 — highest `sort_order` among the awareness turns attached to
 * this response. The bridge echoes it back as `ack_awareness_upto` once
 * the model's next tool call proves the delivery was consumed.
 */
awareness_delivered_upto?: number | null,
/**
 * KT-249 — consecutive awareness batches offered to this session without
 * it acknowledging any of them. Above [`AWARENESS_STALLED_OFFERS_ALERT`]
 * the caller is re-reading the same backlog on every wake and paying for
 * it, which no error would otherwise reveal — the usual cause is an MCP
 * bridge older than the acknowledgement protocol, cured by reconnecting.
 */
awareness_stalled_offers?: number,
/**
 * KT-193 — how close this session is to its ceilings, present only when
 * there is something to say (`Warn`, `Rotate` or `Unknown`).
 *
 * Attached to the WAIT because that is where the agent already looks; a
 * cap nobody sees is not a cap. Omitted on a healthy session so the common
 * case costs nothing — the point of the whole release is to send fewer
 * bytes, not to add a status line to every response.
 */
session_budget?: BudgetAssessment | null,
/**
 * stab-3 — server-computed pacing: apply `next_delay_seconds` before
 * the next wait, verbatim. Hot (short interval) while a User message is
 * within the attention lease; otherwise the next DETERMINISTIC step of
 * the cold backoff ramp, derived from the elapsed silence.
 */
pacing: PacingState,
/**
 * Presence-gap fix — when `timed_out`, the RFC3339 instant this session
 * intends to poll again (`now + pacing.next_delay_seconds`). Consumed by
 * the MCP CALLER (to schedule its next wait); the participants UI does
 * NOT read this field — it derives "dormant" from the paired `waiting`
 * activity (generic label, no countdown). `None` on a delivery (the
 * caller replies now, not later).
 */
next_poll_at: string | null,
/**
 * How many window turns this response carries NEITHER as a wake NOR as
 * attached awareness — rows still gated by the awareness cap or the ack
 * cursor (they return with a later wake), and rows only visible to other
 * identities. `latest_sort_order` still counts them, otherwise the caller
 * would loop on a cursor gap. Excludes the caller's own appends: it wrote
 * those, they were never news. Since KT-189 nothing content-bearing is
 * permanently withheld: awareness delivery is deferred, not denied.
 */
withheld_by_routing: number, };

/**
 * How a participant can be woken. In 0.9.2 every session row is a joined
 * external CLI peer (Kronn can persist an obligation but cannot force it to
 * resume); `NativeDispatch` is reserved for the future obligation-participant
 * surface where Kronn owns the runner.
 */
export type WakeMode = "native_dispatch" | "external_poll";

/**
 * KT-2244 — the build outputs a warm-up rewrote to name the lane target, and
 * the units it made build again instead.
 */
export type WarmingRelocation = {
/**
 * With `relocated` or `nothing_to_do`, the files rewritten; with
 * `left_as_is` after a relocation stopped part-way, the files it rewrote
 * before it stopped; otherwise the files the check found naming another
 * target.
 */
files: number, dropped_units: number, status: WarmingRelocationStatus,
/**
 * Why the lane was not checked, left as it was, removed or invalidated:
 * the card words it in the reader's language.
 */
reason?: WarmingRelocationReason,
/**
 * The same, in English, from the backend: a detail for the logs.
 */
note?: string, };

/**
 * KT-2244 — why a lane's build outputs were not checked or not relocated.
 */
export type WarmingRelocationReason = "build_running" | "unreadable" | "outside_layout" | "given_up" | "cancelled" | "out_of_space" | "over_budget" | "relocation_failed";

/**
 * KT-2244 — what the check of a lane target's build outputs came to.
 */
export type WarmingRelocationStatus = "relocated" | "nothing_to_do" | "not_checked" | "left_as_is" | "removed" | "invalidated";

/**
 * A sub-step of the warming phase (KT-1637), in the order they run.
 */
export type WarmingStepKind = "worktree_creation" | "dependency_fetch" | "lane_provision" | "seed_clone" | "output_relocation" | "lane_seeds" | "gate_wait" | "first_build" | "smoke_check";

/**
 * How a `Watch` poll decides the source changed. Every mode sends the
 * stored `If-None-Match` / `If-Modified-Since` first: a 304 is "unchanged".
 */
export type WatchDetection = { "type": "Validators" } | { "type": "Body" } | { "type": "JsonPath", path: string, };

/**
 * Outcome of the latest `Watch` poll.
 */
export type WatchPollResult = "baseline" | "unchanged" | "changed" | "deferred" | "error";

/**
 * Poll history of a `Watch` workflow, shown on its card.
 */
export type WatchStatus = { last_poll_at: string | null, last_result: WatchPollResult | null, last_http_status: number | null, last_error: string | null, last_change_at: string | null, unchanged_count: number, changed_count: number, error_count: number, consecutive_failures: number,
/**
 * `consecutive_failures` reached the alert threshold.
 */
failing: boolean, };

/**
 * What a `Watch` trigger polls, how often, and how it detects a change.
 * The source is an API configured in Kronn, or a saved Quick API whose
 * fields fill the ones left empty here; the request is always a GET.
 */
export type WatchTrigger = { quick_api_id?: string, api_plugin_slug?: string, api_config_id?: string, api_endpoint_path?: string, api_query?: { [key in string]: string },
/**
 * Cron expression of the poll cadence.
 */
interval: string,
/**
 * IANA timezone `interval` is read in; absent means Kronn's global one.
 */
timezone?: string, detection: WatchDetection, };

export type WeightLevel = "green" | "amber" | "red";

export type WeightThresholds = { amber_bytes: number, red_bytes: number, };

/**
 * Which of the repository's git hooks Kronn runs when it commits or merges for
 * a worker (KT-1745). Kronn makes those commits itself, outside the worker's OS
 * sandbox and with the host user's rights, so a hook that lives in the worker's
 * writable worktree (husky's relative `core.hooksPath`) is worker-written code.
 */
export type WorkerCommitHooks = "off" | "sandboxed";

/**
 * Observed network connectivity, kept apart from `configured` (an address is
 * saved) and `available` (Kronn would attempt a launch).
 */
export type WorkerConnectivity = { state: WorkerConnectivityState,
/**
 * `dns` | `refused` | `timeout` | `tls` | `http_status` |
 * `invalid_endpoint` | `connect`. Never an address or upstream text.
 */
unreachable_reason?: string, http_status?: number,
/**
 * RFC 3339 instant of the observation, when one is reported.
 */
checked_at?: string, };

export type WorkerConnectivityState = "verified" | "unreachable" | "unverified";

/**
 * Lifecycle of a CLI worker control offer (KT-328). `pending` is the published,
 * unclaimed offer; `accepting` is the CAS-won intermediate held across the
 * two-phase session transfer (crash-safe resume target); `accepted` is the
 * committed handshake. `declined`/`expired`/`cancelled` are terminal non-accept
 * outcomes that free the execution for a re-offer or a native fallback. Variant
 * names serialize to the exact DB strings (snake_case) so `as_str` and the
 * migration CHECK stay in lockstep.
 */
export type WorkerOfferStatus = "pending" | "accepting" | "accepted" | "declined" | "expired" | "cancelled";

/**
 * What a stop of a worker dispatch's processes found.
 */
export type WorkerProcessStopSummary = { dispatch_job_id: string,
/**
 * `killed`, `gone`, `not_ours`, `none`, or `unsupported` where nothing can be looked for.
 */
agent: string, signalled: number,
/**
 * Processes still alive after SIGKILL.
 */
survivors: Array<number>,
/**
 * What runs could not be fully looked for.
 */
unverified: boolean, };

/**
 * KT-1345 — Settings > Workers. The review-round limit every launch path
 * starts from (campaign dialog, single-task MCP launch, delegated subtasks);
 * each launch may still carry its own. Two fields rather than an optional
 * integer so that unticking « Unlimited » gives the previous number back.
 */
export type WorkersConfig = {
/**
 * Review rounds a task execution may use before it escalates (min 1).
 * Ignored while `review_rounds_unlimited` is set.
 */
default_max_review_rounds: number,
/**
 * No round cap. Stalls (no delivery, watchdog) still escalate and a campaign's
 * `token_budget`, when set, still stops every further correction attempt; the
 * cost is tokens spent on a review that may never converge.
 */
review_rounds_unlimited: boolean,
/**
 * KT-1633 — run task workers (first dispatch and re-dispatch), their
 * validations and workflow Agent / Exec steps at background priority
 * (`taskpolicy -b`, `nice -n 10`, below-normal on Windows), so the owner's
 * applications and Kronn's own UI stay responsive. On by default; off keeps
 * every spawn at the backend's priority. `KRONN_BACKGROUND_PRIORITY=0` turns
 * it off too, whatever this says.
 */
background_priority: boolean,
/**
 * Whether the agents Kronn launches read the machine's personal
 * configuration (`~/.claude`, `~/.codex`: hooks, skills, agents, `env`,
 * `CLAUDE.md` / `AGENTS.md`). On by default: an agent reads what it always
 * read. Off, Claude Code keeps that configuration out of every launch, and
 * Codex drops `~/.codex/config.toml` only: it still reads
 * `~/.codex/AGENTS.md`, its RTK hook included (`core::agent_user_config`).
 * A project may set its own (`ProjectWorkspace`).
 */
agents_read_user_config: boolean,
/**
 * KT-1632 — local task workers (a CLI agent in its own worktree) running at
 * once. A launch or re-dispatch beyond it waits `Queued`, in launch order,
 * and starts when a slot frees. Remote (HTTP) and Ollama workers do not
 * count. `max_concurrent_agents` counts agent processes, not the builds
 * behind them, so it cannot bound the machine load on its own.
 */
max_concurrent_task_workers: number,
/**
 * Host build slots. Unset uses the environment or a CPU-derived cap.
 */
max_concurrent_builds?: number,
/**
 * KT-2129 — the longest, in seconds, a task validation, an integration gate
 * or a workflow Exec command may run (60 to 14400); a project may set its
 * own. Runs of the same project are cut at it.
 */
validation_max_timeout_secs: number,
/**
 * KT-1525 — a workflow step output above this many KB is shown as a
 * « heavy output » warning in the run view and on the workflow card.
 * The run itself is never refused.
 */
heavy_output_kb: number,
/**
 * KT-1718 — the time, in minutes, a Claude task worker's shell command may
 * run when it names no limit of its own (`BASH_DEFAULT_TIMEOUT_MS`).
 */
bash_default_timeout_min: number,
/**
 * KT-1718 — the longest a Claude task worker's shell command may run, even
 * when it asks for more (`BASH_MAX_TIMEOUT_MS`). Claude Code's own cap is
 * 10 minutes: a cold test-profile build outlasts it, and the worker loses
 * the turn. Keep it below the generation limit (`agent_global_timeout_min`),
 * which cuts the whole turn whatever a command is allowed.
 */
bash_max_timeout_min: number,
/**
 * KT-1992 — a rate-limit reset the provider announces at most this many
 * minutes away is waited out on the worker's own agent. `0`: never wait.
 */
rate_limit_wait_max_min: number,
/**
 * KT-2569 — how often, in minutes, Kronn asks GitHub for the CI result of
 * the open pull requests a room's plan links; the room is told when it
 * changes. `0`: never ask.
 */
pull_request_ci_poll_min: number,
/**
 * KT-1750 — file names an operating system or a file manager drops in any
 * folder (`.DS_Store`, `Thumbs.db`, …): they never count as a worker's
 * changes, so they block neither a delivery nor the cleanup of a checkout,
 * and are excluded from `git status` in every lane Kronn creates. A name,
 * or a name with one `*` standing for any run of characters; an empty list
 * means none.
 */
os_junk_patterns: Array<string>,
/**
 * KT-1748 — absolute directories whose worktrees Kronn manages, on top of the
 * built-in roots (`<repo>/.kronn/worktrees`, `~/.kronn/autocode-worktrees`). A
 * branch checked out under one may be an integration target; the owner's own
 * checkout never is. A project can name more of its own.
 */
managed_worktree_roots: Array<string>,
/**
 * KT-1750 — who the commits Kronn makes are attributed to, and whether they
 * carry a `Signed-off-by`, for every project that neither sets its own in
 * its card nor has a repository that says (its own `user.name` /
 * `user.email`, a DCO file or hook, a signed history). Nothing set: the
 * machine's git identity, reported, and no sign-off. A TOML table: after the
 * plain values.
 */
commit?: ProjectCommitSettings,
/**
 * KT-1742 — how every project's lane is warmed unless the project says
 * otherwise. Last field: a TOML table goes after the plain values.
 */
lane_warm: LaneWarmConfig, };

export type Workflow = { id: string, name: string, project_id: string | null, trigger: WorkflowTrigger, steps: Array<WorkflowStep>, actions: Array<WorkflowAction>, safety: WorkflowSafety, workspace_config: WorkspaceConfig | null, concurrency_limit: number | null,
/**
 * Template rendered at launch from non-secret launch variables
 * (`{{ticketKey}}`): `concurrency_limit` then counts runs per rendered key.
 */
concurrency_key?: string | null,
/**
 * Execution limits (timeout, LLM calls cap, loop detection). 0.7.0 —
 * Phase 1 of the Auto-Dev workflow expansion. `None` = use the soft
 * backend defaults (120 min wall-clock, 100 LLM calls, 10 revisits
 * per step) so existing workflows get the safety net automatically.
 * Explicit `Some(WorkflowGuards { ... })` lets users override per
 * workflow without touching server config.
 */
guards?: WorkflowGuards | null,
/**
 * 0.7.0 Phase 3 — declared artifacts the workflow's steps may write.
 * Map key = artifact name (referenced in steps as `{{artifacts.<name>}}`).
 * Value = relative path inside the run's workspace where Kronn
 * persists whatever the agent emits in `---ARTIFACT:<name>---...---END_ARTIFACT---`.
 * Empty by default (rétro-compat). Reading an undeclared artifact
 * from a template renders empty string — no hard error so partial
 * pipelines (artifact only set on round 2+ of a loop) keep flowing.
 */
artifacts?: Record<string, ArtifactSpec>,
/**
 * 0.7.0 Phase 7 — compensating steps run when the main pipeline ends
 * in `RunStatus::Failed`. Empty by default (rétro-compat). NOT fired on
 * Cancelled / StoppedByGuard / Gate-Reject — those are intentional
 * stops, the operator doesn't want any further automation. Each
 * rollback step sees the regular template context PLUS
 * `{{failed_step.name}}` and `{{failed_step.output}}` so the
 * rollback can react to what specifically broke. If a rollback step
 * itself fails, subsequent rollback steps are skipped (no recursive
 * compensation) — the run remains `Failed`.
 */
on_failure?: Array<WorkflowStep>,
/**
 * 0.7.0 Phase 5 — allowlist of binaries that `StepType::Exec` is
 * permitted to invoke for this workflow. Empty list = `Exec` steps
 * are completely disabled (default: safe). Match is exact on the
 * binary name (no glob, no regex, no path), so `npm` and
 * `/usr/local/bin/npm` are different — only the bare name passes.
 * Validate-time error when an Exec step's `exec_command` isn't in
 * this list.
 */
exec_allowlist?: Array<string>,
/**
 * 0.6.0 UX pass — variables prompted at manual launch time (mirrors
 * `QuickPrompt.variables`). When the user clicks "Lancer" on a
 * workflow with `trigger == Manual` and `!variables.is_empty()`,
 * the launcher shows a form asking for one value per variable;
 * the values are merged into the run's `trigger_context` so they
 * resolve as `{{var_name}}` in step prompts. Empty for trigger-
 * driven workflows that get their context from the trigger
 * (issue.* / cron payload). Required variables fail launch when
 * the value is empty.
 */
variables?: Array<PromptVariable>, enabled: boolean,
/**
 * User-pinned / favorite workflow — surfaces first in the Workflows
 * page list, same affordance as `Discussion::pinned`.
 */
pinned: boolean,
/**
 * KT-851 — the projects this workflow may run for besides `project_id`
 * (its home project, whose repository carries it). `None` keeps the
 * single-project behaviour; the project is then resolved at trigger time.
 */
project_scope?: WorkflowProjectScope,
/**
 * KT-1100 — how long this workflow's finished runs are kept, overriding
 * the global retention. `None` inherits it.
 */
retention?: WorkflowRetention,
/**
 * KT-1448 — named references to Kronn objects, rendered by steps as
 * `{{refs.<name>}}` and remapped by export/import like other dependencies.
 */
refs?: { [key in string]: ResourceRef }, created_at: string, updated_at: string, };

export type WorkflowAction = { "type": "CreatePr", title_template: string, body_template: string, branch_template: string, } | { "type": "CommentIssue", body_template: string, } | { "type": "UpdateTrackerStatus", status: string, } | { "type": "CreateIssue", title_template: string, body_template: string, };

export type WorkflowAgentAttempt = { id: number, role: WorkflowAgentAttemptRole,
/**
 * One-based outer Agent retry; repair/debate retain their parent's number.
 */
retry: number, agent: AgentType, tier: ModelTier, connection_id: string | null,
/**
 * Model requested at preflight after resolving any connection or tier
 * default, before a catalogue fallback is applied.
 */
requested_model: string | null,
/**
 * Model resolved at the actual launch boundary. Not provider observation.
 */
resolved_model: string | null,
/**
 * Non-blocking catalogue fallback applied before this attempt. Absent
 * when the requested model was still available or catalogue state did not
 * require a replacement.
 */
preflight_warning?: CatalogPreflightWarning | null,
/**
 * Whether the transport applied that selection. None means unknown or no
 * selection; native ACP can explicitly retain its default (false).
 */
model_applied: boolean | null,
/**
 * Distinct model identifiers reported by structured runtime responses.
 * Empty means unreported; never inferred from generated prose or config.
 */
observed_models: Array<string>, format_fallback: boolean,
/**
 * Resolved npx executable and package arguments when direct CLI launch failed.
 */
npx_fallback_command?: Array<string>,
/**
 * Last successful version probe for that command in the run's working directory.
 */
npx_fallback_version?: string, started_at: string, duration_ms: number, succeeded: boolean,
/**
 * Prompt tokens read from the provider's prompt cache, on top of the
 * uncached input counted in `tokens_used`. `None` when not reported.
 */
cached_prompt_tokens?: number | null,
/**
 * Prompt tokens written to the provider's prompt cache. `None` when not reported.
 */
cache_write_prompt_tokens?: number | null,
/**
 * The CLI's own session id for this attempt, as the runtime reported it on
 * its `init` line — the name of the transcript it wrote (KT-911). `null`
 * for a runtime with no CLI session, or when it never got as far as
 * reporting one.
 */
session_id: string | null,
/**
 * What this attempt cost in USD, computed like a discussion reply's cost
 * (KT-894): the agent's own figure when it gives one, else the detailed
 * counters at the rates of the model that served it. `null` is unknown,
 * never free — `cost_unknown_reason` then says why.
 */
cost_usd: number | null,
/**
 * Why `cost_usd` is `null`, or only a part of what a failed attempt spent.
 * Absent when the whole cost is known.
 */
cost_unknown_reason?: string | null,
/**
 * Tokens the runtime reported, up to the failure for a failed attempt.
 * `None`: nothing was reported, or the attempt predates this field.
 */
tokens_used?: number, };

export type WorkflowAgentAttemptRole = "Initial" | "Fallback" | "Repair" | "Escalation" | "Review" | "Author";

/**
 * KT-2124 — one hop of a step off its configured agent. The notice used to
 * lead the step's output; it is metadata now, so downstream steps read the
 * agent's answer alone.
 */
export type WorkflowAgentFallback = {
/**
 * The agent the step was configured with (or the one that just failed).
 */
from_agent: AgentType, from_model?: string,
/**
 * The link that took over; `None` when nothing in the chain could.
 */
to_agent?: AgentType, to_model?: string,
/**
 * `rate_limit`, `quota_exhausted`, `outage`, `not_authenticated`, ...
 */
reason: string,
/**
 * When the provider said it is back, if it did.
 */
until?: string,
/**
 * The configured agent was never launched: its cooldown was running.
 */
skipped: boolean,
/**
 * The line the room and the run log carry for this hop.
 */
notice: string, };

export type WorkflowAgentProvenance = { attempts: Array<WorkflowAgentAttempt>,
/**
 * One-based attempt id whose output the step retained. Absent when no
 * attempt produced a retained output, including preflight failures.
 */
selected_attempt: number | null,
/**
 * KT-2124 — the configured attempts that did not serve the step, and why.
 */
fallbacks?: Array<WorkflowAgentFallback>,
/**
 * KT-2479 — the runtime notices Kronn put before the agent's answer in the
 * stored output, exactly: later steps read the output without them.
 */
output_notices?: string, };

/**
 * Who made a revision of a workflow (KT-2522).
 */
export type WorkflowAuthorKind = "person" | "agent" | "import" | "system" | "unknown";

/**
 * One known refusal, with where it is and what lifts it.
 */
export type WorkflowBlocker = { workflow_id: string, workflow_name: string,
/**
 * The step, or `None` for a workflow-level blocker.
 */
step: string | null,
/**
 * The step belongs to the `on_failure` (rollback) chain.
 */
on_failure: boolean, kind: WorkflowBlockerKind,
/**
 * `main`, `setup`, `stdin`, `source` or `script` for an Exec line.
 */
phase?: string,
/**
 * The alias of the inline CollectApiData source a `source` phase names
 * (KT-2212 round 14), so a page matches a stale source to its findings.
 */
source_alias?: string,
/**
 * The runtime validator's own reason code, e.g. `unmodelled_program`.
 */
reason?: string, message: string, action: string,
/**
 * Only a human can lift it: an agent must report it, never work around it.
 */
human_only: boolean,
/**
 * A saved Quick Exec a CollectApiData source runs (KT-1398): the human
 * approves it there, so the page can approve it or open it directly.
 */
quick_exec?: BlockedQuickExec,
/**
 * KT-2339 — the disabled sub-workflow the step runs, so the page can
 * name it and enable it.
 */
disabled_sub_workflow?: DisabledSubWorkflow, };

/**
 * What keeps a run from starting (KT-1138).
 */
export type WorkflowBlockerKind = "validation_error" | "misconfigured_step" | "human_approval" | "unsafe_interpolation" | "missing_child" | "child_cycle" | "collection_error";

/**
 * What agents changed since a human last had the workflow running (KT-2089).
 */
export type WorkflowChanges = { workflow_id: string,
/**
 * Names these changes: a re-enable sends it back.
 */
revision: string,
/**
 * Empty for a workflow turned off before Kronn kept the earlier version.
 */
resources: Array<ChangedResource>,
/**
 * The workflows one re-enable turns on, a sub-workflow before its parent;
 * empty while lines wait for an approval.
 */
reenable: Array<WorkflowToReenable>,
/**
 * One of them starts on its own once enabled.
 */
scheduled: boolean, };

/**
 * Self-contained envelope produced by `GET /api/workflows/:id/export`.
 * Designed to be saved to disk, mailed, attached to a Github issue, etc.
 * `version: 4` is the current shape (bundled custom skills, named refs);
 * older versions still import.
 */
export type WorkflowExportEnvelope = {
/**
 * Discriminator: always `"kronn.workflow"` for this envelope.
 */
kind: string,
/**
 * Schema version. Bumped on incompatible changes.
 */
version: number,
/**
 * ISO-8601 timestamp of the export, for audit and human readability.
 */
exported_at: string,
/**
 * The workflow definition. `id`, `project_id`, `created_at`,
 * `updated_at`, `enabled` are kept in the wire format (so a
 * roundtrip is lossless to inspect) but DROPPED at import — the
 * importer mints fresh values for those fields.
 */
workflow: Workflow,
/**
 * QPs referenced by Agent, BatchQuickPrompt or chained batch steps.
 * Bundled so the importer doesn't need to fetch them separately.
 */
referenced_quick_prompts?: Array<QuickPrompt>,
/**
 * Quick APIs referenced directly or through CollectApiData sources.
 */
referenced_quick_apis?: Array<QuickApi>,
/**
 * Saved Quick Execs referenced by CollectApiData sources.
 */
referenced_quick_execs?: Array<QuickExec>,
/**
 * Page templates and dataset contracts targeted by PublishPageData steps.
 * Retained production payloads and publication/run history are excluded.
 */
referenced_pages?: Array<WorkflowExportPage>,
/**
 * #10 — sub-workflows referenced (transitively) by `SubWorkflow` steps,
 * bundled so a clone/import recreates the whole parent+child graph in one
 * atomic operation and remaps `sub_workflow_id` to the fresh child ids.
 * Empty when the workflow has no SubWorkflow steps. Excludes the root.
 */
referenced_workflows?: Array<Workflow>,
/**
 * KT-1446 — custom skills the steps, bundled Quick Prompts and refs name.
 */
referenced_skills?: Array<BundledSkill>,
/**
 * KT-1843 — custom directives and profiles the steps and the bundled
 * Quick objects bind; an import reuses the local one that says the same.
 */
referenced_directives?: Array<Directive>, referenced_profiles?: Array<AgentProfile>,
/**
 * Fields whose literal secret was replaced before export (never the
 * value). An importer shows them so nothing silently runs without them.
 */
redacted_fields?: Array<RedactedField>,
/**
 * KT-1843 — what the exported content names and the file does not hold;
 * shown before the file leaves.
 */
not_carried?: Array<NotCarried>,
/**
 * KT-2203 — the plugin each plugin config the steps name is for (config
 * id → plugin id), so an importer can offer its own of the same plugin.
 */
connection_plugins?: { [key in string]: string },
/**
 * KT-2206 — what the steps cite by id outside the typed fields and the
 * declared refs, one row per object, and the missing bound objects.
 */
cited?: Array<CitedObject>, };

export type WorkflowExportPage = { id: string, slug: string, title: string, html: string, created_by_agent: string | null, datasets: Array<WorkflowExportPageDataset>,
/**
 * The files beside the HTML. Omitted when empty: an export without them is as before.
 */
files?: Array<ArtifactBundleFile>,
/**
 * It may play video and sound. Omitted when it may not.
 */
media?: boolean, };

export type WorkflowExportPageDataset = { name: string, kind: LivePageDatasetKind, schema: any, max_points: number, max_age_days: number | null,
/**
 * KT-1820 — its values, only when the person who exported it asked for them.
 */
has_current?: boolean, current?: any, points?: Array<ArtifactBundlePoint>, };

export type WorkflowFieldChange = { field: string,
/**
 * The step it belongs to.
 */
step: string | null,
/**
 * `None`: it did not exist.
 */
before: string | null,
/**
 * `None`: it is gone.
 */
after: string | null, };

/**
 * Per-workflow execution limits enforced by the runner. Each field is
 * optional: `None` means "use the runner's soft default". 0 / negative
 * values are rejected at save time (`api::workflows::validate_guards`).
 */
export type WorkflowGuards = {
/**
 * Wall-clock max duration of the run from `WorkflowRun.started_at`.
 * Includes time spent in `WaitingApproval` (Phase 2 GATE) UNLESS the
 * runner is later updated to pause the timer there. Triggers
 * `RunStatus::StoppedByGuard` + `RunEvent::GuardTriggered { kind: Timeout }`.
 */
timeout_seconds?: number | null,
/**
 * Hard cap on the number of LLM-spending steps. `Agent` counts as 1,
 * `BatchQuickPrompt` counts as N (post-fan-out, after items are
 * resolved), `ApiCall` and `Notify` count as 0. Prevents a Goto
 * loop or a misconfigured workflow from burning a budget overnight.
 */
max_llm_calls?: number | null,
/**
 * Max number of times the runner is allowed to revisit the same
 * step (via `ConditionAction::Goto`). Per-step counter, not total
 * iterations — a 100-step linear workflow won't trigger this.
 * Defaults to 10. Triggers `RunStatus::StoppedByGuard`.
 */
loop_detection_max_revisits?: number | null, };

export type WorkflowHistory = {
/**
 * Each text once, by its hash.
 */
texts: { [key in string]: string }, revisions: Array<ArchivedWorkflowRevision>,
/**
 * As `trust_seal`, over this history: without it, its lines are an agent's.
 */
seal?: string, };

/**
 * What `POST /api/workflows/import` would do with the file's skills
 * (KT-1446), for the import dialog.
 */
export type WorkflowImportPreview = { skills: Array<SkillImportDecision>,
/**
 * What the import does with each bundled directive and profile (KT-1843).
 */
bindings: Array<BindingImportDecision>,
/**
 * Skills the steps name that neither this Kronn nor the file has.
 */
missing_skills: Array<string>,
/**
 * The plugin and model connections the file names that this Kronn
 * lacks, to bind to a local one (KT-2203).
 */
connections: Array<ConnectionImportNeed>,
/**
 * KT-2206 — ids of bundled objects pasted in a step's text (a script,
 * a prompt, a JsonData payload) that the import rewrites to the copies.
 */
pasted_ids_replaced: number,
/**
 * KT-2202 — the copy of this workflow already here.
 */
existing_copy?: ImportCopy,
/**
 * KT-1820 — the data with values on both sides.
 */
data: Array<ImportedData>, empty_data: Array<EmptyImportedData>,
/**
 * KT-2523 — the `js/kronn/core.js` of a page is not the one of this Kronn: it is not kept.
 */
page_runtime_left_out?: boolean, };

/**
 * Which projects a multi-project workflow serves (KT-851).
 */
export type WorkflowProjectScope = { "type": "All" } | { "type": "Projects", project_ids: Array<string>, };

/**
 * Whether a saved workflow can start, as far as Kronn can tell before a run
 * (KT-1138). Saving and enabling are separate facts, not proof of readiness.
 */
export type WorkflowReadiness = { workflow_id: string, workflow_name: string, enabled: boolean,
/**
 * No known blocker in the workflow, its sub-workflows and rollback
 * chains. The run can still fail on what only a run reveals.
 */
ready: boolean, blockers: Array<WorkflowBlocker>, human_approval_count: number,
/**
 * KT-2339 — the steps that run a disabled sub-workflow. A human enables
 * it, which is no approval: `human_approval_count` leaves them out.
 */
disabled_child_count?: number,
/**
 * Design drift (KT-1216): advisory, never a blocker, never part of `ready`.
 */
warnings?: Array<WorkflowWarning>,
/**
 * The workflows checked: this one, then its sub-workflows.
 */
checked_workflow_ids: Array<string>,
/**
 * One line for an agent or a human to read first.
 */
summary: string, };

/**
 * Per-workflow run retention (KT-1100). Each window overrides the global one
 * for its class of run; `None` inherits it and `0` keeps those runs forever.
 */
export type WorkflowRetention = {
/**
 * Successful runs that changed nothing. Inherited default: 24 hours.
 */
no_op_hours?: number,
/**
 * Successful runs with an effect (or not classified).
 */
success_days?: number,
/**
 * Failed, partial, cancelled and guard-stopped runs.
 */
failure_days?: number, };

/**
 * One revision, its scripts and prompts as text.
 */
export type WorkflowRevision = {
/**
 * `workflow.json`, as an object: what an agent may see of it is checked field by field.
 */
definition: Record<string, unknown>,
/**
 * Its other files by path, named by `{"file": path}` in the definition.
 */
contents: { [key in string]: string }, id: string, revision: number, author_kind: WorkflowAuthorKind, author?: string, restored_from?: number, created_at: string,
/**
 * The files that differ from the revision kept before it; empty for the oldest one.
 */
changed: Array<string>,
/**
 * Runs still kept that executed it.
 */
runs: number, };

export type WorkflowRevisionSummary = { id: string, revision: number, author_kind: WorkflowAuthorKind, author?: string, restored_from?: number, created_at: string,
/**
 * The files that differ from the revision kept before it; empty for the oldest one.
 */
changed: Array<string>,
/**
 * Runs still kept that executed it.
 */
runs: number, };

export type WorkflowRun = { id: string, workflow_id: string,
/**
 * The number of the revision it executes (KT-2522); `None` for a run older than the
 * history, or once a person deleted that revision.
 */
workflow_revision?: number, status: RunStatus, trigger_context: any, step_results: Array<StepResult>, tokens_used: number,
/**
 * What the run's shadows spent, on top of `tokens_used` (KT-1957).
 */
shadow_tokens_used: number, workspace_path: string | null, started_at: string, finished_at: string | null,
/**
 * Linear workflow run vs batch fan-out. Default "linear" for backward
 * compatibility with existing runs created before Phase 1b.
 */
run_type: string,
/**
 * For batch runs: target number of child discussions. 0 for linear runs.
 */
batch_total: number,
/**
 * For batch runs: number of successfully-completed child discussions.
 */
batch_completed: number,
/**
 * For batch runs: number of child discussions that ended with an error.
 */
batch_failed: number,
/**
 * For batch runs: failed children that reached a terminal agent execution
 * without persisting any Agent reply. This is a subset of
 * `batch_failed`, kept separately so the UI never disguises silence as a
 * normal agent error.
 */
batch_no_response: number,
/**
 * For batch runs: display name shown in the sidebar group header.
 * Example: "Cadrage to-Frame — 10 avr 14:00".
 */
batch_name: string | null,
/**
 * Link a child batch run back to the linear workflow run that spawned it
 * via a `BatchQuickPrompt` step. `None` for top-level runs (both linear
 * runs and manual batch runs triggered from the UI).
 */
parent_run_id: string | null,
/**
 * 0.7.0 Phase 6 — durable state map carried across iterations and
 * resume cycles (Gate, restart). Agents write entries by emitting
 * `---STATE:<key>=<value>---` blocks in their output (parsed
 * alongside artifacts); steps read them via `{{state.<key>}}`.
 * Used for retry counters, accumulated verdicts, and any other
 * cross-iteration memory that doesn't belong in step outputs.
 * Empty by default. Persisted as a JSON object on the run row.
 */
state?: Record<string, string>,
/**
 * 0.7.0 — branches preserved by the runner during worktree cleanup
 * because their HEAD held commits not on any known base ref. The UI
 * surfaces them on the run detail page so the operator can recover
 * the work even when the agent's push step failed (pre-push hook
 * blocked, no auth, network down, …).
 */
produced_branches?: Array<ProducedBranch>,
/**
 * The workflow's `concurrency_key` as rendered for this run at launch.
 */
concurrency_key?: string | null,
/**
 * The run whose `TriggerWorkflow` step launched this one. Unlike
 * `parent_run_id`, the two runs have independent lifecycles.
 */
triggered_by_run_id?: string | null,
/**
 * KT-2088 — the finished run this one relaunches from its start.
 */
relaunched_from_run_id?: string | null,
/**
 * Derived when read, never stored: the last run that relaunched this one.
 */
relaunched_as_run_id?: string | null,
/**
 * The project resolved at launch: the workflow's own, or the launcher's
 * for a global workflow. Resume and worktree cleanup read it first.
 */
project_id?: string | null,
/**
 * KT-1100 — set once a top-level run succeeds; `None` otherwise.
 */
outcome?: WorkflowRunOutcome,
/**
 * Provenance enrichment (DERIVED, not persisted). When this run is a
 * sub-workflow child (`parent_run_id` set), these resolve the parent run's
 * workflow id + name + tick time so the UI can render
 * "↳ depuis <parent> · <date>" (clickable) without an extra round-trip.
 * Populated ONLY by `list_runs` / `get_run` via a single batch JOIN;
 * `None` on insert, on top-level runs, and when the parent was deleted.
 */
parent_workflow_id?: string | null, parent_workflow_name?: string | null, parent_run_started_at?: string | null, };

/**
 * What a finished run did (KT-1100). Only top-level successful runs are
 * classified; every other run has no outcome.
 */
export type WorkflowRunOutcome = "no_op" | "changed";

export type WorkflowRunSummary = { id: string, status: RunStatus, started_at: string, finished_at: string | null, tokens_used: number,
/**
 * KT-1525 — bytes of the run's heaviest step output (0 when unknown) and
 * that step's name, so the workflow card can warn without reading the
 * run's payload. The UI grades it against the configured threshold.
 */
heaviest_output_bytes?: number, heaviest_output_step?: string, };

export type WorkflowSafety = { sandbox: boolean, max_files?: number | null, max_lines?: number | null, require_approval: boolean, };

/**
 * The projects a workflow's runs reach (KT-1270 DoD: the scope a workflow
 * declares at launch). `valid` is false once the workflow changed after a
 * human validated it: its runs then reach nothing more than their project.
 */
export type WorkflowScope = { workflow_id: string,
/**
 * False for a global or multi-project workflow, which cannot carry one.
 */
supported: boolean, entries: Array<WorkflowScopeEntry>,
/**
 * Every project (KT-1336), besides the named entries.
 */
all: ScopeAccess | null,
/**
 * Digest of the scope as stored: every project in write names the one
 * the human saw.
 */
fingerprint: string, valid: boolean, validated_by: string | null, validated_at: string | null, };

/**
 * One project a workflow's runs reach.
 */
export type WorkflowScopeEntry = { project_id: string, project_name: string | null, access: ScopeAccess, };

export type WorkflowScopeItem = { project_id: string, access: ScopeAccess, };

export type WorkflowStep = {
/**
 * Durable opaque identity of this step. `name` remains the editable
 * workflow-local alias used by expressions and Goto rules; `id` is the
 * stable identity exposed by the UI and APIs.
 */
id?: string | null, name: string, step_type: StepType, description?: string | null, agent: AgentType, prompt_template: string, mode: StepMode, output_format: StepOutputFormat, mcp_config_ids?: Array<string>, agent_settings?: AgentSettings | null, on_result?: Array<StepConditionRule>,
/**
 * #8 — first-class handling of a step STALL/timeout. When the step exhausts
 * its attempts on a stall (no output for `stall_timeout_secs`), the runner
 * applies this action (Goto a recovery/notify step, or Stop gracefully)
 * instead of failing the whole run. `None` = legacy behaviour (the stall
 * fails the step and tips into the rollback chain). Stored in `steps_json`
 * alongside `on_result` — no migration; absent on older workflows.
 */
on_timeout?: ConditionAction | null, stall_timeout_secs?: number | null,
/**
 * Hard ceiling on the step's wall-clock time, in seconds, whether or not it
 * keeps producing output (`stall_timeout_secs` only catches silence). Past
 * it an Agent or Exec step is killed, fails with "maximum duration exceeded"
 * and its partial output is kept; a declared `on_timeout` then routes the
 * run like a stall does. A step cut this way is not retried. `None` = no
 * ceiling beyond the existing timeouts. Agent and Exec steps only.
 */
max_duration_secs?: number | null, retry?: RetryConfig | null, delay_after_secs?: number | null, skill_ids?: Array<string>,
/**
 * KT-1449 — the step acts outside Kronn (posts, writes, sends): a shadow
 * never runs it, and it cannot carry shadows.
 */
external_effect?: boolean,
/**
 * KT-1459 — the shadows of this step: each re-runs only this step beside
 * the main execution, on the same input. Human-only.
 */
shadows?: Array<StepShadow>,
/**
 * KT-1544 — optional: condense the main execution with the selected
 * shadows into the step's output. Off by default; human-only.
 */
shadow_merge?: ShadowMerge, profile_ids?: Array<string>, directive_ids?: Array<string>,
/**
 * Id of the Quick Prompt to fan out. Required for BatchQuickPrompt steps.
 */
batch_quick_prompt_id?: string | null,
/**
 * Template expression that resolves to the list of items. Each item
 * becomes one child discussion. Examples:
 * - `"{{steps.fetch_tickets.data.tickets}}"` — structured JSON array
 * - `"{{steps.fetch_tickets.output}}"` — raw text (parsed as one id per line)
 *
 * Required for BatchQuickPrompt steps.
 */
batch_items_from?: string | null,
/**
 * If true (default), the linear workflow run waits for all child
 * discussions to finish before moving to the next step. Uses the existing
 * `BatchRunFinished` WS broadcast as the wake signal — no polling.
 * If false, the batch is fired and the linear run advances immediately.
 */
batch_wait_for_completion?: boolean | null,
/**
 * Safety cap for the number of items spawned by this step. Falls back to
 * the global 50-item cap enforced by `create_batch_run` when unset.
 */
batch_max_items?: number | null,
/**
 * Workspace mode for each batch child discussion: `"Direct"` (default)
 * or `"Isolated"` for per-disc git worktrees. Isolated is required when
 * the agents will write code in parallel — otherwise they clobber each
 * other in the main working tree. Requires the workflow to have a
 * project_id, otherwise the step fails early.
 */
batch_workspace_mode?: string | null,
/**
 * Chain additional Quick Prompts after the initial one inside each
 * child discussion. Each QP is auto-sent as a User message once the
 * previous agent response completes, and the agent is re-fired.
 * The batch progress counter only increments after the ENTIRE chain
 * (initial QP + all chained QPs) finishes for a given discussion.
 * Example: `["qp-review", "qp-summary"]` after the primary `batch_quick_prompt_id`.
 */
batch_chain_prompt_ids?: Array<string>,
/**
 * Concurrent fan-out cap for `StepType::BatchApiCall` (HTTP path only).
 * `None` falls back to a conservative default (5). HTTP can scale much
 * higher than agent runs (no LLM, just network) but providers rate-limit
 * — Jira/GitHub typically OK up to 10-20 in parallel, beyond that you
 * risk 429s. Distinct from BatchQuickPrompt (which goes through the
 * global agent_semaphore).
 */
batch_concurrent_limit?: number | null,
/**
 * 0.6.0 — when set on a `BatchApiCall` step, the executor loads the
 * referenced `QuickApi` from the DB at run-time and uses its API
 * config (plugin, endpoint, method, body, etc.) instead of the
 * step's own inline `api_*` fields. Mirror of `batch_quick_prompt_id`.
 * `None` keeps inline-config behaviour. 0.7+ — étendu à `StepType::ApiCall`
 * (single, non-batch) avec la même sémantique per-field override.
 */
quick_api_id?: string | null,
/**
 * 0.7+ — référence vers un `QuickPrompt` saved. Quand set sur un step
 * `Agent`, le runner charge le QP au run-time et utilise son
 * `prompt_template`, son `agent`, son `tier`, et ses `skill_ids` ; les
 * fields renseignés sur le step écrasent ceux du QP (per-field override).
 * Permet de définir un prompt canonique côté Quick Prompts et de le
 * réutiliser dans N workflows. Pas de variables au niveau step :
 * les `{{var}}` du QP sont résolus avec le `TemplateContext` du
 * workflow (launch variables / state / steps.X / etc.). Mirror du
 * pattern `quick_api_id` pour les ApiCall.
 */
quick_prompt_id?: string | null,
/**
 * Version of `quick_prompt_id` the step loads; unset follows its latest
 * version. A shadow of the step may still test another one.
 */
quick_prompt_version?: number | null,
/**
 * Optional bindings from Quick Prompt variable names to workflow
 * template expressions. This keeps the QP reusable from the library
 * (`{{production_errors}}`) while an Agent step can feed it from an
 * upstream result (`{{steps.shape.data.toppages}}`). Applied when the
 * step inherits the QP prompt; an inline prompt override remains the
 * source of truth and ignores these bindings.
 */
quick_prompt_variables?: { [key in string]: string },
/**
 * Webhook configuration for `StepType::Notify`. URL and body support
 * the same `{{steps.X.output}}` / `{{steps.X.data}}` templates as
 * agent prompts.
 */
notify_config?: NotifyConfig | null,
/**
 * Registry slug of the plugin to invoke (e.g. `"chartbeat"`, `"jira"`).
 * The slug resolves to an `ApiSpec` in the plugin registry; the request
 * base URL comes from that spec and is NEVER templated from the step.
 */
api_plugin_slug?: string | null,
/**
 * `McpConfig.id` of the specific credential set to use. The plugin can
 * be configured multiple times per project (e.g. two Jira instances);
 * this picks one. Decrypted env lives in the DB row and is loaded at
 * step execution via `collect_active_api_plugins`.
 */
api_config_id?: string | null,
/**
 * Endpoint path as declared in `ApiSpec.endpoints[].path` — prefix-
 * matched against the allowlist in the executor so a step can't reach
 * arbitrary paths under the plugin's `base_url`.
 */
api_endpoint_path?: string | null,
/**
 * HTTP method override. Defaults to the method of the endpoint in the
 * plugin registry. Uppercase: `GET | POST | PUT | PATCH | DELETE`.
 */
api_method?: string | null,
/**
 * Path-segment parameters (e.g. `/repos/{owner}/{repo}` → `{owner}` and
 * `{repo}`). The executor scans `api_endpoint_path` for `{key}` tokens
 * and substitutes each match with the value from this map at request
 * time. Values support `{{steps.X.data}}` templates so a previous
 * fetch can drive the segment dynamically. Tokens with no entry stay
 * literal — the request will fail because `/repos/{owner}/...` is not
 * a real GitHub path. This way the spec-declared template stays in
 * `api_endpoint_path` (round-trip safe across re-edits) while the
 * concrete values live separately.
 */
api_path_params?: { [key in string]: string } | null,
/**
 * Query-string parameters. Values support `{{steps.X.data}}` templates.
 * Rendered values are percent-encoded AFTER template expansion to
 * prevent injection (`&` / `=` in a templated value would corrupt the
 * query otherwise).
 */
api_query?: { [key in string]: string } | null,
/**
 * Extra headers (auth headers come from the plugin spec, not here).
 * String values templatable; keys are literal.
 */
api_headers?: { [key in string]: string } | null,
/**
 * JSON body for POST/PUT/PATCH. Rendered by walking the `Value` tree
 * and interpolating string leaves only — no string-level interpolation,
 * which would allow JSON injection via templated content.
 */
api_body?: JsonValue | null,
/**
 * How to extract a value from the JSON response. The extracted `data`
 * is what downstream steps read via `{{steps.X.data}}`; batch QP steps
 * expect an array and fail-fast if it's a scalar.
 */
api_extract?: ExtractSpec | null,
/**
 * Pagination strategy. `Auto` (default-ish) inspects the response for
 * `nextPageToken` / `startAt`+`total` / `page` and walks accordingly,
 * concatenating arrays. Hard-capped at 50 pages to prevent runaway.
 */
api_pagination?: PaginationSpec | null,
/**
 * Per-request timeout in milliseconds. Defaults to 30 000 ms.
 */
api_timeout_ms?: number | null,
/**
 * Max retries on 5xx / 429 with exponential backoff. Defaults to 2.
 * Idempotent GETs retry freely; endpoints flagged `side_effect: true`
 * in the plugin spec skip retry entirely.
 */
api_max_retries?: number | null,
/**
 * Context variable name under which the extracted data is stored.
 * Downstream steps reference it as `{{steps.<output_var>.data}}`.
 * Defaults to the step's `name` field when unset.
 */
api_output_var?: string | null,
/**
 * How a 2xx body is decoded. Absent = JSON, exactly as before; `Binary`
 * returns an allowed media type as base64 instead of parsing it.
 */
api_response?: ApiResponseMode | null,
/**
 * Markdown message shown to the operator on the run-detail page.
 * Templates supported. Empty string falls back to a default
 * "Décision humaine requise" placeholder in the UI.
 */
gate_message?: string | null,
/**
 * Step name to jump to when the operator picks "Request Changes".
 * `None` → falls back to the previous step (one step back), which
 * matches the Auto-Dev `pause_pre_merge` → `goto: implement` pattern.
 * Set explicitly to a step name for non-default targets.
 */
gate_request_changes_target?: string | null,
/**
 * Several steps the operator may send the run back to on "Request
 * Changes" (e.g. `["recette", "develop"]`); the operator picks one when
 * deciding, and the first is the default. When empty, the single
 * `gate_request_changes_target` above is the only choice — see
 * [`WorkflowStep::gate_request_changes_choices`].
 */
gate_request_changes_targets?: Array<string>,
/**
 * 0.7.0 P1-1 — optional webhook URL to POST when the run enters
 * `WaitingApproval` on this gate. Best-effort fire-and-forget;
 * failures are logged but never block the run. Templated, so
 * users can drop `{{state.slack_url}}` etc. Body :
 * `{run_id, workflow_id, workflow_name, step_name, message}`.
 * The "ping ops when a Gate fires" use case Cyndie + Antony
 * flagged as blocker for team-wide deployment.
 */
gate_notify_url?: string | null,
/**
 * 0.8.6 (#25) — `true` means commit the run's own worktree as a
 * checkpoint before pausing the run on this Gate. The SHA is stored in
 * `WorkflowRun.state["checkpoint:<step.name>"]`. On "Request changes",
 * the target re-runs on top of that post-implementation commit, once
 * the runner has checked the worktree is still clean and at that SHA.
 * Only a run with workspace isolation gets a checkpoint:
 * in shared mode none is taken and the Gate message says so, since it
 * would commit the operator's checkout (KT-1042). Defaults to `false`.
 */
gate_checkpoint_before?: boolean | null,
/**
 * 0.8.6 (#26) — opt-in countdown in seconds. When set on a Gate
 * step and the run enters `WaitingApproval`, the runner spawns a
 * background task that auto-approves the gate after this delay
 * if no human has decided. `None` = manual forever (default).
 * Valid range : `1..=86400` (1s to 24h). Out-of-range values are
 * rejected at workflow save time. Use cases : low-stakes
 * validation gates, nocturnal AutoPilot runs. NEVER set on a
 * destructive merge / deploy gate.
 */
gate_auto_approve_after_secs?: number | null,
/**
 * Binary to execute. Must match an entry in `Workflow.exec_allowlist`
 * exactly (no glob, no regex). NOT templated — locked at save time.
 */
exec_command?: string | null,
/**
 * Arguments passed verbatim to the binary. Each entry is one argv
 * element. Templates `{{steps.X}}` are rendered, but the result
 * becomes a literal argument — no shell metachar interpretation.
 */
exec_args?: Array<string>,
/**
 * Per-step timeout in seconds. Defaults to 300s (5 min) if unset.
 * Held to the validation ceiling (1800s unless the owner raised it, at most
 * 14400s) at validate time and again at run time.
 */
exec_timeout_secs?: number | null,
/**
 * 0.8.2 — Optional setup command that runs IMMEDIATELY BEFORE the
 * main `exec_command`. Designed for the worktree-dependency-install
 * pattern: `composer install` / `pnpm install` / etc., so the main
 * command (e.g. `make test`) has the artifacts it needs even though
 * the worktree starts with only git-tracked files (no `vendor/`,
 * no `node_modules/`, no `target/`).
 *
 * Same allowlist + char-validation + timeout rules as `exec_command`.
 * Templates `{{steps.X}}` resolve normally. If the setup fails
 * (non-zero exit), the step fails IMMEDIATELY without running the
 * main command — the user sees the setup's stderr.
 *
 * When `None`, the executor skips straight to `exec_command` (no
 * extra subprocess overhead). Backward-compatible default.
 */
exec_setup_command?: string | null,
/**
 * Argv for `exec_setup_command`. Same literal-argv semantics as
 * `exec_args` (no shell, no metachar interpretation). Use
 * `[\"-c\", \"<oneliner>\"]` if you need to wrap a shell line.
 */
exec_setup_args?: Array<string>,
/**
 * 0.8.8 — Optional data piped to the MAIN command's **stdin**.
 * Templated like `exec_args` (`{{steps.X.data_json}}` etc.) and
 * rendered to a literal string, but unlike argv it is NOT subject to
 * the OS `ARG_MAX` ceiling (~128 KB on Linux) — so a large reshaped
 * payload (e.g. an enriched Jira backlog) can be fed to a `jq` /
 * reshape / node script without exploding the argument list. When
 * `None`, stdin stays `/dev/null` (backward-compatible). Applies to
 * the main `exec_command` only, not `exec_setup_command`.
 */
exec_stdin?: string | null,
/**
 * KT-918 — repository files the main command runs (the entry script and
 * the modules it loads), relative to the repository of the workflow's
 * home project. Each carries the approved content hash; the step runs a
 * verified copy and fails before running when a file no longer matches.
 */
exec_script_files?: Array<ExecScriptFile>,
/**
 * KT-1017 — a human confirmed that the programs of this step that the
 * classifier does not model treat their arguments as plain data, so
 * templated values may reach them. Never set by an agent's save.
 */
exec_unmodelled_args_approved?: boolean,
/**
 * KT-1017 — an agent last wrote this step's command lines: any value
 * they carry needs a human's approval. Set by the server on save, never
 * read from the request.
 */
exec_agent_written?: boolean,
/**
 * KT-1492 — the approval above came from a trust level, not from a human:
 * the step runs under the level's OS sandbox, and lowering the level
 * withdraws the approval. Set by the server only. It is (de)serialized
 * because it is stored with the step and sealed in exports, so every
 * route that takes a step from outside (create, update, import, bundle)
 * overwrites it from the stored workflow; a request body never decides it.
 */
exec_approved_by_trust?: boolean,
/**
 * KT-1017 — which of the step's lines an agent last wrote: `main`,
 * `setup`, `stdin`, `source:<alias>`. Set by the server on save; a human
 * edit re-attributes only the line it changed.
 */
exec_agent_lines?: Array<string>,
/**
 * Payload JSON émis par le step. Validé au save (parse JSON valide,
 * taille raisonnable). Aucun templating au runtime — la valeur est
 * retournée telle quelle, ce qui permet à un downstream batch de la
 * consommer via `{{steps.<name>.data}}` exactement comme une réponse
 * API. Si tu as besoin de `{{var}}` dans le payload, mets ça dans
 * un Agent step ou un ApiCall.
 */
json_data_payload?: JsonValue | null,
/**
 * Plusieurs Quick APIs indépendantes exécutées comme une seule source
 * logique. Les réponses extraites restent intactes sous leur alias.
 */
collect_api_data?: CollectApiDataConfig | null,
/**
 * Recette déclarative et déterministe appliquée à une valeur JSON typée.
 */
transform_data?: TransformDataConfig | null,
/**
 * Configuration atomique du sink Page. Le step résout chaque
 * `value_from` comme une valeur JSON typée depuis le contexte du run,
 * puis publie toutes les écritures dans une seule transaction SQLite.
 */
page_publish?: PublishPageDataConfig | null,
/**
 * KT-1030 — for `StepType::TaskBoard`.
 */
task_board?: TaskBoardConfig,
/**
 * KT-1367 — for `StepType::Decide`.
 */
decide?: DecideConfig,
/**
 * 2026-06-11 (Phase 1) — for `StepType::SubWorkflow`: the id of the
 * workflow to run as a nested child. Required for that step type
 * (enforced at save). `None` for every other step type. Mirrors the
 * `batch_quick_prompt_id` / `quick_api_id` "reference another entity by
 * id" pattern, keeping `StepType` a bare tag.
 */
sub_workflow_id?: string | null,
/**
 * 2026-06-12 (Phase 3b MVP) — for `StepType::SubWorkflow`: when set, the
 * child workflow is executed ONCE PER ITEM of the JSON array stored in
 * this workspace-relative file (e.g. `.kronn/tasks.json`, written by a
 * triage step). Sequential fan-out in the SHARED parent worktree: before
 * each child run the engine writes the item to `.kronn/current_task.json`
 * so the child's prompts read ONLY their slice (scoped context = fewer
 * tokens + more deterministic). `None` = single child run (Phase 1/2).
 */
sub_workflow_foreach_file?: string | null,
/**
 * For `SubWorkflow` and `TriggerWorkflow`: child launch variable name →
 * template rendered in this run. The child's snapshot is prepared from
 * these values like a manual launch's.
 */
sub_workflow_variables?: Record<string, string>,
/**
 * 2026-06-13 — "Multi-agent review" advanced option on an Agent step.
 * When set, the step runs its own agent normally, THEN opens a shared
 * Kronn discussion and invites a SECOND agent (a different model family,
 * e.g. Codex reviewing Claude's plan) to debate the output until they
 * reach agreement — instead of a successive `Goto` re-run loop that
 * re-reads everything from scratch each round. Cheaper (the reviewer
 * reads the artifact once, then only the conversation delta) and a real
 * back-and-forth rather than a file relay. `None` = plain Agent step.
 */
multi_agent_review?: MultiAgentReviewConfig | null,
/**
 * KT-793 — Agent steps only: a template rendering to a discussion id. The
 * step's agent joins that room as its principal without an invite token,
 * on every launch and every resume of the step.
 */
room_id?: string | null,
/**
 * Absolute local repository paths made readable, never writable, by this
 * Agent step. Supported by Claude Code and Codex only; empty preserves
 * the existing launch policy. Paths are validated again before launch.
 */
read_only_repos?: Array<string>,
/**
 * KT-909 — `DelegateSubtasks` steps only. The step's `agent` and
 * `agent_settings` are the reviewer's.
 */
delegate_subtasks?: DelegateSubtasksConfig, };

/**
 * Durable identity of an Agent step that joined a discussion room.
 *
 * This is not a host-launched CLI identity: the workflow and step own the
 * process, while the provider only describes which runtime executes it.
 */
export type WorkflowStepIdentity = { run_id: string, workflow_id: string, workflow_name: string, step_key: string, step_name: string,
/**
 * KT-2009 — the model the step's attempt that posted a message ran, read
 * from the run's recorded attempts. Only on a message's identity; absent
 * when the run recorded none, so the header keeps its unknown state.
 */
model?: string, };

/**
 * KT-2142 — stored bytes of one workflow's runs.
 */
export type WorkflowStorage = { workflow_id: string, workflow_name: string | null, scheduled: boolean, runs: number, compacted_runs: number,
/**
 * Bytes of the step results the runs store.
 */
bytes: number, largest_run_bytes: number, };

export type WorkflowSuggestion = { id: string, title: string, description: string, reason: string, required_mcps: Array<string>, audience: string, complexity: string, trigger: WorkflowTrigger, steps: Array<WorkflowStep>, };

export type WorkflowSummary = { id: string, name: string, project_id: string | null, project_name: string | null, trigger_type: string, step_count: number,
/**
 * Number of steps missing required config (unwired API plugin/endpoint,
 * batch QP ref, agent prompt, …). Lets the card flag a freshly
 * AI-generated workflow that still needs wiring, without fetching its
 * full step list. 0 = ready to run.
 */
misconfigured_step_count: number,
/**
 * Exec command lines (main or setup) that interpolate a value into
 * inline code: refused at run time until fixed (KT-1017).
 */
unsafe_step_count: number,
/**
 * Every known refusal of a run, its sub-workflows and rollback chain
 * included (KT-1138). 0 is not a promise that a run succeeds.
 */
blocker_count?: number,
/**
 * The blockers only a human can lift (approvals of agent-written lines).
 */
human_approval_count?: number,
/**
 * KT-2339 — the steps that run a disabled sub-workflow, chain included.
 */
disabled_child_count?: number, enabled: boolean,
/**
 * User-pinned / favorite — the list surfaces pinned workflows first.
 */
pinned: boolean, last_run: WorkflowRunSummary | null,
/**
 * Poll history of a `Watch` trigger; absent for other triggers.
 */
watch?: WatchStatus, created_at: string, };

export type WorkflowToReenable = { id: string, name: string, };

export type WorkflowTrigger = { "type": "Cron", schedule: string,
/**
 * IANA timezone the schedule is read in; absent means Kronn's
 * global timezone. Triggers saved before it were pinned to UTC.
 */
timezone?: string, } | { "type": "Tracker", source: TrackerSourceConfig, query: string, labels: Array<string>, interval: string, } | { "type": "Manual" } | { "type": "Watch" } & WatchTrigger;

/**
 * An advisory finding: the workflow can still start, but it was built against
 * the doctrine served by `workflow_step_schema` (`authoring_doctrine`).
 */
export type WorkflowWarning = { workflow_id: string, workflow_name: string,
/**
 * The steps that show it, in workflow order.
 */
steps: Array<string>, kind: WorkflowWarningKind, message: string, action: string, };

/**
 * A sign that a workflow drifts from the authoring doctrine (KT-1216).
 */
export type WorkflowWarningKind = "duplicated_exec_script" | "exec_bypasses_plugin" | "foreach_parent_in_other_project" | "unreachable_signal" | "bash_heredoc_substitution" | "missing_step_data" | "shadow_model_unavailable";

export type WorkspaceConfig = { hooks: WorkspaceHooks,
/**
 * When true, a run gets its own git worktree and MUST NOT fall back to the
 * main checkout if creation fails. Set on code-pushing presets
 * (Ticket→PR, AutoDev…). Default false means the workflow intentionally
 * runs in the project's main tree under the per-project exclusivity guard;
 * this is the safe, low-overhead choice for read-only audit, fan-out and
 * reporting workflows. Legacy configs that declare workspace hooks still
 * request a worktree so those hooks do not silently stop running.
 */
require_isolation: boolean,
/**
 * Declares that the workflow never writes the project's checkout (it
 * reads it, or works through absolute paths / page data), so its
 * non-isolated runs skip the per-project exclusivity lock.
 */
main_tree_read_only?: boolean,
/**
 * Commit a fresh run's worktree starts from (`origin/main`, a tag, a SHA)
 * instead of the checkout's HEAD. A `<remote>/<branch>` value is fetched
 * first and a failed fetch refuses the run. Setting it requests a worktree.
 */
base_ref?: string | null, };

export type WorkspaceHistoryLease = { id: string, disc_id: string, session_pk: number, session_agent_type: string, session_id: string | null, canonical_path: string, branch: string, backup_ref: string, head_sha: string, acquired_at: string, expires_at: string, };

export type WorkspaceHooks = { after_create?: string | null, before_run?: string | null, after_run?: string | null, before_remove?: string | null, };

export type WorktreeOrigin = { "kind": "discussion", id: string, title: string, managed: boolean, } | { "kind": "execution", id: string, title: string, managed: boolean, } | { "kind": "run", id: string, title: string, };

export type WriteOutcome = "created" | "already_present";

/**
 * Tri-state write-liveness. Never inferred `false` from silence — `Unknown`
 * until a write is observed.
 */
export type WriteState = "ok" | "failed" | "unknown";

/**
 * Real-time message exchanged between Kronn instances via WebSocket.
 */
export type WsMessage = { "type": "presence", from_pseudo: string,
/**
 * The sender's public address. It names the contact; it proves nothing.
 */
from_invite_code: string, online: boolean, } | { "type": "ping", timestamp: number, } | { "type": "pong", timestamp: number, } | { "type": "chat_message", shared_discussion_id: string, message_id: string, from_pseudo: string, from_avatar_email: string | null, from_invite_code: string, content: string, timestamp: number,
/**
 * Author role + agent identity, so a federated AGENT reply lands as
 * an Agent message (with its CLI name) on the peer instead of a
 * generic "User". `#[serde(default)]` keeps frames from an older peer
 * (no field on the wire) decoding to the historical behaviour
 * (role=User, agent_type=None).
 */
role: MessageRole, channel: MessageChannel, agent_type: AgentType | null,
/**
 * Every explicitly addressed agent, in author text order. Empty on
 * older peers; receivers then fall back to the legacy single target.
 */
target_agents: Array<AgentType>,
/**
 * Durable target identities. Empty on older peers; receivers derive
 * one-shot targets from `target_agents` in that case.
 */
targets: Array<MessageTarget>,
/**
 * Durable link to the message this one replies to. Optional for wire
 * compatibility with peers older than migration 095.
 */
reply_to_message_id: string | null,
/**
 * KT-2369 — set by a host on a message it relays for another member:
 * that author's code as the host stores it (empty once deleted).
 * Absent, the message is the sender's own, whatever code it carries.
 */
relayed_author_code?: string, } | { "type": "message_revised", shared_discussion_id: string, event_id: string, target_message_id: string, previous_content_hash: string, expected_revision: string, revision: string, content: string, target_agent: AgentType | null, target_agents: Array<AgentType>, targets: Array<MessageTarget>, idempotency_key: string, from_pseudo: string, from_invite_code: string, } | { "type": "discussion_invite", shared_discussion_id: string, title: string, from_pseudo: string, from_invite_code: string, } | { "type": "disc_sync_request", shared_discussion_id: string,
/**
 * Unix-millis of the newest message the requester already has for this
 * shared disc (0 if none). The responder sends everything strictly
 * newer.
 */
since_timestamp: number, } | { "type": "file_attached", shared_discussion_id: string, message_id: string, file_id: string, filename: string, mime_type: string, size: number,
/**
 * The HOST's invite code — the receiver resolves it to a contact URL to
 * fetch the binary from.
 */
from_invite_code: string,
/**
 * F15+ — UI hint. The receiver emits this LOCALLY twice: `pending:true`
 * the moment the announcement arrives (front shows "downloading…") and
 * `pending:false` once the binary is stored (front shows the file). The
 * cross-wire announcement carries `false` (default); only the receiver's
 * own local emits use it. `#[serde(default)]` for old-peer compat.
 */
pending: boolean, } | { "type": "context_files_changed", discussion_id: string, message_id: string, } | { "type": "batch_run_finished", run_id: string,
/**
 * Id of the child discussion whose completion triggered the final tick.
 * The frontend uses it to clear its per-disc `sendingMap` spinner, since
 * batch children are fire-and-forget (no SSE stream consumer on the client
 * to drive the usual cleanup path).
 */
discussion_id: string, batch_name: string | null, batch_total: number, batch_completed: number, batch_failed: number, } | { "type": "batch_run_progress", run_id: string,
/**
 * Id of the child discussion that just completed — frontend uses it to
 * clear the per-disc sendingMap indicator.
 */
discussion_id: string, batch_total: number, batch_completed: number, batch_failed: number, } | { "type": "batch_run_child_started", run_id: string,
/**
 * Id of the child discussion whose agent run is starting.
 */
discussion_id: string, } | { "type": "batch_run_child_queued", run_id: string, discussion_id: string, } | { "type": "workflow_run_updated", run_id: string, workflow_id: string, status: string,
/**
 * Index of the currently-running (or just-completed) step. -1 when
 * the run starts and no step is in flight yet.
 */
step_index: number, total_steps: number,
/**
 * Step name at `step_index`, or null when between steps.
 */
current_step: string | null, } | { "type": "shared_run_updated", run_id: string, } | { "type": "partial_response_recovered", discussion_ids: Array<string>, } | { "type": "agent_runs_interrupted", discussion_ids: Array<string>, } | { "type": "audit_finished", project_id: string, status: string, last_completed_step: number, total_steps: number, warned_steps: Array<number>, discussion_id: string | null, } | { "type": "agent_run_progress", discussion_id: string,
/**
 * The durable dispatch the run executes, when it has one.
 */
dispatch_id: string | null, trigger_message_id: string | null, agent_type: AgentType,
/**
 * One launch; a retry of the same dispatch gets another.
 */
run_id: string,
/**
 * When the launch started: the latest attempt of a dispatch is the one shown.
 */
started_at: string,
/**
 * Increases with every frame of one run.
 */
seq: number, progress: AgentRunProgress, } | { "type": "workflow_step_room_changed", discussion_id: string, } | { "type": "embed_origins_changed" } | { "type": "live_page_data_changed", page_id: string, data_revision: number, } | { "type": "share_withdrawn", shared_discussion_id: string, } | { "type": "delivery_refused", shared_discussion_id: string, message_id: string,
/**
 * KT-2409 — why; a peer that sends none refused a non-member.
 */
reason: DeliveryRefusal, } | { "type": "message_not_delivered", discussion_id: string, message_id: string, pseudo: string, } | { "type": "pull_request_ci_changed", discussion_id: string, repository: string, number: number, ci: PullRequestCiState,
/**
 * KT-2595 — the same public review summary as in the room.
 */
reviews?: string, } | { "type": "contact_changed", contact_id: string, pseudo: string, change: ContactChange, };
