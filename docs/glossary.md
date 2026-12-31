# Glossary — Project terminology

Project-specific terms. For deep dives, follow the linked `docs/architecture/` files.

The words the **UI** uses for these concepts, per locale (one term each, the
French « vous », plurals), are in `frontend/src/lib/i18n/glossary.json`; see
[conventions/ui-text.md](conventions/ui-text.md).

---

## Architecture / stack

**AppState** — Axum shared state holding `db: Arc<Database>`, `config: Arc<RwLock<AppConfig>>`, `agent_semaphore: Arc<Semaphore>`, and `workflow_engine: Arc<WorkflowEngine>`. See `backend/src/lib.rs`.

**Gateway** — nginx reverse proxy (Docker service) routing `/api/*` to backend and `/*` to frontend. Port 3456.

**SSE (Server-Sent Events)** — Streaming protocol used for agent responses and workflow run updates. Events: `chunk`, `done`, `error`, `system`, `round`, `agent_start`, `agent_done`.

**Type bridge / typegen** — `ts-rs` crate auto-generates TypeScript types from Rust `#[derive(TS)]` models. Run `make typegen`.

**Database** — `Database` struct in `backend/src/db/mod.rs`. Wraps `Mutex<Connection>` for SQLite access. Uses `with_conn()` async accessor. Data persisted in `kronn.db` with WAL mode and foreign keys enabled.

**Migration** — Versioned SQL schema evolution in `backend/src/db/migrations.rs`. SQL files in `backend/src/db/sql/` (e.g., `001_initial.sql`, `002_mcp_redesign.sql`). Run before Mutex wrap to avoid async runtime issues.

**Encryption** — AES-256-GCM encryption for MCP secrets (env vars). Key derived from `encryption_secret` in config.toml via `core/crypto.rs`.

**DbInfo** — Response from `GET /api/config/db-info`: database file size and record counts per table.

**DbExport** — Full JSON dump of all database tables, in the archive retrieved via `GET /api/config/export` and restored via `POST /api/config/import`.

**ServerConfig** — Backend server configuration: `host`, `port`, `domain` (for CORS), `auth_token` (opt-in Bearer auth), `auth_enabled` (distinguishes user-set from auto-generated token), `max_concurrent_agents` (aggregate local-agent pool, 1–20, default 5), `agent_stall_timeout` (1–60 min, default 5).

**ServerConfigPublic** — Public view of ServerConfig returned by `GET /api/config/server`: `host`, `port`, `domain`, `max_concurrent_agents`, `auth_enabled`. Excludes `auth_token` for security.

**auth_enabled** — Boolean flag on `ServerConfig`. When `true`, the auth token was explicitly enabled by the user from the Settings UI. Prevents legacy auto-generated tokens from blocking access after upgrade.

**Agent semaphore** — `tokio::sync::Semaphore` in `AppState` limiting work performed on the Kronn host. A normal discussion run acquires it only for a CLI or Ollama; LiteLLM and NVIDIA bypass it. Durable dispatch admission separately enforces the same aggregate local limit plus a per-family limit. Size configurable via `max_concurrent_agents`.

**full_access** — Boolean field on `AgentConfig` (persisted in config.toml). When true, agent runner adds `--dangerously-skip-permissions` (Claude), `--sandbox=danger-full-access` (Codex), `--yolo` (Gemini) or `--allow-all-tools` (Copilot) to CLI invocations; task workers never get them. Kronn's own `kronn-internal` tools are allowed with or without it (KT-953). Controlled via `GET/POST /api/config/agent-access`.

## Domain concepts

**Project** — A registered git repository managed by Kronn. Has MCPs, workflows, and AI config detection.

**Discussion** — A chat conversation with one or more AI agents, optionally tied to a project (`project_id: Option<String>`). Supports single-agent and multi-agent (orchestration) modes. Global discussions (no project) appear under "Général" in the sidebar. Can be "Direct" (works on project root) or "Isolated" (dedicated git worktree).

**Worktree (discussion)** — Git worktree created in `<repo>/.kronn-worktrees/<project>--<slug>` for Isolated discussions. Gives the agent its own branch (`kronn/<slug>`) without affecting the main working tree. Can be **locked** (worktree exists, branch reserved) or **unlocked** (worktree removed, branch free for user checkout/testing). Auto re-locked when the user resumes the conversation. Managed by `core/worktree.rs`, endpoints `POST /discussions/:id/worktree-unlock` and `worktree-lock`.

**Agent switch** — Changing the primary agent (`Discussion.agent`) mid-conversation. Invalidates `summary_cache`, inserts a prompt for the new agent to summarize and continue, and auto-triggers a run. UI: clickable agent name in chat header → dropdown of installed agents.

**User Identity** — Config in `[server]`: `pseudo` (display name) and `avatar_email` (Gravatar, decoupled from git). Messages store `author_pseudo` and `author_avatar_email` (migration 021). UI: Settings card + avatar in user message bubbles. Gravatar uses SHA-256 hash; the backend fetches the image (`GET /api/gravatar/{hash}`), so an offline browser shows the initials without a failed load.

