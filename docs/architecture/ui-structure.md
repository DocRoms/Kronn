# UI structure

Canonical description of the app's pages, tabs and component layout.

The initial React loading screen and lazy-route fallback reuse `KronnMark` at
100 px, rotating the whole mark once every six seconds. Reduced-motion users
see a static mark. Startup hints and backend timeout/retry recovery remain
independent of that decorative animation; other spinners are unchanged.
Since KT-1883 that screen is `LoadingState` (size lg, `fullscreen`) in
`components/ui/`, which `components/LoadingState.tsx` re-exports.
`[src: file: frontend/src/components/ui/LoadingState.tsx:86]` `[src: file: frontend/src/App.tsx:188-195]`
`[src: file: frontend/src/components/ui/LoadingState.css:49-53#ui-loading-mark]`

Moved out of `docs/AGENTS.md` (KT-191): it weighed 53 167 bytes — 63,6 % of a
file every session reads in full — while being needed only when actually
touching the UI. The content below is unchanged; load it on demand.

## Routing

Every dashboard page has an address; the address decides which page is shown,
so back, forward and reload follow it. React Router 8 runs in Data mode.

| Page | Path |
|------|------|
| Projets | `/projects`, `/projects/:projectId` for the project open in the master/detail workspace (picking one is a history step; the first one the page opens on its own replaces the bare address), `/projects/:projectId/:view` for one of its views (`overview`, `discussions`, `tasks`, `audit`, `docs`, `code`, `docker`, `git`, `resources`) — `code?file=<path>&line=<n>` opens a file at a line and the file the reader then opens in the tree, or reaches through the next/previous match, rewrites `?file=` (a history step, without the line), `docs?folder=<path>` a docs folder. A bare project address opens on the view the reader used last (localStorage) |
| Discussions | `/discussions`, `/discussions/:discussionId` for the open discussion, `?message=<id>` to reveal one of its messages, `?question=<key>` for the latest decision card of a key, `/discussions/compare/:runId` for a comparison (a Compare batch or a free selection), restored from its run. A bare `/discussions` reopens where the previous visit left off (sessionStorage checkpoint) |
| Planification | `/planning`, `/planning/:taskId` for the task open in the detail pane |
| Automatisation | `/workflows`, `/workflows/:workflowId`, `/workflows/:workflowId/runs/:runId`, the workflow wizard at `/workflows/new` (create) and `/workflows/:workflowId/edit`, and one segment per tab — `/workflows/qp/:qpId?`, `/workflows/qa/:qaId?`, `/workflows/qe/:qeId?`, `/workflows/skills/:skillId?`, `/workflows/profiles/:profileId?`, `/workflows/directives/:directiveId?` (the three tabs of « Consignes des agents », KT-1924; `?project=<id>` filters the list on a project — see [agent instructions](agent-instructions.md)). A bare `/workflows` reopens where the previous visit left off (localStorage record, read by the route, which replaces the bare address with it); an explicit address, Back and Forward are what they say, and a preset arriving at the bare address opens the wizard on the workflows list instead. A remembered resource the loaded list no longer knows is let go in place of its address |
| Artifacts | `/pages`, `/pages/:pageId` for the open Artifact — redirects to `/projects` until the capability is activated. A bare `/pages` reopens where the previous visit left off (localStorage checkpoint), else the first Artifact |
| Plugins | `/plugins`, `/plugins/:configId` for the config open in the detail panel — kept while the overview is still loading; a config the loaded overview does not know is let go in place of the address |
| Config | KT-1923 — five sub-pages, one address each: `/config/you`, `/config/agents`, `/config/work`, `/config/security`, `/config/system`; `/config` alone, an unknown segment or an unknown anchor on `/config` open the first. An anchor is the hash, `/config/<sub-page>#<anchor>` — a section (`#settings-server`) or a setting (`#run-payload-retention`) — brought into view on arrival once the page has settled: the anchor must exist, a setting must be enabled (its value loaded) and its position must hold still, then a section scrolls to the top and a setting to the centre with the focus; content still loading above it is followed for a short while, until the reader scrolls. An arrival on a section also opens its fold and puts the focus on its heading. Every anchor of the old single page (`/config#settings-usage`, `#credentials`, `#artifacts`…), and an anchor asked on another sub-page's address, is replaced by its own sub-page's address. The list on the left (search, the five sub-pages, the design system apart) and the links to the sections under a sub-page's name are links to these addresses: a section link scrolls in the page and replaces the address, a sub-page or a hit of another sub-page is a step Back can undo, Ctrl/Cmd-click opens a new tab; `/config/artifacts?origin=<site>` opens the allowed-sites section with a site typed in (never added) — an arrival, consumed into `/config/work#settings-artifacts` so a reload or a Back never replays it. The design system is `/config/design-system[/components]` (KT-1987) |

`/` and any unknown address redirect to `/projects`, keeping the hash and the
query. `[src: file: frontend/src/lib/routes.ts:21-29]`
`[src: file: frontend/src/routes/HomeRedirect.tsx:8-11]`

Views that take the whole window, outside the dashboard shell:

| View | Path |
|------|------|
| An Artifact on its own | `/standalone/pages/:pageId`, with optional view parameters in the query (`?tv=1&scene=…`, handed to the Artifact as `page.params`) |
| Mosaic of Artifacts | `/standalone/pages/mosaic?page=…&page=…&layout=…` |
| Mosaic of discussions | `/standalone/discussions/mosaic?discussion=…&discussion=…&layout=…` |

A mosaic's members and layout are its query string; changing the layout
rewrites the address in place. An invalid mosaic (fewer than two members)
redirects to `/projects`. `[src: file: frontend/src/lib/routes.ts#STANDALONE_ROOT]`
`[src: file: frontend/src/lib/discussion-mosaic-navigation.ts#discussionMosaicRoute]`
`[src: file: frontend/src/routes/StandaloneDiscussionsMosaicRoute.tsx:7-19]`

**Legacy `#…` deep links keep working, permanently.** They are stored in Live
Artifacts, in messages, in bookmarks and in the CLI, so each one redirects to the
address that replaced it, from one place: `legacyHashToPath` in
`lib/legacyRoutes.ts`, applied by the app root whatever path it was opened
on. `#discussion-<id>?message=…`, `#project-<id>`, `#page/<id>?…`,
`#pages/mosaic?…`, `#discussions/mosaic?…`, `#settings/artifacts?…` and
`#config` are all mapped. An id that cannot be decoded (`#page/%E0%A4%A`)
names nothing: the link lands on its page, bare, rather than on an address
the router cannot read; the same id in a direct address is handed to the
page as it is, like any unknown id. Any other hash is left alone by the
app root: only Configuration reads it, as the anchor (a section or a
setting) to bring into view, after sending it to the sub-page that holds it
(KT-1923: one table, `SETTINGS_SECTIONS`, places every section and the
anchors inside it). When one of Configuration's own links sets the anchor,
the page has already scrolled: the route is told so in memory, for that one
move only, never in the history entry, so a reload, Back or Forward to the
entry is an arrival like any other.
`[src: file: frontend/src/routes/SettingsRoute.tsx:56-75]`
`[src: file: frontend/src/lib/routes.ts#settingsRedirectPath]`
`[src: file: frontend/src/lib/revealWhenSettled.ts#revealWhenSettled]`
`[src: file: frontend/src/lib/legacyRoutes.ts:11-49]`
`[src: file: frontend/src/App.tsx:186-189#legacyHashToPath]`

- **Route table** — `App` is the root route (setup gate, legacy redirect)
  and renders its outlet: the dashboard layout around its pages, or a
  whole-window view. The dashboard shell renders the matched page in its own
  `<Outlet>`.
  `[src: file: frontend/src/router.tsx:13-17]`
  `[src: file: frontend/src/routes/appRoutes.tsx:14-31]`
  `[src: file: frontend/src/routes/dashboardRoutes.tsx#dashboardRoutes]`
  `[src: file: frontend/src/App.tsx:215-218#Outlet]`
  `[src: file: frontend/src/pages/Dashboard.tsx:1369-1372#Outlet]`
- **Paths** — spelled out once, in `lib/routes.ts`. Components navigate with
  `useKronnNavigate()`, never with a literal path.
  `[src: file: frontend/src/lib/routes.ts:1-8]`
  `[src: file: frontend/src/hooks/useKronnNavigate.ts#useKronnNavigate]`
- **Route components** — one per page under `routes/`, each its own lazy chunk.
  It reads the shell's outlet context and maps it to the page's props; the
  pages themselves do not know the router.
  `[src: file: frontend/src/lib/dashboardContext.ts#DashboardOutletContext]`
  `[src: file: frontend/src/routes/lazyRoutes.ts:6-12]`
- **Page shell** — every page renders inside its own error zone and loader,
  keyed by page so a crashed page does not take the next one down.
  `[src: file: frontend/src/routes/dashboardRoutes.tsx#pageRoute]`
  `[src: file: frontend/src/routes/RouteShell.tsx#RouteShell]`
- **Artifact links** — a sandboxed Artifact asks the parent to open a link; the
  relay resolves any same-origin address of the app (a legacy hash included)
  to its canonical path and follows it in the current tab, and opens anything
  else in a new one. `[src: file: frontend/src/lib/live-page-sandbox.ts#internalKronnLinkPath]`
  `[src: file: frontend/src/lib/live-page-sandbox.ts:992-1000#navigateInternal]`
- **Arrival intents** — what a navigation asks the page to do once it lands
  (run the agent, focus a batch group, open a discussion's Git panel on a
  workspace, flash a just-improved Quick Prompt, point Configuration at the
  agent tier a model error names) travels as history state and is
  consumed by replacing the entry without it, so a reload or a Back never
  replays it. `[src: file: frontend/src/routes/useLocationIntent.ts:9-20]`
- **Every selection has an address** — the shell's outlet context carries
  fleet data and services, plus one hand-off: the prefill of a new
  discussion (`discPrefill`), a one-shot the Discussions page copies into its
  form and clears at once. Nothing else is handed from page to page. A page that can be owned by its caller takes the open resource and a
  change callback (`selectedTaskId`/`onSelectedTaskChange`, `selection`/
  `onSelectionChange`, a project's `location`/`onLocationChange`,
  `compareRunId`/`onCompareChange`, …) and still works alone, keeping its own
  selection. A change callback says why (`SelectionReason`): `change` is the
  reader's pick, a step Back can undo; `restore` is the page's own adjustment —
  its first report, or dropping a resource the loaded list does not know — and
  replaces the current entry instead. What a view opens on its own while its address names
  nothing (the default file of a project's code view) is written into the
  address in place, so the entry names what it shows; content that arrives
  late follows the address of the moment, not the one it was asked for.
  `[src: file: frontend/src/components/SourceCodeViewer.tsx:255-261#defaultPath]`
  The bare address of a page that remembers its last visit
  is resolved by the route, never by the page. Nothing crosses pages through
  `sessionStorage`: a deep link is an address, plus an arrival intent for
  what it does once. The tab of the page already open is not a navigation.
- **Back must win, three rules** (found in a real browser, each one tested):
  the router applies its state synchronously (`useTransitions={false}` on
  `RouterProvider`), because a navigation render wrapped in a transition can
  be interrupted by the next one — Back right after a click — and never
  commit; a route's change callback keeps its identity across navigations and
  reads the address through a ref, because the page lists it in an effect's
  dependencies and a new identity would make that effect restate the previous
  selection over the address Back just restored; and the pages whose
  following of the address is an effect receive `addressToken`, the router's
  location object, new on every navigation — the id alone looks unchanged
  when A → B → A never committed B, and Back to the first entry keeps its key.
  `[src: file: frontend/src/main.tsx:53-58#useTransitions]`
  `[src: file: frontend/src/routes/DiscussionsRoute.tsx#addressed]`
  `[src: file: frontend/src/routes/DiscussionsRoute.tsx:102#addressToken]`
  `[src: file: frontend/src/pages/DiscussionsPage.tsx:245-249#addressToken]`
  `[src: file: frontend/src/pages/DiscussionsPage.tsx:2421-2430#addressToken]`
- **Open in a new tab** — anything that opens a view with an address opens it
  in a new tab on Ctrl/Cmd/Shift-click or a middle click, and in this tab on a
  plain click. The dashboard tabs, the run-card links and an Artifact's
  links to its related discussion, workflows and publication runs are real
  `<a href>` links (`components/AppLink.tsx` for anything rendered outside a
  router), so the context menu and the URL preview work too. Every other row,
  card or button keeps its element, and so its exact look: it spreads
  `newTabClickProps(path)`, which opens the modified clicks itself and leaves a
  click on a control nested in it (favourite, menu, checkbox) to that control.
  `CollectionShell` does it for every list through `getItemPath`. When a jump also
  carries an arrival intent (the agent tier a model error names, the workspace
  whose Git panel to open), the new tab gets the address alone: the intent
  lives in this tab's history. Not covered: a jump that is only an intent (a
  batch group to focus, on the bare Discussions address), rows in
  multi-selection, where a click ticks, and actions that merely end on a page
  (create a discussion, a bundle, a workflow). Inline text links to an address
  are `AppLink`s with the shared `kr-inline-link` look.
  `[src: file: frontend/src/lib/newTabNavigation.ts#newTabClickProps]`
  `[src: file: frontend/src/lib/newTabNavigation.ts#NESTED_CONTROL]`
  `[src: file: frontend/src/components/CollectionShell.tsx:435-440]`
- **Menu (KT-2767)** — `MENU_PAGES` lists the buttons once, for the bar and for Settings › You › Interface; a hidden page keeps its address, and shows its button while it is open. `[src: file: frontend/src/lib/menuPages.ts#MENU_PAGES]`
- **Serving** — a reload on a deep address needs the server to answer it with
  `index.html`: nginx does under Docker, the embedded desktop server does
  through `frontend_spa_service`. Unknown `/api/…` and `/assets/…` paths stay
  plain 404s. `[src: file: frontend/nginx.conf:17-19]`
  `[src: file: backend/src/core/frontend_spa.rs:20-50]`

