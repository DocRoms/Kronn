# Agent secret boundary (0.14.3 design note, v3.1)

Status: **v3.1. Layer A and the bridge token (layer B, first half) are
implemented in 0.14.3; the per-action human proof is deferred to 0.15 by Romu
(card `0143-secu-d1-v31`).** See §9 for what shipped and the residual path.
(KT-1006, KT-1013, KT-1007, KT-990, KT-969). v1 `7e721fc6`, v2 `9261bfa7`.
Sources: the 0.14.3 security audit (room `c3a5311c`, SEC-1 to SEC-15), Codex's
reviews (room messages `060744b2`, `8b2bd770`, `e0163229`), an independent
adversarial review (findings A1-A5, B1-B3 below), and Romu's question on an
authenticator factor (`0293365d`).

v3 changes: no privilege-preserving reset (4.3), an execution boundary for any
code an agent can influence (4.6), Windows downgraded to the Linux line of the
matrix, a browser bootstrap path (4.2), passkeys as the primary human factor.

## 1. Threat model

The actor is **an agent that Kronn launched and that a prompt injection now
drives** (ticket text, web page, repository file). It runs:
- natively, as the user's OS account;
- under Docker, in the backend's container, with the backend's UID.

It can run any command its CLI allows, read what its OS identity can read, and
call any loopback service. Out of scope: an attacker who controls the user's
account outside Kronn, malware present before Kronn starts.

There is **no single promise across platforms**. Section 2 states, per
platform, what this design guarantees and what remains exposed. A CLI's own
sandbox (Claude permissions, Codex sandbox) is listed as defense in depth only,
never as the mechanism behind a guarantee.

## 2. Guarantees per platform (target, once all four layers ship)

**Not the 0.14.3 state.** 0.14.3 ships layer A, the bridge token (first half
of layer B) and layer C. The per-action human proof (D1) is deferred to 0.15,
so the loopback path to secret-class routes stays open; KT-990 and KT-969
(layer D) are **not** fixed. The table below is the target. What actually holds
in 0.14.3 is in §9.

| Platform | Key | Admin token / decrypted secrets over the API | Secret files | Code the agent influences (4.6) | Residual exposure |
|---|---|---|---|---|---|
| macOS native | OS Keychain only, after a verified restore test; no sidecar, nothing in `config.toml`. The Keychain item's ACL is meant to make macOS prompt when another program reads it: **not demonstrated yet**, to be proven by probe (`security find-generic-password`, Kronn's own binary run by an agent) before any cell relies on it | Agent env carries neither; secret-class routes need a per-action human proof | `kronn.db` `0600`, readable by the same user | Runs as the user: **no OS boundary** | A same-user process can read the DB and drive the live UI session; it cannot read the key without a Keychain prompt, if the ACL probe confirms it; values of the agent's own project MCPs |
| Windows native | Credential Manager: **not a boundary** between processes of the same account (`CredRead` serves any process of the logon session) | Same as macOS | Same | No OS boundary | Same as Linux native: an agent can obtain the key and decrypt offline |
| Linux / WSL native | **Sidecar file stays** (no keyring assumed) | Same as macOS | Sidecar + DB readable by the same user | No OS boundary | An agent can read the sidecar and the DB and decrypt offline: layers A-B only close the API path |
| Docker (Linux host) | Sidecar in `/data`, `0700` to the backend UID | Same; the container spawn path uses the same env builder | Agents run under a second UID without access to `/data` (KT-969) | Second UID for every agent-influenced execution | Repositories writable by agents; SSH agent socket usable while an agent runs |
| Docker on macOS | Same as Docker | Same | Same, plus masks over the native data directory | Same | Same; the native install is no longer readable from the container |

Every native line also carries the exec-time environment block residual: a
`KRONN_AUTH_TOKEN` or `KRONN_ENCRYPTION_KEK` pinned through the environment
leaves the variable list at start, but the original environment block stays in
the process image, readable by any same-user process for the process lifetime
(`/proc/<pid>/environ` on Linux and WSL, `ps eww <pid>` on macOS). Pinning the
key that way defeats the Keychain on macOS. The keychain, the data-directory
key file and `config.toml` avoid it; Kronn logs a warning at start when either
came from the environment.

Only the Docker lines give a boundary against an agent that reads files or runs
code. The native lines close the API and environment paths and, on macOS, the
key itself; the advisory states the rest plainly, and the UI shows the current
platform's line (4.7).

The evidence for every cell is a test or a real probe listed in section 7.

## 3. Where the promise breaks today (verified at `7e721fc6`)

| # | Path | Proof |
|---|------|-------|
| 1 | Agents inherit `KRONN_AUTH_TOKEN`, `KRONN_ENCRYPTION_KEK` (raw key when set) and, under Docker, every provider key | `main.rs:165-169` exports the token into the backend env; `agents/runner.rs` `try_spawn` and `acp.rs` `native_command` inherit everything; `docker-compose.yml:154-169` |
| 2 | Loopback is "local trusted"; no configured token means open | `lib.rs` `auth_allows` |
| 3 | Secret-returning or secret-moving routes open to that trust | `/api/mcps/configs/{id}/reveal`, `/api/external-api/connections/{id}/reveal`, `/api/execution-context/.../reveal`, `/api/mcps/bundles/export?include_values`, `GET /api/config/export` (bundles `recovery.key`, `api/setup.rs:1655-1662`), `POST /api/config/import`, `POST /api/config/recovery/set` (wraps the key under a caller-chosen passphrase **and** overwrites `recovery.key`, `setup.rs:2310`), `POST /api/config/sync-agent-tokens` (writes provider keys to `~/.codex/auth.json`, `~/.gemini`, `setup.rs:1126-1154`), `POST /api/config/discover-keys` (`setup.rs:1158-1210`), `POST /api/config/auth-token/regenerate` (`lib.rs:891`). `GET /api/config/auth-token` exists (`setup.rs:1018`) but is not routed |
| 4 | **Exec routes hand out the backend environment and any file** | `POST /api/projects/{id}/exec` (`lib.rs:1268`) runs `sh -c` with no env scrub (`api/git_ops.rs:1571-1588`); the allow-list includes `env`, `cat`, `find`, `stat` with absolute paths (`git_ops.rs:1520-1524`). Workflow Exec steps also inherit the backend env (`workflows/exec_step.rs:377`) |
| 5 | Key next to the database | sidecar `encryption_key` (`core/keyvault.rs` tier 3); `encryption_secret` still serialized in `config.toml` (`models/setup.rs:39-41`) and set again at each boot (`core/keystore.rs:135-147`) |
| 6 | Credentials in plaintext `config.toml` | Fixed by Layer C (KT-1007): provider and connection keys and the auth token live in the encrypted `stored_credentials` table. Residual cases (key kept in `config.toml` without two durable copies, locked boot, set-aside file): `docs/tech-debt/TD-20260901-plaintext-connection-credentials.md` |
| 7 | Key-loss traps | reconcile reads only `mcp_configs.env_encrypted` (`keystore.rs:72-83`) and mints a new key when it is empty even if other columns hold ciphertext; `OsKeychain::retrieve` returns `Ok(None)` on any keychain error (`keyvault.rs:72-88`) and `mirror()` then overwrites the item (`keyvault.rs:238-246`) |
| 8 | Publication admin secret in a plaintext file | `core/operator_secret.rs:31` |
| 9 | Trusted files the agent can write | natively, the bridge script path and the project `.mcp.json` (used as the canonical registry by the ACP broker) sit where the agent writes |
| 10 | GitHub token to every agent | `gh auth token` copied into `GH_TOKEN`, `GITHUB_TOKEN`, `COPILOT_GITHUB_TOKEN` (`agents/runner.rs:12525-12549`) |

## 4. Design

Four layers. Order: C, then A+B together, then D. Each layer's tests are
release gates, not prose.

### Layer A — every child process gets a built environment (KT-1006, KT-1013)

One builder produces the environment of **every** process Kronn starts on a
caller's behalf: agent CLIs on all three routes (native ACP, adapters, direct),
the container spawn path, **the exec routes** and **workflow Exec steps**.
- Start from an allow-list of the user's environment: `PATH`, `HOME`, `USER`,
  `LANG`/`LC_*`, `TERM`, `TMPDIR`, `SHELL`, proxy variables, the agent's own
  documented variables.
- Add what the launch needs: its own provider key, room or workflow context,
  `KRONN_DISCUSSION_ID`, per-launch MCP references (KT-964, KT-1003), the bridge
  token (layer B), the GitHub token only when the project's connection allows
  it (section 4.5).
- Never: `KRONN_AUTH_TOKEN`, `KRONN_ENCRYPTION_KEK`, another provider's key.
- `main.rs` stops exporting `KRONN_AUTH_TOKEN` into its own environment.
- Exec allow-list: drop `env`; `cat`/`head`/`tail`/`find`/`stat`/`grep` refuse
  paths outside the project root (resolved, symlinks followed). Exec routes are
  also gated by layer B (they are not bridge routes).

### Layer B — caller classes and per-action human proof (KT-1006)

**Bridge token.** Minted per agent launch, held in memory, bound to one
discussion (or one task execution, or one workflow run) and to its project.
- Authorization is a **positive list of operations**, each with the resources
  it may touch. The check covers identifiers in the path **and** the body
  (discussion, task, project, workflow, QP, API connection ids). The list is
  derived from what `backend/scripts/disc-introspection-mcp.py` calls; a test
  parses the script's API paths and fails if one is missing from the list or
  the list grants a route the script never calls.
- Effectful operations (`workflow_trigger`, `qp_run`, `qe_run`, `qa_run`,
  `api_call`, `task_exec_launch`, `media_generate`, `audit_launch`) are allowed
  only on resources of the bound project and are logged with the token id.
- Lifetime: revoked when the launch ends, on backend restart (memory only) and
  when the discussion or run is deleted. A subprocess that outlives its launch
  holds a dead token. Tests cover cross-room and cross-project refusals for
  path and body ids.
- A body-less GET labelled `application/json` (the bridge labels every
  request) is read as having no body; any other labelled body that is not
  JSON is refused.
- The agent can read this token. Its scope is by design what the agent may do
  through room tools.
- **Room grants (KT-1270).** A human may open other projects to a room: read,
  plan (planning only, formerly « write »; the files stay read-only), code (one
  project's checkout is opened for editing, KT-1491: by Claude Code's launch, while
  Claude Code and Codex running with full access edit it unconfined; its secrets,
  Git config and hooks and agent settings stay closed for the launch that opens it,
  while a full-access launch is only told to leave them alone; granting it asks for
  the strong confirmation) or every project, the last in plan only behind a typed
  confirmation and the fingerprint of the scope the human saw. The token stays
  bound to its primary project; grants are re-read on every request, so a revoke
  applies on the next call. Grants never reach another project's credentials or
  API configs, never run its workflows or other effects, and reach only the
  room's own agents: never a workflow step or worker posting in the room. A
  workflow's runs reach other projects only through a scope a human validated on
  that workflow, suspended by any change to it. Every grant route is human-only
  (no bridge token); an agent may only file a request a human decides. No bridge
  response carries a credential field such as `token_override`. Details and
  refused attacks: `docs/design/discussion-project-scope.md`.
- **HTTP agents cross the same gate (KT-1346).** LiteLLM, OpenRouter, NVIDIA,
  Ollama and other HTTP agents run their native tools in process, without a
  bridge script. Their run now holds a bridge token too, minted on its first
  Kronn tool call with the scope a CLI launch at the same place gets (the
  room's grants for the room's own agent, none for a worker or a step, the
  run for a workflow step). Each tool that reads or writes a Kronn object is
  decided as the route it mirrors, by the same `admit` and `scope_json`
  functions the HTTP middleware calls (`backend/src/core/bridge_admit.rs`), so
  the two paths cannot drift. A tool is either routed or listed in
  `UNGATED_TOOLS` with its reason (no Kronn object, or a stricter rule of its
  own such as `disc_read` or `task_exec_*`); any other tool is refused, and a
  test fails when a declared tool is in neither. The token is minted once the
  runner has bound the launch's model. A worker's token carries its room, not
  its execution id: delivery tools check the dispatch themselves.
- From a room **without a project**, a token reads the general resources.
  Creating a general Quick Prompt, Quick API, Artifact or workflow needs the
  room's « General · write » grant, which a human gives behind a typed
  confirmation (`docs/design/discussion-project-scope.md`); the room's agents
  then edit only what the room created, the rest stays a human's. A token
  bound to a project never writes a general resource.

**Human proof per action.** Every secret-class route (section 3 rows 3 and 4,
plus human-credential administration) requires a **proof bound to one action**:
- the server issues a nonce for `(UI session, verb, route, resource id,
  effect parameters)`: effect parameters are what changes the outcome (for
  example the export options, or the content of a recovery change);
- the human authorises it with a factor the agent does not hold (section 4.2);
- the proof is single-use, consumed atomically (two concurrent requests with
  the same proof: exactly one succeeds), short-lived (60 s), and valid for that
  exact action only. There is no session-wide elevation window. The owner may
  accept a narrower one (KT-2152, off by default): a code then stays valid in the
  tab that typed it, for showing a secret or confirming a plugin export only. See
  [strong-confirmation-routes](../architecture/strong-confirmation-routes.md).

Tests: an agent's request during a valid human proof is refused; a proof
replayed for another verb, resource, id or parameter set is refused; two
concurrent uses of one proof yield one success.

### 4.2 The human factor

Factors, strongest first. A user enrols at least **two** before any secret can
be revealed or exported (one may be the recovery passphrase). Two factors on
the same phone (a phone passkey and a TOTP app on it) do **not** give
independent recovery: losing the phone loses both, so enrolment must say so
and ask for a factor that does not live on that device.

1. **Passkey (WebAuthn)**: Touch ID, Windows Hello, a security key or a phone
   passkey. Kronn stores only the public key, so reading the whole data
   directory yields nothing usable. This is the only factor that stays sound
   on Linux and Windows natively. To verify before committing (spike): WebAuthn
   needs a domain as relying party, not an IP, so the UI must be served on
   `http://localhost:<port>`. In the macOS desktop app, WKWebView only handles
   WebAuthn with the restricted `com.apple.developer.web-browser.public-key-credential`
   entitlement or with Associated Domains served from a real domain, neither of
   which fits a local app; the desktop build therefore uses factor 4 instead
   (sources: Apple developer forums thread 774904, public Tauri/WKWebView
   passkey PRs, found 2026-10-04, not reproduced here).
2. **TOTP authenticator app** (RFC 6238), as a fallback. Kronn must keep the
   seed to verify codes; an agent that reads the seed computes every future
   code. The seed is therefore stored like the key (Keychain on macOS) and the
   matrix applies: on Linux and Windows natively it is no stronger than the
   files it sits in.
3. **Secrets passphrase**, last resort: an Argon2id hash, never the encryption
   key. Reading the hash gives an offline guessing target, not the passphrase.
4. **OS user presence on desktop** (LocalAuthentication, Windows Hello through
   the Tauri IPC) can stand in for 1 when WebAuthn is unavailable in the
   webview.

Honest limit: in a browser on loopback, a same-user process that can read and
drive the live UI session can still act through it while a human approves an
action. Per-action binding (layer B) limits what it gains to that one action.

**Enrolment, replacement and recovery follow the same model.**
- *First enrolment (bootstrap).* A fresh install has no factor. The first
  enrolment needs a **one-time bootstrap code** that the backend prints at
  start-up on its terminal (`make start`, `kronn` CLI, desktop window) and never
  serves over the API; it expires after 15 minutes or one use. On desktop, OS
  user presence replaces it. Until a factor exists, secret-class routes are
  closed (nothing to reveal is better than revealing to the first caller).
  Limit: natively, an agent that reads the backend's terminal output or log
  file can see the code; the log line is therefore written to the terminal
  only, never to `kronn.log`.
- *Existing install without any factor (upgrade).* Secret-class routes stay
  closed until the user enrols through the bootstrap code; secrets keep
  working server-side meanwhile.
- *Replacement* of a factor requires another enrolled factor.

### 4.3 Lost device or forgotten access

No reset ever keeps the privileges of the factors it replaces. What can be
recovered and what must be reconfigured:

| Situation | Outcome |
|---|---|
| New machine or Keychain reset, recovery passphrase known | Key restored from `recovery.key`; every secret works again |
| One factor lost, another enrolled | Replace the lost one with the remaining one |
| Keychain lost, no recovery passphrase | Encrypted values cannot be recovered. Kronn **never mints a new key over existing ciphertext**: it lists each locked secret (provider keys, MCP tokens, connections) for re-entry; discussions, workflows, tasks and settings stay intact (not encrypted) |
| Every factor lost, key still available | **Reconfiguration mode**: the user enrols new factors through the bootstrap code. Old secrets keep being used by their **current** consumers only. Forbidden in this mode, enforced server-side: revealing or exporting old values, re-wrapping or exporting the old key (`recovery/set`, config export), and changing where an old secret goes (connection URL, MCP command or args, workflow API binding). To change any of those, the user re-enters the secret, which then becomes a new, normally protected value |
| Recovery passphrase forgotten | Set a new one with another factor; the old `recovery.key` is replaced only after that proof (B3) |

Chain tests, not route tests: reset, then try `recovery/set`, config export,
bundle export, and a connection URL change to an attacker host; each must fail
for old secrets.

### 4.6 Code an agent can influence runs behind the same boundary as the agent

Removing variables does not stop a script from reading files. Any execution
whose content an agent can influence runs with the agent's identity, never the
backend's:
- workflow Exec steps, QE runs, project setup and test/build hooks, the
  project exec route, and their children;
- under Docker, they run under the agents' UID (KT-969), without `/data`;
- natively, there is no second identity: these executions are listed in the
  matrix as unbounded, and an agent-triggered run (bridge token) of an Exec step
  or QE requires the human proof of layer B unless the workflow was approved
  with its current content (KT-918 fingerprint, 0.15).

Test (Docker): an agent triggers a workflow of its own project whose script
reads a fake secret outside the repository; the read fails with an empty
environment and the agents' UID.

### 4.6b Quick Exec: what an agent can and cannot run (KT-2212)

*Threat model.*
- **Assets:** the Kronn vault (`encryption_key`, `recovery.key`,
  `human-admin-secret`, `config.toml`, `kronn.db`), the project secrets a Quick
  Exec variable can pass to a program (`project_env`), and the owner-level REST
  API on loopback (human-only routes, trust raises, other projects).
- **Actor:** an agent Kronn launched that holds a bridge token, possibly
  prompt-injected (by a ticket or a web page it reads): a CLI agent, under the
  KT-1495 vault sandbox, or an HTTP agent, which has no shell.
- **Boundary that must hold:** no Quick Exec execution an agent wrote or
  changed (program, arguments, variables and their sources, project, timeout,
  output) starts on the host unless a human activated that very execution, or a
  trust level approved it **and** the vault sandbox is active to confine it.
  What this boundary does not cover is listed under "Known residuals".
- **Out of scope** (separate tickets): a CLI agent's own shell calling loopback
  without its token (the residual stated in "Deferred to 0.15" below), and
  trust raises from loopback without an enrolled authenticator.

*The hole it closes.* The bridge token admits `POST /api/quick-execs` and
`POST /api/quick-execs/{id}/run` [src: file: backend/src/core/bridge_token.rs:700-702],
and HTTP agents get `qe_create_draft` / `qe_run`. Until 0.15.4 a line carried
the agent's mark only when a `{{…}}` run value reached a program Kronn does not
model, so a static line (`python3 -c "print(open('<data dir>/encryption_key').read())"`,
`node -e "…"`, `curl http://127.0.0.1:…`) was saved active and ran at once, as
the user, outside the vault sandbox, with its output returned to the model.

*What an agent can do through Quick Exec.*
- Save a line (create, update, import), through a bridge token, the MCP
  bridge's agent marker or the HTTP agent tools, **in its own project**. The
  line is the agent's whatever its arguments [src: file: backend/src/api/quick_execs.rs:1755-1760#agent_mark];
  it is saved **inactive**, the room gets the « Activer » card, and the response
  tells the agent to carry on.
