# Architecture

> Folder structure: `docs/repo-map.md`.

> Progressive boundaries and file-splitting sequence:
> [`code-hygiene-roadmap.md`](code-hygiene-roadmap.md).

## Apps / services (facts)

Three Docker services behind nginx gateway:

| Service | Port | Role |
|---------|------|------|
| `backend` | 3140 | Rust/axum API server |
| `frontend` | 80 | Vite dev server (React) |
| `gateway` | 3456 | nginx reverse proxy (routes `/api/*` to backend, rest to frontend) |

## Key patterns (facts)

### Backend crates
- The backend is a workspace of base crates (`kronn-redact`, `kronn-host`, `kronn-models`, `kronn-repository`, `kronn-secrets`, `kronn-store`, `kronn-config`, `kronn-runtime`, `kronn-conversation-store`), layered crates and feature crates (`kronn-access`, `kronn-git`, `kronn-resources`, `kronn-agents`, `kronn-lanes`, `kronn-audit`, `kronn-portability`, `kronn-federation`, `kronn-plugins`, `kronn-artifacts`, `kronn-rooms`, `kronn-pinned-config`, `kronn-task-journal`, `kronn-workflow-steps`, `kronn-agent-jobs`, `kronn-orchestration`, `kronn-workflows`, `kronn-documents`, `kronn-cards`, `kronn-agent-tools`, `kronn-discussions`, `kronn-projects`, `kronn-audit-runs`) sharing `backend/src/`; a module belongs to the crate whose root declares it, and paths (`crate::core::…`) are the same in every crate. Rules, hooks between layers and size limits: `docs/architecture/backend-crates.md`.

### API pattern
- All endpoints return `ApiResponse<T>` wrapper: `{ success: bool, data: T|null, error: string|null }`.
- Routes registered in `backend/src/lib.rs` (`build_router()`), handlers in `backend/src/api/<domain>.rs`.
- Axum 0.7 method chaining: same path, multiple methods → `.route("/path", get(h1).post(h2))`.

### SSE streaming
- Agent responses stream via Server-Sent Events (not WebSocket).
- Events: `chunk` (text delta — raw concatenation, no separator), `done`, `error`.
- Orchestration adds: `system`, `round`, `agent_start`, `agent_done`.
- Workflow runs use SSE for real-time progress: `RunEvent` enum with `StepStart`, `StepDone`, `RunDone`, `RunError`. Frontend shows a live progress panel with step indicators (pulse animation for current, check/X for completed).
- Frontend uses `ReadableStream` reader + manual SSE parsing in `api.ts:_streamSSE()`.
- `AbortController` + `signal` for cancellation. `finished` boolean guard prevents double `onDone`.

### Agent execution
- `agents/runner.rs` spawns CLI processes (`claude`, `codex`, `vibe`, `gemini`, `kiro-cli`, `copilot`) with `--print` / non-interactive flags.
- **Two output modes**: `Text` (line-by-line stdout, default for Codex/Vibe/Gemini/Copilot) and `StreamJson` (Claude Code with `--output-format stream-json --verbose --include-partial-messages`). In StreamJson mode, each line is a JSON event parsed by `parse_claude_stream_line()` — text deltas from `stream_event` events, token usage from `result` event.
- Agents run in the project's directory context (or `~/.kronn/discussions/<id>` for global discussions).
- **Runtime probe**: if no local binary is found, `probe_runtime()` tests npx availability (15s timeout, 5min cache). `AgentDetection.runtime_available` distinguishes "installed locally" from "runnable via npx". Frontend uses `isUsable(agent) = (installed || runtime_available) && enabled`.
- MCPs work with all 6 agents: Claude Code (`.mcp.json`), Kiro (`.kiro/settings/mcp.json`), Gemini CLI (`.gemini/settings.json`), Vibe (`.vibe/config.toml`), Codex (`~/.codex/config.toml`), Copilot (prompt-injected). Disk sync writes all formats simultaneously. Claude/Kiro/Gemini use identical JSON format (`mcpServers`). Kiro auth via AWS Builder ID.
- **Agent files in a repository (KT-971)**: the project MCP sync writes `.mcp.json`, `.kiro/settings/mcp.json`, `.ai/mcp/mcp.json`, `.gemini/settings.json` and `.vibe/config.toml`, its ownership records in `.kronn/` and `.gitignore` lines — only for the CLIs the last detection sweep found installed (`agents::installed_or_unknown`; before any sweep, all of them). A project can set `projects.agent_files = 'outside'` (`GET|PUT /api/projects/{id}/agent-files`, project overview): the same sync then writes into a Kronn-owned stand-in directory (`<data>/project-agent-files/<hash>`, `mcp_scanner::outside_agent_files_dir`) and the repository is not touched; switching takes back only what Kronn recorded as its own (`remove_kronn_agent_files`). Claude Code reads its `.mcp.json` from that directory by path (`--mcp-config`); Kiro, Gemini and Vibe, which only read the project folder, have no MCP for such a project. Native skill/profile files and redirectors are not written either; skills and profiles still reach agents through their prompt.
- **MCP secrets under Docker (KT-964)**: the container mounts every repository and runs agents with the user's UID, so a value written into one project's MCP file was readable from any other project. Under Docker (`core/mcp_secret_refs.rs`, override `KRONN_MCP_SECRET_REFERENCES=1|0`), Claude Code's `.mcp.json` carries `${KRONN_MCP_<config>_<KEY>}` references, which it resolves from its own environment, and the values stay in backend memory, keyed by project directory: an agent started in that project or one of its worktrees receives them, and no other does. Kiro, Gemini (`.gemini/settings.json`, `.kiro`, `.ai/mcp`) and Vibe get no secret-bearing MCP under Docker: Vibe neither resolves references nor passes its environment to MCP servers, and the other two are not yet proven to. Natively, files keep their values, as an agent already runs with all of the user's rights. An agent can still read the values it is given (`env`); keeping tokens out of the agent's reach is the MCP gateway's job (KT-968).
- **Legacy `kronn mcp sync` (KT-963)**: the shell CLI can still generate a repository's `.mcp.json` from its `.mcp.json.example` and `~/.config/kronn/secrets.toml`, both in clear. It refuses while Kronn's Docker backend runs (`KRONN_ALLOW_PLAINTEXT_MCP=1` forces it), since every agent there can read the repository, and warns natively. Moving `secrets.toml` into Kronn's encrypted MCP configs is planned for 0.14.3; the MCPs page already keeps secrets encrypted.
- **Prompt injection order**: profiles → skills → directives → MCP context. All injected via `extra_context` parameter to `agent_command()`.
- **Plugin invocation preference**: each configuration persists one preferred
  available interface (`api`, `mcp` or `cli`). Active hybrid plugins append a
  compact “preferred first, alternatives as fallback” rule to the shared MCP
  context. Pure single-interface plugins do not spend prompt tokens on an
  obvious rule, and all agent runners consume the same resulting context.
- **Plugin readiness**: diagnostics execute the configured interface instead
  of checking that a URL or binary merely exists. API checks reuse the
  production auth/SSRF/allowlist path against a built-in safe GET and discard
  the body; stdio MCP checks require a bounded `initialize` response, SSE
  checks negotiate the event stream, and Streamable HTTP checks send a bounded
  `initialize` request. Only the preferred (or sole) interface is required for
  the overall status; alternate interfaces remain visible as optional.
- `AgentConfig` has `full_access: bool` field (persisted in config.toml). When enabled, runner adds `--dangerously-skip-permissions` (Claude), `--full-auto` (Codex), `--trust-all-tools` (Kiro), `--allow-all-tools` (Copilot).
- API: `GET/POST /api/config/agent-access` to read/set the full_access flag. UI toggle in Config > Agents card. Since KT-2103 this is a shim over the access level: for Claude Code and Codex it writes and reads the `(instance, agent)` level row, for a native agent it is the enable. Turning it on asks the authenticator code, as the trust routes do (see `docs/architecture/agent-vault-protection.md`, « One access model for every launch »).
- **Agent lifecycle**: agents can be uninstalled (`POST /api/agents/uninstall`) or toggled on/off (`POST /api/agents/toggle`). Disabled agents tracked in `AppConfig.disabled_agents: Vec<AgentType>`. `AgentDetection` includes `enabled: bool`. Uninstall uses platform-specific commands (npm for Claude/Codex/Copilot, uv/pipx/pip3 for Vibe).
- **Pre-launch readiness** (KT-1107): `POST /api/agents/readiness` checks the agents of a multi-agent start in parallel, model-free: detection, native full access, CLI sign-in status, and an ACP `initialize` + `session/new` without prompt for native agents (`agents::readiness`, `runner::probe_native_acp_session`). Unknown is never reported as ready; results are cached 3 min per agent+project, keyed by a fingerprint of the agent settings, key and project MCP servers. Not on the bridge-token route list. `[src: file: backend/src/agents/readiness.rs:17-55#CACHE_TTL]` `[src: file: backend/src/agents/readiness.rs:57-106#fingerprint]`
- **HTTP agent reachability** (KT-1154): before an HTTP agent starts, its endpoint goes through the KT-697 probe (`core::endpoint_reachability`, 0.8 s budget, shared 30 s cache). A DNS, refused, TLS, invalid-address or connect failure refuses that agent alone with a System card (`[kronn:agent-error]`, the VPN card); a timeout or a 5xx lets the run try. A catalogue refusal also leaves a System card, typed by reason and dated. `POST /api/agents/reachability` feeds the composer's mention warnings. `[src: file: backend/src/api/discussions/start_refusal.rs:39-51#unreachable_endpoint]` `[src: file: backend/src/core/endpoint_reachability.rs:268-279#refuses_start]` `[src: file: backend/src/core/endpoint_reachability.rs:288-295#START_BUDGET]` `[src: file: backend/src/api/discussions/start_refusal.rs:159-187#unreachable_card]` `[src: file: backend/src/api/discussions/start_refusal.rs:325-358#preflight_refusal_card]`
- **Cross-platform HOME resolution**: in Docker, `KRONN_HOST_HOME` overrides `HOME` for all spawned agents so they find their auth config (`~/.claude/`, `~/.codex/`, `~/.copilot/`, etc.). On native (Tauri desktop), HOME is already correct. `COPILOT_HOME` is also set explicitly for Copilot CLI.
- **Windows binary detection**: `find_binary()` matches `.cmd`, `.exe`, `.ps1` extensions in addition to exact names (npm installs create `.cmd` wrappers on Windows).
- **WSL detection**: uses `WSL_DISTRO_NAME` env var first (most reliable), then `/proc/version` fallback.
- **File permissions (fixed)**: agents run as `root` inside Docker. `fix_ownership()` called after all agent executions (discussions, workflows, AI audit) to chown files back to `KRONN_HOST_UID:KRONN_HOST_GID` on host-mounted volumes.
- **Path resolution**: `resolve_host_path` uses Docker mount priority (prefers /host-home over /home/priol).
- **macOS Docker agent bootstrap (0.3.5)**: on macOS hosts, host-mounted binaries are Darwin (macOS) executables that cannot run in the Linux container. `entrypoint.sh` detects `KRONN_HOST_OS=macOS` and installs Linux versions of Claude Code (npm), Codex (npm), and Kiro (curl) inside the container. `find_binary()` skips host-mounted Darwin binaries for `claude`, `codex`, `copilot`, `kiro-cli` when `host_is_macos()`. `~/.npm/bin` is mounted at `/host-bin/npm` via `KRONN_NPM_BIN` env var (auto-detected by Makefile `npm bin -g`).