**Contact** — Another Kronn instance (peer) in the `contacts` table (migration 022): `pseudo`, `avatar_email`, `kronn_url`, `invite_code`, `status` (`accepted`; `requested` = an unknown peer presented this code, never dialled until the operator pairs it; `needs_repair` = its pairing must be redone; `refused`). Federation runs only with `server.p2p_enabled` (Settings > Identity, off by default), and both sides need 0.15.4 or later. A contact is paired with a one-time pairing code (`kronn:pseudo@host:port#secret`, or `kronns:` behind a declared TLS proxy) and authenticated by per-contact secrets in a nonce-bound handshake; the invite code alone is only an address. API: `GET/POST /api/contacts`, `POST /api/contacts/pairing-offer`, `POST /api/contacts/pair`, `DELETE /api/contacts/{id}`, `GET /api/contacts/{id}/ping`, `GET /api/contacts/former-rooms`, `POST /api/contacts/{id}/give-back`, `GET /api/contacts/invite-code`. See [P2P contact pairing](architecture/p2p-contact-pairing.md) and the [guide](guides/contacts-and-shared-discussions.md).

**is_docker()** — Runtime helper in `core/env.rs`. Returns true when `KRONN_DATA_DIR` env var is set (Docker container). Used to skip Docker-specific logic (chown, safe.directory) in native desktop mode.

**CopyableBlock** — React component wrapping `<table>` and `<pre>` blocks in markdown with a copy-to-clipboard button. Extracts plain text (TSV for tables). Part of `MarkdownContent` in `DiscussionsPage.tsx`.

**Vibe runner** — `backend/scripts/vibe-runner.py` — Python wrapper that calls Vibe's `run_programmatic()` SDK directly, bypassing the CLI (which hangs due to stdin blocking). Falls back to direct Mistral API streaming if vibe is not installed. See `backend/src/agents/runner.rs`.

**Orchestration** — Multi-agent debate: multiple agents discuss in configurable rounds (1–3, default 2 in UI). Primary agent speaks last and synthesizes. Round count configurable from the debate popover.

**MCP (Model Context Protocol)** — Standardized protocol for giving AI agents access to tools/data. Kronn uses a 3-tier model: servers → configs → project linkages.

**McpServer** — A known MCP server type (e.g. "GitHub"). Has id, name, description, transport, and source (Registry, Detected, Manual). Stored in `mcp_servers` table.

**McpConfig** — A configured instance of an MCP server with encrypted env vars, label, and optional args override. One server can have multiple configs (e.g. two GitHub configs with different tokens). Stored in `mcp_configs` table.

**McpConfigDisplay** — Read-only projection of McpConfig with masked secrets, server name, and linked project names. Used in API responses.

**McpDefinition** — A template MCP from the built-in registry (name, transport, env_keys, tags, token_url, token_help). 48 official servers grouped by category (Git & Code, Databases, Cloud & Infra, CDN & Edge, Search & Web, Analytics & Monitoring, Communication, Project Management, Design, Knowledge & Docs, Payments, SEO, Files, Email). `token_url` links to the provider's token generation page; `token_help` provides a short description.

**McpInstance** — Legacy type kept for backward compatibility in the Project struct.

**Config hash** — FNV-1a hash of (transport + args + env values) used to deduplicate identical MCP configs.

**MCP disk sync** — When project-MCP linkages or config values change, Kronn writes agent-specific config files: `.mcp.json` (Claude Code, per-project), `.vibe/config.toml` (Vibe, per-project), `~/.codex/config.toml` (Codex, global). Ensures files are in `.gitignore`. Key naming: single config → `server.name.to_lowercase()`, multiple configs → `config.label`. Codex keys are slugified (`^[a-zA-Z0-9_-]+$`). Codex only gets stdio MCPs (SSE/streamable skipped). Codex global config preserves non-MCP settings.

**host_sync (HostSyncMode)** — 0.6.0 — `mcp_configs.host_sync` column controlling whether a Kronn-managed MCP is also written into the user's local CLI config files (`~/.claude.json`, `~/.gemini/settings.json`, `~/.codex/config.toml`, `~/.copilot/mcp-config.json`). Values: `None` (Kronn-only) | `GlobalOnly` (canonical "synced to host") | `MirrorAll` (legacy — collapsed to `is_global=true + host_sync='GlobalOnly'` by migration 038, still accepted as a defensive read fallback).

**`_kronn` marker** — 0.6.0 — JSON object Kronn embeds inside every entry it writes to a host CLI config file: `{ "managed": true, "config_id": "<uuid>" }`. Lets Kronn distinguish entries it owns (and may rewrite/delete) from entries the user added manually (preserved verbatim across syncs). The orphan-cleanup pass walks the whole tree and removes entries whose `config_id` no longer exists in `mcp_configs`. Survives reformatting (more reliable than the hash fallback for ownership detection).

**Claude scope-aware routing** — 0.6.0 — `sync_claude_global_config` chooses where to write each Kronn-managed entry based on the config's Kronn scope: `is_global=true` → top-level `mcpServers` (Claude scope `user`); `is_global=false + project_ids=[…]` → `projects[<host-path>].mcpServers` for each project (Claude scope `local`). Other CLIs (Gemini, Codex, Copilot) have no native per-project scope in their config files, so they're always top-level — surfaced as an asymmetry hint in the UI's `HostSyncPreview`.