The agent usage section at `/config/agents#settings-usage` opens on the latest
day with data. Weeks start on Monday. Yearly and All time share a monthly
report, with a year picker only in Yearly. Selecting an agent opens its details.
Coverage counts linked CLI sessions with at least one counter across all dates.
Kronn adds ccusage's local CLI estimates and known HTTP amounts recorded on
agent replies, workflow attempts, shadow runs and original audit steps. A missing
amount stays unknown. CLI filters affect the CLI breakdown only. The HTTP report
remains available without ccusage and refreshes independently of tab changes.
[src: file: backend/src/api/usage.rs#recorded_http_costs]

On the seven dashboard pages, the first Tab reveals “Skip to content”.
Enter focuses the main landmark without changing the address. While a
list has no selection, its translated navigation label gives screen readers
a level-one heading. Opening an object hides that fallback and exposes the
object title as the page heading. Settings supplies its own heading.
[src: file: frontend/src/pages/Dashboard.tsx:772-781#dash-skip]
[src: file: frontend/src/pages/Dashboard.tsx:1367-1369#dashboard-content]
[src: file: frontend/src/pages/Dashboard.css:773-775#dash-fallback-title]

Dashboard tabs (current / planned):

| Tab | Status | Content |
|-----|--------|---------|
| Projets | Done | Master/detail project workspace with independent list/detail scrolling, filters and sorting. Per-project views: overview, discussions, tasks, docs/audit, resources, **Code**, **Git** and **Docker**. The Docker view detects a Compose file at the project root, reports configured/running/not-created services with container, health and published-port details, and offers explicit start/stop/restart controls for either the stack or one validated service. `[src: file: frontend/src/components/ProjectDockerPanel.tsx:260-356#actionButton@use]` Tasks lists explicit project work plus tasks inherited through a linked project discussion, supports quick creation/completion, opens the global backlog and deep-links each row to its full Planning detail. `[src: file: backend/src/db/planning.rs:1665-1671#planning_task_discussions]` `[src: file: frontend/src/components/ProjectTasksPanel.tsx#createTask] [src: file: frontend/src/components/ProjectTasksPanel.tsx:171-175#onOpenPlanning]` Discussion/task totals are shown in their tabs; Discussions renders the ten newest entries first and can load 10, 50 or all older entries. `[src: file: frontend/src/components/ProjectCard.tsx:1798-1801#projectTaskCount]` `[src: file: frontend/src/components/ProjectCard.tsx:272-273#visibleDiscussionCount]` `[src: file: frontend/src/components/ProjectCard.tsx:2691-2716#discussionLoadAmount]` Code switches between the read-only source explorer and an on-demand syntax-aware Git diff with separate working-tree and committed-on-branch files. `[src: file: frontend/src/components/ProjectCodePanel.tsx:26-98#committed_files]` The overview exposes browser-safe repository + PR/MR shortcuts, branch/latest-tag/upstream state, local changes, a bounded language breakdown and cached dependency-update health for JavaScript, Composer, Cargo, Go, Bundler, NuGet, Poetry and Gradle manifests. Dependency checks prefer bounded read-only manager commands; failed or unavailable runtimes share one pinned Renovate local dry-run fallback, including Gradle/Android and locked Bundler projects without a matching host toolchain. Failures remain explicit, results expire after six hours or any manifest/lockfile change, and the UI supports a forced refresh. When the host has no Composer, Kronn first probes an already-running Docker Compose service, then falls back to the official Composer image with the manifest directory mounted read-only; neither path starts the project stack. Git working-tree/branch state always stays live, while only the heavier language breakdown is cached for one hour (invalidated by source-exclusion changes) and exposes a compact checked-at/refresh control. The source explorer uses Rust `source-files` / `source-file` / `source-search` / `source-exclusions` / `git-blame` endpoints, discovers UTF-8 text files regardless of extension, marks Git-ignored entries, and excludes docs/dependencies/build outputs/binaries/obvious secret files. `source-files?shallow=true` returns repository-root entries; opening a folder fetches only that directory with `path`, caches completed results and shares in-flight requests. Deep links await their ancestors in order. Each directory response includes `entries` and a conservative `truncated` flag at the 10,000-file safety ceiling; the UI warns for both root and nested folders rather than silently hiding the limit. Directory requests reject symlinks and paths outside the canonical project root. `[src: file: frontend/src/components/SourceCodeViewer.tsx#loadDirectory]` `[src: file: backend/src/api/ai_docs.rs#SourceFilesQuery] [src: file: backend/src/api/ai_docs.rs#list_source_files]` Git-ignore lookup writes candidates concurrently with output collection so large ignored sets cannot deadlock on a full pipe. Common cache/vendor/bundle folders are skipped by default; any visible folder can be excluded per project and restored from the UI, and source search has a bounded byte budget. The overview language summary reuses the same exclusions. Source browsing adds curated highlight.js syntax colours, cross-file occurrence navigation, the current Git branch and optional author/date annotations per line. Also hosts the AI audit pipeline (template → audit → validation), project bootstrap, MCP overview and per-project workflows/skills. |
| Discussions | Done | Single/multi-agent chat, @mentions, orchestration, global discussions, archive/unarchive (swipe gestures), inline title editing, disabled agent detection. **Stop** in the composer, in place of Send while an agent works (CancellationToken via `AppState.cancel_registry`, CancelGuard RAII). **Partial response recovery (0.3.5, restart UX hardened in 0.13.0)**: agent output is checkpointed every ~30s/~100 chunks into `discussions.partial_response` together with a stable message id, start time, exact dispatch/trigger, agent, model and external HTTP connection. Checkpoint writes are awaited in stream order, the first dispatch owns the slot, and terminal cleanup is owner-conditional; a queued follow-up or late callback cannot relabel, regress or resurrect another reply's draft. Discussion detail exposes that non-terminal snapshot plus retry metadata; a reconnect therefore keeps the longest saved Markdown visible with an explicit recovery notice and the real provider label instead of replacing it with an empty loader or `Custom`. Local same-frame chunks are retained until the exact response id or reply relation settles. Backend restart converts dangling partials into Agent messages with an interrupted footer, then the requeued dispatch sees that fragment in history. `POST /api/discussions/:id/dismiss-partial` remains the manual recovery fallback, and `send_message` refuses a competing run while recovery is pending. `[src: file: backend/src/db/discussions.rs#set_partial_response_for_dispatch]` `[src: file: backend/src/db/discussions.rs#has_pending_partial] [src: file: backend/src/db/discussions.rs#get_in_flight_agent_response]` `[src: file: backend/src/api/discussions/streaming.rs:5919#last_checkpoint]` `[src: file: backend/src/api/discussions/messaging.rs:1069#PartialPending]` `[src: file: frontend/src/pages/DiscussionsPage.tsx#resilientStreamingText]` `[src: file: frontend/src/pages/DiscussionsPage.tsx#recoveryConnectionId]` **Structured agent questions (0.3.5)**: `{{var}}: question` patterns in agent messages auto-render a mini-form (`AgentQuestionForm`) above ChatInput. **0.5.0 — Test mode (worktree swap-in-main)**: `🧪 Tester cette version` CTA in the ChatHeader swaps the main repo to the discussion's branch; while active, a test-mode notice with its exit shows above the thread (at the top of the page outside a discussion); single-click exit restores previous branch + pops auto-stash + re-creates the worktree. Triple preflight (worktree dirty, main dirty, detached HEAD) with a dedicated modal for the MainDirty case (stash-and-proceed / commit-first / cancel). `POST /api/discussions/:id/test-mode/{enter,exit}` return tagged envelopes. Persistent across reboots via migration 034. **0.5.0 — Decoder-loop detection**: agent streams now kill the child after 50 consecutive identical non-whitespace deltas (fixes Claude Opus extended-thinking `</thinking>`-loop leaking 76 KB into one response on EW-7189). Parser-level strip of literal `<thinking>` tags is the first line of defense. **0.5.0 — Prompt over stdin for Claude Code**: `start_agent_with_config` writes the prompt to `stdin` instead of argv, bypassing Linux `ARG_MAX` (~128 KiB). `--append-system-prompt` still travels via argv but truncates at 100 KiB with a clear marker. **Split into 8 components**: DiscussionsPage (orchestrator) + ChatHeader, ChatInput, DiscussionSidebar, NewDiscussionForm, MessageBubble, SwipeableDiscItem, AgentQuestionForm — plus the test-mode preflight `TestModeModal`. **0.8.12 — owed-run tracking**: `discussions.awaiting_agent` (migration 074) is set inside `make_agent_stream` AFTER every preflight early-return (plus at batch enqueue), cleared only on delivery/error/deliberate cancel; a 3rd boot-reconcile (`reconcile_awaiting_agents`, after partial recovery) appends an interruption notice + broadcasts `AgentRunsInterrupted` — **never** a re-spawn. `DELETE /discussions/:id` fires the disc's cancel token before the DB delete. Sidebar: live-first ordering (running > queued ⏳ > recency, applied before the per-project display cap), a collapsible cross-project Favorites section, and a compact multi-selection mode for bulk archive/delete with one confirmation. `[src: file: frontend/src/components/DiscussionSidebar.tsx#byLiveThenRecent] [src: file: frontend/src/components/DiscussionSidebar.tsx#favorites]` `[src: file: frontend/src/components/DiscussionSidebar.tsx:1388-1405#onBulkArchive]` **0.9.2 — model provenance (KT-37):** a reply records the concrete model it ran on, resolved once before spawn and reused on non-zero exit / stall / cancel `[src: file: backend/src/api/discussions/streaming.rs:6970#attempted_model]` and on a genuine spawn error (the System error message carries agent + attempted model for a provenance label) `[src: file: backend/src/api/discussions/streaming.rs:7721-7736#attempted_model]`; a mid-stream checkpoint now carries agent + model so a restart-recovered partial is attributed, and legacy pre-089 checkpoints degrade to an anonymous bubble `[src: file: backend/src/db/discussions.rs:401-407#recovered_agent]`; orchestration rounds + synthesis stamp the tier-resolved model, and an owed-but-never-started run invents none. A JOIN peer may self-DECLARE the model it runs on via `disc_join(model?)` → `peer-join`: optional, trimmed, bounded (an over-long declaration is refused, never truncated) `[src: file: backend/src/api/disc_invite.rs:321-345#model]`, recorded as **declared-at-join** — durable and never inferred as a live value; an explicit value on a later join updates it, an omitted one preserves the prior declaration `[src: file: backend/src/api/disc_invite.rs:443-462#set_session_model]` `[src: file: backend/src/db/discussion_sessions.rs#set_session_model]`, surfaced on `DiscussionSession` + `ParticipantView` (migration 089). `[src: file: backend/src/db/sql/089_agent_model_provenance.sql:15-19#discussion_sessions]` |
| Plugins | Done | Plugin registry — installed plugins in a master/detail collection view with a per-project overview; the Add-plugin modal holds the registry card grid with kind-filter and category pills. `[src: file: frontend/src/components/plugins/AddPluginModal.tsx:141-372#mcp-registry-grid]` **0.5.0 — plugin kind: MCP \| API \| hybrid** (see the plugin kind table below). **56 plugins: 53 MCPs + 3 API plugins** (Chartbeat `apikey` query, Adobe Analytics OAuth2 S2S, Google Search `apikey` query). Per-card badges `🔌 MCP` / `🌐 API` / `MCP + API`. Kind-filter pills `All \| MCP \| API \| CLI` at the top of the Add-plugin modal. `[src: file: frontend/src/components/plugins/AddPluginModal.tsx:231-233#kind]` Publisher origin badges (official/community). Per-project MCP load indicator (green/orange/red). Env placeholders with realistic hints (sourced from `api_spec.config_keys` for API plugins, else static map). Eye toggle on add form; API plugins auto-expose non-secret fields as plain text with inline description. OAuth2 plugins get Kronn-managed bearer refresh transparent to the agent. Recent additions: MongoDB, Kubernetes, Qdrant, Perplexity, Microsoft 365, Chartbeat, Adobe Analytics, Google Search. Puppeteer removed (use Playwright). **Detail beside the list:** installed plugins are listed in the shared `CollectionShell` master/detail view (favorites, recently tested and all plugins in the sidebar); selecting one opens its detail (`<aside data-testid="mcp-plugin-detail">`) in the detail pane, which shows the project overview while no plugin is selected, so clicking another row swaps the content in one click. `[src: file: frontend/src/components/plugins/PluginCollectionView.tsx:171-172#CollectionShell]` `[src: file: frontend/src/components/plugins/PluginCollectionView.tsx:255-259#PluginDetailPanel]` `[src: file: frontend/src/components/plugins/PluginDetailPanel.tsx:227-232#mcp-plugin-detail]` Readiness is a **real probe** (`POST /api/mcps/configs/:id/probe`) rendered per check with a server-provided `required` flag, so an optional capability missing (e.g. `fastly-mcp` outside Docker) doesn't mark the whole plugin broken. Registry-owned configs whose stored key names diverge from the current definition show a warning containing stored and expected names; removed registry ids remain visible as orphans with an explicit replacement hint where known, never a silent migration. A configuration with no Global, General or project scope is visibly flagged as agent-invisible, offers a one-click repair through General discussions. In the plugin page, a scope toggle that would leave no scope is not sent: a warning toast is shown instead (a frontend check only; the backend does not enforce it). `[src: file: frontend/src/components/plugins/PluginDetailPanel.tsx:368-430#handleProbeConfig] [src: file: frontend/src/components/plugins/usePluginListState.ts#handleProbeConfig]` `[src: file: frontend/src/components/plugins/PluginDetailPanel.tsx:319-344#registry_drift]` `[src: file: frontend/src/components/plugins/PluginScopeEditor.tsx#showOrphanWarning]` `[src: file: frontend/src/components/plugins/usePluginListState.ts#handleToggleConfigGlobal] [src: file: frontend/src/components/plugins/usePluginListState.ts#handleToggleConfigProject] [src: file: backend/src/api/mcps.rs#set_config_projects]` `[src: file: backend/src/db/mcps.rs:1070-1128#registry_drift]` **Portable selections (KT-53):** multi-select export is configuration-only by default. Including values requires the red-zone confirmation phrase and a passphrase, and encrypts the complete payload; CLI-resolved credentials never leave the machine. Import resolves registry definitions locally, refuses unknown executables and silent overwrites, discards (and reports) undeclared environment keys, drops every source scope, and is idempotent + audited. After import, the shared scope editor defaults each new config to all projects, offers General/project visibility plus local-CLI sync when supported, and applies the displayed choices on explicit confirmation or dialog close; a failed close-time write keeps the dialog open. `[src: file: backend/src/api/plugin_portability.rs#build_export]` `[src: file: backend/src/api/plugin_portability.rs#resolve_import_server] [src: file: backend/src/api/plugin_portability.rs#import_payload]` `[src: file: frontend/src/components/PluginPortabilityModal.tsx#handleClose]` |
| Automatisation | Done | Two tabs: **Workflows** + **Quick Prompts**. Workflows: list (grouped by project), creation wizard (simple 3-step + advanced 5-step), detail + runs with live SSE, manual trigger, run deletion. MCP-based suggestions (10 templates). Structured inter-step contracts. AI Architect ("Create with AI" → discussion → `KRONN:WORKFLOW_READY`). Test step (dry-run + live streaming, state survives tab switches via module-level tracker). Starter templates (6 examples). Raw cron editor. **⏹ Cancel run** with cascade to child batch discussions via `parent_run_id`. **Notify step (0.3.5)**: `StepType::Notify` with webhook support (POST/PUT/GET), zero tokens, template rendering in URL + body. **Quick Prompts**: reusable prompt templates with `{{variables}}` and conditional sections `{{#var}}text{{/var}}`. Launch creates a discussion with rendered prompt and dynamic title. **Batch Quick Prompts (0.3.5)**: fan-out to N items (tickets / list / resolved template), each child gets its own discussion + optional worktree, aggregated in sidebar groups. Dry-run preview with per-item rendered prompt + per-item test button. **Active runs (0.13.0, #207; the permanent bell since KT-1658)**: the live runs are listed, with elapsed time and a guarded Stop action, in the header's activity bell panel without changing pages; the Automation tab always navigates. See the attention center below. **0.6.0 — Workflow Engine 0.7.x step types**: `StepType::Gate` (human approval, `WaitingApproval` run status, `POST /api/workflows/.../decide`), `StepType::Exec` (allowlisted binary, argv literal, no shell), plus `WorkflowGuards` (timeout / max LLM calls / loop revisits → `StoppedByGuard`), artifacts (`---ARTIFACT:name---` → workspace files), durable run state (`---STATE:k=v---` + `{{state.X}}` + `{{iter.X}}`), `ConditionAction::Goto` loops, `on_failure` rollback steps, per-item Workflow + QP Export/Import. See the Workflow Engine 0.7.x features table below. **`StepType::ApiCall` (0.5.1 — désagentification)**: workflow step that hits an API plugin directly from the Rust engine (0 tokens), extracts JSON via `serde_json_path` (RFC 9535), pipes to the next step. Full wizard card (`ApiCallStepCard.tsx`) with plugin+endpoint pickers, Test button, clickable JSON tree for click-to-pick path generation, live preview debounced 150 ms via `/api/workflow-steps/test-extract`, 3 example-path buttons, next-step-batch compatibility banner, advanced options collapsible (timeout/retries/output_var/fail_on_empty). Starter template "Chartbeat top 5 → Agent résumé → Slack" cloneable from the wizard. Security triple-guard: SSRF host allowlist, DNS rebind block, `ResolvedAuth` redact (Bearer / api-keys / OAuth2). Auto-pagination shape detection (Jira offset / CF cursor / Stripe has_more / Jira v3 nextPageToken). See [`docs/operations/deagent-apicall.md`](../operations/deagent-apicall.md). **0.8.12 — honest batch-child states**: `BatchRunChildQueued` broadcast up-front vs `BatchRunChildStarted` fired only after the global agent-semaphore permit (⏳ queued vs ▶ running; the queued state is DB-backed via `awaiting_agent` on the Discussion DTO so it survives reloads and WS frames missed while another page was mounted); a child that fails preflight or never starts still bumps the batch counters, so runs can't stick at n-1/N. `delete_batch_run` AND `cancel_run` cascade to direct children (`workflow_run_id = run_id`, not only `parent_run_id`); a deliberate cancel clears the awaiting marker of unstarted children. **0.8.12 wf-ux**: sticky frosted-glass save bar in the wizard, copyable short-id pill in the detail header, and **workflow favorites** (migration 075) — star toggle on cards, pinned workflows in a collapsible cross-project Favorites group at the top of the list. |
| Artifacts | Done (0.10.0) | Progressive-disclosure library hidden until the first Artifact is created or imported. An Artifact combines immutable sandboxed HTML revisions with persisted named JSON datasets and independent data history. The sidebar deliberately reuses Discussion search, favorites, active selection, multi-selection, archive and delete interactions. Artifacts can be standalone, seeded with mock data, linked to Discussions and/or fed by one or more `PublishPageData` workflow steps. The editor renders in a no-credentials iframe (`sandbox="allow-scripts"`, restrictive CSP, no same-origin) and receives validated datasets from the parent. See [`live-pages.md`](live-pages.md). |
| Config | Done | Multi-key API management (incl. Mistral/Vibe API keys), token usage tracking, language, agent detection + permissions, agent usage dashboard links, a pointer (with counts) to Automation › « Consignes des agents », where skills, profiles and directives are created and edited since KT-1924 ([agent instructions](agent-instructions.md)), DB management (**export ZIP** with data.json + config.toml, **import ZIP/JSON** with config merge + path remapping). **Global context (0.3.5)**: markdown textarea + mode dropdown (always/no_project/never), injected into agent prompts via `ServerConfig.global_context`. **Skill auto-trigger opt-out (0.5.1)**: per-skill toggle (on the skill's sheet in Automation since KT-1924) backed by `auto_triggers` table — disable a skill from contributing to prompt injection without removing it. **RTK integration (0.5.1)** in the Agents section: `<CompressionSection />` card at the top with 3 activation states, one-click "Activate on all compatible agents" CTA, install modal with copy-paste curl when the binary is absent, live savings counter + 3-card expand (tokens / ratio / samples), sobriety (?) tooltip nuancing the "eco mode" label. Per-agent badge inline next to the version: 🟢 `RTK actif` / 🟡 hook missing / ⚪ not installed / italic `Non pris en charge par RTK` (Kiro, Copilot CLI, Vibe). See [`rtk-integration.md`](rtk-integration.md). |
| Planification | Done (0.9.2) | Shared ranked tasks/subtasks, DoD, links/tags/blockers, project/discussion relations, attributable activity, global backlog, discussion side panel, compact MCP reads/writes, delta-only context notice and human-gated agent proposal cards. `[src: file: docs/design/planning-and-discussion-plans.md:1-12#Planning] [src: file: docs/design/planning-and-discussion-plans.md:20-83#Product]` **Durable proposals (0.9.2):** an agent's `kronn-plan-action` fence is parsed and persisted the instant its message is stored — a proposal exists in the inbox even if nobody opened the message — then validated item by item by a human. `[src: file: backend/src/db/proposal_ingest.rs#ingest_message_proposals]` Acceptance applies the underlying task mutation + discussion link in one transaction, idempotently: a retry with the same key returns the same result/receipt (never a duplicate) and a contradictory decision on an already-terminal item is a 409. `[src: file: backend/src/db/planning_proposals.rs#decide_item_inner]` A light, non-error `[kronn-planning: …]` System receipt is written in the same transaction. The discussion-plan panel shows a validation inbox with a pending header counter. Contract: **agents PROPOSE, only a human DECIDES** — the MCP surface is strictly read-only (`proposal_list`, `proposal_get`; no accept/reject/decide tool exists). `[src: file: backend/scripts/disc-introspection-mcp.py:391-419#proposal_list] [src: file: backend/scripts/disc-introspection-mcp.py#call_proposal_list]` `[src: file: backend/src/lib.rs:1799-1811#list_proposals]` **Plan focus + all-tasks view (0.9.2 KT-30):** `get_discussion_plan` builds a compact projection in a FIXED number of query families — batched summaries + a batched active-dependency pass, no per-task N+1. `[src: file: backend/src/db/planning.rs#get_discussion_plan]` `[src: file: backend/src/db/planning.rs#load_active_dependencies_for_discussion]` Each relation carries `active_blockers` (minimal, read-only) + an `actionable` flag, and the plan carries a strict-precedence `stats` bucketing (done > blocked > in_progress > ideas > ready; the five Active buckets sum to `total_active`). `[src: file: backend/src/models/planning.rs#PlanningPlanStats]` The panel opens in **Focus** (primary objective + ≤3 in-progress + the 5 first `actionable` in plan order + a compact ready/blocked/done summary); each overflow count expands the remaining tasks in that same order and collapses them again. `[src: file: frontend/src/components/DiscussionPlanPanel.tsx#current]` `[src: file: frontend/src/components/DiscussionPlanPanel.tsx:942-1001#plan-focus-stats] [src: file: frontend/src/components/DiscussionPlanPanel.tsx:1052-1071#plan-focus-overflow]` It toggles to a searchable, TanStack-virtualised **all-tasks** view with roving `listbox`/`option` a11y and non-focusable headers. `[src: file: frontend/src/components/PlanAllTasksView.tsx:105-115#useVirtualizer]` `[src: file: frontend/src/components/PlanAllTasksView.tsx:194-260#listbox]` Its DOM stays bounded at 200/1000 rows. `[src: file: frontend/src/components/__tests__/PlanAllTasksView.test.tsx:162-170#bounded]` Selecting a task reveals a dependency neighbourhood (blockers → task → blocked tasks) with honest links to an external blocker's own discussion/project. `[src: file: frontend/src/components/DiscussionPlanPanel.tsx#renderDependencyNode] [src: file: frontend/src/components/DiscussionPlanPanel.tsx:1362-1388#plan-dependency-neighborhood]` |

## Attention center: the permanent bell (KT-1658, phase 1 of KT-334)

The header has ONE entry to everything running in Kronn: a permanent bell at the
end of the page tabs. It replaces the spinner next to Config (the active-runs
disclosure), the audits disclosure and the « N en cours » text that jumped to the
discussions. The Projects and Automation tabs always navigate; their counts stay
passive badges. The bell is always there, **rings while something runs** (a run
that is only paused on a provider quota does not make it ring, and a reduced-motion
reader gets a steady dot instead), and carries a **counter when something waits for
the owner**: its badge counts the rows in « Vous attend » only. Its accessible
name states the counts. It owns its polling (3 s while something moves, 15 s idle,
once more on open and when the tab returns), so a refresh re-renders the bell and
its panel, not the dashboard.
[src: file: frontend/src/pages/Dashboard.tsx:888#ActivityBell]
[src: file: frontend/src/components/activity/ActivityBell.tsx#ActivityBell]
[src: file: frontend/src/components/activity/ActivityBell.tsx:78#waitingOnOwnerCount]
[src: file: frontend/src/components/activity/ActivityBell.css:14-44#data-running]
[src: file: frontend/src/hooks/useActivityOverview.ts#useActivityOverview]

Clicking it opens the activity in the shared side panel (KT-2247), the slot
« Détails » uses: opening one closes the other. Unpinned it is a non-modal dialog
that Escape, the cross or a press outside closes, with the focus back on the bell.
Pinned (from 640 px) it is a complementary region beside the page that stays open
through clicks and navigation; the pin is a UI preference. Below 640 px it is full
screen. A synchronous per-action guard as well as the disabled button prevents a
double stop; a failure shows a localized alert and allows an explicit retry. See
[activity-navigation.md](../gotchas/activity-navigation.md).
[src: file: frontend/src/components/activity/ActivityPanel.tsx#ActivityPanel]
[src: file: frontend/src/components/activity/ActivityPanel.tsx:229#SidePanelShell]
[src: file: frontend/src/components/SidePanelShell.tsx:69#landmark]

### Three sections by urgency, one scroll

| Section | Rows | Content |
|---------|------|---------|
| Vous attend | compartment `needs_decision` | A workflow waiting for its Exec lines to be approved or turned off by an agent's edit (the row shows what changed and re-enables it), a run stopped on a Gate. Tinted, with a primary « Examiner » that opens where the decision is taken. Feeds the bell's badge. Pending discussion questions and held integrations are not returned by the endpoint yet (KT-334). |
| En cours | compartments `running` and `unseen_done` | Discussion agent turns, workflow runs (running, queued, paused on a provider quota with the wake time and « Resume now »), audits, task-worker executions, grouped by category: elapsed time, a stalled hint, a deep link and the existing stop / cancel / resume actions. A finished, unseen row keeps its tag. |
| Récemment | the notifications | Outage, protect-your-secrets, authentication, locked key and update notices, then the error history; unread first. Being shown marks them read. |

Each section is hidden while it is empty; with all three empty the panel says so.
One row of category chips at the top filters every section. Out of scope here and
later: the notification history page (KT-1126) and the event bus (KT-1176).
[src: file: frontend/src/components/activity/ActivityPanel.tsx:197-198#needs_decision]
[src: file: frontend/src/components/activity/RecentSection.tsx#RecentSection]
[src: file: frontend/src/lib/activity.ts#ACTIVITY_COMPARTMENTS]
[src: file: frontend/src/components/activity/__tests__/ActivityPanel.test.tsx:394#tabs]

### One endpoint, one generic row, no store

`GET /api/activity` derives every row on read from state that already exists; there
is no notification table to keep in step with it, so a row exists exactly as long as
its source says it does. A row carries a `type` (an open string: `agent_turn`,
`workflow_run`, `audit`, `audit_validation`, `task_worker`), a `compartment`, a `state` (`running`,
`queued`, `paused`), its `source` (`agent_dispatch_jobs`, `workflow_runs`,
`task_executions`, `audit_tracker`), a title, `started_at` (elapsed time is counted by
the UI), `last_activity_at`, a `stalled` flag, a `wake_at` for a paused row, a typed
deep link (`discussion`, `workflow` + run, `project`, `project_audit`, `planning_task`, resolved by the
UI's route table so no path is spelled in the backend) and a list of actions. An action
names a UI handler (`stop_dispatch`, `cancel_workflow_run`, `resume_workflow_run`,
`cancel_audit`, `cancel_task_execution`, `resume_agent_turn`, `resume_worker`,
`resume_audit`). The panel hides a button if its handler is unavailable. The panel renders only those
generic facts, so **a new kind of row is one new `ActivitySource` in the backend and
nothing in the panel**: a backend test injects one, and a frontend test renders a row
type no locale file names.
[src: file: backend/src/models/activity.rs#ActivityRow]
[src: file: backend/src/api/activity.rs#collect_activity]
[src: file: backend/src/api/activity_tests.rs#a_new_row_type_is_one_new_source_and_nothing_else]
[src: file: frontend/src/lib/activity.ts#ACTIVITY_ACTION_HANDLERS]

What each source counts, and leaves out (so nothing is listed twice and nothing that
waits on a person is called « running »): an agent turn is a `Running` dispatch job
(a queued one is not), minus the turns of a task worker's own sub-discussion, which the
worker's row covers; a workflow run is a top-level `Running`, `Pending` or
`WaitingQuota` run (a sub-workflow child shows through its parent, a batch placeholder
through the discussions it fans out, a `WaitingApproval` run is a decision); a task
worker is `Pending`/`Provisioning` (queued) or `Working`/`Integrating`/`Validating`/
`Applying`, and one in review, blocked or escalated is a decision; an audit comes from
the audit tracker, minus its transient `done` entry. A finished audit nobody validated
is a decision too (`audit_validation`): the row opens the validation discussion and
counts its unanswered questions, then opens the Audit tab once the discussion is over.
It leaves when the audit is validated, here or in the repository, when a newer run
exists, or when the unfinished discussion is archived. A source that cannot be read is
named in `unavailable_sources` and the panel says the list may be incomplete; the other
sources are unaffected. The route is operator-only: it is not on the bridge-token route
table.
[src: file: backend/src/api/activity.rs#AgentTurnSource]
[src: file: backend/src/api/audit/bell.rs#waiting_row]
[src: file: backend/src/api/activity.rs#overview]

### Provider quota pauses (KT-1828)

The bell shows one paused row under **In progress** for each resumable checkpoint.
The optional `quota` field carries the provider, model and reset time when known.
The reset is the provider's estimate. The separate `wake_at` is Kronn's scheduled
retry. A probe without a timer also offers **Resume now**. A checkpoint that
needs human intervention offers **Resume**. These rows produce no Recent entry.
[src: file: backend/src/models/activity.rs#ActivityQuota]
[src: file: frontend/src/components/activity/ActivityPanel.tsx#ActivityRowItem]
[src: file: frontend/src/lib/activityQuota.ts#resumeAgentTurn]

| Work stopped by a provider | Recovery and ownership |
| --- | --- |
| Discussion or room | A failed target keeps its trigger and the remaining prompt chain. Manual retry addresses only this dispatch. The bell asks before replaying a turn unless its error card explicitly reports zero tool rounds. Archived, superseded and worker-owned turns stay out, and so does a refusal 24 hours after it happened or after its announced reset. [src: file: backend/src/db/agent_dispatch.rs:520#enqueue_retry] [src: file: backend/src/api/activity/quota.rs:128#turns] |
| Workflow and sub-workflow | The parent resumes its waiting step. The pinned leaf identifies the agent and model. A timer or a provider probe can wake the run. Exhausted retries require a person. [src: file: backend/src/workflows/quota_wait.rs:376#waiting_leaf] [src: file: backend/src/workflows/quota_wait.rs:633#NoResetTime] |
| Workflow batch | Only a batch refused on every item for quota gives its parent a wait. The bell reads the item target and resumes the parent. A standalone or partial batch has no single-item checkpoint here. Retrying the whole batch would replay successful items. [src: file: backend/src/workflows/batch_step.rs:218#quota_wait_of_batch] [src: file: backend/src/db/batch_launch.rs:431-437#retry_batch_run] |
| Worker waiting briefly | The timer owns one pending dispatch. The operator can advance that same job once. [src: file: backend/src/api/discussions/agent_fallback.rs:729#wait_for_announced_reset] [src: file: backend/src/api/activity/quota.rs:396-399#prepare_worker] |
| Escalated worker | The reset sweep or a provider probe reassigns the original worker. The operator route checks the current dispatch and derives the selection from the execution. [src: file: backend/src/db/orchestration.rs:3618#executions_past_quota_reset] [src: file: backend/src/api/orchestration.rs:1849#resume_quota_escalation_after_probe] [src: file: backend/src/api/activity/quota.rs:464-465#resume_worker] |
| Interrupted worker | When no fallback took over, a pending worker recovery resumes the same execution manually. [src: file: backend/src/api/discussions/runtime.rs:1984#worker_refusal_diagnostic] [src: file: backend/src/api/orchestration.rs:21911#resume_execution] |
| Audit | The latest interrupted audit with an unaccepted quota failure resumes from its saved run. The live tracker replaces this row during execution. [src: file: backend/src/api/audit/validation.rs:273#with_http_diagnostics] [src: file: backend/src/api/audit/full.rs:4527#resolve_resume_row] |

HTTP actions already have a bounded retry policy. A failed media request may
have incurred a charge. Neither exposes a safe continuation to the bell.
[src: file: backend/src/workflows/api_call_executor.rs:725#max_retries]
[src: file: backend/src/api/media_request_guard.rs:334#retry]

**Stalled** means a running row whose last sign of life is older than 15 minutes
(`STALL_AFTER_SECS`): « No activity for 21m 00s », a hint to look, not a verdict (the
agent may be thinking). The sign of life is the dispatcher's own progress stamp for an
agent turn and a task worker, the latest tool call for an audit, and the end of the
latest finished step for a workflow run. A row with no continuous signal at all has no
`last_activity_at` and is never flagged: missing telemetry is not a stall (see
[task-worker-progress.md](task-worker-progress.md)). A paused row is waiting, not stuck,
and is never flagged.
[src: file: backend/src/api/activity.rs#STALL_AFTER_SECS]
[src: file: backend/src/api/activity_tests.rs:226-243#stalled]

## Discussion creation and retries

An empty discussion without explicit targets or a Quick Prompt starts with
zero user messages. A retry in the same room must keep the original text,
channel and reply target. A collision emits `message_id_conflict` without
accepting the changed submission. Send a new message with its own ID or use
the revision flow to change an existing turn.
[src: file: backend/src/api/discussions/crud.rs:735-744]
[src: file: backend/src/db/discussions.rs#existing_user_turn]
[src: file: backend/src/api/discussions/messaging.rs#message_id_conflict]

## Project header

The audit and documentation states share the status area beside the project
name and wrap together. The documentation badge opens the existing review
or audit view. The primary audit action sits directly beside Details.
`[src: file: frontend/src/components/ProjectCard.tsx#headerStatuses]`
`[src: file: frontend/src/components/DocStateSummary.tsx:41-51#StatusBadge]`

## Project source viewer (KT-1071)

Large files keep up to 240 unwrapped rows mounted. Empty space before and
after them represents the rest of the file at 20 pixels per line. Deep links
and search navigation mount their destination before scrolling. Search counts
span the file, including matches split across syntax colours. Loading Git
annotations leaves the reader's scroll position alone.
[src: file: frontend/src/hooks/useSourceWindow.ts#useSourceWindow]
[src: file: frontend/src/components/SourceCodeViewer.tsx#applySourceHighlights]

Run `node e2e/perf/source-window.mjs` from `frontend/` with Playwright's
Chromium installed. The fixture contains 50,000 Rust lines. It checks a
direct link to line 40,000, a scroll to line 1,000, and a search with matches
at lines 4 and 49,998. Chromium 159 showed each target with at most 240 rows
and 3,127 nodes. The same fixture in happy-dom measured 3,121 nodes
inside the scrolling pane at the direct link and 3,127 at the final match.
The test caps this fixture at 3,500 nodes. Token density and annotations
affect the node count per row.
[src: file: frontend/src/components/__tests__/SourceCodeViewer.test.tsx:646-697]
[src: file: frontend/e2e/perf/source-window.mjs#measure]

## Project access in discussions

At Full access the discussion panel shows all repositories as accessible.
It keeps the saved permissions in a disclosure and hides the project request
form. Switching to Standard or Trusted shows the previous permissions again.
[src: file: frontend/src/components/DiscussionScope.tsx:490#full_access_projects]
[src: file: backend/src/db/discussion_scope_tests.rs#full_room_runs_workers_everywhere_without_rewriting_saved_grants]

## Launching and reassigning a task

The plan and launch dialog use the worker catalogue for the discussion and
target project. They keep the campaign's allowed agents and send the selected
transport unchanged. A joined CLI needs an explicit session choice. If that
session leaves, the user must choose again. A session never inherits a model
or profile override, and automatic quota fallback only lists available direct
workers.
[src: file: frontend/src/hooks/useTaskWorkers.ts#useTaskWorkers]
[src: file: frontend/src/components/TaskWorkerRoute.tsx#TaskWorkerRoute]
[src: file: frontend/src/components/DiscussionPlanPanel.tsx#reassignWorkers]
[src: file: frontend/src/components/TaskLaunchDialog.tsx:272-281#require_launchable_target]

For immediate launches the server checks the integration branch before it
stores the campaign. A refused branch stays editable. Launch checks ownership
again in case a checkout changed. If launch fails after creation, the dialog
reuses the saved campaign on retry and checks whether the discussion has
reached its CLI limit across repositories.
[src: file: frontend/src/components/TaskLaunchDialog.tsx:291-312#cli_concurrency_limit]
[src: file: backend/src/api/orchestration.rs#resolve_launch_target]
[src: file: backend/src/api/orchestration_tests_up.rs#immediate_campaign_launch_keeps_a_refused_target_editable]

## Discussion inline automation actions

An Agent can propose a Quick Prompt, Quick API, Quick Exec or Workflow through
one typed `kronn-action` fence. Kronn validates the target and variable contract
when the message is inserted and persists the resulting action card; rendering
never reparses agent prose. Values supplied by the agent remain editable and
labelled as suggestions, while project-environment and Kronn-context references
stay masked and are resolved only when the human launches the action.

Launch is an atomic state transition, so a double click, reload or second client
cannot execute the proposal twice. The card then follows the shared run and
links to the created discussion or Automation result. If the process stops after
the claim but before a run id is published, Kronn fails closed after five minutes
and explains that it did not replay a potentially side-effecting action.
The card says what the launch produced, the same way in a Discussion and on
an Artifact. A Quick Prompt launch stays `running` until its agent's first turn
ends: it succeeds once the agent has answered and fails, with the reason, when
it cannot; the discussion's later turns are not the launch's. A workflow reads
as its steps (name, type, status, duration) and the discussions of its whole
run tree, each with its agent's state and the head of its latest answer. A
Quick API reads as its summary line and a table of its first rows, a Quick
Exec's flat JSON output as key → value; the raw payload stays folded under
the details.
`[src: file: backend/src/db/kronn_action_engine.rs#reconcile_from_agent_turn]`
`[src: file: frontend/src/lib/runResultPreview.ts#flatEntries]`
`[src: file: frontend/src/lib/runResultPreview.ts#quickApiPreview]`

Quick Exec cards also show the measured exit code and a folded, bounded stderr
preview after reload. `SharedRun.exec_details` persists those diagnostics
separately from `result`, so JSON/CSV business data keeps its original shape.
The launch response exposes `exit_code` alongside stdout/stderr even when the
command fails or the configured output parser rejects its stdout. A process
that exits 0 but returns invalid JSON still has a failed run and exit code 0.
Old records are not backfilled with invented process metadata; timeouts and
spawn failures have no captured exit code. Signal deaths keep a null code.
[src: file: backend/src/api/quick_execs.rs:1194-1243#exit_code]
[src: file: backend/src/models/shared_runs.rs:37-61#exec_details]
[src: file: backend/src/db/sql/187_shared_run_exec_details.sql:1-3#exec_details_json]
[src: file: frontend/src/components/RunStatusCard.tsx:353-368#execDetails]

`KRONN:CHAIN_QP` remains a temporary variable-free Quick Prompt compatibility
path; `kronn-action` is the canonical contract for new agent proposals.

`[src: file: backend/src/db/discussion_actions.rs#ingest_message_actions]`
`[src: file: backend/src/db/discussion_actions.rs#claim_launch]`
`[src: file: backend/src/db/kronn_action_engine.rs#claim_launch]`
`[src: file: backend/src/db/kronn_action_engine.rs:143-178#stale]`
`[src: file: backend/src/api/discussion_actions.rs:84-130#claim_launch]`
`[src: file: frontend/src/components/DiscussionActionCard.tsx#provenanceLabel]`

**Right-pane header surface:** master/detail pages use
`.collection-detail-header` for the shared subtle accent gradient and bottom
separator; each page keeps ownership of its header layout and spacing. The
content pane sits inside the full-bleed page shell with the shared compact inset,
border and radius; Discussions and Artifacts apply that frame directly to their
long-lived right pane so their internal scroll areas remain stable.
`[src: file: frontend/src/pages/DiscussionsPage.css:691-704#disc-chat-area]`
`[src: file: frontend/src/pages/PagesPage.css:38-51#live-pages-viewer]`
`[src: file: frontend/src/components/CollectionShell.css:2-5#collection-detail-header]`
Automation has no additional page-title band: the selected workflow, Quick
Prompt, Quick API or Quick Exec header, drawn by `DetailHeader`, is the single
visible content header.
`[src: file: frontend/src/components/workflows/WorkflowDetail.tsx:2034#DetailHeader]`
`[src: file: frontend/src/pages/WorkflowsPage.tsx:4160#DetailHeader]`
`[src: file: frontend/src/pages/WorkflowsPage.tsx:4672#DetailHeader]`
`[src: file: frontend/src/pages/WorkflowsPage.tsx:5106#DetailHeader]`

The Projects initial loading state keeps the complete master/detail shell
mounted. The page passes `loadState` to the list shell, which shows its loader
inside the sidebar list, and the detail slot shows its own loader, so
asynchronous fleet loading cannot shift the page structure.
`[src: file: frontend/src/components/ProjectList.tsx:490#loadState]`
`[src: file: frontend/src/components/CollectionShell.tsx:782-783#loadState]`
`[src: file: frontend/src/components/ProjectList.tsx:520-525#project-detail-loading]`
`[src: file: frontend/src/routes/ProjectsRoute.tsx:51#projectsLoading]`

**Task orchestration (0.11.0):** an actionable task in a discussion plan exposes
**Run with an agent**. The launch dialog selects the worker/model/profile,
workspace, target branch, validation commands, review limit, fallback agents and
opt-in automatic continuation. The execution card follows the durable
`TaskExecution` lineage, opens the child discussion/worktree, reports model,
duration/tokens/cost and exposes only state-valid stop, reassign and review
actions. The parent remains the review and guarded-integration authority. See
[`adr-002-orchestration-multi-agent.md`](../design/adr-002-orchestration-multi-agent.md)
and the [operator guide](../guides/task-orchestration.md).

Navigation preferences are local UI state. Automatisation restores its active
resource and collapsed resource categories, while search expands matching
categories only temporarily.
`[src: file: frontend/src/lib/automationNavigation.ts#readAutomationLastVisit]`
`[src: file: frontend/src/lib/automationNavigation.ts#writeAutomationLastVisit]`
`[src: file: frontend/src/pages/WorkflowsPage.tsx#readCollapsedAutomationSections]`
`[src: file: frontend/src/pages/WorkflowsPage.tsx#AUTOMATION_COLLAPSED_STORAGE_KEY]`
`[src: file: frontend/src/pages/WorkflowsPage.tsx#unfolded]`
Artifacts follows the same contract for its active Artifact and sidebar categories, including a safe
fallback when a saved Artifact was removed.
`[src: file: frontend/src/pages/PagesPage.tsx#PAGE_NAVIGATION_STORAGE_KEY]`
`[src: file: frontend/src/pages/PagesPage.tsx#readPageNavigation]`
`[src: file: frontend/src/pages/PagesPage.tsx#PAGE_COLLAPSED_STORAGE_KEY]`
`[src: file: frontend/src/pages/PagesPage.tsx#refresh]`
`[src: file: frontend/src/pages/PagesPage.tsx#isSectionCollapsed]`
Project detail restores the last valid tab across project switches and falls back to Overview
when a stale value is found.
`[src: file: frontend/src/components/ProjectCard.tsx#readProjectDetailView]`
`[src: file: frontend/src/components/ProjectCard.tsx#selectDetailView]`
`[src: file: frontend/src/components/ProjectCard.tsx#selectDetailView]`

The project Docker tab is intentionally Compose-only. It renders a useful empty
state when no root Compose file exists and an actionable availability state when
the Docker CLI, Compose plugin or daemon cannot be reached. Lifecycle buttons
are disabled while an operation is in flight and the returned status snapshot
replaces the previous service list after every action. Its configuration action
deep-links to the detected Compose file in the project's Code source explorer.
`[src: file: frontend/src/components/ProjectDockerPanel.tsx#runAction]`
`[src: file: frontend/src/components/ProjectDockerPanel.tsx:237-248#onOpenConfig]`
`[src: file: frontend/src/components/ProjectDockerPanel.tsx:260-275#compose_present]`
`[src: file: frontend/src/components/ProjectCard.tsx#openCodeFile]`

**Discussion-agent failure recovery (0.9.7):** native-agent startup/model
failures are persisted as attributed System messages instead of leaving a
silent pending target. LiteLLM/Ollama connectivity failures and HTTP
model/catalogue errors share one compact diagnostic card while preserving the
exact technical detail. `POST /api/discussions/:id/agent-dispatches/retry`
creates an idempotent retry for
only the failed dispatch, anchored to its original trigger message; successful
sibling targets are never replayed. Legacy `[kronn:model-error]` messages remain
readable while new events use `[kronn:agent-error]`.

**Reply details** open below the message. The same bottom-right control
shows live progress and logs below streamed text, then saved commands and
tool calls below the completed reply's actions. When only logs are available
the control opens them directly. A reply with no activity has no empty control.
Saved calls can be filtered by tool and state within a reply. Counts describe
the full reply. The result count reflects both filters. A duration belongs
to one invocation. Kronn measures HTTP tool execution directly and pairs CLI
events by call ID within one run. A missing duration stays absent. Timestamps
on stored messages only record when the transcript was saved.
For `git_commit`, the requested tool call appears separately from its result.
Arguments can be missing on older calls. A refusal is never reconstructed as
a shell command.
`[src: file: frontend/src/components/ToolCallsGroup.tsx#commitRequest]`

Failed calls show the recorded diagnostic or a localized explanation of a
known refusal under the response disclosure. If only a failure status was
saved, the disclosure explicitly says the reason was not recorded.
`[src: file: frontend/src/components/ToolCallsGroup.tsx#responseText]`
`[src: file: frontend/src/components/ToolCallsGroup.tsx#ToolHistory]`
`[src: file: backend/src/agents/tool_trace.rs#ToolCallTimer]`
`[src: file: backend/src/api/discussions/streaming.rs#saved_tool_call]`
`[src: file: backend/src/agents/runner.rs#http_tool_duration]`
`[src: file: frontend/src/components/ActivityToggle.tsx#ActivityToggle]`
`[src: file: frontend/src/components/MessageVariants.tsx#logsInDetails]`
`[src: file: frontend/src/components/MessageBubble.tsx:1813-1815#ToolCallsGroup]`

When a completed Ollama reply has no recorded tool calls linked to it,
the footer states that fact (KT-2440). An acknowledgement such as “OK”
does not prove a file changed. The label is informational, leaves the
reply untouched and never triggers a retry. Partial replies and imported
messages without reliable turn metadata are excluded.
`[src: file: frontend/src/components/MessageBubble.tsx#noRecordedCall]`

**Per-reply cancellation:** every durable pending/running agent response is
rendered in its source turn as one `AgentWorking` block (queued, running or
waiting, elapsed time, the run's phases under Details); it has no Stop. The only
Stop is the composer's, in place of Send: with several agents working it is a
menu naming each one, plus Stop all. Stopping one addresses its dispatch id, not
the discussion or the agent type, so cancelling an older response preserves
later responses from the same agent.
`[src: file: frontend/src/components/AgentWorking.tsx#AgentWorking]`
`[src: file: frontend/src/components/ChatInput.tsx:2317-2332#stop-all]`
`[src: file: frontend/src/pages/DiscussionsPage.tsx#handleStopAgent]`
`[src: file: backend/src/api/discussions/messaging.rs:1816-1918#stop_agent_dispatch@use]`

**Message deletion and authorship:** deleting an individual discussion message
removes its original payload, message-scoped attachments and routing metadata,
but deliberately retains the row as a compact tombstone. The tombstone keeps
the timeline continuous for humans and enters future agent context with an
explicit instruction not to reconstruct the missing content. A trigger message
cannot be deleted while one of its dispatches is pending or running. Automated
follow-ups authored by the `Orchestrateur` persona use a dedicated left-aligned
purple treatment and explicit “automated follow-up” attribution, distinct from
human user bubbles. Their card spans the full message column like a discussion
note. The first meaningful line stays visible as a compact summary while the
full operational payload is collapsed behind “Show details” by default; that
toggle lives in the fixed card header so expanding it never moves the pointer
target. `[src: file: backend/src/db/discussions.rs#tombstone_message]`
`[src: file: frontend/src/components/MessageBubble.tsx#orchestratorPreview]`
`[src: file: frontend/src/components/MessageBubble.tsx:1080-1092#disc-msg-orchestrator-toggle]`

**Attachment preview:** message attachments and the Assets panel share the
same carousel for images, videos and disk-backed text files (including JSON
and logs). Multiple links to different lines of one resolved file in a reply
share one attachment. The same filename in two folders still gives two files.
Text is fetched only on selection through the authenticated API.
Markdown files open in Preview. Raw shows the same text without fetching it
again. The shared Markdown renderer disables raw HTML and replaces embedded
images with their captions. Other text files show escaped source.
The browser decodes at most 256 KiB, cancels the remaining stream and marks
a truncated preview in both tabs. The full original remains downloadable.
Invalid UTF-8/binary text and failed requests show an error with download access. Changing the selection cancels the previous text
request. This is a client preview limit, not a server streaming guarantee:
the existing content endpoint still reads the stored file before responding.
Office documents represented only by extracted text (no original disk file)
remain filename chips.
`[src: file: frontend/src/components/TextAttachmentPreview.tsx:22-28#AbortController]`
`[src: file: frontend/src/components/TextAttachmentPreview.tsx:60-75#markdown.raw]`
`[src: file: frontend/src/lib/textAttachmentPreview.ts#TEXT_PREVIEW_MAX_BYTES]`
`[src: file: frontend/src/lib/mediaKind.ts#isMarkdownAttachment]`
`[src: file: frontend/src/lib/mediaKind.ts#isTextAttachment]`
`[src: file: backend/src/api/discussions/context.rs#attach_files_linked_in_message]`
`[src: file: backend/src/api/discussions/context.rs#get_context_file_content]`

**Compact routing receipt:** durable targets are shown inline in the human
author header (`human → @agent · tier`) instead of consuming a separate message
row. The full “Routing requested” label remains available to assistive
technology and as a pointer tooltip. `[src: file: frontend/src/components/MessageBubble.tsx:809-883#disc-msg-routing-receipt]`

**Accessible agent identity colours:** provider brand colours remain available
for dots, borders and tinted surfaces. Text labels use `agentTextColor`; NVIDIA
therefore keeps its `#76B900` brand accent while using a WCAG-AA companion green
adapted to light and dark themes in aliases, message attribution, comparisons,
workflow summaries and the shared agent selector.
`[src: file: frontend/src/lib/constants.ts#agentTextColor]`
`[src: file: frontend/src/styles/tokens.css:86-88#kr-agent-nvidia-text]`
`[src: file: frontend/src/styles/tokens.css:399-400#kr-agent-nvidia-text]`

**Quick Prompt Compare details:** a completed or live Compare opens a dedicated
multi-column workspace whose columns can be reordered without losing their
discussion identity. Its Details panel ranks by weighted quality, AI quality,
human quality, duration or tokens; missing metrics remain unavailable rather
than becoming zero. Human and AI stars are durable and independent. The human
rating is directly editable, while a selected agent+tier can run Kronn's
versioned blind rubric over anonymous answers. AI verdicts persist confidence,
positive/negative points, contract violations and judge provenance (model,
duration and tokens). Weighted quality exposes its human/AI weights and
renormalizes only over present ratings instead of hiding missing evidence.
`[src: file: frontend/src/components/BatchCompareDetailsPanel.tsx#weightedQuality]`
`[src: file: frontend/src/components/BatchCompareDetailsPanel.tsx#ranked]`
`[src: file: backend/src/api/compare.rs#build_judge_prompt]`
`[src: file: backend/src/api/compare.rs#details]`
`[src: file: backend/src/api/compare.rs#update_manual_score]`
`[src: file: backend/src/db/sql/130_batch_compare_evaluations.sql:1-42#batch_compare_judge_runs]`

Note: the old "Agents" tab has been merged into Config. Nav order: Projets → Discussions → Planification → Plugins → Workflows → Artifacts (after activation) → Config. **"?" button** in nav replays the guided tour.

**Access (KT-2103):** no per-agent switch any more; one level control, `AccessLevelControl` (`components/AccessLevel.tsx`, hand-written client block `trustAgents` in `lib/api.ts` until `make typegen`). Settings › Accès par défaut (`TrustSection`) renders it for the instance, with the journal and, while the level was never chosen and rows of the old switch remain, the one-time `AccessMigrationCard` (removing a row is explicit; choosing a level removes none). Every access write, in the control and in the card, goes through `hooks/useAccessRaise.ts`: it is sent as asked, and only the server's `raise_confirmation_required` refusal opens `AccessRaiseDialog` to send it again with the acknowledgements and the code; the proof refusals keep the dialog with their existing message, and `access_changed` (409) says the access changed and reloads every access view. The screen never judges what raises a level. The `/trust` routes bypass the global strong-confirmation dialog in `api()`: they read the code from their body, never a grant. A row that only confines (`grants: false`, `row_level` above `level`) reads « suit le réglage plus large » after its origin. Each agent card in Settings › Agents shows a read-only `AgentAccessLine` (level in force, origin, a link to the control) and, for a native agent, the « Activé » switch (`NativeEnableSwitch`, through the old switch route). The setup wizard offers the default level only. The message badge shows the access its own turn ran with (`DiscussionMessage.access`, KT-2526), and the room's level only on a message with no record. The terminal panel and the « runs confined » warnings (`isAgentRestricted` in `lib/constants.ts`) read the effective per-agent level of the room, or of the default access for a new discussion (`hooks/useRoomAccess.ts`, `lib/accessRows.ts`); a native agent reads its enable.

**Project overview blocks (KT-989):** `ProjectGitBlock` and `ProjectDependenciesBlock` read through `useCachedResource`, a module-level stale-while-revalidate cache keyed per project: last result and its date at once, background refresh, an error keeps the data. Git status is requested twice, first with `?skip_pr_lookup=true` (local Git only, a PR link already cached is still returned), then in full. Invalidate with `invalidateCachedResource` when the cached value stops being true (branch switch).

**Guided tour (0.3.6)**: 17-step interactive onboarding auto-launched on first visit. 5 acts (Projets → Plugins → Discussions → Automatisation → Config). 4 interactive steps with `waitForClick` (user must click the real UI element — pulse animation, "Next" blocked). Spotlight via box-shadow cutout, tooltip auto-positioned. Ends on Discussions page. Persistence: `kronn:tour-completed` in localStorage. Components: `TourProvider` (context + state machine), `TourOverlay` (portal), `tourSteps.ts` (declarative step definitions), `useTourPositioning.ts` (placement + MutationObserver). A step on Settings names its section (`settingsSection`); the tour opens that section's sub-page without its anchor, so Settings' own arrival scroll does not race the tour's, and after any page switch the step waits for its target to hold still (`waitForStablePosition`) before it is shown (KT-1923) `[src: file: frontend/src/pages/Dashboard.tsx:71]` `[src: file: frontend/src/components/tour/useTourPositioning.ts:295]`.

### Project Bootstrap (create from scratch)

`POST /api/projects/bootstrap` — creates a new project directory, initializes git, installs AI template, creates a bootstrap discussion with architect + product-owner + entrepreneur profiles (3 profiles). **Bootstrap++**: skill `bootstrap-architect` auto-injected for gated validation flow:
1. Agent reads uploaded context files (architecture docs, specs, PRDs) → produces architecture summary → `KRONN:ARCHITECTURE_READY` → CTA validates
2. Agent generates project plan (epics, stories, estimates) → `KRONN:PLAN_READY` → CTA validates
3. Agent creates issues on tracker via MCP → `KRONN:ISSUES_CREATED` → CTA navigates to project

Frontend modal includes **drag & drop file upload** for documents. Files uploaded as context files after discussion creation. `BootstrapProjectRequest` accepts `skill_ids` for skill injection.

### Pre-audit briefing (optional)

`POST /api/projects/:id/start-briefing` — creates a briefing discussion where the AI asks 5 quick questions (project purpose, stack, team, conventions, watch points). The agent writes `docs/briefing.md` and emits `KRONN:BRIEFING_COMPLETE`. The briefing content is injected into each audit step via `PROMPT_PREAMBLE`. Vibe (API-only) is excluded from the briefing. The audit itself is open to the CLI agents (Claude Code, Codex, OpenCode, Gemini CLI, Kiro, GitHub Copilot) and to the HTTP agents (Ollama and LiteLLM since 0.14.2, NVIDIA, and Custom through a validated named connection), whose file tools Kronn runs scoped to the project — see [HTTP-agent capabilities](http-agent-capabilities.md#audits-kt-924). Only Vibe is refused, with a message naming who is accepted [src: file: backend/src/core/cross_audit.rs#agent_can_audit] [src: file: backend/src/api/audit/mod.rs#AUDIT_AGENTS] [src: file: backend/src/api/audit/mod.rs#audit_refusal_message].

### CI pipeline

GitHub Actions workflow (`.github/workflows/ci-test.yml`) triggered on pull requests (a push to `main` only warms caches, see CONTRIBUTING):
- `test-backend`: cargo clippy + cargo test (with sccache)
- `test-frontend`: tsc --noEmit + pnpm test (Node 24 LTS)
- `test-shell`: make test-shell (bats)
- `security-scan`: cargo audit + pnpm audit

`.github/workflows/dependency-review.yml` also runs weekly, on demand, and as a
required precursor to every tagged desktop build. It reports security audits
separately from ordinary version drift and only uses read-only/dry-run commands.

### AI audit pipeline (4-state badge system)

Projects display 3 badges next to the title: `[FileCode] Project docs`, `[Cpu] AI audit`, `[ShieldCheck] Validated`.

| State | Project docs | AI audit | Validated | Meaning |
|-------|-------------|----------|-----------|---------|
| NoTemplate | gray | gray | hidden | No `docs/` directory |
| TemplateInstalled | green | orange | gray | Template copied, audit pending |
| Audited | green | green | gray | Chained audit completed (9 docs steps + 7 sub-audits) |
| Validated | green | green | green | Validation discussion resolved all TODOs |

- **Template install**: copies `docs/` skeleton + redirector files (CLAUDE.md, .cursorrules, etc.) + injects bootstrap prompt
- **AI audit (chained, 0.9.0)**: one `full` launch runs the 9 docs steps then chains 7 sub-audits (Security, Docker, Performance, Accessibility, Database, ApiDesign, CodeQuality — RGAA stays on-demand), 16 steps total over SSE, ~35–40 min. Each sub-audit starts with a relevance gate: if the dimension does not apply to the project, the agent writes a one-line "Not applicable" and moves on. **Token cost: ~100K–250K tokens per full chained audit.** Fills all `docs/` files and appends per-dimension findings to the inconsistency docs. A drop-guard cleans up (tracker + DB row marked Interrupted) if the SSE stream is abandoned mid-run — same guard on the partial/drift path. Kronn-managed audit artifacts (the complete chained target set plus `docs/tech-debt/*.md`) are redacted fail-closed before the first agent, after every attempt before any retry, and before publication; linked validation discussions repeat the guard before and after their agent and cannot accept `KRONN:VALIDATION_COMPLETE` if the final sweep fails.
- **Validation**: opens a prefilled discussion (locked title/prompt) where the AI asks questions about ambiguities. AI updates `docs/` files after each answer. Project page shows "validation en cours" + link to discussion (no validate button on project page).
- When the AI finishes all questions, it includes `KRONN:VALIDATION_COMPLETE` in its last message. This triggers a green banner in the discussion with a "Marquer l'audit comme valide" button. Similarly, `KRONN:BRIEFING_COMPLETE` signals the end of a pre-audit briefing discussion. `KRONN:WORKFLOW_READY` signals the AI Architect has produced a deployable workflow JSON (extracted from ```json block → one-click creation). **Bootstrap++ signals**: `KRONN:ARCHITECTURE_READY` → validate architecture, `KRONN:PLAN_READY` → validate plan, `KRONN:ISSUES_CREATED` → view project. Each gate sends a user message to continue the agent.
- **Mark as validated**: injects `<!-- KRONN:VALIDATED:date -->` marker into `docs/AGENTS.md`.
- AI config file badges (CLAUDE.md, .cursorrules, etc.) shown on a second line below the status badges.
- **MCP-driven audits**: the `kronn-internal` bridge exposes `audit_prepare` (audit surface + current status + briefing state), `audit_launch` (full/partial; `steps` required for partial; `resume_run_id`, `retry_steps` and `fresh` full-only — resume an Interrupted run by id, optionally only some of its steps, the backend derives kind + checkpoint from the row and only accepts the project's most recent run; `fresh: true` starts over while a run is resumable), `audit_status` (bridge stream / live tracker / DB state kept separate: newest run of any status, newest Completed run, `steps_to_redo`, `lease_orphaned`), `audit_install_template`, `bridge_info` (bridge staleness vs the script on disk) and `kronn_intro` (first-contact onboarding tour; per-client marker in `~/.config/kronn/mcp-onboarded.json`). An audit launched over MCP lives with the bridge session — if the stream is abandoned, the drop-guard reconciles state and the run stays resumable. The UI adopts externally-launched audits on the project card (fleet `GET /api/audit-status` poll) and a `WsMessage::AuditFinished` broadcast drives the end-of-audit toast + refetch.

### Audit drift detection

`GET /api/projects/:id/drift` — compares source file checksums against `docs/checksums.json` (generated during audit). Returns stale sections without consuming tokens. `POST /api/projects/:id/partial-audit` re-runs only stale steps (~3-5K tokens vs ~20K for full audit). Since the A5 hardening a partial run gets its own `audit_runs` row (kind `Partial`, structured `step_outcomes_json`), revokes any prior Validated state on start, and — when every requested step succeeds — atomically creates a validation discussion scoped to the refreshed sections (the project stays Audited until that discussion ends on `KRONN:VALIDATION_COMPLETE` and the user validates). UI shows an amber badge on stale projects with a "Mettre à jour" button. The same response carries `placeholder_docs`: the template docs that still hold raw `{{PLACEHOLDERS}}` (gabarits named `TEMPLATE.md` excluded), each with the 1-based chain step that fills it: the step whose `target_file` it is, else the step it is a companion of, else the docs entry's step (KT-2473), which a partial refresh asks to fill those pages besides its target (`project.md` is rendered from the briefing, as the Full audit does); `null` when no step can. The card shows a "docs à compléter" badge whose button sends those steps to `partial-audit`; the template reinstall result offers the same action (KT-1203).

**MCP drift auto-detection**: adding/removing/relinking a plugin on an audited project automatically invalidates the `.mcp.json` checksum, flagging drift for step 8 (MCP introspection) re-run.

### Workflow suggestions

`GET /api/projects/:id/workflow-suggestions` — matches installed MCPs against a hardcoded catalogue of 10 workflow templates. Returns suggestions with multi-step prompts, pre-filled triggers, and audience tags (dev/pm/ops). Suggestions use structured inter-step contracts for reliable data passing between collection and synthesis steps.

### Structured inter-step contract (canonical Kronn envelope, 0.8.5+)

**Every envelope-producing step type emits the same byte-for-byte shape via `workflows/step_output_format.rs::format_step_output`:**

```
[optional human-readable prefix line(s)]
---STEP_OUTPUT---
{"data": <any JSON>, "status": "OK|NO_RESULTS|ERROR|PARTIAL|PENDING|…", "summary": "<one line>"}
---END_STEP_OUTPUT---
[SIGNAL: <primary>]
[SIGNAL: <optional secondary>]
```

| Step type | Emits canonical envelope | Primary signal |
|---|---|---|
| `ApiCall`, `BatchApiCall` | yes | `OK` / `NO_RESULTS` / `ERROR` (+ `http_<code>` on HTTP errors) |
| `Exec` | yes | `OK` / `ERROR` + `exit_<code>` |
| `JsonData` | yes | `OK` |
| `Notify` | yes (0.8.5+) | `OK` / `ERROR` (0.8.5+, pre-fix none) |
| `BatchQuickPrompt` | yes (0.8.5+) | `OK` / `PARTIAL` / `ERROR` / `PENDING` (0.8.5+, pre-fix none) |
| `Agent` (Structured / TypedSchema) | yes — prompt template emits markers | whatever the prompt instructs |
| `Agent` (FreeText) | **no** — raw text only, consumers read `.output` only | whatever the agent prints |
| `Gate` | **no** — output is the rendered `gate_message`, has no semantic data | none — Gate is a pause, branch via `request_changes_target` |

`BatchQuickPrompt` additionally exposes a truthful latency and dispatch audit.
Each child result carries durable `queued_at`, `claimed_at`,
`agent_started_at`, `settled_at` and status fields. The batch envelope carries
monotonic active time, calendar wall time, estimated suspension, and the
10-minute target / 15-minute maximum / 20-minute hard active budget. At the
hard budget the step fails with `LATENCY_BUDGET_EXCEEDED`; one shared
cancellation transaction stops live child tokens, settles every pending or
running dispatch, clears every `awaiting_agent` marker and terminates the child
batch. Laptop suspension therefore remains observable without being mistaken
for model execution time. Migration 120 adds `agent_started_at`.

For Agent steps with `output_format: Structured` or `TypedSchema`, the engine auto-injects the envelope instructions into the prompt, and `extract_step_envelope` parses the result via marker-delimited strategy-1 (preferred) or last-bare-JSON-with-`data`+`status` strategy-2 (legacy back-compat for pre-0.8.5 run records). For all other step types, the runner writes the canonical envelope directly. `TypedSchema { schema, on_invalid: Continue|Fail }` adds JSON-Schema validation on top of the same envelope — failures fall back to a repair prompt with the schema diagnostic, then optionally fail the step.

Downstream consumers read the same access patterns regardless of producer:
- `{{steps.X.data}}` — JSON payload (compact for objects/arrays, string for scalars)
- `{{steps.X.data.<path>}}` — nested traversal (dot-separated, numeric segments index arrays). Missing fields leave the placeholder literal AND `find_unresolved_critical_refs` fails the consuming step with an actionable error.
- `{{steps.X.summary}}` / `{{steps.X.status}}` — the one-line summary / status string
- `{{steps.X.data_json}}` — always-serialized JSON, useful for piping into a downstream HTTP body
- `{{steps.X.output}}` — raw output (every step type, always available — fallback for Gate / FreeText consumers)

Cross-step transmission is pinned by the comprehensive matrix in `backend/src/workflows/template.rs::cross_step_transmission` (17 tests) — any step type that regresses its emitted shape fails one localised test instead of silently breaking every consumer.

See `backend/src/workflows/step_output_format.rs` (the single emitter), `backend/src/workflows/template.rs` (the extractor + ctx), and `backend/src/models/mod.rs::StepOutputFormat` for the Agent-side variants.

### Workflow Engine 0.7.x features (shipped in 0.6.0)

These features are tagged `0.7.0 Phase X` in the source but ship as part of release 0.6.0. They extend the workflow engine beyond pure agent-step pipelines.

**1. Guards — execution-bound limits.** `WorkflowGuards { timeout_seconds, max_llm_calls, loop_detection_max_revisits }` on `Workflow`. The runner aborts with a dedicated terminal status `RunStatus::StoppedByGuard` (rendered orange in the UI, distinct from `Failed` / `Cancelled`). The `loop_detection_max_revisits` field is a per-step counter consumed by `ConditionAction::Goto`, defaulting to 10. Migration `039_workflow_guards.sql`. Models in `backend/src/models/mod.rs` (search `WorkflowGuards`, `StoppedByGuard`).

**2. Artifacts — persisted step outputs.** `Workflow.artifacts: HashMap<String, ArtifactSpec>` declares typed artifacts. Agents emit `---ARTIFACT:name---...---END_ARTIFACT---` blocks; the runner extracts them, validates against `ArtifactSpec`, and writes them to disk in the run's workspace. Migration `040_workflow_artifacts.sql`. Implementation in `backend/src/workflows/steps.rs` (extraction) and `backend/src/workflows/runner.rs` (persistence).

**3. Gate — human-in-the-loop step.** `StepType::Gate` pauses the run with `RunStatus::WaitingApproval`. Workspace + git worktree are preserved during the pause. `POST /api/workflows/:id/runs/:run_id/decide` accepts `{ decision: "approve" | "request_changes" | "reject", comment? }` (`backend/src/api/workflows.rs::decide_run`). Optional `WorkflowStep.gate_notify_url` fires a best-effort webhook on entering pause (POST). Implementation: `backend/src/workflows/gate_step.rs`. Frontend RunDetail surfaces a "À VALIDER" badge + "en pause depuis Xh" counter on `WaitingApproval` runs.

**4. Exec — direct shell binary, zero tokens.** `StepType::Exec` runs a binary listed in `Workflow.exec_allowlist: Vec<String>` (exact-match allowlist; empty list = Exec disabled). Security invariants: never `sh -c`, args passed as separate argv literals (no shell interpolation), allowlist matched on the binary basename. Migration `043_workflow_exec_allowlist.sql`. Implementation: `backend/src/workflows/exec_step.rs` (header comment documents the threat model).

**5. Loops + run state.** `ConditionAction::Goto { step_name, max_iterations }` enables backward jumps from `on_result` rules. `WorkflowRun.state: HashMap<String,String>` (migration `042_workflow_run_state.sql`) is the durable scratchpad: agents write `---STATE:k=v---` lines, runner persists on the run row. Templates: `{{iter.<step_name>}}` (per-step revisit counter from the loop guard) and `{{state.<key>}}`. The `loop_detection_max_revisits` guard fires `StoppedByGuard` when the per-step iter exceeds the limit. Template plumbing in `backend/src/workflows/template.rs`.

A launcher may seed that state at creation: `POST /api/workflows/{id}/trigger`
accepts `state` beside `variables` (at most 16 entries, keys of letters, digits,
`_`, `-`, `.`, one-line values of at most 256 characters). It is shown in every
run list and never encrypted, so it holds plain labels such as the ticket a run
is about, never a secret. `GET /api/workflows/{id}/runs?state_key=ticketKey&state_value=EW-7791&limit=1`
returns the newest run carrying that entry, whether it was seeded or written by
a step, without reading any step output.
`[src: file: backend/src/api/workflows.rs#validate_initial_run_state]`
`[src: file: backend/src/api/workflows.rs:10153-10167#list_runs_by_state_visible]`
`[src: file: backend/src/db/workflows.rs#list_runs_by_state_visible]`

**6. Rollback / `on_failure`.** `Workflow.on_failure: Vec<WorkflowStep>` — a separate step list that fires **only** when the run terminates with `RunStatus::Failed`. Skipped on `Cancelled`, `StoppedByGuard`, and Gate `reject`. Templates `{{failed_step.name}}` and `{{failed_step.output}}` are exposed inside on_failure prompts. Migration `041_workflow_on_failure.sql`. The wizard rejects `Gate` inside the rollback list (Notify + Agent + ApiCall accepted).

**7. Per-item Export / Import (Workflow + Quick Prompt).** Self-contained envelope JSON with `kind` (`"kronn-workflow"` or `"kronn-quick-prompt"`), `version`, `exported_at`. Endpoints:
- `GET /api/workflows/:id/export` + `POST /api/workflows/import` (`backend/src/api/workflows.rs::export_workflow` / `import_workflow`)
- `GET /api/quick-prompts/:id/export` + `POST /api/quick-prompts/import` (`backend/src/api/quick_prompts.rs::export_qp` / `import_qp`)

Workflow bundle v2 includes Quick Prompts referenced by Agent, BatchQuickPrompt
and chained batch steps; Quick APIs referenced directly or by CollectApiData;
static Artifact HTML/dataset contracts; and transitive sub-workflows. Import mints
and remaps fresh ids. It strips per-user fields such as `gate_notify_url`, does
not export API credentials, and excludes retained Artifact observations so sharing
a workflow does not leak runtime data. Every Notify step URL is masked too; the
export dialog lets the user keep one, row by row.

**8. Launch variables (manual trigger forms).** `Workflow.variables: Vec<PromptVariable>` (migration `044_workflow_variables.sql`) mirrors `QuickPrompt.variables`. When a user clicks "Lancer" on a Manual-trigger workflow with non-empty `variables`, the page shows a launch modal asking for one value per declared variable; values are merged into the run's `trigger_context` so `{{var_name}}` resolves in step prompts (existing `inject_trigger_context` handles the path). `POST /api/workflows/:id/trigger` accepts an optional `Json<TriggerWorkflowRequest>` body with `{ variables: HashMap<String,String> }`; missing/empty required variables produce an SSE error before the run starts. Legacy callers (no body) keep working — `Option<Json<...>>` → `None` → no variables. Frontend scanner (`frontend/src/lib/scanUndeclaredVars.ts`) runs live in the wizard and warns when a step prompt references a `{{var}}` that doesn't match any earlier step / state / iter / artifact / declared variable, with a 1-click "add to launch variables" affordance.

Each manual `PromptVariable` may also declare a presentation contract: `text`
(the backward-compatible default), `textarea`, or a versioned single `select`.
Select options persist a stable execution value, a display label and an active
flag; disabled options remain readable in historical definitions but new runs
cannot submit them. An optional default must reference an active option. QP,
QA and Workflow editors share the same control editor, launch surfaces share
the same renderer, and the backend validates the selected value again so an
API caller cannot bypass the option version used by the saved automation.

**Wizard 0.6.0 additions** (`frontend/src/lib/workflow-templates/v07-presets.ts`):
- 3 non-trivial presets — `AUTO_DEV` (auto-dev with tests), `PR_GATE` (PR creation with Gate approval), `DEPLOY_ROLLBACK` (deploy with on_failure rollback).
- STATE pedagogy chips on Agent step cards when an `on_result: Goto` is detected (hint at `{{state.X}}` write/read pattern).
- Rollback wizard accepts Notify + Agent + ApiCall, explicitly rejects Gate.

### Ticket Autopilot — preset 0.7+ (Sprint 1)

`TICKET_TO_PR` dans `frontend/src/lib/workflow-templates/v07-presets.ts` — workflow opinionated qui prend un ticket en entrée et drive jusqu'à la PR prête au merge. 9 steps + on_failure rollback :

```
fetch_issue (JsonData fixture, swappable→ApiCall)
  → analyze (Agent + writing-plans + brainstorming + verification)
  → plan_gate (humain valide le plan)
  → implement (Agent + tdd + debugging + verification + receiving-code-review)
  → run_tests (Exec, Goto implement on ERROR max 5)
  → review (Agent + requesting-code-review + verification, Goto implement on NEEDS_CHANGES)
  → create_pr (Agent + finishing-a-development-branch + verification)
  → ready_gate (humain valide la PR)
  → notify_done (Notify webhook)
```

Limites assumées Sprint 1 : pas de `Wait`/Poll CI auto (Sprint 3), pas de `skip_if` ni "Ask Human" mid-run dynamique (Sprint 2), pas de webhook receiver pour reprendre sur retours review humaine (Sprint 4), pas d'auto-merge ApiCall (v2).

Doc utilisateur complète : [`docs/ticket-autopilot.md`](../ticket-autopilot.md).

### Vendored external skills (0.7+)

`backend/src/skills/external/` contient 8 skills méthodologiques **vendored** depuis [`obra/superpowers`](https://github.com/obra/superpowers) (MIT, commit `e7a2d164`, imported 2026-05-04) :

| Skill | Use case |
|-------|----------|
| `test-driven-development` | rituel red-green-refactor strict |
| `systematic-debugging` | root-cause à 4 phases |
| `writing-plans` | structurer un plan multi-step |
| `brainstorming` | explorer intent + design avant code |
| `verification-before-completion` | anti "done = compiled" — evidence avant claim |
| `requesting-code-review` | structurer une review |
| `receiving-code-review` | technique pour appliquer feedback review |
| `finishing-a-development-branch` | créer PR avec verify-tests-first |

Toutes auto-loadées par `BUILTIN_SKILLS` dans `core/skills.rs`. Frontmatter étendu avec `external: true`, `source_url`, `source_path`, `source_commit`, `imported_at`. Le pattern d'attribution (Caveman directive) est appliqué : description suffix `Adapted from <url> (<license>).` séparé visuellement (italique + opacité 70%) dans la skill card. Lien `🔗 Source` cliquable + badge `🔗 External` rendus par `SettingsPage::AttributedDescription`.

Pas de migration SQL : les skills sont embeddées au compile-time via `include_str!()`. Bump backend version → restart pour les voir.

Catalog des sources + licences : [`THIRD_PARTY_SKILLS.md`](../../THIRD_PARTY_SKILLS.md). Update process documenté.

### Modularité unitaire des workflows (0.7+)

Trois briques pour factoriser les workflows et coller au use-case "remplacer un step mécanique par un appel direct" :

**1. `quick_api_id` étendu à `StepType::ApiCall` single** (était 0.6.0 pour `BatchApiCall` uniquement). Quand set, le runner charge le `QuickApi` référencé via `quick_api_hydrate::hydrate_step_from_quick_api` et hydrate les fields `api_*` manquants (per-field override : le step gagne quand non-vide). Pattern : factoriser un appel canonique en QA, le réutiliser dans N workflows. Wizard `ApiCallStepCard` expose un picker "Depuis un Quick API existant" + bandeau "🔗 Hérité de {QA}".

**2. `quick_prompt_id` sur `StepType::Agent`** — symétrique. Helper `quick_prompt_hydrate::hydrate_step_from_quick_prompt` injecte `prompt_template`, `tier`, et `skill_ids` du QP au run-time si le step les a vides. Les `{{var}}` du QP sont résolus avec le `TemplateContext` du workflow (launch variables / state / previous_step / steps.X). Le mapping optionnel `quick_prompt_variables` relie un nom portable du QP à une expression dynamique du workflow, par exemple `{ "production_errors": "{{steps.shape.data.toppages}}" }`. Wizard expose un picker dans la step Agent card.

**3. `StepType::JsonData`** (`json_data_step.rs`) — source de données déterministe. Émet le payload littéral stocké dans `json_data_payload` sous forme d'envelope Structured. Zéro token, zéro réseau. Use case canonique : alimenter un `BatchQuickPrompt`/`BatchApiCall` sur une liste figée (10 hosts hardcodés, 5 régions, 3 environnements) sans monter d'API. Aussi : fixture de dev — on construit le pipeline sur du JsonData puis on remplace par un `ApiCall` quand la vraie source est prête. Validation au save : payload JSON non-null + ≤ 1 MiB. Wizard rend un textarea JSON avec parser live + counter d'items.

**Wizard preset bonus** : `daily-host-audit` démontre la combo `JsonData → BatchQuickPrompt → Notify` (5 hosts pré-câblés, l'utilisateur édite la liste + picke le QP audit).

Pas de migration SQL : steps en JSON dans `workflows.steps_json`, les nouveaux champs sont `Option<...>` avec `serde(default)`, donc compatibilité ascendante intacte.

### Desktop app (Tauri)

- **System tray**: closing the window hides to tray, backend + scheduler keep running. Tray menu: "Ouvrir Kronn" / "Quitter". Double-click to reopen.
- **Wake lock**. Enabled cron workflows keep the desktop awake. Windows uses
  `SetThreadExecutionState`. On macOS, the cron watcher and active runs share
  one `caffeinate` process. The backend marks inherited descriptors for closure
  before launch so the helper cannot hold a command's output pipe open.
  Disabling the last cron workflow releases the watcher's lease. The helper
  stops when the last lease ends.
  [src: file: desktop/src-tauri/src/main.rs#cron_lease]
  [src: file: backend/src/core/power_guard.rs#caffeinate_command]
- **PATH enrichment**: GUI apps on macOS inherit minimal PATH. `enrich_path()` at startup adds homebrew, npm global, cargo, nvm, fnm, bun, uv directories if they exist.
- **Desktop signing and verification**: Tauri applies an ad-hoc macOS identity
  before assembling the DMG unless CI supplies a Developer ID. The release job
  mounts the produced image and verifies the contained app with strict
  `codesign`; ad-hoc builds may still require explicit Gatekeeper approval or
  `xattr -cr /Applications/Kronn.app`. Windows loads WeasyPrint's Pango DLLs
  from MSYS2 UCRT64 and performs an early sidecar smoke build.
- **Desktop backend ownership**: the desktop process acquires the shared data
  directory lock before booting and always starts its own backend on a free
  loopback port. It never reuses another CLI/dev/Docker listener, even at the
  same version, because its origin policy and runtime state cannot be assumed
  compatible. A lock conflict or startup failure is rendered by the bundled
  frontend with an actionable restart button; optional Docs-sidecar resource
  resolution degrades without terminating the desktop shell. Tauri's ACL gives
  the bundled bootstrap only `wait_for_backend` and `restart_app`; after the
  verified loopback navigation, that origin retains only `restart_app`.
- **Agent detection**: uses native PATH (enriched) + npx probe fallback. Agents found via npx only show as "npx" (orange badge) not "installed" (green badge).

### Plugin kind: MCP | API | hybrid (0.5.0)

Kronn plugins expose capabilities to agents in two ways:

| Kind | `mcp_servers.transport` | `mcp_servers.api_spec_json` | How agents use it |
|------|-------------------------|----------------------------|-------------------|
| **MCP** | `Stdio \| Sse \| Streamable` | NULL | Synced to `.mcp.json` / Vibe / Kiro / Gemini configs. Agents discover tools via `mcp__<server>__<tool>` naming. |
| **API** | `ApiOnly` | `{...}` | Skipped in `.mcp.json`. Capability surfaces via prompt injection (`## REST APIs available` section with curl examples + auth). Agents call via Bash `curl`. |
| **Hybrid** | any MCP variant | `{...}` | Both of the above. Agent picks the right approach. (e.g. Jira has both an MCP server and a REST API.) |

**Plumbing**:
- Rust models in `backend/src/models/mod.rs`: `McpTransport::ApiOnly`, `ApiSpec { base_url, auth, endpoints, docs_url, config_keys }`, `ApiAuthKind::{ApiKeyQuery, ApiKeyHeader, Bearer, OAuth2ClientCredentials, None}`, `ApiEndpoint`, `ApiConfigKey`, `OAuth2ExtraHeader`.
- Migration 035 adds `api_spec_json` (nullable) to `mcp_servers`. Zero impact on existing rows.
- `build_api_context_block()` in `core/mcp_scanner.rs` emits the API section from `(server, decrypted_env)` pairs. Called from `make_agent_stream` only for project discussions with at least one active API plugin. Disk MCP context is concatenated when both are present.
- Migration 090 stores `mcp_configs.preferred_interface` (`api | mcp | cli`).
  The Plugins drawer derives the selectable modes from the server's actual
  capabilities, and the update endpoint rejects unavailable modes. For each
  active multi-interface plugin,
  `build_plugin_invocation_preferences()` adds one compact preference rule to
  the shared MCP context; single-interface plugins emit nothing. The same
  context reaches Claude, Codex, Vibe, Gemini, Kiro, Copilot and Ollama.
- `sync_project_mcps_to_disk()` matches on `transport` — `ApiOnly` is a silent skip.
- The `collect_active_api_plugins()` helper fetches + decrypts active API configs per project.
- `config_keys` lets a plugin declare non-secret parameters (e.g. Chartbeat's `host`, Adobe's `company_id`). The UI renders them as plain inputs with the provided `label` + `placeholder` + `description`; the prompt injection surfaces them alongside the auth so the agent has enough to build a full URL.
- **Readiness probes are proofs, not presence checks.** Built-in APIs opt into
  an explicitly side-effect-free GET through
  `registry::api_readiness_probe`; it runs through the production API executor
  with the configured credential, but its response body is discarded and not
  persisted in API-call logs. Stdio MCPs must answer a bounded JSON-RPC
  `initialize`; SSE and Streamable HTTP transports must negotiate their real
  endpoint. A custom API with no trusted probe declaration stays non-ready
  rather than receiving a fake green state.
- `{ENV_KEY}` templating works in `ApiSpec.base_url` AND `OAuth2ExtraHeader.value_template`. Missing keys render as `<NOT_CONFIGURED:KEY>`.
- Default context (`default_context` on the registry entry) is auto-written to `docs/operations/mcp-servers/<slug>.md` at install time — for API plugins too.

**OAuth2 client-credentials (`ApiAuthKind::OAuth2ClientCredentials`)**:
- New module `backend/src/core/oauth2_cache.rs` — in-memory `HashMap<config_id, CachedToken>` on `AppState.oauth2_cache` (Tokio `Mutex`, `tokio::sync::Mutex`). Thread-safe refresh: concurrent discussion starts on the same plugin share one HTTPS exchange.
- Exchange flow: `POST <token_url>` with `grant_type=client_credentials&client_id=…&client_secret=…&scope=…` (form-urlencoded). Parses `access_token` + `expires_in` from the JSON response. `refresh_at = now + expires_in - 30s` safety margin.
- Async resolver in `make_agent_stream` runs BEFORE `build_api_context_block`: for every plugin with `OAuth2ClientCredentials`, calls `resolve_token()` and injects the result into the plugin's env map under virtual keys `__access_token__` (success) or `__token_error__` (failure). The sync context builder reads those without knowing the auth flow.
- Error-transparency: on token-exchange failure the context block shows *"TOKEN UNAVAILABLE — <reason>"* so the agent stops rather than firing unauthenticated requests.
- On backend restart the cache is empty; one HTTPS round-trip per active OAuth2 plugin on first use, no user-visible impact.

**Plugins shipped**:
- `api-chartbeat` — `https://api.chartbeat.com`, `apikey` query param. 21 endpoints: Live (sync GETs) + Historical (async `submit` → `status` → `fetch`, with `X-CB-AK` header). `CHARTBEAT_HOST` is a `config_key`.
- `api-adobe-analytics` — `https://analytics.adobe.io/api/{ADOBE_COMPANY_ID}` (path interpolation). OAuth2 client-credentials against Adobe IMS `/ims/token/v3`. 7 endpoints: `POST /reports`, `POST /reports/realtime`, `GET /dimensions`, `GET /metrics`, `GET /segments`, `GET /calculatedmetrics`, `GET /users/me`. Required extra headers via `OAuth2ExtraHeader.value_template`: `x-api-key: {ADOBE_CLIENT_ID}` + `x-proxy-global-company-id: {ADOBE_COMPANY_ID}`. Config keys: `ADOBE_COMPANY_ID`, `ADOBE_ORG_ID`, `ADOBE_RSID` (non-secret).
- `api-google-search` — `https://www.googleapis.com/customsearch/v1`, `apikey=` query auth. One endpoint, rich param matrix (`q`, `num`, `start`, `dateRestrict`, `siteSearch`, `searchType`, `lr`, `gl`). `GOOGLE_SEARCH_CX` exposed as config_key — duplicate the plugin per Programmable Search Engine (site-scoped vs whole-web). 100 queries/day free; default_context documents quota + SEO use-cases (rank check, 7-day news, site search).

**Roadmap**:
- ~~New workflow step type `ApiCall`~~ — **shipped** in 0.5.1, extended to `quick_api_id` reference in 0.7+ (see "Modularité unitaire des workflows" above).
- Next OAuth2 plugins candidates: Google Analytics 4 Data API, Salesforce REST — same `OAuth2ClientCredentials` variant, different `token_url` + scopes + extra headers.

### Host MCP sync — bidirectional CLI integration (0.6.0 in development)

Kronn-managed MCPs are now also written into the user's local CLI config files (`~/.claude.json`, `~/.gemini/settings.json`, `~/.codex/config.toml`, `~/.copilot/mcp-config.json`) so that running `claude`, `gemini`, `codex`, or `copilot` **outside** Kronn surfaces the same MCPs. Three-phase architecture; both inbound (read-only audit) and outbound (write) flows.

**Phase 1 — Inbound discovery** (`backend/src/core/host_mcp_discovery.rs`): scans the 4 host config files and surfaces every MCP entry found, with ownership classification (`NotManaged` / `ManagedByMarker(config_id)` / `ManagedByHash(config_id)`). Read-only — never mutates disk. Endpoint `GET /api/mcps/host-discovery`. Frontend section in Settings → "MCPs externes détectés".

**Phase 2 — Adopt** (`POST /api/mcps/host-discovery/adopt`): converts a non-Kronn-managed entry into a Kronn `McpConfig`. Writes into no CLI file and widens nothing (KT-2333): `host_sync = None`, `is_global = false`, `include_general = false`; a `ClaudeLocal` entry is linked to the one Kronn project at its `project_path`, or to none when the path is empty or several projects match; any other entry gets `project_ids = []`. Source classified as `McpSource::HostImported` (separate from `Detected` which is project-`.mcp.json`-scoped). A namesake with another launch gets its own server (`host_imported:{name}@{transport hash}`), never the first one's. Idempotent: an identical config (same server, launch and decrypted env) is returned before any write. Source file is **never modified** during adopt — that's the user's existing config; Kronn just registers a parallel record.

**Phase 3 — Outbound sync** (4 functions in `backend/src/core/mcp_scanner.rs`):
| Function | Target | Routing |
|----------|--------|---------|
| `sync_codex_global_config` | `~/.codex/config.toml` `[mcp_servers.*]` | top-level only (Codex has no native per-project scope) |
| `sync_copilot_global_config` | `~/.copilot/mcp-config.json` | top-level only |
| `sync_gemini_global_config` | `~/.gemini/settings.json` `mcpServers` | top-level only — Gemini's `httpUrl` used for Streamable HTTP |
| `sync_claude_global_config` | `~/.claude.json` | **scope-aware**: `is_global=true` → top-level `mcpServers`; `is_global=false + project_ids` → `projects[<host-path>].mcpServers` for each project; `project_ids=[]` → top-level fallback |

All four filter `host_sync ∈ {GlobalOnly, MirrorAll}` (= "synced to host"), skip `ApiOnly` transport, and use the same defensive merge pattern: `_kronn` marker on each managed entry (`{managed: true, config_id: <uuid>}`), tree-wide cleanup of orphaned Kronn entries, atomic write (`tmp+rename`), `chmod 0600` on Unix, abort+`.kronn-backup` on parse failure (data preservation).

**Data model (`backend/src/models/mod.rs`)**:
- `HostSyncMode` enum: `None | GlobalOnly | MirrorAll` — column on `mcp_configs` (migration 036). `MirrorAll` is a legacy value the codebase still reads but never writes (collapsed to `GlobalOnly` by migration 038).
- `McpSource::HostImported` — new variant for entries adopted from host files (vs `Registry` / `Detected` / `Manual`).

**Migrations**:
- `036_mcp_host_sync.sql` — adds `host_sync TEXT NOT NULL DEFAULT 'None'` to `mcp_configs`.
- `037_mcp_host_sync_backfill.sql` — sets `host_sync = 'MirrorAll'` on every existing config so the upgrade preserves the pre-0.6.0 behavior (Codex/Copilot were already global-by-default).
- `038_mcp_host_sync_collapse.sql` — converts `MirrorAll` rows into the orthogonal pair `is_global = 1 + host_sync = 'GlobalOnly'`. The 3-mode UI was found to be confusing (override of project_ids), so the column is now binary in practice and `is_global` carries the "applied to all Kronn projects" semantics alone.

**UX (Plugins page is the canonical editor — see `feedback_mcp_single_edit.md` memory)**:
- `HostSyncChip` (`frontend/src/components/HostSyncChip.tsx`) — `🌐 CLI local` badge on every MCP card whose `host_sync !== 'None'`. At-a-glance scan of the fleet.
- Drawer `Scope` section: project toggles + `is_global` toggle (existing) + checkbox "Aussi disponible dans mes CLIs locaux" (new).
- `HostSyncPreview` (`frontend/src/components/HostSyncPreview.tsx`) — dynamic preview under the checkbox listing the exact destination per CLI based on current scope (e.g. `Claude Code → ~/.claude.json › projects[/home/me/Repos/APP_ANDROID]`, `Gemini → ~/.gemini/settings.json (top-level — scope projet non supporté)`). Renders the asymmetry (Claude scope-aware vs others top-level only) before the user clicks Save.
- Empty-state banner on Plugins page when no config has `host_sync !== 'None'` (one-click jump to first config). Coach mark "✨ Nouveau" on the checkbox section, one-shot localStorage flag.

**Host-sync resilience** (resolved 0.6.0 / 2026-05-07 — kept here as
historical context for code reviewers):
- Trait abstraction: `HostMcpSync` + `run_host_sync` driver.
  Adding a 5th CLI = 1 struct + 1 entry in the registry slice.
- Concurrent-write guard: `atomic_write_checked` snapshots mtime
  before read and aborts the rename if a third party (Claude Code,
  Gemini CLI, …) bumped it.
- Workflow-run gate: `db::workflows::has_running_run` short-circuits
  `sync_affected_projects` when an agent is mid-spawn.
- Backup rotation: `rotate_backup(path, 5)` keeps `.1` (newest) →
  `.5` (oldest) on each parse-fail; oldest dropped automatically.

### Document generation — Kronn Docs (0.5.1)

Agents produce 5 file formats (PDF / DOCX / XLSX / CSV / PPTX) without the user installing anything.

**Sidecar architecture** (`backend/sidecars/docs/`): Python FastAPI + uvicorn on a random loopback port, started by backend during boot. Deterministic startup via `KRONN_DOCS_READY <port>` stdout marker. Dependencies: WeasyPrint (PDF), python-docx + BeautifulSoup (DOCX, HTML→Word mapping), XlsxWriter (XLSX), stdlib `csv` (CSV), python-pptx (PPTX). Docker bakes the virtualenv into its image; desktop builds freeze a standalone executable with PyInstaller and include it as a Tauri resource. `make docs-setup` is only the native source-development fallback. Missing/corrupt release resources degrade to a user-facing update/reinstall error instead of a hard failure.

**Rust proxy** (`backend/src/api/docs.rs` + `backend/src/core/docs_sidecar.rs`): 5 endpoints `POST /api/docs/{pdf,docx,xlsx,csv,pptx}` + `GET /api/docs/file/:discussion_id/:filename`. All five POST handlers funnel through a single `proxy_to_sidecar()` helper — adding a format = one arm. Output files land in `~/.kronn/generated/<discussion_id>/`. Filename sanitization (alphanumerics + `-_ ` only, UUID suffix, extension forced) + canonicalize check in `download_file` guard against path traversal.

**Agent contract** — skill `kronn-docs.md` ships two fence conventions:
- ```` ```kronn-doc-preview ```` — HTML body used for PDF + DOCX. Frontend renders a sandboxed iframe (`sandbox=""`) + two export buttons.
- ```` ```kronn-doc-data ```` — JSON payload `{format, ...}` for structured formats (XLSX / CSV / PPTX). No preview; compact card with summary (row count, sheet count, slide count) + single export button.

Auto-activation: the skill carries `auto_triggers.common/fr/en/es` regex buckets — "génère un rapport PDF", "create a presentation", "exporta hoja xlsx" etc. Matched skills auto-inject into the system prompt. Per-skill opt-out via Settings (`auto_triggers` table).

**Frontend** — `frontend/src/components/DocPreview.tsx` (HTML formats) + `DocDataExport.tsx` (structured). Both detected in `MarkdownContent` (`MessageBubble.tsx`) by the fence's `language-kronn-doc-*` class. Malformed JSON / unknown format discriminator falls back to a normal `<pre>` so a bad agent message can't blow up the chat.

---
