# Startup request caching

Agent discovery uses stale-while-revalidate semantics. A fresh cached value is returned directly; an expired value is also returned directly while one shared refresh runs in the background. Concurrent cold callers wait for that same refresh instead of starting duplicate detection work. The list a caller gets is always the result of a sweep that ended: when its sweep was invalidated or died, it waits for the next one or starts it after a growing pause (100 ms doubling to 5 s), and is never answered with an empty list instead. [src: file: backend/src/agents/mod.rs:452-560#detect_all_cached_with] [src: file: backend/src/agents/mod.rs:563-572#restart_backoff]

The discovery sweep checks the local Kiro CLI's login alongside its version.
It shares the model-free sign-in probe with discussion preflight. A signed-out
CLI offers `kiro-cli login` when enabled. An inconclusive response stays
unknown. The cache stores the verdict without the account identity. Paused
CLIs keep their menu and omit the model, access and concurrency controls.
[src: file: backend/src/agents/mod.rs:695-708#login_status]
[src: file: backend/src/agents/login.rs:24-42#login_status]
[src: file: backend/src/agents/mod.rs:1095-1105#apply_configured_status]
[src: file: frontend/src/components/settings/AgentsSection.tsx:1179#isUsable]

The frontend persists the last server-confirmed setup status and uses it as the initial application state. This lets the dashboard render while `/api/setup/status` refreshes in the background. [src: file: frontend/src/lib/appBoot.ts:23-40#readCachedSetupStatus] [src: file: frontend/src/App.tsx:31-33#readCachedSetupStatus] [src: file: frontend/src/App.tsx:49-55#cacheSetupStatus]

Unsignalled GET requests share only in-flight work by default, so a real-time refresh after settlement always reaches the backend. A two-second post-resolution window is restricted to the explicit startup allowlist: server config, skills, agents, health, agent access and per-discussion native-agent mode. Mutations, API base changes and authorization changes invalidate all shared entries. [src: file: frontend/src/lib/api.ts:374-382#SHARED_GET_WINDOW_MS] [src: file: frontend/src/lib/api.ts:1007-1011#health] [src: file: frontend/src/lib/api.ts:386-390#clearSharedGets] [src: file: frontend/src/lib/api.ts:454-460#setApiBase] [src: file: frontend/src/lib/api.ts:427-436#setAuthToken]

Same-origin Artifact links to an address of the app (a legacy `#discussion-…` or `#page/…` hash included) are resolved to their canonical path and followed in the current tab, without reloading it; the router swaps to the standalone Artifact or lands on the discussion. See `docs/architecture/ui-structure.md` § Routing. [src: file: frontend/src/lib/live-page-sandbox.ts:909-923#internalKronnLinkPath] [src: file: frontend/src/lib/live-page-sandbox.ts:936-944#navigateInternal] [src: file: frontend/src/lib/live-page-navigation.ts:135-142#navigateAppTab]

The Vite development `/api` proxy uses a protocol-matched keep-alive agent. The production nginx gateway already proxies API requests upstream over HTTP/1.1. [src: file: frontend/vite.config.ts:12-14#backendAgent] [src: file: frontend/vite.config.ts:64-66#backendAgent@use] [src: file: .docker/nginx.conf:173-179#proxy_http_version]

Vite caches optimized dependencies in each checkout’s `frontend/.vite`. Worktrees can share `node_modules` without replacing the files used by a running server when it loads a module such as Mermaid. A server on another port than 5173 has its own folder below it, because Vite refuses a second server on the same one. Worker lanes can still supply their own `VITE_CACHE_DIR`. [src: file: frontend/vite.config.ts:18-21#cacheDir]