**HostScope (host MCP discovery)** — 0.6.0 — Enum returned by `host_mcp_discovery::scan_all_host_mcps`: `ClaudeUser` (~/.claude.json top-level), `ClaudeLocal { project_path }` (~/.claude.json projects[…]), `Gemini`, `Codex`, `Copilot`. Used to disambiguate the same MCP name in multiple Claude scopes during inbound discovery + adopt.

**KronnOwnership** — 0.6.0 — Discovery classification: `NotManaged` (entry the user configured manually outside Kronn — preserved on sync), `ManagedByMarker(config_id)` (entry has the `_kronn` marker pointing at a known config), `ManagedByHash(config_id)` (entry's hash matches an existing `mcp_configs.config_hash` — fallback for entries written by older Kronn versions before the marker existed).

**MCP context file** — Per-project instructions for AI agents using a specific MCP. Stored at `docs/operations/mcp-servers/<slug>.md`. Auto-created with default template on first sync; customized files are injected into agent system prompts. Managed via `McpPage.tsx` context editor modal.

**MCP injection** — `read_all_mcp_contexts()` in `core/mcp_scanner.rs` reads `.mcp.json` and MCP context files, then generates a prompt section listing all available MCP servers. Injected into agent prompts for workflow steps and discussions so agents use `mcp__<server>__<tool>` tools instead of Bash workarounds.

**customized_contexts** — `Vec<String>` of `"slug:projectId"` pairs in `McpOverview` where the context file has been customized (not default template). Used by frontend to color FileText icons.

**AgentType** — Enum: `ClaudeCode`, `Codex`, `OpenCode`, `Vibe`, `GeminiCli`, `Kiro`, `CopilotCli`, `Ollama`, `LiteLlm`, `Nvidia`, `Custom`. Determines which CLI/HTTP runtime to spawn. `DeepSeek` planned. Kiro uses `--trust-all-tools` (mandatory in `--no-interactive` mode, but not passed to a task worker) and `--wrap never` for clean output. `[src: file: backend/src/models/setup.rs:2519-2559#AgentType]` `[src: file: backend/src/agents/runner.rs:16577-16586#Kiro]`

**scan_depth** — Configurable depth for git repository scanning (2–10, default 4). Stored in `ScanConfig.scan_depth` in config.toml. Adjustable via UI slider in Config page. API: `GET/POST /api/config/scan-depth`.

**disabled_agents** — `Vec<AgentType>` in `AppConfig` (persisted in config.toml). Agents in this list are installed but inactive (toggled off). Controlled via `POST /api/agents/toggle`.

**UILocale** — Frontend UI language type: `'fr' | 'en' | 'es'`. Stored in `localStorage` under `kronn:ui-locale`. Default: `fr`. Separate from backend agent output language.

**useT()** — React hook from `I18nContext.tsx`. Returns `t(key, ...args)` function for translating UI strings using the current locale.

**DetectedRepo** — A git repository found by the scanner in configured scan paths.

**AiConfigStatus** — Detection of existing AI config files in a project (CLAUDE.md, .cursor/, .ai/, etc.).

**AiAuditStatus** — Enum: `NoTemplate`, `TemplateInstalled`, `Audited`, `Validated`. Computed from filesystem state (not stored in DB). Detected by `scanner::detect_audit_status()`.

**ai_todo_count** — Number of `<!-- TODO -->` markers remaining in `docs/*.md` files. Computed on-the-fly by `scanner::count_ai_todos()`, exposed on `Project` struct.

**Bootstrap prompt** — Block injected into `docs/AGENTS.md` between `KRONN:BOOTSTRAP:START` and `KRONN:BOOTSTRAP:END` markers. Instructs AI agents to analyze the repo and fill the `docs/` skeleton. Removed before running the automated audit.

**Project Bootstrap** — Feature to create a new project from scratch via `POST /api/projects/bootstrap`. Creates directory, runs `git init`, installs AI template, and creates a bootstrap discussion with architect + product-owner profiles. The bootstrap prompt guides through Vision → Architecture → Structure → MVP → Action Plan. Parent directory resolved from existing projects' common parent path or `KRONN_REPOS_DIR` env var.

**BootstrapProjectRequest** — `{ name: string, description: string, agent: AgentType }`. Name is sanitized to kebab-case for the directory name.

**BootstrapProjectResponse** — `{ project_id: string, discussion_id: string }`. Frontend uses `discussion_id` to auto-navigate and trigger the agent.

**find_common_parent** — Internal function in `projects.rs` that computes the common parent directory of all existing projects in DB. Used by bootstrap to determine where to create new project directories. E.g., `/home/user/Repos/A` + `/home/user/Repos/B` → `/home/user/Repos`.

**Skill version history** — Every change to a custom skill adds a full copy of its file under `skills/.versions/<slug>/<n>.md`. The catalog scan reads only `skills/*.md`, so these copies are never listed as skills. A save that changes nothing adds no version, and a skill saved before histories existed gets its current file as v1. The skill page shows the timeline, a diff between neighbouring versions, and a restore, which is recorded as a new version. An agent reads the history where the skill is in reach and writes a new version with `skill_update` (a project's custom skill, never a builtin); restoring a version and deleting a skill stay human (not in the bridge allowlist). Built-in skills have no history (KT-1434, `core/skill_versions.rs`).

**Pinned skill version** — `custom-x@N` in a step's, a Quick Prompt's or a discussion's `skill_ids` loads version N of `custom-x` from its history instead of the latest file (`core/skill_versions.rs` `split_pin`, `pinned_skill`; resolved by `core::skills::get_skill` and `get_skills_by_ids`, so the run pins freeze it too). A missing version is refused at save (`validate_pins`). Only custom skills can be pinned (KT-1447).

**Pinned Quick Prompt version** — `quick_prompt_version: N` on an Agent step with `quick_prompt_id` loads version N of that Quick Prompt (its saved template, variables, skills, profiles, directives, agent and tier) instead of the latest (`workflows/quick_prompt_hydrate.rs` `apply_version`); unset, the step follows the latest. A step shadow's chosen version wins over it in the shadow, promotion sets it, and an import drops it.

**Step shadow** — One entry of a step's `shadows` (`models::StepShadow`, KT-1459): the step re-runs beside its main execution, once per enabled shadow, on exactly the input the main step receives (same rendered prompt context, previous outputs and variables; `workflows/shadow.rs` `start_for_step`, started from the Agent arm of the runner). A shadow has an `id` (slug, unique in the step), `label`, `enabled`, `project_ids`, `sample_every` (one run in N), and what it changes: `agent` (agent / model / connection / effort), `prompt` (another Quick Prompt, a version of it, or an inline text), `skills` (a replacement such as `custom-x@3`, or `""` to drop it), `quick_prompt_versions`, and a `budget` (tokens, duration, cost). One that changes nothing is *identical* to its step and measures its determinism. Only the main output continues the workflow; a shadow never runs an `external_effect` step or a Gate (only an Agent step may carry shadows), and its failure, stall or budget overrun never fails or delays the main step. What each execution loaded and produced is stored in `step_shadow_runs`; the run view compares them (`GET /api/workflows/{id}/runs/{run_id}/step-shadows`). Shadows live in `workflows.shadow_json`, by step id, and are human-only. A step may also carry a `shadow_merge` (KT-1544, stored beside its shadows) that condenses the main execution with the shadows it selects into the step's output: see *Shadow merge*. The former workflow-level `shadow` (and its lanes) became one shadow on each Agent step (migration 296). Guide: [shadow runs](guides/shadow-runs.md).

**Shadow merge** — The optional `shadow_merge` of a step (`models::ShadowMerge`, KT-1544; `workflows/shadow_merge.rs` `merge_step`, called from the Agent arm of the runner once the main execution succeeded). Off by default. `shadows` selects which shadows merge with the main execution (empty = all), `timeout_secs` bounds the wait, `agent` is the condense pass's agent (default: the step's own). The merge waits for the selected shadows (`step_shadows` rows planned before the main step starts), goes on with those that finished and records the missing ones; a condense pass dedups their points, verifies each against the code and writes a provenance block (kept / duplicate / dropped as unverified, per execution). A point it cannot verify is never published: a breach of that contract (a shadow-only point kept unverified, a dropped point still in the result, no valid provenance) leaves the main output as the step's output. On success the merged result replaces the step's output and signals; the main execution's own output stays in its `step_shadow_runs` row. Stored in `step_shadow_merges` (migration 299), returned as `merge` by the step-shadows endpoint. Human-only, like shadows. Guide: [shadow runs](guides/shadow-runs.md).
**Shadow run** — A run recorded by the former workflow-level shadow (KT-1449): its `trigger_context` carries `__variant__` (`shadow`) and `__shadow_of__`. No new run takes it; it stays listed, skips every `external_effect` step and Gate if it is resumed, and sends no failure notification. `{{run.variant}}` is `normal` for every other run: a step shadow re-runs one step inside the main run, it is not a run of its own. See *Step shadow*.

**Artifact** — A sandboxed, versioned HTML report fed by workflow datasets, listed in the Artifacts tab; formerly « Live Page ». The one public name in the UI, tool descriptions, notices and docs (KT-2143; `lint:terms` reports « Live Page » in a locale). Internally `live_page` (tables and columns `live_page_*`), tools `page_*`, routes `/api/pages` and `/standalone/pages`, step `PublishPageData`. Not to be confused with a workflow step's artifacts (`artifacts_read_only_dirs`) or CI artifacts.

**Artifact resources** — `GET /api/pages/{id}/resources` (`db::live_pages::list_live_page_resources`) lists the Quick Prompts and skills of the workflows behind an Artifact: those publishing to it, those its `kronn-action` blocks launch, and their sub-workflows. Each use is one step: it carries what the step's normal execution loads and what each enabled shadow of that step loads instead (`shadows`). The panel also creates, edits and removes the step's shadows through the workflow's update route. `POST /api/workflows/{id}/shadow/promote` (`workflows::shadow::promote`, human-only, with the `step` and the `shadow` that tested it) hands the tested version to that step and drops the shadow's override. Shown as the Artifact's « Resources » panel (KT-1450).

**Bundled skill** — A custom skill carried by a workflow export (v4) or an Artifact bundle (v2): its file without the project scope, its name, newest version and sha256. On import each one is reused when a visible local custom skill has the same hash, created when absent, or shown as a conflict when a local skill has the same name and other content; the importer then picks `create_copy` (default, named `<name> (2)`) or `use_existing`. Created skills belong to the import's project, or to none. Built-in and repository skills stay references (KT-1446, `core/skill_bundle.rs`).

**Skill auto-detection** — During AI audit (between Phase 2 and Phase 3), `detect_project_skills()` scans project filesystem for config files (Cargo.toml → rust, tsconfig.json → typescript, go.mod → go, etc.) and saves detected skills to DB. Covers languages (rust, typescript, python, go, php), domain (devops, database, security), and business (web-performance, seo).

**Validation discussion** — Discussion with title "Validation audit AI" created from the project page. Uses a locked (read-only) prompt. The AI asks questions about ambiguities, updates `docs/` files after each answer. Detected by matching `title === 'Validation audit AI'` + `project_id`.

**KRONN:VALIDATED marker** — HTML comment `<!-- KRONN:VALIDATED:YYYY-MM-DD -->` injected at the end of `docs/AGENTS.md` when audit is marked as validated.

## Workflows

**Workflow** — Unified automation unit: `Trigger → Steps`. Replaces the old scheduled tasks concept. Created via the dashboard wizard and portable through Kronn's versioned JSON export/import envelope. `WORKFLOW.md` import is not implemented. Post-step operations (create PR, comment issue, etc.) are handled by agents using the tools available within steps.

**Workflow ref** — A name a workflow gives to one Kronn object (`refs.<name>` → `{kind, id}`, kind page, workflow, quick_prompt, quick_api, quick_exec or skill). Steps render it as `{{refs.<name>}}`, accepted even in an interpreter's inline code since the id is checked against `[A-Za-z0-9][A-Za-z0-9_-]*` at save and again before rendering; Exec steps also get `KRONN_REF_<NAME>`. Saving checks that the object exists and is global or in the workflow's project; exports carry the objects and imports remap each ref, refusing a file that lacks one (KT-1448, `workflows/refs.rs`).

In the workflow editor, **Named references** suggests objects whose IDs appear in prompts, scripts or JSON data. Review the proposed environment variables, add the references together and save. This leaves literal IDs in place. Even a reference that no template reads reaches Exec steps through their environment, so an agent changing the references of an enabled workflow still pauses it for human review.

**WorkflowTrigger** — What starts a workflow run. Four types:
- **Cron** — time-based schedule. 1 tick = 1 run, always same prompt.
- **Tracker** — polls an issue tracker API at intervals. Each new matching issue = 1 run with issue context injected. Pull-based (polling, not webhooks).
- **Manual** — triggered from dashboard or CLI on demand.
- **Watch** — polls an API source through the broker at intervals and creates a run only when the source changed (304 / ETag / body or JSONPath fingerprint). A poll creates no run.

Cron and Watch take an optional IANA `timezone`; without one they follow Kronn's global timezone (Settings, default the machine's zone, UTC fallback). Triggers saved before 0.15.0 were pinned to `UTC` on upgrade. A local time the spring DST change skips does not fire that day; one the autumn change repeats fires once. Tracker intervals stay in UTC.