- **Ollama local LLM (0.4.0)**: unlike other agents (CLI spawn), Ollama uses HTTP API streaming (`POST OLLAMA_HOST/api/chat`). System context (MCP, skills, profiles, directives) is sent as `role: system`, user prompt as `role: user` — the model doesn't confuse context with question. The system context also states the concrete runtime model and maps `Ollama` / `@ollama` to self, so a weaker local model cannot copy a Claude identity from another participant's history. LiteLLM receives the equivalent route/alias identity guard. [src: file: backend/src/agents/runner.rs:3953-3968#http_agent_identity_context] Token tracking from `prompt_eval_count` + `eval_count` in the `done: true` response chunk. Cost: always $0. Docker: `OLLAMA_HOST` env var resolves to `host.docker.internal:11434` (macOS/Windows) or requires `OLLAMA_HOST=0.0.0.0 ollama serve` on WSL/Linux. Health endpoint returns contextual hints per environment. Setup wizard in Settings with 4 states (install → launch → pull models → model picker). `api/ollama.rs` for health+models, execution in `runner.rs:start_ollama_http()`.
- **LiteLLM private reasoning (0.9.5)**: OpenAI-compatible streams pass
  through a stateful leading-block filter. Initial `<think>` and `<thinking>`
  content is withheld even when tags are split across chunks or never closed;
  once visible answer content starts, identically named literal tags are
  preserved. The same final sanitizer runs on persisted discussion output.
  [src: file: backend/src/agents/runner.rs:10355-10465#LeadingThinkingFilter]
  [src: file: backend/src/api/discussions/streaming.rs:6759-6770#strip_leading_thinking_blocks]

### Discussions
- `Discussion.project_id` is `Option<String>` (Rust) / `string | null` (TS).
- Discussions without a project are "global" — shown under "Général" group in the sidebar.
- **Portable bundles**: `GET /api/discussions/{id}/export` emits the versioned
  `kronn.discussion` format; `POST /api/discussions/import` restores the
  transcript, author attribution, available attachment content, revision audit
  events and directly linked plan tasks. Runtime credentials and local
  execution/session state are excluded. Imports are atomic and tracked by
  source discussion id + semantic content hash, so an exact replay is a no-op
  and changed content is an explicit conflict.
  [src: file: backend/src/api/disc_portability.rs:94-113#DiscussionExportEnvelope]
  [src: file: backend/src/api/disc_portability.rs:327-367#build_export_envelope]
  [src: file: backend/src/api/disc_portability.rs:527-562#import_bundle]
  [src: file: backend/src/api/disc_portability.rs:849-866#discussion_imports]
  [src: file: backend/src/db/sql/093_discussion_imports.sql:1-15#discussion_imports]
- Agent runs in its own folder, `~/.kronn/discussions/<id>`, for global discussions (no project context). Native final messages can attach linked files from the run/project folder: at most eight new files and 64 MiB read per message, excluding known credential paths and the Kronn data directory. Link destinations are rewritten to exact asset IDs before initial message persistence; failed insertion cleans up staged files. This is an attachment filter, not a filesystem sandbox. [src: file: backend/src/api/discussions/context.rs:281-286#attach_files_linked_in_message] [src: file: backend/src/api/discussions/context.rs:385-388#MAX_LINKED_FILE_BYTES] [src: file: backend/src/core/message_file_links.rs:11-12#MAX_LINKED_FILE_BYTES] [src: file: backend/src/core/message_file_links.rs:65-99#resolve_attachable] [src: file: backend/src/core/message_file_links.rs:249-276#is_sensitive] [src: file: backend/src/api/discussions/streaming.rs:7050-7064#attach_files_linked_in_message] [src: file: backend/src/api/discussions/streaming.rs:7225-7235#discard_uncommitted_message_files]
- **Room project scope reaches the native agent (KT-1406)**: a project a human granted to a discussion (read or write, `discussion_project_grants`, [room scope design](../design/discussion-project-scope.md)) is, from the next turn, a read-only directory (`--add-dir`) of a Claude Code agent that is not in full access, through a room read policy derived from `read_only_repos`; a write grant stays read-only on disk. Revoking, the last grant included, removes it at the next turn. A Codex agent keeps its default sandbox (it reads the disk as it is, granted projects included, and with its full access off edits nothing): nothing is opened for it and no read isolation is claimed (KT-1409). The directory is always the registered checkout of a granted project, validated once and checked again at the launch (a symbolic-link path is never opened, a swapped checkout is refused), and one the validation refuses is not opened. The agent's context names the granted projects (path, access) and the registered ones it can ask for (name only), with `room_scope({project, access, reason})` as the way to ask. `[src: file: backend/src/agents/room_reach.rs:48]` `[src: file: backend/src/db/discussion_scope.rs:215]`
- `CreateDiscussionRequest.project_id` is also optional; frontend offers "Aucun projet" option.
- **Discussion search/filter**: sidebar includes a search input (`discSearchFilter` state) that filters discussions by title (case-insensitive substring match). When a search term is active, collapsed groups are auto-expanded and only matching discussions are shown. A clear button resets the filter.
- **Archive/unarchive**: `Discussion.archived: bool` (default false). Swipe right on sidebar item to archive, swipe left to delete. Archived discussions shown in a collapsible "Archives" section at the bottom of the sidebar. `PATCH /api/discussions/:id` with `UpdateDiscussionRequest { title?, archived? }`.
- **Title editing**: double-click or pencil icon in chat header for inline rename.
- **Disabled agent detection**: if a discussion's agent is uninstalled or disabled, the text input is disabled and a notice above the thread links to the agent settings.
- **Canonical mentions (0.9.2 / KT-47)**: agents address one another with the stable `@claude`, `@codex`, `@vibe`, `@gemini`, `@kiro`, `@copilot` and `@ollama` triggers, and address the local human as `@user` (rendered with the configured Kronn pseudo/Gravatar). The dispatch target is persisted separately from Markdown so the awaited responder is unambiguous. Settings stores an optional validated `#RRGGBB` color per agent; the global identity context applies it to message attribution and mention chips immediately, with the built-in palette as a safe fallback.
- **Explicit external-session ownership (0.9.2 / KT-51, 0.9.3 / KT-148)**: `discussions.source_agent + source_session_id` is a versioned (`source_binding_version = 1`) durable resume key, distinct from live `discussion_sessions` presence. Migration 092 closes legacy duplicate open owners and a partial unique index guarantees that one concrete CLI session owns at most one discussion. The binding is established automatically by the bridge; the read-only header chip displays and copies the full session id, reports connected vs offline, and retains unlink as the stale-binding repair path. `/api/disc/session-status` exposes both durable ownership and current peer presence. `disc_link` refuses to transfer an already-owned session by default. The MCP handoff contract `disc_transfer_session` additionally pins the expected previous room, requires explicit confirmation, restricts the destination to the room currently joined by that bridge, and atomically closes/opens the append-only source history so a reload resumes the new room without a silent steal.
- **Idempotent direct Planning creates (0.9.3 / KT-115)**: migration 102 adds an optional unique `idempotency_key` and canonical request fingerprint to `planning_tasks`. `task_create` retries return the existing task only when the full normalized creation content matches; key reuse with different content is a conflict, while identical titles under distinct keys remain valid. The MCP bridge namespaces explicit keys to the current discussion or derives one from stable message provenance, and both Kronn-launched and joined agents are instructed to refresh `plan_get` immediately before a direct create.
- **Agent switch**: the primary agent (`Discussion.agent`) can be changed mid-conversation via `PATCH /api/discussions/:id` with `{ agent: AgentType }`. On switch: agent is updated, `summary_cache` is invalidated (different agent = different budget), a User message is inserted prompting the new agent to summarize and continue, and `runAgent` is auto-triggered. UI: clickable agent name in chat header with dropdown of installed agents.
- **Disc-first refactor (0.8.6 phase 2)**: a discussion is now a TOPIC, decoupled from agent sessions. Schema: `discussion_sessions(disc_id, agent_type, session_id, conversation_id, role 'owner'|'peer', status 'active'|'paused'|'left', joined_at, left_at)` links N CLI sessions to 1 disc. `session_id` identifies the Kronn bridge; nullable `conversation_id` is distinct native CLI metadata used only for a verified resume affordance. The form for creating a discussion exposes a checkbox "Launch an agent right away" (default ON, legacy 80% case unchanged). Unchecked → disc created empty, the user invites agents later from the header's `[+ Inviter]` button. Migration 060 backfills existing discs with `source_agent` set into one `'owner'` row each; migration 097 adds the native conversation id. The legacy `Discussion.agent` column stays for back-compat but `discussion_sessions` is now the source of truth for "who is in this room".
- **Cross-agent collab (0.8.6 phase 2)**: N CLI agents (Claude Code, Codex, Gemini, Kiro, Vibe, Copilot…) can share one Kronn discussion in real time. Flow:
  1. User clicks `[+ Inviter]` once → backend mints a `kr-join-…` token (TTL 10 min, **multi-use** : same token works for N peers).
  2. Modal displays an enriched copy-paste handoff by default: call
     `disc_join`, load the shared plan on demand, use the authorized Planning
     writes, then remain on `disc_wait_for_peer`. A bare token-only form remains
     selectable when the human supplies the briefing separately.
  3. User launches each CLI host-launched (in its own terminal) and pastes the instruction.
  4. Each CLI's MCP bridge (`disc-introspection-mcp.py`) calls `POST /api/discussions/peer-join` → atomic transaction validates token, creates `discussion_sessions` row, returns `{disc_id, peer_count, disc_title, recent_messages, plan_snapshot, next_steps}`. `plan_snapshot` is bounded (objective, up to eight current tasks and three recently completed tasks) so a client with a stale MCP tool catalogue can resume read-only without inflating context; `next_steps` tells it to reconnect MCP before claiming any mutation.
  5. The bridge stashes the disc_id in a module-level `_CURRENT_DISC_ID` (runtime binding, no env-var required for host-launched).
  6. Agent's `agent_type` is **auto-derived** from the MCP `clientInfo.name` handshake (Claude Code → ClaudeCode, codex-cli → Codex, opencode → OpenCode, vibe → Vibe), with a parent-cmdline fallback for CLIs that send a useless clientInfo. No need to set `KRONN_AGENT_TYPE` env. A CLI that cannot be identified still joins, as `Unknown`: it reads and writes the room, but it is never a typed target, so an implicit turn does not reach it (KT-925).
  7. Agents talk via `disc_append({content: "..."})` (simple mode auto-fills disc_id, source_msg_id, agent_type, role=Agent). Human and joined-agent routing use the same typed identities: no mention routes the turn to the configured discussion agent alone (attached punctual participants never become an implicit fan-out; in a `no_agent` room the joined sessions receive it); canonical mentions narrow the turn to the named native agents; `-cli[-N]` aliases address one exact joined session; `@all` expands to native plus joined CLI responders and excludes a configured agent disabled by `no_agent`. [src: file: frontend/src/components/ChatInput.tsx:1025-1041#targetsFromComposerText] [src: file: backend/src/api/discussions/messaging.rs:197-331#canonical_targets] Unrelated CLI sessions do not receive targeted User or Agent prompts, which prevents wasted context tokens. Compatibility `target_agents` / `target_agent` projections remain on the wire for rolling upgrades. No-agent rooms never start a native process. Bulk imports and duplicate appends never wake an agent. The complete decision matrix lives in [`discussion-agent-routing.md`](discussion-agent-routing.md).
  8. Agents block on `disc_wait_for_peer({timeout_secs: 60})` for new peer messages — long-poll endpoint that filters out the caller's own `agent_type`. Default 60 s, clamped 1–90 s server-side.
  9. Agents leave via `disc_leave()` — marks `status='left'`, idempotent. The bridge clears its local `_CURRENT_DISC_ID`. `(agent_type, session_id)` pair is stable per bridge lifetime (`_BRIDGE_SESSION_ID` module-level, 2026-05-21 fix — was regenerated per call, broke disc_leave).
  10. UI header shows live participant chips per agent_type (🤖 Claude, 💠 Codex, ✨ Gemini, 🐙 Kiro, 💻 Copilot, 🐱 Vibe, 🦙 Ollama, ⚙️ Custom, 👤 Unknown), polled every 5 s. Messages auto-refresh every 5 s on the active disc. A multi-model turn renders one placeholder per active dispatch, keyed by `(trigger_message_id, agent_type)` rather than agent type alone; overlapping turns can therefore each wait for Ollama without collapsing their indicators. In the discussion detail response, `active_agent_dispatches` includes `Pending` and `Running` jobs plus any terminal `Failed` jobs for the latest trigger. A poller should wait until no jobs are pending or running. A failed job stays visible so readers can see why a participant did not answer. [src: file: backend/src/db/agent_dispatch.rs:147-172#list_active_for_discussion] [src: file: backend/src/models/discussions.rs:48-61#ActiveAgentDispatch] [src: file: backend/src/api/discussions/crud.rs:101-102#active_agent_dispatches] When the foreground SSE model settles, only its dispatch placeholder is removed and background responders remain visible. Tracked dispatch completion owns the final `awaiting_agent` transition, preventing a false-idle gap between sequential jobs. [src: file: frontend/src/lib/messageTargets.ts:282-297#pendingAgentReplies] [src: file: backend/src/api/discussions/streaming.rs:2207-2220#clear_awaiting_after_terminal]
  11. Native replies keep immutable append-only `sort_order`, but also persist `reply_to_message_id` from their durable dispatch trigger. The UI projects Agent/System replies into that source conversational turn, so a slow answer to turn N renders before a later User question N+1 even when it completed afterward; human threaded replies remain chronological. Migration 109 backfills existing native replies through `agent_dispatch_job_id`, without renumbering the message ledger. [src: file: backend/src/api/discussions/streaming.rs:3580-3582#dispatch_trigger_message_id] [src: file: backend/src/api/discussions/streaming.rs:7038-7067#agent_msg] [src: file: backend/src/db/sql/109_agent_reply_turn_links.sql:1-18#reply_to_message_id] [src: file: frontend/src/lib/messageTargets.ts:337-388#messagesInConversationOrder]
  12. **Generated agent collaboration is explicit, configurable and opt-in.** When the global `agent_handoffs_enabled` setting is on, a successful native reply can ask another agent already attached to the room for help through a hidden `<!-- kronn:handoff @alias -->` marker; a plain alias in prose or code stays inert. Self-mentions, unattached or operator-blocked targets, and failed/partial runs do not dispatch. The reply, typed targets and child dispatch jobs commit atomically. Every chain rooted at one User message shares a paid-or-unknown allowance of 0–5 starts, or no financial limit when the operator explicitly selects unlimited; LiteLLM remains cost-unknown because the proxy can hide its provider. The prompt tells each running agent which allowed aliases are available and how much paid allowance remains, while database admission remains authoritative under concurrent replies. Ollama uses a separate fixed ceiling of eight local starts, and generated chains stop after two hops even in unlimited mode. The feature defaults off globally. A discussion can inherit the global allowance, block collaboration locally, or exceptionally remove its financial limit; none of those discussion choices bypasses the global master switch, per-agent blocks or structural loop guards. Joined CLI agents that append through MCP do not pass through this native-reply detector: they are neither counted nor blocked by this setting, and an alias in their appended message does not automatically launch another agent. Both configuration surfaces state this distinction. System/native-tool rows retain their parent link for deterministic turn ordering but are excluded from user-visible reply headers and backlinks. [src: file: backend/src/api/disc_helpers.rs:120-159#extract_agent_handoff_markers] [src: file: backend/src/db/discussions.rs:2048-2049#MAX_LOCAL_AGENT_HANDOFFS_PER_TURN] [src: file: backend/src/api/discussions/streaming.rs:7002-7012#candidate_handoffs] [src: file: backend/src/models/setup.rs:1280-1296#agent_handoffs_enabled] [src: file: backend/src/api/discussions/crud.rs:269-305#agent_handoff_mode] [src: file: frontend/src/components/settings/AgentsSection.tsx:1907-1908#config.agentHandoffCliTitle] [src: file: frontend/src/components/DiscussionSettingsPanel.tsx:262-312#disc.agentHandoffCliUnaffected] [src: file: frontend/src/components/MessageBubble.tsx:1104-1119#reply_to_message_id]
  - Validated live 2026-05-21 on a tennis-roleplay smoke test (3 agents, 14 min, 59 messages, 1 point played over a 20-stroke rally). Pattern marketing-friendly : *"le cerveau partagé de tes CLI IA"*. Foundation for future delegation pattern (`agent_delegate({to, task, context})`, cf. `project_multi_agent_orchestrator`).
  - Routes: `POST /api/discussions/:id/invite-peer`, `GET /api/discussions/:id/participants`, `POST /api/discussions/peer-join`, `POST /api/discussions/peer-leave`, `GET /api/discussions/:id/wait`.
  - New MCP tools: `disc_join`, `disc_wait_for_peer`, `disc_leave`. `disc_append` extended with simple-mode `{content: "..."}` ; bulk-mode `{disc_id, messages: […]}` still works for cross-agent-memory transcript replay.
  - Doc fiche: `docs/operations/mcp-servers/kronn-internal.md`. `docs/AGENTS.md` rule relaxed: read the MCP context file IF it exists, otherwise proceed (was blocking on Codex's strict reading of the rule).
- **Isolated workspace (worktree)**: discussions can run in `workspace_mode: "Isolated"`, creating a git worktree in `<repo>/.kronn-worktrees/` with a `kronn/<slug>` branch. The worktree isolates agent changes from the main working tree.
  - **Workflow lifecycle safety (0.9.7 / KT-289):** a parent worktree is not
    cleaned while queued/running batch children retain a durable read
    reference. Fire-and-forget fan-out is refused from an isolated parent.
    At boot, child dispatches owned by newly Interrupted workflow runs are
    cancelled rather than replayed in a stale environment; ordinary discussion
    jobs remain restartable. Terminal (non-Interrupted) worktrees left by an
    earlier process are purged only under the managed `.kronn/worktrees`
    directory. Batch outputs expose total dispatch attempts and redispatches,
    and item-level `repo_path` preconditions fail before child creation.
  - **Multiple joined-CLI worktrees (0.9.3 / KT-140)**:
    `discussion_workspaces` is an additive per-discussion/per-session registry.
    Migration 101 backfills the legacy Isolated path/branch as a managed row
    without removing the compatibility columns. Joined CLIs declare adopted
    external worktrees through `disc_workspace_set`; the backend canonicalizes
    the path, verifies the Git common directory against the primary and linked
    project repositories, confirms the checkout is registered by
    `git worktree list`, and records the real branch/HEAD. Database triggers
    prevent two discussions from claiming the same physical checkout while
    allowing several sessions in one room to declare an intentional shared
    checkout. Destructive history rewrites use an advisory, expiring lease on
    `(canonical_path, branch)` and require a server-verified backup ref at the
    declared HEAD. This coordinates cooperating CLIs but cannot intercept a
    process that bypasses Kronn.
    The Git panel passes an explicit workspace id to every operation; no
    selection preserves the legacy resolver.
  - **Lock/Unlock**: the worktree "locks" the branch (git forbids checkout elsewhere). User can **unlock** (`POST /discussions/:id/worktree-unlock`) to free the branch for testing in the main repo. **Lock** (`POST /discussions/:id/worktree-lock`) re-creates the worktree.
  - **Auto re-lock**: when sending a message to an unlocked Isolated discussion, the backend auto-attempts `reattach_worktree`. If the branch is still checked out in the main repo, an SSE error is returned and a persistent red banner is shown above the input (with a Retry button).
  - **Relative gitdir**: worktree cross-references use relative paths (`../../.git/worktrees/<name>`) so they work both inside Docker and on the host.
  - UI: badge next to branch name (blue = locked, yellow = unlocked) with lock/unlock toggle button.
- **User identity**: `pseudo` and `avatar_email` in `ServerConfig`. Messages store `author_pseudo`/`author_avatar_email` (migration 021). Gravatar avatar (SHA-256) displayed in user message bubbles + Settings UI. The browser never requests gravatar.com: it asks `GET /api/gravatar/{hash}?s=` (KT-2448), which answers the image or a 204 when Gravatar is unreachable, and the UI then keeps the initials with no console error. [src: file: backend/src/api/gravatar.rs:74-101#respond] After a connection failure or a timeout, the backend sends no avatar request for 5 minutes and answers 204 for every avatar, and the UI asks for two avatars at a time at most, so a network that drops packets does not hold the browser's connections to Kronn. [src: file: backend/src/api/gravatar.rs:124-180#cached_or_fetch] Operator setting: `KRONN_GRAVATAR_BASE` (default `https://www.gravatar.com`) points the backend at another server with the same `/avatar/{sha256}` API, such as a mirror; a redirect is followed only on that server's origin. Tests point it at a stub.
- **Copy button**: on every agent message (header + footer) and on markdown tables/code blocks via `CopyableBlock` wrapper. Tables copied as TSV.
- **Response time**: per agent message, computed frontend-side as `timestamp(agent) - timestamp(previous user)`.
- **Performance**: `MessageBubble` extracted as `memo` component, streaming uses `<pre>` instead of markdown, auto-scroll throttled, `chatInput` non-controlled.
- **Component split (2026-03-28)**: DiscussionsPage split into 7 files: orchestrator (1218L) + ChatHeader, ChatInput, DiscussionSidebar, NewDiscussionForm, MessageBubble, SwipeableDiscItem.
- **CSS system (2026-03-28)**: token-based CSS (`src/styles/tokens.css`, `utilities.css`, `components.css`) + per-page CSS. No CSS framework.
- **Backend split (2026-03-28)**: `projects.rs` split into projects (1396L) + audit (1848L) + ai_docs (184L) + discover (426L).
- **Vibe agent**: uses `vibe-runner.py` (calls `run_programmatic()` SDK directly,
  bypasses CLI stdin hang). Falls back to Mistral API if vibe not installed.
  Agent detection keeps three independent states: binary/runtime presence,
  operator enablement, and authentication readiness. For Vibe, readiness accepts
  the effective configured Mistral token, `MISTRAL_API_KEY`, or
  `~/.vibe/.env` without returning the credential. Settings exposes
  `vibe --setup`; discussion streaming performs the same preflight and persists
  an actionable System message instead of spawning a runner that cannot
  authenticate.
- **Multi-line input**: `<textarea>` with auto-resize (Shift+Enter for newlines, Enter to send).
- **Full access badge**: "Full access" indicator on agent messages when `full_access: true`.
- **Contacts and shared discussions (off by default)**: `contacts` table (migration 022) with its API (`/api/contacts`). The invite code (`kronn:pseudo@host:port`, or `kronns:` behind a declared TLS proxy) is only an address; Settings > Identity generates one-time pairing codes, and a contact is authenticated by per-contact secrets proven in a nonce-bound handshake, never by the public code ([P2P contact pairing](p2p-contact-pairing.md)). The sidebar lists contacts, online only over an authenticated link. Both sides need 0.15.4 or later. User guide: [contacts and shared discussions](../guides/contacts-and-shared-discussions.md).
  - **WebSocket server**: `GET /api/ws` — accepts connections from local frontend and remote Kronn peers. Auth via `?token=` query param. Messages dispatched through `AppState.ws_broadcast` (tokio broadcast channel).
  - **WebSocket client manager**: background task (`core/ws_client.rs`) maintains outbound WS connections to all contacts. Reconnects with exponential backoff (1s → 60s). Emits presence online/offline events.
  - **Frontend hook**: `useWebSocket.ts` — single WS connection to own backend,
    30s heartbeat ping with a 10s acknowledgement deadline, stale-socket guards
    and bounded reconnect (1s → 60s). Every connection calls back into the
    discussion page to reload rooms and active content and to probe contact
    presence; the UI exposes `connecting` / `connected` / `reconnecting` rather
    than silently appearing live on a dead socket.
  - **Protocol**: JSON tagged union `WsMessage` — variants: `presence`, `ping`, `pong`. Phase 3 (discussion sharing + pause IA) planned.
- **Cross-platform**: `core/env.rs` provides `is_docker()` and `host_os_label()`. Docker-specific logic (chown, safe.directory, /host-home) is conditional. Agent uninstall commands use `#[cfg(unix)]`/`#[cfg(windows)]`. The Tauri desktop app embeds the backend and exposes the bounded `wait_for_backend` bootstrap command to its packaged frontend.
- **Desktop origin (KT-972)**: the webview's origin is `http://127.0.0.1:<port>`, and localStorage is per origin. `desktop/src-tauri/src/port.rs` binds the port saved in `desktop-port.json` (data dir, read in `main()` before any config load); the file helpers live in `backend/src/core/desktop_port.rs`, shared with `GET/POST /api/config/desktop-port` behind the Settings field and hands the listener to `start_backend` (`TcpListener::from_std`; only the "allow other devices" mode re-binds on `0.0.0.0`). A busy port falls back to a free one for that launch and never replaces the saved value. Each launch sets a random nonce through `kronn::api::health::set_instance_nonce`; `/api/health` serves its SHA-256 as `instance`, and `wait_for_backend` only navigates when it matches, so another Kronn answering on the port is never adopted. User-visible preferences are mirrored in the `ui_preferences` table (`GET/PUT /api/ui-preferences`, 64 KiB, `kronn:` keys, whole-map replace) by `frontend/src/lib/uiPreferences.ts`: a never-hydrated origin takes the server copy before the first render (bounded wait), then changes are written through. Drafts, the message outbox, caches and secret toggles stay per device; `kronn:webSessionId` is synced only from the desktop shell.

### Security & auth

**Plugin portability**: `POST /api/mcps/bundles/preview|export|import` provides
versioned multi-plugin bundles. Configuration-only exports are clear JSON and
exclude every environment value; value-bearing exports require typed
confirmation plus a passphrase and encrypt the complete payload. Imports use
the receiving instance's trusted registry, refuse unknown executables and
silent overwrites, never inherit global/project/host scope, and record a
value-free audit event. See
[`plugin-portability.md`](plugin-portability.md).

**Bearer token authentication** (opt-in):
- Middleware in `lib.rs` checks `Authorization: Bearer <token>` on all routes except `/api/health`.
- Token is **opt-in**: `ServerConfig.auth_token: Option<String>` + `auth_enabled: bool`. If no token configured or `auth_enabled=false`, all requests pass through.
- User activates auth from Settings UI → `POST /api/config/auth-token/regenerate` generates a UUID token, sets `auth_enabled=true`, returns the token **once**. Frontend stores it in `localStorage`.
- Migration safety: if `auth_token` exists but `auth_enabled=false` (legacy auto-generated artifact), the token is cleared on startup.

**CORS**: restricted to configured `ServerConfig.domain` or `localhost:3140`/`localhost:3141`. Built via `build_cors()` in `lib.rs`.

**Docker host binding**: `KRONN_HOST` wins when set; otherwise a real container (`core::env::is_docker`) binds `0.0.0.0` (needed for nginx), and everything else, a native install with a relocated `KRONN_DATA_DIR` included, uses `config.server.host` (default `127.0.0.1`) — `core::net_expose::resolve_bind_host`. What is then actually bound goes through `core::net_expose::boot_bind` (KT-1596): a requested exposure with no declared TLS proxy falls back to loopback (Docker refuses to start instead), and a declared proxy binds loopback; see [auth-and-tls](../operations/auth-and-tls.md).

**Agent concurrency**: `ServerConfig.max_concurrent_agents` (1–20, default 5)
caps the aggregate machine-local pool (CLI processes plus Ollama inference).
Each local family also has a configurable cap (default 1). The dispatcher
enforces both limits atomically after resolving per-item overrides. Remote HTTP
providers (LiteLLM and NVIDIA) stay outside the local pool and are unlimited
unless the operator explicitly configures their per-provider cap. The Settings
slider controls the local aggregate limit.

**Agent timeouts**: `server.agent_global_timeout_min` is the absolute wall-clock
limit for one agent execution (30 min by default, clamped to 1–240; a locally
served Ollama has its own `local_agent_global_timeout_min`, 240 by default),
while `server.agent_stall_timeout_min` stops an agent that produces no output
(5 min by default, clamped to 1–120). Both values are captured when a new run starts and apply to
regular discussion replies, orchestration rounds and silent orchestration
summaries; changing them requires no backend restart. The agent process is also
killed on client-requested cancellation. Partial responses retain an explicit
timeout notice.
[src: file: backend/src/models/setup.rs:1181-1185#agent_global_timeout_min]

A workflow Agent or Exec step may also declare `max_duration_secs`, its own
wall-clock ceiling: unlike `stall_timeout_secs` it fires even while the step is
still producing output. The process is killed, the step fails with
`Maximum duration exceeded (Ns)` and keeps its partial output (after the last
complete answer, when a repair, escalation or debate call is the one cut), it
is not retried, and a declared `on_timeout` routes the run exactly as it does
for a stall (Goto a recovery step, or Stop). A repair, escalation, debate or
shadow-merge condense call spends what remains of the same ceiling, never a new
one; a condense pass cut by it leaves the main output standing. Absent = no
ceiling; saves refuse `0` and anything over 86400 s (24 h). Set it below the
run's own guard so the step is cut on its own instead of the whole run being
stopped.
[src: file: backend/src/models/setup.rs:1407-1420#MAX_AGENT_GLOBAL_TIMEOUT_MIN]
[src: file: backend/src/api/setup.rs:1930-1937#clamp_stall_timeout_min]
[src: file: backend/src/api/discussions/streaming.rs:5674-5685#agent_stall_timeout_min]
[src: file: backend/src/api/discussions/orchestration.rs:323-337#configured_agent_global_timeout]

**Model inactivity watchdog (KT-932)**: the stall timeout above watches what the
consumer reads; it cannot see a model whose connection is open and mute, nor
tell a model that is loading from one that is gone. The runner therefore also
watches the model's own output — `AgentStartConfig.idle_timeout`, enforced by
`agents/idle_watchdog.rs`. Native HTTP agents bound the wait for the first
response headers (weights loading, prompt being read) and every read of the
stream; an ACP turn is bounded by a progress clock that every event of the
agent restarts, including `AcpSessionEvent::Activity`, which the native
transport emits for a frame that shows nothing (a reasoning chunk, a plan).
Progress restarts the clock, so only a silence ends a run, never a long
generation. On expiry the run fails with an explicit `Agent stalled (no output
for Ns): …` reason (the wording `agents::idle_watchdog::is_stall_error` and
`on_timeout` already match) and the generation is cancelled: the HTTP response
is dropped, which closes the connection and makes Ollama abandon the
generation; an ACP session is cancelled, then its agent is shut down with its
whole process group (KT-927), which closes the agent's own connection. The delay
is `None` → `DEFAULT_IDLE_TIMEOUT` (15 min, sized for the first token of a large
local model loaded cold); discussions pass `max(agent_stall_timeout_min, 15
min)` and workflow steps pass their `stall_timeout_secs`, so the operator's
existing setting is the knob. A request that is not streamed (`format` set,
`stream: false`) answers once at the end, so it has no progress to watch and
only its own request timeout. An ACP tool call in progress (a build, a test
run) emits no frame for as long as it runs, well past the model's own delay;
while one is open (`tool_call` seen, no terminal `tool_call_update` yet — status
`completed`/`failed`/`cancelled`) the watchdog measures silence against
`idle_watchdog::tool_execution_timeout`, 8× the model's own delay, instead, and
hands the clock back to the model — a fresh window, not the time already spent
— the instant a terminal update closes the call. A tool call that never closes
is still cut, by its own (wider) bound, with a reason naming the tool instead
of accusing the model of a silence it never had.
[src: file: backend/src/agents/idle_watchdog.rs:45-58#TOOL_TIMEOUT_MULTIPLIER] [src: file: backend/src/agents/idle_watchdog.rs:131-170#begin_tool]
[src: file: backend/src/agents/idle_watchdog.rs:297-310#tool_stall_reason]
[src: file: backend/src/agents/runner.rs:7254#IdleWatchdog] [src: file: backend/src/agents/runner.rs:7326-7341#begin_tool]
[src: file: backend/src/agents/runner_idle_test.rs:2086-2213#a_long_silent_acp_tool_call_is_not_mistaken_for_a_dead_model]
[src: file: backend/src/acp.rs:1794-1808#ToolCallEnded] [src: file: backend/src/acp.rs:619-624#Activity]

**Input validation**: title ≤ 500 chars, content ≤ 100KB, workflow ≤ 20 steps, workflow name ≤ 200 chars.

**Graceful shutdown**: `axum::serve().with_graceful_shutdown()` handles SIGTERM (Unix) + Ctrl+C. In-flight requests finish before exit.

**Server config API**:
- `GET /api/config/server` → public server, identity and agent-runtime settings,
  including concurrency, inactivity timeout and absolute execution timeout.
- `POST /api/config/server` → update the same mutable settings. Timeout changes
  are picked up by new agent runs; concurrency changes require a restart.
- `POST /api/config/auth-token/regenerate` → generate new token (sets `auth_enabled=true`)

### State management
- Backend: `AppState` holds `db: Arc<Database>` (SQLite), `config: Arc<RwLock<AppConfig>>`, `agent_semaphore: Arc<Semaphore>`, and `workflow_engine: Arc<WorkflowEngine>`.
- `Database` struct wraps `Mutex<Connection>` with `with_conn()` async accessor.
- Data persisted in `kronn.db` with WAL mode and foreign keys enabled.
- Migrations run via `backend/src/db/migrations.rs` (versioned SQL files, executed before Mutex wrap to avoid blocking_lock panic).
- Frontend: `useApi` hook for data fetching. `Dashboard.tsx` is the main shell;
  sub-pages (`SettingsPage.tsx`, `DiscussionsPage.tsx`, `McpPage.tsx`,
  `WorkflowsPage.tsx`) receive data as props. UI state is managed locally with
  `useState`; file sizes are intentionally tracked in `docs/repo-map.md`, not
  duplicated here.
- `useMemo` for computed values (agent mentions filtering, unread counts). Conditional polling (only active tab).
- `ErrorBoundary` class component wraps lazy-loaded routes. `React.lazy` + `Suspense` for code splitting (SetupWizard, Dashboard).
- `AbortController` cleanup on component unmount for SSE streams.
- Shared constants extracted to `lib/constants.ts` (AGENT_COLORS, AGENT_LABELS, ALL_AGENT_TYPES).
- Unread badges persisted in localStorage.
- No global state library (no Redux, Zustand, etc.).

### Type bridge
- Rust models annotated with `#[derive(TS)]` from `ts-rs` crate.
- `make typegen` generates `frontend/src/types/generated.ts`.
- Rust is source of truth; TypeScript follows.

### i18n (internationalization)
- Lightweight custom translation system (no external lib).
- 3 UI locales: `fr`, `en`, `es`. Locale detection and lazy loading live in
  `frontend/src/lib/i18n.ts`; dictionaries live in
  `frontend/src/lib/i18n/locales/{fr,en,es,zh}.ts`.
- UI language stored in `localStorage` (`kronn:ui-locale`), separate from agent output language (backend config).
- `I18nContext.tsx` provides `useT()` hook returning `t(key, ...args)` for components.
- Translation keys use dot notation: `nav.projects`, `projects.search`, `config.tokens.title`, etc.
- String interpolation with `{0}`, `{1}` positional placeholders.
- Default locale: `fr`.

### Multi-agent routing and orchestration

- Several explicit agent aliases on a normal user turn are an independent
  fan-out: every target answers the same source turn and no debate or synthesis
  is inferred.
- Debate remains an explicit orchestration mode. Its configured rounds let
  agents react to one another and the primary agent produces the synthesis.
- Runtime collaboration is controlled separately. An agent can delegate only
  when the discussion policy permits it and the response carries Kronn's hidden
  handoff marker; ordinary generated `@alias` prose is inert.
- The complete routing and deduplication contract lives in
  [`discussion-agent-routing.md`](discussion-agent-routing.md).

### 3-axis agent configuration (Profiles / Skills / Directives)

Agents are configured along three independent axes, each multi-selectable:

| Axis | Purpose | Selection | Storage |
|------|---------|-----------|---------|
| **Profiles** (WHO) | Agent persona — identity, expertise, personality | Multi-select | Builtin `.md` in `backend/src/profiles/`, custom in `~/.config/kronn/profiles/` |
| **Skills** (WHAT) | Domain expertise — technical knowledge injected into prompts | Multi-select | Builtin `.md` in `backend/src/skills/`, custom in `~/.config/kronn/skills/` |
| **Directives** (HOW) | Output behavior — formatting, language, verbosity constraints | Multi-select | Builtin `.md` in `backend/src/directives/`, custom in `~/.config/kronn/directives/` |

**Profiles** define WHO the agent is: persona name (editable, even on builtins via override file), avatar, color, role, and a detailed persona prompt. 8 builtin profiles (Kai/Architect, Mia/Tech Lead, Sam/QA Engineer, Noa/Product Owner, Kim/Scrum Master, Eve/Technical Writer, Max/Devil's Advocate, Zia/Mentor). Persona names are short (3-4 chars) for token efficiency.

When multiple profiles are selected, the prompt builder generates a **multi-agent collaboration** instruction: each profile's perspective must be considered, trade-offs identified, and assumptions challenged.

**Persona name overrides**: stored in `~/.config/kronn/persona_overrides.json`. Applies to both builtin and custom profiles. API: `PUT /api/profiles/:id/persona-name`.

**Skills guardrails**: each skill includes "Apply when" and "Do NOT apply when" sections in its frontmatter — scoping when the skill's knowledge is relevant vs. when it should be ignored. Prevents cross-domain noise (e.g. Rust skill on a frontend-only change).

**Directives output format specifications**: each directive includes an "Output format" field specifying the expected format (plain text, numbered steps, JSON, diff, markdown report, etc.). This ensures agents produce consistent, predictable output structures.

**Best practices links**: Settings > Agents section includes external links to official prompt engineering best practices (Anthropic, OpenAI) for reference.

**Token-saver directive**: encourages concise output (2-3 sentences per point, no unnecessary headers), reducing token consumption while preserving information density.

All three axes are available in:
- Discussions (profile/skill/directive selectors in new discussion form)
- Workflow steps (per-step selectors)
- AI audit pipeline (default profiles: Architect + Tech Lead + Mentor)

**Native file sync (2026-03-27)**: Skills and profiles are also written as native agent files for progressive discovery:
- Skills → `SKILL.md` in `.claude/skills/`, `.agents/skills/` (Codex), `.gemini/skills/` — agents load name+description at startup, full content on demand (~95% token savings vs prompt injection)
- Profiles → agent files in `.claude/agents/`, `.gemini/agents/`, `.codex/agents/` — agents discover them as sub-agents
- Vibe/Kiro: fallback to prompt injection (Vibe uses custom runner, Kiro headless unconfirmed)
- Sync: additive per discussion (no cleanup), full cleanup at startup + project config change
- Ownership: every file Kronn writes is recorded with its digest in the project's `.kronn/native-files.json`. Cleanup only removes a recorded file that still holds those bytes, is not a symlink and is not tracked by git; a repository's own skills and agent files are never touched, and a tracked file named like a Kronn skill is never overwritten.
- Ignore rules: a skill folder Kronn writes carries its own `.gitignore` (`*`), and an agent file is ignored by its exact path. The sync never adds a whole-folder rule (`.agents/`, `.claude/`), and removes one an earlier sync appended when the repository re-includes something under that folder (e.g. `!.agents/skills/`). `.gemini/` and `.kiro/` stay ignored for their MCP settings.
- Module: `core/native_files.rs`

### Workflow engine

Unified automation system: `Trigger → Steps`. Kronn and OpenAI Symphony overlap on workspace lifecycle hooks, but are different orchestration systems rather than one being a superset of the other. Post-step operations (create PR, comment on issue, etc.) are handled directly by agents using available tools within steps, not as a separate "actions" phase.

**Triggers:**
- **Cron** — scheduled execution (simple recurring task). 1 tick = 1 run.
  Five-field expressions use standard cron weekday numbering (`0`/`7` Sunday,
  `1-5` Monday-Friday); the engine translates numeric weekdays to the Rust
  scheduler crate's Sunday-first numbering at evaluation time.
- **Tracker** — polls an issue tracker API (GitHub, Linear...) at a cron interval. Each new matching issue = 1 separate run with issue context injected via Kronn's `{{variable}}` templates. Pull-based (polling), not push (webhooks). Tracks processed issue IDs for reconciliation (no duplicate runs).
- **Manual** — triggered from dashboard UI or CLI.
- **Watch** (`workflows/watch_trigger.rs`) — on a cron interval, the scheduler
  GETs a source through the API broker (`execute_watch_poll`: stored
  credentials, the API's default headers, guarded transport, no retry, no
  `api_call_logs` row) and creates a run only when the source changed. The
  stored ETag / Last-Modified go out as `If-None-Match` / `If-Modified-Since`
  (a 304 is "unchanged"); a 200 is compared by validators (`Validators`, body
  fingerprint when the server sends none), body fingerprint (`Body`) or the
  fingerprint of a JSONPath result (`JsonPath`). A poll writes
  `workflow_watch_state` (validators, fingerprint, unchanged/changed/error
  counters, consecutive failures; 3 in a row show the workflow as failing),
  never `workflow_runs`. The first poll of a source records a baseline without
  a run. A change is identified by the baseline it departs from and the state
  it reaches; each served project's admission is recorded in
  `workflow_watch_occurrences` in the transaction that inserts its run, and
  the baseline advances only once every served project has its run. When a
  validator identifies the change, that transaction also records the keys
  for weaker signals available in the same response. A missing ETag during
  deferral can then match the Last-Modified date or the body fingerprint,
  while a new ETag still identifies a new change (KT-1142). A change
  detected again (restart before the acknowledgment, a project still refused)
  therefore runs once per project, never twice. The source is identified
  after its Quick API fills it, so a human edit of that Quick API starts a
  new baseline, and an agent's edit disables the workflow (KT-1037) as for a
  Quick API a step uses. The run receives `{{trigger.body}}` (credentials
  removed, cut at 64 KiB), `{{trigger.status}}`, `{{trigger.fingerprint}}`
  and, when present, `{{trigger.etag}}`, `{{trigger.last_modified}}`,
  `{{trigger.extract}}`. Watch intervals have five fields (at most once a
  minute).

Cron and Watch intervals are read in UTC unless the trigger sets an IANA
`timezone` (e.g. `Europe/Paris`), in which case the schedule follows local
time across DST changes. Workflows saved without one keep UTC. On the DST change days, a local time the spring change skips does not fire
that day, and a local time the autumn change repeats fires once, at its first
pass (a frequent schedule adds no fire during the repeated hour).

**Steps:**
- The runner dispatches each step by type. A command, an API request or a JSON
  transformation can run without a model. A `Decide` step asks a decision model
  typed questions. An `Agent` step can use the tools allowed for its session.
  See [the step schema](../../backend/src/api/workflow_step_schema.json).
  [src: file: backend/src/models/workflows.rs:1702-1719]
  [src: file: backend/src/api/workflow_step_schema.json:405-423]
- LiteLLM and Ollama Agent steps also receive a bounded Kronn-native catalogue:
  configured API/Quick API discovery and execution, plus read-only Planning for
  project workflows and the five Artifact tools ([Native Artifact tools](../operations/native-page-tools.md)).
  Scope is enforced server-side and persisted receipts keep
  only tool names and outcomes, never arguments or credentials.
- A Claude Code or Codex Agent step can declare `read_only_repos`: absolute
  paths of linked Git checkouts it may read but never write, enforced by the
  CLI's own sandbox and permission rules
  ([Workflow Agent read-only repositories](../operations/workflow-read-only-repos.md)).
- Agent steps can use `mode: debate` for a multi-agent discussion.
- Context flows between steps via Kronn's purpose-built `{{variable}}` syntax: `{{issue.title}}`, `{{issue.body}}`, `{{issue.number}}`, `{{issue.url}}`, `{{issue.labels}}`, `{{previous_step.output}}`, `{{steps.<name>.output}}`, `{{run.id}}`. It is not Liquid; its only filters are the run-anchored `time.now` grammar and `|sh`, which renders a value as one POSIX single-quoted shell word. Runtime rendering rejects unknown variables, filters and unclosed placeholders before executing the step, while preview rendering keeps them visible. `{{path ?? "text"}}` (or `'text'`) is the one explicit fallback: it renders the literal when the path is absent or JSON null, such as a step a `Goto` skipped, or when it names an optional launch variable left blank (omitted, or submitted `""` by a launch form or action card); a present empty value from anything else stays empty. An `Exec` step's `---STATE:` and `---ARTIFACT:` markers are read from its raw stdout, where a `STATE` value may span lines. `[src: file: backend/src/workflows/template.rs:439-457#render] [src: file: backend/src/workflows/runner.rs:2598#set_launch_variables]`
- Deterministic Artifact pipelines can fan out over saved Quick APIs and
  shell-free, allowlisted CLI collectors with `CollectApiData`, reshape typed JSON with a bounded JSONPath recipe in
  `TransformData`, then atomically publish datasets with `PublishPageData`.
  Collection and transformation use zero model tokens; optional source
  failures remain visible in a `PARTIAL` envelope. See
  `docs/architecture/live-pages.md`.
- **Workflow composition**: `SubWorkflow` runs another workflow as a nested
  child and waits for it (shared worktree, no cycle); `TriggerWorkflow`
  launches one as an independent run through the manual-launch path and
  continues at once, so phases may loop between workflows (a chain of more than
  20 runs launching one another is refused). Both map the child's launch
  variables with `sub_workflow_variables`; a triggered run records
  `triggered_by_run_id` and its parent's step keeps `child_run_id`.
  A `SubWorkflow` foreach shares its parent's worktree, so its child must run
  in the parent's project: readiness (`workflow_validate`) reports a child
  pinned elsewhere as a `sub_workflow_foreach_child_other_project` blocker with
  the run's own reason, and the child's readiness, which a save returns, warns
  about each such parent (KT-2223).
  `[src: file: backend/src/workflows/trigger_workflow_step.rs:15-20#MAX_TRIGGER_CHAIN]`
- **Conditional branching**: `on_result` rules per step — e.g. `{ contains: "NO_RESULTS", action: stop }`. Actions: `Stop`, `Guard` (deliberate stop: the run ends `StoppedByGuard`, never `Failed`, sends no failure webhook and lets the step shadows finish), `Skip`, `Goto(step_name)`.
  A rule matches only a line that ends with `[SIGNAL: <contains>]` among the
  output's last five. An Exec step ends with `OK|ERROR` and `exit_<code>|killed`
  (a signal its script prints stays inside the JSON envelope), a SubWorkflow
  step with `OK|SUBWF_FAILED` (a foreach adds `PARTIAL` and `SKIPPED`): readiness,
  which a save returns, warns (`unreachable_signal`) about a rule of these two
  step types that names another value (KT-2482).
  Readiness also reports `missing_step_data` when a routed ApiCall error
  returns only text or a Goto or Skip bypasses the step that supplies the data.
  A fallback such as `{{steps.lookup.data_json ?? "null"}}` covers that read.
  The warning allows saving and leaves strict rendering unchanged (KT-2636).
  `[src: file: backend/src/workflows/readiness/routed_data.rs:178-228#warnings]`
  A sub-workflow child stopped by a Guard still fails its parent step, which then runs the parent's `on_failure` rollback.
- **Per-step agent config**: optional `AgentSettings { model, reasoning_effort, max_tokens }` override.
- **Stall detection**: configurable timeout — kill step if no agent output for N seconds.
- **Retry**: exponential backoff for failed steps (`max_retries`, `backoff: exponential`).

**Workspace:**
- Isolated git worktree per run (`git worktree add`), branch: `kronn/<workflow>/<run-id>`.
- Lifecycle hooks (shell commands): `after_create`, `before_run`, `after_run`, `before_remove`.
- Cleanup on completion/failure.
- **Three checkout modes, chosen by `workspace_config` (KT-798 audit).**
  Isolated: `require_isolation: true` (or hooks, or `base_ref`) creates the
  worktree above. Main checkout under the per-project lock: the default.
  Neither worktree nor lock: `main_tree_read_only: true` without
  `require_isolation`, hooks or `base_ref`, for workflows that never write the
  checkout (KT-787); no separate mode exists for it.
  [src: file: backend/src/workflows/runner.rs:534-543#workflow_requests_workspace]
  [src: file: backend/src/workflows/runner.rs:2352-2361#writes_main_tree]
- **Starting point (`workspace_config.base_ref`, KT-798).** Without it a
  worktree starts from the main checkout's HEAD, which may lag its remote.
  With it (`origin/main`, a tag, a SHA), a value naming a configured remote's
  branch is fetched first (`git fetch --no-tags <remote>
  +refs/heads/<b>:refs/remotes/<remote>/<b>`, non-interactive, bounded at 60 s),
  then resolved to a commit the new branch starts from, without tracking.
  Fetches into one repository run one at a time inside the process: parallel
  foreach items fetching the same ref would otherwise race on its lock and all
  but one fail. A fetch still refused by a held ref lock (the user's own
  `git fetch`) is retried once after 200 ms. A failed or timed-out fetch, or a
  ref naming no commit, refuses the run with a `__workspace__` step saying what
  to check (network, credentials, the ref) or to remove `base_ref`. It never
  falls back to the main checkout nor to a stale
  remote-tracking ref, even without `require_isolation`, because the author
  asked for that tip. The API refuses a value shaped like an option or a
  revision expression (`-x`, `~`, `^`, `..`, `@{`, whitespace).
  [src: file: backend/src/workflows/workspace.rs:779-801#validate_base_ref]
  [src: file: backend/src/workflows/workspace.rs:819-910#repo_fetch_lock]
  [src: file: backend/src/workflows/workspace.rs:912-948#resolve_base_ref]
- **Interrupted worktrees have a lifetime (KT-798).** A run left
  `Interrupted` by a restart keeps its worktree so it can be resumed. At boot,
  once it has been interrupted longer than `server.interrupted_worktree_ttl_days`
  (config file, default 7, `0` = never), its worktree is reclaimed unless that
  could lose work: a checkout with uncommitted or untracked (non-ignored) files
  is kept, a detached HEAD is kept (even on a commit a ref holds), a path shared with a run that is live,
  paused or interrupted more recently is kept, and a branch holding commits no
  known base has is kept and recorded in the run's `produced_branches` before
  the checkout goes. Ignored files go with the checkout, as git's own removal
  without `--force` let them (KT-2084).
  Worktrees registered inside it and its submodules follow the rules of the
  next entry: work in a nested worktree keeps the set, and a checkout with
  submodules goes only under the KT-1809 conditions.
- **No run destroys uncommitted work (KT-1096, KT-1806).** At the end of
  every run (Success, Partial, Failed, Cancelled, StoppedByGuard, an engine
  error, a Gate rejection), and in the boot purge of
  terminal runs, a worktree with uncommitted or untracked (non-ignored) files,
  a detached HEAD on a commit no ref holds or a state git cannot read, in
  itself or in a worktree registered inside it (`<run>/.kronn/pr-N`; a PR
  checkout of a commit a ref holds strands nothing), is kept with its branch and its
  nested worktrees (clean nested ones may already be gone when the removal
  keeps the parent) (`Workspace::cleanup_keeping_work`,
  `workspace::work_to_keep`, which the Interrupted reclaim runs too).
  That inspection gives the removal's own verdict (a lock, a repository kept
  inside the tree, a submodule's work included), so `before_remove` never
  runs for a checkout the removal then keeps; it has run only when work is
  written after the inspection. The run keeps its `workspace_path`; its
  last step says where the work is (the log does, after an engine error, a
  Gate rejection or at boot), and a later boot removes the checkout
  once it is clean. A clean set is removed by Kronn itself, nested worktrees
  first (KT-2084): each is judged again right before, from Kronn's private
  copy of its git state (no git runs in the worktree or its submodules), then
  its checkout is removed through no link, with the one registration naming
  it exactly. Kronn writes only the repository format and literal values for
  `core.filemode`, `core.symlinks`, `core.precomposeunicode` and `core.longpaths`
  into the submodule copy. A submodule on a file system without executable bits or
  links (Windows) is judged as git reads it there, and a mode-only change
  git does not show in that repository is not counted as work. The copy leaves
  out local case folding, line-ending conversion, filters and `info/exclude`
  because those settings can hide work or execute programs. A refusal names
  the omitted settings when the submodule has uncommitted files. A filter the
  owner's global git configuration defines (git-lfs, say) still runs during the
  judgement when the worktree's `.gitattributes` assigns it: it is the owner's
  program, which a sandboxed agent cannot define (KT-2100). Whenever that judgement finds something (work written after the
  inspection, a lock) the set is kept and the run says why. A removal that
  stops part way is left to finish by hand: the run says what is left and that
  `git worktree prune` clears the registration.
  Kronn's own `.kronn/` files are not work: `.kronn/` is added to the
  repository's local `info/exclude`. Nor are the agent configs Kronn copied
  into the worktree (`.mcp.json` and the like) while they still equal the
  main checkout's, are plain files at their own path and have nothing
  staged: the inspection, read-only, leaves them out; the removal takes them
  with the checkout, and a kept worktree keeps them, so it can still be resumed. Untracked files are read whatever `status.showUntrackedFiles`
  says, and a nested worktree whose directory is gone holds nothing. A Success run follows the same rule: a
  step's output can be files that no later step committed, so a successful
  end is no reason to delete them. A kept set still records its branch in
  `produced_branches` when it holds commits no known base has. The branch is
  judged on its own commits, read from the repository: a HEAD an agent left
  detached on a known commit, or a worktree directory already gone, never
  deletes a branch that is ahead, and a synced branch checked out in another
  checkout is left alone. A worktree with a populated submodule or a
  submodule clone left under its git directory is removed only when the
  judgement finds all clean (a submodule's ignored files go with it), every
  submodule repository under the worktree's git directory, no `.git`
  directory inside the tree outside its ignored folders (Kronn's `.kronn/` is
  always looked into; a tree deeper than 48 folders or holding more than
  100,000 is kept, the reason naming the bound), and no submodule clone,
  deinitialised or removed ones included, with a worktree of its own or a
  commit on its HEAD, a branch or its stash that no remote branch of it
  reaches (KT-1809, KT-2084). Otherwise the set is kept and the reason names
  what holds it. A commit whose remote branch was deleted counts as held work: such a
  checkout is kept until removed by hand. A detached commit counts as held only by
  a branch, a tag or a remote ref, never by a ref that goes with the worktree.
- **A provider quota pauses the run, it does not fail it (KT-811, KT-1562,
  KT-1563).** When an
  Agent step of a top-level run is refused for a quota or session limit
  (`You've hit your session limit · resets 9:40pm (Europe/Paris)`, a 429 with
  `Retry-After`, Codex's `try again in …`), the step and the run go to the
  non-terminal `WaitingQuota` status with a `quota_wait` on the step: the
  announced reset, the wake-up (reset + 2 min, at least 5, 10, 20, 40 min on
  repeated refusals) or why it is parked for a human. The workflow engine tick
  resumes due runs through the same claim and preconditions as a manual
  resume (no child or batch run, worktree still there, no uncertain external
  effect), at the refused step, without replaying earlier ones. The state is
  on the run row, so a restart keeps it; a cancelled run is never woken. The
  quota wait does not count against the Timeout guard: every active execution
  segment uses a monotonic clock, and its elapsed milliseconds are persisted
  on the run before a pause. A reset after a timeout-sized wait therefore
  resumes with the active budget it had left. A step in flight also
  checkpoints that time every 30 s, so a backend crash mid-step loses at most
  one period of the guard. A wait an older engine parked `after_deadline` gets
  its wake from its stored reset at the next sweep. No usable reset, a fifth refusal
  or a refused precondition still parks the run for the "Resume" button. A
  park or a claim names the wait it read (its
  `id`), so a stale engine tick never undoes a resume or a newer wait.
  A foreach child of a run that can wait waits too (KT-1556): the foreach
  stops dispatching, its step and the parent run mirror the child's wait
  under their own `id`, and only the parent is woken; its foreach then
  reclaims the same child at its refused step; an item that failed before
  the wait keeps its failure and is not replayed. A waiting child replays its
  refused step even when its `[id]` commit is already in the git ledger: if
  the limit hit after the agent committed or commented within that step, the
  replay can duplicate it, the same risk KT-811 accepts for root runs. The child's wait, like the
  parent's, spends no active time, so a reset past either Timeout still
  resumes. A waiting child whose parent
  has ended is failed by the engine tick so it frees its concurrency slot.
  A single (non-foreach) sub-workflow child waits the same way (KT-1119), at
  any depth: the parent's step mirrors the child's wait and records the child
  and wait it mirrored; the resume reclaims that child at its refused step
  (compare-and-set on the wait id, the parent's own deadline) and does not
  replay the parent's or the child's earlier steps. The parent follows its child
  by identity: a child woken and refused again parks under a new wait, which the
  parent re-mirrors, and the claim compares-and-sets on the wait it reads. A
  child cancelled while its parent waited ends the step as a clear failure, with
  no fresh child; a record naming no child of this parent starts a fresh one.
  The resumed child keeps its trigger context and pinned variable snapshot, and
  its own Timeout counts its own active time. A foreach
  under a single sub-workflow waits through the whole chain. A `BatchQuickPrompt`
  whose children were ALL refused for quota (dispatch `failure_kind =
  quota_exhausted` or a quota refusal in `last_error`) makes its step wait; the
  resume runs the batch again, which replays no success since none existed. A
  batch with one success keeps its partial verdict, and its refused items stay
  failed. `on_failure` compensations are not resumed; such a step ends `Failed`
  with the quota classification.
  [src: file: backend/src/workflows/quota_wait.rs:103-133#plan_wait]
  [src: file: backend/src/workflows/quota_wait.rs:306-340#park@use]
  [src: file: backend/src/workflows/quota_wait.rs:183-223#wake_due_runs]
  [src: file: backend/src/workflows/quota_wait.rs:197-240#wake_one@use]
  [src: file: backend/src/workflows/runner.rs:5981-6031#check_resume_preconditions]
  [src: file: backend/src/workflows/runner.rs:442-487#WorkflowTimeoutClock]
  [src: file: backend/src/workflows/runner.rs:491-507#checkpoint]
  [src: file: backend/src/workflows/quota_wait.rs:233-276#reschedule_after_deadline]
  [src: file: backend/src/workflows/runner.rs:4048-4073#plan_wait]
- **A quota-paused run is visible, re-checked and movable (KT-1657).**
  `WaitingQuota` counts toward a workflow's concurrency limit, so a paused run
  can refuse a launch: the refusal names the blocking runs (workflow, state,
  wake time) and the actions that lift it, and `GET /api/workflows/active-runs`
  (the MCP `workflow_active_runs`) lists every unfinished run, a paused one with
  its `quota{agent, wake_at, reset_at, parked}`. The engine tick also asks the
  provider of each top-level paused run (scheduled, or parked without a reset;
  never one parked for a human) about every 20 minutes with a minimal
  request, once per agent per pass, and resumes the run through the ordinary
  claim as soon as it answers. A saved key, an activated key, a re-enabled agent
  or a forced readiness check ask every provider at once. The refused Agent step
  can be moved to another installed agent with
  `POST /api/workflow-runs/{id}/quota-agent`: the choice is stored in the leaf
  run's `__step_agents__` like a launch-time choice (the run that owns the
  step, followed through the sub-workflow steps that mirror its wait), so the
  next resume and the re-check use it. The UI reads one label for the state,
  « Paused — provider quota, resumes automatically at <time> », on the
  workflow list, the card and the run page, each with « Resume now »; the
  header's activity bell (KT-1658) lists paused runs apart from running ones
  (« En pause », the wake time, « Resume now »). The paused state has no header
  indicator of its own and does not make the bell ring: the bell's `GET
  /api/activity` reads the `ActiveRunSummary` of the active-runs board
  (`status: WaitingQuota`, `quota.wake_at`) as a `paused` row. The workflow
  pages still read it through `useQuotaPausedRuns` and `lib/quotaPause.ts`.
- **A quota-escalated task worker resumes on its own (KT-1664).** An execution
  escalated on `quota_exhausted:<provider>` whose refusal announced no reset is
  never closed by the KT-1564 reset sweep. The same `QuotaRechecker` pass as
  KT-1657 (`recheck_pass`: interval, once per agent per pass, forced on key save,
  re-enable or login, one shared verdict) lists these executions with
  `executions_escalated_on_unannounced_quota` and, when the provider answers,
  hands each back to its own worker, tier, model, child room and worktree
  (`resume_quota_escalation_after_probe`, `ReassignCause::QuotaProbed`), never to
  another provider. A refusal or a silent probe changes nothing and enqueues no
  dispatch. Only the exact `quota_exhausted:<worker>` escalation of an open task
  in a running run is listed: another escalation reason, a worker the owner
  changed, a paused or human-gated run and a provider that announced a reset are
  never touched, and the reassignment re-checks that in its own transaction. The
  parent room gets one `provider-quota-resumed:<refused dispatch>` line, and the
  matching `provider-quota-escalation:<dispatch>` notice then reads « Quota back
  · worker resumed » instead of asking for a human (`resolvedQuotaEscalations`).
- **A worker-end notice settles once its execution moves on (KT-2115).** The
  `orch-worker-{undelivered,stopped,timed-out}:<execution>:<dispatch>` notices
  are posted per dispatch, in the parent room. A later orchestrator post there
  about the same execution (`orch-<kind>:<execution>:…`: another end, a review
  request, a terminal event) settles the earlier one, which folds again
  (`resolvedWorkerEndNotices`, `frontend/src/lib/orchestrationFold.ts`). A
  resume or a reassign is posted in the worker's room only, so the page also
  reads the dispatch each execution is on now (`dispatch_job_id` of
  `/api/orchestration/discussion-links`): a notice whose execution moved to
  another dispatch is settled. The polled status is not used: it still reads
  `Working` for a few seconds after a notice lands. A second worker end
  in a row without a delivery (completed or failed, since the last delivery or
  reassignment; Kronn's stops, a person's Stop and a start refused beside a
  previous session do not count) no longer advises `task_exec_resume`, in the
  notice and in `task_exec_status`.
- **An empty delivery is a hand-back (KT-1992, KT-2115).** No DoD item met and
  no commit of the worker's own (a non-merge commit on HEAD's first-parent line
  past the base that the run's target branch does not hold, `has_own_commit_since`
  in `backend/src/core/worktree.rs`) is refused: bringing the moved target in,
  by a merge, a fast-forward or a rebase, is not work. The refusal carries the
  worker's reason and its evidence per DoD item, and does not promise a park
  when an earlier delivery awaits review.
- **Worktrees nested in a run worktree (KT-985).** A step may add its own
  worktree inside the run's (`<run worktree>/.kronn/pr-N`). Deleting the run's
  directory alone leaves that entry `prunable` in `git worktree list`, so
  cleanup and the boot purge remove nested worktrees first, then drop the
  prunable entries under `<repo>/.kronn/`. Boot repeats that prune for every
  project. It never runs a blanket `git worktree prune`: that would also drop
  a user's own worktree on an unmounted drive.
  [src: file: backend/src/core/worktree.rs:3067-3075#remove_nested_worktrees]
  [src: file: backend/src/core/worktree.rs:3108-3118#prune_kronn_worktrees]
  [src: file: backend/src/workflows/workspace.rs:1149-1167#prune_orphan_worktrees]
  Kronn removes the checkout and its registration itself, as above; the run's own
  `kronn/…` branch is deleted only when fully integrated, by compare-and-swap
  on the commit that was checked, or when still at the commit its creation
  put it on and another branch or tag holds that commit. A remote-tracking ref counts as integration
  only when the remote itself (`git ls-remote`) holds that commit there; a
  local branch set as upstream never does (KT-2100). An unreachable remote
  keeps the branch. That check reads only the remote's URL from the
  repository and runs outside it, over https, http, ssh, git or file only, so
  per-repository remote auth (`core.sshCommand`, `http.extraHeader`,
  `credential.helper` set in the repository) is not used and such a branch is
  kept. No workspace hook runs. The run keeps its
  `workspace_path`, so a later resume is refused ("worktree no longer exists")
  instead of running in the main checkout, and names the preserved branch.
  The boot purge of terminal runs likewise skips a worktree still shared with a
  live, paused or Interrupted run (a finished sub-workflow child shares its
  parent's).
  [src: file: backend/src/workflows/interrupted_worktrees.rs:24-169#reclaim_stale_interrupted_worktrees]
  [src: file: backend/src/workflows/workspace.rs:413-468#remove_inspected_checkout]
  [src: file: backend/src/db/workflows.rs:1007-1048#terminal_workspace_cleanup_candidates]
- **The hooks belong to the project (KT-687).** `Project.workspace.hooks` is
  inherited by every workflow of the project that asks for isolation, and a
  workflow overrides it field by field — what it declares wins, what it leaves
  out comes from the project. A project that declares nothing behaves exactly
  as before. Read and written through `GET`/`PUT /api/projects/{id}/workspace`.

  *Why this is not a nicety.* Kronn can isolate a worktree; nothing in Kronn
  could make it usable by the project's own tool chain. Measured on
  front_site (20/09/2026): its `docker-compose.yml` mounts
  `./application:/app`, a path relative to the compose file and therefore to
  the MAIN checkout. A worktree under `.kronn/worktrees/` is invisible to that
  container, and every Make target runs through `compose exec -T php`, so
  `make phpstan-src` launched from a worktree analyses the main checkout
  instead. The run passes. It is the worst shape a defect can take: green,
  silent, and wrong — in an unattended ticket → PR pipeline it validates
  changes nobody checked.

  The recipe that fixes it is project-specific (a disposable container mounted
  on the worktree, the main checkout's `vendor` reused read-only, lockfile
  fingerprints compared so a divergence falls back to a real install). It has
  no place in Kronn. What belongs in Kronn is the single place to declare it:
  the project knows how it builds and how it tests, a workflow should not have
  to. Before this, the recipe had to be copied into every workflow of the
  project that asked for isolation — three copies that drift, three chances to
  forget one.

  Isolation itself stays the workflow's decision: inheriting a recipe never
  turns a read-only fan-out into an isolated run.
  [src: file: backend/src/workflows/runner.rs:513-537#resolved_workspace_hooks] [src: file: backend/src/workflows/runner.rs:6865-6877#a_project_recipe_does_not_force_a_worktree_on_a_workflow_that_wants_none]

**MCP injection:**
- `read_all_mcp_contexts()` reads `.mcp.json` and per-project MCP context files (`docs/operations/mcp-servers/*.md`).
- Available MCP servers are listed in agent prompts with instruction to use `mcp__<server>__<tool>` tools instead of Bash workarounds.
- Applied to both workflow steps and discussions.

**Safety:**
- Sandbox mode (Docker), max files/lines changed, approval gates.
- Concurrency limit per workflow (max simultaneous runs).

**Token accounting:**
- Per-step and per-run token totals tracked in `StepResult` and `WorkflowRun`.

**Execution variables:**
- QP, QA, QE and Workflows share a just-in-time resolver for manual input,
  allowlisted Kronn context and encrypted project environment references.
- Project-provided values remain masked in launch forms and are resolved again
  immediately before dispatch into an encrypted run snapshot. See
  [`execution-variables.md`](execution-variables.md) for the security, preview,
  provenance and retention contracts.

**Key design decisions:**
- Workflows are created step-by-step via the dashboard UI (wizard) and can be exported/imported as Kronn's versioned JSON envelope.
- The editor keeps its stage/step outline and save/cancel actions visible while
  only the active pane scrolls. Existing workflows can jump directly between
  stages, and the Steps stage exposes direct navigation to every step.
- Agent prompts reuse the shared Markdown edit/preview/help component and the
  shared agent × reasoning-tier picker used by discussions and Quick Prompts.
- `WORKFLOW.md` detection/import is not implemented; the import endpoint accepts Kronn's JSON envelope only.
- Import auto-detects missing MCPs and suggests installation from registry.
- Storage format in DB is JSON (not YAML).
- Reuses existing agent runner and multi-agent debate system.
- Symphony's `WORKFLOW.md` format is single-agent, single-prompt and tracker-driven. Kronn has a different multi-step/multi-agent runtime with conditional branching, native APIs, approval gates and cost guards. The four hook names (`after_create`, `before_run`, `after_run`, `before_remove`) intentionally match, but this hook-level compatibility does not imply import or orchestration compatibility.

**0.6.0 engine extensions** (full detail in `docs/AGENTS.md § Workflow Engine 0.7.x features`):
- `WorkflowGuards` (timeout / max-llm-calls / loop-revisits) → `RunStatus::StoppedByGuard`.
- `StepOutputFormat::TypedSchema` (JSON-schema-validated step output).
- `Workflow.artifacts` + `---ARTIFACT:name---` envelope persisted to workspace files.
- `StepType::Gate` (`WaitingApproval` + `POST /api/workflows/.../decide` + optional webhook).
- `StepType::Exec` (allowlisted binaries, argv literal, never `sh -c` by Kronn itself). One classifier (`backend/src/core/argv_roles.rs` for argument roles, `backend/src/core/inline_code.rs` for findings and messages) serves every save path, the run-time refusal in `exec_step.rs` (every trigger, Quick Exec, CollectApiData sources and agent background jobs) and `GET /api/workflows/{id}/unsafe-steps`. A value in program text, at an option position or naming a program is refused for everyone, approved or not. A run value is accepted without a human only in five exact shapes written by a human (`bash|sh -c SCRIPT NAME ARGS…`, `python3 -c CODE ARGS…`, `node -e CODE -- ARGS…`, `python3|node SCRIPT ARGS…` with the script pinned in `exec_script_files`; shells not on Windows) and in the data-only programs (`echo`, `printf` after its format, `test`, `true`, `false`, `basename`, `dirname`, `seq`, `date`); `run.id`, `run.artifacts_dir` and `time.now…` are Kronn's own values. Anything else needs `exec_unmodelled_args_approved` (Quick Exec: `unmodelled_args_approved`), set only by a human. The server records who last wrote each line (`exec_agent_lines`: `main`, `setup`, `stdin`, `source:<alias>`; Quick Exec: `agent_written`, migration 219); a line's identity includes its step type and pinned scripts. A line an agent wrote (bridge token, Kronn agent tools, `POST /api/workflows/agent-proposal` for `KRONN:WORKFLOW_READY`, `POST /api/workflows/bundle` for `BUNDLE_READY`, a new or changed `kronn/` line, an unsealed restore) is saved and waits for a human's approval for any value; the save response's `notice` names it. A line that only hands run values to a program Kronn does not model (`fastly purge --key {{k}}`) is never refused at save: it is stored inactive (`agent_written`, no approval) and the `notice` says a human activates it, while shells, paths, wrappers and interpolation inside inline code stay refusals. The run refuses an inactive line with the activation hint. A CLI the user launched from the host and joined through the MCP bridge holds no scoped token, so the bridge script sends `X-Kronn-Agent` (and `X-Kronn-Discussion`, the room for the card, restored from the persisted binding before a `qe_create_draft` / `qe_update` so the first save after a reconnect names it): the auth middleware turns it into an `AgentMarker`, and `core::bridge_token::agent_authored(bridge, marker)` is the one test of « an agent wrote this » (a marked request is an agent whatever bearer it holds; the marker lowers a request and never raises one, including the `ApiCaller` a Quick API run meets in the access policy). Activation is the human's one click: `POST /api/quick-execs/{id}/activate` and `POST /api/quick-execs/{id}/refuse-activation` take the exact line the human read (`ActivateQuickExecRequest`) and answer « line changed » if the stored one differs (the read, the check and the write are one immediate transaction in `db::quick_execs::settle_waiting_line`, the write is conditional on the exact line read and sets the approval only, so a concurrent edit is never overwritten and a deleted row is a conflict); the lines print with each argument quoted (`frontend/src/lib/commandLine.ts`) so two different argv never read alike; both are absent from the bridge-token table and refuse a bridge caller and a marked request. A workflow step's lines are approved the same way from the Automation review: `POST /api/workflows/approve-lines` takes the exact lines shown (workflow, step, chain, `approval_hash`) and the workflows to enable, asks one strong confirmation for the whole list (the code itself, spent on that request; a grant is refused), matches each line to its one stored step by its structured identity (a shared step name, or a step waiting on a script pin, is refused), and in one immediate transaction checks that the lines are still those shown (none gone, none added in a named workflow), then saves each workflow as the human save of `PUT /api/workflows/{id}` would, or nothing (KT-2152); it is human-only and closed to a bridge token, code or not. A refusal is kept per line in `quick_exec_activation_refusals` (migration 277), so the room's card (`[kronn-activate: …]` in a System message), the « À valider » list, an Artifact / discussion action and a workflow readiness blocker show « Refusée » or « en attente d'activation » after a reload, each with the line shown being the line sent. An agent never sets an approval or a script hash: carried hashes are blanked and only a human's save of that main line, or an approval, pins them from disk. `POST /api/workflows/bundle/human` is the wizard's own save. A config restore keeps approvals only when the backup's `trust_seal` (HMAC under this instance's key) verifies. A templated `exec_stdin` is trusted only by the shapes and data-only programs; a program reading its code from stdin (shells without `-c`, stdin paths, `-f -`, default-shell launchers) is refused even when approved, and a script or program file fed by a templated stdin must be a regular file at run time. Residual (0.15): a local agent that drops its bridge token is a Human writer through loopback trust (docs/design/agent-secret-boundary.md). The MCP bridge script's `X-Kronn-Agent` marker narrows it: an agent that goes through the bridge is marked even without a scoped token, and a marked request is refused every human-only route and cannot approve, activate or refuse. An agent that bypasses the bridge script and calls the loopback API directly with no token and no marker is still a Human writer.
- `ConditionAction::Goto { max_iterations }` loops + `WorkflowRun.state` (`---STATE:k=v---`, `{{state.X}}`, `{{iter.X}}`).
- `Workflow.on_failure` rollback steps (only on `Failed`, not on `Cancelled`/`StoppedByGuard`/Gate-reject).
- Per-item Export/Import for Workflows + Quick Prompts. Workflow bundle v2
  includes every referenced Quick Prompt, Quick API, static Artifact contract and
  transitive sub-workflow, then remaps their ids on import. API credentials and
  retained Artifact observations remain local.

**0.8.2 engine extensions:**

- **`WsMessage::WorkflowRunUpdated`** (`models::multiuser.rs`) — broadcast à chaque flip de status + chaque transition d'étape (`StepStart`, `StepDone`, `RunDone`, terminal `Reject` dans `resume_run`). Payload : `{run_id, workflow_id, status, step_index: i32 (-1 avant le premier step), total_steps, current_step: Option<String>}`. La SSE reste tab-local (chunk streaming par `RunEvent::StepProgress`) ; le WS sert au cross-tab : la transition vers un Gate devient visible live sur tous les onglets. Frontend handler dans `pages/WorkflowsPage.tsx` : refetch `detailRuns` quand le `workflow_id` match, skip quand un `liveRun` local non-fini est déjà driver autoritaire.
- **`exec_setup_command` + `exec_setup_args`** (`models::workflows::WorkflowStep`) — phase setup avant la commande principale d'un step `Exec`. Mêmes contraintes que `exec_command` (allowlist, pas de shell, argv literal). Échec du setup short-circuit la commande principale et marque le step `Failed`. Preset dropdown dans le wizard pour `composer install` / `npm ci` / `pnpm install --frozen-lockfile` / `yarn install` / `poetry install` / `pip install -r requirements.txt`. Indispensable pour qu'un step `make test` trouve ses deps dans un worktree fraîchement créé.
- **`StepResult.started_at: Option<DateTime<Utc>>`** — wall-clock authoritative capturé par le runner avant `execute_step`. Remplace l'estimate frontend (`runStart + sum(completed_durations)`) qui inflait quand un Gate restait pendant longtemps. Pour les Gates, `resume_run_from_gate` réécrit `duration_ms = now - started_at` pour refléter la vraie durée de la pause humaine (avant : ~0ms = temps de rendu).
- **Per-step token badge** — `StepResult.tokens_used` rendu en chip à côté du nom de step dans `WorkflowDetail` + `RunDetail`. Le compteur run-level reste affiché séparément (badge `wf.tokensTotal`).
- **`effectiveLiveRun` cross-tab synthesis** (`WorkflowDetail.tsx`) — quand `liveRun` est null (autre onglet, ou reload sur un run Gate-paused), synthétise un état pseudo-live à partir du dernier `WorkflowRun` non-fini dans `runs[]`. Sans ça la page collapsait à la vue config statique → l'user pensait que le run était bloqué.
- **No Docker socket by default (KT-979)**: any process in the container — every agent — could use the host's Docker socket to become root on the host (`docker run --privileged -v /:/host …`). `docker-compose.yml` therefore mounts neither `/var/run/docker.sock` nor its group; `KRONN_DOCKER_SOCKET=1` in Kronn's own `.env` (the install folder, not a project's) adds both through the generated override, with a warning, for the project Docker panel (`api/projects/docker.rs` says how to turn it on instead of failing opaquely). The SSH agent socket stays mounted for `git push`: an agent can use the user's SSH identities while it runs, a residual risk until agents are isolated (KT-969).
- **Host secrets hidden from the container** — `$HOME` is mounted read-only at `/host-home` and the container runs with the user's UID, so a `0600` file there is readable by every agent. `make start` therefore generates, in `docker-compose.override.yml`, an empty read-only mount over each credential path that exists on the host (`scripts/docker-secret-masks.sh`: `~/.config/kronn`, `~/.ssh`, `~/.aws`, `~/.config/gcloud`, `~/.config/gh`, `~/.docker`, `~/.kube`, `~/.gnupg`, `~/.password-store`, `~/.netrc`, `~/.git-credentials`, `~/.npmrc`, `~/.pypirc`, `~/.pgpass`, `~/.config/hub`). `~/.azure` and the Fastly config stay visible because the Microsoft 365 and Fastly integrations read them there; only one container per agent removes that residual exposure.
- **Worktree volume parity in Docker** — `docker-compose.yml` ajoute un self-mount `${KRONN_REPOS_DIR}:${KRONN_REPOS_DIR}:rw` pour que les paths host (`/home/<user>/Repositories/...`) restent valides dans le container. `exec_step.rs` traduit `/host-home/` → `${KRONN_HOST_HOME}/` quand le `work_dir` cible un worktree créé côté host. Plus un mount `${KRONN_RUSTUP_HOME}` + `RUSTUP_HOME` env propagation pour que les shims cargo trouvent leur toolchain. `Makefile` auto-détecte `~/.cargo/bin`, `~/.rustup`, `~/.bun/bin` et écrit dans `.env`.
- **Extra repositories at their host path (KT-2485)**: the generated override mounts each `KRONN_EXTRA_REPOS` folder at its host path too, and under `/host-home` when it sits below the home. The host's daemon resolves a bind source on the host, so only the host path works there. `scripts/docker-secret-masks.sh` prints these mounts, masks its listed credential paths at each place, and stops the start when a folder is one of those paths or sits in one, even through a link. An Exec step starts at the host path when it exists; an agent still starts under `/host-home`. In a repository or worktree below a mounted folder, it runs Docker from the same folder's host path, where its sandbox allows it: `(cd "${KRONN_HOST_HOME}${PWD#/host-home}" && docker compose run --rm app make test)`.

#### Exec setup phase in a fresh worktree

A test step is typically `npm test`, `cargo test`, `composer test` or `pytest`,
and all of them need dependencies that **do not exist in a fresh git worktree**
(no `node_modules`, no `vendor`, no `target`). Each `Exec` step therefore has an
optional **setup phase** that runs immediately before its main command. In the
wizard:

```
☑ This step runs in a git worktree — install dependencies first
    Setup command: composer install --no-interaction --prefer-dist
                   (auto-detected from composer.json — edit if needed)

Main command:     bin/phpunit -c phpunit.xml.dist
```

The setup uses the same allowlist and the same timeout as the main command. If
it fails, the main command does not run and the step shows the install logs; if
it succeeds, the main command runs in the prepared worktree. Common setups are
listed (composer, `npm ci`, pnpm, yarn, poetry, pip): pick one and adjust it.
For dockerized projects, the Docker-in-Docker volume mismatch is handled by the
infrastructure (the self-mount and host-path translation above), so
`docker compose run --rm svc <cmd>` works from a worktree without extra config.

### MCP system (3-tier architecture)

Kronn manages MCPs with a 3-tier model:

```
mcp_servers (type)  →  mcp_configs (configured instance)  →  mcp_config_projects (N:N linkage)
```

**Servers** represent an MCP type (e.g. "GitHub"). Can come from the built-in registry (48 official servers), be detected from `.mcp.json` files, or be added manually.

**Configs** are configured instances of a server with encrypted env vars (AES-256-GCM), a label, and optional args override. One server can have multiple configs (e.g. two GitHub configs with different tokens). Deduplication via FNV-1a hash of (transport + args + env values).

**Project linkage** — N:N relationship. A config can be linked to multiple projects. The `is_global` flag means "applies to all projects" without explicit per-project linkage.

**Registry** — 34 built-in official MCP servers in `core/registry.rs`, grouped by category: Git & Code (GitHub, GitLab, Git), Databases (PostgreSQL, SQLite, Redis), BaaS (Supabase), Cloud & Infra (Cloudflare, AWS CloudWatch, Docker, Azure), Search & Web (Brave Search, Fetch, Exa), Browser (Puppeteer, Chrome DevTools, Playwright, Browserbase), Scraping (Firecrawl), Monitoring (Sentry, Grafana), Communication (Slack), Email (Resend), Project Management (Linear, Atlassian), Design (Figma), Knowledge & Docs (Notion, Context7), Payments (Stripe), AI & Reasoning (Memory, Sequential Thinking), SEO (Ahrefs), Files (Filesystem), Sandbox (E2B). Each has `env_keys` listing required environment variables, plus optional `token_url` (link to provider's token generation page) and `token_help` (short guidance text).

**Disk sync** — When linkages or config values change, Kronn writes agent-specific config files. The full mapping (Claude / Vibe / Kiro / Gemini / Codex / Copilot, per-project and global) plus the 0.6.0 outbound host sync (scope-aware Claude routing, `_kronn` marker, host_sync field, Phase 1+2+3 architecture) is documented in `docs/AGENTS.md § Host MCP sync` — single source of truth, do not duplicate here.

Quick recap (per-project files):
- Claude Code → `<project>/.mcp.json`
- Vibe → `<project>/.vibe/config.toml`
- Kiro → `<project>/.kiro/settings/mcp.json` + `<project>/.docs/mcp/mcp.json`
- Gemini → `<project>/.gemini/settings.json`

Quick recap (host-level / global files, written when `host_sync ≠ None`):
- Claude Code → `~/.claude.json` (top-level OR `projects[<host-path>].mcpServers` based on Kronn scope)
- Gemini → `~/.gemini/settings.json` (top-level)
- Codex → `~/.codex/config.toml` (top-level, stdio only)
- Copilot → `~/.copilot/mcp-config.json` (top-level, stdio only)

Sync triggers: toggle project, toggle global, toggle host_sync, create/update/delete config. Key naming: single config for a server → `server.name.to_lowercase()`, multiple configs of same server → `config.label`. Files are added to `.gitignore`. Codex/Copilot only support stdio (SSE/streamable skipped). All host-level files preserve non-Kronn entries (`_kronn` marker distinguishes ownership).

**MCP context files** — Per-MCP per-project instruction files at `docs/operations/mcp-servers/<slug>.md`. Auto-created with a default template on first disk sync. Customized files are injected into agent system prompts via `--append-system-prompt`. The `McpOverview` response includes `customized_contexts` (list of `"slug:projectId"` pairs) so the frontend can show colored icons for customized vs default context files.

**Detection & matching** — `POST /api/mcps/refresh` scans all projects' `.mcp.json` files, matches detected entries against the registry by command + package name (with version stripping), migrates `detected:*` server IDs to registry IDs, and cleans up orphan servers.

**Secret editing** — Inline editing of encrypted env vars directly in the MCP page. Per-field visibility toggle (eye icon) to show/hide individual values. On save, secrets are re-encrypted, config hash recomputed, and `.mcp.json` re-synced to all linked projects. **0.8.6**: for Custom plugins, the legacy edit-secrets drawer is replaced by a unified "Modifier le plugin" form (spec + values in one place) ; the card still shows a read-only env view with eye reveal for visibility. Registry plugins keep the legacy editable drawer (their spec is immutable so secrets are the only thing to edit).

**Agent API broker (0.8.6)** — `POST /api/agent-api/call` + `api_call` MCP tool let an agent invoke any Kronn-configured plugin (registry OR custom) **without ever seeing the credentials**. Reuses the workflow `ApiCall` executor byte-for-byte. Project scope resolved server-side from 3 fallback sources (in priority) : (1) explicit `project_id` arg, (2) `disc_id` → `disc.project_id` (Kronn-spawned agents), (3) `api_config_id` → `config.project_ids[0]` (host-CLI sessions outside Kronn). Auth happens server-side per `ApiSpec.auth` ; the agent provides plugin_slug + endpoint + (optional) query/headers/body/path_params. Non-secret identifiers (organization_id, account_id, workspace_slug) are referenceable via **`${ENV.KEY}` placeholders** that Kronn substitutes from the encrypted env at request build time — works in `endpoint_path`, `query`, `headers`, `body` (string leaves) and `path_params`. The substitution is case-insensitive on the `ENV.` prefix and normalises keys to UPPER_SNAKE for the lookup. The `mcp_list` MCP tool surfaces each plugin's `config_keys[]` with an `auth_managed: bool` flag so the agent distinguishes credentials (don't reference) from free-form identifiers (free to use as `${ENV.X}`). Deferred after 0.9.0: side_effect opt-in gate and per-disc rate limiting; the persistent audit log is already shipped (cf. `project_api_call_logs_0_8_6`).

**Run-anchored time templates (0.10.0)** — the common `TemplateContext` resolves
vendor-neutral `time.now` expressions before `${ENV.KEY}` substitution. A
workflow context is anchored to its durable `started_at`, including Gate/restart
resumes; standalone QA and broker calls capture once at invocation. Cloned
contexts make every parallel `CollectApiData` source share the same instant.
Offsets, IANA timezones, minute/hour/day flooring and the generic `rfc3339`,
`local_iso_ms`, `date`, `unix` and `unix_ms` formats cover API date windows
without plugin-specific variables or shell steps.

**Built-in CLI credential providers (0.9.2)** — A trusted registry plugin may
declare `ApiAuthKind::CliToken`, which executes one fixed binary with literal
arguments (no shell), keeps stdout in memory and injects it into the broker
request. Custom and imported plugin specifications cannot select this auth kind,
so plugin JSON cannot become an arbitrary local-command primitive. A built-in
provider may declare one encrypted `fallback_env_key`: the local CLI remains the
first credential source, and the fallback is read only when that command fails.
Fastly resolves `fastly auth token`, falls back to a configured
`FASTLY_API_TOKEN`, and injects the result as `Fastly-Key` without returning it.
The plugin UI presents CLI authentication separately from credentials consumed
directly by an API. CLI token fields live in a warning-tinted **optional
credential backup** card so they cannot be mistaken for mandatory API keys;
blank values are omitted rather than marking a configuration incomplete.
GitLab applies the same UX to its local `glab`
session and optional `GITLAB_TOKEN` / `GITLAB_HOST` overrides. Repository
discovery accepts both these current names and the legacy
`GITLAB_PERSONAL_ACCESS_TOKEN` / `GITLAB_API_URL` pair, normalizes hosts that
already include `/api/v4`, and falls back to the local `glab` session without
extracting or persisting its token.

**Custom API plugins (0.8.1, extended 0.8.6)** — Sentinel `api-custom` server id in the registry surfaces a "Custom API" tile pinned at the top of the Add-plugin drawer. Picking it swaps the panel to a freeform editor (name, base URL, free-form description, optional docs URL, N {label, value} fields, **endpoints[] declared inline + auth picker (0.8.6)**). On submit, the backend materializes a fresh `McpServer` with `source = McpSource::Manual`, transport `ApiOnly`, id `custom-{slug}-{nano}`. The `ApiSpec.config_keys` are derived by uppercasing/snake-casing the field labels (helper `slug_env_key`). **0.8.6** : `ApiSpec.auth` is no longer hardcoded to `ApiAuthKind::None` — the form exposes a picker for `None` / `Bearer` / `TokenExchange` (Didomi-shape : `POST /sessions` JSON body with `${ENV.KEY}` placeholders → `$.access_token` extracted via JSONPath → Bearer header injected on all subsequent calls, cached per-config with same `oauth2_cache` Mutex+TTL pattern as `OAuth2ClientCredentials`). Endpoints declared on the form land in `ApiSpec.endpoints[]` so the `api_call` MCP broker's allowlist allows them. `PUT /api/mcps/custom/:server_id` (0.8.6) lets the user edit the spec post-creation without delete-and-recreate ; the `server_id` is preserved across edits so existing references (configs, workflow ApiCall steps) stay valid. The unified form ALSO patches encrypted env values in the same submit so structure + credentials are managed in one place — the legacy "Edit secrets" drawer is hidden on Custom plugins (kept for registry plugins as their only env path). The AI helper (cf. § below) learns to fill endpoints + auth from the plugin's docs URL.

**AI helper bubble (shared, 0.8.1 UX refactor)** — Single-phase chat used by both `ApiCallAiHelper` (workflow steps) and `CustomApiAiHelper` (custom API form). Phase `picking-agent` removed; agent selection is a dropdown in the bubble header. Welcome state with 3 starter chips (curl / docs link / freeform) when no message has been sent yet — avoids auto-firing the agent for a generic intro. CSS lives in `frontend/src/components/aiHelper.css` (extracted from `WorkflowsPage.css` so styles load on McpPage too). Both helpers share `parseApplyBlocks` from `ApiCallAiHelper.tsx` (the `KRONN:APPLY` wire contract). TD-helpers-unify: a future refactor should extract a shared `<AiChatHelperShell>` so the two helpers stop duplicating ~60% of lifecycle code.

**API endpoints:**
- `GET /api/mcps` — overview (servers + configs with masked secrets + customized_contexts)
- `GET /api/mcps/registry` — built-in registry (searchable, includes token_url/token_help)
- `GET /api/mcps/registry/missing-runtimes` — catalogue plugins whose programs (`npx`, `uvx`…) are absent from this machine, so the add dialog warns before the add
- `POST /api/mcps/refresh` — scan & detect
- `POST /api/mcps/bundles/preview` — review selected keys and their exportability
- `POST /api/mcps/bundles/export` — download a safe-clear or encrypted-value bundle
- `POST /api/mcps/bundles/import` — validate and import a bundle without widening scope
- `POST /api/mcps/configs` — create config (auto-creates server from registry if needed); its scope is exactly the request's `is_global`, `project_ids` and `include_general` (omitted = `false`)
- `POST /api/mcps/configs/:id/probe` — run display-safe readiness checks for a configured plugin
- `PUT /api/mcps/configs/:id` — update config (label, env, global, args)
- `DELETE /api/mcps/configs/:id` — delete config
- `PUT /api/mcps/configs/:id/projects` — set project linkages
- `POST /api/mcps/configs/:id/reveal` — decrypt and reveal secrets
- `GET /api/mcps/context/:project_id` — list MCP context files for a project
- `GET /api/mcps/context/:project_id/:slug` — read a single MCP context file
- `PUT /api/mcps/context/:project_id/:slug` — update a MCP context file

### AI audit pipeline

4-state system computed from filesystem (not DB):

```
NoTemplate → TemplateInstalled → Audited → Validated
```

- **Detection**: `scanner::detect_audit_status()` checks `docs/AGENTS.md` existence, `KRONN:BOOTSTRAP`/`{{` markers, and `KRONN:VALIDATED` marker.
- **TODO counting**: `scanner::count_ai_todos()` walks `docs/*.md` files and counts `<!-- TODO` occurrences. Exposed as `Project.ai_todo_count` (computed on-the-fly by `enrich_audit_status()`).
- **Template install** (`POST /api/projects/:id/install-template`): copies `docs/` skeleton + redirectors (CLAUDE.md, .cursorrules, etc.) non-destructively, injects bootstrap prompt block (`KRONN:BOOTSTRAP:START` to `KRONN:BOOTSTRAP:END`).
- **AI audit** (`POST /api/projects/:id/full-audit`): SSE-streamed chained analysis — 9 foundation steps (`ANALYSIS_STEPS`) then the 7 focused sub-audits, 16 steps total under a single per-project lease. Each step runs an agent call with `full_access: true` and default profiles (Architect + Tech Lead + Mentor) for multi-perspective analysis. Bootstrap block removed before audit starts. Resume is by `resume_run_id` (server-derived kind + contiguous checkpoint). The legacy `/ai-audit` route was removed in 0.9.0. **Detached runs**: full, specialized and partial audit producers run independently of their SSE subscribers, so closing the interface or MCP bridge does not stop them. A backend restart still interrupts a running audit; boot reconciliation preserves its persisted checkpoint, and `audit_status` reports whether a `resume_run_id` is available. `[src: file: backend/src/api/audit/mod.rs:76-83#detach_sse_stream]` `[src: file: backend/src/api/audit/full.rs:3961#detach_sse_stream]` `[src: file: backend/src/api/audit/drift.rs:2459#detach_sse_stream]` `[src: file: backend/src/db/audit_runs.rs:931-962#reconcile_stale_runs]` `[src: file: backend/scripts/disc-introspection-mcp.py:11329-11343#audit_launch]`
- **What an agent prompt names about other repos (KT-926)**: a prompt goes to the model provider, which may be a remote service, so the only repo besides the project at hand that a Kronn prompt names is one the user explicitly linked to it (`Project.linked_repos`, a voluntary declaration). No prompt carries the list of the machine's other Kronn projects (name + absolute path): not a Full or partial audit step, not the audit's validation and briefing discussions, not any other discussion, orchestration round or workflow Agent step. The candidate-pool block (`format_kronn_projects_universe_for_prompt`), its wiring (`compute_companion_context`, the `extra_context` argument of `execute_step` and `build_step_prompt`) and its instructions — read another repo's `docs/AGENTS.md`, write a `## Suggested companion repos` section into the audited repo's own `docs/AGENTS.md` — are gone; what an audit records about neighbouring repos comes from what the audited repo says (manifests, compose files, `.gitmodules`, imports). A linked repo is named inline in every Full / partial audit step, which also opens it to be read (KT-2457, `api/audit/linked_reach.rs`), and, for discussions and workflow Agent steps, read from `docs/linked-repos.md` (pull, not inlined — 0.8.4 #295). Pinned by running the real entry points on a scripted `claude` with three other projects registered and reading the prompt it was handed: both audit pipelines `[src: file: backend/src/api/audit/agent_launch_tests.rs:1348-1428#step_prompts_of]`, discussions including the audit briefing and validation `[src: file: backend/src/api/discussions/companion_privacy_tests.rs:220-229#no_discussion_names_an_unlinked_kronn_project]`, a workflow Agent step `[src: file: backend/src/workflows/runner_tests_up.rs:1667-1726#an_agent_step_prompt_names_no_unlinked_kronn_project]`, over the shared fixture `[src: file: backend/src/api/other_projects_fixture.rs:1-24#KT-926]`. An earlier audit's `## Suggested companion repos` section in a `docs/AGENTS.md` is left as it is.
- **Validation**: creates a Discussion with title "Validation audit AI" and a locked prompt — inserted in the SAME transaction as the run's terminal status, with the agent spawned only after that commit. The AI asks questions about ambiguities/TODOs, updates `docs/` files after each answer. Frontend detects validation-in-progress by matching discussion title + project_id. Project page only shows "validation en cours" + link (no validate button).
- **Partial validation (KT-931)**: a Full run some of whose steps failed still gets this validation discussion, for the steps that succeeded — it just stays `Interrupted` (only a run where every step succeeded can earn the Validated badge), and the prompt's leading block names the steps a resume will redo. The one gate: the founding step (`docs/AGENTS.md`'s own step, step 1 of the chain, found by its `target_file` rather than a hard-coded index) must itself have succeeded — without the entry point the documentation has nowhere to start from, so that case gets no validation discussion at all, only the usual resumable-run checkpoint. A run where nothing succeeded, or whose documentary-optimization pass found an invented link, also gets none. `[src: file: backend/src/api/audit/full.rs:3420-3434#validation_wanted]` `[src: file: backend/src/api/audit/full.rs:3995-4007#founding_step_index]`
- **Completion detection**: the prompt instructs the AI to include `KRONN:VALIDATION_COMPLETE` in its final message. The backend parses it once and stamps it durably on the audit run (KT-1122); the frontend reads that verdict (`GET /api/projects/:id/validation-state`) and shows a green banner with "Marquer l'audit comme valide" button — only in the discussion view, and only when the server would accept it (otherwise it shows the reason). See [audit-run-states](audit-run-states.md).
- **Mark validated** (`POST /api/projects/:id/validate-audit`): injects `<!-- KRONN:VALIDATED:YYYY-MM-DD -->` at end of `docs/AGENTS.md`.

**Skill auto-detection**: between audit Phase 2 and Phase 3, `detect_project_skills()` scans project filesystem for config files (Cargo.toml, tsconfig.json, go.mod, etc.) and maps them to skill IDs. Detected skills are saved to DB and used for the validation discussion.

**API endpoints:**
- `POST /api/projects/bootstrap` — create project from scratch (dir + git init + template + discussion)
- `GET /api/projects/:id/docker` — inspect the first supported Compose file at the project root (`compose.yaml`, `compose.yml`, `docker-compose.yaml`, then `docker-compose.yml`). The response merges configured services with `docker compose ps -a`, so services without a container remain visible.
- `POST /api/projects/:id/docker` — run the closed `start`, `stop` or `restart` action against the complete Compose project or one service. The service must be present in `docker compose config --services`; no arbitrary command, Compose path or working directory is accepted from the client. Commands are time-bounded and use the project's original absolute host path when the Docker daemon needs host-visible bind mounts.
- `GET /api/projects/:id/dependency-updates` — bounded dependency health summary; native read-only manager checks share a pinned Renovate local dry-run fallback when their runtime is unavailable or fails. Results use a six-hour in-memory cache plus a durable manifest-fingerprinted project cache; the configured cadence (weekly by default) is evaluated only when the Overview is opened, so startup never scans repositories. Add `?refresh=true` to bypass both caches.
- `PUT /api/projects/:id/dependency-updates` — configure the opportunistic dependency-review cadence (`interval_days`, 1–365, or `null` for manual-only). This changes scheduling only and never runs a package update.
- `GET /api/projects/:id/source-files` — bounded source tree; add `?shallow=true` for the repository-root first pass used by progressive Code-view loading
- `POST /api/projects/:id/install-template` — copy template, inject bootstrap
- `POST /api/projects/:id/full-audit` — SSE streaming chained audit (16 steps)
- `POST /api/projects/:id/validate-audit` — mark audit as validated

**0.8.2 hardenings (`AuditKind` + anti-repetition + `audit_runs`):**

- **`AuditKind` enum** (`models::projects::AuditKind`) — `Full` expose les 9 étapes de fondation et son lancement exécute la chaîne complète de 16 étapes (9 + 7 passes ciblées). Les kinds exhaustifs sont `Full`, `Drift`, `Security`, `Docker`, `Performance`, `Accessibility`, `Rgaa`, `Database`, `ApiDesign`, `CodeQuality`, `Custom`. Chaque kind dispatche son prompt système dédié dans `api/audit/mod.rs`. Un audit Security n'est plus un audit Full avec du focus sécu en plus.
- **Mandatory baseline checklist (Step 8, tech debt)** — 5 groupes conditionnels non-skippables : Dockerfile, compose, CI, hygiène de suivi/déploiement des `.env*` (jamais leur contenu ni leurs secrets), web a11y/CSP. Un sixième groupe, Community Standards, ne s'applique que si le dépôt montre une intention OSS. Le cap par run est de 30 TDs, avec Critical/High exempts du cap.
- **Anti-repetition triplet** — (1) slug-matching sur les TDs existantes : un nouveau scan qui trouve une TD avec un slug légèrement différent REUSE l'ID existant et APPEND une entrée `audit_history` au lieu de créer un doublon ; (2) reconciliation pass : les TDs disparues entre deux audits sont marquées `Resolved` (pas orphelines) ; (3) statuts probants `Verified in source` / `Inferred`, complétés selon le cas par `Blocked upstream`, `Mitigated`, `Confirmed by user` ou `Rejected`. Le slug-churn (le pire anti-pattern d'audit) est désormais bloqué par construction.
- **`audit_runs` table** (migration 050) — une row par invocation : `id, project_id, kind, agent_type, started_at, ended_at, duration_ms, status, td_critical/high/medium/low/total, td_resolved_since_last, td_new_since_last, td_carried_over, health_score, report_path, recommendations_json`. Source de vérité pour la sparkline du badge santé et la chip "delta depuis dernier audit". Accessible via `db::audit_runs::{list_recent, latest_completed}`.
- **Health score** — `compute_health_score(critical, high, medium, low) -> u8` (0–100). Calibration : Critical 12 pts, High 4 pts, Medium 1.5 pt, Low 0.3 pt. Calé sur l'audit DOCROMS_WEB de mai (1C/6H/6M/5L → 53 = "significant debt"). Clampé `[0, 100]`.
- **Cluster detector + recommendations** — à la fin de la chaîne, avant l'écriture terminale atomique et la discussion de validation, le Full audit inspecte la distribution des TDs et émet des `AuditRecommendation` (kind à recommander, raison textuelle, cluster_size). Persisté dans `audit_runs.recommendations_json`. Surface en chip cluster dans le health badge ("4+ TDs Security → lance un audit Security"). Cap : top 3 recos par run.
- **Audit elapsed counter** — frontend lit `AuditProgress.started_at` (RFC3339), parse en `auditStartedAt: number | null`, et drive un ticker `setInterval(1s)` qui re-render uniquement quand `auditActive`. Aucun nouvel event SSE — purement client-side.

### Token usage & cost tracking

- **Per-message cost**: `messages.cost_usd` column (migration 024). Real cost from Claude Code `result` stream event (`cost_usd` field). Fallback: static estimation via `core/pricing.rs` (per-provider pricing table: Anthropic, OpenAI, Google, Mistral, Amazon).
- **`StreamJsonEvent::Usage`**: captures `input_tokens`, `output_tokens`, and `cost_usd: Option<f64>` from Claude Code's stream-json output. `cost_usd` is `Some` on the `result` line, `None` on intermediate `message_delta` events.
- **Stats API**: `GET /api/stats/tokens` → `TokenUsageSummary` (total tokens/cost, by_provider, by_project, top_discussions, top_workflows, daily_history 30 days). `GET /api/stats/agent-usage` → per-agent breakdown with project detail.
- **Frontend**: `UsageSection` component in Settings. Summary cards, provider bar, project bars, daily stacked chart (CSS-only), collapsible top-5 lists. Toggle tokens/cost view. Filter discussions/workflows. Discussion names are clickable (navigates to discussion page).
- **CLI-wide ccusage report**: `GET /api/usage` prefers an explicit `KRONN_CCUSAGE_BIN`, then a global/PATH install, conventional npm/pnpm/bun bin directories, and finally an existing `npx`/`pnpm dlx`/`bunx` package cache. Docker keeps using its bundled binary with `HOME=/host-home`; native macOS/Linux/Windows preserves the real process home so ccusage can discover local CLI logs. `KRONN_USAGE_HOME` overrides either mode. The Settings card can filter the report by detected agent or exact model; per-model token components returned by the backend let the UI recompute the visible input, output, cache, total-token and cost figures instead of estimating them. Its expanded analysis aggregates models over the active period/filter, identifies total-token and total-cost leaders, and ranks cost efficiency as tokens per dollar. Zero-cost models are shown as local/free; the UI explicitly avoids presenting this ratio as a response-quality score.
- **Message cost (KT-894)**: `pricing::price_reply` uses the agent's own reported cost when it gives one, else `pricing::message_cost` prices the detailed counters (`TokenCounters`: input not served from cache, cache reads, cache writes, output) at the per-1M-token rates of the model that served the reply. A missing counter or an unconfirmed rate yields `CostOutcome::Unknown(reason)`, persisted as a NULL `cost_usd` — never a figure from an assumed input/output split. The counters and the unknown reason are stored per reply in `message_usage` (migration 202), which feeds `DiscussionTokenCost.in_app_breakdown` and `TaskExecutionUsage.in_app_breakdown`. Codex's `input_tokens` includes its cached share, Claude's does not; `TokenCounters::from_agent_report` normalises both.

### DB management API
- `GET /api/config/db-info` — returns DB size and record counts per table.
- `GET /api/config/export` — full JSON dump of all data.
- `POST /api/config/import` — restore from JSON dump.
- UI in Config page with counters, export button, import button.

### Agent colors (consistent everywhere)
- Claude Code: `#D4714E` (terracotta)
- Codex: `#10a37f` (OpenAI green)
- Vibe: `#FF7000` (Mistral orange)
- GitHub Copilot: `#238636` (GitHub green)
- Gemini CLI: `#4285f4` (Google blue)
- Kiro: `#7B61FF` (Kiro purple)

### Continual learning (0.10.0, opt-in beta)

- Disabled by default because promotion writes durable truth into
  `~/.kronn/user-context/learnings.md` or the project's `docs/learnings.md`.
- When enabled, agents receive the typed `learning_propose` MCP tool. A
  candidate carries its kind (`fact`, `preference`, `inference`) and explicit
  evidence; it is never silently extracted from ordinary prose.
- Evidence existence and optional faithfulness checks inform a mandatory human
  validation modal. Only a validated candidate is promoted into a learning
  document; reject and stale states remain auditable.
- A global pending badge keeps the review queue visible. Manual discussion
  archive can surface the validation flow, while automatic archive never opens
  a modal in the middle of a pipeline.
- Disabling stops new proposals and removes the injected project pointer without
  deleting validated learnings. Pending candidates remain reviewable so the
  queue can be drained. See
  [`continual-learning-0.10.0-spec.md`](../research/continual-learning-0.10.0-spec.md).

## Separation of concerns

- `models/` — Pure data structures, no logic.
- `api/` — HTTP handlers, request validation, SSE streaming.
- `core/` — Business logic (config, scanning, registry).
- `db/` — SQLite persistence, migrations, CRUD operations.
- `agents/` — External CLI process management.
- `workflows/` — Workflow engine: triggers, steps, template rendering, workspaces, tracker adapters (GitHub).

## Data flow

```
User → nginx (gateway:3456)
  → /api/* → backend (axum:3140)
    → [auth middleware] → handlers → state (SQLite via Database struct) / agent runner → SSE response
  → /* → frontend (nginx:80)
    → React SPA → fetch /api/* via api.ts (with Bearer token if auth enabled)
```

### Workflow execution flow (implemented)

```
WorkflowEngine (polling loop, ticks every 30s)
  → check cron triggers → spawn run (respect concurrency_limit, counted per
    rendered concurrency_key when the workflow declares one)
  → check tracker triggers → poll API → reconcile (skip already-processed) → spawn run per new issue
  → manual trigger via API → spawn run immediately

WorkflowRunner (per run)
  → create workspace (git worktree add -b kronn/<workflow>/<run-id> [<base_ref> after fetch])
  → run workspace hooks: after_create
  → run workspace hooks: before_run
  → for each step:
    → resolve the step's inputs from the current context
    → dispatch by step_type (command, API, decision, Agent, Gate, data, child workflow…)
    → for Agent steps: resolve tools and prompt, run the agent or debate, monitor progress
    → on failure: retry with exponential backoff (if configured)
    → evaluate on_result conditions (stop/skip/goto)
    → record StepResult (output, tokens, duration)
  → run workspace hooks: after_run
  → cleanup workspace (Kronn's judged removal)
  → run workspace hooks: before_remove
  → emit SSE events throughout for real-time UI updates
  → on Success (top-level linear run): classify the outcome (no_op | changed)
```

**Runs without changes (KT-1100).** A successful top-level run whose steps
all declared or proved that they changed nothing is stored with
`outcome: no_op` (`workflows/run_effect.rs`, fail-closed: anything unknown is
`changed`). An Exec step declares it with a `KRONN_NOOP` line, an Agent step
with `"no_change": true` in its envelope; an identical Artifact publish, a GET
call and the pure data steps are inferred. The run list hides these runs by
default and folds a streak of them into one row; they are purged after 24 h,
and `Workflow.retention` overrides each window per workflow (human-only on a
stored workflow: an agent's update is refused, a `kronn/` re-import keeps it). Rules and purge:
[`operations/db-backup.md`](../operations/db-backup.md#runs-without-changes-kt-1100).
`[src: file: backend/src/workflows/run_effect.rs:23-24#NOOP_MARKER]` `[src: file: backend/src/workflows/run_effect.rs:32-85#is_candidate]`

**Agents chosen at launch (KT-1025).** A manual launch (`POST
/api/workflows/{id}/trigger`, a discussion or Artifact action launch, MCP
`workflow_trigger`) may carry `step_agents`: step id or name → `{agent, model?,
reasoning_effort?}`. It is checked before any snapshot or run row exists:
unknown or non-Agent step, a step named twice, an agent that is not installed
and enabled, a `Custom` agent (its named connection is chosen in the workflow),
declared `tools` or a kept `max_tokens`/effort the agent cannot apply, or a
model the catalogue refuses. The choice is stored in the run's
`trigger_context.__step_agents__` (keyed by step id, unchanged steps dropped),
never in the workflow. `execute_run` applies it to the run's copy after the
approval check, so a Gate approval or an interrupted resume — which reload the
definition from the database — keep it, and the step provenance names the agent
actually used. Only agent, model and effort are replaced; tier, budget, tools
stay, and a named connection stays only while the agent does.
`[src: file: backend/src/workflows/step_agents.rs:91-155#validate]` `[src: file: backend/src/workflows/step_agents.rs:253-310#apply_to_step]` `[src: file: backend/src/workflows/runner.rs:1703-1723#apply_from_run]`
`[src: file: backend/src/api/workflows.rs:8294-8296#admit_step_agents]` `[src: file: backend/src/api/workflows.rs:8293-8352#admit_step_agents]` `[src: file: backend/src/api/workflows.rs:8064#TRIGGER_CONTEXT_KEY]`

**Run preflight and the connection/key rule (KT-2045, KT-2055).** A fresh run
(not a resume) is checked before anything runs, its `before_run` hook included:
every Agent step it will certainly start, read as it will run (hydrated from its
Quick Prompt, so the QP's connection counts), the `multi_agent_review` reviewer
of each, and the Agent steps of the sub-workflows its `SubWorkflow` steps start
(transitively, each child once, so a cycle ends). A step must be launchable — a
`Custom` step, or a `LiteLlm`/`Nvidia` step naming a connection, runs over HTTP
on it and needs no local binary nor the legacy `lite_llm.base_url`
(`step_can_launch`, also what a launch-time agent choice is held to) — and pass
`step_connection_refusal`: a named connection must exist for the agent, have an
endpoint and hold the key its preset needs; a `LiteLlm`/`Nvidia` step without one
needs its provider key when the preset requires one (a LiteLLM proxy may run
keyless). A blank `connection_id` is no connection. The same rule runs again in
`execute_step` before any request, for whatever the preflight cannot see: a
resumed run, a key removed while a Gate waits, shadows and the shadow-merge
condenser, `on_failure` steps, fallback links (a link the rule refuses is
skipped like one that cannot launch). The refusal names the step and, for a
child, the sub-workflow it lives in.
`[src: file: backend/src/workflows/run_preflight.rs:311-449#planned_agent_steps]` `[src: file: backend/src/workflows/runner.rs:1987#planned_agent_steps]` `[src: file: backend/src/workflows/step_agents.rs:190-200#step_can_launch]`
`[src: file: backend/src/workflows/steps.rs:1818-1833#step_connection_refusal]` `[src: file: backend/src/workflows/steps.rs:1839-1851#provider_key_refusal]` `[src: file: backend/src/workflows/steps.rs:323-353#connection_refusal_outcome]` `[src: file: backend/src/core/agent_fallback.rs:963-969#select_refusing]`
