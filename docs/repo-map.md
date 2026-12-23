# Repository map (where things live)

## What this document is
- Focus: *where* code/config/tests live.
- For *how to run checks*: see `docs/testing-quality.md`.

## Stack overview (facts)

Rust backend (axum) + React/TypeScript frontend (Vite) + nginx gateway, all in Docker Compose.

## Key folders (facts)

```
Kronn/
├── backend/                    # Rust backend (axum web server)
│   ├── Cargo.toml              # Workspace root + `kronn` package. Dependencies: axum 0.8, tokio, serde, ts-rs, anyhow (versions: docs/stack.md)
│   ├── crates/l1..l3, host/, models/, repository/, secrets/, store/, config/, runtime/, conversation-store/, access/, git/, resources/, agents/, lanes/, audit/, portability/, federation/, plugins/, artifacts/, rooms/, redact/ # Manifests of the layer crates and the feature crates (sources stay in src/): docs/architecture/backend-crates.md
│   └── src/
│       ├── main.rs             # Entrypoint, server startup, graceful shutdown (SIGTERM/SIGINT)
│       ├── lib.rs              # Top crate root: router definition (build_router), auth middleware, CORS
│       ├── layer1.rs..layer3.rs, host.rs, domain_models.rs, repository.rs, secrets.rs, store.rs, settings.rs, runtime.rs, conversation_store.rs, access.rs, git.rs, resources.rs, agent_runtime.rs, lanes.rs, audit.rs, portability.rs, federation.rs, plugins.rs, artifacts.rs, rooms.rs, pinned_config.rs, task_journal.rs, workflow_steps.rs, agent_jobs.rs, task_orchestration.rs, workflow_engine.rs, documents.rs, cards.rs, agent_toolbox.rs, discussion_turns.rs, project_folders.rs, audit_runs.rs, redact.rs # Roots of the crates: which module belongs to which crate
│       ├── uptests/            # Wrappers for tests compiled by a higher crate than their module
│       ├── models/             # Data models, one module per domain; mod.rs re-exports them (`pub use *`)
│       ├── api/                # HTTP handlers (one file per domain)
│       │   ├── mod.rs          # Re-exports
│       │   ├── setup.rs        # Setup wizard + config endpoints (tokens, language, agents, server config, auth token, ui_language/stt_model/tts_voices for Tauri persistence)
│       │   ├── ui_preferences.rs # GET/PUT /api/ui-preferences — server copy of synced localStorage keys (64 KiB cap), see frontend lib/uiPreferences.ts
│       │   ├── health.rs       # /api/health (unauthenticated) + per-launch desktop `instance` tag
│       │   ├── projects.rs     # Project CRUD (~1396L) + scan + bootstrap + clone + template install + git ops + defaults
│       │   ├── projects/docker.rs # Project-scoped Docker Compose status + closed start/stop/restart actions
│       │   ├── audit.rs        # AI audit pipeline (~1848L) — SSE audit, full_audit, drift, validation, briefing, cancel, skill detection
│       │   ├── ai_docs.rs      # Read-only docs/source browsers — bounded UTF-8 tree/read/search, per-project folder exclusions + Git metadata
│       │   ├── discover.rs     # Remote repo discovery (~426L) — GitHub/GitLab multi-source with token from MCPs
│       │   ├── discussions.rs  # Discussion CRUD + SSE streaming + orchestration (~2880L). make_agent_stream checkpoints partial_response every 30s/100 chunks. /stop cancels via cancel_registry. /dismiss-partial force-recovers (shared path with boot recovery)
│       │   ├── disc_helpers.rs # Pure agent/text helpers (~320L, 15 tests): agent_prompt_budget, auth_mode_for, agent_display_name, smart_truncate, summary_threshold/cooldown, is_compact_agent, language_instruction, estimate_extra_context_len
│       │   ├── signal_catalog.rs # Versioned discussion action contracts shared by HTTP, MCP and native tool_manual(signals)
│       │   ├── disc_prompts.rs # Pure prompt builders (~625L, 9 tests): build_agent_prompt, build_orchestration_prompt, build_synthesis_prompt, OrchestrationContext struct
│       │   ├── disc_git.rs     # Discussion Git actions, optionally scoped to one declared CLI workspace
│       │   ├── disc_workspace.rs # Joined-session worktree declaration plus advisory history-rewrite lease
│       │   ├── contacts.rs     # Contacts CRUD + invite codes + pairing codes (`/pairing-offer`, `/pair`) + network info + ping
│       │   ├── ws.rs           # WebSocket handler — peer-to-peer presence (Origin-checked; accepted contacts only, unknown codes recorded as requests) + PartialResponseRecovered / BatchRunProgress / BatchRunFinished broadcasts
│       │   ├── mcps.rs         # MCP 3-tier API: overview, configs CRUD, registry, refresh, secrets
│       │   ├── plugin_portability.rs # Versioned multi-plugin bundle preview/export/import; encrypted values, trust/scope checks, idempotence and audit
│       │   ├── workflows.rs    # Workflow CRUD + trigger + runs + cancel_run (cascades via parent_run_id) + test_step + test_batch_step (dry-run preview: eligible_items + sample_rendered_prompts + warnings)
│       │   ├── quick_prompts.rs # Quick Prompts CRUD + render + launch (0.3.4)
│       │   ├── agent_workflow_tools.rs # Native workflow reads and disabled-draft authoring; shared HTTP validation
│       │   ├── agent_workspace_structure.rs # Refuses a worker edit that breaks the file's delimiters or indentation (KT-792)
│       │   ├── artifact_portability.rs # Versioned JSON export/import of workflows, Quick APIs/Execs and Artifacts; credentials replaced by references
│       │   ├── agent_workflow_tests.rs # Native scope, draft, partial-update and canonical-schema regressions
│       │   ├── workflow_step_schema.json # Canonical step contracts served to MCP and native HTTP agents
│       │   ├── ollama.rs      # Ollama local LLM (0.4.0) — health check (contextual hints per env) + model listing via HTTP API. ollama_base_url_pub() reused by runner
│       │   ├── agents.rs       # Agent detection + install + uninstall + toggle (enable/disable)
│       │   ├── model_catalog.rs # Dynamic catalog snapshot, refresh and manual model CRUD
│       │   ├── stats.rs        # Token usage & cost stats (by provider, project, daily history, top discussions/workflows)
│       │   ├── skills.rs       # Skills API: list, create, update, delete, version history and restore (KT-1434)
│       │   ├── profiles.rs     # Profiles API: list, create, update, delete, persona-name override
│       │   ├── directives.rs   # Directives API: list, create, update, delete
│       │   ├── docs.rs         # Kronn Docs proxy (post-0.5.0) — 5 endpoints POST /api/docs/{pdf,docx,xlsx,csv,pptx} + GET /api/docs/file/:disc/:filename. All POSTs go through proxy_to_sidecar() helper. Filename sanitization (alphanumerics + -_ space, UUID suffix, extension forced) + canonicalize check against path traversal. Output dir: ~/.kronn/generated/<discussion_id>/. Graceful update/reinstall error when no sidecar runtime is available.
│       │   └── git_ops.rs      # Shared git helpers — status/diff/blame/commit/push used by projects + discussions
│       ├── agents/             # Agent runner (CLI execution)
│       │   ├── generation_settings.rs # Explicit effort and token-limit validation and HTTP wire mapping
│       │   ├── mod.rs          # Agent detection: PATH → KRONN_HOST_BIN (with .cmd/.exe extension matching) → WSL (via bash -lc). Version detection handles WSL paths. Runtime probe (npx fallback, 5min cache). 6 agents: Claude, Codex, Vibe, Gemini, Kiro, Copilot
│       │   └── runner.rs       # Spawns agent CLIs, streams stdout as SSE. Two output modes: Text (line-by-line) and StreamJson (Claude Code stream-json with token tracking). Cross-platform HOME resolution (KRONN_HOST_HOME → HOME → USERPROFILE). COPILOT_HOME for Copilot CLI auth. MCP contexts injected into prompts
│       ├── db/                 # SQLite persistence layer
│       │   ├── mod.rs          # Database struct (Mutex<Connection>), with_conn() async accessor, init
│       │   ├── migrations.rs   # Versioned migration runner (through 195; schema-aware OpenRouter repair runs before Mutex wrap)
│       │   ├── projects.rs     # Project CRUD operations
│       │   ├── discussions.rs  # Discussion + message CRUD (+ archive/rename via update_discussion)
│       │   ├── discussion_launch_settings.rs # Immutable Quick Prompt generation settings bound to the original runtime target
│       │   ├── workflow_step_rooms.rs # Room memberships joined by a workflow Agent step through its capability; revoked with the step and at boot (KT-793)
│       │   ├── discussion_workspaces.rs # Managed/external worktrees declared by joined CLI sessions
│       │   ├── discussions_test.rs # 21 tests (CRUD, archive, title, messages, AgentType round-trip for all 6 agents + Custom, DB string stability)
│       │   ├── model_catalog.rs # runtime_target_id persistence, reconciliation and tier projection
│       │   ├── mcps.rs         # MCP servers/configs/linkages CRUD, encryption, hashing
│       │   ├── workflows.rs    # Workflow + WorkflowRun CRUD, run deletion (individual + bulk)
│       │   └── sql/
│       │       ├── 001_initial.sql      # Schema: projects, discussions, messages (+ legacy tasks table)
│       │       ├── 002_mcp_redesign.sql # 3-tier MCP: mcp_servers, mcp_configs, mcp_config_projects
│       │       ├── 004_token_tracking.sql # Token tracking tables
│       │       ├── 005_discussion_archive.sql # Add archived column to discussions
│       │       ├── 006_discussion_skills.sql # Add skill_ids_json column to discussions
│       │       ├── 007_project_skills.sql   # Default skills per project
│       │       ├── 008_discussions_index.sql # Performance index
│       │       ├── 009_profiles.sql          # Profile support (profile_id on discussions/projects)
│       │       ├── 010_directives.sql        # Directives support
│       │       ├── 011_multi_profiles.sql    # Multi-profile support (profile_id → profile_ids_json)
│       │       ├── 012_mcp_general.sql       # Global MCP configs
│       │       ├── 013_discussion_worktrees.sql # Worktree support for discussions
│       │       ├── 014_summary_cache.sql     # Summary caching
│       │       ├── 101_discussion_workspaces.sql # Multi-worktree ownership, session/task links and legacy backfill
│       │       ├── 015_model_tier.sql        # ModelTier system
│       │       ├── 016_message_model_tier.sql # Per-message model tier
│       │       ├── 017_message_count.sql     # Message count tracking
│       │       ├── 018_briefing_notes.sql    # Pre-audit briefing notes
│       │       ├── 019_pin_first_message.sql # Pin first message feature
│       │       ├── 020_fix_worktree_paths.sql # Fix worktree relative paths
│       │       ├── 021_message_identity.sql # Author pseudo + avatar on messages
│       │       ├── 022_contacts.sql         # Contacts table (multi-user)
│       │       ├── 023_shared_discussions.sql # Shared discussions (multi-user)
│       │       ├── 024_message_cost.sql     # Per-message cost_usd column
│       │       ├── 025-026_*.sql            # Quick Prompts tables + description column
│       │       ├── 027_quick_prompt_descriptions.sql # Optional description column
│       │       ├── 028_batch_workflow_runs.sql # run_type/batch_total/batch_completed/batch_failed/batch_name
│       │       ├── 030_workflow_run_parent.sql # parent_run_id for batch fan-out linkage
│       │       ├── 031_partial_response.sql    # discussions.partial_response (crash recovery)
│       │       ├── 032_partial_response_started_at.sql # preserves checkpoint start time
│       │       ├── 035_mcp_server_api_spec.sql # api_spec_json column on mcp_servers (API plugins)
│       │       ├── 036_mcp_host_sync.sql       # 0.6.0: host_sync TEXT NOT NULL DEFAULT 'None' on mcp_configs
│       │       ├── 037_mcp_host_sync_backfill.sql # 0.6.0: backfill MirrorAll on existing configs (preserves Codex/Copilot pre-0.6 UX)
│       │       └── 038_mcp_host_sync_collapse.sql # 0.6.0: MirrorAll → is_global=1 + host_sync='GlobalOnly' (drop the 3-mode model)
│       ├── core/               # Business logic
│       │   ├── mod.rs          # Re-exports
│       │   ├── config.rs       # Config load/save (~/.config/kronn/)
│       │   ├── scanner.rs      # Git repo scanner + AI audit detection (detect_audit_status, count_ai_todos). WSL UNC paths (\\wsl.localhost\...) run git via wsl.exe
│       │   ├── registry.rs     # Plugin registry — 53 MCPs + 3 API plugins (api-chartbeat, api-adobe-analytics, api-google-search). Each McpDefinition carries optional api_spec with base_url (supports {ENV_KEY} templating), auth (inc. OAuth2ClientCredentials with extra_headers), endpoints, docs_url, config_keys.
│       │   ├── mcp_scanner.rs  # Multi-agent MCP sync + MCP/API prompt injection. read_all_mcp_contexts() reads .mcp.json + context files. build_api_context_block() renders `## REST APIs available` from API plugins. collect_active_api_plugins() decrypts + returns active configs. interpolate_env_template() substitutes {ENV_KEY} in base_url + header templates. Disk sync: .mcp.json (Claude), .vibe/config.toml (Vibe), ~/.codex/config.toml (Codex). ApiOnly transport is a silent skip. **0.6.0: outbound host sync** — sync_claude_global_config (scope-aware: top-level vs projects[<host-path>].mcpServers based on is_global+project_ids), sync_gemini_global_config, sync_codex_global_config, sync_copilot_global_config. All filter `host_sync ≠ None`. `_kronn` marker on managed entries + tree-wide orphan cleanup. Atomic write + chmod 0600 on Unix. Defensive backup `.kronn-backup` on parse failure.
│       │   ├── model_catalog/  # ACP/Codex discovery, HTTP reconciliation, preflight and one-time seed migration
│       │   ├── host_mcp_discovery.rs # 0.6.0: read-only scan of ~/.claude.json, ~/.gemini/settings.json, ~/.codex/config.toml, ~/.copilot/mcp-config.json. Returns DiscoveredHostMcp with HostScope (ClaudeUser, ClaudeLocal{path}, Gemini, Codex, Copilot) + KronnOwnership (NotManaged | ManagedByMarker(uuid) | ManagedByHash(uuid)). Phase 1 of inbound/outbound feature. Never writes disk.
│       │   ├── oauth2_cache.rs # OAuth2 client-credentials token cache + exchanger (0.5.0). In-memory HashMap<config_id, CachedToken> behind a tokio::sync::Mutex. resolve_token() checks cache → exchanges on miss/expiry → returns bearer. 30s safety margin before provider expiry. Error-transparent: token-exchange failures are bubbled up as human-readable strings for prompt injection.
│       │   ├── atomic_file.rs # Atomic file replacement (unpredictable sibling temp, then rename); layer 0 so that fs_guard and mcp_scanner share it.
│       │   ├── agent_skill.rs # Agent Skills file format (agentskills.io): parse, validate (name/description bounds) and render a SKILL.md; Kronn's own fields go under `metadata`; Claude Code `arguments` + `metadata.kronn-variables` (JSON)
│       │   ├── skill_migration.rs # "Migrate everything to .agents/skills": read-only plan (moves, conflicts, blocked) then apply; nothing overwritten without a chosen version, symlinks refused, never commits
│       │   ├── native_files.rs # Native SKILL.md + agent file sync. Writes skills to .claude/skills/, .agents/skills/, .gemini/skills/. Profiles to .claude/agents/, .gemini/agents/, .codex/agents/. Additive sync for discussions, full cleanup at startup.
│       │   ├── docs_sidecar.rs # Kronn Docs sidecar manager (0.5.1) — prefers the desktop-bundled executable, falls back to the Docker/dev Python venv, reads "KRONN_DOCS_READY <port>", and exposes handle() → base_url for the proxy.
│       │   ├── tailscale.rs   # Network & VPN auto-detection (Tailscale, VPN, LAN IPs). KRONN_HOST_IPS env for Docker. Used for multi-user invite codes.
│       │   ├── ws_client.rs   # WebSocket client manager: outbound connections to contacts with exponential backoff; sends nothing before the listener proves the pairing (nonce-bound handshake, KT-2369). Auto-reconnects.
│       │   ├── crypto.rs       # AES-256-GCM encryption for MCP secrets
│       │   ├── skills.rs      # Skills loader: builtin (embedded .md) + custom (~/.config/kronn/skills/). Frontmatter parsing, build_skills_prompt()
│       │   ├── skill_versions.rs # Custom skill version history (KT-1434): a full copy per change under skills/.versions/<slug>/<n>.md, read, restore
│       │   ├── skill_bundle.rs # Custom skills in workflow/Page exports (KT-1446): bundle the file + sha256, plan reuse/create/conflict on import, write and remap ids
│       │   ├── profiles.rs   # Profiles loader: builtin (embedded .md) + custom (~/.config/kronn/profiles/). Persona override system, build_profiles_prompt()
│       │   ├── directives.rs # Directives loader: builtin (embedded .md) + custom (~/.config/kronn/directives/). build_directives_prompt()
│       │   ├── cmd.rs        # Cross-platform command helpers: async_cmd()/sync_cmd() apply CREATE_NO_WINDOW on Windows + (0.6.0) resolve bare program names (npx, npm, git…) via which::which on Windows so .cmd/.bat wrappers are spawnable. they take a ChildRoute that builds the child's environment; ALL processes MUST use these helpers (clippy.toml)
│       │   ├── sse_limits.rs # Global + per-client SSE concurrency caps (0.3.5)
│       │   └── pricing.rs    # Per-model $/1M-token rates. message_cost()/price_reply() price the detailed counters (input, cache read/write, output) of the serving model; unknown, never guessed, when a counter or a rate is missing
│       ├── profiles/          # Builtin profile Markdown files (16 profiles: architect, tech-lead, qa-engineer, product-owner, scrum-master, technical-writer, devils-advocate, mentor, entrepreneur, ux-designer, game-developer, data-analyst, data-engineer, seo-growth, sre, staff-engineer)
│       ├── directives/        # Builtin directive Markdown files
│       ├── skills/             # Builtin skill Markdown files (embedded at compile time)
│       │   ├── token-saver.md  # Meta: minimize token usage
│       │   ├── typescript-dev.md # Technical: TypeScript expert
│       │   ├── rust-dev.md     # Technical: Rust expert
│       │   ├── security-auditor.md # Technical: security review
│       │   ├── product-owner.md # Business: user perspective
│       │   ├── devils-advocate.md # Meta: challenge assumptions
│       │   ├── qa-engineer.md  # Business: testing focus
│       │   ├── devops-expert.md # Technical: infrastructure & ops
│       │   ├── seo-expert.md   # Technical: SEO optimization
│       │   ├── green-it-expert.md # Technical: environmental efficiency
│       │   ├── data-engineer.md # Technical: data pipelines
│       │   ├── tech-lead.md    # Technical: architecture & leadership
│       │   ├── json-output.md  # Meta: force JSON-only output
│       │   └── kronn-docs.md    # Document generation skill (0.5.1) — describes kronn-doc-preview + kronn-doc-data fences, per-format JSON shapes, direct API fallback. YAML frontmatter carries auto_triggers (common/fr/en/es regex buckets) for client-side auto-activation.
│       └── workflows/          # Workflow engine (implemented)
│           ├── mod.rs          # WorkflowEngine: background polling loop (30s ticks), trigger checking, concurrency
│           ├── trigger.rs      # Cron evaluation, tracker polling frequency
│           ├── runner.rs       # Orchestrates full run: workspace → hooks → steps → cleanup (no separate actions phase)
│           ├── steps.rs        # Step execution: prompt rendering, stall detection, retry, on_result conditions
│           ├── batch_step.rs   # BatchQuickPrompt fan-out (0.3.5): resolves batch_items_from (5 input shapes), creates parent_run + N child discussions, optional worktree isolation, aggregates child status via WsMessage::BatchRunProgress/BatchRunFinished
│           ├── notify_step.rs  # StepType::Notify webhook execution (0.3.5): POST/PUT/GET via reqwest, template rendering in URL + body, zero tokens
│           ├── collect_api_data_step.rs # StepType::CollectApiData: bounded concurrent saved Quick APIs + saved/inline shell-free Quick Exec sources, JSON/CSV/text/lines normalization
│           ├── transform_data_step.rs # StepType::TransformData: deterministic JSONPath mapping, aggregation and scalar coercion
│           ├── template.rs     # Purpose-built {{variable}} renderer: permissive preview, strict runtime, no Liquid filters
│           ├── refs.rs         # Named workflow refs (KT-1448): name/id rules, save checks, `{{refs.<name>}}` usage, import remap
│           ├── workspace.rs    # Git worktree create/cleanup with lifecycle hooks
│           ├── interrupted_worktrees.rs # Boot reclamation of the clean worktree of an Interrupted run past server.interrupted_worktree_ttl_days (KT-798)
│           ├── concurrency.rs  # Per-key concurrency limit: concurrency_key rendered from user inputs, checked at run insertion (KT-796)
│           ├── trigger_workflow_step.rs # StepType::TriggerWorkflow: launches another workflow as an independent run, lineage both ways (KT-796)
│           ├── step_room.rs    # Workflow Agent step room capability: minted per step, held in memory, exchanged by the bridge for a membership (KT-793)
│           ├── api_call_binary.rs # ApiCall api_response Binary: bounded file responses as {content_type,size,base64,data_uri} (KT-816)
│           └── tracker/
│               ├── mod.rs      # TrackerSource trait (poll, update_status, comment, create_pr)
│               └── github.rs   # GitHub API v3 implementation (reqwest + rustls)
│   └── sidecars/
│       ├── docs/                # Python document-generation sidecar (0.5.1) — FastAPI + uvicorn. Frozen into desktop builds, baked into Docker, or installed via `make docs-setup` for source development. Prints `KRONN_DOCS_READY <port>` on ready.
│       └── mcp/                 # Freezes the shared MCP bridge and smoke-tests a relocated bundle without system Python.
│
├── frontend/                   # React + TypeScript (Vite)
│   ├── package.json            # engines: node>=24 (LTS)
│   ├── tsconfig.json           # ES2020, strict, react-jsx
│   ├── vite.config.ts          # Build config + test config (vitest) + code splitting
│   ├── eslint.config.js        # ESLint 10 flat config (typescript-eslint strict)
│   └── src/
│       ├── main.tsx            # React DOM entry — mounts the router
│       ├── router.tsx          # createAppRouter(): `App` as root route + the dashboard route table
│       ├── App.tsx             # Root route: setup wizard vs standalone views vs dashboard + ErrorBoundary + React.lazy code splitting
│       ├── routes/             # Route components (lazy chunks): one per dashboard page (outlet context → page props) and one per whole-window view. appRoutes.tsx / dashboardRoutes.tsx are the route tables, RouteShell the per-page error zone + loader
│       ├── pages/
│       │   ├── Dashboard.tsx   # Main UI shell (~1280L) — nav bar, shared state, outlet for the routed page (see docs/architecture/ui-structure.md § Routing). Project list extracted to components/ProjectList + ProjectCard
│       │   ├── SettingsPage.tsx # Settings (~1917L) — Identity/Agents-first information architecture, capabilities, interface, experience/projects, system/data
│       │   ├── DiscussionsPage.tsx # Discussions orchestrator (~4286L) — state, durable send receipts, streaming, reconnect resync, callbacks. Split into components below.
│       │   ├── McpPage.tsx     # MCP management (registry, configs, inline secret editing with per-field visibility, context files, project toggles)
│       │   ├── WorkflowsPage.tsx # Workflow management (~2925L, list, wizard integration, detail, runs, access warnings)
│       │   ├── SetupWizard.tsx # First-run setup flow
│       │   └── *.css           # Per-page CSS files (tokens + utilities in src/styles/)
│       ├── components/
│       │   ├── ChatHeader.tsx    # Discussion chat header (~609L) — title editing, model/reasoning picker, agent badges, MCP/settings popovers, git toggle
│       │   ├── ChatInput.tsx     # Shared-behaviour chat composer (~2027L) — Markdown editor/preview/help, @mentions with per-target tier, emoji completion, voice STT, queue, send/stop
│       │   ├── DiscussionSidebar.tsx # Sidebar (~1740L) — discussion list, contacts, search, archives, batch/run grouping
│       │   ├── NewDiscussionForm.tsx  # New discussion form (~1104L) — same Markdown/mention/tier behaviour as chat + launch/workspace configuration
│       │   ├── MessageBubble.tsx # Message bubble (~1493L) — user/agent/system, model provenance, markdown, TTS, edit, copy, retry. MarkdownContent intercepts `kronn-doc-preview` (→ DocPreview) and `kronn-doc-data` (→ DocDataExport) fences; malformed JSON falls back to <pre>.
│       │   ├── AgentSwitchPicker.tsx # Shared compact agent × reasoning-tier picker used by discussion, Quick Prompt and workflow surfaces
│       │   ├── MarkdownComposerTools.tsx # Shared edit/preview tabs, Markdown help, insertable examples and emoji guidance
│       │   ├── workflows/WorkflowWizard.tsx # Full workflow editor (~4170L): progressive modes, direct stage/step navigation, reusable prompt editor, save/cancel from each stage
│       │   ├── workflows/WorkflowRefsCard.tsx # Editor section for named refs (KT-1448); rules shared with lib/workflowRefs.ts
│       │   ├── SkillImportDecisions.tsx # Import preview of bundled custom skills (KT-1446): reuse / create / conflict choice, used by the workflow and Artifact imports
│       │   ├── workflows/LoadedRunDetail.tsx # Load omitted step outputs when a run panel opens; stale-response guard and explicit read retry
│       │   ├── workflows/ChildWorkflowVariablesEditor.tsx # Maps a SubWorkflow/TriggerWorkflow target's launch variables to parent templates
│       │   ├── DiscussionMosaicComposer.tsx # Picks 2–12 discussions to open side by side in a mosaic tab
│       │   ├── ArtifactImportDialog.tsx # Artifact bundle import preview: each Quick Exec command and every credential reference to rebind
│       │   ├── PluginPortabilityModal.tsx # Safe bundle export/import, encrypted-value danger zone, explicit post-import Global/project assignment
│       │   ├── DocPreview.tsx    # HTML doc preview + export (0.5.1) — sandboxed iframe (empty `sandbox=""`) renders the agent-authored HTML, two buttons export PDF / DOCX via /api/docs/{pdf,docx}. Per-format state (idle/loading/ready/error).
│       │   ├── DocDataExport.tsx # Structured-data export (0.5.1) — JSON payload card for CSV / XLSX / PPTX (no iframe). Header shows format + summary (row/sheet/slide count), single "Export" button per card.
│       │   ├── SwipeableDiscItem.tsx  # Swipeable sidebar item (110L) — swipe-to-archive/delete
│       │   ├── AgentQuestionForm.tsx  # Structured agent questions (0.3.5) — renders mini-form above ChatInput when agent asks {{var}}: questions
│       │   ├── ThreadNotices.tsx # Every notice about the open room (load error, reconnection, pending questions, test mode and its exit, readiness, audit…) in one `NoticeSlot` above the thread
│       │   ├── NoticeSlot.tsx    # One slot, one notice: the most urgent shows, "+N" unfolds the others; order tables in `lib/noticeSlot.ts`
│       │   ├── TestModeModal.tsx  # Preflight modal (0.5.0) — action matrix per blocker kind (WorktreeDirty → "open git panel", MainDirty → stash-and-proceed / commit-first / cancel, Detached → force-proceed)
│       │   ├── tour/             # Guided tour / onboarding overlay (0.3.6)
│       │   │   ├── TourProvider.tsx      # Context + state machine + useTour() hook. waitForClick listener, cross-page nav
│       │   │   ├── TourOverlay.tsx       # Portal to body: spotlight (box-shadow cutout) + tooltip card + group label
│       │   │   ├── TourHelpButton.tsx    # "?" nav button to replay tour
│       │   │   ├── tourSteps.ts          # 17 declarative steps in 5 acts with waitForClick/pulse/group
│       │   │   ├── useTourPositioning.ts # Auto-placement hook + resize tracking + waitForElement (MutationObserver)
│       │   │   └── Tour.css              # Spotlight, pulse animation, tooltip, backdrop dimming, reduced-motion
│       │   ├── GitPanel.tsx      # Git file/branch panel
│       │   ├── AiDocViewer.tsx   # AI doc viewer
│       │   ├── SourceCodeViewer.tsx # Text-source tree/read/search, reversible folder exclusions, syntax/occurrence navigation, branch + blame
│       │   ├── ProjectList.tsx   # Compact filterable/sortable project master list + responsive detail selection
│       │   ├── ProjectCard.tsx   # Project detail views — overview, discussions, docs/audit, code, Docker, Git and resources
│       │   ├── ProjectInstructionsPanel.tsx # Project › AI & automation › « Consignes qui s'appliquent »: skills with origin, default profile, directives (read-only)
│       │   ├── ContextPicker.tsx # The one skill/profile/directive picker (new discussion, discussion settings, wizard agent step, Quick Prompt, debate)
│       │   ├── AgentInstructionSheets.tsx # Automation › « Consignes des agents »: tabs, profile and directive sheets and forms
│       │   ├── ProjectDockerPanel.tsx # Compose status, project/service lifecycle controls, published hosts, host-file diagnostics and logs
│       │   ├── SearchableSelect.tsx # Shared searchable, keyboard-accessible project/model picker with portaled dropdown
│       │   └── settings/
│       │       ├── AgentsSection.tsx  # Agent config (tokens, keys, model tiers, install/uninstall)
│       │       ├── UsageSection.tsx   # Usage dashboard (summary cards, provider bar, project bars, daily chart, top-5 lists, tokens/cost toggle, disc/wf filter)
│       │       ├── IdentitySection.tsx # User identity (pseudo, avatar, invite code)
│       │       └── OllamaCard.tsx     # Ollama setup wizard (0.4.0) — 4-state card (install/launch/pull/picker) with contextual OS hints
│       ├── styles/
│       │   ├── tokens.css        # CSS custom properties (--kr-bg-*, --kr-text-*, --kr-accent-*, --kr-sp-*, --kr-r-*, --kr-fs-*). `:root` is the default dark theme (VS Code Dark Modern); includes :root[data-theme="arcade"] (former purple default, the only theme with neon.css/atmosphere.css effects), :root[data-theme="matrix"], :root[data-theme="sakura"], :root[data-theme="gotham"] secret-theme blocks gated via POST /api/themes/unlock
│       │   └── theme-effects.css # Decorative animations (sakura falling petals, gotham bat-signal + bats). pointer-events: none + aria-hidden — matrix decode is JS (useMatrixDecode hook)
│       │   ├── reset.css         # Global reset + font-face (moved from index.html)
│       │   ├── utilities.css     # Utility classes (.flex-row, .gap-*, .text-*, .rounded-*, .mb-*, etc.)
│       │   ├── components.css    # Shared component classes (.btn, .card, .input, .badge, .dot, .code, .label)
│       │   └── index.css         # Barrel import for all CSS files
│       ├── hooks/
│       │   ├── useApi.ts       # Generic fetch hook with loading/error/refetch + race condition protection
│       │   ├── useToast.ts     # Toast notifications (success/error/info, auto-dismiss 4s, max 3 visible)
│       │   ├── useWebSocket.ts # WebSocket subscription with pong deadline, bounded reconnect, stale-socket protection and on-connect resync callback
│       │   ├── useMediaQuery.ts # Responsive breakpoint helper
│       │   ├── useQpChain.ts   # QP Chain Phase 1 — queue a Quick Prompt mid-stream, auto-fire on sending true→false edge (0.4.2)
│       │   └── useRafBatchedStream.ts # Generic rAF-batched chunk streaming — collapses SSE deltas into one setState/frame (0.4.2)
│       ├── lib/
│       │   ├── api.ts          # API client (typed wrappers + SSE streaming helpers)
│       │   ├── i18n.ts         # Lazy i18n system (fr/en/es/zh). Translation dictionaries + locale persistence (localStorage + backend ui_language)
│       │   ├── I18nContext.tsx  # React context provider for UI locale (useT() hook)
│       │   ├── constants.ts    # Shared constants: AGENT_COLORS, AGENT_LABELS, ALL_AGENT_TYPES, agentColor()
│       │   ├── tts-engine.ts   # TTS playback engine: pause/resume/stop, sentence pipelining, SpeechSynthesis fallback
│       │   ├── tts-utils.ts    # Markdown→speech text cleaning + sentence splitting
│       │   ├── tts-models.ts   # Piper voice definitions (9 voices, 3 langs) + localStorage persistence
│       │   ├── tts-worker.ts   # Web Worker: Piper WASM inference (@diffusionstudio/vits-web)
│       │   ├── stt-engine.ts   # STT recording: audio resampling 16kHz, Whisper worker communication
│       │   ├── stt-models.ts   # Whisper model definitions (tiny/base/small) + localStorage persistence
│       │   ├── stt-worker.ts   # Web Worker: Whisper WASM inference (@huggingface/transformers)
│       │   ├── agent-question-parse.ts # Structured agent question parser (0.3.5) — extracts {{var}}: question patterns from agent messages
│       │   ├── extractLikelyOutput.ts # Heuristic to extract useful data from raw agent response (envelope → last-line → fallback). 15 tests
│       │   └── userError.ts       # Human-friendly error messages — wraps raw Error/string into actionable text (network, timeout, generic)
│       ├── types/
│       │   └── generated.ts    # Auto-generated from Rust models (DO NOT EDIT)
│       ├── test/
│       │   ├── setup.ts        # Test setup (@testing-library/jest-dom)
│       │   ├── apiMock.ts      # Shared buildApiMock() factory — exhaustive default mock (13 namespaces + 5 flat fns), deep-merge overrides. Use via vi.mock + vi.hoisted
│       │   └── apiMock.complete.test.ts # Completeness guard: fails if lib/api.ts gains a namespace not covered by buildApiMock
│       ├── __tests__/          # App-level tests (App.tsx, ErrorBoundary)
│       ├── hooks/__tests__/    # Hook tests (useApi)
│       ├── lib/__tests__/      # Lib tests (i18n, api, constants, types, regression, access-warnings)
│       └── pages/__tests__/    # Page component tests (WorkflowsPage, DiscussionsPage, SettingsPage, McpPage)
│
├── docs/                       # Project documentation (for this repo)
├── templates/                  # Project documentation templates (installed in projects managed by Kronn)
│   ├── CLAUDE.md
│   └── docs/                   # Template files
│
├── lib/                        # CLI shell libraries (Bash 3.2+ compatible — macOS, Linux, WSL)
│   ├── ui.sh                   # Terminal UI helpers (colors, prompts, banners). Interactive menu with fallback to numbered input on Bash < 4
│   ├── agents.sh               # Agent detection + install (5 agents incl. Kiro). Parallel arrays (no associative arrays for Bash 3.2 compat)
│   ├── mcps.sh                 # MCP sync + secrets
│   ├── repos.sh                # Repo scanning. Uses rsync/find+cp fallback instead of cp -rn (BSD compat)
│   ├── tron.sh                 # Tron-themed animated progress loader
│   └── analyze.sh              # AI config analysis. Detects GNU/BSD sed for sed -i compat
├── tests/bats/                 # Shell tests (bats-core, 8 suites, 186 tests)
│   ├── run.sh                  # Test runner
│   ├── test_helper.bash        # Shared helper (_load_lib, color vars)
│   ├── agents.bats             # agents.sh tests (37)
│   ├── mcps.bats               # mcps.sh tests (19)
│   ├── tron.bats               # tron.sh tests (32)
│   ├── ui.bats                 # ui.sh tests (28)
│   ├── repos.bats              # repos.sh tests (24)
│   ├── analyze.bats            # analyze.sh tests (16)
│   ├── portability.bats        # Cross-platform tests (18)
│   └── bugfixes.bats           # Non-regression tests (12)
├── kronn                       # CLI entrypoint (bash script, cross-platform)
├── desktop/                    # Tauri desktop app (native Windows/macOS/Linux wrapper)
│   ├── package.json            # Desktop app dependencies
│   └── src-tauri/              # Tauri Rust backend (embedded server, no COOP/COEP; src/port.rs = saved loopback port)
├── docker-compose.yml          # 3 services: backend, frontend, gateway
├── Makefile                    # start, stop, logs, build, dev-backend, dev-frontend, typegen
└── .docker/                    # Docker configs (nginx gateway)
```

## Primary entrypoints for conventions

- **Route registration**: `backend/src/lib.rs` (`build_router()`) — all API routes defined here.
- **Data models**: `backend/src/models/` — one module per domain (`discussions.rs`, `workflows.rs`, `mcp.rs`…), re-exported by `mod.rs` so `crate::models::*` still resolves; source of truth for all types. `[src: file: backend/src/models/mod.rs:1-5]`
- **API client**: `frontend/src/lib/api.ts` — all fetch calls, SSE streaming logic.
- **Type generation**: `make typegen` reads `#[derive(TS)]` attributes in Rust models.
- **CLI commands**: `kronn` script, sources `lib/*.sh`.
- **Agent-instruction redirectors** (every one points at `docs/AGENTS.md`, the single source of truth): `CLAUDE.md`, `GEMINI.md`, `AGENTS.md`, `.kiro/steering/instructions.md`, `.vibe/instructions.md`, `.cursorrules`, `.cursor/rules/repo-instructions.mdc`, `.github/copilot-instructions.md`, `.windsurfrules`, `.clinerules`.