**WorkflowStep** — A single unit of work within a workflow. Has an agent, optional per-step capabilities, a prompt using Kronn's purpose-built `{{variable}}` syntax (not Liquid; no filters), optional debate mode, optional `on_result` conditions, and optional `AgentSettings` override.

**StepMode** — `Normal` (single agent) or `Debate` (multi-agent rounds).

**StepCondition / on_result** — Conditional branching after a step completes. Rules like `{ contains: "NO_RESULTS", action: Stop }`. Keywords are auto-injected into agent prompts. Actions: `Stop` (end workflow), `Guard` (end the run `StoppedByGuard`, not `Failed`: a gate refused on purpose, even on an Exec non-zero exit), `Skip` (skip next step), `Goto(step_name)`.

**WorkflowAction** — (Legacy/deprecated) Post-step operation type kept in the data model for backward compatibility but no longer exposed in the UI wizard. Actions like creating PRs or commenting on issues should be done via MCP tools within steps.

**TriggerWorkflow** — Step type that launches another workflow as an independent run (same path as a manual launch, own worktree, limit and lifecycle) and continues without waiting. The launched run's `triggered_by_run_id` names the run that launched it.

**WorkflowRun** — A single execution of a workflow. Tracks status, step results, tokens used, workspace path. Statuses: `Pending`, `Running`, `Success`, `Failed`, `Cancelled`, `WaitingApproval`. Runs can be deleted individually or in bulk.