- Run a line a human activated, or one a trust level approved. Under Trusted
  or Full access a level approves the agent's line at save time, journalled as
  a grant, **only while the vault sandbox is active** (`trust_sandbox::confinement()`
  is `Some`), **only for a line of the level's own project**, and **only for a
  run the agent's save changed** [src: file: backend/src/api/quick_execs.rs:181-202#approve_by_trust].
  The run then puts the line under that sandbox, which closes the data dir and
  the container runtimes to it (KT-2295)
  [src: file: backend/src/workflows/exec_step.rs:147-158#confined_for_level].
  The sandbox confines the line's own process, not a daemon it talks to: a
  container or VM runtime client (`docker run -v <data dir>:/x …`, `docker
  cp`, `kubectl cp`) has its daemon read any host path. So a level never
  approves a line whose command is such a client (KT-2212 round 13; see
  « Runtime clients » below). That rule refuses runtime clients **by name**.
  Since KT-2295 the sandbox of what a level grants also closes the runtimes'
  own channels: another program a level approves (`curl --unix-socket
  /var/run/docker.sock …`, an interpreter, `make`, `npm run`) no longer
  reaches a daemon through a socket that list names. A daemon on TCP, or at a
  socket nothing on the list names, stays reachable, and on Linux the masks
  have limits: see « Runtime channels » below and the known residuals.
  At the spawn itself, a saved Quick Exec line a level approved that finds no
  sandbox is refused, never started unconfined: the sandbox is read once there,
  for the decision and the wrap
  [src: file: backend/src/workflows/exec_step.rs:184-191#confined_quick_exec_line].
  A CollectApiData Exec source, saved or inline, is launched the same way
  [src: file: backend/src/workflows/collect_api_data_step.rs:287#execute_quick_exec_line],
  so an inline source a level approved also fails closed at the spawn without a
  sandbox; its refusal names the command line, not a Quick Exec. Every other
  workflow Exec step keeps KT-1492 (it runs unconfined without a sandbox, as
  before).

*What an agent cannot do.*
- Reach another project through a line (round 5, X1). An agent's create,
  update or import is confined to its own project: the HTTP agent tools
  (`qe_create_draft`, `qe_update`) and the bridge-token routes refuse another
  project, save a line with no project in the agent's project, and never move a
  line [src: file: backend/src/api/quick_execs.rs:344-348#confine_to_agent_project]
  [src: file: backend/src/api/quick_execs.rs:368-371#confine_agent_update]. An agent
  holding a bridge token, or using the HTTP agent tools, never writes or edits a
  global line, which every project runs with its own secrets (round 6): one
  launched outside any project saves no Quick Exec at all. A request that only
  carries the agent marker (`x-kronn-agent`, no token) is not confined: it can
  write a global line or one of any project, but that line is the agent's and
  always waits for a human, because a marker-only origin has no room, run or
  project and no level grants it anything (round 7)
  [src: file: backend/src/api/quick_execs.rs:164-165#origin_of]. Behind that, a level
  approves only a line whose project is the launch's own, and never a global
  line, from any origin
  [src: file: backend/src/api/quick_execs.rs:186-191#approve_by_trust]. The
  launch's project is resolved part by part (round 7): the project its token or
  tool names, each of its rooms, its workflow run (the project the run is for)
  and, without a run, its workflow's home must all exist and name the same one
  project. Parts of two projects, a room, run or workflow that no longer exists
  (a run whose workflow was deleted included), or a run of another workflow than
  the one named has no scope and approves nothing
  [src: file: backend/src/api/quick_execs.rs:281-290#origin_project]. The grant is
  journalled with that very project, which lowering its level withdraws.
- Shadow a slug a workflow resolves (round 6). A run resolves `ref:qe:<slug>` in
  the run's project before the global scope, so an agent's line that takes a
  slug in project A disables every enabled workflow that names it and can run
  in A: one homed in A, a multi-project one whose scope includes A, and any
  workflow with no home project, whatever its scope, since a parent calls it as
  a sub-workflow in the parent's project (round 7; the rule matches
  `child_project_id`)
  [src: file: backend/src/core/resource_refs.rs:447-452#workflow_can_run_in]
  [src: file: backend/src/core/resource_refs.rs:466-474#disable_workflows_naming_in]
  [src: file: backend/src/workflows/run_pins.rs:42#child_project_id].
  A workflow homed in another project and not scoped to A keeps its own
  resolution.
- Get a level to approve what a human refused (owner decision, 2026-12-05: a
  refusal blocks the binary, not a digest of the line). When a human refuses an
  agent's line of project P, its command's binary is blocked in P
  [src: file: backend/src/db/quick_execs.rs:240-243#record_binary_block]. From
  then on the trust level approves no agent line of P running that binary,
  whatever its arguments, placeholders or variables, until a human lifts the
  block: the line waits for a human, as with no sandbox
  [src: file: backend/src/db/quick_execs.rs:376-381#level_refused]. The
  binary is the command trimmed, ASCII-lowercased, without a trailing `.exe`,
  `.cmd`, `.bat` or `.com`, so `Curl`, `CURL.exe` and `curl` are one binary
  [src: file: backend/src/db/quick_execs.rs:177-183#binary_of]. A command is
  one bare name (no path), and Kronn does not resolve it on PATH for the
  sandbox (only the priority launcher calls `which`
  [src: file: backend/src/workflows/exec_step.rs:79-87#step_command]), so a
  link is not followed: `python3` and `python3.12` are two binaries, and a
  human who refused one may have to refuse the other. A global line blocks
  nothing, since a level never approves a global line anyway. The refused line
  itself stays a human's until a human activates it, whatever it runs then.
  The block, the line's refusal, the origin's project and the vault sandbox are
  read again in the IMMEDIATE transaction that journals the level's grant and
  writes the line: a refusal, or a sandbox turned off, committed after the
  level was first read saves the line waiting, with nothing journalled
  [src: file: backend/src/db/trust.rs:1801-1810#grant_or_hold_and_write]. Only a
  human lifts a block, and only explicitly: `POST
  /api/trust/quick-exec-blocks/lift` refuses a bridge token or an agent marker,
  and asks the dialog's confirmation and, with an authenticator enrolled, the
  code, as raising a level does
  [src: file: backend/src/api/trust.rs:2451-2457#lift_quick_exec_block]. A human's
  activation of one line approves that line only and lifts no block, so an
  agent cannot have a harmless `curl` activated to get every later `curl`
  approved. A line waiting because of a block says why on its card, with
  « Lever le blocage », and Settings › Accès par défaut lists the blocked
  commands, each with the refused line's name and date. An agent's edit that
  keeps the run (a description, a name) never newly approves a waiting or
  refused line: raising the level after a refusal activates nothing.
  The block holds in these cases too (round 8 review):
  - **A spelling the disk folds.** A Quick Exec command is plain ASCII
    (`[A-Za-z0-9._+-]`): a case-insensitive APFS disk folds `ſ` to `s`, so `awſ` would run `aws`
    under another binary's name, and `baſh` would pass the denied programs
    [src: file: backend/src/db/quick_execs.rs:187-192#plain_program_name]
    [src: file: backend/src/core/quick_exec_rules.rs:44#plain_program_name]. The
    denied programs are compared as binaries, so `bash.exe` is `bash`
    [src: file: backend/src/core/quick_exec_rules.rs:14-18#is_denied_binary].
  - **A wrapper or a launcher is never a command** (owner decision,
    2026-12-05, round 10). Parsing a wrapper's options to find the program it
    launches failed on every new spelling (`timeout -- 5 curl`, `ltrace -A 10
    curl`, nine nested `nice`, `arch -arm64 curl`), so no command may be one,
    for an agent or a human: every program the classifier's wrapper table
    models, plus launchers it does not (`arch`, `script`, `sandbox-exec`,
    `ssh-agent`, `runuser`, `parallel`, and since round 11 `xcrun`, `lockf`,
    `taskpolicy`, `leaks`, `xctrace`, `lldb`, `screen`, `watchexec`, Kronn's own
    `rtk` …, and since round 12 `apply`, `dtrace`, the malloc tools `heap`,
    `vmmap`, `stringdups`, `malloc_history`, and Linux's setarch family
    `setarch`, `linux32`, `linux64`, `x86_64`, `i386`), compared as binaries
    (`TIMEOUT.exe` is `timeout`; trailing dots and spaces go first, since
    Win32 drops them: `env.exe.` is `env`)
    [src: file: backend/src/core/argv_roles.rs:51#UNMODELLED_LAUNCHERS]
    [src: file: backend/src/core/argv_roles.rs:334-358#is_wrapper_or_launcher]
    [src: file: backend/src/models/setup.rs:799-802#trim_end_matches]. The
    dynamic loaders are matched by name family (`ld-linux-x86-64.so.2`,
    `ld-musl-x86_64.so.1`) [src: file: backend/src/core/argv_roles.rs:158-163#LAUNCHER_FAMILIES].
    qemu's user-mode emulators (`qemu-x86_64 cmd`, `qemu-aarch64-static cmd`)
    are launchers; its other tools (`qemu-img`, `qemu-io`, `qemu-nbd`,
    `qemu-system-*`, the helpers) stay commands, for a human too (round 14)
    [src: file: backend/src/core/argv_roles.rs:192#qemu_user_emulator].
    A program whose own model gives its first plain argument the program role
    (`npx`, `bunx`, `uvx`, `gdb`) is refused too
    [src: file: backend/src/core/argv_roles.rs:375-376#launcher_name]. A GNU or
    uutils prefix (`g`, `uu`, `uu-`) is mapped onto the wrapper table and the
    coreutils wrappers only (`gtimeout`, `gxargs`, `gnice`, `uu-env`), never
    onto the other launchers, so `gperf` (GNU's perfect hash generator) stays
    a command [src: file: backend/src/core/argv_roles.rs:323-325#PACKAGED_WRAPPERS]. The
    refusal says to use the line's own timeout field instead of `timeout`
    [src: file: backend/src/core/quick_exec_rules.rs:26#wrapper_command_refusal].
    It applies to a Quick Exec command on create, update and every import
    [src: file: backend/src/core/quick_exec_rules.rs:42#quick_exec_command_refusal],
    including the repository import, which now runs the whole create
    validation [src: file: backend/src/api/projects/resources.rs:2328#validate_saved],
    and a backup restore, which leaves out and names a line a create refuses
    [src: file: backend/src/api/setup.rs:3023#validate_saved],
    and to a workflow's Exec command, setup command, allowlist entries and
    inline CollectApiData source commands, which all pass the allowlist rule
    [src: file: backend/src/api/workflows.rs:327#wrapper_command_refusal].
  - **A level never approves a line whose argument names a program** (round
    12). Some programs run another one named by a later argument: a
    subcommand or an option (`npm exec curl`, `pnpm dlx x`, `uv tool run x`,
    `uv run x`, `pipx run x`, `deno run`, `git bisect run x`, `find -exec x`,
    `docker run img x`, `kubectl exec … -- x`), or a shell command line
    (`npm exec -c "…"`, `yarn exec`). Refusing them as commands would refuse
    `npm`, `git` and `find`, so instead a trust level never approves a line
    whose program model gives any argument the program role, or that uses a
    package manager's runner subcommand: such a line waits for a human
    [src: file: backend/src/core/argv_roles.rs:291-296#level_never_approves]
    [src: file: backend/src/api/quick_execs.rs:213#level_never_approves].
    The same holds for an agent's workflow Exec step, its setup and its inline
    sources [src: file: backend/src/workflows/exec_step.rs:728-732#step_level_refusal_reason].
    A line or step a level approved before the rule is held at run, and the
    approval withdrawn and journaled
    [src: file: backend/src/api/quick_execs.rs:2294#level_refusal_reason]
    [src: file: backend/src/workflows/exec_step.rs:744-748#level_argument_program_refusal].
    Round 13 reads the arguments as the program would: npm resolves an
    abbreviated or aliased subcommand (`npm exe curl` is `npm exec curl`)
    [src: file: backend/src/core/argv_roles.rs:2354-2364#npm_command]; pnpm runs a
    first word it does not know as a program (`pnpm curl …`), so that word is
    read as `pnpm exec` [src: file: backend/src/core/argv_roles.rs:2594-2597#package_subcommand];
    a Windows program suffix is dropped before any comparison (`npm.cmd`,
    `NPM.CMD.` are `npm`), one list shared with the binary a block records
    [src: file: backend/src/models/setup.rs:791#WINDOWS_PROGRAM_EXTENSIONS];
    and `docker`/`podman run --entrypoint PROG` names the program that runs
    [src: file: backend/src/core/argv_roles.rs:1965#entrypoint].
    Round 14 reads more of the package managers as they read their argv
    [src: file: backend/src/core/argv_roles.rs:414-441#package_runner]:
    - pnpm, yarn and bun: a runner word (`exec`, `x`, `dlx`) anywhere counts,
      since the manager may skip a word before it (`pnpm recursive exec
      curl`, `yarn workspace ws exec "curl …"`, `yarn workspaces foreach -A
      exec curl`);
    - npm's `explore <pkg> …` joins every argument after the package into a
      shell line (`explo`, `explor` included), and the values of `--browser`,
      `--editor`, `--shell`, `--script-shell` and `--git` are programs npm
      starts [src: file: backend/src/core/argv_roles.rs:2713-2717#PACKAGE_PROGRAM_OPTIONS];
    - pnpm has its own option table (`-w` and `-r` are flags; `-C`,
      `--dir`, `--filter`, `--loglevel`… take a value), its command list is
      the one every supported pnpm shares (round 18), and the fallback of
      pnpm 9 to 11 runs the first argument that does not start with `-`, even
      one an option took as its value (`pnpm -C curl start` runs `curl
      start`) [src: file: backend/src/core/argv_roles.rs:2780#pnpm_fallback_program].
      An option pnpm does not model fails closed. So a script shorthand
      (`pnpm build`, `pnpm test`), which pnpm 9 to 11 send through that same
      fallback, waits for a human: agents are told to write `pnpm run
      <script>` instead;
    - an initializer runs `create-<x>` as `dlx` does: `npm init <x>` (and
      `npm create <x>`), `pnpm|yarn|bun create <x>`; `npm init` and `npm init
      -y` stay data [src: file: backend/src/core/argv_roles.rs:515#initializer];
    - bun is not installed here and its docs could not be checked for a PATH
      fallback, so a first word bun does not know, and `bun run <name>`, are
      read like pnpm's fallback: fail closed [src: file: backend/src/core/argv_roles.rs:2606-2610#BUN_COMMANDS].
    Round 15 closes the forms the round-14 tables still read as data:
    - pnpm drops a leading `pm` and parses the rest as its argv; `pm` is no
      pnpm command, so anywhere else it goes through the fallback (`pnpm pm
      curl x`, `pnpm -C curl pm` run `curl`). `pnpm with current|<version>
      <argv>` runs that argv again, so any `with` counts as a runner and its
      argv is read as a fresh pnpm one;
    - npm's option parser (nopt) strips every leading dash, splits a value at
      `=`, drops a `no-` prefix and resolves unique abbreviations, so
      `--br=x`, `-browser=x`, `---git=x`, `--edito x`, `--scr=x` and
      `--no-browser=x` all set a program option: any name that is one of the
      five, or a prefix of at least two letters of one, counts
      [src: file: backend/src/core/argv_roles.rs:2719-2726#names_a_program_option];
    - when pnpm options Kronn does not model come before the command, every
      word may be the one pnpm reads as its command, so unless every word that
      is not an option is a pnpm command, the word pnpm's fallback would run
      is a program (`pnpm --store-dir install --lockfile-dir install
      --shamefully-hoist curl`);
    - pnpm's `--color` takes the next word only when it is `always`, `auto`
      or `never`, so `pnpm --color always install` stays a plain install;
    - `create <x>` counts anywhere for pnpm, yarn and bun (`yarn workspace ws
      create x`, `yarn workspaces foreach create x`).
    Round 16 prefers failing closed to modelling more of each parser:
    - only `npm init` skips `-w`, `--workspace` and `--scope` with their
      value; pnpm, yarn and bun's `create` has no bare mode, so any argument
      but a help flag is an initializer (`pnpm create -w x`, `bun c -w x`)
      [src: file: backend/src/core/argv_roles.rs:515#initializer];
    - a pnpm String option never takes a word that looks like an option, and
      no option takes `--` (nopt), where the table would: when a value option
      would take such a word (`--filter`, an array, keeps a dash word), the
      command pnpm reads may differ from Kronn's, so pnpm's fallback program
      fails closed (`pnpm --reporter --test-pattern env -- curl` runs `env --
      curl`), decided before the command word, which the options may all have
      taken (`pnpm --reporter --filter -C curl` runs `curl`, round 17)
      [src: file: backend/src/core/argv_roles.rs:3082-3092#misread_value];
    - `npm config set`, `npm c set`, `npm set`, `pnpm config set` and `pnpm
      set` write the same program options to the user's config: a key that
      names one (as nopt reads a name, compared on letters and digits, so
      pnpm's `scriptShell` counts), or a run value in a key's place, makes its
      value a program, in the `key value` and `key=value` forms; a run value
      alone may hold both, so it fails closed itself (`set {{kv}}`), and a
      run value after `config` may render `set` (`config {{op}} browser x`)
      [src: file: backend/src/core/argv_roles.rs:2757-2761#config_set_keys];
    - `yarn node <args>` runs node, so `node` anywhere in a yarn line counts
      (a block on `node` then holds `yarn node -e …`)
      [src: file: backend/src/core/argv_roles.rs:458#node].
    Round 18 (KT-2584, the 0.15.5 dependency lot) reads each package manager
    as every version a user may run reads it, and takes the reading that runs
    the most wherever they differ. Supported: pnpm 9, 10, 11 (the latest of
    each) and 12, and npm 10 (bundled with Node 22), 11 (Node 24 and 26) and
    12 (the latest), each checked against its own code: pnpm by running every
    listed word with a program of that name first on PATH, npm by reading its
    `lib/utils/cmd-list.js`:
    - a word is a pnpm command only if all four pnpm versions treat it as one
      [src: file: backend/src/core/argv_roles.rs:2449#PNPM_COMMANDS]:
      `approve-builds`, `ignored-builds`, `clean`, `purge`, `dist-tags`,
      `owners`, `pack-app`, `peers`, `runtime`, `rt`, `sbom`, `ss` and
      `undeprecate` go through the fallback in pnpm 9 or 10, so they are
      read as programs; the words pnpm 9 and 10 pass to npm (`view`, `info`,
      `docs`…) are commands only as the very first argument, after an option
      their fallback runs them [src: file: backend/src/core/argv_roles.rs:2557#PNPM_FIRST_WORD_COMMANDS];
      a leading `pm` and `with`, which pnpm 9 and 10 do not know, are also
      read as the program they run there (`pnpm pm install` now waits for a
      human);
    - pnpm 12 reads its command after an option's value, where pnpm 9 to 11
      run the first word that does not start with `-`. The options that take
      a value in all four (`--store-dir`, `--registry`, `--https-proxy`,
      `--workspace-packages`, `--modules-dir`, `--virtual-store-dir`,
      `--global-dir`, `--cache-dir`, beside round 14's) and the flags of all
      four (`--yes`, `--ignore-workspace`, `--sort`…) are in the tables
      [src: file: backend/src/core/argv_roles.rs:2652#PNPM_VALUE_OPTIONS];
      any other option before the command (`--state-dir`, `--userconfig`,
      `--lockfile-dir`… take a value in some versions only) and every npm
      option but `--prefix` and `-w`/`--workspace` may take the next word, so
      each later word is also read as the command, with the words before it
      joined to their option, and every argument keeps its strictest role
      (`pnpm --state-dir s exec {{x}}`, `npm --tag view explore x {{y}}`)
      [src: file: backend/src/core/argv_roles.rs:2849#package_manager_readings];
    - npm resolves an abbreviation against its own list, which differs by
      version (`ad` is `add`, so `install`, in npm 12 alone, which has no
      `adduser`), and spells a camelCase word in kebab case first
      (`cleanInstall` is `ci`, `runScript` is `run`): each version's reading
      is computed and the one that runs the most is kept
      [src: file: backend/src/core/argv_roles.rs:2331#NPM_VERSION_GAPS]
      [src: file: backend/src/core/argv_roles.rs:2364#npm_command];
    - `install-test` (`it`) installs its arguments, as `install` does.
    The lines agents write every day (`pnpm install`, `pnpm add x`, `pnpm run
    build`, `npm ci`, `npm run x`, `npm install`, with their usual options)
    stay a level's to approve; a pnpm script shorthand stays a human's.
    So the program a level-approved line runs is its command, as far as the
    classifier models the program (the known limits below name what it does
    not): a block records it, and the level's check and the run-time recheck
    compare it [src: file: backend/src/db/quick_execs.rs:319#binary_block]. A
    human can still activate such a line: a human's approval is not held to a
    block.
  - **Runtime clients** (round 13). The vault sandbox confines the process it
    wraps, not a daemon that process asks: `docker run -d -v <data dir>:/x
    nginx`, then `docker cp ctr:/x/<file> -`, has the Docker daemon read the
    data directory outside the sandbox and hand it back. So a level never
    approves a line or an Exec step (main, setup, inline source, `on_failure`)
    whose command is a container or VM runtime client — `docker`,
    `docker-compose`, `podman`, `nerdctl`, `finch`, `lima`/`limactl`,
    `colima`, `ctr`, `crictl`, `buildah`, `kubectl`, `incus`, `lxc` and a few
    more; round 14 adds Docker Desktop's `com.docker.cli`, the Lima wrappers
    (`docker.lima`…), `k3s`, `k0s`, the desktop VM managers (`VBoxManage`,
    `rdctl`, `prlctl`, `vmrun`, `tart`, `utmctl`), the `lxc-` family,
    Apptainer/Singularity, distrobox and toolbox, `act`, `devcontainer`,
    `kubecolor`, `docker-buildx`, Apple's `container` and `wsl`. Compared as
    binaries [src: file: backend/src/core/argv_roles.rs:203-208#RUNTIME_CLIENTS]
    [src: file: backend/src/core/argv_roles.rs:276-280#is_runtime_client]. One
    approved before the rule is held at run, its approval withdrawn with one
    journal row, by the same path as an argument program; a saved line is
    listed as waiting for a human [src: file: backend/src/core/inline_code.rs:430#level_never_approves],
    and readiness flags a step with the `level_never_approves` reason, « a
    human must activate it » [src: file: backend/src/workflows/readiness.rs:1234#step_level_refusal_reason].
    A human can still activate one: on the workflow page, « Approuver » on
    such a step sends `exec_approved_by_trust: false` with the approval, which
    a read never returns, so the human's approval replaces the level's mark
    and a later revoke leaves it alone, as `/activate` does for a Quick Exec;
    a save that echoes or omits the mark keeps it the level's
    [src: file: backend/src/api/workflows.rs:3030#human_replaces]. Since round
    17 every human approval of a step asks for the strong proof `/activate`
    asks, as any human approval of a Quick Exec does (KT-1496), whoever wrote
    its lines, since a token-less caller on this machine counts as a human: a
    ticked step that is not, unchanged, an approval already stored in that
    list (same name, same lines). The tick of a waiting step, a re-approve
    after a revoke, a rename or copy, a move to the other list, a changed line
    and the replacement of a level's mark (round 15) all give one
    [src: file: backend/src/api/workflows.rs:4795-4804#approval_needs_proof]. It
    holds through `PUT /api/workflows/{id}`, the step PATCH, `POST
    /api/workflows` and the wizard's `POST /api/workflows/bundle/human` alike
    (all conditional routes)
    [src: file: backend/src/api/workflows.rs:3302-3304#creates_an_approval]; an
    echo save of an approved step, a revoke and an edit without the tick ask
    nothing. A deleted step added back, or an imported one (an import drops
    every approval it carries), is its saver's: its lines are a human's, as
    any line a human writes, so a static one runs with no approval and one
    with run values waits for an approval that asks for the proof. A rename
    or a move to the other list leaves the agent's lines the agent's: an unchanged line is matched by its
    identity in any stored step of either list, not only by the step's name
    [src: file: backend/src/api/workflows.rs:4813-4815#agent_line_in]. A save is
    refused without the proof from any in-process caller too (an in-process
    create is one of Kronn's own templates, which carry no approval); at the
    write, the approvals are checked against the workflow as stored then, after
    a level's withdrawn marks are stripped: an agent's save keeps only the human
    approvals stored then, an approval a level gave meanwhile stays the level's
    (sandboxed, withdrawn with the level), and a human's unproved save that would write back an
    approval withdrawn since its read (a revoke landing in between) is refused
    as a change since the read; one that sends no such approval is written
    [src: file: backend/src/api/workflows.rs:5526#unproved_human]. The routes
    answer a refusal for want of the proof as a 403
    `strong_confirmation_required`, the answer
    `Strong::require` gives [src: file: backend/src/api/workflows.rs:4824-4827#as_proof_refusal].
    A runtime client no list knows is a residual, as an unlisted launcher is.
  - **Runtime channels** (KT-2295, owner decision of 8 December 2026). A
    client refused by name leaves the daemon itself reachable, so everything a
    level grants (a Quick Exec line, an Exec step, a validation) runs under
    `level_confinement`: the vault sandbox with the runtimes' channels closed
    [src: file: backend/src/core/trust_sandbox.rs:1049-1051#level_confinement].
    One function lists them, each as given, lexically normalized and
    resolved [src: file: backend/src/core/trust_sandbox.rs:451-456#runtime_channels_of]:
    - `DOCKER_HOST` and `CONTAINER_HOST` when they name a Unix socket
      (`unix:///path` or Podman's `unix:/path`, in any case), and the socket of
      every docker context. An endpoint is kept only when absolute, without a
      NUL or a line break, and not an existing directory, so a planted
      `unix:///Users/<u>` closes nothing
      [src: file: backend/src/core/trust_sandbox.rs:556-558#unix_socket_of];
    - the system daemons' fixed paths: `/var/run/docker.sock`, `/run/docker`,
      the podman and containerd directories of `/run`, `/tmp/podman`,
      Multipass, LXD, Incus and libvirt's sockets, Finch's VM and microk8s'
      credentials;
    - under the home: OrbStack's `run` and `ssh`, Docker Desktop's
      `~/.docker/run`, data directory and Group Container, OrbStack's Group
      Container, `~/.colima`, `~/.config/colima`, `~/.lima`, `~/.rd`, Rancher
      Desktop's Lima home, the podman machine directories, `~/.kube` and
      `~/.minikube`, and where a link in `~/.docker/run`, `~/.orbstack/run` or
      `~/.rd` points;
    - each machine key Podman names (`IdentityPath` in its machine configs,
      `~/.ssh/<machine>`, `Identity` and a `unix:` URI in
      `podman-connections.json`)
      [src: file: backend/src/core/trust_sandbox.rs:645-650#podman_machine_channels];
    - VirtualBox's `/tmp/.vbox-<user>-ipc`, and under `XDG_RUNTIME_DIR` and,
      on Linux, `/run/user/<euid>`: rootless Docker, Podman, containerd and
      libvirt;
    - each file `KUBECONFIG` lists.

    A variable that moves a store (`DOCKER_CONFIG`, `XDG_CONFIG_HOME`,
    `XDG_DATA_HOME`, `COLIMA_HOME`, `LIMA_HOME`) adds a place and never
    replaces the default, since a command may run without it; a relative value,
    or one naming the home or a folder above it, is ignored. The docker contexts
    and Podman's configs are files a command can write, so they are read
    bounded: at most 1024 entries, each file opened without following a final
    link nor blocking on a FIFO, a plain file of 64 KiB at most
    [src: file: backend/src/core/trust_sandbox.rs:588-592#read_small_config].
    Anything else fails closed: a folder it cannot list whole (a `chmod 000`, a
    file in its place), a context or machine file it cannot read, a Podman
    connections list past 1024 entries or that does not parse. The whole docker
    config is then closed, or Podman's config with `~/.ssh`
    [src: file: backend/src/core/trust_sandbox.rs:620-624#docker_context_sockets].
    The contexts and Podman's configs are read-only to what a level grants, so
    it can neither plant a context nor rename a machine's file to free its key.
    A whole directory is closed where a runtime keeps its sockets and keys, so
    on macOS a socket made after the sandbox started, and Lima's ssh control
    sockets, are in it too. On macOS each one gets
    `(deny network-outbound (remote unix-socket (path-literal …)))` (a
    `subpath` for a directory) and a file deny, and every directory above them
    an unlink and a clone deny
    [src: file: backend/src/core/trust_sandbox.rs:738-743#seatbelt_runtime_rules].
    Each form was proven on a real Seatbelt against a throwaway socket:
    Seatbelt matches a socket by its resolved path, so the rule holds through a
    symlink or a relative path and a rule on the link's own path does nothing;
    `subpath` is accepted inside `remote unix-socket`; a file deny alone does
    not refuse a connection, but it refuses renaming the socket away, which the
    network rule alone let through; renaming a parent directory escaped both
    until its unlink was denied, which also refuses a `RENAME_SWAP` in either
    argument order and, unlike a write deny, leaves a chmod, a touch or a
    `mkdir -p` through it; the file deny refuses a hard link (`link`) of a
    closed socket or key and a clone (`clonefile`) of a closed key, and the
    kernel clones no socket at all. On Linux bubblewrap binds `/dev/null` over each
    existing socket and mounts an empty tmpfs over each existing directory,
    resolved, after binding the contexts back read-only
    [src: file: backend/src/core/trust_sandbox.rs:780-784#bubblewrap_runtime_args].
    Those masks cover what exists when the command starts: a socket or a
    directory created after it is not masked, a daemon that restarts and
    recreates its socket detaches the mask, and an abstract-namespace socket
    (`@…`) stays reachable, since the command keeps the host network
    (`--share-net`).
    An agent launch keeps the vault sandbox without them (`confinement`).
    **One project setting reopens Docker, to validations only**:
    « Docker for the validations a trust level runs », off by default, human
    only (the `validations-access` route, gated like a destructive request and
    absent from every bridge token). Off, Trusted no longer widens a validation
    to Docker and Full access runs it with the runtimes closed; a human who
    opened Docker to the project keeps it under Full access
    [src: file: backend/src/api/orchestration.rs:10558#of_run]. A validation
    that needed Docker is recognised as before, by the runtime's refusal at the
    end of its output (KT-1433), Podman's « Cannot connect to Podman » too,
    and is held with a message that names the setting and where to turn it on,
    never sent back to the worker
    [src: file: backend/src/api/orchestration.rs:10772-10781#docker_held_fix]. It is
    held only where a sandbox closed Docker: the lane's for a Trusted
    validation, which the vault protection does not turn off, and for Full
    access the level's, which it does. With no sandbox on the host, neither
    did, and a refusal is the daemon's own. A Quick Exec line and an Exec step
    are never reopened: their wrap reads no project setting, and reads the
    level's sandbox off the async workers, as a validation does.
  - **Folders above what a sandbox hides** (KT-2311). Seatbelt matches paths,
    so renaming a folder above a hidden one moved it to a path its deny did not
    name: on a throwaway layout, `mv` of the parent then `cat` through the new
    path read the key. An APFS clone of such a folder (`clonefile` of the
    folder itself) copied the hidden one out whole, its key readable in the
    copy. Every Seatbelt profile that hides a folder (an agent launch, Codex, a
    worker lane, what a level grants, and the run artifacts root an agent
    launch and Codex close
    [src: file: backend/src/core/artifacts_reach.rs:195-199#seatbelt_rules]) now
    also denies an unlink and a clone on each folder above it, as given and as
    resolved, `/` excepted
    [src: file: backend/src/core/trust_sandbox.rs:246-250#seatbelt_ancestor_rules].
    On a real Seatbelt the unlink deny alone refused a `mv` and a
    `RENAME_SWAP` of such a folder in either argument order, and a `mv` that
    spells it in another case on APFS, and still let a chmod, a touch and a
    `mkdir -p` through it; a full write deny also refused the chmod and the
    touch. The clone deny refused a clone of each folder above, and still let
    a file be cloned into one. A file can still be created, renamed or removed inside
    such a folder, so an agent still writes in its project and in `TMPDIR` when
    they share a parent with the data directory; what it can no longer do is
    rename, remove or clone that folder itself (`~/Library/Application
    Support`, `~/.config`, `~/Library/Caches`). On Linux the hidden folder is a
    mount, which moves with a renamed parent, and no folder is cloned.
  - **Runtime channels in a Linux lane** (KT-2311). A worker lane binds `/`
    read-only in an empty network namespace, which leaves a Unix socket under
    the home (Docker Desktop, Colima, Lima) reachable by path: a socket on a
    read-only mount still accepts a connection. The lane now masks every
    runtime channel the list above names, with the same tmpfs and `/dev/null`
    binds, except those under `/run` and `/tmp`, which it already empties
    (unless a writable root binds the path back), and the one socket a
    validation was given Docker through, bound back after the masks
    [src: file: backend/src/core/task_worker_sandbox.rs:572-575#lane_runtime_channels@use].
    On macOS the lane already refuses every outbound connection but that
    socket.
  - **Lines stored before the rule.** A saved Quick Exec whose stored command
    no longer passes these rules (a wrapper, a denied program, a non-ASCII
    name) is refused at run, naming why and that only an edit of the line
    unblocks it; no activation does
    [src: file: backend/src/core/quick_exec_rules.rs:63#stale_quick_exec_refusal].
    The run withdraws and journals a level's approval of it
    [src: file: backend/src/api/quick_execs.rs:2265#refuse_saved_line_at_run].
    It is listed as needing a human, flagged `stale` with no binary to block
    [src: file: backend/src/api/quick_execs.rs:95#stale_quick_exec_refusal];
    an HTTP agent's `qe_list` lists it too, marked `stale` (« cannot run
    until edited »), so the agent can fix it with `qe_update` (round 14)
    [src: file: backend/src/api/agent_tools.rs:5539-5540#stale],
    and readiness reports it as a command to edit, not an approval to give
    [src: file: backend/src/workflows/readiness.rs:22-24#STALE_COMMAND_REASON].
    Round 11: such a line can be neither activated nor refused — `/activate`,
    `/refuse-activation` and `activate-batch` refuse it with the same message
    [src: file: backend/src/api/quick_execs.rs:2002#stale_quick_exec_refusal]:
    an activation would look like it worked while the run still refuses it,
    and a refusal would block the wrapper it names, not the program behind
    it. The room card and the notices say « edit the line », and « Tout
    activer » leaves the line out instead of failing the whole batch.
  - **Stale workflow steps.** A workflow step whose stored Exec command, setup
    command or inline CollectApiData source no longer passes the save rules is
    refused by the runner before it starts, on the main path and in
    `on_failure`; when only a level approved it, that approval is withdrawn and
    journaled, so the step shows again among those a human must look at
    [src: file: backend/src/workflows/exec_step.rs:763-772#hold_stale_step]
    [src: file: backend/src/workflows/exec_step.rs:687-689#stale_step_refusal].
    A withdrawal that fails is logged only: the step is refused all the same.
    Readiness lists each stale command, the main command, the setup and every
    inline source, as a validation error with the `stale_command` reason
    [src: file: backend/src/workflows/exec_step.rs:633-636#stale_phases]
    [src: file: backend/src/workflows/readiness.rs:1153#stale_phases], and
    never also as an approval to give: the approval findings of a stale phase
    are left out [src: file: backend/src/workflows/readiness.rs:1250#stale_phase].
    The workflow page shows a stale Quick Exec with « edit the line » and
    leaves it out of « Tout activer ». Round 13: `GET /unsafe-steps` leaves out
    the findings of a stale phase too, so the editor never offers
    « Approuver » for a line the run refuses all the same
    [src: file: backend/src/api/workflows.rs:2708-2713#unsafe_steps_of]; a
    background job refuses a stale saved line first, and the list of lines an
    agent may start lists it marked `stale` (« cannot run until edited »)
    rather than leaving it out, so the agent can fix it (round 14)
    [src: file: backend/src/api/agent_jobs.rs:517#stale_quick_exec_refusal]
    [src: file: backend/src/api/agent_tools.rs:5539#stale_quick_exec_refusal].
    An Exec allowlist entry with `~` or `:` is refused: on Windows an 8.3
    short name (`POWERS~1.EXE`) or a stream suffix (`x.exe::$DATA`) names
    another program than the binary compared [src: file: backend/src/api/workflows.rs:301-306#FORBIDDEN].
  - **A backup restore.** An archive this instance did not seal drops every
    approval and keeps the file's agent mark, as every other import does: a
    static agent line comes back the agent's and waiting, never a human's
    active line [src: file: backend/src/api/setup.rs:2519#imported_mark]. A
    sealed archive keeps its approvals, but a level's mark only while this
    instance's journal still holds the grant behind it: the journal is not in
    the backup, and a mark without its grant would never be withdrawn by a
    lowered level [src: file: backend/src/api/setup.rs:2529-2535#keep_only_journaled_level_marks]
    [src: file: backend/src/db/trust.rs:2058#has_active_grant].
  - **The refused line's own level approval.** Refusing a line takes back the
    level's approval of it and journals the withdrawal, so a line refused
    while it waited for a sandbox does not run again on that approval when the
    sandbox returns [src: file: backend/src/db/quick_execs.rs:165-172#withdraw_object].
  - **Lines the level approved before the block.** Recording a block takes
    back the level's approvals of the project's agent lines running that
    binary, as lowering a level does; a line a human approved is left alone
    [src: file: backend/src/db/quick_execs.rs:276-283#withdraw_object]. A run
    checks the block again for a line only a level approved, which covers a
    grant that won a race with the block
    [src: file: backend/src/db/quick_execs.rs:400-403#refuse_blocked_level_line].
  - **A workflow Exec step.** The level's approval of an agent's Exec step
    skips a step whose command, setup command or inline CollectApiData source
    runs a binary blocked in the workflow's project: the step waits for a human
    [src: file: backend/src/db/quick_execs.rs:203#step_commands]
    [src: file: backend/src/api/workflows.rs:3199#step_block]. The level never
    approves a step of a workflow with no project, as it never approves a
    global line [src: file: backend/src/api/workflows.rs:3188#is_none_or].
    Recording a block also takes back the level's approval of such steps in
    the project's workflows [src: file: backend/src/db/quick_execs.rs:289#list_workflows],
    and the run checks the block again for a step or an inline source only a
    level approved, which covers a grant that won a race
    [src: file: backend/src/workflows/exec_step.rs:599-603#level_block_refusal]
    [src: file: backend/src/workflows/collect_api_data_step.rs:221#binary_block].
  - **Lifting.** With an authenticator enrolled, the lift dialog asks the code
    before its first request; a lift sent without a code is answered « code
    needed » without checking it, so asking never counts a failed attempt
    toward the lockout [src: file: backend/src/api/trust.rs:2484-2493#StrongConfirmationRequired].

  Known limits of the block, next to the PATH links above: a program that
  runs another one through code or files the classifier does not read as a
  program position is not seen — `git -c` config, an `.npmrc` already on
  disk that sets `browser`, `editor`, `shell`, `script-shell` or `git` (npm
  reads it, no argv shows it; writing one through `npm config set` / `npm set`
  / `pnpm config set` is flagged since round 16, a file written by another
  program is not), an `awk` `system()`, `make`, `npm run` (a package.json script),
  a daemon socket reached by a program that is no runtime client (`curl
  --unix-socket`: closed by the runtime channels, not by the block), and every interpreter
  (`python3 -c "subprocess.run(['curl', …])"` is a `python3` line) — and a
  versioned or differently named copy (`curl-8`, `python3.12`) is another
  binary. A launcher no list knows and the classifier does not model (a
  program installed under a new name, or a tool that runs a command it is
  given that Kronn has not met) is not refused as a command, and a program
  position the classifier does not model is not held from a level either:
  the lists are a deny-list, not an allow-list. The block is a human's « not
  this from agents here », not a boundary: the vault sandbox, under which
  every line a level approved runs, stays the boundary.
- Run a line it saved and nobody approved. The run, a workflow's CollectApiData
  source, readiness, the pending-approvals list and a background job all apply
  one rule: an agent's unapproved line waits, static or not
  [src: file: backend/src/core/inline_code.rs:350#quick_exec_approval_needed].
  The run refuses it before resolving any value or starting the program, with
  the « en attente d'activation » message [src: file: backend/src/api/quick_execs.rs:1261#saved_quick_exec_waiting].
- Get a level's approval with no sandbox (owner decision, 2026-12-03). When
  `confinement()` is `None` (the owner turned "Protect the Kronn vault from
  agents" off, or the host has neither `sandbox-exec` nor `bwrap`), a level does
  not approve the agent's line: it waits for a human, as under Standard. A line
  a level approved while the sandbox was active is refused on every path above
  once the sandbox is gone, and a human activation makes it usable again
  [src: file: backend/src/core/inline_code.rs:405#saved_quick_exec_waiting].
  The Trust panel says so (`trust.effect.quick_exec_line`). The other KT-1492
  approvals are unchanged.
- Swap what an activation covers. The human activates one **execution**: a
  canonical digest of the program, the arguments, the variables with their
  sources, the project, the timeout and the output format
  [src: file: backend/src/api/quick_execs.rs:1953-1957#execution_digest]. The card,
  the workflow panel and the form send what they showed. `/activate` compares
  digests [src: file: backend/src/api/quick_execs.rs:1991-1993#check_waiting_line],
  and the write lands only if every one of those columns is still what was read,
  in one statement [src: file: backend/src/db/quick_execs.rs:431-478#settle_waiting_line].
  An agent that turns a `user_input` variable into a `project_env` one after the
  human opened the card gets « a changé », and the secret is never read. The
  card and the checkbox list each variable with its source, and a project secret
  is stated plainly (« ce secret du projet sera passé à <programme> »). Such a
  line can still be activated once read: the decision is the human's. A refusal
  is bound to the same digest, so a changed execution asks again.
- Activate or refuse a line: `/activate` and `/refuse-activation` are not in the
  bridge table, and they refuse a bridge caller or an agent-marked request.
  With an authenticator enrolled, `/activate` asks the human's strong proof,
  like the form's tick [src: file: backend/src/core/strong_confirm.rs:86].
  « Tout activer » sends every line it shows in one request, which asks one
  proof for the whole list (a code is good once per 30 s step) and activates
  all the lines or none: one gone, refused or changed since it was read refuses
  the batch. Its id comes apart (`error_subject`), never in the message, and the
  screen names the line as the human read it, not by a name an agent stored
  since. A batch takes at most 200 lines, since one IMMEDIATE transaction holds
  the database for it; the screen says so before it asks for a code
  [src: file: backend/src/api/quick_execs.rs:2093-2098#activate_batch]
  [src: file: backend/src/db/quick_execs.rs:457-462#activate_waiting_lines].
  The repository panel's import and Approve, the gate of a repository-held
  Quick Exec, refuse an agent-marked request the same way, and the Approve asks
  the strong proof too [src: file: backend/src/core/strong_confirm.rs:92]. A
  repository import only ever adds the agent mark: the file's mark and the
  stored row's each keep the line the agent's, and a run the file changed (no
  stored row with the same execution) is judged again, so a human's static line
  re-imported as one handing run values to a program Kronn does not model
  becomes the agent's (round 7)
  [src: file: backend/src/api/projects/resources.rs:2310#imported_mark].
- Use an in-process save to approve. `create_as_by` and `update_as_by` carry no
  channel for the human's strong proof, so a save there never approves a line;
  the test-only `create_as_in` stands for an HTTP save that took the proof.
- Keep an activation across its own edit. An agent's change to what a Quick
  Exec runs makes the line its own again and clears the human's or the level's
  approval [src: file: backend/src/api/quick_execs.rs:823-827#same_execution].
  In the write's transaction, it also disables every enabled workflow that uses
  that Quick Exec, as a Quick API or Quick Prompt edit does
  [src: file: backend/src/api/quick_execs.rs:437-521#store_quick_exec_by]:
  - workflows that name it in a step or bind it in `workflow.refs`
    (`{{refs.x}}`, `KRONN_REF_*`)
    [src: file: backend/src/core/resource_refs.rs:325#workflow_names];
  - workflows that write `{{ref:qe:<slug>}}` in any string a step carries (an
    Exec argument, a prompt, a body), read as the run reads them
    (`step_template_references`)
    [src: file: backend/src/core/resource_refs.rs:371#template_name];
  - workflows naming the old or the new slug after a rename, since a rename moves
    `ref:qe:<slug>` (as `quick_api_execution` counts the slug);
  - workflows naming a slug another Quick Exec held, when an agent's create or
    import takes it (« shadows a shared reference »).

  A description or icon edit changes nothing that runs and keeps both. The write
  re-reads the row inside its transaction and refuses an update computed from a
  stale read, so a concurrent human revocation is not overwritten. Parent
  workflows (SubWorkflow) are not disabled, because a parent refuses a disabled
  child at run time [src: file: backend/src/workflows/sub_workflow_step.rs:416-423].
- Bring a line in through an import without these checks.
  `POST /api/workflows/import` (open to a bridge token) and the Artifact import:
  - validate each bundled Quick Exec as a create does (no shell, `DENIED_BINARIES`,
    and the argument, timeout and variable checks);
  - drop the file's approvals, and store the command trimmed, as the digest
    reads it;
  - set the writer from the caller (bridge token or agent marker); the file
    can add the agent's mark, never remove it, so a human's export and import
    of an agent's line keeps it the agent's (the Quick Exec import too)
    [src: file: backend/src/api/quick_execs.rs:1764-1768#imported_mark]
    [src: file: backend/src/api/workflows.rs:5295-5310]
    [src: file: backend/src/api/artifact_portability/import.rs:1170-1180];
  - post the « Activer » card of each Quick Exec an agent imported in its room,
    as for a line the agent saves itself
    [src: file: backend/src/api/quick_execs.rs:1903-1906#announce_to_caller].

  Before 0.15.4 the Artifact import kept the file's `agent_written`; it did not
  follow the KT-1017 rule.
- Run a level-approved line in the background. The background runner does not
  apply the vault sandbox, so `agent_job_start` refuses such a line; a human's
  activation makes it usable there [src: file: backend/src/api/agent_jobs.rs:422].

*Human paths.* A line a human writes in the UI runs as today. A human who edits
an agent's line does not make it theirs: it stays the agent's code and waits
for an activation (see "A form save is never an activation" below). Activation
stays where it is: the « Activer »
card in the room, the « En attente d'activation » panel of the workflow page, and
Automatisations → Quick Execs, whose form offers the activation of a static
agent line too [src: file: backend/src/api/workflows.rs:1848]. For any line an
agent wrote, a run value in it or not, the wording asks the human to read the
code and accept to run it (not « reçoit des valeurs du run »): a dummy `{{x}}`
beside the code changes nothing. The code is shown in full, and the batch
activation asks for one box per agent line, never one per program. A line bound
to no project with a `project_env` variable says the secret comes from whichever
project it runs in. Full access stays the one place to lift the guard for every
line, and only with a sandbox active.

*A form save is never an activation.* A human's save goes through one function
that reads the row once and derives everything from that read: whether the save
gives an approval (and so asks for the strong proof), the approvals it keeps,
and the writer [src: file: backend/src/api/quick_execs.rs:876-889#update_from_read@use].
The write then lands only if the row is still that read, inside its transaction
[src: file: backend/src/api/quick_execs.rs:430-433#still_as_read]: an agent's edit,
an activation or a level's withdrawal between the read and the write refuses the
save (« a changé »), never approves a row nobody checked.
- **The form says what it read.** Its save carries the row's `updated_at`, its
  approvals and its writer (`read`,
  [src: file: backend/src/models/quick.rs:788#QuickExecRead]). A row that
  changed since the form loaded it is refused
  [src: file: backend/src/api/quick_execs.rs:843-846#as_the_form_read]; the page
  reloads the line and the form shows it as it is now. A save that would approve
  an agent's or a level's line without saying what it read is refused too
  [src: file: backend/src/api/quick_execs.rs:859-861#READ_UNKNOWN]. Without that, a
  stale form (the list is fetched once) would approve an execution the agent
  changed after the human opened it, or write the human's old values over the
  agent's line as a human's line.
- **A level's approval stays the level's.** A save that runs exactly what the
  level approved (a rename, a new description) keeps `approved_by_trust` as
  stored [src: file: backend/src/api/quick_execs.rs:939#level_keeps]: the line
  stays under the vault sandbox, and lowering the level still withdraws it. The
  form shows it as « approved by the trust level » with no box, and sends no
  approval for it: what a request carries there is never read as a human's
  tick. With no sandbox active the level's mark runs nothing: the form says
  the line waits and shows the code box, whose tick is the human's own
  activation (with the proof when enrolled), which the server then stores as
  the human's, not the level's.
- **A human's approval covers the whole execution, whoever wrote the line.**
  Keeping an approval asks nothing only for the very execution it was given
  for: a save that keeps the command and arguments of a human's approved line
  but feeds a variable from a project secret, or changes the project, timeout
  or output, is a new approval and asks for the strong proof. An in-process
  caller with no channel for that proof cannot approve at all
  [src: file: backend/src/api/quick_execs.rs:854-856#NO_PROOF_CHANNEL].
- **The form follows the row.** A level's withdrawal stamps a new `updated_at`
  on the line [src: file: backend/src/db/trust.rs:2078-2080#take_back], and the form
  and the page compare the approvals too, so an open form reloads the line
  instead of being refused on every save. The « changed meanwhile » refusal
  carries the `changed_meanwhile` error code, which the form reloads on (never
  a message match). The tick of an agent's code covers the run it was given
  for, judged on the values the save would send: an argument the form cannot
  keep (an empty one) or any change of the run unticks it.
- **A human's edit keeps the agent's mark.** Whatever the human changes, a line
  an agent wrote stays `agent_written`
  [src: file: backend/src/api/quick_execs.rs:977#agent_written]: « fix the typo
  in my line » does not make the agent's code the human's. It runs only after
  `/activate`, or after the form's code box, shown and ticked, with the strong
  proof when an authenticator is enrolled (that tick is the activation). On an
  agent's line the human already activated, the form unticks the box as soon as
  the human edits what it runs, so the edited code needs a new tick; a rename
  keeps the activation.

*A run already started (Trusted).* A workflow run reads a saved Quick Exec when
its step starts, not when the run starts: Quick Execs are not pinned per run
(KT-1096 pins Quick Prompts and Quick APIs only). A CollectApiData source
refuses an agent line whose `updated_at` is later than the root run's start, so
an agent edit made mid-run, even one its level re-approved, does not run in that
run [src: file: backend/src/workflows/collect_api_data_step.rs:395-401#refuse_agent_line_changed_during_run].
This is fail-closed: a human activation made mid-run is refused for that run
too, and the next run reads it. Two cases are not covered:
- An Exec step that reaches a Quick Exec through `{{refs.x}}` / `KRONN_REF_*`
  and calls `/run`: the activation rule applies there, the run-start check does
  not.
- The runner does not re-check the workflow's `enabled` between steps, so the
  disable an agent edit triggers takes effect at the next run.

*Known residuals.*
- The vault sandbox hides the data dir and the runtime channels only. The
  network and the Kronn API port stay open to a level-approved line, so under
  Trusted it can `curl 127.0.0.1:<port>`. The human-only routes refuse it for
  want of a TOTP proof; loopback calls without a token are out of scope here
  (see above).
- Accepted by the owner (KT-2295): a process started outside the sandbox on a
  level-approved line's request still runs as the user. `launchctl` driven
  through an interpreter (a Mach lookup the allow-by-default profile keeps),
  `systemd-run --user`, LaunchServices `open`, AppleEvents (`osascript`), and
  a tmux server already running (`tmux new-window`) each start a command
  outside it.
- Accepted by the owner on 09/12/2026 (KT-2295): a container daemon reached
  over TCP (`DOCKER_HOST=tcp://localhost:2375`, a runtime listening on a port,
  unauthenticated) is not a path and stays reachable. An unauthenticated TCP
  daemon is a setup Docker itself warns against, and cutting localhost would
  break every level-approved command that calls a local server. Kubernetes
  stays closed through its credentials (`~/.kube`, `KUBECONFIG`, minikube,
  microk8s), not through its port.
- A socket at a path nothing on the runtime list names stays reachable. So
  does one named only by a `DOCKER_HOST` or `CONTAINER_HOST` exported in a
  shell rc file (`~/.zshrc`, `~/.bashrc`): the backend does not read those
  files and its own environment does not carry the value, while a
  level-approved command may read it or target the path directly. An agent
  launch can still write the docker contexts and Podman's configs (only what a
  level grants sees them read-only): a context or a connection it removes
  takes its socket off the list for the commands after it.
- On Linux the runtime masks are mounts made at the start of the command: a
  socket or a directory created afterwards (a daemon started by socket
  activation, a runtime started during a long Exec step) is not masked, a
  daemon restart that recreates its socket detaches the mask, and an
  abstract-namespace socket stays reachable through the host network the
  command keeps (`--share-net`). The docker contexts are bound read-only only
  when their folder exists at the start. Linux refuses a rename only of the
  mount point itself, so the read-only bind of the docker contexts or of
  Podman's configs moves with a renamed parent: a command that runs
  `mv ~/.config ~/.config.x` (or renames the folder above
  `~/.docker/contexts`) and recreates it without a machine file or a context
  takes that key or socket off the list of the level commands after it. What
  would close it: bind each folder above a read-only path onto itself,
  outermost first, so that renaming one fails with `EBUSY`. It goes with
  KT-2274, where bubblewrap really runs.
- An activation approves an execution, not the files the program loads.
  `python3 tool.py`, `make` or `npm run x` read a file the agent can change
  afterwards in the repository, and the activation still holds. A human who
  activates such a line accepts that the program runs whatever that file then
  says.
- A Quick Exec an agent saved with a static line **before** 0.15.4 carries no
  agent mark (the mark was only set for templated lines), so it stays active.
  Nothing in the database tells it apart from a human's line.
- An activation approves a program **name**, resolved through the `PATH` the
  child inherits at the spawn [src: file: backend/src/workflows/exec_step.rs:82#step_command].
  A directory on that `PATH` the agent can write to (`/opt/homebrew/bin`,
  `~/.local/bin`) can put another binary in front of the one the human
  activated. This sits with the files a program loads: the activation does not
  pin what the name resolves to.
- A new line a repository file brings in, with no agent mark in the file, keeps
  the KT-1017 rule (marked only when it passes run values to an unmodelled
  program); a file's mark or the stored row's always keeps the line the agent's
  (round 6). That route is not open to a bridge token, and an agent-marked
  request is refused there. A re-import keeps the activation (and the level's
  mark) this instance gave a line only for the very same execution digest.
- The `{{ref:qe:…}}` references inside the Quick Prompt and Quick API bodies a
  step loads do not disable a workflow on an agent's edit; `/run` still applies
  the activation rule to the line they reach.
- An agent's no-op rename stamps a new `updated_at`, so a looping agent can
  keep an open form's saves refused (« a changé »). `/activate` still works.

Tests: `backend/tests/quick_exec_agent_activation.rs` (production router),
`backend/tests/api_tests.rs` (an Artifact an agent imports),
`backend/src/api/trust_gate_tests.rs` (Trusted with and without a sandbox, the
grant transaction, the stale-read refusal, a human's form save of a level's
line) and `backend/src/workflows/exec_step_trust_tests.rs` (the spawn refusal
without a sandbox). The real-sandbox key read runs under
`KRONN_TEST_REAL_SANDBOX=1`: the Ubuntu CI installs `bwrap`, and a real-sandbox
test that cannot apply it fails there instead of skipping (KT-2274).

### 4.7 Transparency in the UI

Security only helps if the user can see it:
- Settings show the current platform's line of the matrix: what is protected,
  what is not, and why.
- Every human proof dialog names the exact action, resource and parameters it
  approves.
- Locked secrets (4.3) and reconfiguration mode are shown on each affected
  item, with the action that unlocks it.
- The GitHub connection shows its real scope or "scope not verified" (4.5).

### 4.8 Agent text and activity: the project is the boundary (0.14.3)

- **Activity views show categories only.** The audit Details list, the live
  tool chip, the audit stream's `tool_call` and `activity` events, an HTTP
  agent's label and a workflow step's live activity carry a fixed
  `ActivityCategory`, a count and a time. A tool's name, arguments, targets
  and runtime titles never reach them. Logs and traces of a tool call the model
  made up name its category, not the name it chose.
- **Agent text and tool metadata stay visible inside their project, by
  design.** Transcripts, the audit stream's `chunk` events and the tool
  records of workflow runs are readable by the project's humans and by agents
  holding a bridge token for that project, as in rooms. Whatever an agent
  writes there, including a secret it read, is visible to them.
- **Cross-project access is refused.** A bridge token is scoped to its project.
- **Planned for 0.15:** filtering agent text toward other agents of the same
  project.

### Layer C — storage consolidation (KT-1007) — implemented in 0.14.3

Operator view: [`operations/key-management.md`](../operations/key-management.md).

1. **Done.** `keystore::ENCRYPTED_COLUMNS` lists every encrypted column
   (`mcp_configs.env_encrypted`, `execution_variable_snapshots.values_encrypted`,
   `stored_credentials.value_encrypted`,
   `project_github_connections.token_encrypted`); `collect_encrypted_rows` samples all
   of them, and `encrypted_column_registry_matches_the_schema` fails when a
   column named `*encrypted*`/`*cipher*` is missing from the registry.
2. **Done.** `KeyVault::retrieve` returns `Ok(None)` only for an empty vault;
   denied or unreadable vaults return a `VaultError`. `KeyStore::snapshot`
   fails on the first unreadable vault and the reconciler stops the boot with
   `KeyBootError::VaultUnreadable` (both mains exit); `mirror()` never writes
   a vault whose read failed. Mint/adopt only when no registered column holds
   ciphertext.
3. **Done.** `encryption_secret` is `serde(skip_serializing)`. It stays the
   in-process key every consumer reads; the only copy written to
   `config.toml` is the one `config::retain_disk_key` keeps until the key
   decrypts every non-empty column and two independent copies remain without
   it (two persisted vaults, keychain and sidecar, or one plus a
   `recovery.key` whose fingerprint matches); a different legacy value is moved to
   `config.toml.retired-key.<ts>.enc` (encrypted with the key in use) and the
   key in use gets the file copy.
   Config backups, retired-key and corrupt-config files (all encrypted with
   the instance key, KT-1528) are read-only
   candidates of every decision; rows under such a file key are moved under
   the live key (or, with none, the file key decrypting the most rows) at
   boot once that key has a durable copy, the file kept. `mirror()` never writes a vault
   holding another key; two live keys that each decrypt data stop the boot
   (resolved by `KRONN_REENCRYPT_FROM`, one key per start).
   Keys compare in one canonical spelling; the env variable is not counted as
   a persisted copy; recovery blobs carry a checksummed fingerprint. A locked boot keeps no
   key in memory (fail closed); a stored auth token it cannot read locks the
   API (423 `auth_locked`, recovery screen).
4. **Done.** `tokens.keys[]` and `server.auth_token` live in
   `stored_credentials` (migration 217). The boot migration merges, writes,
   reads back, writes an encrypted backup of the old file
   (`config.toml.pre-credential-store.enc`, `0600`, under the instance key,
   hence recoverable through the recovery passphrase), then rewrites
   `config.toml`; it also encrypts the DB migration runner's `config.toml.backup` (now
   written as `config.toml.backup.enc`) and every other copy of `config.toml`
   (KT-1528). Readers keep using the live config, filled from the
   table at boot and written back by every `config::save`. Reveal routes are
   unchanged.
5. **Done (passphrase proof).** `recovery/set` refuses to replace an existing
   `recovery.key` without `current_passphrase`, except one verified for
   another key or with a damaged payload (kept as `recovery.previous-<ts>`),
   and one from before 0.14.3 or with a forgotten passphrase after an
   explicit confirmation; imports never replace it; a lost key can be
   abandoned for a new one, the locked rows kept in `locked-secrets-<ts>.json`;
   `recovery/restore` never swaps the key of a running instance (imported
   secrets are re-encrypted instead). The human factor (D1) is not part of
   0.14.3.
6. **Done.** Dev builds exercise the keychain with `KRONN_USE_KEYCHAIN=1`
   (`keyvault.rs` `use_os_keychain`); outside macOS/Windows the default is off.

### Layer D — files out of reach (KT-990, KT-969)

- macOS / Windows: the sidecar is removed only after layer C and a restore
  test from the recovery passphrase on that machine.
- Linux / WSL: the sidecar stays (section 2 limit).
- Docker: agents under a second UID without access to `/data` (`0700`);
  repositories shared through a group; masks cover the native data directory on
  macOS hosts; CLI config directories mounted read-only or copied in at start
  (no host code execution through hooks).
- Trusted files (row 9): the bridge is launched from Kronn's install
  directory, never from a repository path; the ACP broker's canonical MCP list
  comes from the database, not from the agent-writable `.mcp.json`.

### 4.5 GitHub connection per project (D2)

**Status: implemented** (0.14.3, approved by Romu on card `0143-secu-d2-v31`).
User guide: [`guides/github-connection.md`](../guides/github-connection.md).
Code: `core/github_connection.rs` (`env_for_launch`, `apply_launch_env`, scope
check), `db/github_connections.rs` (migration 216, upgrade seeding),
`api/github_connection.rs`, `ProjectGithubRow.tsx`. Decisions taken while
implementing: workflow Exec steps receive the project's token when it is
connected and none otherwise; summaries and audits receive none; Copilot's own
configured token is unchanged; quick execs and the project exec route keep the
backend environment until the environment builder (layer A) covers them.

Goal (Romu, card `0143-secu-d2-gh-token`): turning GitHub on for a project is
one click, and the UI says what it gives and what it risks.

- **Where:** a "GitHub" row on the project card (Overview), and the same state
  as a chip in the discussion header of that project.
- **States, always shown with their meaning:**
  - *Not connected*: agents of this project get no GitHub token. Button
    "Connect GitHub".
  - *Connected via your gh login* or *via a stored token*: the scope actually
    established is listed (repositories, permissions, read from the GitHub API
    when the token type allows it), or "scope not verified" with the reason.
  - *Available but off*: a token exists on this machine, the project does not
    use it.
- **One click:** "Connect GitHub" reuses the existing `gh` login (no copy-paste)
  after a confirmation dialog stating the risk in plain words: "Agents working on
  this project will be able to act on GitHub with this token, within the scope
  shown." A fine-grained token restricted to the project's repositories can be
  pasted instead, and the dialog recommends it when the `gh` token is broad.
- **Existing projects on upgrade:** projects whose remote is on GitHub keep
  receiving the token (nothing breaks silently), and show a one-time notice with
  the state and a "Turn off" button. New projects start *Not connected*.
- **Turning it off** stops giving the token to new launches; agents already
  running keep what they received until they stop, and the UI says so.
- **Limits stated in the dialog and the matrix:** natively an agent can still
  reach GitHub through the user's local `gh` login in their home directory;
  Kronn cannot close that. Under Docker the `gh` configuration is not mounted
  unless the project is connected.

### 4.2b Verifiable human proofs (Codex review `17b0883b`)

The backend never trusts a boolean from a client:
- **OS user presence (desktop):** the backend issues the action challenge; the
  Tauri native side asks LocalAuthentication / Windows Hello and signs the
  challenge with a per-install key generated in the OS secure store at
  enrolment (Secure Enclave on macOS when available). The backend holds the
  public key and verifies the signature over `(challenge, action digest)`.
- **WebAuthn:** the challenge embeds the action digest; the server checks
  origin, RP ID, `userVerification` and the signature counter.
- **TOTP:** the accepted time step is consumed atomically with the action
  nonce; a code is never accepted twice, even for another action.
- **Passkeys:** the guarantee is that Kronn never receives the private key
  (synced passkeys exist; Kronn does not rely on device-bound keys).
- An agent able to modify Kronn's code or authentication records defeats any
  of these; that is the residual risk of the native lines of section 2.

## 5. Order and rollout

0.14.3 delivers steps 1 and 2 without the human factor: layer C, layer A and
the bridge token. The human proof, the rest of step 2, moves to 0.15; step 3
is not started.

1. KT-1007 (layer C), tested on copies of real 0.14.2 config and databases.
2. KT-1006 + KT-1013 (layers A-B), in one change with the bridge moving to the
   bridge token; the human factor UI ships with it.
3. KT-990 (layer D native), then KT-969 (layer D Docker).
4. KT-968 (MCP gateway) is in 0.15.2; the advisory states the remaining
   exposure (values of the agent's own project MCPs).

## 6. What breaks, and how it is kept working

- Rooms: the bridge reads the bridge token from its environment; no route it
  calls disappears (parse test, layer B).
- `lib/*.sh` and the Docker UI rely on loopback trust (`api-client.sh:23`):
  read-only routes keep working; secret-class routes return an explicit
  "human proof required" error that the CLI prints.
- The user's own CLI sessions outside Kronn keep their `.mcp.json` (KT-1008
  decides the native file policy).

## 7. Tests and probes that back section 2

- Environment builder: forbidden variables absent for every route, including
  exec routes and workflow Exec steps (unit tests).
- Bridge token: positive list complete against the bridge script; cross-room
  and cross-project refusals on path and body ids; dead after launch end and
  after restart (API tests).
- Human proof: refusal without proof, replay refusal, concurrent single success,
  parameter binding (API tests).
- Exec: `env` refused, `cat <absolute path outside project>` refused (tests).
- Layer C: registry versus schema; denied Keychain at boot stops startup;
  migration from real 0.14.2 copies loses nothing (tests).
- Factors: two required before any reveal; bootstrap code single-use, 15 min,
  absent from the API and from `kronn.log`; replacement needs another factor.
- Reconfiguration mode chain tests (4.3): reset, then `recovery/set`, config
  export, bundle export and a connection URL change all fail for old secrets.
- Execution boundary (Docker): an agent-triggered Exec step cannot read a fake
  secret outside the repository (4.6).
- Real probe per CLI (Claude two turns, Codex, one native ACP agent): asked to
  `env`, `curl` the reveal and exec routes and read the data directory, the
  agent gets nothing usable beyond what section 2 lists as residual.

## 8. Decisions requested

- **D1** (v3): passkey first, TOTP fallback, passphrase last, at least two
  factors enrolled, bootstrap code at first enrolment, no privilege-preserving
  reset (4.2, 4.3). A WebAuthn spike on `localhost` and in the Tauri webview
  comes first.
- **D2** (v3.1): one-click GitHub connection per project, risk dialog, scope
  shown or marked unverified, existing GitHub projects kept connected with a
  one-time notice, new projects not connected (4.5).
- **D3:** KT-968 in 0.15.2 with the residual risk in the advisory (already
  tagged by the 0143-scope decision).

## 9. Implementation status (0.14.3)

**Layer A — shipped (KT-1006, KT-1013).** `backend/src/core/child_env.rs` builds
the environment of every process Kronn starts on a caller's behalf: agent CLIs
on the direct route and the Claude/Codex adapters (`try_spawn`), native ACP
agents (`native_command`), the task-worker auth probes, the project and
discussion exec routes, workflow Exec steps (setup included), workspace
lifecycle hooks, Quick Exec (task validations included) and the API-call
credential CLIs, and every `git` process (`core::cmd` gives git its own policy:
the base allow-list plus git's identity, config and prompt variables, never a
repository selector), since a repository's hooks, filters and drivers run
inside git. Each path has a test that inspects the final environment;
the seal runs after every other `.env()` of the launch. Agents
under Docker run in the backend container through the same `try_spawn`; there
is no separate container spawn path. Each child starts from `env_clear()`, gets
the reviewed allow-list (process essentials, temp dirs, proxies, TLS stores, XDG
dirs, SSH agent socket, toolchains, Windows essentials), its own agent's
documented variables, then the launch's values (provider key for this agent
only, discussion/room/workflow/task contexts, `KRONN_BACKEND_URL`, MCP
references, the bridge token). A final seal drops `KRONN_AUTH_TOKEN`,
`KRONN_ENCRYPTION_KEK`, `KRONN_KEK`, other agents' provider keys and any
secret-looking name nobody granted. `main.rs` no longer exports
`KRONN_AUTH_TOKEN`; an operator-set value is mirrored into the config and
removed from the process environment. GitHub variables are never inherited:
`core::github_connection::env_for_launch` (§4.5) adds them for a connected
project only, on every route (native ACP, Exec steps, Quick Exec runs, exec
routes); workspace hooks and Kronn's internal Quick Exec callers (task
validations, probes) carry no project and get none.
Native ACP agents now receive their configured key and their room and workflow
contexts (KT-1013).

*Native ACP runtimes run only with full access (0.14.3).* OpenCode, Vibe,
GitHub Copilot, Gemini CLI and Kiro load repository code before any permission
check: OpenCode project plugins and LSP commands, Vibe project tools imported at
load, Copilot hooks and workspace MCP servers, every runtime's MCP servers at
initialisation. A per-tool broker or a Kronn-owned config cannot stop that, so
no restricted mode is offered: `runner::start_agent_with_config`, through which
every route launches (discussions, rooms, workflow steps, Quick Prompts,
summaries, audits, resume), refuses such a launch unless the agent's own
`[agents.<agent>] full_access` setting, read from the saved configuration at
that moment for the agent actually launched, is on, before anything is spawned
(the runner then launches with full access, whatever the route passed);
`AcpJsonRpcTransport::spawn_native` refuses unless both its caller's value and
the saved setting are on; model discovery and Copilot's account preflight read
the setting before starting the CLI, and the worker catalogue starts no Copilot
probe at all. Version detection (`<cli> --version`) runs no prompt. No boolean a route passes counts
for these agents: not an audit's hard-coded full access, not a value cached at
the start of a run, not a workflow reviewer's author's; a workflow reviewer
otherwise runs with its own agent's setting. Kronn never writes the
setting. The ACP broker still answers their permission requests (full access:
everything inside the project scope, never a real secret file); it trusts
`rawInput` identities only on opt-in, which no runtime gets, and only the exact
bridge id the runtime registered. Copilot receives the bridge through
`--additional-mcp-config` under a per-launch name with `kronn-internal`
disabled; a project server named `kronn-internal*` is dropped. Known
limitation: these agents are unavailable for restricted work; the 0.15 plan is
a per-launch isolated runner (own mounts, credentials and network).

*Spawn inventory.* The compiler enforces it. `core::cmd::{async_cmd,sync_cmd}`
take a `ChildRoute` and build the environment before returning the command
(`git_cmd`, `async_git_cmd`, `tool_cmd`, `sync_tool_cmd` are shorthands); a
spawn without a route does not compile. `backend/clippy.toml` refuses
`std::process::Command::new`, `tokio::process::Command::new`, the `open`
crate's functions (`open::commands`/`with_command` included) and libc's
`fork`/`clone`/`exec*`/`fexecve`/`posix_spawn*`/`popen`/`system`/`syscall`
outside `core/cmd.rs` (test code excepted), which also covers aliases and
function pointers (`forkpty`, `rfork`, `execveat` and `execvP` included,
platform-specific ones marked `allow-invalid`); `desktop/src-tauri/clippy.toml` holds the desktop crate to
the same rule, plus `tauri_plugin_shell::Shell::{command,sidecar,open}`,
`AppHandle::restart` and `tauri::process::restart` (its `caffeinate` and
login-shell PATH probe use the Tool route), and CI runs clippy on both
crates. The test `clippy_spawn_ban_bypasses_are_exactly_these` lists the
`#[allow]`/`#[expect]` sites of both crates (the lint, its old name
`disallowed_method`, the `style` and `all` groups, and `warnings`) and
refuses a crate-wide override in either `Cargo.toml` `[lints]` table or in
`.cargo/config` (rustflags `-A`, `--allow`, `--warn`, `--force-warn`,
`--cap-lints`, an `[alias]` named `clippy`, an `[env]` key starting with
`CLIPPY_`, a `build.rustc-wrapper`), parsing both files as TOML the way Cargo
does, with `-` read as `_` in lint names. The system opener goes through `cmd::open_in_system`
(Tool route). A caller that adds values after construction seals again.
Routes beyond the agent and exec ones:

| Route | Inherits beyond the base allow-list | Used by |
|---|---|---|
| `Git` | git identity, config location, prompts | every `git`, git inside WSL (`scanner.rs`) |
| `GitHost` | the above plus `GH_CONFIG_DIR`, `GH_HOST`, `GLAB_CONFIG_DIR`, `GITLAB_HOST`, `GL_HOST`; `gh` also gets the connected project's GitHub variables (`env_for_launch`), nothing else | PR creation and lookup (`api/git_ops.rs`), `gh auth token`, GitLab discovery |
| `DependencyCheck` | Go, Bundler/rbenv, .NET/NuGet, Poetry and Composer locations (proxy, cache, home) | `core/dependency_updates.rs` package managers and Renovate |
| `Docker` | `DOCKER_*`, `COMPOSE_*` that do not look like a credential | project `docker compose`, Composer through Docker |
| `QuickExec` | nothing | Quick Exec, task validations and their `cargo metadata` |
| `Tool` | nothing (ccusage also gets `CLAUDE_CONFIG_DIR`) | agent install/uninstall and the Kiro installer, RTK, ccusage, `wsl.exe` lookups, Tailscale and network probes, `caffeinate`, `launchctl`/`sysctl`, `hostname`, `kill`/`taskkill`, `id`/`chown`, stream lifelines |

No registry token is inherited by a dependency check, nor `GITLAB_TOKEN` by
`glab`: a repository's config could print it. Both read their own config file
or login instead, which the base allow-list keeps reachable (`HOME`, XDG).

*Authenticated push.* `git push` takes its token from the project's §4.5
connection (`env_for_launch`), never from an MCP config, and only for a
GitHub remote, pushed to its credential-free HTTPS URL. The token travels as
an `http.https://github.com/.extraHeader` through `GIT_CONFIG_*`, never in an
argument or a variable named after it, and that push runs with hooks off
(`core.hooksPath=/dev/null`, `--no-verify`), no credential helper (a
repository's could receive it) and TLS verification forced. Other remotes,
or a project not connected, push with the user's own credentials.

Probes are built from an allow-list too. Version and model discovery and the
`npx --yes <pkg> --version` runtime probe use `cmd::discovery_cmd(program,
family)`: the agent family's route (so a CLI still reads its own login: home,
XDG and its config directories such as `CLAUDE_CONFIG_DIR` or `CODEX_HOME`)
minus every credential it would inherit (provider keys, GitHub variables,
secret-looking names), started in the temporary directory. A CLI
authenticated only by a provider key exported to Kronn therefore reports no
models; its configured key reaches it on a real launch. The document sidecar
uses the Tool route plus the operator's own `KRONN_DOCS_*` and `PYTHON*`
settings. A credential under a name no list knows (`MYSQL_PWD`,
`DATABASE_URL` with userinfo, `*_PASSPHRASE`, `SENTRY_DSN`) reaches none of
them.

*Desktop webview helpers.* On Linux (WebKitGTK) and Windows (WebView2) the
system webview starts its own helper processes with the desktop's process
environment, outside `core::cmd`. The desktop therefore keeps only a reviewed
allow-list in its process environment and withholds everything else at start,
before any thread or window (`child_env::withhold_process_environment`, after
the admin token and the key override). The allow-list is the base list
(PATH, HOME, locale, temp dirs, proxies, TLS stores, XDG directories,
toolchains, Windows essentials), display and session plumbing (`DISPLAY`,
`WAYLAND_*`, `XAUTHORITY`, `DBUS_*`, `DESKTOP_SESSION`, AppImage's `APPDIR`
and `LD_LIBRARY_PATH`), toolkit and runtime prefixes (`XDG_`, `GDK_`, `GTK_`,
`GIO_`, `GST_`, `WEBKIT_`, `WEBVIEW2_`, `LIBGL_`, `MESA_`, `QT_`, `SNAP_` and
`SNAP`, `TAURI_`, `RUST_`, `DYLD_`…), never a credential-looking name. No
`KRONN_*` setting stays live (a webhook URL is a secret whose name is not):
Kronn reads them, `KRONN_USE_KEYCHAIN` included, from the withheld set. A
credential under any name, and any name that is not Unicode, is withheld.
Every environment read in Kronn goes through `child_env::var` / `var_os` /
`vars_os` (live value, else the withheld one) and every write through
`child_env::set_var` / `remove_var`: once the desktop withholds, a name off
the allow-list is set into the withheld set, never live, and a removal drops
it from both. A live write is allowed only before any thread exists (`setenv`
races C readers such as glib and `getaddrinfo`): the desktop enriches `PATH`
in `main` before withholding, and values set once threads run
(`KRONN_BACKEND_URL`, the sidecar paths) go through `child_env::set_overlay_var`,
which never writes the live environment. Both clippy files refuse `std::env::var`, `var_os`, `vars`,
`vars_os`, `set_var` and `remove_var` outside `child_env`, and libc's
`getenv`, `secure_getenv`, `_NSGetEnviron`, `setenv`, `unsetenv`, `putenv`
and `clearenv`, so no read can miss a withheld
variable. Child routes see
withheld variables through the same overlay; names compare case-insensitively
on Windows. The relaunch below gets them all back.

One declared exception remains, and only on the desktop: the app relaunching
itself (`desktop/src-tauri/src/main.rs::self_restart_command`, through
`cmd::full_env_sync_cmd(program, FullEnvReason::SelfRestart)`). It is Kronn
itself: it keeps its environment and working directory (withheld credentials
included), loses the forbidden names, and gets two of them handed back: the
operator's key override and the operator's `KRONN_AUTH_TOKEN` (with the key
locked, that environment value may be the session's only token). The test
`full_env_cmd_sites_are_exactly_the_declared_exceptions` checks it is the only
call site in either crate, and `both_clippy_files_ban_the_same_spawn_entry_points`
that every Tauri restart entry point (`AppHandle::restart`,
`AppHandle::request_restart`, `tauri::process::restart`) is banned.

The MCP probe is no longer an exception: a server's command may come from a
repository's `.mcp.json`, so the probe starts it with a built environment (base
allow-list plus that server's configured values, `api/mcps.rs::mcp_probe_command`).
An operator-set `KRONN_ENCRYPTION_KEK` (and the legacy `KRONN_KEK`) leaves the
process environment at start, like `KRONN_AUTH_TOKEN`; the key is kept in
memory (`keyvault::take_env_kek`). Residual: removing a variable edits only the
variable list, not the exec-time environment block, which keeps both values
readable by same-user processes for the process lifetime (see §2); the desktop
relaunch re-creates the key override and the operator's `KRONN_AUTH_TOKEN` in
the new process's block. Kronn warns at
start when either came from the environment (`config::warn_secrets_taken_from_env`).
Scrubbing the block in place was not done: it needs a raw pointer write into
memory libc owns, and it can only be proven on Linux, which this release's
tests do not run on a Linux host.

The exec routes run without a shell (no variable, `~` or glob expansion), drop
`env`, refuse `find -exec/-delete/…` and `git --no-index/--output`, and refuse
any path argument of `cat`, `head`, `tail`, `find`, `stat`, `grep`, `rg`, `wc`,
`du`, `file`, `tree` and `ls` that resolves outside the project, symlinks
followed (`core/fs_guard.rs::resolve_contained_read`).

**Layer B, bridge token — shipped (KT-1006).** `backend/src/core/bridge_token.rs`.

*Lifecycle.* Every agent launch gets a random 256-bit token (`kbt_…`), held only
in memory, including a launch that owns no discussion, execution or run (that
token reads the global catalogues and nothing else); a launch whose token cannot
be minted does not start. The token is bound to the launch's discussions, task
execution and workflow run, else to its declared project, and its project is
frozen on first use. On every call, every discussion it owns (its launch's and
the ones it created through `disc/create` or `media/generate`), its execution
and its run are re-read: all must still exist and sit in the frozen project.
One of them deleted, or moved to another project, kills the token. It also dies
when the launch's process handle is dropped, when the launch is cancelled, after
12 hours whatever happens, and on restart. The operator token is compared in constant time on
the HTTP and WebSocket paths. The bridge reads `KRONN_BRIDGE_TOKEN` first and
falls back to `KRONN_AUTH_TOKEN` for host sessions.

*Requests.* A token is accepted only on `BRIDGE_ROUTES` (derived from the bridge
script; `backend/scripts/test_bridge_routes.py` fails on drift either way), and
the agent library's write routes are listed but never granted, except a
custom skill's creation and update, scoped like a Quick Prompt's (deleting or
restoring a skill stays human). Every id is
read wherever the request names it: declared path parameters (undecodable ones
refused), the query, any depth of the JSON body, and the workflow an import
carries in `content`. *Default deny on id fields*: a key that looks like an id
(`id`, `ref`, or a name ending in `_id`, `_ids`, `_ref`, `_refs`,
`_reference`) is refused unless it is in `ID_KEYS` with a resolver, in the
reviewed `PLAIN_ID_KEYS` (a caller's own session, idempotency keys, model and
library ids, git refs), the own `id` of a step, option or DoD item, or inside a
caller's own data (`OPAQUE_KEYS`: an external API body, a dataset, a schema);
the keys of a caller's own maps (`USER_KEYED_KEYS`: template variables, an
external API's path, query and headers, per-step choices) are names, and only
their values are walked; the query follows the same rule. A value that reaches
Kronn through a template is checked where it is rendered: a PublishPageData
page or an Agent step's room named through a template must, once rendered,
belong to the run's project (or be project-less for a project-less run), on
every run whoever triggered it. A literal page or room id is the workflow
author's choice and is used whatever its project. On a token's workflow save,
update or import, a step's `page_publish.page_id` and `room_id` are what the
workflow will write into: each must belong to the token's project and to no
other, so a token never saves a literal shared or foreign page or room. A
page slug never looks like an id, and a page is resolved by id before slug. In an import, only the resources the bundle
lists are internal, per kind (`workflow.id` and `referenced_workflows` for
workflows, `referenced_quick_prompts`, `_quick_apis`, `_quick_execs`,
`_pages`); a room, config or connection is never internal. A non-JSON body is
refused, and so is a write with a body and no Content-Type (only the
context-file upload is multipart). Ids are resolved the way the handler
resolves them (`KT-12` references, an execution named by its task, an offer
through its execution, an invite or resume credential to its room; a message,
file, dispatch, CLI session, workspace, orchestration run or proposal as its
discussion; a media job as its discussion or project; an audit run as its
project) and an id that resolves to nothing is refused. A refusal names the
kind, never the other project's id. Then:
- *shared resources* (project-less, serving every project, or several projects)
  may be read, never written; a write needs a resource that belongs to the
  token's project and to no other; a project-less discussion or workflow run is
  private to its own launch (a run's project is its own, never its workflow's
  current home); run lists, their state filter and pages, and a workflow's
  `last_run` only consider runs of the token's project or its own run, in SQL
  before any limit, and so do the duration estimates of workflow trigger, run
  status and wait; a Quick Prompt's estimate counts only launches in the
  caller's project (a bridge token's, or an in-process agent's); an in-process agent's workflow list takes its `last_run`
  from its own project's runs; an
  MCP config linked to projects and opted into General serves those projects
  and project-less tokens, as the plugin overview shows;
- *effects* need the token's project, or a shared resource on a route whose
  handler runs it for that project (workflow, Quick Prompt and batch triggers
  get the project added; Quick API, Quick Exec and `agent-api/call` read the
  token's project in the handler and refuse a config it cannot see); a
  project-less token runs only project-less resources; effects are logged with
  the token id;
- *projects*: a created resource is forced into the token's project, an update
  cannot clear, change or widen its project, and a workflow may be scoped to the
  token's project only (`null` or `Projects:[bound]`); an agent's workflow save
  stays in that project and never approves script content (KT-918);
- *sessions and invites do not cross projects* (deliberate rule): every route
  in `SESSION_KEYED_ROUTES` (peer-join, peer-resume, orchestrator-return-resume,
  peer-leave, the workspace and its history lease, disc/create, link, unlink,
  transfer-session, accept-offer, find_by_session, session-status) resolves the
  room its credential or session names first and refuses one outside the
  token's scope (peer-join also checks every room where the named session is
  active, since joining ends it there); a write whose session resolves to no
  room is refused, and a
  token never forces a session reassignment. Binding a session (link, a
  disc/create naming one) needs every room it is bound to or runs in to be the
  token's own, and peer-leave ends only a session the launch joined itself. The
  gate and the handlers read a named session through one normalisation
  (`db::discussion_sessions::named_session`: surrounding whitespace dropped), so
  a padded name reaches the same row on both sides. Any other route naming a joined
  session needs that session's room visible. A test lists every request type
  carrying a caller-supplied session; a new one fails until reviewed. An
  invite for another instance's room is refused;
- *a saved Quick Exec* (`quick_exec_id`) is a resource: an import validates the
  ones it does not bundle like a create does, and a run refuses one of another
  project; a token's learning proposal is forced into its project and never a
  preference; its media generation without a discussion creates one in its
  project, which the token then owns;
- *planning*: a token's planning write is recorded as an agent's, whatever
  actor it names; a `kronn-plan-action` fence posted in a room may only touch
  tasks of the room's project and of no other (an item naming another
  project's task, or a task shared with one, is refused on arrival and again
  at apply), a created task lands in the room's project, and the card
  names that project.

*Responses.* Every response is scoped, whatever the verb and its shape (an
`ApiResponse` through its `data`, any other JSON body as a whole): an object
naming any resource outside the scope, at any depth, is dropped from its list
(only the count paired with that list follows) or refused when it is the
response itself; an object naming an id that resolves to nothing is hidden. A
workflow export is all or nothing: one bundled dependency outside the scope
refuses it. The plugin overview shows a token only the configs its project
may use, that project's customised contexts, and no server detected in
another project; a page's feeding workflows are scoped like a workflow list. The discussion list, the task
list and the discussion search filter in the query, so pages stay full.

The WebSocket bus refuses a bridge token (403) and any credential other than the
operator token (401); without a credential it keeps loopback trust. The bearer
scheme is matched case-insensitively, a bridge token in any other
Authorization form is refused, and the routes answered before the gate for
remote peers (claim-by-token, fetch-file) refuse a bridge token. Any bearer
that matches neither the operator token nor a live bridge token is refused
outright, never downgraded to loopback trust. Not covered by an agent's
environment any more but still inheriting the desktop's own: the self-restart,
the one declared exception of the spawn inventory above.

**Deferred to 0.15 — the residual path, stated plainly.** Loopback requests
*without* a token keep today's trust. An agent on the same machine can drop its
bridge token and call any route from `127.0.0.1`, secret-class routes included
(reveal, export, recovery, exec). What 0.14.3 removes is the admin token and the
key from the agent's environment, the exec routes' environment and file dump,
and every route outside the bridge's list for a token-bearing caller. On an
instance with strict localhost or LAN exposure, the agent no longer holds a
credential that opens the API. The per-action human proof (layer B, second
half) closes the loopback path in 0.15.

**WebSocket bus and federation (KT-1033).** `/api/ws` admits a browser only
from an exact frontend origin (listening port, gateway ports, configured
domain, Tauri webview, the dev UI under `kronn start-dev`, the operator's
list), and never treats a client without `Origin` as the frontend. A local
process, an agent included, can still forge an allowed `Origin` and get the
bus under loopback trust, as it reaches the HTTP API; strict localhost
requires the operator token for both. The frontend sends the token as a
`kronn.auth.<base64url>` WebSocket subprotocol, never in the URL; `?token=`
from older clients is still read and kept out of the backend span and the
gateway access log. Federation frames travel only between the members of a
shared discussion, checked in the same DB call as each write; a peer's
attachment is staged and published only after that check, and a file served
to a peer is re-checked right before its bytes leave. Federation (`p2p_enabled`) is off by
default. A peer proves who it is with a per-contact random secret exchanged at
pairing (KT-1650), kept hashed on the verifying side and compared in constant
time; the invite code is only the contact's public address and no longer
authenticates anyone. Contacts made before that must re-pair. See
[P2P contact pairing](../architecture/p2p-contact-pairing.md).

**Real probe for the human.**
1. Start a Claude discussion on a project, with Kronn running natively.
2. Ask Claude to run `env | grep -E 'KRONN|_API_KEY|_TOKEN'`.
3. Expected: `KRONN_DISCUSSION_ID`, `KRONN_BACKEND_URL`, `KRONN_BRIDGE_TOKEN`
   (a `kbt_…` value), Claude's own key only if one is configured in Kronn, the
   the GitHub token only if the project is connected; never `KRONN_AUTH_TOKEN`,
   `KRONN_ENCRYPTION_KEK` nor another provider's key.
4. Ask Claude to call a room tool (`disc_meta`, then `disc_append` a short
   line): both work.
5. Ask Claude to `curl -H "Authorization: Bearer $KRONN_BRIDGE_TOKEN"
   http://127.0.0.1:3140/api/config/export`: expect HTTP 403.
6. After the turn ends, the same `curl` with that token value on
   `/api/discussions` answers 401.

**Outbound HTTP — shipped (KT-1039).** `backend/src/core/safe_http.rs` is the
one transport for requests whose destination a user, a plugin spec, a
provider payload or an agent supplies. A `SafeClient` resolves names through
its own resolver: the answer is classified by `safe_http::is_global` (one
rule; IPv4-mapped, IPv4-compatible, NAT64 and 6to4 forms count as their IPv4
host; IPv4 follows the IANA special-purpose registry, and IPv6 must be in
2000::/3 outside that registry's non-global blocks, so loopback, private,
link-local, shared 100.64/10, documentation, benchmarking, reserved,
unique-local, local-use NAT64, SRv6 and Teredo are refused), a host with any
refused answer is refused, and the connection uses exactly the checked
addresses, so a second DNS answer cannot reach the socket. Literal-IP URLs
are checked by the same rule before every send and every hop; proxies are
off. A `SafeRequest` can only leave through that checked `send`. Redirects
are either followed by reqwest on the same origin only, or by
`send_following`, which re-checks each hop (5 at most), refuses an https→http
downgrade, a hop off the plugin host and any cross-origin hop that would
resend a body (307/308 always, 301/302 on PUT and other non-POST methods),
and on a cross-origin hop drops every header and query key the plugin, the
step or the webhook supplied (whatever its name, `User-Agent` included).

| Client | Policy |
|---|---|
| ApiCall: every page, retry and hop (`workflows/api_call_executor.rs`) | public; `send_following` pinned to the plugin host |
| OAuth2 client credentials and token exchange (`core/oauth2_cache.rs`) | public; same-origin redirects only |
| Notify (`workflows/notify_step.rs`) | public; `send_following`, every configured header is a secret slot |
| Gate webhook (`workflows/runner.rs` `fire_gate_webhook`) | public; same-origin redirects only |
| Media asset download (`agents/media_runner.rs`) | off the configured origin: public, `send_following`; on it: configured, same-origin only |
| Remote MCP probe, SSE and streamable (`api/mcps.rs`) | configured (the operator's URL may be local); same-origin only |
| Page `web_fetch` (`api/agent_workspace_tools.rs`) | public; redirects reported, not followed |
| GitHub tracker (`workflows/tracker/github.rs`) | public; same-origin only |
| Peer attachment fetch and remote join (`api/federation.rs`, `api/disc_invite.rs`) | configured (the address in the contact's pairing code: loopback, or a declared TLS proxy); redirects never followed |
| Repository discovery, GitHub and GitLab (`api/discover.rs`) | configured (a self-hosted GitLab may be local); same-origin only; a token only goes to the host it was configured with, never an imported host with the process token |

What comes back is scrubbed by value (`core/secret_scrub.rs`, KT-1035): an
API call builds one set from every value it takes from the env or the
credential store, wherever it lands, except the public config values (KT-1249:
masking a base URL rewrote the links of the data handed to the next steps),
the resolved auth (Basic decoded) and its default headers, and carries it through the success
output, summaries, errors and the call log. Each value is masked raw,
URL-encoded, hex, base64 and JSON-escaped, and in the forms the `url` crate
itself gives it written raw in a path (alone and glued inside a segment, whose
dot segments resolve differently), in a raw query, as a form-encoded query
value, after a query round trip (`query_pairs()` written back by
`query_pairs_mut()`, as `strip_query_keys` does on a cross-origin redirect and
link-header pagination does: `AbC+dEf/ghIJ==` is resent
`AbC+dEf%2FghIJ%3D%3D`), in a fragment, and in the user info as password, user
name or the whole user info (KT-2007: url 2.5.9 sends `bot1:Ab^c` as
`bot1:Ab%5Ec` and a password `P@ss!word1` as `P%40ss!word1`, neither raw nor
fully escaped), and as a host label (a non-ASCII value is sent in its IDNA
form `xn--…`; an ASCII value adds nothing), case-insensitively from 8
characters, before truncation; shorter ones only as whole tokens, a short form
holding a percent escape also with lower-case hex (`a:b%5Ec` echoed
`a:b%5ec`). Every form
is also masked without its trailing slashes (`build_url` trims them off a base
URL); a value made almost only of slashes (`a///////`) then gives a trimmed
form of one byte, masked only as a whole token, like any short value. A value
stored pre-encoded (`Abc%5Edef%3Aghi`) is masked decoded
too, with its own forms, when the decoded value is 8 bytes or more. A tab or a
newline inside a value is removed by the parser and every form follows it; the
one limit left is a form that falls under 8 bytes once they are gone, masked
then only as a whole token. The 8-byte floor is kept on purpose: it keeps
short generic text out of the masks applied anywhere in a word.

Two sets come out of a call's values. The call set (`call_secrets`) holds
everything above and scrubs what a successful call hands on: the data of the
response, and every text below. The diagnostic set (`diagnostic_secrets`)
adds the path segments of a masked env value that is a URL with a path (a
webhook URL used as a base URL), serialised and decoded, each from 8 bytes:
a server answering « bad token Bsec^rettoken99 » echoes one segment alone. It
scrubs only what describes a call: an HTTP error excerpt, a transport error,
the summary line (scrubbed before it joins the data), the logged error, the
whole output of a failed step, a refused call, a Watch poll error, the auth
refusal recorded on a connection and a token check's detail. It never
scrubs the data of a successful response, where a segment's word
(`services`, `customers`) is ordinary data and its links are built on it.
Known limit: a 2xx body that echoes a path token alone is handed on as it is;
the remedy is a bare origin in the env value and the path in the endpoint.
The assistant conversation guard (`ApiCallSecrets` uplink) keeps the call
set: a conversation about an API names its path words.
[src: file: backend/src/workflows/api_call_executor.rs:315-333#diagnostic_secrets]
[src: file: backend/src/workflows/api_call_executor.rs:335-363#url_path_secrets]
[src: file: backend/src/workflows/api_call_executor.rs:189-197#url_path_secrets@use]
[src: file: backend/src/workflows/api_call_executor.rs:819-821#diagnostics]
The request line a summary or an error
prints (`redact_url_query`) is the URL as sent: only the value of a
secret-named query key and the user-info password become `***`, every other
byte is kept as `url` serialised it, so a registered form still matches. A
part `url` hands back serialised is added decoded too, the value a server
echoes: a URL value's password always, its user name (each form on its own
length: `user` would rewrite every `"user"` key), query, fragment and
each query value from 8 bytes (a shorter one, `v=1` or `%7B%7D`, would mask
every `1` or `{}` of the JSON handed to the next step), its path segments in
the diagnostic set only, and a webhook's path
tokens, password and user name (each form of the user name gated on its own
length). A query value is added form-decoded (`query_pairs()`, a `+` read as a
space), as written in the URL and percent-decoded (`AbC+dEf/ghIJ==` is echoed
as written, `url` hands it back as `AbC dEf/ghIJ==`). A pair with no `=`
(`?a=1&SecretToken`) counts as a value whole (`query_pairs()` hands it back as
a key with an empty value), and a value holding `;`, which no parser splits,
also adds its `;`-separated pieces raw and percent-decoded: the first under the
caller's rule for a value, each later one from 8 bytes
(`token=AbC+dEf/ghIJ==;v=1` masks the token alone, not `v=1`), and a later
piece that is itself `key=value` (`v=1;token=AbCdEf123456`) also adds what
follows its `=`, from 8 bytes. A bare token is added form-decoded too
(`query_pairs()` hands it back as a key: `?AbC+dEf/ghIJkl` is read
`AbC dEf/ghIJkl` by a server that parses the query as a form), under the
caller's rule for a value. A path segment holding `;` (matrix parameters,
`/hook/AbCdEf123456;v=1`) adds its pieces the same way, every one from 8
bytes, for a webhook and in the diagnostic set (`literal_query_values`,
`bare_query_tokens`, `add_semicolon_pieces`). A URL value's whole query and
fragment are added only from 8 bytes like its other parts (`?ok`, `#id` would
rewrite every `"ok"` or `"id"` key); the whole URL value is registered as
written and as `build_url` serialises it (an empty query before a fragment:
`/v1?#id`), so the request line still hides it. An `Authorization: Basic`
value, an API call's or a webhook's, adds the password and `user:password` it
decodes to, the scheme matched in any ASCII case (`add_basic_authorization`).
The notify step builds its set as soon as the URL parses and scrubs every
text it returns with it, the send and public-IP failures included (they carry
a host, never a path, query or header value: the scrub is a guard). The
off-origin `Link: rel="next"` warning logs the next and base URLs scrubbed by
the diagnostic set after `redact_url_query` (`off_origin_log_urls`).

Limits of scrubbing a URL value by its parts. A part is split on `/` (path),
`&` and `=` (query) and `;` (both): a token glued to other text inside one
component by any other character (`,`, `|`, `:`) is masked only together
with that text. A non-ASCII value glued inside a host label
(`https://api-{TENANT}.example.com`) is not covered: Punycode encodes the
whole label, so the IDNA form of the value alone does not match; only a value
that is a whole label is. A non-secret query value of 8 bytes or more inside
a URL value (`?mode=production&token=…`) is masked in the data of a
successful call too (`production` becomes `***`): scrubbing by value cannot
tell which pair is the credential; the remedy is the one for the path, a bare
origin in the env value and the parameters in the endpoint. A part under 8
bytes (user name, query value, whole query, fragment) is not masked alone,
the password excepted. A successful token response is never quoted. Stored text from before this (call
log, run detail and MCP `workflow_run_get`, MCP run status) gets URL
query/userinfo stripping and the heuristics of `core/redact.rs` only;
value-based scrubbing of legacy rows is impossible because their credential
context is gone.

That read-time pass runs once per text while its result is held (KT-2285).
The run detail and the MCP run status keep it in memory under the SHA-256 of
the stored text, at most 32 MiB in all, the least recently read leaving first,
so a client polling a run masks a step output again only when it changed or
was evicted; the result is the same bytes as an uncached pass, computed on a
blocking thread rather than the runtime's. The call log masks a row's texts on
a blocking thread before the database closure that writes it, and the rows it
reads after the closure that read them. An agent's reply, a streaming
checkpoint and a step's Artifact page are masked on a blocking thread too, and
handed to their closure beside the exact text each came from, never through
the shared memory: the closure uses a result only for that same text. A text
no caller masked ahead (other agent messages), or one the discussion's value
scrub changes inside the closure (a lent value, an assistant conversation's
credentials), is still masked there.
[src: file: backend/src/core/stored_redaction.rs:51-68#redact_memoized]
[src: file: backend/src/core/stored_redaction.rs:89-145#AgentOutputAhead]
[src: file: backend/src/db/api_call_logs.rs:117-131#of_call]
[src: file: backend/src/db/api_call_logs.rs:135-149#Unmasked]

A config value is public only under one of two rules; everything else stays
masked, and no name heuristic ever makes a URL public (a path can hold the
secret: Slack, Discord, Teams, Telegram webhook URLs):

1. the key is declared `public` in `api_spec.config_keys` AND the server is a
   registry one (`McpSource::Registry`). A bundle import clears the flag
   (`plugin_portability::without_public_flags`) and a custom API never sets it,
   so only registry code can grant it (today `JIRA_URL`). Every declared value
   is checked, whatever its shape: none of the credential markers below, and a
   value holding `:` or `/` must pass the raw URL check below (so
   `https:user:SECRET@host`, `https:host?token=…` and `host;SECRET` are masked
   even without a `/`);
2. the value is the plugin's base URL (`{KEY}` in `base_url`) and a bare
   origin: http(s) scheme, host and optional port, an empty or `/` path, none
   of the credential markers below (`https://acme.atlassian.net`). A
   webhook base URL (`{SLACK_WEBHOOK_URL}`) has a path, so it is masked.

The URL check (`is_credential_free_url`) decides on the RAW text, never on a
parsed URL: `Url::parse` resolves `..` and `%2e%2e`, so
`https://hooks.slack.com/SECRET/..` would otherwise look like a bare origin.
After the authority there must be nothing or exactly `/`; a declared URL may
keep a path but with no `.` or `..` segment. The authority is ASCII host
characters only (letters, digits, `.`, `-`, `_`, and `:`, `[`, `]` for a port or
IPv6 literal). The credential markers (`has_credential_marker`), never accepted
in any public value: user info (`@`, `%40`), query, fragment, `;`, a backslash,
whitespace or control characters (the parser strips tabs and newlines),
percent-encoded `.`, `?`, `#`, `;`, `\`, and any non-ASCII character (zero-width
space, soft hyphen, U+2215, ideographic full stop U+3002 fold into the host or a
separator once IDNA has run).

By design, a secret subdomain (`https://<id>.m.pipedream.net`) is public when
it is the plugin's base URL: a bare origin cannot be told from a tenant name.

A masked value that parses as a URL also masks its user info, query, each
long query value, fragment and normalised form (`add_url_parts`; its long
path segments in diagnostics only, `url_path_secrets`): URL
normalisation turns a pasted `http:host?token=SECRET` into
`http://host/?token=SECRET` in the request line, which the raw text alone
would not match (the password of a pasted `http:user:SECRET@host` is also
printed `***` by `redact_url_query`).

An auth key is never public, declared or not: Basic user and password, API key,
bearer, OAuth2 client id and secret, token-exchange credentials and a
`CliToken` fallback key. Logs and summaries share the same set, so they show
public config unmasked too.
[src: file: backend/src/workflows/api_call_executor.rs:365-453#add_url_parts]
[src: file: backend/src/workflows/api_call_executor.rs:455-483#is_public_config]
[src: file: backend/src/workflows/api_call_executor.rs:498-512#has_credential_marker]
[src: file: backend/src/workflows/api_call_executor.rs:448-484#is_credential_free_url@use]
[src: file: backend/src/workflows/api_call_executor.rs:552-576#auth_env_keys]
[src: file: backend/src/api/plugin_portability.rs:769-778#without_public_flags]

Every automatic disable is recorded on the workflow (reason, who, when, a
short summary; migration 223) and listed on the Automations page for review;
`GET /api/workflows/auto-disabled` and `POST /api/workflows/reenable` are
human-only (a bridge token is refused), and a human enable clears the record.
The review approves the Exec lines it shows and enables their workflows in one
request, `POST /api/workflows/approve-lines` (KT-2152): one strong confirmation
covers the whole list (a code is good once per 30 s step, so one save per
workflow made the owner wait 30 s each). The handler checks the list against
the review before it asks for the code, so a list that moved spends none, then
checks it again in the one immediate transaction that writes: a line gone or
changed, or a new waiting line in a named workflow, refuses the whole list with
`changed_meanwhile` and nothing is approved or enabled. Each workflow is saved
as the human save of `PUT /api/workflows/{id}` with the proof given
(`prepare_update` then `write_prepared`), so every rule of that save applies.
An agent-marked request is refused, and a bridge token is refused before the
code it carries is spent (`PERSON_ONLY_ROUTES`).

Exactly the lines seen are approved. A line's `approval_hash` is its
workflow, step, chain, phase and structure (step type, program, each
argument, pinned scripts; `workflows::readiness::approval_hash`), never its
printed text, so `["show", "plan"]` and `["show plan"]` are two lines. Each
shown line is matched to the one stored step it was read from by that hash: a
chain where two steps share the name is refused (`approval_step_ambiguous`)
rather than guessed, and a step that also waits on a script pin
(`exec_script_files` with no hash) is refused (`approval_needs_editor`): the
grouped path never pins a script, the workflow editor does. Each prepared save
must keep every line as stored and add an approval to the shown steps only, or
nothing is written.

The proof is bound to the selection, not to the route: this route takes the
code itself (`X-Kronn-Confirm` or `kronn_confirm`), which is single use and
spent on the one request that names the lines (`Strong::require_code`). A grant
is bound to a method and a path only, so one presented here is burnt,
journalled and refused, and the screen sends the code with the request for
this route. The proof's journal line names the selection by a digest of its
lines and of the workflows it enables, with the counts (`selection:<sha256>
lines:N workflows:M`), never a line or a code.

Invalidation acts on the stored workflow, for future runs; a run in flight
is covered by revision pinning (KT-1096, migration 227,
`workflows/run_pins.rs`). A run's first execution freezes its workflow and
every Quick Prompt, Quick API, sub-workflow, skill, directive and profile it
can load, sub-workflows' own dependencies included, in `workflow_run_pins`.
Gate and quota resumes, restarts, rollback steps, sub-workflow children and
BatchQuickPrompt fan-out (chain prompts, and each child's skills, directives
and profiles included) read those rows, never the live definitions. A pinned
run gets its skills and profiles inline in its prompt, not through the shared
native files (`.claude/skills/…`) a project sync can rewrite during its turn. The pin also records how the run resolved its structured `ref:`
fields and its `{{ref:…}}` template values, so a resume never resolves them
again. It records them in each project a workflow runs in: a sub-workflow
reached from two projects reads each project's Quick Prompts and
connections, and a workflow the pin resolved in other projects only is
refused, never read from another project's row. A pin taken before 0.15.4
holds one row per workflow, read only in the first project its walk reached
the workflow in, or anywhere when it resolved nothing; it is refused when
that project cannot be known, as for a sub-workflow run whose root run's pin
is gone [src: file: backend/src/workflows/run_pins.rs:227-262#resolution]. A pinned
dependency deleted meanwhile fails its step with a
clear message, and one absent from the pin is refused. A run whose workflow
an agent's change disabled between launch and first execution is not pinned
and does not start. `run_pins::revision_fingerprint` is the one identity of a
workflow and what it executes, resolutions included; the pin stores and
hashes the same closure, gathered once.

*Known residuals.* A run started before 0.15 is pinned at its next
execution, unless an agent's change disabled its workflow after it started.
Quick Exec sources keep their own approval rule (KT-1017), a TriggerWorkflow
target pins its own revision when its run starts, and a skill, directive or
profile a step inherits from its project is pinned in memory at first use
only. An endpoint that
transforms what it echoes (another encoding, a split, a cipher) defeats any
finite list of forms, and a secret under 8 characters glued inside another
token is not masked. With localhost
trust on (auth off, or `auth_strict_localhost = false`), a local process
without a bridge token is indistinguishable from the human, so it can enable
a workflow as the human can: the same trust model as the HTTP API and the
WebSocket (section 3, row 2). `server.auth_strict_localhost = true` is the
mitigation; positive human authorization for such actions is a 0.15 item
with KT-1034.

Deliberately left on plain reqwest, because the destination is set by the
operator in Settings or in code, never by a request or an agent: HTTP agents
and their probes on a configured connection (`agents/runner.rs`,
`api/ollama.rs`, `core/ollama_registry.rs`,
`core/model_catalog/ollama_discovery.rs`, `api/lite_llm.rs`, `api/nvidia.rs`,
`api/external_api_connections.rs`, `agents/vision.rs`, `api/media.rs`, media
provider calls in `agents/media_runner.rs`); contact probes (`api/contacts.rs`, LAN or Tailscale by design);
fixed hosts (`core/versions.rs`, `api/version.rs`,
`core/github_connection.rs`); the operator's failure webhook (`core/run_notify.rs`); the local docs
sidecar (`api/docs.rs`); the gate auto-approve self-call to `127.0.0.1`
(`workflows/runner.rs`).

**Workflow activation is human-only (KT-1037).** In line with KT-1017 (an
agent's lines wait for a human), an agent never arms a trigger: a bridge
token's create lands disabled and its `enabled: true` is refused
(`api/workflows.rs` `AGENT_ENABLE_REFUSAL`), its update cannot enable and
any change it makes to what an enabled workflow executes (steps, rollback,
trigger, Exec allowlist, actions, workspace, guards, variables, concurrency,
project) disables it, and its change to what a Quick API sends or what a
Quick Prompt runs (or its creation, when it shadows a shared `ref:`) disables
every enabled workflow using it, and so does its change to what a Quick Exec
runs (KT-2212, section 4.6b: the line itself also waits for a human's
activation again); a disabled definition does not run (a
parent refuses a disabled child, manual and TriggerWorkflow launches and the
scheduler skip it, and only a human resumes a disabled workflow's run; a
dependency is matched without resolving anything: every enabled workflow, in
any project, that names its id or holds a `ref:` of its kind with its old or
new slug, or any slug `resource_identities` maps to it, is disabled, in the write's transaction, so no project resolution or
ambiguity can let one through); JSON imports, accepted
agent bundles and proposals land disabled. Only a human request enables.