## Notes
- `README.md` is not guaranteed to be up-to-date; prefer actual config files as source of truth.
- `frontend/src/types/generated.ts` is auto-generated — never edit manually.
- UI file sizes evolve quickly; the tree above is the reviewed 2026-08-11 snapshot. Prefer `wc -l` over copying these figures into new design decisions.
- The former hot files `backend/src/models/mod.rs`, `backend/src/api/audit.rs`, `backend/src/api/projects.rs` and `backend/src/api/discussions.rs` are now module directories (`models/`, `api/audit/`, `api/projects/`, `api/discussions/`). Measure current sizes with `wc -l` rather than trusting a figure here.
- DiscussionsPage split (2026-03-28): ChatHeader, ChatInput, DiscussionSidebar, NewDiscussionForm, MessageBubble, SwipeableDiscItem and AgentQuestionForm. Since 0.9.4, `MarkdownComposerTools` and `AgentSwitchPicker` keep editor and agent × tier behaviour consistent across new-discussion, chat, Quick Prompt and workflow surfaces.
- CSS system: `src/styles/` (tokens, utilities, components) + per-page CSS. ~319 inline styles remain (dynamic only).
- TTS/STT logic extracted into `lib/tts-*.ts` and `lib/stt-*.ts` modules (7 files, ~400 lines total). Web Workers for WASM inference run off the main thread.
- Shared constants (AGENT_COLORS, AGENT_LABELS) extracted to `lib/constants.ts` — imported by Dashboard and WorkflowsPage.
- Frontend tests live in `__tests__/` directories alongside source. See `docs/testing-quality.md`; do not hard-code a suite count here because CI changes it continuously.
- Shell tests live in `tests/bats/`. See `docs/testing-quality.md`.
- CI pipeline: `.github/workflows/ci-test.yml`, the fast loop (`ci-test` label: backend clippy, nextest + coverage, frontend tsc/test, shell bats, security scan), and `.github/workflows/ci-build.yml`, the app builds (`ci-build` label, required before merge: portability, desktop crate, Windows exporter); a push to main only builds and saves the shared caches in those two workflows, and a release tag reruns neither. Desktop build: `.github/workflows/desktop-build.yml`.
- `templates/` directory contains the project documentation template files (docs/ skeleton, CLAUDE.md, .cursorrules, etc.) mounted at `/app/templates:ro` in Docker.
- `backend/src/acp.rs` (KT-542) and `backend/src/http_transport.rs` (KT-545) are top-level modules (siblings of `agents/`, `api/`, `core/`, `db/`) not yet reflected in the tree snapshot above: `acp.rs` owns the ACP control-plane boundary, `http_transport.rs` owns the OpenAI-compatible HTTP chat codec/capability-gate seam shared by LiteLLM/NVIDIA/Custom connections. See `docs/design/adr-003-acp-control-plane.md` / `docs/design/adr-004-http-transport.md`.