**StepResult** — Output of a single step execution: status, output text, tokens used, duration. Output available to subsequent steps via `{{steps.<name>.output}}`.

**RunEvent** — SSE event enum for live workflow run progress. Variants: `StepStart { step_name, step_index }`, `StepDone { step_result }`, `RunDone { status }`, `RunError { message }`. Frontend uses these to display a live progress panel with animated step indicators.

**ValidationsAccess** — How far a project's integration validations reach beyond the lane sandbox, set by a human: `sandbox` (default), `docker` (the resolved Docker socket too) or `full` (no sandbox). A discussion can get Docker alone from an elevation card. See `docs/gotchas/validations-docker-sandbox.md` (KT-1433).

**WorkflowSafety** — A workflow's Security settings, enforced by the runner (`backend/src/workflows/safety.rs`): sandbox (refuses to start outside a container), a human approval before any worktree, hook or step (not available to agents' bridge tokens), and max files/lines the run may change in its git working tree, measured by content against the tree before its hooks.

**AgentSettings** — Per-step agent configuration override: `model`, `reasoning_effort`, `max_tokens`. Allows different steps to use different agent configurations.

**WorkspaceConfig / WorkspaceHooks** — Lifecycle hooks for workflow workspaces. Shell commands executed at: `after_create`, `before_run`, `after_run`, `before_remove`. Symphony-compatible.

