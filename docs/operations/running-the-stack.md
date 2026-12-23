# Running the stack

Docker/WSL2 prerequisites and the `./kronn` lifecycle commands.

Moved out of `docs/AGENTS.md` (KT-191): needed when you actually run the
stack, not to start a task. Content verbatim.


- **Docker + Docker Compose** required for running the full stack.
- **Windows**: WSL2 is mandatory — Kronn mounts host binaries, Unix sockets, and Linux paths. Docker Desktop is not required; Docker Engine inside WSL works. Install WSL: `wsl --install`.
- Start: `./kronn start` or `make start` (pulls the published images of `VERSION` and runs all services, no compile; `make start-build` builds from source behind a memory check, see [install](../install.md#published-images-and-source-builds)).
- Start natively (no Docker): `./kronn start-dev` — one command, runs backend + Vite with hot-reload against the **host** CLIs (the macOS path, since Docker can't run Darwin binaries / read the Keychain). UI on **:5173** (the backend serves API-only on :3140 in native mode). Equivalent to `make dev-backend` + `make dev-frontend` in two terminals.
- Stop: `./kronn stop` or `make stop`.
- Restart: `./kronn restart`.
- Logs: `./kronn logs` or `make logs`.
- Dev backend only: `make dev-backend` (watchexec with auto-reload).
- Dev frontend only: `make dev-frontend` (Vite dev server on :5173).
- On native startup, the bell shows a background build while the previous
  backend serves the UI. An unchanged build clears the notice. A replacement
  reports a restart and confirms readiness after the health check. If the
  build fails or the disk guard blocks it, the previous backend keeps serving.
  The launcher shares a session-specific phase with Vite, so the bell can
  explain the transition even while the backend is offline.
  [src: file: scripts/dev-backend-supervisor.sh:140-175#dev_backend_build_phase]
- During native startup, a rebuilt backend can replace the previous binary
  before the first health check succeeds. The launcher gives the replacement
  a fresh readiness window once. This keeps compilation time from cutting
  short worktree recovery and MCP synchronization. A stuck restart still
  times out, and an exited watcher still ends the wait immediately.
  When several finished runs share a checkout, recovery remembers the decision
  to keep that checkout for this startup. Errors remain eligible for retry.
  [src: file: backend/src/main.rs:14-32#purge_unless_retained]
  [src: file: kronn:315-320#wait_for_process_http_ready]
  [src: file: lib/ui.sh:398-423#restarting]
- Native hot reload waits for the replacement backend with the same policy as
  initial startup: `KRONN_DEV_READY_ATTEMPTS` probes (default 300), separated by
  `KRONN_DEV_READY_INTERVAL` seconds (default 1). Each HTTP probe has a one-second
  timeout. Startup MCP synchronization runs before the HTTP listener opens, so
  a live replacement can take longer than 30 seconds to become ready. The
  supervisor distinguishes a readiness timeout from an actual process exit;
  even exit 0 before readiness is a failed reload. An intentional stop does not
  create a backend-failure marker.
  [src: file: scripts/dev-backend-supervisor.sh:111-118#backend_ready]
  [src: file: scripts/dev-backend-supervisor.sh:221-229#readiness_status]
  [src: file: lib/ui.sh:381-400#wait_for_process_http_ready]
  [src: file: backend/src/main.rs:413-419#prepare_plugins_in]
  [src: file: backend/src/main.rs:1081#TcpListener]
- The desktop app and native CLI share configuration, but the desktop's free
  listener port is process-local (`ServerConfig.runtime_port`, excluded from
  serialization). The persisted `server.port` remains the CLI preference;
  network responses and desktop contact invitations use `listening_port()`.
  Older desktop builds could save their temporary port and leave `start-dev`
  waiting on 3140 until its readiness timeout. With all Kronn instances stopped,
  back up `config.toml` and restore `server.port = 3140` for the standard dev
  launcher; preserve all other settings and encryption keys. Install a fixed
  desktop build before switching back to desktop mode.
  [src: file: backend/src/models/setup.rs:1002-1005#runtime_port]
  [src: file: backend/src/models/setup.rs:1321-1324#listening_port]
  [src: file: desktop/src-tauri/src/main.rs:585-590#configure_embedded_server]
- After changing Rust models with `#[derive(TS)]`: run `make typegen` to regenerate `frontend/src/types/generated.ts`.
- The project Docker tab reads the machine's hosts file to flag published
  domains that are missing or mapped away from loopback. `make start` snapshots
  `/etc/hosts` into the ignored `.docker/runtime/` directory before mounting it
  read-only; this avoids Docker Desktop and OrbStack substituting their VM's
  hosts file. Set `KRONN_HOSTS_FILE` before starting the stack if the source
  lives elsewhere. Native deployments read the platform default directly.
  Kronn never modifies the source file. The same tab
  exposes the latest 200 timestamped Compose log lines for running services;
  output is bounded server-side and can be refreshed or copied from the UI.
  Project cards and the "Docker running" project filter use one fleet-wide
  `docker ps` query keyed by Compose's `working_dir` label, rather than one
  Docker command per registered project.
- After `docker compose build`, always restart the gateway: `docker compose restart gateway` or `docker compose down && docker compose up -d`.
- **macOS Kiro login is opt-in (silent by default)**: `maybe_login_kiro` (`kronn`) says **nothing** about Kiro unless `KRONN_KIRO_LOGIN=1`, which makes it probe + run `make kiro-login`. Decision logic is the pure `kiro_startup_action(os, authenticated, available, opt_in)` in `lib/agents.sh` (tested in `tests/bats/agents.bats`). Non-macOS / no-opt-in both return `skip`. Kiro is no longer auto-installed at boot (see next bullet), so by default there's nothing to log into until the user installs it.
- **macOS: only mirror agents the user actually installed; never pick a host-mounted Darwin binary.** The container `PATH` includes the host's `~/.local/bin` (`/host-bin/local`), so `which` can resolve a macOS (Mach-O) `claude`/`codex`/… that can't exec in the Linux container (symptom: a version reading "Exec format error"). Invariants:
  1. `find_binary` (`backend/src/agents/mod.rs`) consults `should_skip_darwin_host_binary()` on **both** the `which` path and the dir-scan, so a Darwin binary is skipped in favour of the Linux copy / `npx` runtime. The guard applies **only inside a container**: a native macOS backend keeps a CLI found under `KRONN_HOST_BIN`, and in a container the `PATH` scan continues past a skipped host copy. See [Agent binary resolution](../gotchas/agent-binary-resolution.md). [src: file: backend/src/agents/mod.rs:163-172#should_skip_darwin_host_binary]
  2. `entrypoint.sh` mirrors a Linux copy **only** when `host_darwin_needs_linux_copy()` is true — i.e. the agent resolves exclusively under `/host-bin/*` (the user has it on their Mac). It does **not** install agents that are absent everywhere; the UI offers an explicit Install for those. This is why a Claude-only Mac shows Claude installed and everything else (incl. Kiro) as "Install".
  3. **`runtime_available` (npx) ≠ installed in the UI.** Both the Setup Wizard (`SetupWizard.tsx`) and Settings → Agents (`AgentsSection.tsx`) show the enable/disable toggle only for `installed` agents; npx-only agents get the Install button, the `npx` command Kronn would run with its measured version, and a fallback warning, never "Activé".
  When adding an npm agent, extend `MACOS_HOST_BIN_SKIP`, `entrypoint.sh`, and the npx case in `probe_runtime` — `cross_agent_macos_skip_covers_npm_agents` enforces the first and `tests/bats/entrypoint_macos_mirror.bats` enforces the second (an agent in the skip list with no mirror here is silently stuck on the npx fallback — how OpenCode was missed). The npx case is still unguarded.
- **Docker Desktop (macOS/Windows) hides the client IP behind a gateway.** It NATs every published-port request to a Docker network gateway whose range varies (e.g. `192.168.65.1`, `192.168.97.1`), so nginx's `X-Real-IP` names that gateway, not the browser. The local rule (`net_expose::caller_is_local`, KT-2332) therefore reads the publish: with the default loopback publish (`KRONN_BIND=127.0.0.1`) only this host reaches nginx, so any private or loopback `X-Real-IP` is the owner; with a wider publish a LAN peer arrives with the same gateway address, so only a loopback one is (and the backend refuses to start with that publish anyway, KT-1596). Auth is also off by default under Docker: `core::config::load` seeds `auth_enabled = core::env::auth_on_by_default()` (= `!is_docker()`) when it generates the token, and `auth_middleware` honours that switch (the token stays for opt-in multi-user). Do NOT widen the rule for a publish wider than loopback, nor let a non-local `X-Real-IP` fall back to the socket address (nginx's own): either lets a LAN peer skip auth (`tailscale_lan_and_public_are_not_local`, `in_docker_a_lan_peer_behind_the_gateway_is_not_local`).
- **RTK detection is host-aware too.** `rtk` is baked into the container image, but Kronn is a bridge — RTK must live on the **host** (where CLIs run) for `rtk gain` and the agent hooks to actually work. `core::rtk_detect::rtk_binary_available()` therefore checks `KRONN_HOST_BIN` under Docker (NOT the container's `/usr/local/bin/rtk`); native uses `which`. When RTK isn't on the host, the Settings RTK card shows its Install (curl) flow instead of "Activate". Same principle as agent detection.
- **npm `-g` installs go to `~/.local`, not `/usr/local`.** The container runs as non-root `kronn`, so the default root-owned global prefix fails with `EACCES`. `backend/Dockerfile` sets `ENV NPM_CONFIG_PREFIX=/home/kronn/.local` (already first on `PATH`); every `npm install -g <agent>` (the Install button via `install_agent`, the boot mirror in `entrypoint.sh`) lands in `/home/kronn/.local/bin`. Don't reintroduce a bare-`/usr/local` `npm install -g` or a per-call `--prefix` — the image-level env is the single source of truth. Note: `~/.local` is not volume-backed, so button-installed agents don't survive a container rebuild (Claude is re-mirrored at boot from the host install; others need re-install or a persistent volume).
- **The agent "Install" button is host-aware.** A Docker container can't install onto the host (read-only bin mount, no host-exec), so under Docker the Install button is **disabled** with a note pointing to the host-side `kronn` CLI. The frontend learns the deployment from **`/api/health`'s `in_docker`** (raw JSON → `core::env::is_docker()` → `KRONN_DATA_DIR`, Docker-only). It's threaded as the `inDocker` prop to `SetupWizard` + `AgentsSection` (default `false`). Desktop-only commands use the allowlisted `window.__TAURI__.core.invoke` bridge enabled by `withGlobalTauri`; this is runtime detection, never Docker detection. Platform intent: Tauri → install on host (native); Docker Linux/WSL → host install = Linux binary Kronn runs via the mount; Docker macOS → host Darwin binaries can't run in the Linux container, so the macOS path is the Tauri app.

---
