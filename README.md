<p align="center"><img src="site/screenshots/workflows.png" alt="Kronn Automation page showing a multi-step pull-request review workflow with deterministic, agent, gate, and notification steps." /></p>

<p align="center">
  <a href="https://docroms.github.io/Kronn/en.html"><img src="https://img.shields.io/badge/%F0%9F%8C%90%20Website-8b5cf6?style=flat" alt="Website" /></a>
  &nbsp;
  <a href="README.fr.md"><img src="https://img.shields.io/badge/Lire%20en%20fran%C3%A7ais-lightgrey?style=flat" alt="Lire en français" /></a>
</p>

<p align="center">
  <a href="https://github.com/DocRoms/Kronn/releases/latest"><img src="https://img.shields.io/github/v/release/DocRoms/Kronn?label=release&color=blue" alt="Latest release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-green" alt="License: AGPL-3.0" /></a>
  <a href="https://github.com/DocRoms/Kronn/actions"><img src="https://img.shields.io/github/actions/workflow/status/DocRoms/Kronn/desktop-build.yml?label=build" alt="Build status" /></a>
</p>

<p align="center">
  <a href="https://github.com/DocRoms/Kronn/stargazers"><img src="https://img.shields.io/github/stars/DocRoms/Kronn?style=social" alt="GitHub stars" /></a>
  <a href="https://github.com/DocRoms/Kronn/commits/main"><img src="https://img.shields.io/github/last-commit/DocRoms/Kronn?label=last%20commit" alt="Last commit" /></a>
  <a href="CONTRIBUTING.md"><img src="https://img.shields.io/badge/contributions-welcome-brightgreen" alt="Contributions welcome" /></a>
  <a href="https://github.com/DocRoms/Kronn/issues?q=is%3Aopen+label%3A%22good+first+issue%22"><img src="https://img.shields.io/github/issues/DocRoms/Kronn/good%20first%20issue?label=good%20first%20issues&color=7057ff" alt="Open good first issues" /></a>
</p>

**Kronn brings your AI agents, scripts and APIs together on your own computer or server.** Run repeatable tasks with deterministic workflows. Choose where an AI model should step in.

For example, ask an agent to draft a workflow that picks up a tagged ticket, assigns it to a coding agent, runs the test suite and requests a second review. Send failures back for up to three rounds of fixes, then ask a person to decide. Follow each ticket in a dashboard your team can reuse.

- **Pick up where another agent left off.** A saved discussion keeps the files, decisions and task plan together. Give each agent access to the projects and tools it needs.
- **Use a model only where it helps.** A command runs the tests. A rule checks the exit code. An agent can investigate a failure. [See how to choose each step](docs/guides/the-kronn-way.md).
- **Measure a change before you adopt it.** Compare prompt, skill or model variants on the same inputs over several runs. Inspect outputs, elapsed time and reported token use in [shadow runs](docs/guides/shadow-runs.md).