**TrackerSource** — Trait for issue tracker integrations. GitHub implemented first, Linear/GitLab/Jira planned as community PRs.

**Tracker reconciliation** — Mechanism to avoid duplicate workflow runs for the same issue. Tracks processed issue IDs per workflow.

**Stall detection** — Configurable timeout per step. If the agent produces no output for N seconds, the step is killed and marked as failed.

**WorkflowEngine** — Background service that ticks every 30s, checks triggers, spawns runs. Enforces concurrency limits. Holds active workflows in memory.

**Workspace** — Isolated git worktree created for a workflow run. Branch: `kronn/<workflow>/<run-id>`. Cleaned up after completion.

**Symphony** — OpenAI's `WORKFLOW.md`-based automation system: single-agent, single-prompt and tracker-driven. Kronn does not currently import this format and is not a superset of Symphony's orchestration. The systems intentionally share the four workspace-hook names; Kronn otherwise uses its own versioned JSON model and adds multi-step/multi-agent execution, conditional branching, native APIs, approval gates and cost guards.

**Kronn workflow templates** — Purpose-built `{{variable}}` substitution used in workflow prompts and deterministic step fields. Examples: `{{issue.title}}`, `{{issue.body}}`, `{{issue.number}}`, `{{previous_step.output}}`, `{{steps.<name>.output}}`, `{{run.id}}`. It is not Liquid and supports no filters beyond `time.now`. Runtime rendering is strict; preview rendering preserves unresolved placeholders for human diagnosis. `{{path ?? "text"}}` is the one explicit fallback for a path that may be absent (an optional launch variable left blank counts as absent).

## Agents

**Claude Code** — Anthropic's CLI coding agent (`claude` command).

**Codex** — OpenAI's CLI coding agent (`codex` command).

**Vibe** — Mistral's CLI coding agent (`vibe` command via `uvx --from mistral-vibe`). Config: `.vibe/config.toml` per-project.

**Gemini CLI** — Google's CLI coding agent (`gemini` command via `npm install -g @google/gemini-cli`). Headless mode: `gemini -p "prompt"`. Full access: `--yolo`. API key env: `GEMINI_API_KEY`. Color: `#4285f4`.

**Kiro** — Amazon's CLI coding agent (`kiro-cli` command). Headless mode: `kiro-cli chat --no-interactive`. Full access: `--trust-all-tools`. Auth: AWS Builder ID (no API key needed). Color: `#7B61FF` (Kiro purple).

**DeepSeek** — Planned agent support (waiting for official CLI).

**OpenCode** — SST's CLI coding agent (`opencode` command via `npm install -g opencode-ai`). Runs as a native ACP runtime (`opencode acp`, production default — no adapter, no opt-in toggle needed) rather than a direct-CLI spawn; see `docs/operations/acp-adapters.md` and `docs/design/adr-003-acp-control-plane.md`. Auth: `opencode auth login` (credentials at `~/.local/share/opencode/auth.json`) is one path among several the CLI accepts — environment credentials, its own provider config, and local/no-auth providers all work too, so Kronn treats a missing/invalid auth file as unknown rather than a confirmed "not ready" (`backend/src/agents/mod.rs::opencode_auth_ready`). Color: `#7c3aed`. Models/tiers flow through the KT-531 dynamic catalog (`docs/architecture/model-catalogs.md`) — never a hardcoded model list, including for **OpenCode Zen** (SST's hosted model gateway, optional provider inside OpenCode's own config, models namespaced `opencode/<model-id>`).

**Agent Runner** — `backend/src/agents/runner.rs` — spawns CLI processes and streams stdout. Two output modes: `Text` (line-by-line) and `StreamJson` (Claude Code stream-json with token tracking). Frontend concatenates chunks directly (no separator).

**OutputMode** — Enum in `runner.rs`: `Text` (Codex, Vibe, Gemini — line-by-line stdout) or `StreamJson` (Claude Code — `--output-format stream-json` with delta events). Determines how `parse_claude_stream_line()` extracts text and token usage.

**runtime_available** — Boolean on `AgentDetection`. True when the agent is runnable via npx/uvx fallback even without a local binary. Probed with a 15s timeout, cached for 5 minutes. Frontend helper: `isUsable(agent) = (installed || runtime_available) && enabled`.

## Voice (TTS / STT)

**TTS (Text-to-Speech)** — 100% local speech synthesis via Piper WASM (`@diffusionstudio/vits-web`). Converts agent markdown responses to natural speech. Sentence-by-sentence pipelining: synthesizes sentence N+1 while sentence N plays. Supports pause/resume. 9 voices across FR/EN/ES (male and female). Voice selection persisted per-language in localStorage. Falls back to browser SpeechSynthesis if WASM fails.

