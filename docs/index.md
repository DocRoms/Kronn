# Project documentation

This folder is the project's living knowledge base, shared by humans and AI agents alike.

## Entry points

- **[AGENTS.md](AGENTS.md)** — Tiered context loader read by Claude Code, Codex, Gemini, Vibe, Copilot, Kiro and any agent that follows the `AGENTS.md` convention. Start here if you're an LLM.
- **This file (`index.md`)** — Plain landing page for humans browsing the folder. Extend it with whatever helps onboarding.
- [Choose a Kronn tool by goal](operations/mcp-servers/kronn-internal.md#choose-a-tool-by-goal) for practical examples, project scope and actions that require a human.
- **[Release planning](releases/README.md#choosing-a-version)** — How to choose a minor or patch version and when to number a milestone.

## Current release: 0.15.5

- Resume a failed step in the same run. A person authorizes any replay that could
  repeat an external action. See the [release notes](releases/0.15.5-notes.md).
- Let a Claude Code or Codex step edit its run's own worktree below Full access.
  See [workflow access](operations/workflow-read-only-repos.md).
- Read what to check [before upgrading](releases/0.15.5-notes.md#before-upgrading),
  and the [full list](../CHANGELOG.md#0155---2026-12-30).

## Earlier releases

### 0.15.4

- Coordinate CLI, HTTP and local agents across repositories. Full access covers
  the repositories in the discussion. Leaving that mode restores previous grants.
  See [trust levels](architecture/trust-levels.md).
- Inspect tool calls and recorded failures under each reply. Compare agent token
  usage and available costs over a day, week, month, year or all time.
- Retry media generation with the original model and settings. See the
  [0.15.4 release notes](../CHANGELOG.md#0154---2026-12-20).

### 0.15.3

- Workflows decide and compare: a Decide step picks its decision model, a step
  runs shadows whose results can be merged, and each agent card carries one
  "Models and fallbacks" chain per mode. See [shadow runs](guides/shadow-runs.md)
  and the [agent fallback chain](operations/agent-fallback-chain.md).
- Task workers follow the project's own toolchains, keep their work when the
  execution limit stops them, and an integration never targets the owner's
  checkout. See [task orchestration](guides/task-orchestration.md).
- Git on a worker's worktree runs nothing the worker wrote, a possible secret in
  a document is reported, and an export lists what it names and does not carry.
  See the [workflow document audit](operations/workflow-docs-audit.md).
- The backend builds as five layered crates, with size and memory gates in CI.
  See [backend crates](architecture/backend-crates.md) and the
  [0.15.3 release notes](../CHANGELOG.md).

### Previous highlights

- Trust levels (Standard, Trusted, Full access) approve what you trust your
  agents to do at the scope you choose; what a level grants runs under an OS
  sandbox that hides Kronn's data directory, and raising a level or reading a
  secret through the API needs an authenticator code. See
  [trust levels](architecture/trust-levels.md),
  [agent vault protection](architecture/agent-vault-protection.md) and
  [strong confirmation routes](architecture/strong-confirmation-routes.md).
- MCP servers and skills are scanned by fixed rules (hidden Unicode, HTML
  comments, encoded payloads, risky launch settings, tool shadowing), the
  `tools/list` answer is pinned by hash, and each plugin and skill shows what
  was found. No state says "safe", and nothing is blocked yet. See
  [MCP and skill scan](architecture/mcp-skill-security-scan.md).
- A provider quota no longer costs work: the work waits, then returns to its
  original provider, with no silent fallback. See
  [provider quota rearm](operations/provider-quota-rearm.md).
- A room can be granted `code` on another project's checkout, and
  `./kronn start` pulls the published multi-architecture images instead of
  compiling. See [discussion project scope](design/discussion-project-scope.md),
  [install](install.md#published-images-and-source-builds) and the
  [0.15.2 release notes](../CHANGELOG.md#0152---2026-11-08).
- New guides: [the Kronn way](guides/the-kronn-way.md) and
  [auditing a repository](guides/ai-audit.md).
- An Artifact action can run without its card once a human approves it, and
  Kronn ships « Ma Todo », a task board that runs without an agent. See
  [Artifacts](architecture/live-pages.md).
- A workflow run executes only the revision it started with, a stopped run
  keeps uncommitted work, the Security settings take effect, and every save
  says whether the workflow can start. Workflows gain a `Watch` trigger, a
  Kronn timezone and runs without changes that are hidden and purged. See the
  [architecture overview](architecture/overview.md).
- A plugin's API can be limited per agent and per endpoint, a repository
  profile (`kronn/project.toml`) feeds `{{project.<path>}}`, and the
  `kronn-internal` bridge takes requests up to 8 MiB. See the
  [project profile guide](guides/project-profile.md),
  [kronn-internal](operations/mcp-servers/kronn-internal.md) and the
  [0.15.0 release notes](../CHANGELOG.md), with their upgrade notes and known
  limitations.

- Every process Kronn starts gets a built environment, each agent launch gets
  its own bridge token scoped to its project, and secrets leave `config.toml`
  for the encrypted database. See the
  [agent secret boundary](design/agent-secret-boundary.md) and
  [key management](operations/key-management.md).
- Exec trust follows authorship: a run value reaches code only in a few safe
  shapes, and a line an agent writes waits for a human's approval. See
  [workflow agent provenance](operations/workflow-agent-provenance.md).
- The WebSocket checks `Origin`, P2P is off by default, outbound HTTP goes
  through one guarded transport, and only a human turns a workflow on. See
  [auth and TLS](operations/auth-and-tls.md) and the
  [0.14.3 release notes](../CHANGELOG.md).
- An audit on OpenCode or another ACP agent reads the versioned environment
  templates (`.env.dist`, `.env.example`), is stopped by "Cancel" in seconds,
  and records the tokens its steps consumed — in the Full audit and in the
  partial one. See [auditing with an ACP agent](architecture/audit-acp-agents.md).
- Workflows chain and scale: a `TriggerWorkflow` step launches another workflow
  with mapped variables, `concurrency_key` counts the limit per rendered key, and
  `workspace_config.base_ref` starts an isolated run from a fetched commit. See
  the [architecture overview](architecture/overview.md).
- A workflow Agent step with `room_id` is its room's principal without an invite
  token, at every launch and resume. See
  [kronn-internal](operations/mcp-servers/kronn-internal.md).
- `ApiCall` can return an image or another file (`api_response: Binary`) that an
  Artifact displays without opening its sandbox to the network. See
  [Artifacts](architecture/live-pages.md) and
  [de-agentified ApiCall](operations/deagent-apicall.md).
- Anthropic prompt caching through LiteLLM is on by default;
  `KRONN_LITELLM_PROMPT_CACHE=0` turns it off. See
  [token economy](operations/token-economy-0.9.6.md).
- Claude Code sessions launched by Kronn no longer load the workstation's
  auto-memory (`MEMORY.md`); a native discussion keeps it only with
  `KRONN_CLAUDE_AUTO_MEMORY=1`. See
  [Claude auto-memory](operations/claude-auto-memory.md).
- The native-files sync removes only what it wrote (`.kronn/native-files.json`),
  and boot reclaims the clean worktree of an interrupted run after
  `server.interrupted_worktree_ttl_days`. See the
  [0.14.1 release notes](../CHANGELOG.md), including the dark-theme
  accessibility pass and its validation limits.

- HTTP agents can discover, launch and edit Quick Prompts, and author disabled
  workflow drafts. See [HTTP-agent capabilities](architecture/http-agent-capabilities.md)
  and the retained [native Quick Prompt campaign](research/native-qp-litellm-ollama-2026-09-22.md).
- Media generation can select the sole connection for a modality when none is
  supplied. The [seven-model check](research/media-without-connection-id-2026-09-22.md)
  records queued jobs, with no image-generation workers running.
- Text, JSON and log attachments open in the discussion carousel, with a bounded
  preview and the original download. See [UI structure](architecture/ui-structure.md).
- Empty optional workflow inputs remain in execution snapshots; required and
  undeclared variables retain validation. See
  [execution variables](architecture/execution-variables.md).
- Artifacts follow Kronn's theme and no longer reset local state when polled
  data is unchanged. See the [0.14.0 release notes](../CHANGELOG.md) for these
  changes, setup improvements and validation limits.

- Automation variables can reference encrypted project values without copying
  secrets into templates. Launch previews are masked and audited, while each
  run resolves a fresh encrypted snapshot. See the
  [execution-variable architecture](architecture/execution-variables.md).
- Settings includes a local-icon Ko-fi link to support Kronn; the GitHub funding
  declaration is present in the repository, while GitHub-side button activation
  remains dependent on the default branch and Sponsorships configuration.
  [src: file: frontend/src/pages/SettingsPage.tsx#KRONN_KOFI_URL]
  [src: file: frontend/src/pages/SettingsPage.tsx#KronnVersionLinks]
  [src: file: .github/FUNDING.yml:1]
- A configured external API connection is an agent everywhere, not only in the
  router: mentionable, coloured, listed in the worker catalogue with the media
  it can generate, and delegable. Seven symptoms, one cause — see
  [external API connections](operations/external-api-connections.md) and the
  [static-table gotcha](gotchas/known-agents-static-tables.md).
- HTTP agents can generate images and videos. The tools existed for CLI agents
  through the MCP bridge, which an HTTP agent structurally cannot reach. See
  [HTTP-agent capabilities](architecture/http-agent-capabilities.md).
- A refused agent start says what it refused on, in both code paths that settle
  one. See [discussion agent routing](architecture/discussion-agent-routing.md).
- Multi-agent rooms survive a backend restart: a sibling's reply to the shared
  trigger no longer supersedes the siblings still waiting to run.
  [src: file: backend/src/db/agent_dispatch.rs:1202-1246#superseded]
- A human can decline an arbitration instead of answering it — a settled
  outcome that unblocks the lot without inventing a decision. See
  [`kronn-internal`](operations/mcp-servers/kronn-internal.md).
- HTTP agents author and run saved automations — listing Quick Execs, running
  one, and writing Quick APIs and Quick Execs — and read what each media model
  advertises instead of discovering its limits from a refusal. See
  [HTTP-agent capabilities](architecture/http-agent-capabilities.md) and
  [media generation](architecture/media-generation.md).
- The library keeps every generated or added file, per project and in General, and agents
  export them to their project. See [file library](architecture/file-library.md).
- **Saved ComfyUI workflows**: bring your own graph for what Kronn has no workflow for,
  approve it once, and any agent runs it. See
  [saved workflows](architecture/comfyui-workflows.md).
- See the concise [`CHANGELOG.md`](../CHANGELOG.md) for 0.13.0 and
  [`releases/`](releases/) for older release history, including the 0.12.0
  collection-sidebar contract, named external connections and the project
  Docker tab.

## Guides

- [Contacts and shared discussions](guides/contacts-and-shared-discussions.md):
  pair your Kronn on several machines (or a colleague's) and share a
  discussion; off by default.
- [Task orchestration](guides/task-orchestration.md),
  [shadow runs](guides/shadow-runs.md), [the Kronn way](guides/the-kronn-way.md),
  [auditing a repository](guides/ai-audit.md),
  [project profile](guides/project-profile.md),
  [GitHub connection](guides/github-connection.md),
  [autocode issue workflow](guides/autocode-issue-workflow.md) and the
  [owner browser step](guides/owner-browser-step.md).

## Layout

- **`architecture/`** — High-level diagrams and component overviews.
- **`operations/`** — Runbooks, on-call notes, deploy procedures.
- **`screenshots/`** — Project-specific docs.
- **`gotchas/`** — Traps that cost real debugging time, written so the next
  encounter is cheap. One per trap, named after the trap.
- **`tech-debt/`** — Known debts, planned removals, deprecation notes.
- **`releases/`** — Release planning, qualification records and archived notes.

## Adding to the docs

- Drop a new markdown file into the matching subfolder; update this `index.md` if you create a new top-level folder.
- Cross-link with relative markdown links so the graph stays navigable in Obsidian / GitHub.
- Keep AI-loaded files (anything `AGENTS.md` references) free of secrets — Kronn enforces this on agent writes.