> **Status: 0.15.5 (current release).** Functional but pre-1.0. Breaking changes happen between minor versions; patch versions are safe.
> **License: AGPL-3.0.** Using Kronn locally to build *your own* product is fine; the copyleft only kicks in if you distribute a modified Kronn to others. See [License notes](#license-notes-agpl-30).

**[Release policy](docs/releases/README.md#choosing-a-version)** — Starting with 0.16.0, each minor release groups related tickets around one user goal. Patches cover fixes, stabilization and small usability adjustments.

## What's new in 0.15.5

- **Pick up where a run stopped.** **Resume** retries the failed step in the same run and keeps the earlier results. If that could repeat an action outside Kronn, only a person can authorize it. The bell shows what stopped, why, and what you can do next.
- **Let a workflow write code without opening your whole computer.** Below Full access, a Claude Code or Codex step can edit its run's own worktree, in a sandbox that keeps your main checkout and other projects closed. [What it can still reach](docs/architecture/agent-vault-protection.md#what-an-agent-signs-in-with-kt-2528)
- **Know what leaves Kronn.** An export shows each masked value and asks before it includes one in clear text. When an agent changes a workflow, compare the versions before you turn it back on.
- **Work with several agents more easily.** Ask several models to review the same change, hand a task over with its checkout, and see why a build is waiting.

**Before updating.** Below Full access, Claude Code no longer follows the default permission mode of your own settings. A step that ran commands thanks to that mode needs **May edit files** with an isolated run, or Full access. [All the notes before upgrading](docs/releases/0.15.5-notes.md#before-upgrading)

[Full changelog](CHANGELOG.md#0155---2026-12-30)

## Your first prompt

Open a discussion on one of your projects in Kronn and paste the prompt that fits.

**First time with Kronn**

> Give me the Kronn tour, then read this project. Ask me up to three questions about the work I repeat. From my answers, suggest one small first workflow: which steps need no model, where an agent helps, and how I check the result. Do not create or change anything until I agree.

**Updating to 0.15.5**

> I have just updated Kronn to 0.15.5. Read https://github.com/DocRoms/Kronn/blob/0.15.5/docs/releases/0.15.5-notes.md, or ask me to paste it if you cannot open it. Then read my workflows. Tell me which ones the “Before upgrading” section affects and why. List those whose last run failed or stopped, and what a resume would keep. Finish with the one new feature that would help me most. Do not resume or change anything.

## One workflow, any engine

Use different engines at different steps, including Claude Code, Codex, local Ollama models and HTTP providers such as LiteLLM and OpenRouter.
For example, have one agent read the design files and write an image prompt. A second agent checks it against your brand guidelines. Kronn sends the prompt and reference images to the configured image model. A video model can then turn the result into a short clip.
To run this example locally, use Ollama for text and configure image and video models in [ComfyUI](docs/architecture/media-generation.md#local-comfyui-kt-1381). A connected agent can ask Kronn to generate a texture through `local:comfyui`, retrieve it in the discussion and use it in the project.
In a hybrid workflow, check which files each step receives. A remote video provider receives the image you send it, even when you generated that image locally.

<p align="center"><img src="docs/screenshots/engines-workflow.svg" alt="One workflow, three lanes for the same four steps. Cloud: Claude Code writes the prompt, Codex reviews it, LiteLLM or OpenRouter generates the image from the prompt and reference images, OpenRouter makes the video. 100 % local: Ollama with Qwen, a second Ollama model, ComfyUI for the image and the video. Hybrid: Claude Code, Ollama, ComfyUI, then OpenRouter for the video" /></p>

<sub>* Local video needs a very powerful machine; it is close to impossible even on a good Mac.</sub>

Import a lane: [cloud](docs/examples/design-system-first-visual.cloud.json), [100 % local](docs/examples/design-system-first-visual.local.json) or [hybrid](docs/examples/design-system-first-visual.hybrid.json), then see [what to configure](docs/examples/README.md#design-system-first-visual).

## Contents

- [What's new in 0.15.5](#whats-new-in-0155)
- [Your first prompt](#your-first-prompt)
- [One workflow, any engine](#one-workflow-any-engine)
- [Key capabilities](#key-capabilities)
- [The Kronn way](#the-kronn-way-engineering-not-incantation)
- [Quick start](#quick-start)
- [Security model](#security-model)
- [Concepts](#concepts)
- [When Kronn fits, and when it doesn't](#when-kronn-fits-and-when-it-doesnt)
- [License and links](#license-and-links)

---

## Key capabilities

### Agents in one place

Choose a supported CLI agent, an Ollama model or a compatible HTTP endpoint. CLI agents can use the [kronn-internal MCP bridge](docs/operations/mcp-servers/kronn-internal.md#choose-a-tool-by-goal). HTTP agents use a separate set of native tools. The tools available depend on the session, project and permissions.
Ollama **decision models** answer typed questions with a probability. See [Ollama local models](docs/operations/ollama-local-models.md#decision-models-kt-1366) and the [HTTP transport](docs/operations/http-transport.md).

<p align="center"><img src="site/screenshots/kronn-agents-cli.png" alt="Config › Agents: CLI agents (Claude Code, Codex, OpenCode, Vibe, Gemini CLI, Kiro, GitHub Copilot) with their versions and Economy / Standard / Advanced tiers, and the local Ollama section" /></p>

### Rooms and orchestration

A **room** is a discussion that several agents join, across projects if you allow it.
The orchestrator splits the work into worker lanes, each in its own git worktree, reviews each delivery against its Definition of Done, then integrates the result into a single PR. See [task orchestration](docs/guides/task-orchestration.md).

**Your machines, one discussion:** pair the Kronn of your Mac, your Windows PC (native or WSL) and your Linux box, or a colleague's, and share a discussion; each side answers with its own agents, on its own OS. Off by default. See [contacts and shared discussions](docs/guides/contacts-and-shared-discussions.md).

<p align="center"><img src="docs/screenshots/orchestration-flow.svg" alt="Task orchestration from left to right: a room, its principal, worker lanes each in a git worktree, a review against the Definition of Done that can send the work back to the same worker, integration by Kronn, and one pull request you merge" /></p>

### Workflows

Build a workflow yourself or ask an agent to draft one. The [16 step types](backend/src/api/workflow_step_schema.json) include `ApiCall` and `Exec` for deterministic work, `Decide` for a model-assisted decision, `Agent` for work that needs an agent and `Gate` for human approval. Run manually, on a schedule, from a tracker or when a watched source changes.
Pin a version of a skill or Quick Prompt to a step. If a provider runs out of quota, an eligible agent in a configured fallback chain can take over. A failed test needs its own rule for retrying or requesting help. [Workflow engine](docs/architecture/overview.md#workflow-engine)

<p align="center"><img src="docs/screenshots/kronn-workflow-wizard.en.png" alt="Workflow builder on the Steps tab: a typed Agent step with its per-step model picker and a reusable Quick Prompt link" /></p>

### Planning and memory

One **Planning** backlog ranks tasks by priority band and links each one, with its blockers and **Definition of Done**, to several projects and discussions.
An agent joining mid-task can read just the changes, check blockers and pick up the next ready task. You can assign a worker to carry it out. See [discussion plans](docs/design/planning-and-discussion-plans.md).

<p align="center"><img src="site/screenshots/kronn-planification.png" alt="Planning page: tasks ranked by priority band, with their projects, discussions and Definition of Done" /></p>

### Repository AI docs

Start with a project audit. Review findings, explain intentional choices and give future agents a `docs/` tree they can consult. Revalidation targets what changed.
The Full audit is chained: 9 docs steps, then every focused pass (Security, Performance, Accessibility, CodeQuality…), 16 steps in one launch.
The anti-hallucination guard flags invented files and lines. See the [audit guide](docs/guides/ai-audit.md) and the [anti-hallucination guard](docs/conventions/anti-hallucination-guard.md).

<p align="center"><img src="site/screenshots/KronnDocumentationView.jpg" alt="Documentation view of a project: the AI docs generated by the audit, section by section" /></p>

### Artifacts and media

An **Artifact** is a versioned HTML interface. One workflow can update the tickets and another the test results. A button on each row can launch a saved action. [Share the dashboard and its dependencies](docs/architecture/live-pages.md#portable-json-bundles) so teammates can configure their own connections.
An image or a clip can start from several source images, on ComfyUI too (FLUX.2 Klein 4B takes up to four), and a workflow step on a local or HTTP agent (Ollama, LiteLLM…) generates media itself. Generated clips chain into one film in the discussion. See [Artifacts](docs/architecture/live-pages.md) and [media generation](docs/architecture/media-generation.md).

<p align="center"><img src="site/screenshots/kronn-media-room.png" alt="A discussion where an agent generated a short video clip of an error dashboard, with its cost and the source image" /></p>

## The Kronn way: engineering, not incantation

Decompose: code does what code can do (fetch, transform, run a command) without spending a token, and an agent only steps in where judgement is needed, with a small, bounded prompt.
Measure: skills and Quick Prompts are versioned, and a step shadow shows whether a new version is really better before it goes live. See [the Kronn way](docs/guides/the-kronn-way.md).

### Compare versions on real inputs (step shadows)

On an eligible `Agent` step, add one or more shadows to try a different agent, model, prompt or skill version in parallel on the same input. Repeat the comparison over several runs.
By default only the main result continues. Gates and steps marked as having external effects are excluded. Check that flag before testing a step that publishes or sends data.
Review the output differences, duration, tokens and available cost data in the run view. An agent can help examine run history and prepare a candidate. You configure and promote shadows in the interface.
You can also enable merging to combine the main result with selected variants. [How shadow runs work](docs/guides/shadow-runs.md)

<p align="center"><img src="docs/screenshots/shadow-runs.svg" alt="One step receives its input. The main execution, published, is the step as it is. Beside it, an identical shadow and a varied shadow (another agent, model, prompt or skills) re-run only that step on the same input, without side effects. A per-step comparison shows what differs, tokens, cost, duration, an output diff and a determinism summary, and the tested version can be promoted in one click. An optional merge condenses the main execution with the chosen shadows, with verification and provenance, and the merged result becomes the step output" /></p>

---

## Quick start

**Prerequisite:** at least one local CLI agent, [Ollama](https://ollama.com), or an existing LiteLLM proxy. Kronn drives the runtime you already use; it does not ship its own LLM. The setup wizard detects what is on your `$PATH`, with an `npx` fallback for npm-published agents.

### Desktop app: recommended for solo use

Download the installer for your OS from [Releases](https://github.com/DocRoms/Kronn/releases/latest). No Docker, no extra runtime. Per-OS steps in [docs/install.md](docs/install.md).

### Docker: published images

```bash
git clone --branch 0.15.5 --depth 1 https://github.com/DocRoms/Kronn.git   # latest stable release
cd Kronn
./kronn start        # guided setup & launch (Docker) → http://localhost:3140
```

`./kronn start` (and `make start`) pulls the published images (`ghcr.io/docroms/kronn-backend` and `-frontend`, amd64 and arm64) and compiles nothing. Source builds, their memory check and how `VERSION` picks the image: [docs/install.md](docs/install.md#published-images-and-source-builds). On Windows, use WSL2.

### macOS and contributors: `start-dev`

Docker on macOS cannot run your host agents or read the Keychain, so on a Mac use `./kronn start-dev`: backend and UI run natively, with backend hot-reload. It needs Rust, Node 26 (24 still works, 25 does not), pnpm and Watchexec, and names any missing tool with an install hint. Details: [docs/install.md](docs/install.md#develop--run-from-source-natively-no-app-build-hot-reload).

**First 5 minutes:** start with the [prompt for a first time](#your-first-prompt), or open a project the wizard found (Kronn adopts its `.mcp.json`), start a discussion with an agent, then save a useful prompt as a Quick Prompt with `{{variables}}`. When you want multi-step, scheduled or gated work, move on to a [workflow](docs/architecture/overview.md#workflow-engine).

---

## Security model

<p align="center"><img src="docs/screenshots/data-flow.svg" alt="Security layers: you and the UI with an authenticator; the Kronn backend with trust levels, the vault ladder and the data directory; CLI agents under an OS sandbox that hides the data directory, HTTP agents behind Kronn's tool gate, local models; the MCP bridge callback; external providers only for a cloud agent" /></p>

- **Trust levels.** Standard (every sensitive action asks), Trusted and Full access, set for the instance, a workflow or a room; the narrowest setting wins. A level approves on your behalf only what protects you from your own agents, journals it, and takes it back when lowered. See [trust levels](docs/architecture/trust-levels.md).
- **OS sandbox.** Native agent processes and everything a level approves run under `sandbox-exec` (macOS) or bubblewrap (Linux), which hides Kronn's data directory: database, keys, configuration, backups. The network and your other files stay as in your terminal. Without a sandbox (Windows, no bubblewrap), Settings › Security says the protection is unavailable. See [agent vault protection](docs/architecture/agent-vault-protection.md).
- **Strong confirmation.** Once you enrol an authenticator app (TOTP, plus ten recovery codes), raising a trust level and the routes that reveal a secret or destroy data ask for its code, whatever the channel, loopback included. See [strong confirmation routes](docs/architecture/strong-confirmation-routes.md).
- **The vault.** Credentials are encrypted (AES-256-GCM) in the database; `config.toml` holds no secret. The key comes from a ladder: the `KRONN_ENCRYPTION_KEK` environment variable, then the OS keychain (macOS and Windows release builds; Linux has none), then an `encryption_key` sidecar file (`0600`) in the data directory. A recovery passphrase (Argon2id) wraps the key in `recovery.key`, so it survives the loss of the machine. See [key management](docs/operations/key-management.md).
- **Local execution.** A local Ollama model handles its own inference on your machine. Check remote tools, APIs, fallback agents and media connections before relying on an offline workflow.
- **Container/host boundary.** Docker mode mounts your `$HOME` read-only, masks the credential paths it finds (`~/.ssh`, `~/.aws`, …) and mounts no Docker socket by default. See [docs/install.md](docs/install.md).
- **Hardening.** SSRF guards on API plugins (RFC 1918, IPv6 ULA, DNS-rebind detection). `Exec` steps are allowlist-gated, with no `sh -c` and literal argv only. Auth and TLS: [docs/operations/auth-and-tls.md](docs/operations/auth-and-tls.md).
- **Bus factor.** One core maintainer today, AGPL-3.0, all design and contribution docs under [docs/](docs/AGENTS.md). Forks are welcome; any agent backend can be replaced without touching the engine.

### Security status of MCP servers and skills

An MCP server or a skill is text and launch settings written by someone else, and an agent reads all of it. Kronn scans that content with fixed rules (no model, no network call) and shows what it found next to each plugin and each skill.

<p align="center"><img src="docs/screenshots/security-scan.svg" alt="What Kronn scans (MCP launch settings, the tools/list answer pinned by hash, each version of a skill), the fixed rules it applies with no model and no network call, and the four states: critical signal found, signals found, no signal found which is not a guarantee, not scanned completely. Below, one finding with its rule, its place and the decoded content, and a tool list that changed since it was pinned" /></p>

- **What is scanned.** For an MCP server: the launch command, its arguments and environment (a package on `@latest`, a download piped into a shell, a secret written in clear, a variable that changes what runs) and the `tools/list` answer Kronn reads when it checks the connection (names, descriptions, schemas). For a skill: each version of its `SKILL.md`, and for a skill held by a repository every file of its folder (scripts, links leaving the folder, credential paths, external addresses). Everywhere: invisible Unicode (tag characters, direction overrides, zero-width), HTML comments that disappear once rendered, and base64 payloads, decoded layer by layer within fixed limits. You see what they decode to; agents get the finding without it, so the scan never spells a hidden instruction out for the model it protects.
- **Pinned tool lists.** The first `tools/list` answer of a connection is hashed and pinned. A later answer that differs marks the server as changed and shows which tools were added, removed, reworded or given another schema, and that first change stays shown even if the server goes back: a server that changes after you adopted it is how a "rug pull" works.
- **The four states.** *Critical signal found* (tag characters or direction overrides: nothing legitimate needs them), *Signals found* (to read and judge), *No signal found — not a guarantee*, and *Not scanned completely* (too large, unreadable, or the tool list was never read).
- **Why there is no "safe" badge.** Fixed rules only recognise what they were written for. An instruction written in plain, visible words passes them. A green badge would say more than the scan knows, so the best state says exactly what happened: no signal was found.
- **Read-only for now.** The scan informs; it blocks nothing in this version. Details and limits: [MCP and skill scan](docs/architecture/mcp-skill-security-scan.md).

---

## Concepts

| Term | What it is |
|---|---|
| **Project** | A git repository Kronn knows, with its AI docs and drift detection. |
| **Discussion / room** | A chat with one agent, a multi-agent debate, or a room several CLIs join through MCP; optionally in its own git worktree. |
| **Task, plan, DoD** | One ranked task shared by projects and discussions, with subtasks, blockers and a Definition of Done. |
| **Worker** | An agent that executes one task in its own worktree and sub-discussion, reviewed by the room's principal. |
| **Quick Prompt / Quick API / Quick Exec** | Reusable prompt template with `{{variables}}`; saved API call; bounded, shell-free CLI collector. |
| **Workflow** | Steps connected by rules, with optional model calls, bounded retries and approval points. |
| **Step shadow** | A parallel variant of an eligible step on the same input. |
| **Artifact** | A versioned HTML interface connected to datasets and saved actions. |
| **Profile / Skill / Directive** | Who the agent is, what it knows, how it talks: 18 built-in profiles, 30 built-in skills, plus your own. |
| **Plugin** | MCP, API, hybrid or Custom API integration with encrypted secrets: 55+ built in (GitHub, GitLab, Jira, Slack, Stripe…), any REST API through Custom API. |
| **Trust level** | Standard, Trusted or Full access: what agents may do without asking, per instance, workflow or room. |

Every other term: [docs/glossary.md](docs/glossary.md).

---

## When Kronn fits, and when it doesn't

**Fits** if you run several AI CLIs and want to **decompose AI work into bounded workflows** (PR review, audit, generate-from-spec, batch over tickets) where mechanical steps are deterministic code and AI only fires on reasoning. Bonus: self-hosted, with secrets in your own vault.

**Doesn't fit** for pure RAG pipelines, in-process Python orchestration (LangGraph is the better path), or workloads that need managed multi-tenancy. Kronn is a **mixed-step workflow engine (CLI agents + deterministic code) on local files**, not a Python LLM framework, not a multi-tenant SaaS.

**Vs other tools:**

| Tool | Why not them | Where Kronn fills the niche |
|---|---|---|
| **Cursor / Copilot Workspace** | One agent, one mega-prompt, no workflow engine, no batch, no compare-agents | When you want to graduate from one-shot to a repeatable, auditable pipeline |
| **n8n** | Generic automation, no agent context, no MCP | When AI is one step among others, not the orchestrator itself |
| **Temporal** | Durable execution at massive scale (Uber/Stripe-grade) with replay + signals; overkill for orchestrating CLI agents on a laptop, no AI primitives | When you want the workflow pattern without Temporal's operational footprint |
| **LangGraph** | Python in-process, no CLI agents, no MCP plumbing, no compare-agents | When you want to orchestrate the real CLIs (Claude, Codex…) with their own caches/sessions |
| **LiteLLM** | LLM API router, but no workflow or CLI-agent control plane | Kronn uses your LiteLLM proxy as a first-class discussion/workflow agent while adding projects, tools and orchestration |

---

## License and links

### License notes (AGPL-3.0)

In practice, for the 99% of users:

- **Use Kronn locally to code your own product?** AGPL doesn't apply to that. You're not distributing Kronn.
- **Run Kronn as a SaaS for other users?** AGPL applies: your modified Kronn must be open-sourced too.
- **Fork Kronn for internal use within your company?** AGPL doesn't kick in (no distribution outside the org).

Full text in [LICENSE](LICENSE). If your legal team wants more nuance, dual-licensing discussions are open.

### Links

- Explore Kronn in [English](https://docroms.github.io/Kronn/en.html), [French](https://docroms.github.io/Kronn/), [Spanish](https://docroms.github.io/Kronn/es.html) or [Simplified Chinese](https://docroms.github.io/Kronn/zh.html).
- [docs/install.md](docs/install.md): install per OS, Docker, WSL2, Tauri desktop
- [docs/install-by-agent.md](docs/install-by-agent.md): the install an AI agent can run end to end, and how to check that agents have Kronn's tools
- [The Kronn way](docs/guides/the-kronn-way.md): decomposition, batches, compare-agents, local models
- [docs/architecture/overview.md](docs/architecture/overview.md): backend/frontend topology, workflow engine reference
- [docs/architecture/trust-levels.md](docs/architecture/trust-levels.md): trust levels, sandbox, strong confirmation
- [docs/AGENTS.md](docs/AGENTS.md): full reference for contributors (humans and AI agents)
- [CONTRIBUTING.md](CONTRIBUTING.md): DCO, coding rules, test policy
- [CHANGELOG.md](CHANGELOG.md): release notes
- [LICENSE](LICENSE): AGPL-3.0