**STT (Speech-to-Text)** — 100% local speech recognition via Whisper WASM (`@huggingface/transformers`). Records microphone via MediaRecorder API, resamples to mono 16kHz Float32, transcribes via Web Worker. Three model sizes configurable in Settings: Tiny (~40MB), Base (~140MB), Small (~460MB). Model downloaded on first use, cached in IndexedDB.

**Voice conversation mode** — Hands-free auto-cycle: user speaks → stop recording → auto-send → agent responds → TTS reads response → countdown 3-2-1 → mic auto-starts → repeat. Toggled from the composer's More menu (Voice); while on, a chip in the composer shows it. Cancellable at any point.

**TTS engine** — Module `lib/tts-engine.ts`. Manages generation-based cancellation (ttsGeneration counter), pause/resume state, sentence pipelining, and SpeechSynthesis fallback. Exported: `speakText()`, `stopTts()`, `pauseTts()`, `resumeTts()`, `isTtsPaused()`.

**STT engine** — Module `lib/stt-engine.ts`. Exports `audioBufferToFloat32()` (mono downmix + 16kHz resampling) and `transcribeAudio()` (worker communication with timeout).

**stripMarkdown()** — `lib/tts-utils.ts`. Converts markdown to natural speech text: headings get periods, bullet items get commas, numbered items get periods, code blocks removed, URLs → "lien", file paths → filename only, snake_case/camelCase → spaced words. Preserves meaning.

**splitSentences()** — `lib/tts-utils.ts`. Splits text on `.!?:;` for sentence-by-sentence TTS pipelining. Merges fragments < 10 chars with previous sentence.

**Piper voices** — Defined in `lib/tts-models.ts`. FR: UPMC (M), Siwis (F), Tom (M). EN: HFC Female (F), HFC Male (M), Lessac (F). ES: Sharvard (M), DaveFX (M), Ald MX (F). Selection stored in `localStorage('kronn:ttsVoice:<lang>')`.

**Whisper models** — Defined in `lib/stt-models.ts`. IDs: `onnx-community/whisper-tiny`, `whisper-base`, `whisper-small`. Selection stored in `localStorage('kronn:sttModel')`. Default: tiny.

## UI

**Dashboard** — Main UI shell (~1280 lines, `Dashboard.tsx`) with tabs: Projets, Discussions, Planification, Automatisation, Artifacts, Plugins, Config. Each tab is a page at its own address, rendered in the shell's outlet (see `docs/architecture/ui-structure.md` § Routing). Project cards have collapsible accordion sections (Discussions, Doc AI, MCPs, Workflows, Skills, AI Context) with smart defaults based on audit status. Bootstrap modal for creating new projects from scratch.

**SettingsPage** — Settings page (~1830 lines, `SettingsPage.tsx`): UI/output language, voice (STT model + TTS voice selection), agents config, multi-key token management, usage stats, DB management. Sticky section navigation with anchor pills.

**DiscussionsPage** — Discussions page (~2900 lines, `DiscussionsPage.tsx`): sidebar, chat, streaming, debate, archive/unarchive (swipe gestures), inline title editing, disabled agent detection, TTS playback (per-message pause/resume), STT dictation (mic button), voice conversation mode (auto-cycle).

**SwipeableDiscItem** — Component in DiscussionsPage for swipe-to-archive (right, blue) / swipe-to-delete (left, red) gestures on sidebar discussion items. Uses pointer events with 80px threshold.

**Setup Wizard** — First-run flow (`SetupWizard.tsx`) for configuring scan paths, detecting agents, and API tokens.

**Config** — Unified config tab, delegates to `SettingsPage.tsx`. (Agents tab merged into Config.)

**@mention** — Chat feature to target a specific agent (e.g., `@claude`) with autocomplete.

**Discussion search filter** — Sidebar search input (`discSearchFilter` state in `DiscussionsPage.tsx`) that filters discussions by title using case-insensitive substring matching. When active, collapsed groups are auto-expanded and only matching discussions are shown across all groups (global, per-project, archives). Clear button resets the filter. i18n key: `disc.searchPlaceholder`.

**Discussion archive** — Discussions can be archived (`archived: bool`, default false). Archived discussions hidden from main sidebar, shown in collapsible "Archives" section. Backend: `PATCH /api/discussions/:id` with `UpdateDiscussionRequest`.

**Discussion title editing** — Inline rename via double-click or pencil icon in chat header. Saves via `PATCH /api/discussions/:id`.

**Toast notifications** — `useToast()` hook in `frontend/src/hooks/useToast.tsx`. Returns `{ toast, ToastContainer }`. Types: `success` (green), `error` (red), `info` (blue). As of 0.5.1, errors are **persistent by default** (user dismisses via X) with optional `copyable: string` rendering a monospace `<pre>` + copy button; success/info still auto-dismiss (3s/5s). Max 3 visible, slide-in animation. Replaces all `alert()` calls. Signature: `toast(message, type?, options?: { persistent?, copyable? })`.

**RTK (Rust Token Killer)** — External Rust tool (`github.com/rtk-docs/rtk`) that hooks into AI agent CLIs and compresses shell-command outputs (git, cargo, ls, test runners) before they reach the LLM. ~89 % compression observed. Kronn integrates RTK as the "Mode économique" section in Settings > Agents — see [`docs/architecture/rtk-integration.md`](architecture/rtk-integration.md) for the full contract (detection paths per agent, activation flags, savings parser). Kronn does NOT wrap agent shell calls itself; RTK owns the hook format, Kronn owns the detection + activation UX + savings readout.

