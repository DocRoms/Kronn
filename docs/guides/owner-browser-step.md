# Drive your own browser from a workflow step

An Agent step can drive **your** Chrome, with every session you are logged in
to (mail, GitHub, bank), through Claude Code's `--chrome` and the Claude in
Chrome extension. It is a human decision, held by several gates.

## Set it up

1. Install the Claude in Chrome extension in the Chrome you are logged in to,
   and keep that Chrome open on the machine that runs Kronn.
2. Workflow editor → the Agent step → **Drive the owner's browser**, confirm.
   The agent must be Claude Code; the box is disabled for another agent and
   under Docker (the browser is on the host).
3. Give the run the **Full** trust level (the workflow's or the instance's):
   Settings › Trust levels. The risk panel lists it as "Workflow steps drive
   your browser" (`owner_browser`).

## What Kronn refuses

- **An agent setting it.** Create, update, bundle and import by an agent (the
  MCP `workflow_clone` path) are refused when they give a step the browser. An
  agent may send a browser step back unchanged; if it changes the step's
  prompt, agent, Quick Prompt, skills, profiles, directives, MCPs, declared
  tools, read-only repositories or room, it is refused too: the grant is to the
  step as you saw it. Dropping the tools declaration counts as a change: it would
  give the step every tool and the whole Kronn catalogue.
  `[src: file: backend/src/api/workflows.rs:3076]`
- **An agent changing the rest of the workflow.** A browser step's prompt can
  cite other steps (`{{previous_step.output}}`, `{{steps.X.*}}`) and the
  workflow's variables. In a workflow that holds one, an agent that adds,
  removes, reorders or edits any step, `on_failure` included, or changes the
  variables, the trigger (a schedule runs it unattended), the project or the
  workspace (Claude Code reads that project's instructions and settings) is
  refused, through the whole-workflow update as through the one-step update.
  Renaming it is allowed.
  `[src: file: backend/src/api/workflows.rs:3093]`
- **A run below Full.** The run preflight refuses the whole run before its
  first step, and each step checks again when it starts, since the level can
  be lowered after the save.
  `[src: file: backend/src/workflows/steps.rs:1384]`
- **Any other agent or route.** Only Claude Code through its adapter applies
  `--chrome`; a fallback link never moves a browser step to another agent.
  `[src: file: backend/src/agents/runner.rs:3080]`
- **Two steps at once.** The extension drives one browser: steps queue, and the
  waiting one shows "Waiting for another step to finish with the owner's
  browser".
  `[src: file: backend/src/workflows/steps.rs:70]`

## Check it works

Run the workflow once by hand and read the step log: it must show a browser
tool call (a tab opened or read). A step that only talks about the browser
did not drive it. Kronn also fails a step whose Claude `init` event does not list
`claude-in-chrome` as connected (Chrome closed, extension signed out), so a
scheduled run never ends green without a browser.