**CompressionSection** — React component (`frontend/src/components/settings/CompressionSection.tsx`) rendering the "Mode économique" card at the top of the Agents list. Three activation states (none/partial/all), one-click CTA, install modal when RTK binary is absent, live savings counter from `GET /api/rtk/savings`, 3-card details expand, sobriety (?) tooltip. Attribution always visible: "Propulsé par RTK (open source)".

**ActivityBell / ActivityPanel** — React components (`frontend/src/components/activity/ActivityBell.tsx`, `ActivityPanel.tsx`) of the permanent header bell (KT-1658) that replaced `ActiveRunsPopover`, `ActiveAuditsPopover` and the « N en cours » text. The bell rings while something runs, carries a counter for what waits for the owner, and opens a panel of compartments (`En cours` now; `Attend une décision` and `Terminé non-vu` reserved for KT-334). Backed by `GET /api/activity`, which derives generic `ActivityRow`s (type / state / source) from `agent_dispatch_jobs`, `workflow_runs`, `task_executions` and the audit tracker, with no notification store. See `docs/architecture/ui-structure.md` § Attention center.

**ActiveRunsPopover savings parser** — Defensive JSON navigator in `backend/src/api/rtk.rs::savings` that handles RTK 0.37 shape (`summary.total_saved` / `summary.avg_savings_pct` / `summary.total_commands`) with fallbacks on legacy top-level keys. Returns `available: false` when parsing fails so the UI cleanly hides the counter. A regression test embeds a real user-provided payload.

**Agent stall timeout** — Configurable in `ServerConfig`, default 5 minutes, range 1–60 minutes. If an agent produces no output for this duration, the process is killed and the step/message is marked as failed.

**Model inactivity watchdog** (KT-932) — `backend/src/agents/idle_watchdog.rs`. Fails an ACP or native-HTTP agent run whose model stays silent for the whole delay (bytes on the HTTP stream, frames from the ACP agent; progress restarts it) and cancels the generation, so Ollama is free for the next request. Delay: the discussion's agent inactivity timeout (at least 15 min) or the step's `stall_timeout_secs`; default 15 min. Distinct from the stall timeout, which watches what the consumer reads. While an ACP tool call is open (no terminal `completed`/`failed`/`cancelled` update yet) the model's delay is suspended in favour of `tool_execution_timeout` — 8× wider — so a long but healthy tool (a build, a test run) is never mistaken for a dead model; a tool call that never closes is still cut by that wider bound, named in the failure reason.

**Agent activity logs** — Real-time stderr + stream-json tool activity streamed via SSE `log` events to the requester's bubble. A tool call leaves as its category only (`→ Read`, `✓ Execute`), never its name, input, path or URL — the same no-leak rule as the KT-1108 run progress (KT-1120). A stderr diagnostic shows as a fixed `⚠ Diagnostic` notice, once per run; its text stays in a failed run's error message.

**sendingStartMap** — Lifted `Record<string, number>` timestamp map tracking when each discussion's agent request started. Persists across page switches so the elapsed timer remains accurate when navigating away and back.

**Tauri desktop app** — Native desktop wrapper (Windows/macOS/Linux) in `desktop/`. Backend is embedded (no Docker needed), frontend served via HTTP from the embedded backend, without COOP/COEP so allowed third-party players load (the TTS/STT WASM workers run single-threaded, as in Docker). Auto-detects and installs agents (npm required). Same features as web version. Built via `.github/workflows/desktop-build.yml`.

**ModelTier** — Enum: `economy`, `default`, `reasoning`. Selects the model quality/cost tier per agent. Configured globally in `ModelTiersConfig` (one `ModelTierConfig` per agent). Can be overridden per-message or per-workflow-step via `AgentSettings`. Stored in DB via migrations 015-016.

**DriftCheckResponse** — Response from `GET /api/projects/:id/drift`. Contains `up_to_date: bool` and `stale_sections: Vec<DriftSection>`. Used by frontend to show amber badge on stale projects. Also lists `placeholder_docs` (`PlaceholderDoc`: path + owning step), the template docs still holding raw placeholders.

**DriftSection** — A section of project documentation that has drifted from the source code. Contains section name, file path, and staleness indicator.

**PartialAudit** — Re-audit of only stale sections detected by drift check. Triggered via `POST /api/projects/:id/partial-audit` with a `PartialAuditRequest` specifying which sections to re-run. Costs ~3-5K tokens vs ~20K for a full audit.

**Briefing** — Optional pre-audit conversational step where the AI asks 5 quick questions about the project. Output saved to `docs/briefing.md` and `briefing_notes` field on the project (migration 018). Injected into audit prompts via `PROMPT_PREAMBLE`.

**pin_first_message** — Boolean flag on discussions (migration 019). When true, the first message is pinned at the top of the chat view and always visible, even when scrolling. Used for bootstrap and validation discussions where the initial prompt provides important context.

**message_count** — Integer field on discussions (migration 017). Tracks the number of messages in a discussion without requiring a COUNT query. Incremented on message insert, exposed in discussion list responses for UI display.
