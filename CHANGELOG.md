# Changelog

All notable changes to Kronn are documented in this file.

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Versioning: [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Release notes for 0.9.3 and earlier are available in the
[legacy archive](docs/releases/CHANGELOG-legacy.md).

---

## [Unreleased]

### Added

- Media: `media_generate({seed})` and the generation form take a seed. On ComfyUI the same seed, prompt, model and settings give the same picture. The library, the bubble and `media_job_status` show what a generation really ran with, seed included even when nobody chose one. A source that takes no seed refuses it before anything is billed. (KT-2727)
- Media: `media_generate({negative_prompt})` and the generation form say what a picture or a clip must avoid, for the ComfyUI workflows where it has an effect. The text replaces the workflow's own; an empty one avoids nothing. (KT-2754)
- Media: a generation can name its model, in the form or with `media_generate({model})`: any ComfyUI model Kronn has a workflow for, or a billed model you allowed on the connection's card. `model_list` says which ones are `usable`. A model that may not run is refused, never replaced. (KT-2755)
- Media: `media_generate({seamless: true})` and the form make a texture that repeats without a seam, with the FLUX models of ComfyUI. A model that would only blur the seam is refused, with those that can. The viewer shows the texture next to itself. (KT-2756)
- Media: `media_generate({prompts: [...]})` asks for several results in one call: one id to follow, one contact sheet with their numbers, one notice at the end with the exact count. If ComfyUI stops on the way, the rest is not sent, and `resume_batch`, or the button in the discussion, redoes only what is missing, with the same texts and seeds. (KT-2757)
- Media: when the source of a generation cannot answer and no fallback takes it over, the discussion asks you whether to pay another one, with its model and its price from your past generations. Refusing costs nothing, and an agent can never answer. (KT-2758)
- Media: the recipe of a generation says how long it took. (KT-2757)
- Files: a library keeps every picture and video Kronn generates, with its prompt and recipe, and the files you or your agents add, per project or in General. It outlives the discussion that made them. (KT-2074)
- Files: Settings › System › Disk sets the largest file, the size of each space and the disk space to leave free. A full library refuses a new file and never removes one. (KT-2074)
- Backup: the full export holds the library, whatever its size, and an import checks every file before it changes anything. (KT-2074)
- Agents: `asset_find` searches the files of the project and of General, and `asset_add` keeps a new one. (KT-2078)
- Agents: `asset_export` writes a file of the library in the project, in WebP, PNG or JPEG, at the size asked. An existing file is kept unless its replacement is asked, and a path outside the working folder is refused. (KT-2728)
- Media: bring your own ComfyUI workflow, for 3D, sound or any model Kronn has no workflow for. Import the file or take a past run in Settings › Agents and models: Kronn proposes its inputs and outputs and names the nodes and files ComfyUI lacks. Agents find it with `media_workflow_get`, prepare one with `media_workflow_save`, and run it with `media_generate`. Nothing runs before you approve it, and a changed workflow or address asks again. (KT-2729)
- Files: the Assets page, and an Assets tab in each project, show the library: search, filters, preview, description, tags, copy, download and deletion. A file says when and how it was made, in which discussion and by which command-line session. Generations older than the library can be added in one click. (KT-2079)
- Agents: the « Media Architect » guide says how to go from a need to a picture, a texture, a video, a sound or a 3D model in the project: search first, choose the way, prepare the picture, have it approved before a long or billed run, check, file. Every agent reads it by section with `tool_manual`. A saved ComfyUI workflow says when its current version last succeeded and how long it took. (KT-2764)
- Files: a file says which discussions and spaces hold it, and where agents exported it in your projects. A deletion says first what remains. (KT-2077)
- Files: a 3D model (GLB) shows a picture and its number of triangles in the discussion and in the library. A click opens a view to turn and zoom, with the mouse, by touch or with the keyboard. Nothing outside the file is loaded. (KT-2762)
- Files: the Assets page has numbered pages and says how many files there are. It filters by project, type, tag, origin, date and use, sorts, and keeps its place when you come back. Several files can be selected and deleted together. (KT-2766)
- Interface: Settings › You › Interface chooses the buttons of the menu. A new installation starts without Planning and Assets; yours keeps its menu. A page left out still opens from its links. (KT-2767)
- Artifacts: an Artifact can be made of files: styles, scripts, data, pictures, fonts, sounds, 3D models. Each revision keeps its own, an unchanged file is stored once, and restoring or exporting an Artifact brings them along. Agents change one file or one passage without sending the whole page, and a change made on an outdated revision is refused. The limits are in Settings › System › Disk. (KT-2521)
- Artifacts: a page names its files as any site does (`<img src>`, `<link>`, `<script>`, `fetch`) or with `kronn.files.get(path)`, still without any network access. Pictures load when they come near the screen, and the page says which file is missing or unreadable. (KT-2075)
- Artifacts can keep one shared save across reloads, browsers and revisions. Use `kronn.save.get()`, `kronn.save.set(value)` and `kronn.save.clear()` for up to 1 MB of JSON, a limit you can change in Settings › System › Disk. (KT-2177, #773)
- Artifacts: an Artifact says how many revisions it has and what they weigh. Keep them all, as today, or only the last ones: for every Artifact in Settings › System › Disk, or for one in its details, where older ones can also be removed once. Kronn says first how many go and the space it frees; the current revision and those an action used always stay. (KT-2772, #1499)
- Artifacts: a page can play video and sound when its author allows it, revision by revision; its header says so. (KT-2062)
- Artifacts: « Split into files » in the menu of an old, heavy page shows what would move, then makes a new revision that looks the same. Agents have it too. (KT-2076)
- Artifacts: data written with more than 1 MB of files in base64 is accepted, with a notice that says to put them in the library. (#893)
- Workflows: every save is kept as a version, with who made it. The Versions panel of a workflow compares one with the version before it or with the present one, script by script, and puts it back; a run says which version it executed, sub-workflows included. Approvals withdrawn since never come back with an old version. Agents read them with `workflow_get({revision})`. How many are kept is in Settings › System › Database. (KT-2522, #1237)
- Exports: a workflow, an Artifact, a Quick Prompt, a Quick API or a Quick Exec is exported as a ZIP of readable files: each script, prompt and page file on its own, and a README that explains it, where your own text is kept. An import takes the ZIP, its folder, or the single file of before. (KT-2202, #799)
- Exports: a workflow that comes back updates the one you already have, whatever its name or its folder became. Kronn asks before replacing a change of yours, and an unchanged script keeps its approval. (KT-2202, #799)
- Exports: an Artifact updates from its file or from the repository too, where it is, with the workflows and Quick objects that came with it. Its data stays, and a workflow stays enabled unless one of its commands changed: the review then shows what changed since the version you had running. What the file no longer holds is listed, for you to delete. (KT-2313, #953)
- Exports: the file says what each dataset of an Artifact expects, field by field, and carries its values only for those you tick. An import tells which data arrives empty and what fills it, and lets you keep, merge or replace the data you already have. (KT-1820, #1068)
- Repository: the files of an Artifact no longer hold the values of its data, so a page that refreshes is not a change to publish. For one already published with its values, Kronn asks what you want. (KT-1820, #1068)
- Artifacts: a page speaks to Kronn through one interface, `window.kronn`, whose every call answers with a value or a reason and never breaks the page. `kronn.data.refresh(name)` runs the workflow that fills a dataset, from a click, once you agree. Existing pages work unchanged. (KT-2523, #1238)
- Artifacts: `kronn.save.set(value, {ifVersion})` refuses to write over a save made meanwhile from another window. (KT-2523, #1238)
- Exports: the page of an Artifact opens in a browser without Kronn. It brings the pictures and files of the library it shows, and its Kronn buttons say they need Kronn. An import puts these files back in the library, or reuses those already there. (KT-2523, #1238)
- Artifacts and discussions: several buttons can launch one workflow, each asking only for its own fields. `"fields": "listed"` in the action block does it; what the button leaves out is told on the card, and a required variable can never be hidden. (KT-2307, #943)
- Artifacts: a button whose workflow runs other workflows can now be approved to run without its card. Kronn checks each of them, names them in the Artifact's details, and withdraws the approval when one changes. (KT-2308, #944)
- Artifacts: "Do not ask again" on the card of a button, of a refresh and of a Gate. From then on one click does it. Kronn asks again when the workflow or one it runs changes, when the page changes for a Gate, and each time a decision carries a comment. Every approval is listed in the Artifact's details, where you can withdraw it. (KT-2774, #1502)
- Workflows: a decision on a Gate applies to the wait it was given for, never to a later pass on the same Gate. (KT-2774, #1502)
- Imports: a second copy takes the free name the preview gives, for agents and scripts too, and the request for a confirmation is readable even when the file is large. (KT-1820, #1068)
- Exports name connections by plugin and name. Each Kronn keeps the connection it chose for each name, and the import lists the repository scripts it needs. (KT-2202, #799)
- Repository: resources are published as folders of readable files, in the folder you choose, by hand or at each save. An export already in the repository is written again where it sits; a change nobody committed is never replaced. (KT-2202, #799)
- Backup: the full export carries the Artifacts, with their revisions, files, data and shared save, and the history of workflows. An import adds the Artifacts that are missing and leaves those already here as they are. Runs, launched actions, and the log of publications are not part of it. (#1495)

### Changed

- Media: a fallback you configured now also takes generations with a seed, a text to avoid, a seamless texture or source pictures, when it accepts them all; otherwise the error names what it lacks. The result says which source it was asked on and which one made it. (KT-2758)
- ComfyUI: a generation keeps the settings of the moment it was asked for; changing them while it waits no longer changes it. (KT-2727)
- Media: one request may start 24 local generations, a number you set in the ComfyUI card. A billed source keeps its limit of 6. Command-line agents are now held to the same numbers, counted on what they have unfinished in the discussion. (KT-2757)
- Media: the generation form keeps the source and the model of the discussion's last generation, and otherwise opens on one that costs nothing. The seamless texture stays visible on a model that cannot make it, with a button for those that can. (KT-2763)
- Media: a result of your own ComfyUI workflow takes the name of the picture it was made from. `media_job_status` says `checks` where it said `attempts`: it counts the times Kronn asked, not failures. (KT-2763)

### Fixed

- Discussions and Assets: a thumbnail loads just before it scrolls into view, no longer once it is on screen. (KT-2765)
- Backup: a full archive larger than 512 MB can be restored, and exporting or importing one no longer holds it in memory. (KT-2074)
- Media: a command-line agent is told when what it asked for is done, with the exact count, and its request no longer reaches the joined agents as a message of the user. (KT-2760)
- Two sentences no longer contradict the screen: the review of disabled workflows, and the discussion search when messages match. (KT-2759)
- Media: in the model list of the generation form, the search icon no longer covers the name. (KT-2763)
- Automation: « New API quick action », clicked while the plugins still load, opens the form once they are read. It used to answer that no API plugin existed.

## [0.15.5] - 2026-12-30

### Added

- Audit tab: the agent is chosen in the picker used everywhere else, with its search and its models. An audit can now run on an exact model, and a retry or a resume keeps it. (KT-2753)
- Audit tab: when validated docs were edited outside Kronn, « Show the differences » opens them before the docs are approved, and the differences panel follows the light theme. (KT-1497)
- The bell keeps a finished audit under « Waiting for you » until it is validated: the row counts the questions to answer and opens the validation discussion, then the Audit tab. (KT-2724)
- Activity: resume a rate-limited discussion reply, workflow, worker or audit
  from the bell. Each pause shows the provider and model when known, the
  reset time if announced, and whether Kronn will retry automatically (KT-1828).

- Media: `media_generate({transparent_background: true})` and the generation form ask
  for an image with a transparent background, for the models that announce it.
  Another model is refused before anything is billed (KT-2711).
- Agents: `model_list({type: "image"})` and `({type: "video"})` say what each model
  accepts (durations, resolutions, ratios, source images) and what it really cost
  here on average. A model that already generated is `answered` (KT-2710).
- Workflows: below Full access, a Claude Code or Codex step can edit the files of its run's own worktree, in the sandbox discussions use. The step editor has the setting, on for a new step. Saved steps only read, and such a step never writes the project's main checkout. (KT-2528)
- Agents: in a sandbox, the commands Claude Code or Codex runs no longer receive the variables the agent itself signs in with. (KT-2528)
- Agents: `task_update({add_definition_of_done: [{sentence}]})` adds a criterion to a task and leaves the others as they are. (KT-2746)
- Agents: an agent learns when it connects that a long command to run again can be saved as a Quick Exec, for itself and for the next agent. A variable needs only a name and a label. (KT-2742)
- Agents: `agent_list` answers outside a discussion: a CLI started on its own sees the connections and the media they generate. (KT-2725)
- Agents: without a filter, `model_list` gives ten rows, those that answered first, and the count of models per source. (KT-2726)
- Agents: `model_list` (and `GET /api/models`) lists every model Kronn can
  reach, CLI agents, connections, Ollama and ComfyUI, with what it does, its
  cost, where it runs and whether it really answered. Filters keep the answer
  short; a value the source does not give is `unknown`. `disc_create` takes an
  exact `model`, and `PATCH /api/config/model-tiers` changes one tier without
  erasing the others; both refuse a model the agent does not offer and name
  the closest ones (KT-1679).
- Agents: `review_request` asks several models at once to review a commit or a
  branch of the discussion's project. Kronn sends the masked diff and files,
  runs the reviewers in parallel without tools and keeps their findings. A
  model that fails is named with its reason and replaced only by a fallback the
  caller listed (KT-2677).
- Workflows: saving a workflow warns when an `on_result` rule can never fire
  because it waits for text the step never emits as a signal (Exec steps emit
  `OK`, `ERROR`, `killed` or `exit_<N>`; sub-workflows `OK`, `SUBWF_FAILED`,
  `PARTIAL` or `SKIPPED`). Validation refuses a foreach whose sub-workflow is
  pinned to another project, with the reason the run would give, and the
  child warns about the parents it breaks (KT-2482, KT-2223).
- Rooms: the messages Kronn posts in a room (publication card, orchestrator
  notices, worker briefs, refusals, fallback stops) read in Spanish and
  Chinese as well as French and English (KT-2500).
- Automation: the review panel approves the reviewed Exec lines across
  workflows with one confirmation code. If the selection changes, nothing is
  approved or re-enabled (KT-2152).
- Task workers: an execution shows where its build time went: the wait for
  the build gate, compile and test time per validation, the dependencies
  compiled or checked, and the delay to the first Kronn validation result
  (KT-1727, measurement).
- Rooms: the Access panel marks « Closed to Claude Code » on the row of each
  granted project its sandbox cannot open with the others, says so before a
  project is picked or a request approved, and says so when it cannot check
  (KT-1971).
- Workflows: readiness warnings show on the workflow page and above the
  editor, apart from the blockers, with what to change (KT-2559).
- Task workers: an escalated worker that ended without delivering can be
  resumed once on the same worker; any other escalation refuses the resume
  with a code naming the call that works (KT-1708).
- Workflows: a failed run resumes from its failed step, in the same run, with
  « Reprendre depuis l'étape en échec », the `workflow_resume_run` tool or
  `POST /api/workflow-runs/:id/resume`. Only that step runs again: the earlier
  outputs are reused. The run keeps its worktree, artifacts, definition and
  outputs for `server.interrupted_worktree_ttl_days`, safe from run retention.
  A step with an external effect, or a sub-workflow step whose workflows (at
  any depth) have one, is replayed only once a human confirms it, bound to
  the failure read; an agent's resume never carries that consent
  (`run_resume_human_confirmation_required`), for a failed or an interrupted
  run. A resume that cannot tell what it would run again (a step its
  definition does not name, an unreadable record) is refused whatever the
  consent (`run_resume_unknown_replay`). An interrupted sub-workflow run's
  view opens its root run, which resumes it and shows what that may replay.
  A guard, budget, time-limit or safety stop, a cancellation, an owner's
  rejection or a compensation stays final, each with its own code (KT-2088).
- Workflows: a new `on_result` action, `Guard`, stops a run on purpose (an Exec
  gate that exits 2 with "NOT MERGEABLE", a precondition not met). The step and
  the run end `StoppedByGuard`: no `on_failure` rollback, no failure counted, and
  the step output stays as the reason. The run detail names the step that stopped
  it and why.
- Workflows: an Agent or Exec step takes `max_duration_secs` ("Max duration" in
  the step editor), a wall-clock ceiling that, unlike `stall_timeout_secs`,
  fires even while the step keeps producing output. Past it the step is killed
  and fails with `Maximum duration exceeded (Ns)`, keeps its partial output (and
  the last complete answer when a repair, escalation or debate call was cut) and
  is not retried; a declared `on_timeout` routes the run as it does for a stall.
  A repair, escalation, debate or shadow-merge condense call spends what remains
  of the same ceiling. Absent = unchanged. `0`, more than 86400 (24 h), or a step
  type other than Agent or Exec, is refused at save.
- Workflows: a Gate can offer several request-changes targets
  (`gate_request_changes_targets`, e.g. `["recette", "develop"]`). The operator
  picks one when asking for changes (`target` on the run decision, first of the
  list by default, a step outside it is refused), and the comment still reaches
  the chosen step. Each target must exist, once, come before the gate and not be
  the gate. The single
  `gate_request_changes_target` keeps working as a one-choice list. The choices
  come from the workflow revision the run was started with
  (`GET /api/workflows/{id}/runs/{run_id}/gate-choices`).
- The workflow editor, save response and `workflow_validate` now warn when
  a routed HTTP error or a jump can leave a step without the data it reads.
  The warning names the route and variable and suggests a fallback such as
  `?? "null"`. Saving still works (KT-2636).
- Rooms: an agent takes back its own decision card when the decision was made
  elsewhere, or replaces it with a corrected one. The old card says why or links
  the new one, can no longer be answered, and never counts as an answer. You can
  reopen a withdrawn card (KT-2588, KT-2568).
- Rooms: an agent can post news with `expects_reply: false`, and close several
  turns it owes at once without posting, so the list of open turns shows real
  ones (KT-2571).
- Workers see the files in conflict with the target branch before the review, and
  can resolve them without spending a review round. Reviewers see when the target
  has moved into conflict since the delivery (KT-1702).
- Rooms: a discussion is told once when the CI of a pull request linked in its plan
  turns green or fails, with the failing job and step. How often Kronn asks GitHub is
  set in Settings > Workers (KT-2569).
- Security: a confirmation code can stay valid for up to 15 minutes in the tab where
  it was typed (Settings > Security > Authenticator, single use by default). Secrets
  then show directly, a plugin export still asks to confirm, and every page shows the
  time left (KT-2152).
- CI: pull requests that change the interface get one updated comment comparing both
  revisions in light and dark themes, with optional mobile views and mock scenarios
  (KT-1493).
- Export: masked values are listed one by one, and you can keep the ones you choose in
  clear, notification URLs included. It takes a confirmation code, and the import says
  the file holds secrets in clear (KT-2580).
- Runs: a failed, cancelled or guard-stopped run can start again from the
  beginning, from its view, its discussion card or an agent. The dialog shows
  the original values, which you can edit, and names the steps that may repeat
  an external effect; only you can confirm those. The two runs link to each
  other (KT-2088, KT-2577).
- Settings → Disk now lists Git working folders on demand for each project, including linked repositories, recorded origins and both macOS Claude worker limits. The operator can inspect these folders without triggering cleanup (KT-1197).
- GitLab.com can connect over HTTP with OAuth in the client. Existing glab connections stay in place. Connection checks distinguish a missing CLI, an unavailable MCP command and an inaccessible local login. The doctor checks the command directly (KT-2607).
- Rooms: when a message asks several questions, you can send all your answers together. The agent takes one turn with every decision instead of one per card; a card that grants access keeps its own confirmation (KT-2495, #1076).
- Agents: `model_list` reads every model page by page with `offset`, and `refresh` first reads again the lists older than ten minutes, without calling a model. Local and API agents can now read the manuals of `model_list` and `review_request` (KT-1679, #539).
- Task workers: when two open tasks change the same files, their principals are told while both are still at work, with the files, instead of finding the conflict at the second integration (KT-1772, #1096).
- Agents: `agent_run` asks any agent or model Kronn can reach and returns the answer in the same call; its `run_id` follows a long answer or asks more. With `mode: "code"` it launches a worker on a ready task, with the model you choose. `disc_create` accepts the same targets, a message that names nobody says at once that no agent was started, and a new installation reads its model lists on the first question (KT-2685, #1399).
- Principals can request a priority, delivery-only HTTP worker turn for a fix already committed in the lane. KRONN checks the named commit in a read-only worktree and explains when a full rework is needed. Checks run through pnpm work there too. Projects without a Rust build can use this check on the first run (KT-1771).
- Agents can follow a worker with `task_exec_status` using `view: "run"`. The response shows the state, outcome and reason, with a call the reader can make when one is available. HTTP and Ollama principals can now wait, use compact status and resume workers. A refused CLI delivery is shown as blocked (KT-2686).
- A task leader can pass control to another member of the parent discussion with `agent_handover`. A member can recover the lead after departure or lease expiry. A version check prevents competing takeovers, and the worker keeps its checkout and dispatch (KT-2687).
- Settings → Workers now limits simultaneous builds across checkouts. Lane warm-ups, integration checks, direct build commands and local qualification share a FIFO. The task card shows why a validation is waiting, including its initial queue position and build slot usage when available (KT-1772, KT-1635).
- In a project discussion, a CLI can follow a pull request or CI run across waits and restarts. The requesting sessions hear about new commits, reviews, CI results and closure. People can see and stop watches beside the participants (KT-2696).

### Changed

- Agents: below Full access, Claude Code starts in Kronn's permission mode and no longer in the default mode of the user's own settings. A step that ran commands thanks to that mode needs « May edit files » and an isolated run, or Full access. The user's own rules still apply, except in a step that edits files, which reads none of their settings. (KT-2747)
- Agents: `agent_list` answers shortly by default: what can be used now, and why the rest cannot. `detail: true` adds the explanations and the media options. (KT-2745)
- Agents: `qe_list` gives the Quick Execs of the project and the shared ones, and counts the others. It now answers an object, `quick_execs`. (KT-2743)
- Agents: after a Kronn update, the notice that the bridge is outdated is given once, and `agent_list` answers instead of being refused. (KT-2744)
- Projects: the Audit tab says in one sentence where the documentation stands,
  offers one main action, and shows the briefing, the audit and its validation
  on three lines. Steps, maintenance and history fold below. A validation
  discussion says that its questions are being prepared (KT-1497).
- Press Tab then Enter to skip navigation on any dashboard page. Screen readers can now identify the current page, form fields and icon buttons (KT-1891).
- The code viewer renders a window of lines in large files. Loading Git annotations during a search preserves the reading position (KT-1071).
- Long discussions open on the latest 80 grouped rows. Earlier and later messages stay accessible through paging, search and reply links (KT-733).
- Discussions keep the saved messages in place as a live reply grows, reducing the work done on every text update (KT-1051).
- Tasks: an agent can take a free task and start it in one step, and create a
  task's ticket in the tracker its project declares (GitHub, GitLab or Jira). If
  the tracker's answer is lost, Kronn looks for the ticket and never creates a
  second one (KT-2695).
- Agents: a model reached over HTTP reads who wrote each message, with which
  model, when, and which message it answers. It can also list the tasks of its
  discussion's project, not only those linked to the discussion (KT-2697).
- Task workers: a validation the environment refuses the same way twice posts
  one decision card instead of rerunning; a gate that fails only because the
  sandbox refused a loopback connection, or names a test target that does not
  exist, is held for the principal with what to change, and never sent back
  to the worker (KT-1485, KT-2251).
- HTTP API: `POST /api/workflow-runs/:id/resume` refuses a body field it does
  not declare (`validation`) instead of ignoring it. The body takes
  `retry_uncertain_effect` and, to confirm a failed run's external effect,
  `failure_occurrence`, the occurrence of the failure the caller read: a
  missing one answers `run_resume_occurrence_required`, a superseded one
  `run_resume_stale`; from an agent, `retry_uncertain_effect: true` is refused
  (`run_resume_human_confirmation_required`), and the `workflow_resume_run`
  tool refuses it before any call (KT-2088).
- Model tiers: the middle tier is named « Normal » (Éco / Normal / Avancé), so
  it no longer reads like the « Standard » access level shown beside it
  (KT-2543).
- Audit: a partial refresh fills the docs pages a template update left raw, so
  the project validates without a full audit, and the project page never
  offers a validation the server would refuse (KT-2473).
- HTTP agents distinguish a reset, a closed connection and a request timeout.
  The message keeps the underlying system error and the duration. Kronn no
  longer retries after a request timeout or 30 s of waiting (KT-2462, KT-2671).
- Requirements: building Kronn from source takes Node 24, or 26 and later
  (CI and the images run 26), and pnpm 12; document exports from source take
  Python 3.11 or later, and an older one is refused with the command to run
  before anything is installed (KT-2584, KT-2604).
- Browser plugins: Playwright MCP 0.0.88, on a profile kept in memory, and
  Chrome DevTools MCP 1.17.0, without usage statistics (KT-2584).
- Docker image: RTK 1.4.0, in its Apache-2.0 edition, and the latest version
  of each other tool, except glab, held at 1.130.0 (KT-2607), and the Fastly
  CLI and MCP, held at 15.4.0 and 0.1.11 (KT-2608).
- Approvals: `npm` and `pnpm` lines are read as every supported version (npm
  10 to 12, pnpm 9 to 12) reads them. When versions differ, the strictest
  reading counts, so a few more lines wait for a human (KT-2584).
- Shared runs: a run stopped by a `Guard` rule is reported `stopped_by_guard`
  (migration 331), where API clients used to see `timeout`. Rows written before
  keep `timeout`.
- Live Pages: a dataset write over 8 MiB of serialized JSON is refused, on every
  path (`initial` values, artifact import and its time-series points,
  PublishPageData); writes of that size used to pass. Override with
  `KRONN_PAGE_DATASET_MAX_BYTES`.
- Workflows: each shadow of an Agent step runs in its own throwaway git worktree
  (`.kronn/worktrees/shadow-…`, branch `kronn/shadow-…`) made from the main
  execution's HEAD and its uncommitted work, never in the main `work_dir`. It is
  removed with its branch when the shadow ends, or at the next boot after a
  restart. Untracked nested repositories and ignored files are not carried; a
  non-git `work_dir` gets no shadow.
- Site publication: the upload and the deployment are two jobs, so a deployment
  no longer looks for an upload that is not listed yet (KT-2628).
- Scripts and styles served by Kronn itself (`kronn start`, desktop) are
  compressed: a first load transfers 3.6 MiB instead of 8.2 (KT-2615).
- `make check-diff` now points out edits to exported Rust types and their
  documentation so a lane can run `make typegen` before integration. The
  reminder covers commits, the index and local edits without a build (KT-2587).
- Pull requests now accept any capitalization of the `Signed-off-by` label. The sign-off remains mandatory and the author name and email must match exactly (KT-2614).

### Fixed

- Automation: a Quick Exec that waits for a person shows « Activate » on its card and its page, with the line it covers. The agent that wrote it gets the link. (KT-2748)
- Agents: without a discussion, `qe_list` finds the project from the working folder of the session. (KT-2749)
- Automation: a Quick Exec started on demand runs at normal priority, so its measurements are no longer slowed down. Workflow steps stay in the background. (KT-2750)
- Interface: icons keep their shape in narrow spaces, checkboxes line up with their label, and on a phone the project documentation and the agent of a workflow step use the full width. A step allowed to edit files in an isolated run is no longer said to be unable to. (KT-2751)
- Site: the version badge opens the release page. It led to a missing page.
- Audit: below Full access, Codex and Claude Code write the documentation folder they are asked to fill, and nothing else of the project. Codex could write none of it, so its steps failed; a folder that is a link or was replaced during the run is refused with the reason (KT-2734).
- Audit: Claude Code, Codex and the other command-line agents run each step on the
  model chosen in Settings for the tier; they used the catalogue's own proposal.
  A step whose provider refused the model now names it (KT-2732).
- Discussions: « Activate or Override API Key » shows under a turn that failed, no longer
  under every message that mentions a login or a key (KT-2733).
- Audit: the running step no longer ends on a separator with nothing after it (KT-1497).
- Audit: the project shows its audit state at once. The doc state says whether it
  is being checked, was never measured or could not be read, instead of
  « unknown » for all three (KT-2718).
- Briefing: the five required questions come first and the rest is folded.
  Closing with unsaved text asks first, « Skip for now » keeps what was typed,
  and a missing answer is named beside its question (KT-2720).
- Tech debt: the reason comes before the decision buttons, which save at once.
  Reading the debts shows that it is loading, and offers a retry when it fails;
  an empty « to reconfirm » list says that nothing is left (KT-2723).
- Interface: buttons, fields and lists use the application font everywhere; some
  screens drew them in Arial (KT-2721).
- Audit: the proposed corrections and the reasons a section is out of date read
  in your language, and Git changes are no longer shown as file names. A clone
  missing only empty `.gitkeep` files no longer prompts a template update (KT-2722).
- Opening the Audit tab shares one documentation check between the drift
  report and the revalidation plan. An unreadable baseline now returns an
  error so older audits without a measurement remain distinguishable (KT-2718).
- Audit validation asks for decisions only on debt sheets still present in
  the repository. Earlier reconciliation notes cannot bring deleted findings
  back into the list (KT-2719).
- Audit checks identify Git changes separately from file paths and provide a
  translation key for each proposed correction. A clone missing only empty
  `.gitkeep` files no longer prompts a template update (KT-2722).
- Workers: the task card words each execution status in your language, instead
  of the internal English name (KT-2717).
- Settings and workflows: the last two texts that called the middle model tier
  « Standard » now say « Normal » in every language (KT-2543).
- Discussions: access notes and agent error cards use the same text size as
  messages (KT-2542).
- Secret assignments in Perl and PHP files are now masked in exports (#1292).
- Workflows: a workflow turned off by an agent's edit says so in the activity
  panel, shows what the agent changed next to the version you had running, and can
  be re-enabled there. If anything changed since you read it, Kronn shows the new
  changes instead of re-enabling (KT-2089).
- Rooms: the key of a decision card is shown on the card and can be copied. An
  agent that names it gives a link to the card, which opens the discussion on it
  (KT-2151).
- Agents: `agent_list` no longer offers a ComfyUI image model for video when an old
  setting still points at it (KT-2681).
- Docker: the bundled Fastly CLI starts with a host profile written by any version of
  the CLI, and never writes to it (KT-2716).
- Leaving a form with unsaved input asks first: save it, discard it or keep
  editing. This covers closing it, opening another item, changing page and closing the
  browser tab, for automations, agent instructions, tasks and plugins (KT-1909).
- A page that cannot load its list says so and offers to retry, instead of
  looking empty. In Settings, an identity that could not be read is no longer shown
  as blank fields. Copy buttons say when the clipboard refused (KT-1890).
- ComfyUI: a model Kronn recognizes runs with its own workflow, even when
  another one was chosen before Kronn knew it: FLUX.2 Klein is an image model
  again, no longer offered for video (KT-2715).
- Workflows: a workflow that names itself in its references can be moved to
  another project (KT-2714).
- Workflows: a code typed to activate a command and still valid lets the next
  activations be confirmed without typing it again, and one button activates
  every step a workflow is waiting for, in a single save. Exactly the commands
  shown are activated: if one changed meanwhile, nothing is. A code typed to
  show a value never activates a command (KT-2713).
- Media: the price shown before a generation is averaged on the connection that will
  be billed, no longer on every connection that serves the same model (KT-2710).
- Disk: the periodic clean-up of unused worktrees works on Windows, and in a
  project opened through a symbolic link. Kronn compared two spellings of the
  same folder and kept every worktree (KT-2706).
- Agents: `model_list` names old lists of models `old_model_lists` instead of
  `stale_sources`, which agents read as a broken connection. A connection with
  no model chosen says so, and `AGENTS.md` no longer sends HTTP agents to tools
  they do not have (KT-2681).
- Agents: `agent_list` and `model_list` give the same verdict on a connection. One
  answer that comes too late no longer blocks all its models: it reads `unverified`
  with its date, and a success of the last minute stays. An answer from the
  provider's own check counts for both lists (KT-2681).
- Discussions: a message that arrives while `disc_append` waits for an answer is
  no longer sent twice in the same result (KT-2692).
- Dictation: spoken text is transcribed correctly again in Chromium browsers,
  where the speech engine returned repeated or meaningless words (KT-1143).
- Discussions: an agent started from another agent's shell no longer removes its
  parent's link to a discussion when it leaves one (KT-2712).
- Discussions: an agent waiting for a reply keeps listening while it uses other
  Kronn tools, instead of having to start the wait again after each one. A
  reply that then waits no longer gets back the message it answers (KT-2692).
- Agents: a model reached through a named connection receives its identity
  once instead of twice, and is no longer told to load a family of tools when
  every tool is already declared (KT-2694).
- Docker: `KRONN_AGENT_SANDBOX=1 make start` lets Kronn isolate agents from its
  data directory. Docker's default policy refused it, and stays the default:
  the option widens what the container may ask of the kernel (KT-2488).
- Docker: Codex and Copilot get Kronn's tools. Kronn wrote their
  configuration at the host's path, which does not exist in the container,
  instead of the folders Compose mounts. Plugins found in the CLI files and
  Vibe's trusted folders are read there too. When the Compose plugin is
  missing, the start says so instead of blaming the published image (KT-1981).
- Workflows: deleting a run, every run of a workflow or the workflow itself now
  removes the runs' worktrees and test checkouts, which stayed on disk with no
  record left to find them. A run in progress, or whose folder holds uncommitted
  work, is kept and named with the reason; commits not merged yet stay on their
  branch (KT-1197).
- Agents: `agent_list` shows LiteLLM and NVIDIA once each, with one state, and
  says until when an account is out of quota. `mcp_list` answers with the
  plugins and reads one whole with `server_id`; `disc_list` pages and searches
  for HTTP agents too; `disc_search` shows the passage it found. HTTP agents
  are no longer told to use tools they do not have (KT-2681).
- Agents: `agent_list` no longer gives a model count that `model_list`
  contradicts, and a repeated refusal names the agent that explains it. CLI
  agents are told the right way to read an API plugin's paths. `workflow_list`
  is paged and searchable: read `result.workflows`, and pass `next_offset` back
  as `offset` while it is present. `task_list` and `mcp_list` answer shorter by
  default (KT-2681).
- Workflow export: when the file carries an Artifact, the dialog lists what the
  Artifact's buttons launch and lets you add it. On import, those buttons launch
  the imported copies; before, they silently stopped working (KT-2673).
- **Vibe can run a command in a discussion with full access**, and read the files
  that access opens. Kronn refused both because Vibe names the action before it
  asks for permission. A refused command now says which level allows it. (#1390)
- Agents: a failed installation is explained in the interface language, on the
  agent's row and in the setup wizard, with the installer's own message as the
  detail (#1016).
- Task workers, dependency updates: a `pnpm-lock.yaml` in which pnpm 12 also locks
  itself is read. The worker gets its frontend packages, and the updates compare
  the installed versions (#1386).
- Runs: when LiteLLM returns no cost for a model, the step and its comparison say
  to set the model's price in the LiteLLM administration (#1149).
- Agents: a LiteLLM proxy set in Settings can be mentioned, chosen and added
  to a debate without `litellm` installed on the machine, and shows as soon as
  it is saved. A debate also refuses an agent switched off in Settings
  (KT-2478).
- External APIs: a second LiteLLM or NVIDIA connection can be chosen like any
  other: new discussion, agent switch, `@alias`, comparison, workflows,
  assistants and debt review. In a room it leads, its alias stays the room's
  agent and `@litellm` the native one; each keeps its own mode (KT-2670).
- Audits: a `url:` citation is checked for LiteLLM, Ollama and other HTTP models
  too, a page that failed to open backs nothing, and a resumed audit remembers
  the pages read before the interruption. The final check and the cross-agent
  audit apply the same rule (KT-1328).
- Planning: `add_tags` and `remove_tags` change only the tags they name, so two
  writers of one task no longer erase each other's (KT-799).
- Discussions: a batch still at work no longer offers « Run again », and its live
  counters are easier to read (KT-2271).
- Run details: a tool whose kind arrives after its start shows the right category
  at once, and a very long run no longer counts an old call twice (KT-1085).
- Projects and lists: two quick clicks no longer create, clone, migrate or delete
  twice (KT-1070).
- Audit briefing: refusing a card counts as « not provided ». Refusing the last one
  saves the briefing, and the audit no longer waits for it (KT-2098).
- Access: an agent held at a lower level by the former full-access setting shows
  that level, no longer « not confined ». The discussion's badge names the agents
  that run below its level (KT-2205).
- Exporting a workflow or an Artifact with many linked objects no longer holds up
  runs and discussions while it lasts (KT-2669).
- Agents: when OpenCode, Vibe, Copilot or another ACP agent stops on its own, the
  error shown is the one it wrote, no longer « Broken pipe » (KT-2197).
- Workflows: the file tools of a step run by an HTTP agent (LiteLLM, OpenRouter,
  Ollama, Custom) work in the run's worktree when it has one, no longer in the
  project's main checkout (KT-2527).
- Discussions: a discussion where a CLI session worked can be deleted even
  when messages of another discussion address that session; those messages
  keep the trace of their addressee (KT-2086).
- Discussions: a message aimed at the discussion's agent under another agent's
  name is refused with what to do, instead of being answered by the wrong one.
  Retrying a message after changing the agent asks the new agent (KT-2399).
- Task workers: a review request names only the provider fallbacks of the
  round being delivered, not those of earlier rounds (KT-1754).
- Task workers: a worker waiting for a slot shows its place in the queue in its
  own discussion, and the activity panel says it is queued instead of running.
  A reply silent for two minutes or more says since when (KT-1714).
- Task workers: a worker whose computer went to sleep is no longer interrupted
  for silence when it wakes: its clock moves by the time slept, and a worker
  process lost to the sleep is started again once, with a notice (KT-2236).
- Task workers: a long command still running (a build, a test suite) holds the
  silence clock of its worker, up to a bound. The notice of a worker stopped
  for silence says whether a command was running, and which one (KT-2229).
- Task workers: a worker process that ends badly after its delivery no longer
  shows the execution as failed, nor asks to reassign it: the status stays on
  the delivery and its review (KT-2235).
- Task workers: a resume is refused, as the status advises, when an interrupted
  worker ended twice in a row without delivering; the refusal names
  `task_exec_reassign` (#1269).
- Task workers: the review request lists the tests, functions and public items a
  delivery removed and did not add back, read from the diff, and the accepted
  report keeps them. After a WIP checkpoint, the next worker is asked to
  confirm or revert every change outside the ticket (KT-1775).
- Task workers: the status of a task is not changed by hand while its worker is
  being prepared, and the refusal names the execution. An execution stopped
  because its task was not ready can be resumed with its warmed lane, and
  `next_action` no longer names a call that refuses (KT-2230).
- Claude Code: when it stops a turn itself (turn limit, internal error), the
  answer it had given is kept, followed by the real reason. It is no longer
  shown as a provider error, and never read as a quota refusal (KT-2338).
- Workflows: an enabled workflow, a Cron in particular, can be disabled from
  its page (KT-2476). An Agent step whose agent answered nothing fails instead
  of succeeding; a tool call the agent was refused is listed in the step
  result and never reaches the next step's input (KT-2479).
- Orchestration: a backend restart no longer flips every escalated execution
  to Interrupted and back (KT-2552); a turn that names two connection agents
  wakes both (KT-2515); an OpenRouter connection is accepted as a task worker
  (KT-2537).
- Shadows: the merged result's refusal note reads in the interface language
  (KT-2498). The merge finds the worktree a step created, so it no longer
  refuses every real run (KT-1960, KT-1947); a step that fails before it
  starts says why no merge ran (KT-1938); two shadows can be compared when the
  main execution has no output (KT-2219). A run ends only after its shadows,
  within its own time limit, so a shadow no longer outlives its run or reads
  a workspace the next item moved (KT-2489, KT-2197).
- Claude Code: a room with many granted projects launches, and the refusal
  names the grants to reduce (KT-1971); its sandbox starts in a deep worktree
  (KT-2487).
- Browser plugins: Chrome DevTools starts on a profile of its own, so two
  agents no longer block each other, and the Docker image installs the
  browser the pinned Playwright server drives. A failed plugin call shows its
  own error in the turn, a plugin that failed to start is listed, and a missing
  Playwright browser names the install command of the version that runs (shown
  to copy, never run by Kronn) (KT-1975).
- Export and import: custom directives and profiles named in a step text, a
  payload or a Quick Prompt travel with the export and follow their new id on
  import; when a directive and a profile end up with different ids, the
  preview says it may happen and the import says which text to fix (KT-1843).
- Audit: a repository that already declares an agent through one of its files
  gets no second path for that agent (KT-2566).
- Rooms and runs: worker, quota, network and time-limit notices, and the
  merged-result reasons, follow the room or interface language (KT-2560).
- Interface: a project or Quick Prompt created outside the open tab appears
  without a reload (KT-2557); the author kind, `#id` pill and routing receipt
  of every message bubble read at 4.5:1 (KT-2561); the Artifact import
  notices keep their list bullets inside their box.
- Workflows: readiness checks a triggered run in the project it will run in
  (KT-2564). An HTTP request's final status names the earlier failed attempts
  and keeps the provider's answer (KT-2564).
- Access: below full access, a sandboxed agent is told that instruction files
  stay closed in any letter case (KT-2545).
- Rooms: a message addressed to a CLI is no longer lost when another process
  on the same bridge (a sub-agent) makes Kronn calls; it reaches the CLI's
  next wait, and `disc_meta` lists the turns the CLI has not answered yet
  (KT-2563).
- Interface: a selected collection row keeps its long name (KT-2499); on a
  phone, the « project not audited » notice folds to one line and a folded
  thread card's summary gets a second line (KT-2501, KT-2520); every text of
  the orchestrator bubble reads at 4.5:1 in every theme (KT-2502).
- RTK: activating or removing it for Codex or Gemini touches only what RTK
  wrote. Your `GEMINI.md`, your hooks and the options you set on RTK's own are
  kept, a linked settings file stays a link, and after a failure Kronn tries to
  put every file back with its mode. What Kronn 0.15.4 activated is recognised (KT-2612). Without a usable
  home folder, the activation says so and writes nothing (KT-2623).
- Docker image: `npx` no longer stops on a missing global package folder on
  Linux and WSL hosts (KT-2610).
- Docker image: Node 26 and npm 11 replace Debian's Node 20, out of support, and
  npm 9 (KT-2624).
- Mermaid: a diagram open in full screen follows the latest render and the
  theme (KT-2605).
- Audit: with the docs in a nested folder (`docs/kronn`), the source fingerprint
  excluded a root folder of the same last name and counted the published
  `checksums.json` as source, so the checksum baseline publication always failed.
  The docs folder is now taken relative to the project root.
- MCP: the sync no longer writes its config files back into the folder of a
  project that is gone (a removed worktree), which recreated an empty folder.
- Workflows: a Claude result flagged `is_error` whose turn completed with a model
  answer keeps that answer as the step's output (the turn's tokens and cost
  included), instead of failing a step whose work was done. A turn that carried a
  CLI-written error line still fails.
- Workflows: a step that calls a model over HTTP is stopped when the answer goes
  silent for its stall delay, no longer because the answer took longer than that
  delay in total. A shadow's own time budget replaces its step's maximum
  duration (KT-2633).
- Agents: a Codex run that reasons for a long time without printing anything is
  no longer stopped as inactive, as long as its session file grows. The reason
  for a stop names the signal that was missing (KT-2634).
- Workflows: a step with a JSON schema is no longer stopped as inactive while its
  tools work. A model that never answers still follows `on_timeout`. The Test
  button stops an Agent step after two hours, and each rollback Agent step stops
  after the run's maximum duration (KT-2217).
- MCP: `page_delete_dataset` and `qp_delete` no longer fail with "invalid JSON
  body" (KT-2602).
- Workflows: an Exec output that an Agent's prompt reads is cut at 512 KB instead
  of 100 KB, so a review receives the whole patch (KT-2594).
- MCP catalogue: Azure, BigQuery, Cloudflare, Datadog, draw.io, Google Cloud,
  Linear, Neon, PostgreSQL, SQLite and Stripe never started or answered. They now
  use what their publishers provide; Cloudflare, Datadog, Linear, Neon and Stripe
  sign in through the browser. PostgreSQL and BigQuery ask for their settings
  again. The add form shows a plugin's sign-in help even when it asks for no key,
  no longer asks for the keys of an older configuration, and a key the catalogue
  dropped can be removed. MindsDB is removed: its package does not exist (KT-2625).
- A workflow run without a project works in an empty directory of its own, removed
  when the run ends, instead of the system's temporary directory. Its shadows now
  run too, each in its own directory (KT-2572).
- An agent waiting for a job reads its current status and keeps at most one timer
  per turn, so a discussion no longer wakes itself again and again. Sending a
  generated media prompt again keeps the restrictions of its first request
  (KT-2637).
- Diagrams: the fullscreen view uses the colours of the current theme, and a
  diagram printed from a dark theme is drawn in dark ink on white (KT-2606).
- Usage: the costs card shows calls, priced calls and tokens per HTTP provider.
  A failed workflow attempt keeps the tokens and cost of its finished turns, and a
  call that failed before using anything is no longer a missing cost. When a
  provider returns no cost, Kronn says so instead of guessing one (KT-1215).
- Agents: Claude Code's shell starts in a deep worktree even when
  `/tmp/kronn-<uid>` cannot be used. A private folder replaces it, and the log
  says which one to remove (KT-2596).
- Export: a script argument is masked in more cases, such as a value compared with
  a named variable, or set through a list (KT-2599).
- A workflow export no longer masks a whole Python script because of a line such
  as `pin = json.load(f)` or `token = None`, which holds no value. A script with
  a text or a number under a secret's name is still masked (KT-2126).
- Rooms: job notifications, the audit's citation reminder and the validation guidance
  use the language of the room (KT-2573).
- Projects: deleting a project with its folder first stops its agents, commands, runs
  and task executions. When one does not stop in time, nothing is deleted (KT-2096).
- Export: more forms of a script argument are masked, such as a comparison with a
  function call (KT-2638).
- Rooms: a click left over from before a decision card was reopened is refused
  (KT-2641).
- CI: the images of merged pull requests are removed from the captures branch once a
  day; the former trigger never started (KT-2642).
- Windows: opening a worktree of a discussion, finding a project from one of its
  worktrees, starting an MCP program found on `PATH`, sharing dependency folders with a
  worker and naming files to an agent now work with Windows paths (KT-2643).
- Agents: on Windows, stopping a Claude Code or Codex turn also stops the programs it
  started, and the turn ends at once. On every system, output left unread when a turn is
  cancelled is dropped (KT-2647).
- Windows: cancelling an audit stops the agent and the programs it started (KT-2396).
- Validations: on Windows, a validation stopped by its time limit is reported as timed out,
  not as failed, and its programs stop with it. On every system, the output already
  written is kept when a program leaves the output open (KT-2648).
- Documentation check: on Windows, a clean merge is no longer sent back because a document
  is named with `\` on one side and `/` on the other (KT-2649).
- HTTP agents: on Windows, a file search such as `src/*.rs` finds the files in folders
  (KT-2650).
- HTTP agents: on Windows, an agent at Full access can open the other registered projects
  (KT-2651).
- Disk page: on Windows, the work folder of a discussion or a worker shows its owner and is
  no longer offered for deletion. Folders saved by an earlier version are recognized
  (KT-2655).
- Audits spend less time waiting for short Git commands to finish.
  The timeout for each command stays the same (KT-2041).
- CI retries temporary GitHub read errors before reporting an
  infrastructure problem. If the current revision cannot be verified,
  the check blocks the merge (KT-2600).
- A new push retires older CI tests and builds on the same pull
  request even if the initial notification lacks the run title.
  The room explains when a job never got a runner and reports
  any later test failure on the same commit (KT-2592).
- A local or HTTP model that writes its reasoning before a lone closing think tag
  no longer leaves it in the saved answer, in discussions, workflow steps and
  debates. The summary made before a debate no longer breaks its lines between
  words (KT-1939).
- When the provider of a discussion's agent refuses a turn (quota, rate limit,
  login) and no fallback is set, Kronn no longer calls it again at every message.
  One card says until when the agent is paused, with Retry and a change of agent
  (KT-2056).
- A model that an HTTP provider has retired is no longer called at every run. Kronn
  reads a connection's model list again before a launch when it is over 10 minutes
  old, and remembers a 404 or 410 from any discussion, debate, workflow step or
  shadow. The workflow check then names the step, the model and the connection, and
  a shadow on such a model is skipped with the reason (KT-2058).
- When an HTTP provider is temporarily busy after a tool call, Kronn
  sends the same request again without repeating the tool. The room shows
  how long it will wait and lets you stop the run (KT-2199).
- If an HTTP agent stops after using tools, the discussion keeps its
  partial answer and shows the provider error and token count. Near a
  known context limit, the agent answers with what it has (KT-2207).
- If an HTTP turn fails after using tools, the room asks before
  restarting the turn and warns that actions could run twice (KT-1855).
- Ollama discussions on the Reasoning tier let the model use its default
  thinking mode when tools are available. Replies may take longer and use
  more tokens. Qwen could propose a task instead
  of calling a file tool. Named HTTP connections now describe Planning tools
  when the run can use them (KT-2514).
- When an ACP agent (OpenCode, Claude Code…) stops responding, the
  inactivity message says whether the session was waiting for its first reply, for the model after a
  tool ended, or for more reasoning or text. The message includes no
  response content (KT-2556).
- A project folder with a decomposed Unicode name can create, list and
  release worktrees when Git composes the folder name. Distinct directories
  with equivalent Unicode spellings stay separate (KT-2249).
- Worktree checks read submodule switches like Git, including an empty
  value, a bare key and numeric zero. They preserve long-path and Unicode
  settings and explain which local rules are left out when a checkout
  has unsaved files (KT-2120).
- Cargo builds in a worker checkout keep working after Kronn moves or prunes
  the build directory of an integration seed. Kronn repairs paths in existing
  seeds and shows the repair or rebuild in the warm-up steps (KT-2244).
- The launch dialog can retry a Claude worker when the Git worktree limit
  is the only obstacle. Kronn checks archived reviews for safe cleanup and
  identifies remaining blockers. Failed workflow commands show the end of
  their scrubbed error output in the run (KT-1520).
- Codex task workers now build in the directory Kronn prepared for the task.
  Direct and ACP launches use the same build cache, scratch data and ports.
  A sandbox that cannot grant the build directory stops the launch and
  explains why (KT-2121).
- The MCP bridge warns when its script has changed. A short room read
  schedules a reload after returning the receipt. A completed message
  stays posted once (KT-2585).
- Room waits resume after a backend rebuild. Each continuous outage has
  its own time limit, and cancelling a wait stops further retries (KT-2586).
- Room messages retry a refused connection before sending. If a reply
  goes missing, the bridge asks you to check the room before resending.
  A rejected message reports the validation error directly (KT-2593).
- Room receipts distinguish missing sources from broken citations and
  locate them in the submitted text without quoting private content (KT-2589).
- Rooms recognize registered checkout paths and report existing access
  without opening an unnecessary approval card (KT-2459).
- Room participants and CLI senders can see when a reply is pending
  without an active wait, with instructions for resuming the same session.
  A recent reader can keep working without a warning (KT-2591).
- When an ETag disappears during a deferred Watch change, projects that
  already processed it skip the duplicate while the remaining project catches up (KT-1142).
- Workflow launches, quota switches and automatic fallbacks now keep the
  room, browser, tools and token budget an Agent step requires. An incompatible
  choice leaves the paused run unchanged (KT-2090).
- Workflows on native Windows keep approved script copies, generated media
  and long output in a local run folder. Kronn refuses links and junctions
  and names the scripted step in readiness when the run folder is unavailable
  (KT-2652).
- Docker: a folder added with `KRONN_EXTRA_REPOS` under the home is also mounted
  at its host path, like the primary one. With the Docker socket enabled, the
  `docker` commands of Exec steps and of the project Docker panel find its
  files. Known credential paths below a mounted folder stay hidden,
  and Kronn refuses a folder that is one of them (KT-2485).
- Docker startup preserves an explicit `KRONN_DOCKER_SOCKET=1` when it
  regenerates `.env`. An environment setting takes precedence, and only
  `1` enables the socket (KT-2485).
- When Docker cannot share the internal MCP script with the host, project
  registration and the Plugins page now explain which file to mount and
  how to set `KRONN_INTROSPECTION_PUBLIC_PATH` (KT-2581).
- Exec steps in new Docker workflow runs can use the host path to the
  run’s worktree even when Git created it under `/host-home`. Kronn checks
  the same directory it runs the command in (KT-2490).
- Docker startup now explains how to mount the internal MCP script when
  it is missing, even before the first project is added. A new project
  with linked plugins gets its MCP configuration immediately, even while
  another workflow runs (KT-1981).
- Vibe can open a session when a plugin name contains spaces. Sync updates
  existing Kronn entries to match Vibe’s names. ACP session errors now list
  the project servers declared at startup (KT-2052).
- When Codex cannot protect all paths in a discussion, it names the projects to
  open for reading or remove in the saved interface language (KT-2579).
- Editing a message to mention a connection now routes the revision to that
  connection, even if the client supplies no targets (KT-2516).
- The plugin scan shows its explanation in the interface language. Expand
  Technical details to read the original diagnostic (KT-2340).
- Workflow validation names steps in French using the terms from the editor.
  The run view summarizes task boards, Artifact updates and blocked API calls
  in the interface language and keeps the original output available (KT-2518).
- An audit reads the repositories linked to its project, read-only and without
  their secrets. One it cannot open is named once with the reason, and the audit
  goes on. At Full access the agent is not limited by Kronn (KT-2457).
- Before a push, the repository hook checks the outgoing branches for
  documentation citations displaced by a late edit (KT-2590).
- Playwright stops before starting the app when no test backend is set.
  Direct test requests no longer default to the local Kronn instance (KT-2245).
- A run card keeps the newest status received from its parent or its
  own refresh, even while the card is off screen (KT-2376).
- Worker capabilities explain the macOS validation limit on local connections.
  Failed Vitest runs through npm and pnpm show the error before the file counts (KT-1985).
- Agent cards show why a model is on cooldown and when it will return.
  Operators can clear one pause without affecting other models or a renewed pause (KT-2128).
- The workflow editor warns when a Bash command substitution contains a
  heredoc that macOS Bash 3.2 may reject because of an unmatched backtick (KT-2483).
- Shared discussions use the same system certificate trust as pairing,
  including company proxies with a trusted private authority (KT-2363).
- The current execution principal can set and clear live checks from the
  bridge and verify them from an HTTP discussion. A refusal explains who
  can act when a check still needs evidence (KT-1961).
- A manual workflow launch can supply a single foreach item as JSON in
  `variables.current_task`. Its fields resolve in step templates (KT-2133).
- Explain missing and partial prices in step comparisons, label local
  Ollama runs and price direct Fable 5.2 replies with detailed usage (KT-1937).
- Replay recent gaps in shared discussions, keep new misses during a
  concurrent reconnect and skip unreadable rooms without losing healthy ones (KT-2445).
- Documentation checks locate moved definitions even when the previous
  lines still call them. Mark intentional references with `#symbol@use` (KT-2294).
- Skip JSON decoding and copying for clean workflow histories during
  the migration 293 credential check (KT-2477).
- Refuse unknown MCP arguments before acting, including a mistyped
  discussion selector. Each append receipt names the destination discussion (KT-2008).
- Refresh the visible Artifacts list every ten seconds and on return
  to the tab, without reloading the open panels more often (KT-2574).
- The workflow guide lists every supported step type and explains isolated
  Quick Prompt runs. Both task update manuals describe which lists are replaced (KT-2211).
- Commit audits respect job and step overrides of workflow shell defaults
  and recognise explicit Bash and sh commands that stop on failure (KT-1393).
- Audits trace API versions to request handling code and compare older
  CI pipelines with tracked files and runtime requirements (KT-1419).
- Workflow editors can add suggested references together after reviewing
  the environment variables that Exec steps will receive. The suggestions
  leave scripts and data unchanged (KT-1843).
- Quick Prompts and Quick Exec explain failed saves and imports in the
  interface language. Both editors keep the draft and accept names of up to
  200 Unicode characters, including accented letters, Chinese and emoji (KT-2377).
- With Docker, Settings warns when the RTK of the computer is older than
  the image's, whose instructions it may not understand (KT-2613).
- Task creation and editing show the limit of 200 acceptance criteria and
  500 characters per criterion. A rejected write identifies the item and
  its length without quoting the text or changing the task (KT-2603).
- CI cleanup logs distinguish a missing title in the initial event from
  the action verified by run ID (KT-2592).
- The directive, profile and skill editors explain failed saves in the
  interface language and keep the draft. The 1,024-character limit on skill
  descriptions now counts Unicode characters (KT-2377).
- In a shared discussion, a contact can attach a file only to a message it
  delivered. Names and titles from contacts lose invisible characters and
  padding (KT-2445).
- The access journal explains approvals and withdrawals in the interface
  language. It keeps the original names and shows older entries even when
  the details needed for a translation were never recorded (KT-2161).
- The workflow wizard explains limits and validation errors in the
  interface language while keeping technical details available. Names can
  contain up to 200 Unicode characters (KT-2377).
- The generated TypeScript type for a shadow merge report now accepts
  a null note code. Generating types also produces fewer Serde warnings
  for fields that distinguish an omitted value from an explicit null (KT-2621).
- The Docker backend now includes bubblewrap and socat. If the container
  cannot isolate agents, Default access explains what they can read and
  how to check the sandbox. Docker’s security settings stay unchanged (KT-2488).
- The workflow import dialog explains rejected files and settings in the
  interface language. The file and project stay selected, with the original
  server message under Details (KT-2377).
- Pressing Escape right after an Artifact import with something left to set up
  opens the imported Artifact, as the other ways out do.
- The run view now explains test worktree errors in your language. You can
  expand the server details and retry creation or cleanup. If cleanup
  fails, the worktree path stays visible (KT-2377).
- Testing a saved branch now checks the actual commit in the run’s test
  worktree. If it differs, Kronn shows the current commit and path, leaves
  local work untouched and asks before cleanup (KT-2672).
- Gate decisions and run resumes now explain refusals in your language.
  The Gate keeps your feedback and selection after a refusal and warns
  when it cannot load the return steps for this run (KT-2377).
- After a Goto skips steps, choosing **Request changes** at a Gate now
  reruns the chosen step without executing the skipped steps. Approving
  the next review continues past the Gate. Contributed by Barbé Rémi
  (KT-2474).
- Reopening an Artifact that has not changed no longer downloads it again. From
  another machine, a 16 MB Artifact reopens in 0.4 s instead of 3 s at 50 Mb/s,
  and Artifacts travel compressed (KT-2073).
- Plugin settings now explain refusals in your language. If Kronn cannot
  read an existing plugin context file, the editor stays closed so you
  cannot accidentally replace the file with a blank template (KT-2377).
- Adding a project, cloning a repository and changing a project path
  now explain refusals in your language. If Git finished cloning before
  the project could be saved, Kronn names the folder you can reuse
  (KT-2377).
- Agents: Gemini CLI can use its stored API key without Kronn reading it.
  Settings separates the permission to start a native agent from sign-in.
  A discussion or Quick Prompt reports all missing setup steps together (KT-2680).
- The workflow log records the effective shadow merge setting, identifies each attempt by run and result index, and confirms when the final report was saved (KT-1938).
- Pull requests: CI Verdict checks a later build or test attempt even after several retries. A genuine failure from the latest attempt stays red (KT-2683).
- Rooms: one CLI reply can acknowledge several peer messages. Confirmed repeats show a short reference and an interrupted first delivery still returns in full (KT-2682).
- The room and bell show planned reviews, project suggestions and open findings alongside CI. A green check no longer suggests merging while a required review is outstanding (KT-2595).
- On macOS, enabling scheduled workflows can no longer leave the desktop waiting for a command whose output pipe the keep-awake helper inherited. Scheduled workflows and active runs now share one helper, which exits when the last one releases it (KT-2684).
- Agents now see when an HTTP connection failed its latest check, and `model_list` excludes its models from `usable` results while that check is fresh. `agent_list` shares repeated explanations, `disc_search` dates matches and `disc_load_other` accepts `from: -5` for the last five visible messages (KT-2681).
- A failed Playwright call that reports a missing Chrome for Testing now offers the operator a button to install the pinned browser on the Kronn server. The button shows the command and respects strong confirmation (KT-1975).
- Quick Prompt batches, comparisons, favorites and version history now explain refusals in the selected language. A failed history request no longer looks like an empty history (KT-2377).
- Resuming an interrupted or paused run says why it is refused again: its worktree is gone, with the branch that keeps its commits, or the workflow's limit is reached. The activity panel says it in the interface language too (KT-2377).
- Workflow page: the card of an Agent step without a shadow now offers « + Shadow », so the first one no longer needs the step editor (KT-1712).
- Export: a script that holds one value to hide keeps the rest of its code. Only the value is replaced, and the export and the import preview name its line. When the end of the value is not certain, the whole script is still hidden (KT-2126).
- Two shadows or two task workers that start together in one project no longer lose one of them: Git could stop on the other's half-created worktree. Their worktrees are now created one after the other (KT-1938).
- A pnpm command run by a worker or a validation no longer reinstalls the packages of your own checkout. pnpm 11 and later did it through the links of the worker's folder, and the commands of your `node_modules` stopped working once that folder was removed; `pnpm install --frozen-lockfile` in your checkout repairs one already hit (KT-2690).
- Every AI step of a workflow shows its main agent or decision model in the same
  « Principal » row, with or without shadows, and the Agent step reads « Agent (AI) »
  (KT-1712).
- Settings → Disk says which of Kronn's own folders hold unsaved work (KT-1197).
- Settings → Disk lists the Kronn branches and backups that no folder is on, with their task, last commit and merge state, and warns when a project passes a number or a size of folders you can set (48 folders and 100 GiB by default, 0 turns it off). Kronn now removes its own empty folders and merged branches that nothing has used for 7 days; anything holding work stays (KT-1197).
- When a workflow step fails, Artifacts can still receive data from successful steps. The run stays failed and lists the datasets published, unavailable or refused (KT-718).
- Artifact reads now honor compression through a declared TLS proxy on the same host. Direct local reads still skip it (KT-2073).
- Agents: `agent_list` identifies the cached model count and points to `model_list` even when the count is unavailable (KT-1679).
- Workflows, Quick Exec, skills, profiles and directives explain refusals in the interface language. The workflow editor reports failed script checks. A refused Quick Exec batch identifies the command the person read and explains that none were activated (KT-2377).
- Discussions explain refused messages, edits, settings and attachments in the selected language. A new discussion title can contain up to 500 Unicode characters, including accented letters and emoji (KT-2377).
- Discussions keep the Git diagnostic alongside guidance in the selected language. Invitations and external API connections explain failures, including partial saves (KT-2377).
- The setup wizard keeps saved scan folders and your changes when the folder list arrives late after a reload. If it cannot read the list, you can retry before saving (KT-2691).
- Setup, settings, message search and session links explain more failures in the selected language. Recovery and reset messages identify which changes took effect (KT-2377).
- Project settings and Git actions explain refusals in the selected language. A blocked branch switch identifies the discussions using it, and the hook limit is shown in bytes (KT-2377).
- Workflow validation and readiness checks now give technical details in English alongside localized guidance. Command refusals show the affected step, binary and allowed programs (KT-2377).
- API quick actions and media requests explain refusals in the selected language. A refused batch keeps its input and shows why it failed. API action names now use the same 200-character limit as other quick actions (KT-2377).
- A failed folder exclusion now leaves the source tree open and ready to retry. Searches distinguish a refusal from an empty result. Project documents, audit steps, Docker, contacts, learnings and workflow bundles explain refusals in the interface language (KT-2377).
- Explain why a comparison, audit, project change or model setting failed in the interface language. A refused reference image limit shows the supported maximum and keeps the typed value editable (KT-2377).
- Show localized instructions for failed setup, imports, workflow steps, discussion actions and audit cancellations. Project settings now show the saved agent file location even when removing old files fails (KT-2377).
- A CLI that misses a tool update now gets one private warning naming the affected tools. The discussion marks that participant until refresh. After restart, one call recovers the same seat, active tasks and unread messages (KT-2693).
- A returning CLI now finds its running tasks, workflows and background jobs alongside the latest pull request observations for its tasks. Recovery stays local and shows only work linked to that session (KT-2698).
- Citations of a unique definition can now follow the code as it moves. New citations prefer `path#symbol` by default. Settings can request line numbers, and existing ranges and call sites still work (KT-1728).
- Desktop app on macOS: Kronn reads its key in the keychain once per start instead of four times. macOS showed up to 7 password windows; it now shows two at most after an update, and none once you chose « Always Allow » in both (KT-708).
- Navigation and requests omit absent options. Retried messages keep their recipients, and clearing a shadow setting removes the override. TypeScript 6 and 7 report 309 fewer optional property errors (KT-2609).
- The workflow wizard omits cleared step overrides and empty creation options. Updates keep explicit resets for concurrency settings, guards and retention (KT-2609).
- Workflow and run details omit unavailable actions and project filters. A child run without a link to its root has no direct resume action (KT-2609).
- Quick Prompt launches omit empty skill, profile and directive lists and the default tier. A workflow imported from a file omits repository tracking fields (KT-2609).
- Review requests include only the fields for the chosen decision. Fresh audits omit retry options, and clearing a step model or reasoning effort removes its override (KT-2609).
- Settings screens omit absent options, with no change in behaviour. TypeScript 6 and 7 report 27 fewer optional property errors (KT-2709).

### Internal

- Tests: `cargo test` passes without nextest on macOS. The tests that share
  process state each run in their own process (KT-1608).
- Tests: nine frontend tests no longer depend on their order or on a fast machine
  (KT-1521).
- The React hooks and their tests now pass strict TypeScript index checks.
  When a dialog loses its last control, Tab can focus the dialog itself (KT-2609).
- The backend is built with the Rust 2024 edition. Shipped code changes an
  environment variable only at start-up, before any thread (KT-2616).
- CI runs the access-level E2E specs, and the desktop build fails on any
  warning of the backend crates, now fixed (KT-2550, KT-2551). Two flaky tests
  made deterministic (KT-2548, KT-2389). The docs say `generated.ts` is
  regenerated by `make typegen`, never edited by hand (KT-1928, KT-1073).
- Docs: `make docs-reanchor` maps each citation from the commit that wrote it,
  so a second run never moves a citation twice and a homonym never captures it
  (KT-2565).
- CI runs the publication-authority E2E spec on its own sandbox backend and
  the real popup-attachment spec (KT-2562). The sixty-project room test no
  longer depends on the length of TMPDIR (KT-2460). The testing guide says how
  tests stay away from the host's MCP configuration.
- Dependencies: every Rust crate, npm and Python package, image and CI action
  brought to its latest version, majors included, except those the pull request
  lists with their reason (KT-2584). `cargo deny` checks both Rust graphs, and
  the desktop crate's tests run on every tested pull request (KT-2611).
- Backend: what an agent may reach (access rule, trust levels, sandboxes, hidden
  credentials) becomes its own crate, `kronn-access`; Git, worktrees and a
  worker's lane become `kronn-git`; skills, profiles, directives and the storage
  of workflows and Quick items become `kronn-resources`; the agent runners and
  their connections become `kronn-agents`. All four sit between `kronn-l0` and
  `kronn-l1`, which goes from 195 000 to 36 000 lines. No change of behaviour
  (KT-1926, KT-2135).
- Backend: a change of `main.rs` no longer rebuilds `kronn-l0` and the crates
  above it: the tests that check the source of another crate read it when they
  run (KT-2631).
- Docker: the published images are built from external images pinned by digest and
  from tools checked against a sha256 kept in the repository. ccusage installs from a
  lockfile. A release can still differ by its system packages (KT-2627).
- Docker: the image installs the Playwright browser and its system libraries from a
  lockfile. Agents can still not change them (KT-2597).
- Backend: discussions, projects, project audits, agent tools, question cards and
  documentation rules are now crates of their own, and the tests that need no server
  compile apart from it. The largest layer goes from 199,000 lines to 29,000, with no
  change in behaviour (KT-2135, KT-1926).
- Backend: the workflow engine, the workflow steps, the execution of planned tasks, its
  journal, the jobs an agent starts and the configuration a run keeps are now crates of
  their own. Their former layer goes from 199,800 lines to 10,400, with no change in
  behaviour (KT-2135, KT-1926).
- Backend: processes and files, the models, the scan of a repository, keys and encryption,
  the database, the settings, agent detection and the storage of discussions are now
  crates of their own. The former lower layer, 196,100 lines, is gone: the largest of the
  eight holds 37,200, with no change in behaviour (KT-2135, KT-1926).
- CI: the nightly Windows run builds the backend tests once and runs them in four parallel
  groups (KT-2644).
- The redaction test now counts the bytes searched on repeated scans.
  It still times the real redactor (KT-2519).
- The desktop port reuse test holds its reservation so parallel tests
  cannot take the port between binds (KT-1521).
- The frontend tests reset shared data between cases. A nightly run
  shuffles the tests and prints the seed so developers can replay the order
  (KT-1521).
- On macOS, tests that need a local socket or a process lookup now
  check whether the sandbox allows that operation (KT-2042).
- Developers can run a short selection of prebuilt tests before
  Clippy with scripts/check-prebuilt.sh. Both checks run even if the tests
  fail (KT-2640).
- Tests write executable scripts through a child process on Unix so
  that a concurrent launch cannot keep the script open for writing
  on Linux (KT-2381).
- Backend crates no longer declare 118 external dependencies they do not
  use. Resolved versions and features are the same (KT-2620).
- Backend crates export about 1,300 fewer items, so the compiler now reports
  the functions nothing calls. 31 of them are gone (KT-1926).
- The macOS linker warning about a large `__eh_frame` section is explained:
  it appears in development builds, not in the released app (KT-2622).
- PDF attachment tests cover embedded font subsets, multilingual text,
  text drawn by a Form XObject, graphics-only pages and the input size
  limit (KT-2619).
- Worker dependency fetches and front matter tests now use the YAML
  Organization’s maintained parser. The existing pnpm file size limits
  and single-document rule still apply (KT-2618).
- Before pushing, `make qualify` runs the local PR checks and reports skipped checks and reused commits. `make qualify-status` shows which builds are waiting and who holds each slot (KT-2678, KT-1772).
- Windows tests check that Cargo seed outputs stay intact and lane checks report `NotChecked`. Tests that require POSIX path relocation run on Unix (KT-2244).
- Check three stricter TypeScript options per source file with both compilers in CI. The discussion helper now skips missing entries and the first planning request omits the cursor (KT-2609).
- TypeScript 6 and 7 now enforce `noPropertyAccessFromIndexSignature` and `exactOptionalPropertyTypes` across the frontend. Requests distinguish omitted fields from explicit resets. Unchecked index access keeps its per-file limits (KT-2609).

## [0.15.4] - 2026-12-20

### Security

- Plugins: more credential forms are recognised in a plugin's headers and
  arguments, so they are masked wherever Kronn shows, logs or exports them:
  quoted values (also behind escapes and references), values after a scheme
  word (`Token token="…"`), and header names such as `X-Api-Keys`,
  `X-DbPassword` or `X-SessionValue`. Ordinary settings stay readable: a
  boolean, a short number or a setting word under such a name
  (`X-Token-Limit: 4096`) is not masked.
- Plugins: replacing a credential argument with a new value counts as a change
  for the launch approval even when the value is the same, and a masked value
  sent back unchanged keeps the stored one.
- Shared discussions: a message received from a peer is never shown as this
  side's orchestrator, and the cards it contains stay plain text.
- Dependencies: `semver` (6.x and 7.x) and `minimatch` updated in the frontend
  lock file; the frontend audit passes with no new exception.
- Strong confirmation: with an authenticator enrolled, widening a project's
  validations access, installing an agent from its card, and opening Docker to
  the validations from Kronn's Docker elevation card ask for the code;
  narrowing an access asks for nothing. An agent install names a missing
  prerequisite (Node.js, uv or Homebrew) before it asks for the code. While the
  stored API token cannot be read, the locked screen lets the owner set a new
  one with the authenticator code.
- The frontend development server now uses Vite 8.3.7 (GHSA-p4f5-76q4-ffq7).

- Plugin launch approvals survive configuration edits only when the stored
  launch is already approved and the change permits it. The approval view
  masks sensitive values using the parsing rules of the consuming runtime.
  Tool-specific password detection in exports retains the 0.15.3 behavior.

- Dependencies: `cookie` 0.18.3 in the desktop lock file (RUSTSEC-2026-0594).
  The desktop build does not compile the crate's private-cookie code, and
  0.18.3 changes nothing else.
- Dependencies: `url` 2.5.9 (RUSTSEC-2026-0592). `url` 2.5.9 also escapes a
  caret in a path (`^` is sent as `%5E`), so the API access policy's canonical
  form now escapes it too: the characters it escapes in a path are space,
  quote, angle brackets, backtick, caret and braces. `/a^b`, `/a%5Eb` and
  `/a%5eb` are one destination again, a stored rule written with a raw `^`
  applies to every spelling without a migration, and a policy holding two
  spellings is refused at save as two rules. Scrubbing by value follows the
  same serializer: a secret is also masked in every form `url` sends it in, a
  path (alone or glued inside a segment), a raw query, a form-encoded query, a
  query read back and written again (a cross-origin redirect, link-header
  pagination: `AbC+dEf/ghIJ==` is resent `AbC+dEf%2FghIJ%3D%3D`), a fragment
  and the user info (password, user name), derived from the crate, so
  `bot123456:AbC^dEf`, sent as `bot123456:AbC%5EdEf`, and a password
  `P@ss!word1`, sent as `P%40ss!word1`, no longer show in a step summary or
  error. Each form is also masked without its trailing slashes (a base URL
  loses them), and a secret stored pre-encoded (`Abc%5Edef%3Aghi`) is masked
  decoded too. The request line in a summary or error prints the query as it
  was sent, with only secret-named values and the user-info password replaced
  by `***`, instead of decoding and re-encoding it into a form no scrub knew.
  A part `url` hands back serialised (a URL secret's password, user name,
  query, fragment and each query value of 8 bytes or more, a webhook's path
  token and user info) is masked decoded too, as a server would echo it, and
  each query value also as written in the URL (`AbC+dEf/ghIJ==`, which
  `url` hands back as `AbC dEf/ghIJ==`); a pair with no `=` (a bare token,
  `?a=1&SecretToken`) counts as a value, and a value holding `;`, which no
  parser splits, also masks its pieces (`token=AbC+dEf/ghIJ==;v=1` masks the
  token alone, a later piece only from 8 bytes). A non-ASCII secret used as a host
  label is masked in its IDNA form, a short form holding a percent escape
  also with lower-case hex, and a URL secret's user name only from 8 bytes (a
  short one, `user`, rewrote every `"user"` key of the data). A second,
  diagnostic set adds the path segments of a URL secret of 8 bytes or more (a
  webhook URL used as a base URL), masked in error excerpts, transport errors,
  summaries, logged errors and the output of a failed step, never in the data
  of a successful response, where `services` is an ordinary word: a 2xx body
  echoing a path token alone is handed on as it is, so keep a bare origin in
  the env value and the path in the endpoint. A later `;` piece that is
  `key=value` (`?v=1;token=…`) also masks its value from 8 bytes, a bare query
  token is masked form-decoded too (`AbC+dEf` echoed `AbC dEf`), and a path
  segment holding `;` (`/hook/AbCdEf123456;v=1`) masks its pieces from 8 bytes,
  for a webhook and in the diagnostic set. A webhook's `Authorization: Basic`
  header is decoded to its password and `user:password`, as an API call's
  already was (one shared function, the scheme in any case), and the notify
  step's send and public-IP failures go through its set. The off-origin
  `Link: rel="next"` warning logs the next and base URLs scrubbed by the
  diagnostic set, not only with secret-named query values masked. A URL
  secret's whole query and fragment are masked only from 8 bytes (`?ok`, `#id`
  rewrote every `"ok"` or `"id"` key of the data); the request line still hides
  the whole value. Limits: a secret whose form falls
  under 8 bytes once the parser strips its tabs or newlines, or once its
  trailing slashes are trimmed (`a///////`), is masked only as a whole token.
  A part of a URL secret is split on `/`, `&`, `=` and `;` only: a token glued
  to other text by any other character (`,`, `|`, `:`) is masked only with
  that text. A non-ASCII secret glued inside a host label
  (`api-{TENANT}.example.com`) is not covered (Punycode encodes the whole
  label). A non-secret query value of 8 bytes or more inside a URL secret
  (`?mode=production&token=…`) is masked in the data of a successful call too,
  and a part under 8 bytes is not masked alone, the password excepted.
- Dependencies: `calamine` 0.39 (RUSTSEC-2026-0628). The spreadsheet reader is
  unchanged.
- Dependencies: `dompurify` 3.5.0, pulled in by mermaid (GHSA-hrxw-jjj6-2g2j,
  GHSA-qm7q-q8h9-jg8q).
- Dependencies: `protobufjs` 7.6.6, pulled in by onnxruntime-web for the
  voice features (GHSA-vr58-973w-rrxh).
- Plugins (KT-2333): a plugin adopted from a local CLI file is written into no
  CLI file, and a project-local entry is linked to the one Kronn project at its
  path, or to none. Before, a user-level entry was written into the global
  files of all four CLIs (Claude, Codex, Gemini, Copilot). **If you adopted
  plugins in Settings before this version, check their scope on the Plugins
  page.** Two plugins with one name but another command, arguments or URL are
  no longer merged, and an add or a rescan merges only into a plugin with the
  same launch and the same credentials. With authentication off, every plugin
  change, the scan of the host CLI files and the creation of a project with
  plugins now need a local caller or a token. A project's file declaring a
  catalogue plugin with other arguments keeps them, and a rescan unlinks from
  the project a plugin, detected or written there by Kronn, whose command,
  arguments, URL or credentials the file no longer declares. A plugin that
  loses its last project (by a rescan, an unlink, a project deletion or an
  import) also leaves the local CLI files, and linking a plugin to a project
  that no longer exists is refused and changes nothing. A rescan takes no
  plugin from an entry as Kronn wrote it, nor from Kronn's own
  `${KRONN_MCP_…}` references under Docker or `kronn-internal`: beside each
  file, Kronn records a keyed digest of every entry it writes, never the
  credentials; a file from an earlier version is compared with the plugins
  until its next sync. An entry you edited replaces the plugin in that
  project; a URL entry that replaces a Streamable plugin stays Streamable.
  When two plugins share a
  name in one file, that name is left out of it and every other plugin is
  still written, so removing another plugin always reaches the disk; the
  project's sync status and the Plugins page name it. A plugin whose
  credentials cannot be decrypted, after a change of key too, keeps its
  entries in the project files as they are until its credentials are
  entered again, even under a shared name; a rescan neither adopts them,
  edited or not, nor unlinks it, and every other plugin is still
  written. Adding, renaming, widening or linking a
  plugin so that it would share a name with another in one file is refused,
  naming both, and an adopt or an import takes the first free name
  ("name (2)"), as the add dialog now proposes; a rescan keeps the name its
  file declares. **Unticking "Also available in my local CLIs" removes the plugin from the four CLI files,
  including an entry you had there before Kronn managed it, and Kronn keeps no
  copy: save that entry first if you still need it.** The plugin list no longer returns a
  digest of the credentials, and a backup no longer holds one.

- Access levels: a room turn or a debate turn whose access level cannot be
  read, or whose project folder overlaps Kronn's data folder, is refused before
  any agent starts, and the room says why. Below Full access, a confined Claude
  Code turn opens no granted project folder.
- The room's access panel and the discussion, workflow and launch forms say
  what each agent really reaches: Codex under Docker or on a host without a
  sandbox, workflow steps at Full access, and HTTP agents whose model runs
  without file tools.
- Projects: creating, cloning, bootstrapping, moving or importing a project,
  and saving a linked repository, refuse a folder inside Kronn's data folder or
  containing it, before anything is written there.

### Added

- Rooms: one ticket across several repositories. In a room with Full access,
  or with a `code` grant on the other projects, the principal can hand one task
  per repository to task workers (CLI, local or HTTP agents). Each delivery
  comes back to the principal for review and is integrated on a branch of its
  own repository; the room can create that integration branch in a
  code-granted project (KT-2387). A « Branch publication » card then lists each
  repository's integrated branch, its commits and the size of its diff. After
  your confirmation, Kronn pushes the branches you kept and, on GitHub and
  GitLab, opens one pull request per repository against its default branch,
  optionally as drafts. A repository with no push destination named `origin`
  stays integrated locally, and the card names it while the others stay
  selectable. After a reload, the card shows what is already published, with
  each pull request, and offers again a branch that moved since. A repository
  left unpublished, or whose push or pull request failed, says why in the
  room's language (a branch that moved, a repository that no longer exists,
  `gh` or `glab` missing, a refused authentication). With an authenticator
  enrolled, the code dialog names the publication it confirms (KT-2353, #985).
  The card's title shows in the reader's language (KT-2505, #1223), and a reply
  quotes the card by its title.
- Ollama: when a run is refused because its prompt does not fit, and raising
  the model's context override would help, the refusal card offers a − / +
  stepper for that override. A tool-free step or shadow sizes its answer from
  the prompt estimate (up to 32,768 output tokens by default; a step or shadow
  can set its own `max_tokens`), with a margin learned from the input counts
  Ollama reports. Kronn keeps each installed model's parsed profile on disk,
  keyed by endpoint, tag and installed digest, and reuses it after a restart;
  the cache holds no prompt, answer or endpoint URL.
- Activity bell: while Kronn rebuilds its backend in the background at start,
  the bell shows one live notice. It clears when the binary is unchanged,
  reports the swap, and confirms readiness after the health check. A failed or
  blocked update leaves the running backend in service.
- Settings: five sub-pages (You, Agents and models, Work, Security, System)
  with a search that finds a setting, an agent or a sub-page by name. Links to
  the former single page land on the right sub-page and section. A sub-page's
  section links stay in a band under the top bar, and the design system
  gallery has a sub-page of its own (KT-1923, KT-2017, KT-1987). A Settings
  card shows one action and puts the others in a « … » menu; Uninstall and
  Delete are red and ask for a confirmation (KT-1925). The page title heads
  the list column (KT-2254).
- Activity bell: it opens the side panel, in three sections by urgency
  (« Waiting for you », « In progress », « Recently ») with one row of category
  chips. Pinned, the panel stays open through clicks and navigation; unpinned,
  it closes on a click outside, a page change or Escape. The bell's badge
  counts only what waits for you. The panel opens narrow, and widening it
  folds the page's list to its rail (KT-2247, KT-2253).
- Discussions: the composer shows Attach, Mention, Dictate and a More menu,
  then Send, which becomes Stop while an agent works; a setting that is on
  shows as a chip (KT-1905). A queued, waiting or running reply, and a
  workflow step in a room, show one « agent is working » block with the
  agent, its model, the phase and the elapsed time (KT-1906). The notices
  about a room share one slot above the thread and one in the composer: the
  most urgent shows and the others are counted (KT-1904). Every message is
  drawn the same way, and every card in a thread shares one header, state and
  footer; Ctrl/Cmd+Enter runs a card's main action (KT-1902, KT-1903).
- Agent picker: one picker wherever an agent is chosen (a field, a compact
  chip, a multi-choice list or an exact model). It lists each agent's modes
  with their model, then its other models and your recent choices, and marks
  a free model « Free »; a discussion can be created on an exact model or
  switched to one (KT-1885, KT-1993, KT-1994, KT-2010, KT-2013). An agent, its
  role and its model show the same way in the header, the messages, the
  participants and the activity (KT-1935, KT-1936).
- Decision cards: « Decline » with no message only closes a pending card: no
  agent is told and nothing is launched. A pending card shows its place among
  the room's pending cards (« 2 / 3 ») with previous and next buttons, and the
  banner above the thread offers « Decline all » (KT-1955, KT-2287, KT-2288).
- Agent instructions: skills, profiles and directives are created and edited
  in one place, Automation › Agent instructions; elsewhere they are picked
  (KT-1924).
- Access: one « Access » panel for a room and a workflow, opened from the
  header chip, shows the level the agents run at and the projects opened to
  them (KT-2185).
- Workflows: a step execution whose output is a complete HTML page opens as an
  Artifact, and a step's shadows render side by side in a mosaic, grouped in a
  run folder (KT-1990).
- Import and export: an Artifact or workflow import lists each plugin or model
  connection the file needs and this Kronn lacks, with the steps that use it,
  and binds it to a local connection or leaves it to configure later
  (KT-2203). An export includes the Quick Prompts, workflows and Artifacts that
  its scripts and prompts cite by id, and the import points those ids at the
  copies it makes (KT-2206). A shared workflow binds its repository skills to
  the importing project, a published workflow names the custom skills it does
  not carry, and an import lists the skills it cannot find (KT-2187, KT-2188).
- Tasks: a task is removed by archiving it from its « … » menu, and Restore
  brings back its previous status; a task with a running execution cannot be
  archived (KT-2243).
- Batches: an Isolated batch child gets its own worktree, and a child whose
  worktree cannot be made is refused with the reason before any agent starts.
  MCP `qp_run` and `qp_batch_run` take the same isolation and base branch as
  the interface, and the sidebar can stop a running batch (KT-2209). A batch
  delete names, in a few words, every worktree it keeps and why (KT-2270).
- Rooms: a task of another project, launched from a room that holds a code
  grant on it, runs in that project's campaign on its own base branch
  (KT-2354).
- Workers: a validation or a workflow Exec step can run past 30 minutes, up to
  a ceiling set in Settings › Workers and per project; a timeout names the
  ceiling that stopped it (KT-2129).
- Workers: a worker whose provider cannot be reached is parked once a probe of
  its endpoint fails too, and resumed when the endpoint answers; one still
  refused after 30 minutes is escalated (KT-1777).
- Workflows: a Claude Code Agent step can drive the owner's Chrome through
  Claude in Chrome (`agent_settings.owner_browser`, "Owner's browser" in the
  step editor). Only a human grants it: an agent that gives it to a step, or
  changes a browser step's prompt, agent, Quick Prompt, skills, profiles,
  directives, MCPs, declared tools, read-only repositories or room, is refused,
  and so is one that changes any step, variable, the trigger, project or workspace of a workflow that
  holds a browser step, since its prompt can cite them.
  The run must be at the Full trust level, one such step runs at a time, a
  fallback never moves it off Claude Code, and it is refused under Docker. See
  `docs/guides/owner-browser-step.md`.
- Settings: "Agents read this machine's personal settings"
  (`workers.agents_read_user_config`, Settings > Workers), on by default as
  before, with a per-project override (follow, read, ignore). Off, Claude Code
  starts with `--setting-sources project,local` and Codex with
  `--ignore-user-config`, so a personal hook, skill or `CLAUDE.md` no longer
  shapes a run. The direct Codex route (`KRONN_ACP_ADAPTER_CODEX=0`), Gemini CLI
  and OpenCode keep reading them.
- Artifacts: an Artifact that declares `<meta name="kronn-runs">` follows the
  unfinished workflow runs of its project live, Gates included. The host reads
  them once from `GET /api/workflows/active-runs`, then forwards each
  `workflow_run_updated` the backend pushes, so a run's step, a Gate waiting for
  a decision or a finished run reaches the page within the second instead of
  the next cron publication. The page reads `window.KronnRuns` and the
  `kronn:page-runs` event; each run carries a `link` that opens it in Kronn.
  With `content="decide"`, the page can also approve, request changes on or
  reject a waiting Gate from a click, through `window.KronnDecideGate`. The
  click only asks: Kronn draws its own confirmation card, naming the workflow,
  the Gate and the decision, and only that card decides, one Gate per
  gesture (its button ignores the click of a double-click that opened it). The decision is pinned to the Gate the page showed. `active-runs` names the step
  a waiting run stops on (`waiting_step`), so a run read from the list, or read
  again on reconnection, is pinned to its current Gate rather than to a step a
  missed push left; a waiting run with no named step is refused. An Artifact
  without the tag receives nothing.

- KT-2135: the warm worker lane becomes its own crate, `kronn-lanes`, between
  `kronn-l1` and `kronn-l2`, so `kronn-l1` stays under the 200 000-line size
  gate; the Exec-step code analysis moves to `kronn-l2` for the same reason.
  No source path changes for the code above.
- KT-1887, KT-2016: ESLint design-system guards on a frozen baseline, and an
  axe scan that opens one dialog and one form per page.
- KT-2036: the autoCode loopback dry runs skip, with a message, under the macOS
  validation sandbox, which refuses every loopback connection.
- KT-2002: the per-crate ts-rs bindings folders are git-ignored.
- Backend: the project audit and plugin clusters become their own crates,
  `kronn-audit` and `kronn-plugins`, for the same size gate (KT-2135).
- Tests: the Codex fixture reads `resume` only as an argument of its own, so a
  bridge path holding the word keeps a fresh session (KT-2160); the launch
  policy test reads every `allowed-tools` argument; the iframe tests wait for
  the frame's own load before spying on its posts (KT-2147), and the routing
  e2e spec waits for the Settings redirect (KT-2145).
- Backend: the redaction of secrets becomes its own crate, `kronn-redact`,
  below `kronn-l0`, which re-exports it; no path changes for the code above.
- Tests: the integration binary reads a per-process scratch data directory,
  never the developer's own (KT-2178), so an authenticator enrolled on the
  machine no longer fails a quick-exec test locally only. The trust judge
  property run is split in three tests of 500 cases, and the export linearity
  check fails only when three measurements in a row cross its bound (#782).
  The agent fallback tests announce a quota reset a few hours after their own
  clock instead of a fixed « resets 11:59pm (UTC) », which made them fail on
  a run started shortly before midnight UTC (KT-2218).
- Site: the workflows screenshot shows an AI decision and three shadows, and
  three gallery cards follow one run where four agents write the same game:
  the side-by-side comparison, the run's Artifacts folder and the mosaic. The
  demo seed script creates what the captures need.
- Live Pages: a Page can dress its own action card with a `kronn-action-skin`
  JSON block of validated tokens (colours, radius, border width, one of three
  local fonts), one set per host theme (`light`, `dark`). Kronn drops any
  token that is not numeric or fails 4.5:1 contrast, checks the text and the
  accent against every surface the card paints (the expandable details block
  takes the Page's surface when it declares no `surface-alt`), and never lets
  the Page change a label or the Launch button. A card without a skin renders
  as before.

### Changed

- Access levels: Gemini CLI, Copilot, Kiro, Vibe and OpenCode start only at
  Full access, on every route (a discussion turn, a debate, an on-demand
  summary, a workflow step or review, an audit). Below Full access the launch
  is refused with its reason in the interface language, and a step that keeps
  a repository read-only is refused for them at any level. A project opened
  read-only, closed, or registered and not opened stays read-only for every
  agent family, in a room and outside one (task worker, workflow step, Quick
  Prompt). A launch whose confinement cannot be guaranteed is refused instead
  of started; the refusal says what to move or which level to choose, shows
  once in the discussion and is not retried. Testing a workflow step runs the
  agent at that workflow's access level, an on-demand summary at the room's,
  and an audit at the level of what launched it.
- Validations: a trust level no longer opens Docker to the validations it
  runs. The project setting « Docker for the validations a trust level runs »
  (off by default, changed only by a human) lets Trusted open Docker to its
  validations and lets Full access keep it. With it off, a validation that
  needs Docker is held with a message naming the setting.
- Rooms: lowering a room or the instance from Full access now also reaches the
  cross-project workers and idle campaigns that relied on it, after the parent
  turn has ended. A worker on a project with a saved `code` grant keeps
  running; one with a `plan` grant or no grant is stopped (KT-2432).
- Rooms: each room is told its effective project access at launch. A Trusted
  room is told which project requests need a human decision and to use the
  existing decision card; HTTP agents are told when a Full room can commit and
  how to ask for project access.
- Rooms: a joined CLI's message that addresses no one no longer gives the turn
  to the room's own agent. To hand it the turn, a joined CLI addresses the
  room's agent.
- Usage: dated reports combine CLI usage with the known cost of HTTP calls; an
  HTTP call without a price is counted apart, never as zero.
- Agents: for a long answer or one spread over several files, agents offer a
  standalone Artifact and pass the requested format and permissions to the
  agent that writes it; short answers stay in the discussion. A standalone
  Artifact no longer shows an empty sync control or a pending first run
  (KT-2425).
- Quick Prompts: the editor has a single agent selector, in its header, and
  shows the prompt right below the project and name. Editing the text keeps
  the saved settings, and a draft survives a tier change.
- Lists: the collection list folds to its rail when a docked panel leaves it
  less than a phone's width.
- Text: the French interface says « étape » everywhere it said « step »
  (KT-2322), and the Chinese interface addresses the reader with « 您 »
  throughout (KT-2341).
- Language: the French interface, and Kronn's French messages to people and
  agents, say « vous » throughout (KT-2144, KT-2148). Dates and numbers follow
  Kronn's interface language, not the browser's (KT-2248), and so do the
  desktop tray menu and the line under a message (KT-2241). Reasons the server
  writes (an unavailable agent, a refused model, a model discovery) show in
  the interface language (KT-2003), and messages name the Settings page that
  holds a setting (KT-2240). The last hard-coded labels moved to the locale
  files, and counted labels use each language's plural (KT-1914, KT-1916).
- Naming: the interface, the agent tools, the notices and the docs call what
  agents and people read an « Artifact », no longer « Live Page »; API
  identifiers are unchanged (KT-2143).
- Interface: buttons, menus, tabs, tooltips, dialogs, drawers, form fields,
  notices, empty states, loaders and tables share one set of components, with
  a 12 px minimum text size, and confirmations use Kronn's own dialog instead
  of the browser's (KT-1878, KT-1880, KT-1881, KT-1882, KT-1883, KT-1884,
  KT-1886, KT-2004). The six lists draw their rows and sections the same way
  (KT-1892, KT-1893).
- Messages: a System line is red only when Kronn marks it a failure; other
  system lines read as information (KT-2242).
- Storage: scheduled workflows keep the step outputs of their last 50 runs and
  of 30 days, whichever is less (`server.run_payload_keep_last_runs`,
  `server.run_payload_scheduled_days`; 0 turns a rule off). A finished run
  stores each step output up to 256 KiB, and an Artifact keeps what it
  published (KT-2142). Backups stay within a disk budget
  (`KRONN_BACKUP_MAX_GIB`, default 20; the newest copy always stays), a copy
  that would leave the disk under its critical level is refused, and an
  interrupted backup leaves nothing behind (KT-2141).
- Rooms at Full access: an agent reaches every project as its owner would
  (resources, API configurations, Quick APIs, Quick Execs and workflows),
  while Kronn's own settings and other rooms' discussions stay closed
  (KT-2286). HTTP and local agents commit what they wrote at Full access;
  below it, only a task worker is offered `git_commit` (KT-2316, KT-2400).
- Workers: a generic task worker is never moved to an HTTP model (LiteLLM,
  NVIDIA, Ollama) by the agent's fallback chain or a quota refusal, since such
  a model cannot build, test or commit (KT-1991, KT-2000). A refusal scoped to
  one model cools only that model (KT-2048). A worker reassigned to another
  kind receives the brief of its own kind (KT-2146), and a Definition of Done
  item added under review is adopted by the rework (KT-2125).
- Automation: a scheduled workflow whose runs could only fail (a disabled
  sub-workflow, missing isolation) is paused by Kronn, which says why and names
  the fix, instead of failing on every tick (KT-2339). A launch on an agent that
  cannot start here is refused at once with the reason, so a Quick Prompt no
  longer waits in the queue (KT-2323). More server reasons reach the interface
  as codes and are written in its language (KT-2340).
- Full access covers all repositories in a discussion. Returning to the previous
  mode restores repository grants. CLI, HTTP and local agents can collaborate
  across repositories in the same discussion.
- Discussion replies group tool calls, timings and recorded errors under
  Details. Markdown attachments open as rendered documents with a source view.
- Agent settings group CLI, local and HTTP agents in tabs. Usage reports
  include annual and all-time views, reported costs where available and a
  breakdown when an agent is selected.

- Details: every detail screen (discussion, workflow, Quick Prompt, quick
  action, quick exec, Artifact, project, task, plugin) shares one header. The
  title is the page's h1; then one main action, up to two others, « Details »,
  and a « … » menu whose last entry is Delete, behind a confirmation. A plugin
  opens in the centre like the others. Under 640 px the header wraps and the
  actions of a discussion show as icons (KT-1898).
- Details: « Details » opens the same side panel everywhere. It sits beside
  the page from 640 px and full screen below, and closes with Escape. The audit
  history, a Quick Prompt's versions and a task's activity moved into it; the
  four hand-made drawers are gone. Notes close with Escape too and keep their
  unsent draft per discussion (KT-1900).
- Tasks: the task header starts, finishes, unblocks or reopens the task, and
  « Hand to an agent » opens the launch dialog through a linked discussion; with
  none, it says why and offers to link one (KT-1901).
- One solid button per screen: only the screen's main action is filled, and
  green is used for a status only. A running workflow's Stop takes Launch's
  place; Plugins' « Test all » becomes a plain button (KT-1899).
- Lists: the six lists (Discussions, Artifacts, Projects, Tasks, Plugins,
  Automation) search, filter and sort the same way. Typing filters the rows at
  once; on Discussions, Enter also searches the messages, whose results open
  as the list's first section. Every filter sits in one Filter popover, with
  « Favourites only » on each page; set filters show as removable chips with
  « Clear filters ». The sort is in the « … » menu and is kept per page, like
  the filters; the Plugins sort and project saved before are carried over
  once. Automation's « Active » and « Disabled » become one State choice
  (KT-1894).
- Lists: the six lists select several rows the same way (KT-1895). « … » >
  Select shows a checkbox per row and a bar under the list with the count, the
  page's actions and Cancel; Escape leaves, Shift+click selects a range. A
  bulk archive or delete asks in a dialog that names the first rows, and so do
  a row's own archive or delete; the browser's confirm box is gone from the
  lists. Every bulk action is kept: Artifacts' mosaic layouts become a menu of
  the bar.
- Lists: an empty list says why and offers the way out, the same way on the
  six pages (KT-1897). With nothing yet, one sentence and the page's create
  button (Add a project, New discussion, Add a task, Import an Artifact,
  Create or import, Add a plugin); with no match, « Clear filters » empties
  the search and the filters. With nothing open, the detail area offers the
  same create button as the screen's one solid action, and the list's + is
  never solid; Plugins and Automation keep their overview under it. While the
  list loads it shows a loader, and a failed load no longer reads as an empty
  list. On Artifacts, Import becomes the list's +.
- Lists: a favourite is stored one way on the six lists, as `pinned` on the
  object (KT-1896). Projects, tasks and plugin configurations get the field
  their API already shows for discussions, workflows, quick items and pages:
  `PATCH /api/projects/{id}` (new), `PATCH /api/planning/tasks/{id}` and
  `PATCH /api/mcps/configs/{id}` take `pinned`, and a pin alone changes
  nothing else (no new `updated_at`, no task event, no plugin sync). The star
  turns at once and turns back if the save fails. Favourites no longer live in
  the browser or in the interface preferences, so they reach every browser and
  agent, and leave with a deleted object. One-time import on upgrade:
  migration `315_collection_favorites_pinned` turns the three
  `kronn:collection-favorites:*` sets kept with the interface preferences into
  pins of the objects that still exist, then removes the keys; a browser that
  still holds a set the server never received sends it once at start and
  forgets it. Skills keep their favourites in the browser
  (`kronn:automationSkillFavorites`): a skill is a file, with no server record
  to carry a pin; it is the one exception.
- Workflows: a BatchApiCall item keeps its JSON type when it is the lone
  placeholder of an `api_body` field. `"points": "{{batch.item.points}}"` now
  sends `10` where it sent `"10"`, and a bool or an object is sent as such, so a
  saved QuickApi batch that fed a number field as text now sends a number (Jira
  answered 400 on it). A placeholder inside text still renders flat, and a
  single QuickApi run still sends text. `batch.item.<k>`, `item.<k>` and `<k>`
  are typed alike; a null field stays `""`.
- Orchestration: a lane whose validations start no build is no longer warmed
  (KT-1980). When a launch declares at least one validation and none of them
  can start a build (`cargo`, `make` or the project's declared first-build
  binary), Kronn skips the seed alignment, the seed clone and the first build,
  so a front-only task reaches its worker without the 30-minute, 30 GB Rust
  warm-up. Unknown binaries, shells and interpreters still warm the lane, and a
  launch with no validation warms as before. The skip is journalled with its
  reason, the worker's brief says the Rust target is cold, and adding a gate
  that needs a build to such a lane is refused: relaunch instead. See
  `docs/operations/worktree-build-artifacts.md`.
- Orchestration tools: lighter answers for an agent that orchestrates
  (KT-1984, KT-2110, KT-2112). `task_exec_prepare` answers the verdict and a
  task header (reference, title, status, Definition of Done lines) instead of
  the whole task. `task_get` lists the latest events without their bodies and
  says how many it left out; `full_events` returns the whole history.
  `plan_get` answers compact rows within a byte budget and says what it left
  out, so a room with hundreds of tasks no longer fills the reader's context.
  A joined CLI principal can name the integration branch at the preflight
  (`base_rev`), like the room's agent; the launch tool no longer promises a
  default branch, which never existed. The interface's own routes keep their
  full shape.
- Workers: a short announced rate limit is waited out on the same agent
  (KT-1992). A task worker refused for a rate limit that its provider says
  clears within `workers.rate_limit_wait_max_min` (15 minutes by default, 60 at
  most, 0 turns the wait off) is no longer moved to another agent: the same
  turn restarts on the same agent one minute after the announced reset. Both
  rooms say until when, and `task_exec_status` says it waits. One wait per
  turn: a second refusal, a refusal that announces nothing, a reset beyond the
  limit and a quota refusal follow the fallback chain as before. New setting:
  `workers.rate_limit_wait_max_min`, editable in Settings > Workers > « Wait
  for a rate-limit reset (min) » (0 to 60) or in `config.toml`; the worker's
  notice names that field. See `docs/operations/agent-fallback-chain.md`.
- Workers: the rate-limit wait applies where it was skipped (KT-2117). An agent
  with no fallback chain, or whose turn already walked the whole chain, waits
  too (a second refusal ends the turn as before, and the notice says why);
  a retry of the turn for another reason (a crash, an overload, an upstream
  error, a watchdog requeue) no longer spends the wait; a restart during the
  wait keeps it on the resumed worker, with no second notice; Claude's « You've
  hit your limit · resets 3:40pm » minutes from the reset, and a wall-clock
  reset read just after its minute, are waited for. The waiting worker is told
  its refused run's changes are still in the worktree (`git status`,
  `git log`), and the execution card says until when it waits, in the
  viewer's local time. A worker whose delivery awaits review is no longer
  moved by the chain.

### Removed

- Desktop: there is no macOS Intel installer any more. Homebrew no longer
  builds for Intel Macs, so the Intel installer could not be built; an Intel
  Mac runs Kronn with Docker or from source (KT-2554, #1253).

### Fixed

- Artifacts built by an agent: the page tools tell the agent where each dataset
  sits in the page data (`datasets.<name>.current` and `points`) and that the
  page reads it rather than copying its rows, and a dataset sent as JSON text
  is stored as its value, so the page shows the data (KT-2540).
- Access screens: the notes a room writes when a project is opened, revoked,
  requested or declined read in the interface's language; a refused start
  names the agent as Settings does and offers a model change only when the
  model may be the cause; the read grant list fits its card; Settings ›
  Agents, Ollama and ComfyUI mark a saved model the catalogue lacks as
  « ⚠ value » with its explanation under the field, phone width included
  (KT-2542).
- Each agent reply keeps the access badge of the level its turn ran with after
  the room's level changes (KT-2526).
- Workflows: the Agent step's model, effort and token fields stack on a narrow
  screen; a model or effort missing from the loaded catalogue shows as
  « ⚠ value » with its explanation under the field (KT-2325).
- Workflows and Artifacts in French: compensation steps, trusted actions,
  step durations and run badges use the reader's words and stay whole on a
  narrow screen (KT-2328).

- A completed Ollama reply with no recorded tool call now says so. A text
  reply stays valid, and Kronn does not repeat the requested action (KT-2440).
- HTTP agent history now shows the access level and source that actually
  applied to the turn, including worker discussions and turns without a
  project or file tools (KT-2447).
- When Gravatar is unavailable, discussions and identity settings show
  initials or an icon. Kronn fetches avatars on the server and pauses retries
  after a network failure (KT-2448).
- Launch dialog: the focus and an open model list stay put while the plan
  refreshes, the validations field matches the other fields in the dark
  theme, and the default validations name `cargo` only for a project with a
  Cargo root (KT-2452, #1069).
- The GitHub and import dialogs keep the focus inside the dialog when they
  open, while the GitHub connection is busy, and after a refused connect
  (KT-2452).
- Launch dialog: an Ollama worker on the endpoint of an Ollama room defaults
  to the room's model, and a campaign launched with no model keeps it. A
  default model the runtime does not have is marked unavailable, and the
  dialog waits for a model to be chosen. Opening the dialog on Ollama
  refreshes the local model list (KT-2508, #1226).
- A room on a Custom connection (OpenRouter, for example) names the
  connection and its model in the chat header and the sidebar, instead of
  « Custom » and the bare model (KT-2453, #1070).
- Rooms: a connection agent (an OpenRouter connection, for example) that a
  person addresses in a room led by another agent, as a target or an
  @mention, runs on its own connection instead of failing as unavailable. Two
  connection agents addressed in one message each run on their own
  connection, and so does an edited message (KT-2512, #1227).
- Rooms: the refusals of the file tools and of the HTTP agents' executor (a
  project opened read-only, a refused path, a lost worktree, another
  project's room) read in the room's language, French or English, in the tool
  trace and for the agent. Commit refusals stay in English (KT-2513, #1228).
- Rooms: before a room's turn leaves an agent that is cooling down after a
  provider refusal, Kronn asks the provider again on the turn's model, at most
  once every 20 minutes per agent and model. If it answers, the cooldown is
  cleared and the turn stays on its agent, instead of moving to the fallback
  until the announced reset, days away at times. A cooldown on one model now
  also moves a room's turn to the fallback (KT-2506, #1224).
- Rooms: when a worker delivers, a room whose own agent is the principal
  starts its review at once instead of waiting for a human message. One review
  turn is queued per delivery attempt and one waits per room; a joined CLI
  principal, a delegation step and a review held by a pending decision card
  keep their own wake-up (KT-2507, #1225).
- Discussions: the thread's ↑ / ↓ arrows no longer cover the last message's
  « ⋯ » actions. At the bottom, the thread keeps room for them and stays at
  the bottom while the last message grows (when its details unfold, for
  example). Away from the bottom, they fade out two seconds after the last
  scroll and come back on the next scroll or a keyboard focus (KT-2504,
  #1222).
- Workflows: a run paused on a provider quota is re-checked with the agent of
  the revision it runs, not the agent the saved workflow names since. A run
  whose step agent was changed after it started no longer switches between
  paused and running every 20 minutes (KT-2517, #1232).
- Shared discussions: a message the host relays for another member shows under
  the name this side knows for its author, marked « Author (via Host) »; the
  host's own messages keep its stored name, even after it renamed itself. A
  received one-to-one chat is titled from this side (« Conversation — <contact>
  »), whatever name the sharer uses for you.
- Contacts: deleting a contact closes its connection on both sides. Within one
  ping, the other side shows the contact as needing a re-pair, and a message
  sent to it is marked not delivered instead of waiting for a link that never
  comes back.
- Contacts: a contact that cannot save a chat message says so; the message is
  marked as not stored and can be sent again (KT-2409). « Chat » on a contact
  opens the existing one-to-one chat, including one made before 0.15.4,
  instead of the first room shared with that contact (KT-2410). A missing
  contact is reported as such, never as a failed pairing.
- Shared discussions: a host can withdraw a share while either side is
  offline. The recipient keeps a read-only transcript that says why, and a new
  invitation from the same host reopens that copy (KT-2401). A received shared
  discussion's settings no longer show an agent card: no agent answers there
  (KT-2402).
- Artifacts: CLI agents can list a project's Artifacts before creating one,
  instead of being refused with 403 (KT-2439, #976). A link to a section
  scrolls inside the Artifact, existing pages included, without reloading
  Kronn inside the frame, and agents are told how to open links through
  Kronn's relay (KT-2429).
- Quick API: a global Quick API call made at Full access returns its result to
  the room that launched it, and a headless agent still delivers its
  independent work after a refused call (KT-2424).
- Multi-repository rooms: a relative path given to a file tool or to
  `git_commit` in a Full access room is answered with the checked location, so
  a later edit or commit no longer lands in the room's own repository. A
  failed HTTP commit names a known reason (unchanged files, mixed
  repositories, a hook refusal or Git's exit code) (KT-2419).
- Ollama: an agent that names several sibling repository paths wrongly in one
  batch can recover: Kronn suggests the checked absolute path of a matching
  open sibling, and the batch counts once per tool, so `read_file` is no
  longer disabled before the agent can correct its paths (KT-2426).
- Ollama: an untiered Ollama task worker in an Ollama room keeps the room's
  selected local model instead of starting another one (KT-2427).
- Ollama: step shadows are no longer cut at 8,192 output tokens, and the
  shadow views name the model that ran (KT-2289).
- Rooms: an identical, successful Git history query is replayed once without
  spending the budget of a new Git run, so a room that already checked its
  repositories no longer gets a partial answer (KT-2430).
- OpenCode: when a local model disappears, an automatic replacement stays on
  the same provider; when none qualifies, Kronn asks you to choose one. A
  partial model discovery (a project that timed out or was skipped) no longer
  marks the models it did not see as gone (KT-2431).
- Codex rooms on large projects: the folder scan before launch counts Kronn's
  task lanes (`.kronn/worktrees`) and pnpm stores as one entry each, so a
  project with many lanes can start a Codex room.
- MCP: a run from a linked checkout, such as a task lane, no longer rewrites
  the global CLI configuration files (for example `~/.codex/config.toml`);
  project sync is unchanged (KT-2434).
- Setup wizard: « Add and scan » finds the repositories under a saved scan
  path, and the wizard completes only once the selected projects exist. A
  failed creation is named, and a retry does not create twice the projects
  that already exist (KT-2331, #971).
- Workflows: a live run opened from navigation shows the running step as
  running and counts the pending steps in its total (KT-2359, #991). The run
  history, live polling, shared cards and the MCP bridge show interrupted
  steps with the recorded stop reason, and an expired resume window is
  explained.
- Workflows: when a run's stream ends early, the message says what happened in
  the interface language; a run Kronn confirmed keeps going on the server
  (KT-2386).
- Usage: the Daily, Weekly and Monthly views show their own period instead of
  the all-time total; the week starts on Monday (KT-1471, #270).
- Planning: accepting an agent's proposed subtask keeps it under its parent
  task (KT-2302).
- « Ma Todo »: a board installed by an earlier version gets the new board text
  as a new revision when nobody edited it; an edited board is left as it is,
  and the update is offered (KT-2344).
- Agents: a silent run is no longer stopped for inactivity before its
  countdown reaches zero (KT-2408).
- Phone and narrow screens: the discussion list stays visible when the
  collection opens, also after an earlier session selected a room (KT-2320);
  at 360 px the app bar's icons no longer overlap, and the documents drop zone
  has a visible border in the dark theme (KT-2394); the « New discussion »
  panel's footer covers the list's footer (KT-2398).
- Start-up: a checkout shared by many finished workflow runs is inspected once
  per boot instead of once per run, and each run whose checkout is gone is
  cleared.
- Workers and delivery: an HTTP connection that answers a network probe is no
  longer counted as a task worker by that alone. A merge conflict on a worker
  that has no Git shell waits for a reassignment to one that has it, also
  across a restart. Full access no longer reopens an isolated room's main
  checkout. An immediate launch checks the integration branch before it saves
  the campaign; a refused branch stays editable, and a retry reuses the saved
  campaign.
- Worktrees: Kronn keeps its worktree registrations readable by git older than
  2.48 (Ubuntu 24.04 ships 2.43): it writes git's relative back-reference only
  when the git it runs can read it, and at start-up it turns the relative ones
  an earlier version wrote back into absolute paths for such a git. An
  integration branch name that already exists as a symbolic ref is refused,
  whatever the git version. The Docker image installs git 2.53 from Debian
  trixie-backports, and its build fails below 2.48 (KT-2449, #1071).
- Workers: an HTTP task worker's launch is recorded like a CLI worker's, so a
  release, a launch hold and the boot stop settle it. The watchdog requeues
  only a dispatch that is really dead. One that 20 stops leave running is
  escalated instead of stopped again until its timeout: its execution is
  parked as interrupted, its room and batch are settled, so a batch step no
  longer waits out its budget, and the room is told which processes are left,
  with the worktree and the branch. A stop whose caller went away is still
  recorded. After two ends without a delivery in a row, the principal's notice
  says to reassign the worker rather than resume it (KT-2118, #738).
- Export and import: in a workflow or Artifact export, every Notify step URL
  is masked by default, since a URL can itself be the key, and a Gate URL
  always is. The export dialog lists each Notify URL and offers « Keep in the
  export », off by default and available once the URL's value is shown. A URL
  in which Kronn recognizes a secret cannot be kept, and the dialog says why;
  a URL changed since the dialog showed it is not kept, and the dialog says
  so. A downloaded or served file, a discussion's context file included,
  keeps an accented name: separators and runs of dots become plain
  characters, and invisible characters that could disguise the name are
  dropped. A Quick Prompt or quick action imported next to one of the same
  name is offered a free name; a typed name that is already taken is flagged
  and keeps Import disabled, for workflows too (KT-2329, #969).
- Automation: re-enabling a scheduled workflow, or « Re-enable all », asks in
  Kronn's own dialog, not the browser's; with Exec lines waiting, the
  confirmation names the approval it gives (KT-2324, #964). At 400 px the
  Agent step's fields stay within the column and the « Custom » chip keeps its
  word; on a phone the wizard names the current step and numbers the others
  (KT-2325, #965). A profile's agent is picked among the installed agents, and
  a saved agent that cannot run says why (turned off, not signed in,
  unavailable) instead of « not installed ». Quick actions are called « API
  quick action » and « CLI quick action » on every screen, in the workflow
  wizard and in Kronn's messages, no longer « Quick API » or « Quick Exec »
  (KT-2326, #966). The remaining Automation labels and a workflow starter's
  text are translated; built-in profiles and directives show in the interface
  language, in the launch dialog too, which also names the allowed agents as
  the interface does and words why no worker is configured. Kronn's French
  step refusals name each step as the wizard does (KT-2328, #968).
- Strong confirmation: closing the code dialog cancels the action without an
  error: a switch turns back and a form stays open. The dialog names every
  protected action, the publication of a room's pull requests included, and
  words every refusal in the interface language. After too many wrong codes,
  every protected action says that the confirmation is locked and asks for a
  backup code. A bulk delete of projects or plugins asks its codes one at a
  time, stops when a code dialog is closed or the tries run out, keeps the
  rest selected and says it was not deleted. A run value that cannot be
  revealed says why.
- Refusals name the Settings path the interface really shows (for example
  Settings › Security › Authenticator, or Settings › You › Identity for the
  network exposure), in every language (KT-2335, #975).
- Phone: a link to a room, project, task, workflow or Artifact opens that item
  instead of the collection list; an address that names nothing, or the
  deletion of the Artifact shown, opens the list (KT-2320, #961). The list
  opener no longer covers the project header (KT-2321, #987). A confirmation's
  message is never clipped above its list on a short window (KT-2314, #960).
- Contacts: a contact deleted and then paired again is offered back the shared
  discussions it was a member of, once Kronn has reached it at its own
  address. That offer now shows as soon as the new pairing is proven, without
  a reload (KT-2370, #993). The contacts guide is linked from the site and
  from Settings, and says when to delete a listed entry and which code
  re-pairs a contact still listed (KT-2361, #992).
- Connections and models: a workflow step on a named HTTP connection
  (OpenRouter, a second LiteLLM) passes the run preflight when the connection
  can be called (KT-2030, #672). NVIDIA without an API key is no longer
  reported ready, and its card says « API key required » (KT-2031, #673).
  Saving a workflow refuses an agent and connection pair the run would refuse
  (KT-2032, #674); a LiteLLM or NVIDIA step with an unusable connection or key
  is refused before the run starts (KT-2045, #686), and every Agent step,
  shadow, fallback and resumed step is checked again at dispatch (KT-2055,
  #692). A Quick Prompt saved on a named connection launches on it (KT-2025).
  A discussion created with an exact model runs it from its first turn
  (KT-2023), and that model applies only to its own agent's turns (KT-2012). A
  workflow step's message names the model its attempt ran (KT-2009).
- Agents: Claude starts in a project whose plugin label holds a space
  (KT-2180). A long tool-free Ollama answer is no longer cut, and a reply
  stopped at its output limit is reported as cut, not as a success (KT-2123).
  An Ollama served from another machine, a container or `OLLAMA_HOST` is
  runnable instead of « disabled or uninstalled » (KT-2336); a tier model that
  Ollama has not pulled is refused as such, and the tier asks for another
  (KT-2318). A step served by a fallback names the agent that ran it and why
  (KT-2124).
- Fresh install: Settings › Agents tells ready agents from those waiting for a
  sign-in or a key and those to install (KT-2337). The setup wizard shows its
  access step even with no agent yet (KT-2166), and its flag chip reads in the
  light theme (KT-2149). The RTK and ccusage update popups give the command
  for the detected install and read in both themes (KT-1956), and the update
  pill meets the contrast minimum in every theme (KT-2373).
- Workflows: a step error routed by its own `on_result` rule is shown as
  Routed, not Failed (KT-2175). Data holding `{{…}}` given to a step is never
  read as a template (KT-2134). Re-enabling a workflow an agent edited shows
  its Exec lines waiting for approval first, also on a narrow panel (KT-2127,
  KT-2193). A restart no longer marks the main execution of past runs with
  shadows as interrupted (KT-2029, #671). An Artifact that uses localStorage
  runs in its sandbox instead of rendering black (KT-2198), and Mermaid
  diagrams are readable on a dark theme (KT-2186). A caller polling an
  independent run gets its full step results for a short while after the run
  ends, and each stored step result says whether its output was truncated
  (KT-2420).
- Workflow editor: a step that runs no agent no longer shows the agent access
  warning (KT-2222); a disabled « Next » or « Save » looks disabled (KT-2227);
  Decide steps count with the steps that call a model (KT-2195); a shadow row
  shows its whole agent and model (KT-2196); the Task step adds shadows from
  one place (KT-1710); and a workflow card's armed delete button fits its word
  (KT-1996).
- Rooms: a room switched to an HTTP agent launches when it opens another
  project below Full access (KT-2297); an HTTP agent's file tools say that an
  opened project takes an absolute path (KT-2317); and a message that names
  room agents only in its text starts each of them once (KT-2319, KT-2347).
- Reviews: an Approve that no longer applies says so, and a successful one
  leaves the card (KT-2301). The review request in a room carries the
  execution's Stop, behind a confirmation that says the branch and worktree
  are kept (KT-1683). Every execution awaiting review in a room gets its
  notice, even while the room is busy, and several share one queued review
  turn; a review held by a decision card is proposed when the card's message
  is deleted (KT-2115).
- Orchestration: a validation that only hit its time limit at integration
  waits for the principal instead of sending the work back (KT-2239); a gate
  whose Cargo target directory leaves the lane is refused at launch
  (KT-2224); `task_exec_resume` answers once the resume is accepted, so a
  client timeout no longer strands an execution (KT-2225); a hung lane warm-up
  is given up at its bound (KT-2226), and a lane's wait for a seed or a build
  slot has its own bound (KT-2260); a lane fetches the lock file of every Rust
  root (KT-2034); the start-up sweep locks only the checkouts Kronn records
  (KT-2157); and a tag named like the target branch no longer becomes a
  worker's base (KT-2393). A red `cargo test` or `vitest` validation keeps why
  its first failing tests failed (KT-2035, #677).
- Interface: the navigation counters show at most « 99+ », beside their label
  (KT-1711); the fallback menu focuses its search (KT-1704); the shell-limit
  fields in Settings › Workers have their own labels (KT-1737); a table in a
  message scrolls sideways (KT-2051); Plugins shows its overview when nothing
  is open (KT-2262); the task execution card stays within the plan panel
  (KT-2264); the « no validated AI audit » notice shows once per room
  (KT-2291); the discussion's own agent shows once in the participants while
  it runs (KT-2026), and a joined session's model says it was declared at join
  (KT-2015); the Git panel keeps the keyboard focus between list and
  diff (KT-1989); Escape closes the right layer when a tooltip or a menu is
  open (KT-2014); the add-plugin form meets WCAG AA (KT-2006), and a CLI plugin
  card reads « CLI » (KT-2020).
- Docker: after `make start-build`, the gateway follows the rebuilt backend
  and frontend instead of answering 502 (KT-2303, #941). A repository outside
  the read-write mounts lists its resources in « In the repository » and says
  how to make it writable (KT-2304, #942).
- Layout: popovers open next to their trigger, inside the window, and side
  panels start under the top bar (KT-2327).
- Planning: a task's activity shows what each edit changed, one field per
  line, and « Ma Todo » says it lists only the tasks tagged « todo » and how to
  add one (KT-2330).
- Identity and authenticator: identity fields are saved once, when you leave
  them (KT-2372), and authenticator enrolment shows one refusal at a time
  beside the action, in the interface language, telling a missing admin secret
  from a wrong one (KT-2334).
- Projects: a created or cloned project goes beside the existing ones, never
  inside a lone project's folder, and the form shows the folder it will use
  (KT-2385).
- Windows: cancelling an audit or stopping an agent ends its whole process
  tree (KT-2396).
- HTTP agents in a review read the detached worktree. If the worktree is
  missing or has switched to a branch, the tools refuse the operation instead
  of reading the main checkout. Full access still includes the other projects
  in the room (KT-2011, #651).
- A restart test now verifies that a CLI's first room-scoped call restores its
  principal discussion even after a stale transfer (KT-1514, #426).
- The shared confirmation dialog no longer introduces a second page banner
  when it opens inside another dialog (KT-1456, #389).
- When someone changes a task status during an approved integration, the
  principal can restore the status and resume the same execution. Kronn
  identifies the task and the status that stopped it. A Definition of Done
  item added while the validations run holds the integration the same way,
  before the target branch moves (KT-1515, #427).
- An Artifact action now reports when its workflow has no free slot. If the
  launch result cannot be confirmed, check the runs before trying again.
  Kronn does not repeat the launch automatically (KT-1516, #428).

- A repeated creation request for an automatically named Artifact in one agent
  launch reuses the existing Artifact. Explicit names remain independent.
- Retrying a media generation restores the original source, model and settings.
  If that model is unavailable, the form asks for a new selection.
- Shared discussions received before 0.14.3 regain eligible host memberships
  without reopening later withdrawals. Missed messages are requested again if
  the connection closed before the request was written.
- Linked worktrees keep separate Vite caches. If Mermaid cannot load, the
  diagram keeps its original source and offers a page reload.

- Workflows: a polled run (the run page, MCP `workflow_run_get` and
  `workflow_run_status`) keeps each masked step output in a bounded memory
  cache, off the runtime thread, instead of masking it on every read; a changed
  output is masked again. The API call log, an agent's reply, a streaming
  checkpoint and a step's Artifact page are masked before the database closure
  that writes them. A running run of 5 MB kept the backend at 100-300 % CPU and
  made other requests wait on the database (KT-2285).
- Discussions: a row's meta line ends with « … » when it is too long, also when
  the row shows a status (« En file »). Before, the agent's name was cut
  mid-letter. Automation: on a narrow screen a Quick Prompt card shows its name
  again; its star, id and agent chip go under it instead of covering the icon or
  running past the card's edge. A status badge draws its icon at the size of its
  label: the hourglass of « En file », the access shield and others were 24 px,
  taller than the badge (KT-2281).
- Discussions: on a narrow screen a message header (human, agent, orchestrator
  or system) moves its author, chips, #id and time to the next line instead of
  splitting their words letter by letter (« Orc/hes/trat/eur »; KT-2255).
- Agents: a launch refused for a reason that waiting cannot change (a Codex
  room Kronn cannot confine, a missing CLI binary, a refused configuration) now
  ends the turn at once with that reason, instead of being retried every 30 s
  with no end and nothing shown. A runtime that is only unavailable is retried
  with a growing delay (15 s up to 2 min, 10 tries whatever each one's
  reason, task workers included), the discussion says so once, then the turn
  ends with the reason. A task worker a fallback moved there and refused this
  way goes on to its next link. A retry no longer rewrites the agents' MCP
  config files when nothing in them changed (KT-2261).
- Task workers: a backend restart resumes a worker whose earlier end without a
  delivery was already resumed, like any other worker. The restart read that
  used decision again and sent the worker to a human (`await_human`,
  `worker_failed_without_delivery`), which only a reassignment could undo; a
  decision still waiting keeps the worker parked as before (KT-2276).
- Discussions: a question waiting for your answer is drawn in the attention
  colour (the card, the pinned banner and the list's decision badge), no longer
  in red. Red stays for failures: a refused question fence is the one red card
  (KT-1867).
- Discussions: archiving a discussion, from its menu or with a swipe, shows a
  toast with Undo. Undo restores it, and reopens it if it was the open one
  (KT-1875).
- Discussions: a message footer draws its tier with the header's icon (🎯 for
  the default tier) and no longer repeats the model name (KT-1871).
- Narrow and touch screens: a prompt variable's options keep their move and
  delete buttons under 760 px, a diff line's comment button stays visible on a
  touch screen, and a discussion title keeps at least ten characters under
  640 px (KT-1870).
- Lists: every list bar reads `+`, `…`, then the collapse control. On a phone,
  Escape now closes the Discussions list like the other lists, except while the
  message search or a batch menu is open (KT-1866).
- Lists: an empty list says there is nothing yet and names the `+` button; "no
  result for this search or these filters" shows only when a search or a filter
  narrows it, on Tasks, Plugins, Automation, Projects and Discussions (KT-1868).
- Plurals: counts use each language's own plural instead of a French "s"
  (Chinese no longer shows a trailing "s"; English writes "1 AI file")
  (KT-1869).
- Text: the composer's Enter hint, its send button, the new-discussion shortcut
  (Cmd on macOS, Ctrl elsewhere), the sidebar title, the Settings page title and
  the French setup wizard now come from the locale files. The Config tab is
  named Settings (« Réglages »), like its page, and every hint that pointed to
  « Config › … » names it so (KT-1872).
- Guided tour: it announces 5 to 7 minutes everywhere (KT-1874).
- Busy spinners turn on Save in the workflow editor, Launch on a workflow, a
  command activation card and media actions (KT-1873).
- Dialogs: the test-mode dialog closes with Escape, keeps focus inside and shows
  Cancel before its main action. In Add a plugin, « Retour » on the Custom API
  step goes back to the catalogue and keeps what was typed (KT-1876).
- Plugins: opening a plugin's detail no longer squeezes the overview into a
  word-wide column; when they share less than 900 px the detail takes the full
  width (KT-1877).
- Docs audit: the post-step audit inspects only the lines the step added. A
  line already in the document, or one the remote's tips hold (read from
  Kronn's private upstream mirror, never from a ref of the checkout), no longer
  fails `develop` or `relecture` when it overlaps a sensitive value.
- Artifacts: a sub-workflow child stays out of an Artifact's run feed, as in
  the bell: its Gate shows through its parent.
- Docs audit: a `.env*` default that the project's remote publishes no longer
  counts as a secret. Its public defaults (`URLS_BASE=local.example.test`) made
  the post-step audit reject any document citing them.
  - A value is forgotten only when the remote publishes it in the same file, at
    one of its tips. The tips are read from Kronn's private upstream mirror,
    never from a ref of the checkout.
  - The same value held by another sensitive file stays known.
  - A key or credentials file is never forgotten, even when its name starts with
    `.env`.
  - A project without a `repo_url`, or whose remote cannot be fetched, keeps
    every `.env*` value known.

- Workflows: a TaskBoard step in a workflow with a project works in its run's
  project (KT-2210). `add` creates the task there and `discuss` opens its
  discussion there, so an Agent step joins it by `room_id` and that agent can
  update the task. The board reads and changes only the tasks of the run's
  project and of the projects the workflow's access lets it plan in. A workflow
  without a project, « Ma Todo » included, stays the personal list wherever it
  is launched from. An agent that copies a board row's tags into a task update
  no longer takes the task off its board: an agent's tag update keeps the tag
  of each board the open task is a card of, and its answer says so
  (`kept_board_tags`, with a note in the `task_update` receipt). Any other tag
  is removed as asked. The task leaves the board when it is done, or when a
  human removes the tag. Deleting a board's workflow keeps its stored card
  order, which is per tag and shared by every board of that tag. On update,
  migration `313` moves the tasks a project workflow's board created without a
  project into that workflow's project, unless a human changed them since or
  a discussion of another project holds them. The discussions that board
  opened for them, without a project, move into that project too (no worktree
  is made), so an Agent step can join them; a discussion moves only when every
  task linked to it moves to that same project, so no other task gains a
  project. A moved discussion then reaches that project's checkout and
  credentials: the history of each moved task names the discussions that
  moved with it (`moved_rooms`).
  Limits: the creating run is not recorded on the task, so a task is kept
  personal only when a kept run of the workflow without that project was
  running when it was created; otherwise the workflow's current home project
  is taken. A templated tag or a TaskBoard nested in another step is not
  recognised. A Page keeps the rows its board last published until the board
  runs again, so moved tasks stay on « Ma Todo » until then.
- Workflows: launching by hand a workflow whose steps use `{{refs.page}}` no
  longer asks for `refs.page`, then fails on « Le nom de variable `refs.page`
  est réservé à Kronn » (KT-2204, #804). The launch form skips every name Kronn
  fills in itself (`refs.*`, `run.*`, `time.*`, `now*`, `project.*`), as the
  backend does. A backend test compares the frontend copy of these lists with
  its own.
- Activity bell: a workflow run stopped on a Gate now shows as "Waiting for
  you", is counted on the bell's badge and opens the run where the decision is
  taken. The overview used to drop these runs, so a Gate stayed unseen unless
  that workflow's page was open. The bell also reads the overview as soon as a
  run update is pushed over the WebSocket, and again on each reconnection,
  instead of waiting up to 15 s for the idle poll.
- Discussions: deleting a discussion never destroys work (KT-2084). The delete
  is refused while the discussion is the room or the sub-discussion of an
  unfinished task execution, and every refusal is decided before anything is
  cancelled. A finished execution's checkout is released only when it has been
  idle for a while and releasing it loses nothing (diff saved, branch kept). A
  discussion's own worktree is never removed while it holds uncommitted,
  untracked or ignored files, dirty submodules, or commits on a detached HEAD;
  regenerable tool output (`node_modules`, `target`, `dist`, test reports…)
  does not count, and the list is extended with the new
  `server.regenerable_outputs` key. A worktree shared with another discussion
  or a run, one whose submodule holds a commit no remote reaches, and one Kronn
  did not create are kept on disk and named in the response. A branch is
  deleted only when it is the discussion's own, nothing else names it and
  every commit on it is reachable elsewhere. The interface shows each refusal
  (one line per discussion in a bulk delete) and no longer cuts a live stream
  before the delete succeeds.
- Worktrees: Kronn removes worktrees and their records itself (KT-2084). A
  worktree and its registration are removed by Kronn's own code, only under
  `.kronn/worktrees`, and only when Kronn's records name that registration;
  Kronn no longer runs `git worktree prune`. Two registrations that name the
  same worktree are refused with both names and the one-file step that repairs
  it. Walks and removals stay on one file system: a folder mounted inside a
  worktree is kept and reported as a partial removal. A submodule on a file
  system without executable bits or links (Windows) is judged as git reads it
  there, so a clean worktree holding one is released.
- Git panel: every git call of the panel and its actions stops at a time bound
  and says the bound is Kronn's own (KT-2084): 30 minutes for a commit, 60 for
  a push or a pull request creation. A push names its branch as a full ref on
  both sides, and the base of a pull request is checked as a branch name.
- Decision cards: a card can be asked again (KT-2085). A card that reuses the
  key of an answered or declined card opens a new round instead of being
  dropped. A key still waiting for its answer, the same key twice in one
  message, and an agent posting one of Kronn's own cards again (ceiling,
  dispute, briefing, Docker elevation) are refused with the reason.
- Orchestration: one Docker elevation card per execution (KT-2087). Two
  executions held on Docker in one room each get their own answerable card,
  posted with its message, and a card still waiting is not posted again.
- Workers: stopping a worker frees its execution at once (KT-1782). A stop on
  a task worker's dispatch parks the execution as `Interrupted` in the same
  request, with the reason `worker_stopped_without_delivery`, and tells the
  principal: it can be resumed or reassigned right away instead of waiting for
  the activity deadline or a restart. A delivery that raced with the stop is
  left untouched.
- Workers: after a restart, the review notice goes to the principal that
  reviews (KT-2022). A joined CLI principal gets the notice itself; the room's
  agent is no longer started in its place. While a decision card about the
  task waits for the owner's answer in the principal's room, the notice is
  held, then posted as soon as the card leaves its pending state: answered,
  declined, or closed without a message (KT-2122). A delivery whose joined CLI
  worker left is still proposed for review.
- Workers: a worker Kronn stopped for lack of output, or that its provider
  refused with no fallback link to take it over, says so (KT-2107). Both ended
  as "the worker reported a failure". A stop for lack of output is journaled
  like a time-limit stop: its uncommitted work is saved in a WIP commit, the
  dispatch error and the principal's notice name the silence, and a resumed
  worker is told which generation stopped. A refusal names the provider's
  reason and the reset it announced. A reply Kronn cut at its time or
  inactivity limit is no longer read as a provider refusal that would move
  the worker to a fallback agent.
- Workers: a worker stopped by the run time limit is reported as such
  (KT-2037). The dispatch error says Kronn stopped the worker, with the minutes
  run, the limit and what was kept, and the principal's room gets a notice of
  its own. The worker's brief states its time budget and the setting that
  holds it (the local-agent one for Ollama), and `task_exec_status` returns
  the clock to the worker.
- Workers: a red `cargo nextest` validation says what failed (KT-2040,
  KT-2116). The stored result, the worker's rework message and the principal's
  notice name the failed tests, the first panic and the run's Summary line,
  with credentials masked; a compile error is shown with its location. A
  validation whose output exceeds the capture keeps its start and its end, so
  a failure late in a whole-workspace run is still reported.
- Workers: every worker dispatch that ends without delivering tells the
  principal (KT-2108). The notice was posted once per execution, so a resumed
  or reassigned worker that ended again without delivering left the principal
  waiting in silence.
- Workers: an empty delivery is refused (KT-1992). A worker that delivers with
  no commit past the execution's base and no Definition of Done item met is
  refused: nothing is stored and no review is requested. The refusal opens
  with the worker's own reason, credentials masked, and the principal reads it
  in the "ended without delivery" notice.
- Workers: a rework that hands back unchanged the delivery its review sent
  back is refused (KT-2109). The same HEAD with the same claims went back to
  review, and the principal reviewed identical work again. A reworded summary
  is not a change; a test run again or new Definition of Done evidence is. A
  delivery reassigned unreviewed, or sent back by the integration, may still
  be handed back as it was.
- Workers: a worker session that ended leaves no process behind (KT-1986,
  KT-2021). Each CLI worker launch is recorded with the instance that launched
  it and its agent's process group. When its dispatch ends, that group and
  every process tagged with the dispatch are stopped, and the execution's
  journal says what was found. At boot Kronn stops the worker sessions its
  previous process left, for its own data directory only; a session recorded
  by another instance is never signalled, and a reused process id is not
  killed. A worker never starts beside a previous session of its execution,
  whether it is launched, requeued or woken by a message: while that session
  may still run the launch is deferred, then the execution is parked and both
  rooms say which session it is, the processes still alive and what to do. A
  checkout is not removed while a recorded session may still run. Approving a
  delivery, or re-validating one the integration sent back, ends the worker's
  turn before the integration takes the lane. On Windows Kronn cannot look for
  a worker's processes yet: a stop is journaled as `unsupported` and nothing
  is held. See `docs/gotchas/worker-processes-and-vite-temp.md`.
- Workers: an integration validation builds in its lane at every reach
  (KT-2024). A validation started without the lane sandbox (a project set to
  full access, a room at trust level Full) got none of the lane's environment:
  it built in the target directory exported to the Kronn process (a dev
  launcher's `CARGO_TARGET_DIR`, the running server's own build), or else in
  the worktree's own `target/`, cold either way. Every validation now gets its
  lane's build and data directories, its ports and its build budget, and the
  disk check before it measures that lane. A validation left unconfined keeps
  its network and the owner's package caches; only the sandbox is offline.
- Room scope: a project granted `code` is edited by Codex running with full
  access, as it already was by Claude Code (KT-2102). An agent that cannot edit
  the project as it runs now is told so and why, in its room context, in the
  grant line of the room and in the reply of a request granted at once: the
  setting a human can change (Config › Agents › Full access for Codex), or the
  agent to ask instead. It is told never to clone or copy the project elsewhere
  to work around it. A room's own agent now reads its scope journal whole: a
  grant taken back on a project the room no longer reaches stays listed, with
  the project left blank.
- Stats: an OpenCode step is priced from the token split ACP reports
  (input, output, cache read and cache write) instead of showing « only a token
  total was reported » and counting as 0 $; its reasoning tokens
  (`thoughtTokens`) are billed as output. A `litellm/`, `openrouter/`,
  `openai/` or `anthropic/` prefix is dropped to find the model's rate; a model
  with no rate (`gemini-*` for now) reads « no rate for model ».

- Workflows: `{{name ?? "text"}}` now renders the fallback for an optional
  launch variable that is left blank or omitted. Since #213 an omitted optional
  variable is set to `""` before the run starts, so the fallback never applied
  to any launch (manual, API, MCP or action card) and the step received an
  empty value. Concurrency keys render the same way. Only declared optional
  launch variables change: a blank step output, trigger field or undeclared
  launch value is still a present value, and a blank required variable is
  still refused before the run starts.

### Internal

- CI: the Linux test jobs install bubblewrap and check that it starts. A test
  that needs the real OS sandbox now fails, naming what is missing, instead of
  printing « skipped » and passing when CI requires the sandbox (KT-2274,
  #900).
- Tests: flaky and host-dependent tests are isolated or made deterministic:
  serial keys and scratch data directories, clocks that no longer depend on
  the time of day, and fixtures that no longer collide with random ids
  (KT-1590, KT-2046, KT-2263, KT-2272, KT-2292, KT-2293, KT-2296, KT-2357,
  KT-2364, KT-2374, KT-2378, KT-2379, KT-2388, KT-2395, KT-2403, KT-2404,
  KT-2405, KT-2406, KT-2411, KT-2412, KT-2413, KT-2414, KT-2415, KT-2433).
- Tests: a contact's presence is announced under its stored pseudo, whatever
  name it sends, and a peer's presence frames change no other contact's link
  state. A test that starts Kiro without `kiro-cli` installed fails instead of
  running Kiro's network installer.
- MCP: the tool catalogue (117 tools) is pinned at its measured size after the
  Artifact tool descriptions were shortened.
- Backend: three shared modules move from `kronn-l0` to other crates to keep
  it under the crate size limit; public imports are unchanged. For the same
  gate, the workspace tools move from `kronn-l1` to `kronn-lanes`, and the
  plugin reach, the API connections and the MCP scan tests to
  `kronn-plugins`; files stay where they are and every `crate::` path still
  resolves.
- Frontend: tests check that the code dialog has words for every route the
  server protects, and that every refusal naming a Settings path matches the
  Settings pages in the same language. A glossary term can apply to some
  locale keys only.
- Frontend: the Matrix theme's titles settle after a React StrictMode replay,
  and the theme contrast scans no longer write into the server's interface
  preferences (KT-2446). Toast timers are cleared on unmount, and the compact
  header threshold is a design-system token.
- Development: a backend rebuilt during start-up recovery gets a full
  readiness window, and the macOS power lease test checks the process exit
  without relying on `ps`.
- Frontend: lint guards keep the design-system components, the French « vous »
  register and an explicit locale on every date or number format, and a test
  that leaves a React duplicate-key, nesting or update-loop error now fails
  (KT-1879, KT-2144, KT-2248, KT-2300). Tests check for an empty commit before
  Git runs (KT-2423).
- Backend: a `kronn-rooms` feature crate between kronn-l2 and kronn-l3 takes
  the room modules (invitations, introspection, what a room reaches, the
  prompts of a discussion turn), so both layers are back under the
  200 000-line crate-size gate (KT-2553, #1252).

## [0.15.3] - 2026-11-19

### Added

- **KT-1697 — A Decide step chooses its decision model from the workflow overview.** The step card and its pipeline chip show `Décision · <model> ▾` with a Local/HTTP badge, like the Agent step's model picker: one click lists the decision models (« Par défaut » first), the choice is saved at once and rolled back if the save fails; the editor has the same picker. A step with no model of its own still runs the configured Decision model. An OpenRouter connection's `decision_model` (e.g. `perplexity/pplx-decider-flash-v1.2`) is listed over HTTP and called on OpenRouter's System One API (`POST /api/v1/systemone`) with the connection's credential; a refused token fails the step with the usual `auth_refused` signal. Other providers have no documented decision contract and are not listed. Readiness flags a step whose model Ollama no longer lists or whose connection can no longer serve it, and the model is never swapped (see `docs/operations/ollama-local-models.md`).

- Orchestration: an integration never targets the owner's working checkout, and
  an unspecified target is no longer `main` (KT-1688). A launch takes its
  integration branch from `base_rev`, else from its room's campaign; with
  neither it is refused (`integration_target_undeclared`). A target checked out
  in the project's own checkout, or in a worktree outside `.kronn/worktrees`, is
  refused at preflight and launch (`integration_target_owner_checkout`,
  `integration_target_foreign_worktree`) instead of at integration; a branch no
  checkout holds, or one held by a Kronn-owned worktree, stays valid. A
  worktree is Kronn-owned under `<repo>/.kronn/worktrees`, under
  `~/.kronn/autocode-worktrees`, under a folder of Settings > Workers
  (`managed_worktree_roots`) or of the project's workspace settings, or when
  Kronn's workspace registry records it (KT-1748). Integrating into such a
  worktree while a run uses it is refused (`integration_target_busy_worktree`,
  naming the run) until the run has finished.
  `task_exec_prepare` accepts `base_rev`, and `task_exec_status` names the
  target branch and its worktree (`integration_worktree`,
  `integration_target_state`). The integration branch must now be named: a
  launch that relied on the `main` default needs a `base_rev`.
- **KT-1544 — Merge a step's main execution with its shadows.** A step with shadows can now condense the main execution and the shadows it selects (one, several or all) into one result that becomes the step's output. The merge waits for the shadows with a timeout and reports the missing ones; a condense pass dedups their points, verifies each against the code and records which executions found it, and a point it cannot verify is never published. The run view shows each execution's contribution and the merged result against each execution. Off by default.

- **KT-1691 — Disk hygiene, second pass.** Three fixes after the 2026-11-11
  incident (a 2 TB disk down to 173 GB free while 33 lane build dirs read ~190 GB
  each). A lane's seed (`target/debug` of the main checkout) is now **pruned to its
  latest build before it is cloned**: units of one configuration (package, kind, features,
  profile, target, rustflags) superseded by a newer build of it, units built by an
  older `rustc`, and units of packages `Cargo.lock` no longer lists, go with every file of
  their hash; a unit is never pruned by age alone, and never while a build holds
  Cargo's lock. Sizes are reported **real next to apparent**: `unique_bytes` is what
  deleting an entry frees (APFS private size), `bytes` counts shared clone blocks in
  full; the Disk panel, `disk_usage`, purge results and the pressure guard's "swept"
  figure carry both, and say apparent where the file system cannot tell. Foreign
  `wt-*` dirs, worktrees (and their `target/`) no workspace row names, and the build
  dirs of executions Blocked or Interrupted for `server.disk_stalled_build_days`
  (default 3) are listed with their age and **purgeable one entry at a time behind a
  confirmation, never by a sweep**; the worktree and branch of a stalled execution
  stay and the next resume rebuilds. No migration. See
  [disk-usage.md](docs/operations/disk-usage.md).

- Agents: a fallback per mode (KT-1518, redesigned by KT-1693). Each agent card
  in Settings > Agents has one row per mode the agent has (eco, standard,
  advanced, and decision, image, video where it has such a model) drawn as an
  inline chain — the mode's current model, → its fallback, → the inherited
  fallback in a dashed pill (« set on <agent>'s card », a click opens that card)
  — and every pill carries its transport badge: CLI, HTTP or Local. « + Add a
  fallback » opens a menu filtered by kind of mode (text goes to any text mode,
  image to image, video to video, decision to decision), grouped by agent; click
  a pill to change it, ✕ to remove it. A fallback is off by default, one per mode
  row; when it is itself unavailable, the one set on ITS own mode row applies
  (4 links at most, a loop is refused). **Every installed agent takes part,
  OpenCode included**, and the « paid fallback needs the owner's opt-in » rule is
  gone: enabling a fallback is the consent. Every discussion (one row per text
  mode in its settings) and every workflow Agent step (the row of its tier) uses
  the same component to replace the fallback, go back to the default or cut it.
  When an agent's provider cannot serve a turn — a rate limit, a quota or credits
  spent, an outage past its retries, a CLI not signed in — the turn continues on
  the fallback with the SAME tier, on a discussion turn, a workflow Agent step
  and a task worker, and the room or run says
  « Codex · gpt-5.6-sol: quota exhausted until 14:00 UTC → continued with
  Claude Code · sonnet [CLI] ». A task failure, a refusal, a failing test or the
  work's own timeout never triggers it. The failing agent is left alone until its
  announced reset (or a short re-try window), new turns going straight to the
  fallback, then returns by itself. **Migration**: the agent-level chain of
  0.15.3 is carried at start-up onto that agent's text mode rows (« A → B → C »
  stays « A → B → C »), and a discussion's stored override onto each text mode;
  nothing else to do. The decision, image and video rows are stored, validated
  and chained; the runtime switch of those step types is not wired yet. See
  `docs/operations/agent-fallback-chain.md`.
- HTTP agents: an operator switch for Kronn's tools, and a gate on models that
  cannot take them (KT-1600). Tools stay on by default for every HTTP agent. Turn
  them off per agent (Settings > Agents: Ollama, LiteLLM, NVIDIA) or per external
  API connection when a model does not support tool calls. Ollama also withholds
  them from a model its catalogue lists as a chat model without `tools`; a model
  not yet re-read since the upgrade keeps them. An `api_call` result is capped at
  16 KiB with a `truncation_marker` telling the model to narrow its request.
  Migration 294 adds the nullable `tools_enabled` column; nothing is backfilled.
- Workflows: shadows on the step (KT-1459). An Agent step carries 0 to 8
  `shadows`; each re-runs only that step beside its main execution, on exactly
  its input (same rendered prompt context, previous outputs and variables). A
  shadow can be identical to the step (to measure how deterministic its agent is)
  or change its agent, model and connection, its prompt (another Quick Prompt, a
  version or an inline text) and its skills (pinned, swapped or dropped); it can
  be limited to some projects, sampled one run in N, and given a budget (tokens,
  duration, cost). Only the main output continues the workflow; a shadow never
  runs an `external_effect` step or a Gate, and one that fails, stalls or spends
  its budget never fails or delays the main step (the time budget is enforced,
  tokens and cost are checked when it ends). The run view compares, per step, the
  main execution and its shadows: what differs (agent, model, prompt version,
  skill versions) and what is identical, tokens, cost and duration, each shadow's
  output against the main one or any two side by side, and for identical shadows
  how many distinct outputs there are out of N+1. Shadows are edited in the
  step's Shadows section and in the Page resources panel (human-only; a save by
  an agent keeps them); `GET /api/workflows/{id}/runs/{run_id}/step-shadows`
  returns the comparison. The workflow-level `shadow` and its lanes are gone: a
  workflow that had one now carries one shadow on each of its Agent steps with
  the same overrides (migration 296, which also adds `step_shadow_runs`). Runs
  recorded by the former shadow stay listed. An export written before this
  change carries a `shadow` key that an import now ignores.
- Orchestration: an integration whose only conflicts are doc-citation line
  numbers no longer goes back to the worker (KT-1669). The integration takes the
  target's side. Every candidate, conflicted or not, is re-anchored across all
  docs (a branch already on the target gets a commit of its own) and must leave
  no citation unresolved that resolved on the target; a citation already broken
  there never blocks. The accepted delivery report carries an `integration:`
  attention point with the docs and how many anchors moved. Any other conflict,
  or a citation the candidate newly leaves unresolved (its symbol is gone), still
  goes back with the exact `doc:line [src: …]` list. The worker brief now asks a
  lane to keep only its own docs' citations resolving.
- UI: one permanent bell for everything running in Kronn (KT-1658, phase 1 of
  the KT-334 attention center). It replaces the spinner next to Config, the
  « N en cours » text that jumped to the discussions and the audits popover. The
  bell rings while something runs (a run paused on a provider quota does not make
  it ring) and carries a counter for what will wait for you. Its panel has an
  « En cours » compartment listing agent turns, workflow runs (including
  quota-paused ones, with « resumes at <time> » and « Resume now »), audits and
  task workers, each with elapsed time, a « no activity for … » hint past 15
  minutes, a link to open it and its existing stop / cancel / resume action. The
  layout already reserves « Attend une décision » and « Terminé non-vu » for the
  next phase. `GET /api/activity` derives these generic rows (type / state /
  source) on read from `agent_dispatch_jobs`, `workflow_runs`, `task_executions`
  and the audit tracker: there is no notification store, and a new kind of row
  is one new source with no panel change.
- Workflows: a run paused on a provider quota is shown as paused everywhere,
  resumes as soon as the quota is back, and never blocks a launch silently
  (KT-1657). A refused launch (`Concurrency limit reached`) now names the run
  that holds the slot (workflow, state, and for a quota wait the wake time) and
  the actions: resume it now, open it, cancel it, or switch the agent of its
  waiting step. `workflow_active_runs` and `GET /api/workflows/active-runs`
  list every unfinished run, a `WaitingQuota` one with its wake time; the
  workflow list, card and run page read
  « Paused — provider quota, resumes automatically at <time> » with a
  « Resume now » reachable without opening the run, and the active-runs
  popover lists paused runs apart from the running ones (no new header
  indicator: the global view is the activity bell, KT-1658). A paused run no longer
  waits blindly for the announced reset: about every 20 minutes, and at once
  after a key, agent or login change, Kronn asks the provider with a minimal
  request and resumes the run as soon as it answers; the refused step can be
  moved to another installed agent from the paused run
  (`POST /api/workflow-runs/{id}/quota-agent`).
- Workflows: the autoCode Issue workflow can run on any Kronn (KT-1643). The
  instance's address is a built-in, `{{run.kronn_url}}`; `GET
  /api/contribution/preflight` finds the project by the repository's remote
  (no fixed id), checks `gh` (installed, logged in, `repo` scope), the clone
  and a local worker with the command that fixes each failure, and says whether
  the branch goes straight to the repository or through the contributor's fork
  (the pull request always targets the repository). The workflows ship with
  Kronn: `POST /api/workflows/templates/autocode-issue` installs « start the
  campaign » (preflight, take the issue, task, room, campaign, launch) and
  « publish the pull request » (fork when needed, push, `gh pr create`) on any
  instance, with the repository, the target branch (default `main`) and the
  review rounds (default 10) as launch variables. A campaign records who
  reviews each delivery and announces it in its room: the reviewer it was
  created with, else the agent the room already has, else the human. A room is
  reconfigured only for a reviewer passed explicitly, and the shipped workflow
  passes the instance's configured remote model when it has one, announced by
  the preflight and replaceable with the workflow's `reviewer` variable. The
  steps are `python3` scripts: the install call is refused with what to install
  while `python3` is not on the PATH, and a run that cannot start it says the
  same. See [the guide](docs/guides/autocode-issue-workflow.md).
- API connections: a revoked or expired token is surfaced before the next run
  fails on it (KT-1524). A 401 (or a 403 that names the credential, or a failed
  OAuth refresh) flags the connection until its next successful call: the card
  shows « Token refused » with the provider's message and an update action, and
  a dashboard banner lists every connection that needs a new token. A workflow
  step, collector or Quick API that fails on it now opens with one plain
  sentence naming the connection, and the run page says so at run level.
- Workflows: a heavy step output no longer goes unnoticed (KT-1525). Each step
  result records its output size, a Collect API data step records the payload of
  each source, and the run view flags a step above the threshold (256 KB by
  default, Settings > Workers) with its name and the fix (select fields, limit,
  paginate); the workflow card names the heaviest step of its last run. The
  Page header and sync panel grade the weight of the datasets a Page receives,
  whoever publishes them, like its HTML weight.

- Workflows: the design doctrine now reaches the agents that author them over
  MCP. One short file (decision tree, "at equal cost, choose for
  maintainability" rules, ApiCall limits) is served as `authoring_doctrine` by
  `workflow_step_schema` and is the « Authoring doctrine » section of the
  `workflow-architect` guide, so the two cannot diverge. The rules: any HTTP call
  to a service that has a plugin goes through ApiCall / BatchApiCall /
  CollectApiData, Exec is for logic only, a script is shared (Quick Exec or
  `exec_script_files`) and never copied, state passes through step outputs. The
  schema now says what an ApiCall does past its 50-page cap (the items so far,
  a success, and the `PAGINATION_TRUNCATED` signal), that `Auto` pagination
  does not walk, and how a GraphQL query is sent (and that it is not paginated).
  `workflow_create_draft` and `workflow_update` tell the agent to read it, and
  `kronn_readiness` gains non-blocking `warnings` for a script copied into
  several Exec steps and for an Exec calling `gh`/`curl` toward a service with a
  configured plugin. The step-type list is generated from the code everywhere
  (schema, guide, MCP greeting, draft description: fifteen types, no longer 12
  or 13); the guide no longer says "limit to 4-5 steps" (the cap is 20), "never
  end on Structured", "fall back to Agent + bash for `bash -c`", or pins the
  plugin list to 0.6.0. `backend/src/api/agent_workflow_bench.rs` scores the PR
  review chain a model builds, with and without the doctrine (KT-1216).

- CI: Kronn is started on Windows on every backend or frontend change. The
  `test-boot-windows` job builds `kronn.exe` and boots it on a fresh data
  directory and on the previous release's database (migrations pending, backup
  taken first), then drives the UI it serves with no agent configured
  (onboarding, Settings, Projects, Discussions, no 5xx), and reads a project, a
  manual backup and a sealed secret back after a restart. A headless `kronn`
  serves the built UI when `KRONN_FRONTEND_DIST` names it. A nightly workflow
  runs the full backend lib suite on Windows; a test skipped there must be
  `#[cfg(unix)]` with a concrete POSIX reason on the gate line, never
  "unverified" (`scripts/ci/lint_windows_skips.py`, which also covers module and
  whole-file gates and a `cfg!`/`consts::OS` check that returns inside a test;
  366 gated tests carry a reason). Gates that only hid portable tests were
  dropped, so the nightly decides; the room-reach and read-only-repo tests that
  need `VerifiedCheckout::verify`, which refuses Windows, stay gated. See
  `docs/operations/windows-boot-gate.md` (KT-1629).

- Media: an image or a video can be generated from several source images of
  the discussion, ordered and removable in the Creator. Each saved image/video
  model (ComfyUI included) has a reference limit in Config: empty uses what
  the provider advertises, zero turns references off, a number declares an
  unknown limit or lowers the advertised one. The Creator, `agent_list` and
  the generation preflight read the same capability. Local ComfyUI takes
  sources through SDXL img2img (1), FLUX.1 schnell + Redux (3), FLUX.2 Klein
  4B distilled (4) and Wan 2.1 VACE (3), and checks the nodes and model files
  each workflow needs before queueing. A source image must start like a PNG,
  JPEG, WebP or GIF, and one request's sources stay under 64 MB together
  (KT-1403, #265).
- A workflow Agent step on an HTTP or local agent (Ollama, LiteLLM,
  OpenRouter…) can now generate an image or a video with `media_generate`
  and follow the job with `media_job_status`, as in a discussion: same
  validation, same per-request billing guard, same connection resolution.
  The asset lands in a room opened for the run (listed with it) and, once
  the job completes, as a file in the run's artifacts directory
  (`asset.artifact_path`) that a later step can read. The step waits with
  `wait_secs` instead of being woken. Every other task or orchestration tool
  stays refused in a workflow step (KT-1605, #502).
- Reference images work in a workflow step: a picture of the run's rooms or the
  project's discussions (a brand image a launch variable names), an earlier
  step's generation by job id or artifact path, or a picture file inside the
  project. Nothing of another run or project is reachable. A run is also capped
  at 12 generations (`KRONN_WORKFLOW_MEDIA_JOBS_PER_RUN`, at most 100), on top of
  six per step, and a dry-run Test no longer bills. A reference that matches
  nothing gets the one scope refusal (KT-1605, #502).
- UI: a cleaner header, with the bell on the right next to the help button
  (KT-1684). The bell leaves the main tabs and its panel gets two tabs: « In
  progress » (what the bell showed so far) and « Notifications », with an unread
  counter. A stopped backend is ONE red System entry (« Local service unreachable
  since 0:42 — reconnecting… », with Retry, then « Back after 1 min 12 »); the bell
  turns red with a « ! » meanwhile (a steady red under reduced motion), and the
  panel opens on Notifications by itself after about 10 s, then closes by itself
  when the backend is back. In progress shows the last known state greyed, « as of
  hh:mm ». Other 5xx are orange entries grouped by status, method and route, that
  can be acknowledged and copied (the message is the one the server already
  redacted); they no longer stack as toasts (at most one short « see in the bell »).
  Resolved entries stay in the history for the session, with « clear all ». Each tab
  has All / Discussions / Automations / Kronn filters with counts (All groups the
  list in three sections, the last filter is remembered per tab, red alerts stay
  pinned). The BackendStatus banner is gone.
- Projects: the global « Scan » button is replaced by « Detect repositories » next
  to « New project ». It lists the repositories found (checked by default) and adds
  only the ones you keep; « Hide » keeps one from coming back. The hidden list is
  stored in the scan config (`hidden_repos`) and `POST /api/projects/scan/hide`
  adds to it.

- **KT-1408 — A task worker is warned before the execution limit, and its work is checkpointed when the limit stops it.** The results of the Kronn tools a worker already calls carry a warning about 30 minutes, then about 10 minutes, before the execution limit. When the limit stops a worker whose worktree holds uncommitted work, Kronn commits it as a `WIP checkpoint (Kronn)` commit (trailer `Kronn-Checkpoint: execution-time-limit`); when no commit can be made, the patch (64 KiB at most) is kept in the execution evidence. The resumed worker reads a note about the stop and builds on that work; a checkpoint is not a delivery.
- **KT-1689 — A task execution waiting for a worker slot is reported, not interrupted.** An execution queued for a worker slot (task-worker cap, agent or host caps) stays `Working` with its dispatch queued, and the activity clock is suspended while the dispatch is `Pending`. After the queue deadline (6 hours by default, set host-wide with `KRONN_TASK_QUEUE_TIMEOUT_SECS`, counted from the creation of the queued dispatch) the principal room receives one event per dispatch with the reason (for example `task_worker_limit:2/2`), the queue position and the options: keep waiting, free a slot, take over. A resumed execution gets a new deadline.
- **KT-1692 — The tokens of API plugin connections are checked ahead of the call.** Connections of Settings > APIs that have a probe (a declared readiness endpoint, or for a custom API a selected or identity-named GET endpoint without path parameters) are probed about 20 seconds after start and every 24 hours, so an expired or revoked token shows before a workflow or Quick API fails on it. A **Check** button on the connection card and **Check all tokens** in the plugin list header run it on demand. The card shows when the token was checked, the outcome (`ok`, `refused`, `inconclusive`), a redacted detail and the date of the last good probe or call. The probe is one authenticated GET to the connection's own provider; the token goes nowhere else.
- **KT-1695 — "Activate all" for Quick Execs awaiting activation.** The Quick Exec panel title row has an "Activate all (N)" button with a confirmation that opens under the title; it covers every Quick Exec waiting for activation and counts each one once.
- **KT-1696, KT-1707 — Step shadows and the merged result are visible and editable in the workflow overview.** Under each Agent step the overview shows one row per shadow with an agent and model picker, a transport badge, Active and Merge toggles, a remove button and "+ Shadow", and a summary of the merged result with a `?` popover; the branch map shows the shadow and merge lines, and the header button and the runs list carry the matching tags. A highlighted Principal row opens the block, and Principal and shadow rows share one `role · agent · model [badge]` layout. Merge is always saved as an explicit shadows list. Changes made in the overview are saved at once and rolled back if the save fails; the editor shows the same rows under the step agent.
- **KT-1706, KT-1757, KT-1807 — A "Models and fallbacks" block on every agent and connection card.** CLI, Ollama (Local), ComfyUI and HTTP connection cards carry one block with a row per mode. Each mode's chain is one numbered column: the model, "If unavailable:", then numbered fallbacks with up and down buttons and a remove button, then "+ add", with the same layout on CLI, Local and HTTP cards. An inherited fallback says "via <card>" and a click opens that card; no control is shown that cannot act, and capability warnings are translated from a stable code. Fallbacks of media and text/decision rows of named HTTP connections are stored in the config (`POST /config/connection-fallback`) and honoured by the media runner. The reasoning level in Settings is a select listing only what the runtime supports.
- **KT-1718 — Kronn sets a Claude task worker's shell time limits.** Settings > Workers has two new settings: the per-command maximum (`workers.bash_max_timeout_min`, 60 minutes by default, 1 to 240) and the default for a command that names no limit (`workers.bash_default_timeout_min`, 15 minutes by default). They are passed to every Claude task worker as `BASH_MAX_TIMEOUT_MS` and `BASH_DEFAULT_TIMEOUT_MS`, so a worker no longer depends on the shell Kronn was started from, and a saved change reaches the next spawn without a restart. The settings are shown next to the generation limit, with a warning when the maximum reaches it. The worker brief now says to run a long build in the foreground with an explicit timeout and never to end the turn while a command runs in the background.
- **KT-1736, KT-1742 — Lane warm-up: a failure is announced, and the seed and the lane agree.** A failed lane warm-up is announced in the worker's room and the event keeps the first error lines of the build instead of the last 300 bytes. The warm-up builds the lib test binary only. On macOS the lane keeps clang's temporary files in the lane (`-save-temps=obj`) so that `aws-lc-sys` builds under the sandbox, and the seed is built with the same C flags. Lane warm-up is configurable globally (Settings > Workers) and per project, including the Rust roots. The first-build bound is now 60 minutes by default (was 30), with the precedence project, global, `KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS`, default. A declared first-build command runs only under the lane OS sandbox, and warm marks and cached failures are kept per root.
- **KT-1747, KT-1751 — Task worker lanes follow the project's own toolchains.** Beyond Cargo, Kronn detects a Node package (npm, yarn or pnpm), Composer, CocoaPods, Xcode and a Makefile, up to four levels deep. Each root's dependency directory (`node_modules/`, `vendor/`, `Pods/`) is layered into the lane without linking back to the main checkout's own code (a Composer autoloader and a Node workspace package resolve to the lane's copy), and a dependency directory the main checkout has not installed is a launch warning naming the install command. The worker brief gets a Project conventions section that points at the project's `AGENTS.md` or `CLAUDE.md` and states its commit format. A project can list the executables its validations may run (project card, Lane warm-up block, field "Validation executables"): a program name such as `composer`, or a repository path such as `vendor/bin/phpunit` or `./gradlew`; only that list widens the allowlist, for that project, and the global Settings > Workers entry is never read for it.
- **KT-1750 — Commit identity and sign-off of Kronn's own commits are settings.** Settings > Workers has a "Commits Kronn" block (name, e-mail, sign-off Auto, Always or Never) and each project card can override it. It applies to a worker's `task_exec_commit`, the Git panel, the merge of the target branch into a task branch, the re-anchoring of doc citations and the WIP checkpoint. Name and e-mail are both set or both empty; the effective identity ranks the repository's own answers (including a directory-specific `includeIf` identity) before the global setting, then the machine's git config. Nothing is written into the repository's git config.
- **KT-1721 — A worker's commit re-anchors the doc citations its code moved.** Each `task_exec_commit` (and `git_commit` for an HTTP agent) re-anchors, in the same call, every citation of every doc whose cited file the branch changed since the base, commits the re-pointed docs on their own, and lists them under `doc_citations.reanchored`. A citation it cannot place, or whose symbol was removed, stays as it is and is listed under `doc_citations.unresolved`; the worker points those by hand before delivering.
- **KT-1843 — Exports list what they name and do not carry, and carry skills, directives and profiles.** A workflow or Artifact export now carries `not_carried`: a custom skill that a step, shadow, ref or bundled Quick Prompt binds and that no longer exists, a custom directive or profile, and the id of a saved Page, workflow or Quick object pasted in a step text and absent from the file (known whole ids only). The Workflows and Artifacts pages show that list in a dialog and download the file only once the reader confirms. A custom skill named by its whole id anywhere in a step (the list an Exec script loads, a prompt, a payload key) travels with the file, and a bundled skill brings the custom skills its text cites; an id prefix a script tests carries nothing. An export also carries the directives and profiles its resources use, and an import binds the identical local directive or profile instead of creating a copy. A Quick Prompt refuses a directive id that is no directive at save (ids it already holds stay accepted). `workflow_update` and `workflow_create_draft` on the MCP bridge now declare and forward `refs` like the HTTP-agent tools, and the import preview keeps the bullets of its lists inside the dialog.

### Changed

- Settings > Agents: one « Can act in Kronn » switch per model, inside its card
  (KT-1687, follow-up of KT-1600). The loose LiteLLM / NVIDIA « Outils Kronn »
  block between the sections is gone; the switch lives on the Ollama card and on
  each external API connection card, with a plain help text (en / fr / es / zh).
  Rule: LiteLLM and NVIDIA have no agent-level switch any more — a run that names
  no connection follows the switch of that provider's default connection
  (`sync_runtime_config`), and `POST /api/config/agent-tools` now refuses them
  like `Custom`. An agent-level « off » set under KT-1600 is carried onto the
  default connection at startup when that connection has no setting of its own
  (`carry_agent_tools_off`), so no choice is lost; a switch already set on the
  connection wins. No schema change.
- Workflow authoring: `workflow_step_schema` serves a lean contract by default
  (KT-1681). The full one sat 18 estimated tokens under the 32 768-token MLX
  window, so the next step type would have overflowed it; the lean one leaves
  about 8 000. Per step type it carries the required fields and the names of the
  optional ones, and the authoring doctrine whole. `step_type` returns one type's
  whole contract (notes, runtime rules, example); `section` returns
  `template_vars`, `data_pipeline_contract` or `authoring_doctrine`. The MCP
  bridge and `GET /api/workflows/step-schema` take the same two arguments.

- **KT-1854 — The backend builds as five layered crates, with size and memory gates in CI.** The backend is a Cargo workspace of five crates (`kronn-l0` to `kronn-l3` and the `kronn` server), because the instrumented test build of the single crate of about 875 000 lines needed 17 to 21 GB and was killed on the 16 GB CI runner. The CI build job now takes about 16 minutes where it was cancelled at 40; the peak memory of one compilation is 5.76 GB against a cap of 7 GB. Two CI gates keep it that way: a crate over 200 000 lines is refused before any compilation (`crate_size.py`), and a crate whose compilation peaks over 7 GB is refused after the instrumented build (`rustc_memory.py`). Source files did not move. Server builds, the Docker image and the Makefile now name the package (`-p kronn`); a bare `cargo clippy` or `cargo test` in `backend/` covers all five crates (every crate is a default member), and `make typegen` exports the bindings of every crate. The server refuses to start when a hook between layers has no provider, and a change to a crate manifest or a layer root runs the Windows build on the pull request. See `docs/architecture/backend-crates.md`.
- **KT-1686 — Every app-wide banner is a notice of the bell; "Protect your secrets" in plain words.** The update pill, the locked key, the unreadable credentials, the config set aside, the failed reset, the key-beside-data and the refused-token notices are standing entries of the bell's Notifications tab, with an unread dot and a link to the place that fixes them; nothing renders above the menu any more. Urgent notices open the bell once and are announced to screen readers. The advice about the secret key is worded without technical terms, can be snoozed with Later (one week), and Settings > Recovery writes a recovery phrase for the owner (shown once, copied, stored when confirmed, cancellable); once the phrase is stored the key leaves `config.toml` without waiting for a restart, under the same rule as at start (a vault also holds it and it reads every encrypted column); if the file cannot be rewritten the copy stays and Settings keeps saying so; the advice is not repeated once a phrase protects the key in use, and Settings no longer asks to create a phrase that exists. A locked key links to Settings > Recovery, which also offers to start with a new key. A refused connection token no longer appears a second time in the activity overview under "needs a decision" nor raises the waiting-on-you count.
- **KT-1713, KT-1749, KT-1758 — Task-worker fallbacks never pick an agent the launch would refuse, and return to the declared worker.** Codex is never chosen as a task-worker fallback (its sandbox cannot write the linked worktree's git directory); the next link is tried, and the stop line is posted in the parent room when nothing can take over. The selection also skips Gemini CLI, Kiro, Copilot CLI, OpenCode and Vibe for a task worker, and builds an HTTP link (Ollama, LiteLLM, NVIDIA) as a discussion agent. A move to a fallback lasts as long as the quota window: a resume, or the quota sweep, hands the execution back to the declared worker and the room says so. A fallback that is mid-turn is never cancelled by that return, and a fallback dispatch waiting more than 5 minutes is announced in the room with its reason. A task-worker refusal that waiting cannot change fails that dispatch and moves to the next link, transient runtime deferrals are bounded at 10, and a transient stop is worded as unavailable. Every task-worker line in the room starts with "Task worker execution <id>:".
- **KT-1705, KT-1760 — Citation re-anchoring places a uniquely defined `#symbol` by its definition, after following the Git diff.** A citation whose `#symbol` the merged file defines once is placed by that definition at integration, whatever the distance; the 20-line window stays for several definitions, and a refusal lists every candidate line. A citation of a mention of the symbol (a call site) is moved by the Git diff when a base maps the cited lines, instead of being moved to the definition; the unique definition places only what the diff cannot, and it is the fallback when the diff fails.
- **KT-1731 — A shadow merge is refused when its verdict is empty, unsupported or unresolvable.** A point needs a stated agreement, a kept point must cite evidence that resolves (an existing `path:line` or a step output), and a point marked verified with an unresolved citation is refused. An evidence path that leaves the working directory is refused from its text, so the refusal does not reveal whether an outside file exists. A refused merge keeps the principal's output and notes why.

### Fixed

- **KT-1933 — A local model accepts prompts up to the window its run really gets.** The size check before a discussion message or a workflow step assumed 32 000 tokens for every Ollama model without an override, and refused prompts the run would have served (a 100 KB review prompt on a model with a 262 144-token window). It now asks the same resolution as the run: the model's own window bounded by this machine's memory, then the per-model override, then the env cap. The refusal names where the limit comes from. In Settings the override reads as an optional cap.
- **KT-1944 — The cost a runtime reports is kept everywhere.** LiteLLM states a response's cost in the `x-litellm-response-cost` header, which was never read: every LiteLLM run had an unknown cost. The header is now read by the HTTP agent, for discussions, workflows, Quick Prompts and audits alike. A discussion reply also keeps the cost an ACP or HTTP run reported, as a workflow step does.
- **KT-1940 — A workflow step shows the cost its agent reported.** A step kept its tokens but dropped the cost an ACP or HTTP runtime reported, so the step and shadow recap showed no cost whenever no rate was known for the model.
- **KT-1954 — A room's principal can tick its own post-integration check.** `task_update_dod` named the agent without the session it joined the room with, so the rule that reserves a live check to the principal refused every agent, the principal included: an autoCode lot stopped as blocked right after its first integration. The tick now carries the identity the execution tools send (the joined session, or the room's own agent during its turn) and is proven the same way. A worker, a session of another room and a bridge with no identity are still refused. Agents already running reload their MCP bridge to get it. Reviewed by two models, which found three ways a bridge token could pass for the principal; all closed: the session a token names in a planning actor authorises nothing, the joined-session proof holds only for a grant that runs in the parent room and not in the worker's, and the gate refuses a request body that is not a JSON object (a struct also reads from an array, which crossed the gate unseen).
- **KT-1962 — A worker cannot pass for its principal on the execution tools.** Prepare, launch, status, resume, cancel, reassign and review took the caller's identity from the request body (a joined session, or the running turn of the room's agent), which any agent of the project can read: a worker could approve its own delivery, drop its validation gates, cancel or relaunch an execution by naming its principal. Deliver, worker commit and offer acceptance trusted the worker's declared identity the same way, so another lane's worker could deliver or commit in its place. For an agent Kronn launched, the launch's own bridge token now decides the role on all ten routes; any other grant gets the answer of an unknown execution and changes nothing. When the worker is a CLI session of the principal's own room, the session a token names as the principal's must be one that launch joined or resumed itself, and a token joins a room again only as a session it holds (an invite and a session id read in the room no longer hand out that session's resume credential). A host CLI and the web UI are unaffected. Agents already running keep working: the check is on the server. Reviewed by two models over two rounds.
- **KT-1963 — An agent cannot end or move another room's session.** `peer-leave` and `peer-join` accepted any session of the token's project, so a worker could mark its principal's session as left (its notices and authorship stopped) or pull it into its own room. A token now ends or moves a session only when that session runs in the grant's own room.
- **KT-1967 — A workflow export masks the secrets typed in an Exec step.** The export masked API headers, queries, bodies and notify URLs, and left the command, arguments and stdin of an Exec step, its setup command, the JSON a step carries, the variables handed to a Quick Prompt or a sub-workflow and a notify body template as typed. They are now masked by the same rules as a Quick Exec line and listed among the redacted fields; a `{{reference}}` is kept. So are the inline command and the variables of a collect source, the fallback of a transform field and a value shaped like a key typed into an API path; a JSON body with a value under a secret's name (`{"api_key": "…"}`) and what a command reads from `--password-stdin` are masked although nothing in their shape says secret.
- **KT-1964 — A task worker no longer escapes the trust level of the room that delegated to it.** With a Trusted or Full instance and a room set back to Standard, a worker launched from that room ran in a fresh room with no setting, so it took the instance level: its Quick Exec lines were approved and its validations widened without anyone being asked. A worker's room is now held to the level a human gave the delegating room when that level is lower (never raised by it), lowering a room takes back what its workers were granted, and a scope request is decided at the level of the launch that files it, so a room an agent just opened lends it nothing.
- **KT-1971 — A room granted many projects starts its Claude Code agent.** Every project granted to a room adds a fixed block of protection rules to the settings Kronn hands to Claude Code (about 5 KB read-only, 30 to 70 KB when open for editing), and the whole was refused above 96 KiB: a room granted every project of an instance, or a few projects for editing, answered « the room's required checkout rules need 262052 bytes » and its agent never started, whatever the length of the discussion. Above 96 KiB the same rules are now handed over in a private file the agent cannot rewrite. The real ceiling is Claude Code's own sandbox, measured at about thirty read-only projects or eight open for editing: a room granted more no longer refuses to start, it opens the projects that fit (those granted for editing first) and tells the agent which ones stayed closed and what the human can do. A project left out is closed whole to the agent's shell, so its `.env` files cannot be read from there. No rule is dropped or shortened. An API extraction's fallback value is now masked in exports like the other literals (found by the same review). Cutting the cost of a project and showing the ceiling in the scope UI is KT-1974.
- **KT-1946 — A shadow row says what it runs.** On a step with shadows, the principal row names its Quick Prompt, its version and how many skills it loads, and each shadow row says what differs: another prompt, another version of a skill, a skill dropped or replaced, or « same prompt and skills ». The comparison of a run prints names and versions (« PR review v8 ») where it printed ids, and the shadow editor lists the skills the shadow really loads when it runs another Quick Prompt. Editing prompt and skills from the row, adding a skill to a shadow and its reasoning effort come next.
- **KT-1977 — Playwright works again from an agent on macOS.** Since the Kronn data directory is hidden from agents, every agent runs inside a macOS sandbox, and a browser started by one of its MCP servers crashed: Chrome cannot start its own sandbox inside another one (« sandbox initialization failed », then « Target crashed »). A launch Kronn encloses now tells the Playwright server to start its browser without Chrome's inner sandbox; a browser started anywhere else keeps it. Chrome DevTools has no such switch and stays broken from an enclosed agent until the browser servers run outside the enclosure (planned for 0.15.5).
- **KT-1975 — The catalogue no longer launches servers at `@latest`.** Ten servers (Playwright, Chrome DevTools, Context7, Supabase, Azure, Neon, Tavily, Redis, CloudWatch, AWS API) followed whatever their publisher released: a Playwright release of 18 November asked for a browser build nobody had, and the tool stopped on every instance. Each now names a version, a test refuses a floating one, and installed servers follow at the next start. The Playwright card gives the command that installs the matching browser.
- **KT-1978 — The agent card says what its access switch does.** The closed card showed « Restricted » with no explanation until « Edit » was opened; the row now names the setting and says what the agent can or cannot do.
- **KT-1981 — An install run by an agent ends with working tools.** A project registered through the API or the interface gets Kronn's server in its agent configuration files at once; it used to wait for a backend restart or a first discussion, so a CLI opened by hand in a fresh project had no Kronn tools. `./kronn start` run without a terminal takes the recommended choice of its menus instead of asking forever. `docs/install-by-agent.md` lists the commands that replace the setup wizard and how to check the result.
- **KT-1960 — A shadow merge is published when the agents work in a worktree a step created.** The merge guard looked every `path:line` up in the project checkout only: on a pull-request review, whose `setup` step checks the pull request out in a worktree beside the checkout, every citation of the reviewed code was « missing » and the merge was always refused. A citation is now also looked up in the linked worktrees of the project's repository that an Exec step of the run printed as its output, and nowhere else. The guard no longer tells whether the target of a link that leaves the tree exists, refuses a line of a file that may hold secrets, and counts lines in files up to 2 MiB.
- **KT-1948 — The run total counts every execution.** The header of a run showed the tokens of its steps and no cost: a run with two shadows and a merge read 17 635 tokens when it had spent 116 151 and about 3 $. It now adds the shadows' tokens and shows the summed cost of the steps, the shadows and the merges, preceded by « ≥ » when an execution gave no cost. The run lists keep the steps' tokens only.
- **KT-1957 — Run lists and statistics count the shadows too.** The run list, the workflow card's last run, the token total and the top 5 workflows showed the steps' tokens only, so a run with shadows was under-reported everywhere but in its own header. Each run now stores what its shadows spent (existing runs are filled on upgrade) and these views show steps plus shadows, still without reading a run's step results.
- **KT-1947 — A merge is no longer refused for a mark the main execution's point did not earn.** The merge pass marked points of the main execution as verified on that execution's own word, and the whole merge was refused, on every real run, after the pass was paid. Such a point stays, without the mark and with the reason; a point only a shadow raised is still refused, and so is an evidence that does not exist. After a refused or failed merge, the main execution's row shows its own tokens instead of the step's total.
- **KT-1945 — The merged result table adds up.** A point of the result counts for every execution that found it, not only the first one named: a shadow that confirms four points no longer reads « Kept: 0 ». Each row is « raised = in the result + left out », what a shadow found alone is highlighted, the « Duplicates » column is gone, and a sentence sums the result up. The interface says « merge » where it said « condense ».
- **KT-1943 — Each execution of a shadow comparison is named with its agent and model.** « Principal », « shadow », « shadow-2 » are followed by the agent and the model that answered, in the headers, the diff columns, both pick lists of the pair comparison and the merged result. The merge table opens with the points each execution raised, so a row of zeros kept no longer reads as an execution that did not run.
- **KT-1941 — The shadow comparison ignores the order of JSON fields.** Two models write the same fields in different orders; the comparison showed nearly every line as changed. Keys are now sorted at every depth before outputs are compared and shown; lists keep their order.
- **A shadow merge whose report cannot be saved says so.** The save ignored its error, so a merge could look like it never ran; the error is logged with the run and the step, and a line marks the start of each merge.
- **KT-1931 — A post-integration criterion can be ticked from Kronn.** Ticking a criterion that is checked live after integration asks for its proof in the plan panel and on the Planning page, and sends it with the tick; the button stays off while the proof is empty and Cancel sends nothing. The Planning page no longer shows the criterion ticked when the server refused it. The rule on who may tick is unchanged once the execution is over: a human, or the principal of the room that ran the task.
- A task worker that bumps a dependency is no longer delivered uncompiled: before
  the lane's first build, Kronn fetches the crates (and npm packages) its lock
  files reference and the host cache lacks, outside the worker's sandbox, from
  crates.io / the npm registry only. A lock naming a git dependency, another
  registry or a tarball URL is refused whole and fetches nothing; the worker
  gets no network of its own. Each fetch is journalled on the execution
  (`dependency_fetch`). The lock files are parsed (TOML, YAML) rather than
  scanned, and the fetch runs in a private scratch project under Kronn's data
  directory with a cleared environment, so nothing the worker wrote (a
  `.cargo/config.toml`, a `[patch]`, an `.npmrc`, a workspace registry) and no
  host registry setting or token reaches it; leftovers are swept at startup
  (KT-1649).
- Windows: Kronn could not start after an upgrade with a pending migration ("Access denied (os error 5)"), and scheduled backups failed. The backup copy was flushed through a read-only handle, which Windows refuses; it is now opened for writing first, and the Windows CI job runs the test (KT-1625, #509).

- An interrupted task execution no longer stays stuck on "recovery decision
  already consumed": it can always resume or deliver, and a resume never
  consumes the decision of a newer interruption (KT-1537, #492).
- Importing an Artifact or a workflow whose step pins a version of a custom
  skill the file carries (`custom-x@1`) no longer fails with "this version
  does not exist" on a Kronn that never had the skill: the pin is checked
  once the import has created it (#273, #274).
- A custom skill a JsonData step lists by id (say, per-repository skills
  that an Exec script loads through the API) is now exported with the
  workflow or Artifact, and the imported payload names the created copy.
  Before, the file left it out and the script failed on the other Kronn
  with "skills absent" (#273, #274).

- **KT-1719 — A worker can run git-based tests: a throwaway repository under the agent's `TMPDIR` is exempt from the git guard.** The guard refused `checkout`, `switch`, `reset` and `stash` in every main checkout, test fixtures included, so 37 `core::docs_citations` tests failed inside a task worker. A repository whose top lies under the agent's own `$TMPDIR` is now exempt; a `$TMPDIR` that is `/`, the home folder or a folder above it exempts nothing, and every real checkout stays guarded.
- **KT-1732 — Cancelling a workflow run stops its step shadows.** A stopped shadow ends `Interrupted` and writes nothing afterwards.
- **KT-1743 — A provider edge error that clears by itself no longer ends a turn.** A Cloudflare "Attention Required" challenge, a 403 from the API edge or a Cloudflare 52x is retried on the same agent after 1, 3 then 6 minutes, and the room (the worker room for a task worker) says what happens next. A real credential loss (401, `authentication_error`, an expired token), a hard quota or a long report that merely quotes "403" keeps the failure path; once the retries are spent the failure settles as before, with its cause.
- **KT-1746 — Kronn no longer grows the global git config.** Older versions appended a `safe.directory` entry on every workflow run and the tests did the same (34 727 entries, 3.1 MB, `git rev-parse` about 76 ms instead of about 19 ms). The only writer is now `ensure_safe_directory`, Docker only and never a duplicate, and tests run on a scratch global config. `kronn --clean-git-config` lists the temp-dir, vanished-worktree and duplicate entries, prints the entry count and the `git rev-parse` time, and removes them after a backup (`<file>.kronn-backup-<epoch>`) and a `y` answer.
- **KT-1787 — An MCP refresh keeps the API spec of a hybrid plugin (GitHub #559).** After a refresh, GitHub and Atlassian (MCP server plus REST API) lost their `api_spec` until the next restart, so every ApiCall, CollectApiData and Quick API step on them failed.
- **KT-1795, KT-1802 — DelegateSubtasks integrates into its own run's worktree, settles on the target and reports its cost honestly.** The step's integrations no longer count the run waiting on it, nor a parent run sharing its worktree, as a busy holder of the target; every other integration path keeps the strict check. A subtask is settled when its task is done or awaits only the merge of its integration into the step's target. `cost_usd` is set only when every agent reply carries a cost; otherwise it is `null` and `cost_unknown_reason` says why.
- **KT-1806, KT-1809 — A run that ends no longer removes a worktree that holds work.** Whatever its status, a run keeps a worktree with uncommitted work, unpushed commits, a nested worktree or submodule work, and says what it kept and where; a kept branch is recorded once. A worktree with initialised submodules is removed only after a fresh inspection finds it clean, and the reclaim of stale Interrupted worktrees follows the same inspection.
- **KT-1819 — An HTML save of a Page is refused when the Page moved on, and open Pages read only what changed.** `PUT /api/pages/{id}/html` accepts `base_revision_id`; when it is not the current HTML revision the save is refused with HTTP 409 (`error_code: "conflict"`, with `current_revision_id`) and nothing is written. The editor keeps the draft, reads the Page's detail alone and offers taking the new HTML or saving over it once that read has landed. An open view asks `GET /api/pages/{id}/data?since=<data_revision>&revision=<id>` and receives only the datasets changed since, or the full state when the ledger cannot account for every revision. A reload never takes the view back to a Page the user left, and the HTML draft is never changed by a publication. The history hint no longer widens the Artifact side panel.
- **KT-1832 — A CLI detection sweep that dies, is discarded or stores nothing no longer breaks the next caller.** A caller whose own sweep left nothing fresh used to loop back into a start and panic; it now serves the cached list (even expired), or joins a sweep another caller runs, or answers with an empty list. A sweep that stored nothing is started again after a growing, capped pause, and a sweep cancelled with its runtime no longer blocks the next caller.
- **KT-1701 — The agent picker popover opens above modals.** The interface uses one z-index scale.
- **KT-1709 — The "Projets servis" scope control of workflows is styled with the wizard classes and `--kr-` tokens.**

### Security

- P2P contacts authenticate with a per-contact secret, not the public invite code
  (KT-1650). The invite code `kronn:pseudo@host:port` is only an address, so anyone
  who knew a contact's pseudo and address could pass the WebSocket presence,
  `claim-by-token`, `fetch-file` and the file-announcement host resolution as that
  contact. Each paired contact now holds two random 256-bit secrets, one per
  direction: the verifying side keeps only a SHA-256 hash and compares it in
  constant time. **Breaking, by decision: existing contacts must re-pair, and a
  peer that does not present its secret is refused** (the refusal says how to
  re-pair). Settings > Identity now generates a pairing code
  (`kronn:pseudo@host:port#secret`, single use, 7 days); paste it in Add contact
  on the other side. Migration 297 adds the secret columns and the offer table and
  moves existing accepted/pending contacts to `needs_repair`, keeping their rows
  and shared discussions. An export never carries the secrets, so an import
  brings contacts back as `needs_repair`. A pairing code pairs a new contact only:
  to re-pair an existing contact use Re-pair on its entry, which issues a code bound
  to that contact (migration 298); a code can never rebind another contact's row. A contact has at most one
  live Re-pair code, and the 20-code cap only ever evicts unbound codes.
  Pairing writes are transactional and conditional: a spent code cannot pair twice
  and a contact paired, refused or deleted while a pairing is in flight is not
  overwritten.

- An agent can no longer read another agent's login from the owner's home
  (KT-1656). A task worker that probed Gemini CLI printed `~/.gemini/settings.json`
  with its tokens into its transcript, which is stored and sent to the model
  provider. Every confined launch now denies the credential stores of the other
  agents (`~/.gemini`, `~/.codex`, `~/.claude.json`, `~/.claude/settings.json`,
  `~/.copilot`, `~/.vibe`, …), whatever the « Protect the Kronn vault » setting
  says, and any restricted launch, whichever agent it runs (Claude, Codex,
  Gemini, Kiro, Copilot, Vibe, an ACP adapter), also `~/.ssh`, `~/.aws`,
  `~/.config/gh`, `~/.npmrc`, `~/.cargo/credentials*` and the other tools' files;
  the agent's own store stays open, and a launch you opened in full access keeps
  the tools of your terminal (owner decision). A
  store the environment moves (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`,
  `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `GNUPGHOME`, `AWS_*_FILE`, `KUBECONFIG`,
  `DOCKER_CONFIG`, `CARGO_HOME`, `NPM_CONFIG_USERCONFIG`, `GH_CONFIG_DIR`,
  `CLOUDSDK_CONFIG`, the Gemini CLI home) is denied where it really is.
  What an agent writes is stored masked when it holds a credential (a settings
  file printed whole, an `env` block keyed by `*_TOKEN` / `*_API_KEY` /
  `SECRET_KEY`, Google OAuth `ya29.` / `1//0`, `github_pat_` and AWS `ASIA`
  tokens), while code and prose that only name a token are left as written; the
  cards ingested from a message, the streaming checkpoint and the peers of a
  shared discussion see the masked text too; a room invitation an agent posts
  (`kr-join-` and 32 lowercase hex characters, the whole value) is left as
  written, or the invite would no longer work. A camelCase word, a path, a value
  equal to its name or a short number under a secret name is masked all the same
  (it can be a real password or PIN). The upgrade (migration 293)
  masks the vendor-shaped tokens already held by agent messages and by the other
  tables that carry agent output (deleted and edited copies, summaries, task
  executions, workflow step results, run logs). **Rotate the Gemini tokens that
  were in that file, and the credentials of any other file an agent printed: the
  backups taken before the upgrade (`kronn.db.backup`, `kronn-auto-*.db`, manual
  copies) keep the clear text.** For one discussion known to be exposed, the owner
  runs the full audit redaction once, by id:
  `POST /api/maintenance/redact-discussion` (`docs/operations/db-backup.md`).
- Kronn is no longer exposed over plain HTTP. The Settings « Allow connections
  from other devices » toggle now refuses (409, with what is needed) unless a
  TLS-terminating proxy on the machine (nginx, Caddy, `tailscale serve`) is
  declared there with its public `https://` address (`server.tls_terminated_by_proxy`
  / `server.public_origin`, or `KRONN_TLS_TERMINATED_BY_PROXY=1` +
  `KRONN_PUBLIC_ORIGIN`). A config that already asks for exposure with no
  declaration starts on `127.0.0.1` with a banner instead of refusing to start;
  Docker, whose publish is outside the process, refuses to start on a
  non-loopback `KRONN_BIND`, with or without the declaration (a declared proxy
  must reach Kronn through `KRONN_BIND=127.0.0.1`). Behind a declared proxy the
  backend listens on loopback only, invites become `kronns:` (https/wss on the
  proxy's origin; none are handed out while exposure is blocked), CORS and the
  WebSocket origin check accept the declared public origin, and the loopback auth
  bypass is withdrawn since every proxied request comes from `127.0.0.1`: the
  declaration (`POST /api/config/network-exposure`) is owner-only even with auth
  off, a reset refuses while it is set, and recovery of a locked token needs the
  `X-Kronn-Local-Proof` header read from the data directory's `local-proof` file.
  `KRONN_ALLOW_INSECURE_LAN` does not waive any of it. In-process TLS is not
  shipped (`TD-20260314-no-tls`, reduced) (KT-1596).
- rusqlite 0.41 bundles libsqlite3-sys 0.39, past the vulnerable SQLite of
  RUSTSEC-2026-0459 (KT-1620).
- The copy of a generated asset into a run's artifacts directory is written
  through the directory's file descriptor, so a link an Exec step planted at
  the asset's name is replaced, never written through. A press of a step's
  Test button is its own scope for the media guard, never shared across
  workflows or projects (KT-1605, #502).
- A project file used as a reference is read through directory fds: a link on its
  path is refused, a FIFO cannot block the open, and it must be a picture by its
  first bytes, not by its extension (KT-1605, #502).
- Every copy of `config.toml` (migration backup, snapshots, the set-aside of an
  unreadable config, a retired key) is encrypted with the instance key, clear
  copies left by earlier versions are encrypted at the next start, and the
  set-aside never follows a link or replaces an existing file (KT-1528).
- Writes guarded by `fs_guard` (docs migration, templates, audits, skills,
  worktrees) resolve through directory file descriptors with `O_NOFOLLOW`, so a
  parent folder swapped for a link after the check never lets a write leave
  the project; Windows keeps the check-then-write by path (KT-1595).
- An exported Artifact no longer carries its data. Each dataset keeps its
  name, kind, schema and limits, without its snapshot or its time-series
  points, so sharing the file shares the page, not what it published (API
  answers, names, links), nor when it last published. The export does not
  load those values either. A file exported before keeps importing with its
  values, and importing it again reuses the pages it already created.
  Project repository resources are unchanged (#273, #274).

- **KT-1745 — Git on a worker's worktree is pinned to the registered repository and runs nothing the worker wrote.** Every git command Kronn runs on a worker's worktree uses `--git-dir` and `--work-tree` of the repository git registered for that worktree, never the worktree's own `.git` pointer; the pointer is verified before each command and a tampered one fails with `WorktreeTampered`. Git runs with hooks, `fsmonitor` and commit signing off and no external diff or textconv. Submodules never run a worker program, a nested `.git` configuration is vetted by asking git to list its keys, and a registered nested worktree is its own pinned lane. A deny-by-default test fails when a plain git spawn appears outside the lane builder. On Windows, git commands on a worker worktree no longer fail on the `\\?\` path prefix. The test harness marks its own binaries so the guards that stop a test writing into the real data directory (config with its encryption secret, profiles, skills) still fire when Cargo builds test binaries under `build/<pkg>/<hash>/out/`.
- **KT-1753 — The git guard also refuses whole-tree restore, clean and forced branch in the main checkout; environment failures are classified for any project.** In a repository's main checkout a worker's `git restore` of the whole tree (`.`, `./`, `:/`, `:/*`, `:(top)` and the other spellings, including exclude-only pathspecs), `git clean` unless it is a dry run, and a forced `git branch` (`-f`, `--force`, `-D`, forced rename or copy) are refused unless the human confirmed. The brief's capability section names only the project's own toolchains and the lane's ports, and a Codex brief carries no merge section. The environment-failure classifier recognises exit 127, a tool missing behind `make`, sandbox EPERM, offline DNS and a compose service down, and a real red test stays the worker's.
- **KT-1796 — The possible-secrets audit of a workflow step judges whole shared stretches and reads documents in any encoding.** What a changed document shares with a sensitive file blocks when the longest shared stretch (32 characters in a row, across one place or several) reads as a value (a digit with a letter, or letters of changing case), not a rule, a variable name or a plain path; JSON `\uXXXX` escapes are undone. No document is set aside as binary: a legacy-encoding, UTF-16 or terminal-capture document is read, and one full of control bytes is still searched for known secrets. A document that cannot be read whole fails the step after the others are recorded, and records adopted from a sub-workflow's child runs carry the full child run id and survive a deleted child run.

### Internal

- KT-1729: SettingsPage and DiscussionsPage test mocks gain the KT-1693 fallback calls (`getAgentFallback`, `getModelTiers`, `modelCatalogApi`).
- KT-1733: non-component exports moved out of component files (react-refresh lint).
- KT-1738: the SettingsPage run-retention test shares one pending `getServerConfig` promise.
- KT-1744: the package is no longer its own dev-dependency, so `cargo test --lib` compiles the kronn lib once; the lib-test build without default features works again; the real-agent guard is armed by a call.
- KT-1755: a nested sub-workflow run no longer pays the Agent arm's and the sub-workflow executor's whole stack frame (the Agent arm is boxed); a guard test runs the root and three nested sub-workflows on the production worker stack.
- KT-1756: the cancelled-run worktree test waits on a marker instead of a bounded poll and a sleep.
- KT-1761: `generated.ts` is assembled deterministically from a clean-dir typegen, with a `--check` gate.

## [0.15.2] - 2026-11-08

### Added

- Trust levels: say "I trust my agents here" at the scope you choose, with the
  risks spelled out, instead of approving every step. Three levels (Standard,
  Trusted, Full access) set for the instance (Settings › Trust levels), a
  workflow or a room; the narrowest explicit setting wins. Under Trusted, an
  agent-written Quick Exec or workflow Exec step that passes values to a CLI
  is active at once, a room's request to read or plan in another of your
  projects is granted, and integration validations may reach Docker; Full
  access also runs validations without the sandbox. Choosing a level opens a
  risk panel listing exactly what changes and needs an explicit
  confirmation; an active level shows a badge on the room, the workflow and
  the settings, revocable in one click, and every approval it grants is
  journalled ("granted by trust level X"). Everything a level approves runs
  under an OS sandbox (macOS Seatbelt, Linux bubblewrap) that hides Kronn's
  own data (database, encryption key, recovery key, configuration, backups)
  from those commands and leaves the network, the API port and the rest of
  your machine open, as in your terminal; a host with no sandbox refuses Trusted and Full
  access with the reason. Raising a level needs a code from an authenticator
  app (TOTP, any app; ten single-use recovery codes; enrolled in Settings ›
  Security), so a command an agent approved cannot raise its own level, even
  from this machine; lowering never needs it. Lowering a level takes back
  the approvals it granted and the journal lists them. The risk panel says
  what stays reachable (project databases, the network, Docker, other
  repositories, the credentials of other tools) and what stays closed. The
  journal keeps 10 000 rows or 180 days. No level lets an agent change a trust
  setting, skip a delete confirmation, or lends its trust to a P2P peer, and a
  room that edits a workflow never takes that workflow's level. Elevation
  cards keep refuse / this conversation / this project and now point to the
  global setting. Code write on other projects and host access for agents are
  in the policy table for Full
  access; their gates ship with their own tickets (KT-1492, builds on
  KT-1490, KT-1474, KT-1433).
- The Page header shows the HTML weight: green up to 1 MB, orange up to 4 MB,
  red above, with advice on how to optimize. The Pages list badges heavy Pages,
  and a heavy write returns a notice the agent receives as `kronn_notice`
  (#252).
- The review-round limit is configurable and reaches every launch path (KT-1345).
  Settings > Workers sets the default (5 out of the box, or Unlimited with a
  token-burn warning), readable over `GET /api/config/workers` and, for MCP
  principals, as `default_max_review_rounds` in `task_exec_prepare`. The
  campaign dialog is pre-filled with it, single-task MCP launches take an
  optional `max_review_rounds` (integer or `"unlimited"`; before, they were
  stuck on 3), and workflow-delegated subtasks use it when the step sets none.
  An unknown MCP argument is now refused instead of silently ignored, and an
  existing execution's limit is raised with
  `task_exec_reassign({extend_review_rounds})` (or the execution card's
  « Extend rounds »), which also re-offers the findings of an execution the
  limit had escalated. With unlimited rounds the campaign's `token_budget`
  stays authoritative: once its consumed tokens reach it, a `request_changes`
  escalates with `token_budget_exhausted` instead of scheduling another
  correction, a worker reassignment is refused, and an extension re-offers
  nothing. See `docs/operations/worker-review-rounds.md`.
- A room can be granted `code` on another registered project, where Claude
  Code edits that project's checkout like its own (KT-1491, #411). The levels
  are now `read`, `plan` (what `write` always was: Kronn's planning tools,
  never the files) and `code`; a stored `write` is read as `plan` (migration
  285). A `code` grant never opens credentials or anything that runs later:
  secrets stay closed at every level, `.git`, the hooks path, `.claude`,
  `.envrc` and agent configs are denied, and a checkout that holds the Kronn
  data directory is refused. `code` is enforced for Claude Code only, and
  full-access agents are told so. Granting it needs the strong confirmation
  when enrolled; revoking it, or lowering the trust level, stops the room's
  running turn.
- Kronn checks the live database schema against its migrations at boot
  (KT-1483). A missing table, index or trigger is recreated (empty), a missing
  column is added back when SQLite allows it, and the rest is logged and
  listed under `schema` in `GET /api/health` (`ok`, `repaired` or
  `degraded`). See `docs/gotchas/schema-drift-boot-check.md`.
- The prompt limit follows the target model's context window instead of a
  fixed 100 KB, under a configurable ceiling (`server.max_prompt_bytes`,
  4 MB by default), on create, send and revise. The refusal names the limit
  and the model and suggests attaching a file or a larger-context model
  (KT-1529).
- Discussion and Artifact pages share one full-height side panel with a
  vertical rail (KT-1532). Their headers share one shell: ids back next to
  the title, a primary action and « Détails » pair, the Artifact details as a
  side-panel tab, Sync in the Invite slot and a live « Sync the N workflows »
  count (KT-1530, KT-1344). The discussion panel has a single close button
  and waits instead of opening under the mobile sidebar.
- The Automation list has a « Désactivés » filter, exclusive with « Actifs »
  (KT-1264).

### Changed

- An agent can now save a Quick Exec or an Exec line that passes run values to
  a program Kronn does not model (`fastly purge --key {{surrogate_key}}`): it
  is stored inactive, the save response says a human activates it, and the
  agent carries on instead of stopping. The run keeps refusing it until then.
  Shells, paths, wrappers and interpolation inside inline code are still
  refused at save. A human activates it with one click on the room's card, in
  « À valider », on a Page or discussion action, or on the workflow's
  readiness list; the notice shows the exact line and sends exactly that line,
  so a line an agent rewrote in between is refused and shown again; each argument is shown quoted, so two different argument lists never read alike; the activation checks and writes the line in one atomic step and never overwrites a concurrent edit. « Refuser »
  is kept server-side (migration 277). Activation and refusal are the human's
  only: a bridge token, or a request carrying the MCP bridge's `X-Kronn-Agent`
  marker (a CLI launched from the host, whose room is restored before its first save after a reconnect), cannot do either, and that marker now
  also keeps the other human-only routes and the Quick API access policy from
  treating such a CLI as a person (KT-1490).
- Live Pages no longer refuse HTML above 1 MB. A Page may weigh what its
  author wants; a 24 MiB safety guard only stops a runaway writer, and create,
  update and import apply the same rule. Artifact bundles go from 16 to
  64 MiB and the bridge buffer of Kronn-launched agents from 32 to 64 MiB, so
  a Page at the guard still exports, imports and reaches agents. The MCP
  bridge keeps its 8 MiB request limit, so an MCP agent writes a Page of up
  to about 8 MiB in one call (#252).
- Above 4 MiB, the HTML editor and the revision diff show plain text instead
  of highlighting every line on each keystroke (#252).
- A Page's revision history no longer carries every revision's HTML; the
  revision you compare is loaded alone (#252).
- The backend container accepts any host user or group id from 1 to
  4294967294 (it used to fall back to 1000 above nine digits).
- The backend container starts as root only to give its `kronn` user your
  `KRONN_HOST_UID` and `KRONN_HOST_GID` and to hand its volumes to that user,
  then runs the backend and every agent as that user, never as root. The image
  is built once for everyone instead of once per user. `docker compose exec`
  into the backend now needs `-u kronn` to get the same user as the agents.
- A bare `docker compose exec backend ...` now opens a root shell (root's home,
  root-owned files): use `docker compose exec -u kronn backend ...` to act as
  Kronn.
- `make start` on a checkout runs the published image of `VERSION`, not your
  local edits: use `make start-build` to run local code.
- CI: the macOS portability leg runs on pull requests only when the tested
  modules change, and on every push to main, with a 150-minute limit
  (KT-1535, KT-1533). Every `backend/scripts/ci/test_*.py` must be wired in a
  workflow, and the MCP catalogue census test now runs (KT-1180, #286).

### Fixed

- A cut Exec stdout no longer reaches an agent silently (KT-1570). Past its
  limit, a workflow Exec step's stdout ends with
  `[TRUNCATED: kept X KB of Y KB — full output: <path>]`, the step summary
  carries a warning, and the whole stdout (scrubbed, up to 8 MiB) is kept in
  the run's artifacts directory as `{{steps.<exec>.data.stdout_file}}`.
  Collectors, Quick Exec runs and stderr keep the old suffix and write no file.
- Agents can read run artifacts again (KT-1585). The run artifacts directory
  lived in the data directory, which the vault protection (KT-1495) hides from
  every agent, so no step could open a screenshot or report it was given. It
  now lives under `KRONN_RUN_ARTIFACTS_DIR` or the platform cache directory, in
  a `kronn-run-artifacts/<key>` directory of Kronn's own; a base inside or
  containing the data directory is refused. Docker uses a new
  `kronn-run-artifacts` volume. Existing live run directories are moved at
  startup, dead ones deleted. Per-run confinement follows (KT-1587, below).
- An agent step reads its own run's artifacts and no other run's (KT-1587). The
  run artifacts root is closed to every native agent launch (Seatbelt deny, a
  bubblewrap tmpfs, Claude `denyRead` and the Read/Edit/Write rules) and the run
  directory the step was granted is opened again, read-only (a later Seatbelt
  rule, a read-only bind, Claude `allowRead`, literal Read denies on the other
  runs). The grant is the typed `read_only_dirs` Kronn built for the step, never
  parsed back out of the launch arguments (a prompt or an issue body that spells
  `--add-dir <other run>` grants nothing), and a granted directory must be a
  direct, non-link, lowercase-UUID child of the root, vetted as given (before
  any `canonicalize`): one that fails reaches no `--add-dir` or read entry. The
  default adapted ACP route (Claude and Codex) carries the grant to its spawn.
  A launch with no grant reads no run's artifacts, and a Claude launch with more
  run directories than its rules can name gets none either, `--add-dir`
  included. Follows the vault protection setting:
  off, or no sandbox on the host, leaves the root open.
- A task worker can edit its project's own `.cargo/audit.toml` and
  `.cargo/config.toml`, and a refused tool call is no longer silent (KT-1541).
  Claude Code's built-in sensitive-directory check asks on any path under
  `.cargo`, even in `acceptEdits`, and a `--print` worker cannot answer: the
  Edit came back refused with no reason. The worker's settings now answer that
  one ask, for the worktree's own `.cargo` only, through a script that refuses
  any path going through a symlink or leaving the worktree (the Kronn data
  directory stays denied). A refused tool call is written into the task
  worker's transcript with its reason, the "worker ended without a delivery"
  notice repeats the last refusals of the current attempt, and so does the
  delivery summary of a worker that delivers anyway. See `docs/gotchas/claude-code-sensitive-directories.md`.
- A quota refusal no longer sticks to an execution after the reset, and no longer
  sends it to another provider behind the user's back (KT-1564, regression of
  KT-838 / KT-593). A refusal that announced its reset expires at that instant:
  the watchdog hands the execution back to the same provider, tier, model and
  profile and the escalation closes, unless its campaign is paused or a person
  moved it first. Falling back to another provider is now its own explicit
  opt-in (`quota_fallback` on the campaign, a toggle in the launch dialog;
  `quota_fallback_agents` on `task_exec_launch`), keeps the execution's tier,
  returns to the original worker after the reset even when the fallback
  provider resets first, and shows in the review card and the delivery report.
  **Migration 286 turns off the fallback that campaigns used to get implicitly
  from `allowed_agents`**: re-enable it per campaign with `quota_fallback`.
- One request no longer starts a cascade of media generations, and Stop is
  final (KT-1481). Every agent generation is tied to the human message at the
  base of its wake chain: a result or failure notification now says it is a
  notification, not a new request; after a failed, timed-out or cancelled job
  nothing more is generated for that request (no retry, no other provider, no
  dropped references — KT-1420); a request may start at most six jobs; and a
  notification only leads to a new generation that builds on its result. Stop
  disarms the callbacks of running generations in the database, so a late
  result cannot wake the stopped agent, restart included. A new human message
  is a new request with a fresh allowance.
- A task is no longer marked `done` when its delivery is integrated into a
  campaign or feature branch that has not reached the default branch yet
  (KT-1519). It stays `in_progress`, integrated and awaiting the merge; the
  planning page, the board and the discussion plan say « Intégrée dans
  <branche> — en attente de fusion ». The next task of the campaign still
  launches on top of it, and a campaign whose tasks are all integrated
  completes. The task closes when the default branch holds the integrated commit
  (local or `origin/<default>`, which the sweep fetches first), when GitHub
  reports the pull request that merged its branch, or its own `github-N` issue
  closed (a squash merge never makes the commit reachable; an issue or pull
  request the task merely links proves nothing), or when a human closes it;
  Kronn checks at boot, after each integration into the default branch and every
  five minutes (migration 283). The Planning list, the project Tasks panel and
  the discussion monitor show the wait too: the plan counters have an
  `awaiting_merge` bucket apart from `in_progress` and `done`.
- The dark-theme contrast scan no longer fails on `:root`, the name axe gives
  a node it could not address once the page re-rendered it; the Settings route
  left one such node behind on any dark theme, one run in two.
- The boot screen's fade-out tolerates a torn-down document, so a settle
  timer that outlives its test no longer throws `document is not defined`.
- Every release tag now publishes the backend and frontend Docker images
  (`ghcr.io/docroms/kronn-backend` and `kronn-frontend`, linux/amd64 and
  linux/arm64, built on native runners). From the release that ships this
  change (0.15.2), `make start` and `./kronn start` pull the image of the
  checked-out version and start it: they no longer compile the backend on your
  machine. A checkout of 0.15.1 or earlier keeps its old `make start`, which
  compiles; republishing the 0.15.1 images does not change that, so a machine
  under ~20 GB should use the desktop installer until 0.15.2. Before, a Docker install built the
  715 000-line backend crate locally, which needs about 19 GB of memory, so a
  machine with less (for example WSL with 5.8 GB) ended with `rustc` killed
  after minutes of work (KT-1468).
- `make start-build` (or `KRONN_BUILD_FROM_SOURCE=1`) builds from source; an
  image that cannot be pulled and is not on the machine yet (a `VERSION` with no
  published image, e.g. right after `make bump`) falls back to it. A checkout of
  `main` keeps the last release's `VERSION`, so `make start` runs that release's
  published image, not the local code. An image that cannot be pulled but is already
  local (an offline restart) is started as it is, without building.
  `KRONN_IMAGE_TAG` picks another published tag; quotes around it in `.env` are
  ignored and `${VAR}` references in it (`KRONN_IMAGE_TAG=${RELEASE_TAG}`) are
  resolved as Compose does, instead of being passed on literally.
- Before any source build, Kronn reads the memory Docker can use (plus
  swap). Below 20 GB, the need of the default build (19 GB peak), it stops at
  once and names the alternatives: the published image, the desktop installer
  for your platform, a bigger machine. The message carries the measured numbers
  (19 GB peak; 10.4 GB and 12 minutes with one codegen thread).
  `KRONN_FORCE_BUILD=1` builds anyway.
- The `latest` image tag follows the highest stable release only: republishing
  an older release from the workflow no longer moves it backwards. It is moved
  by its own job, one run at a time per image (a queue, nothing is cancelled
  mid-write), which points `latest` at the highest published stable release at
  that moment: runs that overlap in any order end with `latest` on the newest.
  A registry or `git ls-remote` error in that job fails the run (after a short
  retry), whichever release is the highest, instead of a green run that leaves
  `latest` unchanged; only a registry that confirms the highest release is not
  published yet ("not found", "manifest unknown") leaves `latest` alone.
- An empty `KRONN_IMAGE_TAG` in the environment wins over `.env` and means the
  `VERSION` default, exactly like Compose; only an unset one reads the file.
- A project's task count was three different numbers: the Planning sidebar,
  the project's Tasks tab and `task_list` each counted their own way. They now
  share one definition: archived tasks are out unless asked for, a subtask is
  a task, a multi-project task counts in each of its projects, and a task
  belongs to a project through a direct link or a linked discussion. The
  sidebar shows the backend's counts and lists every page, so a group lists
  the rows its count announces; "General" counts exactly the tasks with no
  project at all. The list stops after 5,000 tasks and says so. The
  per-project and General counts come with the first page of `task_list` only
  and are left out after a cursor, so an agent never reads an uncomputed 0 as
  "no task without a project". A search in the sidebar lists exactly the tasks
  the backend counted, including those matched only by their description
  (KT-1351, #237).
- Opening an audit validation from the project page (audit timeline,
  tech-debt validation or disputes link, docs check panel, a partial audit
  that re-verified unchanged sections) opens that discussion again, instead
  of the last discussion viewed, which could belong to another project
  (#421).
- A foreach child refused for quota waits and resumes through its parent
  instead of failing its item (KT-1556): 19 to 31 of 40 PR reviews were lost
  this way. The parent run goes to `WaitingQuota`, reclaims the same child at
  the refused step, and does not replay items that already failed in the same
  sweep (no duplicate PR comments). Claude's short "limit · resets …" wordings
  are classified as quota; "Context limit: reset the conversation" is not. The
  run page no longer offers Resume on a sub-workflow child.
- A single sub-workflow child refused for quota, at any depth, waits through
  its parent instead of failing it (KT-1119). The parent goes to
  `WaitingQuota` with the wait it mirrored, and its resume reclaims the same
  child at the refused step: neither the parent's nor the child's earlier steps
  are replayed. A foreach under a single sub-workflow waits through the whole
  chain. A batch step whose children were all refused for quota waits too and
  re-runs at the reset; a batch with at least one success keeps its partial
  verdict. Cancellation never wakes the chain, a child cancelled on its own ends
  the parent's wait with a clear failure, and the parent follows its child
  across repeated refusals instead of starting another.
- A quota pause no longer spends a run's Timeout guard, which now measures
  active runner time (persisted, so a restart keeps it). A reset announced past
  the old deadline schedules a wake like any other instead of leaving the run
  in `WaitingQuota` for good; runs parked that way by the old engine wake from
  a reset less than a day old (KT-1562, KT-1563).
- A quota fallback chain remembers every provider that refused, so two
  refusals without a reset escalate instead of bouncing (KT-1564).
- An undelivered worker parks as a pending resume and a woken worker adopts it
  (KT-1540).
- A burst of peer wake-ups starts one room-agent turn instead of one turn per
  message, which produced near-identical replies a minute apart (KT-1539).
- A room's native agent can follow, review, stop, resume and reassign the
  execution it launched; before, only a joined CLI session could (#241).
- An MCP join moves the session link only after its binding is saved
  (KT-1566).
- An HTTP agent past a tool's per-turn ceiling stops after a few refusals:
  within one response, refusals past 8 are dropped and the model is told how
  many; refusal-only rounds lead to a synthesis, then a hard stop; the room
  gets at most two trace lines per tool and round plus a summary (KT-1545).
- Tool calls some OpenAI-compatible models write as `###Call:name{...}###`
  text are stripped from HTTP chat replies, and a first turn made only of them
  is retried once (KT-1543, #472).
- A 401 on a cached OAuth2 or token-exchange bearer clears the entry, mints
  once more and retries once, instead of failing until the guessed hour runs
  out (KT-1067, #282).
- The Copilot host sync keeps every hand-written MCP entry, like Codex, and
  the user's Copilot or Codex config is copied to `.kronn-backup.1` before
  Kronn's first write (KT-1036, #278).
- In Docker, network exposure follows `KRONN_BIND`: Settings shows a note
  naming it instead of a switch that changed nothing and asked for a restart,
  and the route refuses with the same pointer (KT-1066, #281).
- An unknown value or key in `config.toml` no longer resets every setting
  (KT-1513). A credential this build cannot represent is never dropped: once
  the encrypted store holds the credentials it is kept in
  `config.toml.preserved.enc` (`0600`). See `docs/operations/key-management.md`.
- The "Add a project" bootstrap form lets the user pick the agent and
  reasoning tier instead of silently running the first audit-capable agent;
  the endpoint refuses with a 422 an agent the form would not offer
  (KT-1591).
- A Kronn write in flight no longer sends re-read docs back to the
  revalidation plan (KT-1590).
- Docs edited outside Kronn on a validated project are flagged on step 4,
  which offers to approve them as they are (human only, refused while a
  citation is broken) or to fix the broken citations first (KT-1489, #406).
- Audit card errors name the refused TD id and, when the central
  `inconsistencies-tech-debt.md` exists but cannot be read, its real cause
  (#258).
- Commits reachable from `origin/HEAD` are no longer checked as the worker's
  identity trailers at delivery (KT-1498).
- An external API base keeps a host named `v1` while `/v1` normalization
  stays pinned (KT-668).
- The CI verdict no longer goes red while it waits: earlier gate check runs
  on the same head are marked "Superseded", a CI run that starts after the
  verdict is accepted (KT-1230, #288), and a verdict that outlives its
  upstream run stays pending and is re-armed when CI completes, instead of
  cancelling itself red (KT-1586).
- Flaky tests fixed at the root: browser storage cleared after each frontend
  test (KT-1057), a simulated restart that erased a parallel test's warm-up
  claim (KT-1565), a disk-report check tripped by a temp dir name (KT-1567),
  the anti-hallucination mode changed only through a locked, restoring
  override (KT-1569), the OllamaCard registry re-check (KT-1588) and new-tab
  detection in the routing e2e test (KT-1589).

### Security

- Settings › Security and system tells its three security mechanisms apart
  (KT-1534). The authenticator has its own card (`#settings-authenticator`,
  between the recovery phrase and the trust levels) with numbered enrolment
  steps; it names the real `human-admin-secret` path from the server (macOS
  `~/Library/Application Support/com.kronn.kronn/`, Docker `KRONN_DATA_DIR`)
  instead of a Linux path given for every platform, says when agents can read
  that file too, and how to get a new secret (`recover-admin-secret`). The
  network access token card follows the server (`auth_token_set` on
  `GET /api/config/network-exposure`) instead of this browser's stored copy:
  after turning on network exposure it no longer says « désactivé » and offers
  to create a token that would replace the one peers use. The risk panel puts
  the missing authenticator first, links to its card and shows no
  acknowledgement until one is set up; « coffre Kronn » becomes « dossier de
  données de Kronn ». Once an authenticator is enrolled, the admin secret alone
  no longer mints a publication grant, rotates the admin secret or rotates
  another grant's secret: those routes ask for the strong confirmation too (a
  holder renewing its own grant does not; before an enrolment nothing changes;
  the `recover-admin-secret` recovery is untouched). The admin-secret hints
  (first enrolment and replacement) say Kronn generated the secret (at first
  start, or at the last recovery or rotation) and that it proves the machine
  owner; once an authenticator is enrolled, enrolling or revoking a credential,
  rotating a secret with it and replacing the authenticator also need its code
  (listing does not). The claim about who reads the file is scoped to what the
  sandbox covers: agents Kronn launches lose the data folder while its
  protection is on, a CLI you run yourself can read it, so enrol before handing
  it tasks.
- A safe plugin export no longer leaks a secret held in the plugin definition
  (KT-1040). Without values the bundle replaced only environment values and
  copied the definition whole: a token in a URL (query, path, user info, host),
  a literal header, stdio arguments, a description, a TokenExchange body or
  endpoint left in clear. The export is now an allow-list: names and env-key
  names with no token-shaped word, `${ENV.…}` references, URL origins with a
  clean host, plain endpoint paths and catalogue values stay; every other value,
  the config label and env-key names included, becomes a named placeholder
  `${ENV.KRONN_EXPORT_<FIELD>}` that the import review lists and asks for, and
  that the import puts back with its JSON type (one left empty is named in a
  warning and by the plugin's first call). Kronn's own plugin ids are kept when
  the name they derive from is, and any other id gets a fresh one shared by the
  configs of that server; a catalogue plugin round-trips with no placeholder.
  The per-plugin export masks the same way, and its file import accepts the
  placeholders and names those left; the export with values is unchanged. Hosts
  and plain lowercase paths are only shape-checked, and so are name-like values
  (names, labels, header names, scopes, the JSONPath, env-key and reference
  keys, body keys, plain-slug ids): an all-letter word up to 20 characters and a
  letter-digit word up to 8 (`OAuth2`, `GPT4`) outside a segmented run like
  `4B7D-9F1C` are kept, so keep secrets out of them or use `${ENV.KEY}`.
- Agent processes Kronn launches lose the Kronn data directory to the OS
  sandbox (Seatbelt, bubblewrap); the API port and the network stay open, and
  `recovery.key` joins the secret names (KT-1495).
- Once an authenticator is enrolled, secret and destructive routes (vault
  reset, import, token regeneration, recovery passphrase change, sensitive
  deletions) require the strong confirmation, through one gate for every
  caller. The recovery routes stay open (KT-1496).
- A bridge-token GET with a non-JSON body is refused with 415; an empty GET
  is still accepted (KT-1068). A test keeps `Own` bridge routes on discussion
  targets only (KT-1069, #283).
- `minimatch` 11.0.3 for GHSA-g3hv-75wg-m249 (ReDoS through eslint).
- The security scan is green again (KT-1533). `calamine` moves to 0.37, so `zip`
  8.6 leaves both lockfiles and RUSTSEC-2026-0429 no longer applies to the
  spreadsheet reader. The only remaining `zip` < 9 is the build-time copy
  `utoipa-swagger-ui` 9 uses to unpack its own bundled Swagger UI. The advisory is
  ignored for that path with a dated rationale in `backend/.cargo/audit.toml`, and
  moving to `utoipa` 6 is tracked separately. `calamine` then moves to 0.38
  for RUSTSEC-2026-0436: 0.37 panics or allocates without bound on a malformed
  CFB/OLE2 file (a legacy `.xls`), and Kronn reads untrusted spreadsheets in
  context files.
- A « Décision (IA) » workflow step (KT-1367). It asks the decision model set
  on the Ollama card typed questions (yes/no, choice, score) about a previous
  output, in one local call of under a second, and branches the run through
  the existing conditions: each answer becomes a signal such as `ship_yes` or
  `route_economy`, and an answer the model is not sure of emits
  `low_confidence` instead, to hand to a stronger agent or a Gate. No agent
  tokens. The step stays greyed out, and a workflow using it is refused at
  launch, while no decision model is configured. Default confidence thresholds
  come from a measured bench (docs/research/decision-step-bench-2026-10-21.md).

## [0.15.1] - 2026-10-22

### Added

- Custom skills keep a version history, like Quick Prompts. Every change
  is saved as a full copy of the skill; a save that changes nothing adds
  no version, and a skill written before this release gets its current
  state as v1 at its next save. The skill page has a 🕒 history button:
  the timeline of versions, a line diff with the previous version, and a
  restore that asks first and records the restored content as a new
  version, so nothing is lost. Agents can read the history (`skill_get`
  lists the versions, `custom-x@N` reads one) but never restore a version.
  Built-in skills have no history (KT-1434).
- Agents can create and edit custom skills, CLI agents (MCP bridge) and
  HTTP/local agents alike, with the rules of Quick Prompts: `skill_create`
  saves a skill in the room's or workflow's project, `skill_update` changes
  a skill of a project in reach, never a builtin one. Each change is a new
  version, so a step pinned to `custom-x@N` keeps what it was validated on,
  while an enabled workflow loading the bare skill is disabled by an agent's
  edit until a human enables it again. A human tries the new version on real
  runs from the workflow's shadow settings. An agent never sets a skill's
  `allowed_tools`; restoring a version and deleting a skill stay human.
- Agents know and can read what these versions and shadow runs need. CLI
  agents (MCP bridge) and HTTP/local agents get the same tools and the same
  guidance: `skill_get` lists a custom skill's versions and reads one with
  `custom-x@N`, `qp_get` lists a Quick Prompt's versions and reads one with
  `version`, `workflow_get` shows the shadow config. Both are read only and
  scoped like the object itself: a project's skill or Quick Prompt, and its
  versions, stay in that project. The step schema and the workflow guide's
  new « Versions and shadow runs » section explain `external_effect` (mark
  every step that acts outside Kronn), `{{run.variant}}` (keep the two runs'
  branches and paths apart), `{{refs.<name>}}` / `KRONN_REF_<NAME>` and
  pins; configuring or promoting a shadow stays human-only, and the agent
  points the user to the workflow editor and the Page's Resources panel. HTTP
  agents can now also author a workflow's `refs`.
- A workflow step, a Quick Prompt or a discussion can load a precise version
  of a custom skill instead of the latest: `custom-x@3` loads version 3, and
  later edits of the skill no longer change what that step runs. The skill
  pickers of the workflow editor and of the Quick Prompt form show, for each
  custom skill picked, « latest version » or a version to pin. A version
  that does not exist is refused at save, never silently replaced by the
  latest (KT-1447).
- An Agent step can also pin the version of its Quick Prompt (« Quick Prompt
  version » under the Quick Prompt picker). Left unset, the step loads the
  latest version, as before; pinned, an edit of the Quick Prompt reaches
  the step only when someone picks the new version. A repository Quick
  Prompt's pinned content is checked against its approval too, and an
  imported workflow drops the pin, since its Quick Prompt comes without
  history.
- Shadow runs: a workflow can start, alongside each normal run, a shadow run
  on the same inputs that loads other versions of its skills and Quick
  Prompts. Steps marked « acts outside Kronn » (posting, sending, writing
  elsewhere) and Gates are skipped in the shadow run, so nothing happens
  twice; it never counts against the concurrency limit, never pages on
  failure, and its sub-runs are shadow runs too. It works in its own git
  worktree, unless the workflow declares it never writes the checkout. Set
  it from the « Shadow » button of the workflow page or in the workflow
  editor (« Shadow runs »: on/off, the projects it covers, the version of each
  skill and Quick Prompt). The run list marks shadow runs, and a normal run
  shows its shadow side by side, step by step. Steps read the variant as
  `{{run.variant}}` (`normal` or `shadow`). Agents cannot set it (KT-1449).
- A Page shows the resources behind it: the Quick Prompts and skills its
  workflows use (those that publish to it, those its buttons launch, and
  their sub-workflows), with their latest version, their history, a link to
  edit them and, step by step, what the normal run and the shadow run load.
  « Promote » hands a version tested in shadow to the normal runs of that
  workflow: a skill in every step that loads it, a Quick Prompt pinned on
  the steps that load it. The Quick Prompt itself, which other workflows
  may use, is left as it is (KT-1450).
- Workflow and Page exports carry the custom skills their steps and Quick
  Prompts use: each skill's file, name, version and a content hash. On
  import, a skill identical to one already here is reused, a missing one is
  created, and a skill with the same name but other content is shown in the
  import preview, where you choose to create a copy (the default) or use the
  local skill. Built-in skills stay plain references. A skill neither here
  nor in the file is listed before the import and reported after it, never
  dropped silently. Older export files still import (KT-1446).
- Workflows can name the objects they use: a Page, workflow, Quick Prompt,
  Quick API, Quick Exec or skill gets a name in the editor's new "Named
  references" section, and steps write `{{refs.<name>}}` instead of pasting
  its id; Exec steps also get it as `KRONN_REF_<NAME>`. Saving checks the
  object exists and belongs to the workflow's project or to none. Exports
  carry the named objects and imports point each name at the imported copy;
  a file missing one of them is refused with the name it lacks (KT-1448).
- Local image and video generation through ComfyUI (KT-1381). Config ›
  Agents › Local gains a ComfyUI card next to Ollama: server state and
  version, the one-command install on macOS (`brew install --cask comfy`), and
  Image / Video pickers listing the installed models Kronn has a measured
  workflow for (FLUX.1 schnell, SDXL such as RealVisXL, Wan 2.1). Once a model
  is chosen, ComfyUI is offered wherever media is generated (new
  conversation, the Assets Creator) and in `agent_list` as `local:comfyui`,
  so agents generate on it through `media_generate`. Local generations cost
  nothing and never enter estimates; ComfyUI never appears as a chat agent.
  The card also downloads measured models (RealVisXL V5, FLUX.1 schnell, the
  Wan 2.1 1.3B pack) into ComfyUI's own model folders, with progress, cancel,
  resume and a disk-space check. Everything machine-dependent is a setting:
  the server address, the install folder (default `~/ComfyUI-Installs`), the
  workflow of a model Kronn cannot recognise on its own, and per-slot steps,
  guidance, sampler and scheduler. A stopped ComfyUI, a job it lost or one
  finished without a file fails at once with a sentence; a job that times out
  or is cancelled is cancelled on ComfyUI by its id, never by a global
  interrupt; downloads go only into the install folder of a ComfyUI on this
  machine, never through a link, and are checked against their SHA-256
  (macOS and Linux; Windows links to Hugging Face).
- A « hide orchestration messages » toggle beside « hide notes » in the
  discussion composer (KT-1330). What the orchestrator posts into a room
  (review requests, delivery summaries, terminal events, bounces, timeouts,
  worker-undelivered alerts) now carries a typed `kind: "orchestration"`
  (`messages.kind`; rows older than the column resolve it from their `orch-…` /
  `delivery-summary:…` id). Hiding folds each run of consecutive ones behind one
  expandable marker, persisted like « hide notes » (`kronn:showOrchestrationMessages`).
  A question card, a campaign gate waiting on a human, a message with an open
  action and a search hit are never folded. Display only: agents and the
  bridge/MCP read paths still get every message. Orchestration messages no
  longer raise the unread badge. See `docs/architecture/orchestration-message-kind.md`.
- Decision models are recognised (KT-1366). Kronn reads what Ollama's
  `/api/show` says each local model can do, so a decision model such as
  `clef-flash:9b` (which answers typed questions and cannot chat) is no longer
  offered as a chat or agent model, and a launch on it is refused before it
  reaches Ollama. The decision model is chosen like the tiers, with the same
  picker: a « 🧭 Décision » row on the Ollama card and a Decision slot next to
  image and video on an HTTP connection, each listing decision models only.
  A local Ollama image model (such as `x/flux2-klein:4b`), or any model
  whose declared capabilities do not include chat, is no longer offered as a
  chat model either. An OpenRouter connection lists its decision models (Perplexity Decider,
  Jev, Clef…), which OpenRouter returns only when asked for by output
  modality. The manual catalogue form offers the `decision` capability, and a pull that
  needs a newer Ollama says to update it instead of showing the raw error.
- The audit repairs more of what it used to fail on, and tells a human the rest
  (KT-1357, 18/10 audit matrix). Kronn splits a list of lines of one file
  (`deploy.yml:210,214,218`) into one marker per line, moves the comment that
  trails a `path:line` out of the marker, and names an empty file in backticks
  instead of citing it; the retry feedback for step 8 names each unaddressed
  detector signal with the exact text to write (the flagged file's path, or its
  name with the flagged line), and when the attempts are spent Kronn appends an
  `## Unaddressed detector signals` section to the tech-debt index and sends a
  `warning` instead of failing the run. The partial refresh of the TD index now
  gives a malformed coverage matrix back to the agent, as the Full audit does
  (a Node service's revalidation lost step 8 to its first attempt), and a refresh of a
  section built from the whole source tree ends `unchanged`, with no agent, while
  that tree is the one its baseline recorded; the glossary joins them (its
  baseline now records the tree). An `unchanged` partial step is stored as done.
- The audit checks what its documents claim against the repository (KT-1387,
  KT-1388, KT-1370, KT-1389; v1/v2 A/B KT-1358). A `make` target or a
  `npm`/`yarn`/`pnpm`/`composer` script a document cites that no Makefile or
  manifest defines is sent back to the step that wrote it; the commit
  conventions are written from the observed history (`git log` pattern,
  prefixes, language) and detected tooling, and called enforced only when a
  GitHub Actions step under an established `bash`/`sh` shell or a dedicated
  commit-message action runs the checker (a local hook, another CI system, a
  Windows or matrix runner is « configured »); an unfilled commits template
  fails its step. Stack facts read from lockfiles and runtime files are given
  to the prompts, versions that contradict each other across documents are
  flagged, and a debt is not declared resolved without proof in the code. A
  citation marker no attempt could repair is demoted, after the last attempt,
  to a flagged backticked path. All of these are advice measured on 754 real
  audit documents (no false positive) and never fail a run: the partial
  refresh feeds them back per attempt like the Full audit, they are recorded
  as each step ends and survive a resume, and the audit timeline lists them
  next to the unverified references. Repository files are read through the
  project-rooted reader only, and a secret file is never cited by line.
- Testing a LiteLLM connection no longer calls a valid key rejected (KT-1412).
  With no tier models, the test walks the catalogue; a model the proxy refuses
  for this key (its allow-list or tag routing, answered 401/403 with a reason)
  is a verdict on that model, so the next one is tried and the result says
  "the key works, N listed models are not allowed for it". A refusal the
  proxy does not attribute to a model still reports the key as rejected.
- The audit no longer reports committed secrets as absent, and its documents
  agree on the tests and the CI (KT-1404; A/B KT-1358 round 3). The security,
  Docker, tech-debt and final-review steps are given Kronn's own scan of the
  tracked files: private keys (by name and PEM body), Slack / Teams / Discord
  webhook URLs, well-known vendor tokens and literal values assigned to
  token / secret / password names, listed by path and kind, never a value. A
  listed path is a finding to revoke and purge whatever the file is named, and
  « no secrets » is never written while one is listed. The project index, the
  testing and operations documents and the final review are given the tracked
  test files per runner, each CI workflow's events, each job's condition and
  the runtime version each job runs; a trigger or a gate is described only as
  the workflow states it (a label-gated CI never « runs on every PR », no
  purpose the repository does not write, « blocks merge » is a repository
  setting), and the final review makes every document agree with these facts.
  The stack facts also carry the application's version and the direct
  dependencies the lock file shows old (deprecated, abandoned, or an old major
  of a short list), which the Dependencies and tech-debt steps cite; a debt
  that rests on an absence (« no response caching ») must first look for the
  mechanism in the code. These are prevention only: no new check was added.
- Arbitration cards are never lost (KT-1401). A `kronn-question` whose label,
  question or context is too long is recorded with the text shortened at a word
  (the full text kept in its description or context); a card still invalid is
  shown as such with its reason and returned to its author in the
  `disc_append` result (`invalid_cards`). Answering the last pending card of a
  workflow step that has ended wakes the room's agent once with every answer;
  an earlier card says its answer will reach that agent.
- A finished task execution gives its disk back (KT-1397). Its managed
  checkout is removed once the execution is Done, Failed or Cancelled, nothing
  uses it and it has been idle for `server.disk_sweep_idle_hours` (by finish
  time and by the newest file written in it); the branch is kept and anything
  uncommitted is saved first as two patches (staged, then working tree) under
  the execution's evidence, so the exact state can be reapplied. A cancel with
  « remove if clean » still removes only a clean checkout; a dirty or preserved
  one waits for the sweep, which runs at start-up and every 30 minutes. Lane
  build dirs (`target/wt-*`) whose checkout is gone are reclaimed when durable
  lineage attributes them to a finished execution. A state over 256 MiB, with
  unmerged paths or written recently is kept, with the reason recorded.
- A Definition of Done edited during an execution is adopted (KT-1402): the
  execution re-reads it and the worker is told the new requirements, instead of
  every delivery being refused. A refused delivery is recorded and shown in
  `task_exec_status` (`last_delivery_refusal`) and in the escalation, and an
  accepted one clears it.
- One guide for building automations, read the same way by every agent
  (KT-1341). The built-in workflow architect is served section by section
  through `tool_manual({tool: "workflow-architect", section})` to CLI agents
  (MCP) and HTTP agents alike, and gains a « Reach » section: the workflow's
  own project, the workflow scope a human sets (Projects accessible, every
  project in red), why a step never inherits its room's grants, the parent
  task over several repositories, and the general resources. HTTP agents get
  `room_scope`. A refusal on another project now names the right way out for
  its caller: `room_scope` for a room's agent, the workflow's scope for a step,
  the principal for a worker (it used to name a `scope_request` tool that does
  not exist). A test fails when a tool exists for one audience only, in either
  direction, unless it is listed with its reason; the tools HTTP agents do not
  have yet are deferred to KT-1356. The MCP catalogue does not grow.

- A full audit no longer ends Interrupted on what the audit could not fix
  (KT-1353, audit matrix: a PHP site and a Node service). The documentary blockers the
  committed documents held before the run are reported
  (`documentary_preexisting`, `phase: final_gate`) and never charged to the
  founding step, even when a step rewrites the document around them (a
  re-verification appending to its history); the validation lets them through
  only while the document is unchanged since the run. They are stored on the
  run (`documentary_notes`), listed in the audit timeline and at the top of the
  validation prompt, with the replacements Kronn applied; the blame ledger follows a
  blocker through the rewording of its message, so a bare sheet citation written
  by step 8 stays step 8's when step 10 grows the sheet. Where the gate's own
  message carries the one replacement (a link relative to the document's folder,
  the presence form of a secret file or of a tech-debt sheet, the single
  did-you-mean path, a range one line past the end), Kronn applies it before the
  step is judged and logs it (`documentary_autofix`); ambiguous suggestions are
  never applied. A citation into a git-ignored path says so instead of
  "does not exist", and the step 8 prompt shows how a sheet is cited.

- A workflow's project scope can open every project (KT-1336): read, or
  planning write behind the same typed confirmation as a room, shown in red on
  the workflow page and the launch card, pinned to the validated revision and
  withdrawn on its own. The scope editor is redone: every project in one
  searchable view with a None / Read / Write picker, the projects already
  opened first, and one « Validate the scope » action. The editor is folded to
  one line by default (KT-1355): the title, the granted access as chips (or the
  red « Every project » badge, « No project access »), and a Details toggle that
  opens the full editor. It opens by itself when a human has something to do:
  a scope never validated, or suspended by an edit of the workflow.

- A merge no longer bounces on doc citation line anchors (KT-1321). The
  integration merge, and the merge a worker finishes through `task_exec_commit`,
  stop before the merge commit: a doc conflict that differs only by the line
  numbers of `[src: file: …]` markers is resolved to the target's text, then
  every citation to a changed file the merged tree left broken is re-anchored
  by mapping its lines from the side it was written against to the merged file
  (the `#symbol` must lie in the new range; the nearest occurrence to the
  mapped position, within 20 lines and with no tie, settles a changed range;
  otherwise the merge bounces on the doc). Only `docs/` and `backend/docs/`
  are touched, from the merged index: a doc to rewrite, or a cited file, with
  unstaged work makes the merge bounce instead of sweeping that work into the
  commit. Both land in the signed merge commit. Any other
  conflict still bounces. `make docs-reanchor` also runs where no
  target-branch merge-base exists (a worker worktree) and, during an unfinished
  merge, maps from both sides of the merge without a `BASE`.
- Kronn no longer fills the disk with per-lane build dirs (KT-1318). Every
  parallel task lane builds in its own `target/wt-<lane>` (5-30 GB) and nothing
  ever removed them: 195 of them took a 1.8 TB disk to 683 MB free. Now an
  orphan sweeper (boot, then every 30 minutes) removes the build dirs Kronn
  created, whose execution is finished, with no worktree, unwritten for
  `server.disk_sweep_idle_hours` (default 6, minimum 1: `0` is read as 1, never
  as "no idle check"); a dir Kronn did not create
  (no ownership marker) and an active lane are never touched. Below
  `server.disk_launch_min_free_gib` (default 30) a worker launch or a full
  audit sweeps first, then is refused with the reason, the execution parked
  `Blocked` and an alert in the principal room. **Settings → Disk**, the
  `GET /api/maintenance/disk` report and the `disk_usage` MCP tool show free
  space and Kronn's usage by kind and by task, with a Purge action that takes
  orphans only (a named entry needs a confirmation). The `disk_usage` MCP tool
  is read-only and scoped to the agent's project; the purge is a human action
  (the bridge token is refused on it). See
  `docs/operations/disk-usage.md`.

- « Revalider l'audit » now re-reads the docs whose sections are all
  unanchored (no citation, no repository path), once per change (KT-1292).
  Such a doc has no verdict, so nothing ever sent it to an agent. A review
  stamp in `citations.json` (the doc's hash and the digest of its owning
  step's sources) queues it for that step when it has none, or when the doc
  or the step's sources changed since. After the pass the doc is stamped
  whether or not the agent added an anchor: the plan is clean again and the
  pass does not come back. The panel shows « re-read on <date> » for each.
- A principal can approve a delivery with a DoD item carried to another ticket
  (KT-1291): `dod_verifications: [{dod_id, met: false, carried_to: "KT-1290",
  evidence}]`. The approve integrates through the normal path; the item is
  detached from the task and a `dod_carried` event names the carrier. The
  carrier must exist, be open, share a project with the task and state the
  requirement the worker was briefed with (the execution records its DoD
  sentences at launch, and a `task_update` records the items it removes), or
  the approve is refused with the cause; the detach runs in the review
  checkpoint's transaction. A manifest that references a DoD id removed or
  carried after the delivery is judged against the execution's launch-time DoD
  snapshot instead of being refused as an unknown id.
- A `#symbol` citation anchor that names a definition the cited range
  contains must open that range (KT-1074). When the range holds a definition
  of the symbol (`fn`, `def`, `class`, `struct`, `enum`, `const`,
  `interface`, `function`, `type`), that definition opens it: its doc comment
  and attributes, then up to 5 sibling lines (a constant and its comment),
  may sit above it. A range that holds no definition only has to name the
  symbol, so a call site or a usage still backs a claim about wiring. A
  range that starts a function early fails the docs check and the runtime
  verifier with `a definition anchor must start the range`, and
  `make docs-reanchor` proposes the range starting at the doc comment or
  attributes of the definition. 213 citations of `docs/` were repaired by
  reading their sentence (193 flagged by the rule, 15 moved by integrations, 5 more found by
  the review sample);
  the full check over every doc is green.
- Doc relevance in « Revalider l'audit » (KT-1168). Beyond citation
  fingerprints, Kronn judges every section of the AI docs against the code as
  it is now, deterministically and without a model: `anchors_intact`,
  `outdated` (a cited line changed or vanished), `no_longer_relevant` (every
  anchor is gone) or `unanchored` (no citation, no path: listed as
  unverifiable, never called true). A backticked path counts as gone only
  when it resolves nowhere (project root, the doc's folder, the tail of any
  project file; not generated or git-ignored), and examples, history lines,
  proposals, templates and changelog docs are not claims. The panel shows the
  counts, the evidence and a proposed correction per section, the agent pass
  receives them (unanchored sections as « check or anchor »), and the sources
  badge turns to « to re-verify » with the vanished paths counted apart from
  the broken citations. A vanished mention is accepted per section with
  « Vérifié, inchangé » only, and from the project card only the paths its
  stale block displayed; a validation or a revalidation carries that
  acceptance over and never adds to it. The history and example rules apply to
  the sentence holding the path, not to the whole line, and a proposal heading
  must be a proposal phrase (« Ideas », « Future work »), not a word inside a
  real title.
- A room can reach other projects, decided by a human (KT-1270). A room keeps
  its own project: its working directory, where what it creates lands, and the
  only project whose credentials and API configs it may use. In the room
  settings a human opens another project in read (its tasks, rooms, runs,
  pages) or in write (planning only: create and edit its tasks), or every
  project, the latter in write only after a typed confirmation sent with the
  scope the screen showed. An agent asks with the MCP tool `room_scope`; the
  request grants nothing until a human approves it, narrows it to read or
  declines it. The header always shows what the room reaches (a red badge for
  every project) and the requests waiting. Grants are re-read on every agent
  call, so a revoke applies at once; they never open another project's
  credentials, never run its workflows, never pass to worker rooms, and are
  kept as a journal with a `[kronn-scope: …]` line in the room for each change.
  Only the room's own agents reach its grants, never a workflow step or a
  worker posting in it. A workflow's runs reach other projects through a scope a
  human sets on the workflow page; any change to the workflow suspends it until
  validated again, and the launch card shows it. Design and refused attacks:
  `docs/design/discussion-project-scope.md`.

- AI documentation template and audit v2 gap audit (KT-819). The project
  facts of the briefing gain « Documentation externe » (Confluence, Notion,
  wiki, other; https addresses only, no credentials, at most 6), rendered in
  `docs/project.md`; a Confluence space is read back with one read-only GET
  through the project's Atlassian connection, and a space the connection
  cannot see is « not verified », never a mismatch. The audit seeds
  `gotchas/known-traps.md` (the briefing's traps), `people/team.md` (roles,
  names, contacts and the team answer) and `conventions/git-workflow.md`
  (the answered Git facts) from the briefing, and lists the existing
  documents moved to `legacy/` that read as conventions, gotchas or people in
  each folder's README; a generated file carries the briefing marker, is
  regenerated by each audit and is yours once you delete that line. The
  project index's Stack table has `In place`, `Latest stable` and `Support
  end` columns filled only from the dated version sources of the run
  (`not verified: no source` otherwise), and a non-blocking `stack_currency`
  diagnostic names the rows that lack their source and date. Kronn removes the
  legacy « FIRST-RUN TASK » bootstrap block from a docs entry file at boot,
  audited or not, without cutting what a person wrote around it.
- Tasks show which agents are on them (KT-154). A task carries one or more
  assignees, each an exact identity — the room's agent, a punctual agent or a
  joined CLI session — with an optional owner / reviewer role, so two Codex
  CLIs stay distinguishable. The discussion plan shows them as pastilles on
  each row (Focus and All views) and the worker of a running task execution
  appears there too, with its agent and tier, without any manual assignment.
  Assign and unassign from the plan row's quick menu or from the task sheet;
  agents use the new `task_assign` MCP tool (`unassign: true` removes), and moving a
  task to in_progress assigns the calling CLI as its owner when nobody is on
  it.
- The briefing records the team's rules and bans (KT-1193). « Règles et
  interdits » holds up to 20 one-line entries of at most 200 characters,
  each a rule (always) or a ban (never). A ban may carry a pattern Kronn
  checks: a dependency declared in `package.json`, `Cargo.toml` (dotted keys
  included), `composer.json`, `requirements*.txt` or `pyproject.toml` (PEP 621
  and Poetry), a module read from each language's import syntax (comments
  skipped; `lodash` matches `lodash/fp`, not `lodash.debounce`), or a file
  glob matched in linear time (at most three `*`/`**`). The entries go to a
  `## Project rules` section of `docs/briefing.md` with a machine copy, put
  back after the AI review, before `## Kronn options`; a briefing without
  rules keeps its earlier bytes. Kronn writes them into a generated section
  of the coding-rules doc (in the detected docs folder), restored after
  every audit step, so every agent of the project reads them; a section that
  lost its end marker is repaired without touching human lines. The briefing
  cannot be saved while an audit runs on the project (409). The steps
  that judge the code (tech debt and every `inconsistencies-*` step) get a
  short rules block: a violated ban or unmet rule is a TD with its
  `file:line` proof, and no fix may break a ban. Each ban with a pattern is
  checked by a read-only detector (`project-ban`, no symlink followed, size
  and count caps) whose hits join the step 8 signals and need a disposition.
- The briefing form reopens with the saved answers, and every project fact
  takes an optional note (KT-1196). `GET /api/projects/{id}/briefing/answers`
  reads `docs/briefing.md` (or the DB notes before the project has a docs
  folder) back into the six questions, the project facts, the existing
  documentation and the Kronn options; unknown or malformed parts are left
  empty, and a section the form does not know stays inside the last answer
  so a re-save keeps it. Saving again unchanged rewrites the same bytes.
  Each fact (tracker, project key, forge, repository, default branch, commit
  convention, sign-off, merge strategy, review, release cadence,
  environments, people) gets « Note (facultatif) », up to 300 characters,
  validated like the other briefing texts, stored in the machine copy (absent
  when empty, so older briefings stay byte-identical), rendered next to its
  fact in `## Project facts` and `docs/project.md`, given to the audit with
  the fact and put back after an AI review.
  An answer line that would read as structure (a heading, a machine copy, a
  Kronn option line) is saved behind a `\` and given back as typed, and the
  questions are read in order, so an answer can never split the briefing.
  A click that only focuses a field no longer skips the prefill; when the
  saved briefing arrives after a real change, the typed text is kept, only
  the empty sections are filled from it, and « Charger le briefing
  enregistré » loads the rest, so a save never wipes what was not changed.
  The rules and bans (KT-1193) reload into their editor too, following the
  same late-prefill rule, so re-saving a reopened briefing no longer drops
  them; `## Project rules` ends the last answer instead of being read into
  it, and the reopened form is refused (409) while an audit runs.
- The briefing asks about existing documentation and linked projects
  (KT-999). « Existing documentation? » lists the locations Kronn finds in
  the repository (`README*`, `docs/`, `doc/`, `wiki/`, ADR folders,
  `CONTRIBUTING*`, root `*.md`, OpenAPI/Swagger files, `apidoc/`; symlinks
  skipped), pre-checked, each with the date of its last commit (`git log -1`,
  literal pathspec, bounded and timed out). A path can be added by hand: it
  must be relative, without `..`, existing, and stay inside the repository
  once symlinks are resolved, otherwise the server answers 400. Each kept
  location gets a closed state (recent, old, obsolete, partial, reference), a
  one-line note and, at most one per kind, the source-of-truth mark (never on
  an obsolete location). The answers go to a `## Existing documentation`
  section of `docs/briefing.md` with a machine copy, put back as answered
  after the AI review, before `## Kronn options`. The section stays out of
  the audit and review prompts until a bench run shows a gain. The linked
  repos drawer is available in the briefing with one-click suggestions whose
  description is left to fill in.
- Linked repos show which AI doc they really have (KT-999): « doc IA »
  (`docs/AGENTS.md` or the legacy `ai/index.md`), « README seulement » or
  « pas de doc IA ».
- The audit can read the briefing's existing documentation (KT-999), off by
  default: `audit_briefing_docs = true` in `config.toml`, or
  `KRONN_EXP_BRIEFING_DOCS=1` for one run (bench). It reaches only the steps
  that use it — step 1 (`AGENTS.md`), step 8 (tech debt) and the API design
  audit — as a `## Existing documentation` block within the 6,000-character
  briefing cap (the block takes at most 3,000 of them, the briefing text gives
  way). A `reference` location is read, reused and cited; an `obsolete` one IS
  tech debt: step 8 records a TD row and a detail file citing the location and
  its last-commit date whatever the audit's scope, and no step copies a fact
  from it nor calls it out of scope — and on a later audit step 8 never parks
  it under `## Reconciliation candidates` as « out of scope this audit »;
  `old`/`partial` (and a state not provided) are verified before reuse, a
  `recent` one is spot-checked. The recorded locations are re-validated before
  they reach a prompt (a hand-edited `briefing.md` cannot add lines to it).
  Disabled, the prompts (and the audit golden) are unchanged.

- Docs record what a human validated and ask for a reconfirmation when Kronn
  changes it, never blocking (KT-1079). A validation (`validate-audit`, a TD
  decision on a validation card, « Vérifié, inchangé », a revalidation that
  leaves the docs as validated) records the digest of each validated doc in
  `docs/provenance.json`, next to `citations.json`; the validated text stays
  local under `.kronn/audit/validated-originals/` for the diff. No marker is
  added to the prose. Every automatic writer now applies its change to a
  human-validated doc or an `owner="human"` section instead of refusing,
  reverting or skipping it: full and partial audits (no more restore + dated
  `human-section-diff` report), revalidation (re-anchoring and the agent pass
  now cover human sections), template reinstall (human sections are no longer
  put back), documentary repair (citation bundles in human sections are
  normalized) and the tech-debt index resync. The doc is then marked « to
  reconfirm » with the writer and a before/after diff. A « À reconfirmer (N) »
  button next to the audit status on the project card opens the docs to
  reconfirm with their diff; « Confirmer » (one doc or all,
  `POST /api/projects/:id/doc-provenance/confirm`, human only) restores the
  provenance. The template reinstall plan names the human-validated content
  it will rewrite before writing. The learning gate weights its sources by
  this provenance: a source in a doc a human validated and nothing changed
  counts as proof; one only an AI wrote, or changed since its validation,
  does not count as verified evidence for a `fact` until reconfirmed. The
  audit prompts let an audit correct a human section where the code
  contradicts it. No database change.
- Settle the audit's tech debt from the project card (KT-982). A "Dette
  technique" block shows the progress (confirmed, kept on purpose, deferred,
  rejected, remaining), the remaining count per severity and the Validated
  rule, and opens a review screen built for a hundred items and more: filters
  (to settle, deferred included; settled; all), severity chips, a search over
  id, title and cited files, a list grouped by severity with a checkbox on
  every row, and a bulk bar that settles the whole selection in one atomic
  request (one unknown id writes nothing). The detail shows the problem, the
  clickable `file:line` pointers (opened in the code viewer), the verification
  criterion and four decisions; keeping an item on purpose records the reason
  in the project's decision log, trusted as a human decision like a validation
  card. Each item links its Kronn task or creates one (the KT-1167 conversion
  for one sheet); GitHub and Jira are disabled placeholders. "Discuter de cette
  TD" shows the validation messages that name the item and the item's own
  discussion, created with the agents picked in the comparative Quick Prompt
  selector (now a shared component). New endpoints:
  `GET /api/projects/{id}/audit/tds`, `POST …/audit/tds/decide`,
  `POST …/audit/tds/{td_id}/task`, `GET|POST …/audit/tds/{td_id}/talk`.
- A project can be validated without the validation discussion's terminal
  marker once every Critical and High tech-debt sheet is confirmed, rejected
  or kept on purpose (a deferral does not count) and the other gates pass
  (KT-982). The discussion path still works.
- CI checks the `[src: file:]` citations of Kronn's own docs (KT-1059). A
  test (`cargo test docs_citations`, run by the backend suite) walks
  `docs/**/*.md` (except the historical `docs/releases/`) and `backend/docs/`
  with the citation verifier's own extraction, path jail and line counting,
  and fails on a citation that has no line, names a missing file or a
  directory, is absolute or leaves the repo root, or points past the end of
  the file. Only a binary file may be cited without a line. Fenced code and
  placeholder examples (`<path>:<line>`) are skipped; a citation in backticks
  is checked. The report lists `doc:line`, the citation and the reason. The
  corpus was repaired to zero failures: every line-less citation now points
  at the symbol it means, paths of moved or split files were re-located, and
  sentences about code that no longer exists were rewritten.
- The audit's tech-debt baseline runs as code (KT-152). Fourteen new
  deterministic detectors cover what the step 8 prompt used to ask the agent
  to grep: Dockerfile (root user, no `HEALTHCHECK`, apt flags and list
  cleanup, base image untagged or `latest`, `ADD` of a remote URL,
  secret-named `ARG`), compose images untagged or `latest`, CI
  (`StrictHostKeyChecking=no`, `pull_request_target`, actions on a moving
  ref), tracked `.env` files (filenames only), templates (`<img>` without
  `alt`, inline `<script>`/`<style>` over 50 lines) and OSS community files,
  gated on OSS intent. Each finding carries `file:line` evidence, and step 8
  is re-run when one is left unaddressed, like the existing detectors. PHP,
  Node.js, Rust, Python and Go items (`display_errors`, `opcache`,
  lockfile installs, `cargo deny`, `govulncheck`…) reach the prompt only
  when that stack is detected. The step 8 prompt shrinks from 19,941 to
  about 10,600 bytes (about 5,400 to 2,900 tokens); every former baseline
  item is mapped to a detector, a stack item or a remaining prompt line by a
  test.

- Cross-agent audit, experimental and off by default (KT-1183). A briefing
  option (« Audit croisé ») picks 2 or 3 agents and shows the estimated cost
  first: ×N to ×2N the security step's last measured single-agent cost (from
  the same step figures as `GET /api/audit-runs/{id}/cost`), or the measured
  cost of an earlier cross-agent run with as many agents. On the security
  step only, the agents detect in parallel without seeing each other's work
  and return their findings as a machine-readable block; Kronn checks every
  citation (file, lines, quoted text) and drops a false one with no model
  call, groups findings about the same place (information only), then has
  each finding challenged by another agent, who is not told who found it.
  Never a vote: a refutation dismisses a finding only with a proof that passes
  the same citation check, otherwise the finding stays, marked contested; the
  author may answer a proven refutation once, and two proven positions become
  a human `kronn-question` card with both arguments side by side. At most 30
  findings are challenged per step, the rest listed as not cross-checked.
  Kronn writes the index and the TD sheets (an existing sheet keeps its body,
  only a Kronn provenance block changes); every finding's provenance —
  found by, detection count, checked by, proof, reply, verdict — and the
  dropped and dismissed findings are stored (migration 257). Without the
  option the step is unchanged, byte for byte.
- Citations can name what they point at (KT-1074):
  `[src: file: path:120-140#symbol]`. The symbol must appear as a whole word
  inside the cited lines; the check is textual, no code is parsed. The docs CI
  check fails on an anchor that left its range and, when the symbol still
  exists in the file, suggests the new range (`try path:436-465#symbol`). The
  runtime verifier applies the same rule to agent and audit citations: a
  missed anchor reads as `out_of_bounds` with a detail saying where the
  symbol appears, so the existing red/amber badges are unchanged. Re-anchoring
  a moved citation keeps its anchor. Documented in the citation spec and in
  `docs/AGENTS.md`. Every one of the 1,345 file citations of
  `docs/architecture/` and `docs/operations/` was re-read against the code
  and now carries an anchor: about 60 % pointed beside what they described
  (a random sample of 24 measured 10 beside before, 0 after); they were
  re-pointed, and some 50 sentences describing code that has since changed
  were rewritten (ADR-002 no longer claims an advisory integration lease,
  the HTTP workspace catalogue lists its 13 tools including `git_commit`,
  audits accept every agent but Vibe, among others).
- The docs citation check is scoped per pull request (KT-1195). A pull
  request that changes no file under `docs/` or `backend/docs/` gets the
  check as a counted warning (job summary and one annotation per failure),
  never a failure; one that changes docs fails only on citations of the docs
  it changes, with the repair command in the message
  (`make docs-reanchor DOCS="…"`). A pull request that changes `VERSION` (a
  release), a release run without a pull-request proof, a manual run and a
  local `cargo test` stay strict on every doc. CI lists the changed paths
  from the pull request's merge commit (`scripts/ci/docs_citations_changed.sh`,
  failing rather than guessing when it cannot) and passes them to the test.
  `make docs-reanchor` re-points a citation whose `#symbol` left its range
  only when the symbol occurs once in the cited file, keeping the span length
  (clamped) and the anchor; with several occurrences it rewrites nothing and
  lists the candidate lines, and the CI message no longer suggests a « try »
  range for such an anchor (the nearest occurrence was often the wrong one). Missing files, missing lines and lines past the
  end are never rewritten, and only the checked docs are written. It is the
  first step of the release checklist (`docs/operations/releasing.md`). The
  CI check, the `verified` badge and the runtime verifier keep one anchor
  rule with no tolerance window, now stated in the citation spec. The 16
  citations the integration had shifted were repaired: 1 by the command, 15
  by hand, because their symbol occurs several times (for one of them the
  nearest occurrence was the wrong one).
- The AI doc folder is configurable (KT-263). Settings › Project scanning sets
  a default folder relative to every project root, and each project can
  override it from its page; without an override, detection stays `docs/` →
  `doc/` → `ai/`. Detection, the audit badge, the evidence file, the context audit, the
  redirectors and the doc viewer all read the same resolver. A folder that is
  absolute, uses `..`, points into `.git` or reaches outside the project
  through a symlink is refused with a 400 when saved and fails closed when
  used. New column `projects.docs_dir` (migration 258).
- The audit pipeline writes under the project's AI doc folder (KT-1192). One
  root, resolved per run: step targets, TD sheets, `decisions.md`,
  `briefing.md`, `project.md`, the `inconsistencies-*.md` indexes, checksums,
  the installed templates, the root redirectors and every path the step,
  validation and briefing prompts quote follow it, for Full and partial
  audits, sub-audits, revalidation, template reinstall and merge. A project
  without an override keeps `docs/` with byte-identical prompts. The legacy
  `ai/` → `docs/` migration still applies only to unconfigured projects.
- The briefing asks for the « Dossier de la documentation IA » (KT-1192),
  pre-filled with the project's override, else the folder it already
  documents itself in, else the default from Settings, else `docs/`. Saving
  it sets the project's folder through the same containment check (400 on
  refusal); the default from Settings now only pre-fills this field and
  never applies to a project by itself.
- No audit starts without a briefing (KT-1192): Full, partial, sub-audit and
  revalidation launches answer `error_code: briefing_required`. In the UI
  the briefing step is required and its form gets a one-click « Utiliser
  les valeurs par défaut ». An MCP launch (`audit_launch`, `audit_prepare`)
  receives the briefing as ready-to-post `kronn-question` cards in the
  discussion's language, as a set of its own (`briefing-<field>.<set>`
  keys); once every card of the latest set is answered in that discussion,
  Kronn saves the briefing through the form's validation, and answers to a
  superseded set are saved nowhere. A launch with no
  discussion (a workflow run) gets default answers, flagged « valeurs par
  défaut — à compléter » on the project card.
- An existing AI doc folder is handled explicitly (KT-1192). Kronn's own docs
  are updated in place without a question; they need both a `.kronn.json`
  recording an audit or a bootstrap and a structural marker (a line-leading
  `kronn:doc-version` / `kronn:generated` header, paired `kronn:section` or
  managed-block markers outside code, or the AGENTS.md signature). A mention
  of Kronn, or markers without that record, is a human's docs.
  A folder of human docs shows « Le dossier … utilisé par Kronn existe déjà »
  and asks: put Kronn's docs in another folder, or move them to
  `<folder>/legacy/` (file count, broken links and a detected mkdocs,
  Docusaurus or VitePress config are stated first); the audit then reads
  them as its primary source. The silent pre-audit move is gone: nothing
  moves without that choice, never into an existing `legacy/`, and only once
  the briefing is committed (a failed save leaves the folder as it was). An
  audit or unattended launch on such a folder without a choice stops with
  `docs_folder_choice_required`.
- Audit versions and standards are judged from dated sources (KT-1000). The
  tech-debt step and the security pass get a « Technologies and standards »
  block: the project's stored dependency watch (version in place, latest,
  gap, check date; never refreshed by the audit) and the runtime versions the
  repository pins (`node-version`/`python-version`/… in `.github/workflows`
  and `.gitlab-ci.yml`, `.nvmrc`, `.node-version`, `.python-version`,
  `.ruby-version`, `rust-toolchain(.toml)`, `.tool-versions`), each with its
  citation. Kronn picks the live source from configuration — context7 when the
  agent mounts it from the project's MCP config, else a web tool when the
  agent has one (a direct Claude CLI with full access), else the dependency
  watch — and the prompt states it. New citation kind
  `[src: deps: <manager>/<package>@<YYYY-MM-DD>]`: in an audit it is checked
  against the injected watch (absent row or other date = fabricated);
  elsewhere it stays unchecked. The `Dependencies` coverage row must state
  `source used: …` or `not verified: no source`, otherwise step 8 is re-run.
- « En faire des tâches Kronn » on the card of a project with tech debt
  (KT-1167). `POST /api/projects/:id/audit/td-tasks` turns every
  `docs/tech-debt/TD-*.md` sheet into a planning task linked to the project:
  one parent task per theme (the sheet's `Category`, else its `Area`) with one
  subtask per sheet. A subtask carries the sheet's title, its severity as
  priority (Critical/High/Low as is, Medium and unknown as normal), theme,
  area, status, problem excerpt, sheet path and a verification criterion as
  its Definition of Done. Every task is keyed (`audit:<project>:<TD-id>`, and
  `audit:<project>:theme:<theme>` for a parent) on the existing planning
  idempotency key, so a second click creates nothing and reports the tasks
  already linked; rejected sheets and sheets covered by an accepted decision
  are skipped. The answer counts created, already linked and skipped. The
  sheets stay in the repository as the source of truth. The briefing form
  gains « Faire des TD trouvées des tâches Kronn »: saved in `docs/briefing.md`
  (and the DB notes) as a `## Kronn options` line, it runs the same
  conversion at the end of a successful Full audit (`td_tasks` SSE event, a
  warning on failure).
- The audit recap now shows what a run consumed per phase and in total
  (KT-1084): the briefing, the audit steps and the validation discussion, each
  with its tokens (uncached input, output, cache) and cost, plus a grand total.
  `GET /api/audit-runs/:run_id/cost` adds them up from what each phase already
  stored, nothing is re-measured. A step a resume carried over is counted once,
  at the run that really ran it. A phase no agent reported shows « non mesuré »,
  never 0; a sum over an unknown cost is marked `≥`, an estimated one `≈`. The
  briefing is linked to the project, not to a run: it is the briefing discussion
  opened since the previous Full audit.
- « Revalider l'audit » on the card of an audited or validated project
  (KT-1168). Kronn first checks every citation against the fingerprints
  recorded at validation, without a model:
  `GET /api/projects/:id/revalidation` lists, per doc, the moved citations,
  the broken ones (changed, removed, file missing), the ones inside
  `owner="human"` sections, and the audit step that owns each doc.
  `POST /api/projects/:id/revalidate-audit` then rewrites the line number of
  each moved citation whose content is unchanged, also without a model. If
  any doc still has broken citations, it runs the step that owns that doc,
  and only that step, through the partial-audit pipeline (same lease, run
  row, Stop and gates). That step gets the re-verification prompt, Kronn's
  findings for its doc and the new builtin skill `audit-revalidation`. A
  citation that no longer resolves is named before the agent runs, and the
  step cannot end `unchanged` while it is still there. Human sections are
  listed for their owner and never edited. Docs the agent rewrote get fresh
  fingerprints, so the « Sources » badge is clean again once nothing is left.
  A run that rewrote nothing, because the agent ended `unchanged` or was
  stopped first, restores the validation it revoked. Relaunching the action
  resumes: it recomputes what is left. Each section of the panel has
  « Vérifié, inchangé », wired to the existing acknowledgement, and every
  error, stop or interruption offers « Reprendre ». The routes are not on the
  bridge list.
- The briefing now asks about the project itself, on closed cards, and the
  audit writes `docs/project.md` from the answers (KT-1173). Next to the six
  questions, the form shows one choice card per fact: tracker, project key,
  forge, repository, default branch, commit convention, sign-off, merge
  strategy, review, release cadence, environments (with optional URLs) and
  roles (arbiter, tech lead, DevOps, PO, QA, with only the name and contact
  the user types). The backend refuses any option outside a card. Answers go
  to a `## Project facts` section of `docs/briefing.md`, kept as answered
  even when the AI review rewrites the file. Each Full audit renders
  `docs/project.md` deterministically (template v2 ships its skeleton and
  routes it from `docs/AGENTS.md`). An open repository is taken from the git
  remote. When the project has a Jira (`mcp-atlassian`) or GitHub
  (`mcp-github`) API connection, the Jira project key, the repository and
  its default branch are checked read-only with one GET each, and a
  mismatch is flagged on the page. With no connection, the value is marked
  "not verified". A `docs/project.md` without its generated marker is never
  rewritten.

- « Recréer les fichiers du template » (KT-1166): a damaged or missing AI-doc
  template file can be reinstalled on purpose. The project card lists the files
  that would be replaced and asks for confirmation; every replaced file is first
  copied to `.kronn/audit/template-backups/<timestamp>/`, then the result names
  what was replaced and where the originals are. Only the template's own files
  are written and `owner="human"` sections are kept as they are. Files still
  template-like or broken (empty, unfilled `{{placeholders}}`, unpaired section
  markers) are repaired by default; files holding real audit content are listed
  apart with a warning, unchecked, and replaced only when ticked (the POST takes
  the explicit path list and refuses any path the plan does not offer). The action is
  refused while an audit holds the project's lease. It is a human action: the
  two routes (`GET .../template-reinstall/plan`, `POST .../template-reinstall`)
  are off the bridge-token list and refuse a bridge caller. A failure keeps
  « Reprendre ».
- After an audit with failed steps, a single step can be retried alone, or a
  human can accept it as it stands (KT-1131). On each failed line of the
  timeline, « Relancer cette étape » resumes the interrupted run with
  `retry_steps` (the other failed steps stay failed and unrun), and
  « Accepter en l'état » calls
  `POST /api/projects/:id/audit-runs/:run_id/steps/:step/accept`, which
  records who, when and an optional reason (migration 246). The route is off
  the bridge list and refuses any agent token. It is refused when the target
  is missing, empty or still a template. Once no failed step is left,
  « Finaliser l'audit » completes the run without an agent step, so the
  project can be validated without a global audit. The recap and the
  validation discussion list accepted steps apart from succeeded and
  unchanged ones.

- A repository that already has its own docs can now receive the AI-doc
  template v2 by merge (KT-1172). `GET /api/projects/:id/template-merge/plan`
  shows, without writing anything, a correspondence table that maps each
  existing doc, section by section, to a v2 file, plus one diff per file.
  `POST /api/projects/:id/template-merge` (`{"base": "local"}` or
  `"remote"` for the fetched default branch) applies it in a
  `kronn/template-v2-merge` worktree: mapped sections are copied verbatim into
  the v2 files that do not exist yet, existing files are never rewritten,
  moved or quarantined, and the merge stops if any existing doc changes.
  Unmapped sections are listed and stay where they are. Calling it again
  resumes the same worktree. `.../accept` commits the files you keep on that
  branch, and `DELETE` drops the worktree.
- The project's Audit tab now offers this merge (KT-1181). On a documented
  repository that was never merged, "Lancer l'audit" first opens the merge
  panel, which also lets you run the audit without merging. The panel shows
  the correspondence table with a badge per action, with unmapped sections
  highlighted as left in place, and warns about docs that git does not track
  yet so you commit them first. You pick the local or remote base, then get
  one diff per file that you accept one by one or all at once. You can also
  resume or abandon the merge. Every error says what to fix and offers
  "Reprendre".
- The template merge plan now says where a merge stands (KT-1182). Its new
  `merge` field reports whether the `kronn/template-v2-merge` worktree and
  branch exist, how many files wait for review, and how many commits the
  branch has that the checkout's branch (and the remote default branch)
  does not. It reads git only: no fetch, no write. The panel opens on "Fusion
  en cours" with Reprendre and Abandonner when a worktree exists, and on
  "Fusion acceptée, à intégrer (N commits)" when accepted commits wait to be
  merged. "Lancer l'audit" no longer offers the merge again in that case.
- Audit drift is now measured per citation (KT-1175, KT-1078). Validation,
  and every audit baseline, records a fingerprint of each `[src: path:line]`
  the docs cite in `docs/citations.json`: path, line and a SHA-256 of the
  cited line (whitespace-normalised, secrets redacted), never its content.
  A section with fingerprints goes stale only when one of its cited lines
  changes or disappears, and the drift report names the citation; a commit
  elsewhere no longer marks it stale. A line that only moved, by up to 50
  lines, is re-anchored. `GET /api/projects/:id/citation-drift` lists broken
  and moved citations per section, and
  `POST /api/projects/:id/citation-drift/acknowledge` (`{"doc": "docs/…"}`)
  records a section as checked and unchanged without rewriting it. A new
  "Sources clean" badge, kept apart from the dated "Validated" one, turns to
  "To re-verify" as soon as a citation breaks, with no new audit. An
  optional cron, `audit_reverify_cron` in `config.toml` (off by default),
  re-verifies every project on that schedule.
- A decision is no longer reported as tech debt (KT-1174). The v2 template's
  `docs/decisions.md` is now a list of ADRs, with no cap on their number:
  `## ADR-NNNN: title`, then status (`proposed`, `accepted`, `superseded by
  ADR-NNNN`), date, optional `Supersedes`, `Covers`, `Source` and `Links`,
  and Context, Decision and Consequences sections. After the audit steps,
  Kronn settles every TD sheet an accepted ADR covers, either because the ADR
  lists its slug in `Covers` (a re-discovery on another day still matches)
  or because the sheet names the ADR in `Decision record`: its status becomes
  `Accepted decision`, the sheet points at the ADR, and the TD leaves the
  index and the validation. `proposed` and superseded ADRs cover nothing.
  Only an ADR already accepted when the run started (in that version: a
  `Covers` entry added during the run does not count), or accepted by a human
  in a validation card, may settle a TD. An ADR the run itself wrote or
  flipped to `accepted` goes back to `proposed`, and the finding stays in the
  validation, where accepting it as a decision records a covering ADR. A
  sheet's `Decision record` line counts only if that line, naming that ADR,
  was on the sheet when the run started: one the run writes on a new sheet,
  adds to an existing one or changes leaves the finding in the validation.
  An ADR a human accepts during a run, or while it is paused before a
  resume, counts from the next fresh run. A resumed run keeps the baseline
  of the run it continues (migration 252, `audit_runs.adr_baseline` and
  `audit_runs.adr_record_baseline`). The steps that write TDs receive only the ADRs
  in force before the run. Existing tables keep working: a row that links a
  TD sheet still covers it.
- Each agent reply says whether it continued the agent's conversation
  (KT-1202). Every turn relaunches the CLI or ACP process; memory survives
  through `--resume` (Claude Code) or ACP `session/resume`, with the full
  history sent when that is not possible. The reply now records which
  happened: « reprise », « nouvelle session » or « historique complet »
  (resume refused by the runtime), shown discreetly after the model, with the
  reason in the tooltip (no stored conversation, working directory changed,
  previous turn unfinished, conversation expired, history changed, nothing
  new, resume not supported…). Agents that never resume record nothing.
  Migration 259 adds `messages.session_continuity`.

### Changed

- The dark theme is now VS Code's Dark Modern palette: flat greys,
  `#0078d4` filled controls and `#4daafc` accents, no glow, scanlines or
  aurora. It applies to everyone on Dark or on System with a dark OS, with
  no setting to change. It is held to the dark-theme contrast floors (4.5:1
  for every text role) and covered by the dark-theme axe pass. The former
  purple palette, with its neon effects, becomes the secret Arcade theme,
  unlocked with a code in Settings like the other secret themes.
- CI no longer reruns the whole suite on a tree a pull request already
  tested green (KT-1170, reshaped by main's shared-cache change): a push to
  `main` only builds and saves the caches pull requests read, and a release
  tag reruns no test workflow.


- The macOS and Windows portability CI job compiles only the four suites it
  runs. A new default Cargo feature, `full-tests`, gates every other
  unit-test module; the job builds with `--no-default-features`. The full
  lib-test binary (9 200 tests) made rustc peak above 13 GB while the
  standard macOS runner has 7 GB, so the first step swapped for 45 to 55
  minutes. The job also prints its rustc and machine facts, since two runner
  images with different Rust releases rotate and invalidate the shared
  cache. Every other job keeps the default feature set. The `with_conn`
  unwrap lint exempts exactly the item carrying a `#[cfg(test)]` or
  `#[cfg(all(test, …))]` attribute instead of cutting each file at its
  first `#[cfg(test)]`, so production code after a `mod tests;` line is
  scanned again. (KT-15)
- Every view has its own address, and the browser's Back, Forward and reload
  follow it: the pages (`/projects`, `/discussions`, `/planning`,
  `/workflows`, `/pages`, `/plugins`, `/config`), what is open in them
  (`/projects/<id>`, `/discussions/<id>?message=<id>`, `/planning/<id>`,
  `/workflows/<id>/runs/<id>`, `/workflows/qp/<id>` and the other Automation
  tabs, `/pages/<id>`, `/plugins/<id>`) and the whole-window views
  (`/standalone/pages/<id>`, with its view parameters such as `?tv=1`, the
  Page and discussion mosaics). An address can be copied, sent and reopened.
  The links written before — `#discussion-<id>`, `#project-<id>`,
  `#page/<id>?…`, the mosaics' `#…/mosaic?…`, `#settings/artifacts?…` and
  `#config` —
  keep working for good, from Live Pages, messages, bookmarks and the `kronn`
  CLI alike. The desktop app's embedded server answers a reload on any of these
  addresses with the app.
- Ctrl/Cmd-click, Shift-click or a middle click opens a page in a new tab:
  the navigation tabs, an Artifact's related discussion, workflows and
  publication runs, and the rows and links that open a discussion, a
  project and its views, a workflow and its runs, a Quick Prompt/API/Exec, a
  task, a plugin or an Artifact, the "Fix" of the pre-launch agent check and
  a skill's "Open in Config". A plain click still opens it in place; the
  look of every element is unchanged.
- Views inside a page have their own address too: a project's view
  (`/projects/<id>/code?file=<path>&line=<n>`, `/projects/<id>/git`, …), the
  workflow wizard (`/workflows/new`, `/workflows/<id>/edit`), a comparison of
  discussions (`/discussions/compare/<run>`) and a Configuration section
  (`/config#<section>`). A file an agent cites, a just-validated audit or a
  just-improved Quick Prompt now opens at such an address, so Back, a reload
  and a shared link land on the same view. A code view opened without a file
  names the file it shows in its address, so Back to it reopens that file;
  choosing a type's list from one of its Automation resources is a step Back
  undoes; a reload, Back or Forward on a Configuration section brings it
  into view again.
- "Open the retention setting" on the run-retention banner (Automation and
  Configuration) lands on the setting, centred and focused, at its address
  `/config#run-payload-retention`; it used to stop short of it while the page
  was still loading. Every Configuration anchor (`/config#<section>`) waits
  for the page to settle the same way, and the sections in Configuration's
  side menu are links: Ctrl/Cmd-click opens one in a new tab.
- A release tag only checks the version, builds and verifies the installers
  and creates the draft; it no longer reruns the CI suites the merged pull
  request already passed.

### Fixed

- A skill imported with a workflow or a Page never pre-approves tools: its
  `allowed-tools` is dropped on import, whoever imports it, and an import
  whose skill still declares tools after that is refused. A human sets it
  again in the skill editor if wanted.
- A worker's HTTP agent can no longer run a tool its catalogue leaves out
  (backlog tools, `qp_update`, `skill_update`…) by naming it: the call is
  refused before any access check.
- Deleting a workflow is no longer blocked by interrupted runs whose
  worktree was removed since: only a worktree still on disk, which could be
  resumed or discarded, holds the deletion.
- Integration validations that need Docker work again, on a human's
  decision (KT-1433). Since 0.15.1 they run in the lane sandbox, which keeps
  Docker closed, so `make iso-deps` and the like always failed and the
  delivery was sent back to the worker as if its code were wrong. A
  validation that fails because of its environment now holds the execution
  with the fix instead, and when the sandbox closed Docker, Kronn asks on a
  card: refuse, allow for this discussion, or allow for the project; an
  answer that allows resumes the integration on its own. Project settings
  gain « Accès des validations d'intégration »: sandbox only, Docker allowed
  (the Docker socket alone is opened), or full access behind a warning.
- DOMPurify 3.4.17 (GHSA-cg2g-xh64-v4q7, critical: a split template bypassed
  `SAFE_FOR_TEMPLATES`; GHSA-mrv2-3pqr-j5jr, high: an `IN_PLACE` hook removing
  a parent).
- A release body stays under GitHub's 125,000-character limit: a CHANGELOG
  section too long for it is cut between two entries and links the full
  notes.
- An HTTP agent (Ollama, OpenRouter, LiteLLM…) can now use an image attached to
  the discussion as the source of an image generation (KT-1418). It was told
  only the filename while `media_generate` needs the context file id, so every
  call was refused and the refusal, reported as a success, was retried until the
  tool budget ran out. The image notice now gives each id, `media_generate`
  also accepts an exact filename of the same discussion, and the refusal lists
  the usable images. Agents are also told that a video model starts from a
  picture when its `frame_positions` lists `first_frame` or `last_frame`, and
  that an unknown reference count is not a refusal.
- A project granted to a discussion is now readable by its native Claude Code
  agent (KT-1406). From the next turn the project's checkout is a read-only
  directory of the agent (`--add-dir`; a write grant stays read-only on disk,
  revoking, the last grant included, removes it at the next turn). The agent's
  context, for Claude Code and Codex, names the granted projects with their path
  and access, plus the projects it can ask for, with `room_scope` as the way to
  ask the human. A refused read is explained by that context, not by `/add-dir`.
  An agent in full access is unchanged. A checkout reached through a symbolic
  link is never opened and a checkout swapped between the plan and the launch is
  refused. Codex keeps its default sandbox (reads the disk as it is, writes only
  in its working directory): no read isolation is claimed for it, that is
  KT-1409.
- TLS certificate checks use rustls-webpki 0.103.16 and webpki-roots /
  webpki-root-certs 1.0.10 (RUSTSEC-2026-0381, -0382, -0383: distrusted
  intermediates and emSign roots were accepted). The frontend tooling moves to
  vite 8.3.4 (launch-editor advisories in vite 8.2.0-8.2.3, dev server only)
  and vitest 4.1.12 (GHSA-qxg6-89mg-rqv8, GHSA-xp26-3454-mjgp in its mocker,
  test runner only).

- An Exec line awaiting a human's approval is visible before the run and can
  be approved where it is used (KT-1398). Since KT-1017 a run value handed to
  a program Kronn does not check alone (e.g. `aws`) is refused until a human
  approves the line, but a saved Quick Exec used as a CollectApiData source was
  invisible to the workflow's readiness, and its refusal said « approve this
  step in the editor » without naming it. Now:
  - the workflow page lists each such Quick Exec in its approval panel, with
    a one-click approval (stored on the Quick Exec, the explicit confirmation
    in the button);
  - the readiness and the workflow list count it as a human approval;
  - the Quick Exec library shows a « To approve » badge, and the Quick Exec
    and Exec forms say what is asked and why above the checkbox;
  - the run's refusal names the Quick Exec and where to approve it.
  An agent still cannot approve: the server refuses it.

- LiteLLM image generation works (KT-1214). Kronn sent images to
  `/v1/images`, a route a LiteLLM proxy does not have, and reported the 404 as
  "image response carries no b64_json payload"; it now uses
  `/v1/images/generations` with the OpenAI body (checked with
  `vertex_ai/gemini-3-pro-image`). A provider `usage` that states tokens but
  no price no longer records a 0 $ cost. A failed generation's bubble names
  the model that ran and offers « Relancer… », which opens the Assets
  Creator with the same prompt and kind. Opening a media room from the New
  discussion entry no longer stores an empty first message.
- A comment on an arbitration card whose workflow step has ended is answered
  by the room's own agent instead of nobody. It used to go to the step's
  closed CLI session and wake no one ("personne ne lira cette réponse
  maintenant"), so questions asked back on a framing room's cards got no
  reply. The agent's reply answers the comment, and the question stays
  pending for the next run; an answer or a refusal still waits for that run
  and wakes nobody, and a room without a native agent keeps the old notice.

- Confluence links read from Jira no longer come back as `***spaces/…`
  (KT-1331, the rest of KT-1249). The Atlassian plugin declares
  `CONFLUENCE_URL` as public configuration, like `JIRA_URL`: it was masked as a
  secret in every API response, so a workflow that rewrote a Jira description
  wrote the masked links back. The registry definition updates installed
  plugins at the next start.

- An audit no longer lets a fabricated `deps:` or `url:` provenance reach the
  Stack table in the default (warn) mode (KT-1308). A `[src: deps: …]`
  citation the injected dependency watch does not hold, and a
  `[src: url: …]` citation of a page the run's agent never fetched, are now
  blocking in the always-on documentary check, whatever the anti-hallucination
  mode. The step is retried with feedback telling the model to write
  `not verified: no source` instead of a « latest stable » it did not read; held
  and fetched citations, and `not verified`, pass. A page counts as fetched when
  the agent sent it to a fetch tool, opened it in a browser (`browser_navigate`,
  `navigate_page`), downloaded it with `curl` / `wget`, or was handed it by a
  documentation tool (the URLs a Context7 result names, so the citation the
  Context7 prompt asks for is not refused); a leading `www.` is ignored. This
  holds on the default ACP route too: the tool trace of a call now carries the
  URLs it opened, read from the whole input before the 2000-character excerpt
  cuts it (a long `WebFetch` prompt, a `curl` at the end of a long command), and
  the URLs a Context7 result named (Claude and Codex adapters; a native ACP
  agent when its update names the tool and carries its output). A native ACP
  tool is a fetch by its `kind: "fetch"` too, even when the runtime retitles it
  to its URL. A run whose agent reports no tool inputs (an HTTP model), that used
  a sub-agent, or that called a documentation tool whose result Kronn never saw
  leaves its `url:` citations unchecked, never blocked. A result that was seen
  and named no page (Context7's `resolve-library-id`, which comes before every
  `query-docs`) is not a blind spot: the trace carries a `result_seen` flag, so
  the normal resolve → query flow keeps `url:` citations checked on the ACP
  route as on the direct one. A trace keeps up to 256 URLs per call within
  24 KiB; a URL over 1000 characters is dropped, never cut. The URLs kept are
  put in one canonical, safe form, the same on the stored and the cited side:
  no scheme, no userinfo (`user:pass@`), the value of a credential-style query
  parameter masked as `name=***` (the name is judged after percent-decoding, so
  `%73ig`, `access%5Ftoken`, `api%2Dkey` or a doubly-encoded name are masked
  too; non-secret parameters such as `page=2` are kept), vendor token shapes
  redacted. A signed page still matches its citation, a page with another
  `page=` does not, and no secret is stored. The shell-download rule is
  conservative: only a real `curl` / `wget` invocation that is fully understood
  counts as a download, and only an `http(s)` address that is a destination of it
  (a positional argument, or `curl --url`), through `sudo` / `env` / `xargs`, a
  `;` `&&` `|` chain, or `sh -c`. A URL that is printed (`echo curl <url>`),
  quoted, in a `#` comment or a heredoc body, or the value of an option
  (`curl -d` / `--proxy` / `--referer` / `-o <url>`, `wget -O <url>`) is text,
  not a fetch; a command with a heredoc, a quote left open, or an option the
  reader does not know credits nothing, and so does a display-and-exit mode
  (`curl --version` / `-V` / `--help` / `-h` / `--manual` / `-M`, `wget
  --version` / `-V` / `--help` / `-h`), which transfers nothing. The options of
  a wrapper (`sudo`, `env`, `xargs`, `timeout`, `nice`, `nohup`, `time`,
  `command`, `exec`, `stdbuf`) are read with their values (`xargs -I curl
  printf …`: `curl` is a replacement token, `printf` the command); a wrapper
  option the reader does not know credits nothing. A citation of an uncredited
  URL is blocked with the "not verified" feedback. Only the full audit
  pipeline checks the run's provenance: a partial audit does not.
  The pre-step baseline and the blame ledger of the documentary gate (KT-1306)
  use the same run-aware analysis: an unbacked citation already there is in the
  baseline and does not block the step, one the step wrote blocks it and is
  charged to it. The parenthesised-citation check of KT-1322 now reads a
  document without Kronn's own partial-step banner, whose quoted gate reason
  (`[src: file: path:line]` turned round and cut at its limit) was refused as a
  `(src: file: …)` the step never wrote.
- An audit agent that outlived a backend stop no longer keeps writing after
  boot settled its step, and a resume no longer warns that « the sources
  changed » when they did not (KT-1324). Agents run through the ACP adapter
  (Claude and Codex by default) have no pid recorded on their run, so boot had
  nothing to stop: it settled the step as « it had written nothing » and the
  orphan then edited `docs/` for minutes. Every process an audit run starts now
  carries the run's tag in `KRONN_TASK_DISPATCH_ID`
  (`audit-run:<instance>:<run id>`, the variable `core::dispatch_reaper`
  already stops task workers by; the instance is a hash of the data directory,
  so a bench backend on a copy of the database never stops the live agents),
  whichever route launched it. Boot stops what carries the tag of one of its
  own runs (the recorded group first), and only then settles the steps that
  never ended; a run something of which survived the reap, or could not be
  looked for (on Linux, a process of the user's own that `/proc` will not
  show), is left unsettled rather than judged on a file still being written.
  Agents started under the former tag (`audit-run:<run id>`) are looked for
  too, so an upgrade does not let one write past a settlement.
  Every launch that takes snapshots or rewrites docs (full audit, partial
  refresh, revalidation, including a revalidation that only re-anchors
  citations) first stops the agents of all the project's open runs and
  settles their unfinished steps, and refuses to launch while one may still be
  alive. The refusal names the process and how to stop it (`kill -9 <pid>`);
  when Kronn cannot read the process table (a restricted `/proc`) it says so
  and offers an « I'm sure none is running: continue » action, on the audit
  timeline and in the revalidation panel, that repeats the launch with
  `accept_unverified_agents: true`, the human's word that none runs, which
  never covers a process Kronn saw. The flag is a human-only API field: no MCP
  tool carries it. The refusal's SSE `error` event carries a typed `error_code`
  (`agents_unverified` for the unreadable table, `agents_still_running` for a
  process that was seen) on every path, and the UI reads that code, not the
  message text; a retry never resends the flag, even after a confirmed launch
  that failed again. The
  sources' print a run records is now read once Kronn's own
  install has written its root `AGENTS.md` pointer: taken before it, it
  differed from the next run's and every resume of a freshly started audit
  warned.
- An audit TD card no longer fails for the whole batch when one TD cannot be
  written (KT-1348, GitHub #258, reported by tarussio). A batch is now partial
  by design: every TD that can be recorded is, and the card stays pending,
  narrowed to the ones that were not, each named with its reason on the card.
  Once the sheet is repaired, answering again applies only those (no TD is
  written or accepted twice) and the validation resumes after the last one. A
  card where nothing could be recorded stays pending whole and names each TD.
  The reasons live in their own `td_errors` field on the card (the agent's
  `context` is never cut or mixed with them, even at its 4000-character limit),
  are replaced by each new partial, and disappear once the card is answered;
  their history stays in the partial receipt messages.
  A sheet whose status lives only
  in `audit_history`, and a TD only the index lists, are resolved; and
  answering one card no longer makes a later row-only TD of the same
  validation unresolvable (the index resync keeps such a row as a bullet,
  which is now read back).
- HTTP agents (LiteLLM, OpenRouter, NVIDIA, Ollama…) obey the same access rule
  as CLI agents (KT-1346). Their native tools ran in process without the bridge
  token's gate: one could create, edit, block or read the planning tasks of any
  project, save a Quick API or Quick Exec in another project or move one there,
  and read any media job. Their run now holds a bridge token, and each tool
  that touches a Kronn object is decided and scoped by the same code as the
  route it mirrors: its room's project, the room's grants for the room's own
  agent, the validated workflow scope for a step, nothing more for a worker.
  A creation with no project lands in the room's project, as for a CLI agent,
  and a project room's agent no longer edits a general workflow or Page. A
  room without a project reads the general resources; its agents (CLI and HTTP
  alike) create general Quick Prompts, Quick APIs, Pages and workflows only
  once a human granted it « General · write » in its Scope settings, behind a
  typed confirmation, shown in red in the header and revocable (migration 270);
  they then edit only what the room created, recorded at creation (migration
  271), and every other general resource stays a human's to edit. A tool with
  no access rule is refused. A CLI agent may now name a media connection by its
  alias or name, as the media route already allowed.

- Retrying a step, or resuming an audit, from the UI keeps the run's tier
  (KT-1320). The card's picker defaulted to `reasoning`, so the retry of a
  Haiku (economy) audit ran on Opus. The run now records its tier and
  connection (migration 268, `audit_runs.tier` / `connection_id`); a retry or a
  resume sends the run's agent, tier and connection, and the panel shows the
  tier it will use, until the human picks another. A resume request that names
  no tier takes the run's, not Reasoning.
  A connection is inherited only by the same agent; if the run's connection
  was deleted since, the agent's default takes over and a warning says so,
  also when the client echoes that connection id back (the UI leaves it to the
  server while its picker is untouched). The run's agent and tier are kept
  whatever its connection does: a connection list still loading or failed to
  load is "unknown", not "deleted", and a deleted connection (also a Custom
  one, or one whose provider has another connection) shows a note before the
  launch — the run goes on the agent's default connection, never on another
  agent. The full, partial and revalidation launches all run on the choice the
  panel shows. A pick is forgotten when the project or the run to continue
  changes.
- A finding that a file exists or is tracked can be cited without a line
  (KT-1320): `[src: file: .ssh/key:exists]` (or `:tracked`) passes the
  documentary gate for a text file, so a tracked private key or a
  `yarn-error.log` no longer has to be cited `:1`, which invited quoting a
  secret. A bare path for a text file is still refused — a claim about its
  content needs a line — and the refusal now names the presence form.
  `:tracked` is checked against the git index (`git ls-files`), not only
  against the disk; a file that exists but is not tracked is refused.
- A bridge-token 403 for a discussion outside the agent's scope now says why
  and what to do (KT-1320), instead of reaching a Vibe/ACP agent as a bare
  "the MCP tool returned an error": ask the human to attach the discussion, or
  use one of the project's discussions.
- The tech-debt review keeps the sheet valid, keeps the "why" and counts the
  debts the card counts (KT-1309). Saving a decision appends its
  `audit_history` entry with the indentation of the list it joins, so a
  standard YAML parser (Ruby, `serde_yaml`) still reads the header; the typed
  reason is the entry's note for Confirm, Defer, Reject and Keep on purpose
  (the fixed note only stands in for an empty one) and the field's label says
  so. The review lists every sheet the card counts, including the `CQ-*` and
  `PERF-*` detail files an audit wrote without front matter (severity and
  status from their index row, else Unknown): a Critical or High one blocks
  the validation gate until it is settled, and settling one gives it the
  front matter and `Status` line it lacked. The generated tech-debt index
  lists them too, so their severity survives a resync. The impact is rendered
  as Markdown and a sheet with no verification criterion says so. Card and
  review read one set of debts (`td_index::debt_entries`): settled ones
  (rejected, kept on purpose, or marked resolved in the index of a sheet with
  no status) drop out of the card's count and show as settled in the review,
  the block header shows the same active count, and a `TD-*` row of the index
  with no sheet file yet is listed and can be decided (the decision writes its
  sheet from the row). The history writer also handles a trailing comment on
  `audit_history:` / `metadata:` and a flow-style `metadata: {…}` without
  duplicating the key (a flow mapping that already holds an empty
  `audit_history` gets the entry in that key, written once), reads a `#` inside
  quotes as text rather than a comment, refuses an `audit_history` that is a
  non-empty flow list rather than corrupting it, and keeps a new reason typed
  the same day for the same status instead of dropping it. A project with only
  the central index (no `tech-debt/` folder yet) can decide a row that has no
  sheet: the first decision creates the folder inside the docs root, and a
  `tech-debt` link leaving it is still refused.
- Revalidation after an interrupted audit (KT-1312). A refresh or a
  revalidation is no longer refused once every failed step of the interrupted
  run is accepted (`remaining_failed: []`): a resume would only finalize it.
  A resume never runs an accepted step again, whatever blocker its document
  still holds; only `redo_steps` does. The docs a step rewrote are
  re-fingerprinted as soon as the step ends, so a chain of resumed runs leaves
  none with the fingerprints of an earlier audit. A doc a failed step left
  under its partial banner stays in the revalidation plan (its owning step, or
  a manual line) and keeps the badge raised, though relevance sees nothing
  wrong with its citations.
- Kronn no longer cuts a text inside a `[src: …]` marker, and the detector
  gate retries (KT-1323). The TD index cut a long title at 160 characters
  inside a citation; the cut opener then swallowed the next `]` of the index,
  the end-of-run gate blamed step 8, and the regenerated index failed again,
  for ever. Every Kronn truncation that can hold a citation (index titles, TD
  task text, banner and stored reasons, the briefing excerpt) now goes through
  `truncate_outside_markers`, which stops before a marker the limit would
  split. The detector disposition gate no longer fails step 8 outright: it
  gets the bounded retry of the other gates, with feedback naming the signals
  to dispose of. The hygiene detectors (`_blank`, zero-tests, template
  checks) skip generated, vendored and framework scaffolding files
  (`generated/` dirs, root-level `coverage/` / `Pods/`, minified bundles,
  Symfony `web/config.php`, `.gitattributes` `linguist-generated` /
  `linguist-vendored` with last-match-wins and negation), so they no longer
  force TDs; the security detectors, the Docker/CI inventory and a team's own
  bans still see every file, so a `.gitattributes` line can never hide them.
- Agents now learn when and how to ask for a human arbitration (KT-1329).
  Claude Code cuts the `kronn-internal` MCP `instructions` at 2 048 characters,
  and the `kronn-question` guidance started at character 1 985 (cut to a single
  sentence, no schema) or, on a first session, at 2 438 (cut entirely). It is
  now a self-contained bullet with a valid inline example right after the intro
  line, followed on a first session by a compact FIRST CONTACT line that points
  to `kronn_intro` (also inside the cut), and a Python test pins both
  onboarding states. A workflow step that can `disc_append` gets the bullet too; a spawned
  task worker is told why it cannot post a card and to ask its principal. The
  card is also named in the `disc_append` description, the `disc_join` next
  steps and the project template, the native prompt triggers on any decision
  the human must arbitrate, and the `structured-questions` skill keeps
  `{{var}}:` for facts only. To keep `templates/docs/AGENTS.md` under its
  800-word budget, two "Do NOT" lines were dropped from its § 2 DO NOT (new projects
  no longer get "Load all T2 files at once — max 3, pick what you need" and
  "Skip the test policy — see § Project parameters and § 4"); the test policy
  itself is still stated in § 4 and the Do list.

- The documentary gate no longer refuses what Claude Code's Read tool shows
  (KT-1322). A newline-terminated file of N lines is numbered up to N+1 there
  (the last line is empty), and a range ending at N+1 was refused as outside
  the file; it is now accepted by every range check (the gate, the
  anti-hallucination verifier, citation drift and the bundle repair), through
  one shared helper. The gate also stops suggesting what it refuses: a
  comment after a non-numeric line (`docs/AGENTS.md:Focused on x`) is no
  longer split into `[src: file: docs/AGENTS.md:Focused]`, an empty file gets
  no `1-1` range, and a secret-looking file (`.ssh/…`, `.env`) is never
  offered a range to cite. A parenthesised `(src: file: …)` citation, which
  nothing verified, is refused with the bracketed form to write; a broken
  relative link names the path it resolves to and the link that exists
  (`../tech-debt/TD-1.md` from `docs/` → `tech-debt/TD-1.md`). Review
  follow-up: citation drift hashes and evaluates a range ending at N+1 (it
  reported it « removed » on the next re-audit), a range that starts on the
  empty line N+1 is refused everywhere, the verifier no longer rounds an empty
  file up to one line (`empty.txt:1` is refused), a text file given without a
  line is offered `path:<line>` instead of a bare path, and the secret-looking
  list now covers `id_ecdsa`, `id_dsa`, `*.p12`, `*.pfx`, `.netrc`, `.npmrc`
  and `.pgpass`.

- The dependency watch no longer reads only `node_modules` (KT-1325). Without
  an install, the version in place comes from the lockfile — `package-lock.json`
  / `npm-shrinkwrap.json` (v1, v2, v3), `yarn.lock` (classic and berry),
  `pnpm-lock.yaml` — or `composer.lock` for Composer, so a checkout with a
  lockfile no longer shows « declared only ». The source (lockfile vs
  installed) is carried in the snapshot, the audit prompt's dependency table
  and the `deps:` citation verdict, and the overview names the lockfile. Every
  manifest the watch cannot settle (missing binary, network, parse error,
  timeout, nothing installed) carries its reason in the snapshot, the audit
  prompt block and the overview, instead of a bare « Error ». KT-1279's
  workspace handling is unchanged. Review follow-up: a reason quotes what the
  tool printed, so credentials are masked before it is stored, shown or put in
  a prompt (URL userinfo and query, `_authToken=`, bearer headers, `ghp_` /
  `npm_` tokens); a root lockfile resolves a nested project only when the
  root's `workspaces` globs (or `pnpm-workspace.yaml`) list it; a Composer row
  read from `composer.lock` is labelled « from composer.lock », no longer « not
  installed ».
- A project validated a minute ago no longer reads « Validé, modifié depuis »
  with docs to re-check (KT-1319). Relevance judged Kronn's own TD sheets as
  claims: a `Next step` section (and `Remedy` ones) is now a proposal, and a
  path said missing right where it is cited (« the Jenkinsfile references the
  missing `config/x.yml` », « `config/x.yml` is missing from the repo ») no
  longer counts as a claim that the file exists. A « missing » elsewhere in
  the sentence does not exempt it, and `Mitigation` / `Recommendation`
  sections stay checked. The validation also stamps the docs
  no citation anchors as re-read, so their steps are not queued again right
  after it with no change to the code or the docs.
- The audit's citation gate now says how to fix a citation (KT-1307). A path
  that only resolves under the docs root or next to the citing doc gets
  « paths are repository-root relative; did you mean `docs/AGENTS.md:94`? »,
  and an out-of-range line reports the file's line count. Ranges accept the
  en and em dash, and a non-numeric line says « not a line number ». A bare
  path to a text file no longer tells the model to drop the claim: it proposes
  the whole-file range `path:1-N` (N filled in) to cite an absence. The dash
  normalisation lives in one place shared by the verifier, citation drift and
  the documentary gate, so `path:17–23` is no longer fabricated under enforce.
  Hint paths are canonical and only name a file that holds the cited lines; a
  `#symbol` anchor is accepted after a range; a whole-file range backing a
  claim that is not an absence raises a non-blocking `whole_file_citation`.
- After an accepted template v2 merge, the audit starts and the merge offer
  ends (KT-1310). Accepting files now records them as Kronn's in the folder's
  `.kronn.json` (committed with them, with the template install), so once the
  merge branch is integrated the audit gate no longer refuses the folder as
  "files Kronn did not write"; the team's sources stay theirs. The leftover
  merge worktree and branch are removed when the integration is noticed (on the
  next merge start or full audit), and a worktree with nothing left to review
  no longer reads as a merge in progress. `briefing.md`, `.kronn.json` and the
  run state are not docs to commit nor sources; a resumed or later plan no
  longer reads the files an accepted merge wrote as sources. A fresh clone of a
  v1-documented repository (entry file opening on `kronn:doc-version` and
  Kronn's heading, no `.kronn.json`) is Kronn's. Kronn's v1 template text
  (`How to fill`, `Examples (good shape …)`, `{{PLACEHOLDER}}` rows, the v1
  spec file) is left in place instead of copied as team content, copied
  headings nest under the target's own, a plan on the remote base warns about
  local docs it cannot contain (worded by the UI in the user's language), and
  the pending-integration refusal carries
  `error_code: template_merge_pending_integration`. Git failing to tell
  whether the merge branch is integrated (e.g. a dangling `origin/HEAD`) counts
  as not integrated: the branch is never deleted by guess and the audit refusal
  stays.
- Installing the template, then launching the full audit, is no longer refused
  as "files Kronn did not write" (KT-1299). `POST /install-template` now records
  the folder as Kronn's (`template_installed_at`) unless it already held a
  human's docs, so the template's own files are never counted as foreign. The
  briefing's "move to legacy" choice now moves a human's docs even when their
  entry file carries Kronn's signature (it used to skip silently and leave the
  launch blocked), and keeps `briefing.md` and `.kronn.json` in place. The
  partial audit and the revalidation hold on a human's docs the same way the
  full audit does (`docs_folder_choice_required`). The install records every
  file it wrote in `.kronn.json` (`kronn_written`, one reusable
  `record_kronn_written`): beside a human's docs those files are never moved to
  `legacy/` (only the human's are), and they never make the folder Kronn's —
  not even next to an earlier recorded audit. A recorded file counts as Kronn's
  only while its sha256 still equals the recorded one: a file the human rewrote
  (or a hand-crafted `.kronn.json` entry) is theirs again, counted by the gate
  and moved on the choice. The install refuses a corrupt `.kronn.json` before
  writing anything, and records a renamed template file under its new path.
- Revalidation no longer reads a remediation proposal as a claim (KT-1313). A
  TD sheet's `Remediation` / `Fix` / `Next steps` section, or a
  `- **Remediation**:` / `- **Suggested fix**:` line (and the text under a
  label that closes its line), names files still to be created: they are no
  longer judged by whether they exist, so `helpers/lib/plugin-factory.js`
  does not turn its sheet `no_longer_relevant`. A section left with nothing
  else to verify says why in its proposed correction.
- A stopped audit step keeps what it consumed (KT-1313). Its tokens join the
  run's tally and its reported cost is recorded (both pipelines); a Claude
  step's turns are summed as they arrive instead of keeping only the largest,
  the final `result` line replacing the sum; and `total_tokens_so_far` never
  goes down (it read 630, 877, then 346).
- The default-root audit golden no longer depends on the day it is run
  (KT-1317). The name of a `validated-originals/<hash>.bak` file is the hash
  of bytes holding the audit date; the golden now names it by the hash of the
  date-masked bytes (KT-1278). A new test replays the same audit 40 days
  earlier and requires a byte-identical snapshot, with no non-volatile entry
  relaxed.
- Orchestration live-test findings (KT-1316). A worker's reply is priced with
  the model that served it (`claude-haiku-4-5-20251001`), not the tier alias
  the discussion stores (`haiku`), which names no rate: its cost is no longer
  « unknown », and the delivery report shows the cost and tokens of the
  worker's replies (nothing when one reply is unpriced, never a partial sum).
  The « Delivery accepted » report is posted when the integration lands, not
  at approval: a delivery bounced by a merge conflict or a red validation never
  shows one. The orchestrator's room messages (worker brief, review request,
  escalation, control offer, send-back, timeout alerts, hand-offs, campaign
  gates) follow the principal discussion's language, English or French,
  instead of always French; a few fix hints and a handful of rarely-seen
  notices are still French. The Stop guide now says a clean worktree is
  removed by default (`remove_if_clean`) and the branch is kept. The scanner no
  longer logs a `resolve_host_path … contains '..'` warning per worktree: a
  worktree registered with a relative path is resolved against its
  registration. The MCP bridge script is looked up next to the running binary
  and in the checkout it runs from, never at the path of the checkout it was
  built in.
- Audit step 8 accepts a Dependencies row that states its source in any
  of its forms (KT-1295). The coverage check demanded the literal
  `source used:`, so a row backed by `[src: deps: …]` citations, or written
  `source: …`, was refused and failed the step after the retry. It now passes
  with `source used: …` or `source: …` (any case), a well-formed
  `[src: deps: <manager>/<package>@<date>]` citation (the citation gate still
  checks it against the watch table), or `not verified: no source`; a row
  with no source still fails, and the refusal names these forms. The
  `scanned — nothing substantiable` outcome also takes an en-dash or `--`.
  `resource used:` no longer passes for `source used:`. A `deps:` citation
  whose manager label holds a `/` (the npm label is `JS / TS`) is now
  verified against the watch table instead of being read as manager `JS`:
  every citation the snapshot emits verifies against it.

- The Full audit's documentary gate blames the step that introduced a blocker
  (KT-1306). A document no step targets (a tech-debt detail sheet, a workflow
  page) used to be charged to the founding step, so a resume re-ran the most
  expensive step for another step's file. Kronn now diffs the blocking
  diagnostics around each step (`.kronn/audit/document-blame.json`) and the
  final gate, and a resume, redo the introducing step; the baseline is taken
  before any write of the step, the cross-agent path's included, so what that
  path writes is charged to its step. A step is also blocked
  only by diagnostics absent before it ran: those already there are reported in
  a `documentary_preexisting` event instead of failing it.
- A doc's citations are no longer lost to a truncated marker, and a citation
  of an unknown kind is no longer judged as a file (KT-1311). The partial
  banner cut its reason at 240 characters, sometimes inside a quoted
  `[src: …]`, and the scanner then read the rest of the doc as one marker:
  no fingerprint was recorded, so drift went unseen. The banner now writes the
  reason with round brackets, and the scanner closes an unclosed marker at the
  next `[src:` or blank line and carries on. `[src: command: git log …]`
  (a kind on a closed list of non-file kinds: `command`, `shell`, `test-run`…)
  is unverifiable and counted in `unverified_count`, not a missing file, so
  relevance stops calling its section outdated. Any other word (`fil:`,
  `path:`, `source:`) is not a free pass: a path-like text is still verified as
  a file and is fabricated when missing, so the enforce gate keeps blocking it. Line references written in
  backticked prose are not re-anchored; only markers are (documented in
  `docs/conventions/agents-md-format-v1.md`).
- An ApiCall no longer masks a plugin's public config in the data it hands on
  (KT-1249). The base URL (`https://acme.atlassian.net`) was scrubbed as a
  secret since 0.14.3, so a Jira description reached the next steps with
  `***/browse/EW-1` links, and a PUT would have written them back broken. A
  config key declared `public` by a registry plugin (Jira's `JIRA_URL`) and a
  plugin's base URL when it is a bare origin (scheme, host, optional port, no
  path) are now left intact. Everything else stays masked, including any URL
  with a path (webhook URLs hide their secret there), whatever its key name:
  tokens, passwords, auth headers, the decoded Basic pair, every other config
  value, in the data, summaries, errors and logs. An imported bundle or a
  custom API cannot declare a value public. The URL decision is made on the
  raw text: a secret hidden behind dot segments (`…/SECRET/..`,
  `…/SECRET/%2e%2e`) no longer passes for a bare origin. A value declared
  public is checked too, even with no `/`: user info, query, fragment, `;param`
  and non-ASCII characters keep it masked (`https:user:SECRET@host`,
  `host;SECRET`).
- A review-wait timeout no longer locks the principal out of the review
  (KT-1293). The watchdog used to move the unreviewed delivery to `Escalated`
  while its alert told the principal to call `task_exec_review`, which only
  accepts `AwaitingReview`. The execution now stays `AwaitingReview`
  (`recovery_reason` `review_wait_timeout`, the clock disarmed so the alert is
  posted once): the principal can still approve (integration runs normally) or
  request changes (the worker gets the comment) on the unchanged delivery, and
  `task_exec_status` keeps naming `task_exec_review`. A total-duration deadline
  that expires on a delivered attempt takes the same road
  (`total_duration_timeout`, one alert, provider run left alone) instead of the
  silent `Escalated`. Because the row is no longer `Escalated`, an overdue
  review no longer puts the campaign in `AwaitingHuman` nor blocks scheduling
  (the escalated counts and `sync_campaign_human_gate` no longer see it).
- An audit step run through the ACP route runs instead of asking the human
  what to do (KT-1278). An ACP session has no system channel, so the context
  and the step reach the model as one message, and a step prompt that ended on
  a reference block (the runtime versions table, the briefing, the project
  rules, the detector signals, the linked repositories) was read by a small
  model such as Haiku as context to answer: it replied « What would you like
  me to help with? » and wrote nothing. Every step of every audit kind, the
  retries with citation feedback now end on a closing directive that names
  the step and its target file, says no human answers in that turn, and stops
  once the file is written. A cross-agent detection pass writes nothing, so it
  gets its own closing (answer with the findings block, write no file) instead
  of the step's « write the file ». A workflow step that declares read-only
  repositories no longer ends on that list either.
- The version watch no longer tells the audit a JS project is up to date when
  it could not look (KT-1279). A `package.json` without `node_modules` got
  `npm outdated --workspaces`, which prints `{}` and exits 0 without querying
  the registry, and that read « up to date » so the Renovate fallback never
  ran: the workspace flags are now passed only to an installed tree, and an
  empty answer for a manifest that declares dependencies but has none
  installed is the new `NotInstalled` status (incomplete, Renovate decides,
  listed as unchecked in the audit block). A Renovate package file with no
  resolved dependency (none listed, skipped, failed lookup) no longer
  finalizes as up to date either. The runtime pins also read a reusable
  workflow's `nodeversion` / `node_version` input (and its `default:`), a
  Jenkinsfile's `nodejs '…'` tool and node-versioned agent label, and a
  Dockerfile's `FROM node:<v>` / `ARG NODE_VERSION`; when nothing is parsed the
  audit block says « None parsed by Kronn » and lists the CI files present
  instead of « None found ». Review follow-up: a package npm lists without an
  installed version is flagged `declared_only` and shown as « not installed »,
  never as the version in place; a `node_modules` holding only `.cache` / `.bin`
  is not an install; a Jenkins label needs `node` / `nodejs` directly followed
  by a major (`build-node-1` is a host); a Dockerfile pin needs a leading digit
  and a multi-stage file marks its last stage as the runtime one; Renovate
  warnings no longer drop resolved updates.
- What a task worker starts ends with its dispatch, and Vite runs in its lane
  (KT-1266). A backend or a Vite started from the agent's shell tool ran in a
  process group of its own and kept listening on the lane's ports after the
  turn; the worker's processes now carry their dispatch id and every process
  carrying it is stopped when the dispatch completes, fails, is cancelled or is
  found dead, with the descendants that stayed in its session (what a shared
  daemon adopted in a session of its own is left alone). A pid is signalled
  only after its start time and its tag or session are checked again, so a
  reused pid is never touched. `frontend/node_modules` of a lane is a real
  directory of links, so Vite and vitest write their config bundle there
  instead of failing with EPERM on `node_modules/.vite-temp`, with no flag;
  the smoke check loads the config under the worker sandbox profile (it runs
  worker-written code), and the brief says how to recover.

- Cancelling an execution no longer resets its task to `todo` (KT-1267). A
  task whose work was integrated by hand (KT-1250's `3dcdbc892`) fell back to
  `todo` the moment its execution was cancelled, so the roadmap counted it as
  not started. The cancel now leaves the task status alone, whatever it is
  (`in_progress`, `done`...): the principal decides. The cancel result and the
  `task_exec_cancel` description say so, and that running the task again means
  setting it back to `todo` first (`task_update status=todo`); the launch
  preflight refuses any other status, so a cancelled `in_progress` task is no
  longer put back in the ready queue automatically.
- A task worker's lane build runs under the worker's sandbox profile
  (KT-1255). The first `cargo test --no-run` and the toolchain smoke check were
  started by Kronn as the host user, so a relaunch that rebuilt after the
  worker changed `Cargo.lock` or wrote a `build.rs` would have compiled
  worker-written code with the host's rights. They now run under macOS
  Seatbelt (Linux: bubblewrap), deny by default: writes only under the
  worker's write roots and the lane's own temp dir (no global `/tmp`), no
  outbound connection of any kind (loopback and Unix sockets included; only a
  loopback bind), Mach lookups limited to four named services (so no
  `launchctl submit`, `open` or XPC), and on Linux fresh network, PID and IPC
  namespaces with `/run` and `/tmp` emptied. A host with no usable sandbox
  refuses the build and says so, it never runs it unconfined: the first build
  and the smoke check are then recorded as failed and the worker launches cold.
  The probe also starts in a session of its own (`setsid`), with no controlling
  terminal, and the profile denies read, write and ioctl on every terminal
  (`/dev/tty`, `ttysNNN`, ptys, `/dev/console`) and grants no `pseudo-tty`: a
  `build.rs` cannot push keystrokes (`TIOCSTI`) into the operator's shell when
  the backend runs in a terminal.
- The principal's persisted validations run under that same sandbox (KT-1268).
  At integration, `cargo test`, `vitest` and the `cargo metadata` that sizes
  their target ran through Quick Exec as the host user in the worker's tree, so
  a changed `build.rs`, proc-macro, test or `.cargo/config.toml` ran with the
  host's rights. They now use the lane's profile and launcher (own session, no
  terminal, lane environment, process group killed on timeout): no write
  outside the worker's roots and the lane's temp dir, no connection, loopback
  included. A host with no usable sandbox — no mechanism, or a launcher such
  as `bwrap` that is missing or cannot apply its sandbox (a container) —
  refuses the validation naming that launcher, recorded as a failed validation
  and sent back to the worker, and never runs it unconfined. The lane's first
  build and the toolchain smoke check (KT-1255) go through the same detection,
  so on such a host they report that reason instead of `cannot start bwrap`.
  A validation that needs the network or a path outside the lane
  (a `git` write, an explicit `--target-dir` elsewhere) now fails there.

- A task worker's lane target (`target/wt-<lane>`) is removed with its clean
  worktree (KT-1256). It lives outside the worktree, so integration and
  cancellation never took it, and each one is a copy-on-write clone of the main
  target that turns into real disk once the main target is rebuilt. Kronn now
  stamps every lane it provisions with `.kronn-lane.json` (the execution it was
  made for) and only ever deletes a stamped lane: a `wt-*` directory without
  the marker (a human's or another tool's) is reported and never touched. At
  boot a stamped lane is removed only when its execution is finished and its
  worktree is gone; a finished execution's dirty, preserved worktree keeps its
  lane. A running Cargo build always refuses. `GET /api/maintenance/lane-targets`
  is the dry run (what is reclaimable, claimed, kept or not Kronn's, with
  sizes), `POST /api/maintenance/lane-targets/reclaim` removes the named lanes
  after re-judging each, and the boot report lists the same. Every removal is
  audited as `lane_target_reclaimed` / `lane_target_refused`.
- An approve that integrates now ticks the Definition of Done items it
  verified and stores their evidence on the item (the principal's
  `dod_verifications`, else the worker's own `dod_status`), so a task no longer
  reaches `done` with its DoD at 0/N while the evidence exists. A task with an
  unticked worker item is held BEFORE the git apply (the target does not move);
  the only exception is a KT-1254 `post_integration` live check, which an
  integration never ticks and which keeps the task open. `task_exec_deliver` and
  `task_exec_review` name the fields the backend requires (`tests_executed`,
  `reviewed_head_sha`, `dod_verifications`, the string version `"1"`), and a
  spawned worker's `tests_executed` schema is declared in the measured `TOOLS`
  literal.
- A project's `token_override` (a raw token) is no longer returned to a
  Kronn-launched agent: credential fields are stripped from every bridge-token
  response.

- A task linked to rooms of several projects is visible from each of them
  again (KT-1298, GitHub #248). One link to another project's room hid the
  whole task, so `plan_get` answered 403 in every room and agents duplicated
  the shared parent task. The links an agent cannot see are now left out of the
  task instead.

- The default-docs-root golden no longer depends on the day it runs: the
  compact date every step prompt opens with is masked like the dashed one.

- A Full audit installs its template from what the AI doc folder holds, not
  from the project's displayed status (KT-1204). An empty `docs/`, or a folder
  Kronn's docs left behind, read "template installed" and got no template, no
  anti-hallucination spec and placeholder prompts for missing files. An empty
  folder now gets the template, Kronn's own docs get the files they lack (never
  over existing ones), and a folder of human docs is refused before the run
  starts, with the same answer for the UI and for MCP `audit_launch`. A project
  documented in `doc/` or `ai/` is audited there instead of in a second
  `docs/` tree, and a legacy `ai/index.md` layout is asked to migrate first.
  The install records the folder as Kronn's in `.kronn.json` before step 1, so
  a first audit that crashed or was cancelled relaunches fresh without the
  folder question; a folder with Kronn's structural markers and a Full run this
  instance recorded for the project counts as Kronn's too.

- A native agent's reply to a joined CLI now reaches that CLI (KT-1201). When
  the room's agent answered a CLI turn without naming it, the reply had no
  target, and the bridge reported it as `withheld_by_routing` ("target another
  identity"): the CLI thought the agent silent for hours. The reply is now
  stored with that CLI as its target unless it names someone else, and the
  delivery treats an untargeted agent reply to a session's own message as
  addressed to it (`attention_required`). A native agent that writes
  `@claude` while a Claude CLI is joined (the author of the turn it answers,
  or the only one) now reaches that CLI instead of spawning a one-off Claude,
  which used to answer as if it were the CLI. A one-off agent is told it is
  not the joined CLI of its provider, whose turns it now sees labelled with
  the CLI alias. Joined CLIs need an MCP reload to load the new bridge.
- The MCP `audit_status` tool reports where a project's audits really stand
  (KT-1210). Its `latest` was the newest Completed run, so after a Cancelled,
  Failed or step-0 Interrupted run an agent read « Completed, nothing to
  resume ». `latest` is now the newest run of any status, next to
  `latest_completed`, `steps_to_redo` and `lease_orphaned` (launches refused
  until the cleanup action), read even while the tracker has a live entry.
  `GET /api/projects/{id}/audit-latest` returns these four fields.
  `audit_launch` takes `fresh` and `retry_steps`, the parameters the backend
  refusal already asked for, and refuses contradictory combinations before
  any call. The bridge is a long-running process: reload it to get the fix.
- An agent can open the images and videos it generated (KT-1202). They were
  stored in Kronn's data dir, outside the project the CLI agent is allowed to
  read, so its `Read` of its own picture failed. Generated media are now
  stored like uploads: the copy the UI serves stays in the project's main
  checkout under `.kronn/context-files/` (Kronn's data dir without a
  project), so removing a worktree never deletes it. When the agent runs
  elsewhere (a worktree, a project-less discussion's folder), it gets a
  git-excluded copy under its own `.kronn/context-files/` and that path in its
  prompt; a failed copy is logged and the original path given instead. Media
  already stored keep working: files are served from their recorded path.
- « Recréer les fichiers du template » now ends with a next step (KT-1203).
  The recreated files are raw templates, so they hold `{{PLACEHOLDERS}}`
  until an audit fills them. The result lists each doc that still holds
  placeholders, maps it to the audit step whose target it is, and offers one
  button that runs the partial audit for exactly those steps (same lease and
  saved briefing as « Mettre à jour »). Docs that no audit step targets are
  listed as such, with no button. If the docs entry itself was recreated, the
  project is back to `TemplateInstalled` and the result points to the full
  audit instead. The confirmation says that recreated files stay empty until
  those steps run. The project card shows the docs still holding placeholders,
  with the same action. The count comes from `GET /api/projects/{id}/drift`
  (`placeholder_docs`), so it survives a reload. It reads only the template's
  own files, and `TEMPLATE.md` templates are not counted.
- A stale-sections refresh that re-verifies a section without rewriting it
  now completes (KT-1207). It used to end Failed: the baseline stayed stale,
  the validation revoked at launch stayed revoked, and the validate gate
  refused the project until a whole 16-step audit ran. An `unchanged` step
  now counts as re-verified: the run ends Completed and its sections get a
  fresh baseline. Any partial run that rewrote nothing, stopped before its
  first write included, restores the `validated_at` it revoked. When no
  validation comes back, the re-verified sections get their own validation
  discussion. An interrupted refresh now keeps what it did: the baseline is
  merged for its done steps, and they get a validation discussion scoped to
  them, while the run stays Interrupted. A new « Vérifié, inchangé » button
  next to « Mettre à jour » marks the stale sections as still true without an
  agent (`POST /api/projects/{id}/drift/acknowledge`). It refreshes their
  checksum mappings, and their citation fingerprints when recorded, never
  rewrites a doc, takes the audit lease, and is refused to a bridge token.
- Tech-debt and cross-agent decisions now stick (KT-1208). Answering a
  cross-agent dispute card applies it under the project's audit lease:
  « dismiss » rejects the sheet, « keep » leaves it active, a refusal keeps
  it disputed, and the sheet's Kronn block, the step index and the central
  index say so instead of « human decision pending ». The project card shows
  the open disputes with a link to their discussion, and `validate-audit`
  refuses while one is open. Before a run Kronn snapshots the decided
  sheets; afterwards it puts back a rejected or accepted sheet the run
  deleted and any decision the run changed (a confirmed sheet the run
  deleted stays deleted, reconciliation reports it), and flags a new sheet
  that repeats a rejected or accepted one (same file, same problem). The
  cross-agent pass reuses such a sheet instead of minting an id, keeps the
  previous index's undetected rows, settled sheets and `owner="human"`
  sections, and reports a step that rewrote nothing as `unchanged`. The
  project badge and the health score count the same active sheets: rejected
  and accepted sheets and `_`-prefixed reports are left out of both. The
  Kronn task of a sheet that is rejected, accepted or removed is archived
  (annotated only when work on it has started). A partial refresh states, in
  its stream and its UI, that it runs single-agent when the briefing asks for
  the cross-agent audit.
- A favourite stays in Favoris while an agent runs or waits in it. From 20
  discussions on, a live pinned discussion moved to « À suivre » and left
  Favoris until the run ended. Favoris now lists every pinned discussion,
  live ones first with their indicator, and « À suivre » keeps the unpinned
  live and unread work, so each discussion has one shortcut row.
- Links inside project docs now open inside Kronn (KT-1200). A relative link
  such as `testing-quality.md` or `../tech-debt/TD-….md` used to go to the
  browser, which reloaded the app and opened nothing, since Kronn has no
  router. The doc viewer now handles every link itself. A link to another doc
  opens that doc in the viewer. The link is resolved from the current doc's
  folder, falls back to the repository root, and never goes above it. A
  `#section` link scrolls to the heading, since headings now carry slug ids.
  A link to a source file, with or without `:line`, opens the source viewer
  at that line. Web and `mailto:` links open in a new tab with
  `rel="noopener noreferrer"`. A link to a missing doc, or to a path outside
  the project, shows an inline message instead. A back button returns to the
  previous doc.
- Dialogs, drawers and click targets work from the keyboard (KT-1072). A
  shared `useDialogFocus` hook gives focus on open, keeps Tab inside, closes
  on Escape and returns focus to the trigger; it now covers the folder
  picker, the audit history drawer (now `aria-modal`), the API call log
  drawer, the tech-debt review and its source viewer, « À reconfirmer »,
  « Revalider l'audit » and the template reinstall confirmation. API call
  log rows and the doc viewer tree take focus and open with Enter or Space;
  the project card's validation, anti-hallucination and tech-debt badges are
  buttons, and the card header no longer swallows Enter or Space pressed on
  a control inside it. The audit history's sortable columns expose
  `aria-sort` and sort from a button, and the audit timeline announces each
  new step, not every tick, through a polite live region.
  The template reinstall confirmation is non-modal (Tab may leave it, only
  an Escape pressed inside closes it) and focus follows each step: the
  report's or the error's « Fermer » after confirming, then the open button.
  Escape in one of two side-by-side inline panels closes that panel. The doc
  viewer's source overlay is a modal dialog, the tech-debt review and its
  source viewer leave Escape to an IME composition or a control that
  consumed it, and one Escape in the commit detail closes it alone, not the
  viewer around it.

- One click on « Voir » in the pending-decisions banner now brings the
  decision card into view. It fired a single smooth `scrollIntoView`, aimed
  at the layout measured at the click; message rows use
  `content-visibility: auto` and take their real height only as the scroll
  reveals them, so on a long room it landed short and took up to ten clicks.
  The banner now uses the room's pinned navigation, which keeps the card
  centred until the rows above settle and stops on a wheel or touch. The
  asset inventory's « go to message » and the in-room search's
  previous/next had the same one-shot scroll and use the same pin.
- The linked-repos block of audit prompts and `docs/linked-repos.md` no
  longer claim that every Kronn-bootstrapped repo has a `docs/AGENTS.md`
  (KT-999): each entry states the entry point Kronn found in that repo
  (`docs/AGENTS.md`, legacy `ai/index.md`, README only, nothing, not checked
  for a URL, or path not found).

- Security: the citation verifier no longer marks a source outside the project
  `verified` (KT-1077). An absolute citation such as `[src: file: /etc/passwd:1]`
  used to pass on mere existence; it is now accepted only under a project root
  (the discussion's worktree, the checkout, a declared linked repo) and then
  jailed like a relative path, otherwise it is `outside_project`. Symlinks are
  resolved one component at a time without following one out of the root, so
  an existing and a missing file behind an escaping link get the same verdict:
  nothing outside the root is stat'ed or opened. A `[src: …]` marker quoted in
  inline backticks was skipped entirely; it is now verified too, green when it
  resolves, and counted as unverified (amber, never fabricated) when it does
  not, because docs quote the grammar itself that way (`[src: file: <path>:<line>]`).
  `docs/AGENTS.md` and the citation spec say exactly this.

- A stale-sections refresh launched after a Stop now runs (KT-1188). Like the
  Full audit, the partial pipeline clears a cancellation flag left by a
  previous run as soon as it holds the project lease, so a Stop nobody
  acknowledged no longer stops the next refresh before its first step.
- An audit no longer acknowledges the broken citations of a doc edited by hand
  (KT-1187). After a Full audit or a partial refresh, only the docs a step of
  that run proved it rewrote (its target, or a document its documentary
  repair rewrote) get fresh citation fingerprints. A doc changed outside the
  run keeps its record, so its broken citations stay « à re-vérifier » until
  a validation, an acknowledgement or a rewrite checks them. A doc no step
  wrote is no longer recorded by the run either.
- An audit error never stays on screen without a way out, and « Lancer
  l'audit » always starts from what exists (KT-1169). A launch that stops on
  an error, whether refused, cut off or offline, leaves a « Reprendre »
  banner in the timeline that replays that same launch. An unreadable
  timeline, recap or resume state says so with « Réessayer ». A refused
  acceptance keeps its form and reason. The server now refuses a launch
  without `resume_run_id` while the latest run can still be resumed, unless
  the request carries `fresh: true`, the confirmed « Relancer quand même
  tout l'audit » choice. A stale-sections refresh is refused in that case
  too. Bridge agents get the run id to resume. When the card cannot tell
  whether a run is resumable, launching waits, and a step retried alone
  never turns into a whole audit. On a documented repository no launch
  installs the template again. The states and their actions are listed in
  `docs/architecture/audit-run-states.md`.
- `PUT /api/projects/:id/briefing` is no longer ignored once
  `docs/briefing.md` exists (AUD-14): it writes the file, or removes it when
  the notes are cleared, before the database column the audit falls back to.
  The briefing injected into each audit step, full or partial, is capped at
  6,000 characters and ends with an explicit truncation marker that points
  to `docs/briefing.md`.

- A task execution's progress no longer exposes the raw name of the running
  tool (KT-1124). `task_exec_status` returned it in
  `TaskExecutionProgress.reason`, and an MCP name such as `mcp__github__...`
  reveals the server. The reason is now a tool category (`Read`, `Mcp`,
  `Kronn`...), stored as such and mapped at read time for rows written before.
  The tool transcript is unchanged.
- The `db-backup.md` cron recipe now creates the backup folder as `0700` and
  the copies as `0600` (`umask 077;`), with the `ls -la` result to expect
  (KT-1075). A copy holds the conversation history in clear.
- The audit UI no longer gets stuck (KT-1134). Every run state offers an
  action (see `docs/architecture/audit-run-states.md`). A first audit that
  stopped can be resumed from the validation phase, and an interrupted
  re-audit points validation to its failed steps instead of an unlinked
  discussion. Relaunching the whole audit over an interrupted run asks first.
  « Validation avec vous » is never « En cours » while an audit runs. A cancel
  the backend did not acknowledge stays « annulation en attente » instead of
  going idle. A cancel deletes only its own run's validation discussion,
  never an earlier run's. A lease whose run could not be settled is retried,
  then signalled with a « Débloquer » action wired to
  `/api/audit-runs/cleanup`, which now spares live audits. Validation agents
  are stopped when an audit starts and held while it runs, so they never
  write `docs/` at the same time as the audit.

- A file cited by an agent that exists only in an unmerged worktree of the
  project no longer shows as "not found" (KT-1184). Citation checks look in
  the main checkout first, then in the project's own worktrees (the folders
  under `.kronn/worktrees/` and the worktrees git registers for the repo,
  most recently modified first, symlinked entries ignored), with the same
  path jail and line checks. A path written with
  `.kronn/worktrees/<lane>/` always resolves in that lane, however many
  worktrees the project has. A path into another
  project's worktree is refused. Each stored source check gains an optional
  `origin` (`{kind: "checkout"}` or `{kind: "worktree", name}`); older rows
  without it read as checkout. In the message, a lane file gets its own
  neutral blue chip tagged with the worktree name, and its tooltip says it is
  present in that worktree but not merged yet. The footer counts it apart
  ("in a worktree"), and the detail panel lists it under its worktree. Red
  stays reserved for a file found nowhere. Lane files no longer count as
  fabricated in the lint report, so the `disc_append` receipt stops warning
  about them.
- The release body no longer mentions GitHub accounts by accident (KT-1179).
  Multi-agent syntax examples in the CHANGELOG (an `at` sign followed by an
  agent alias) were read by GitHub as mentions of real accounts, listed under
  Contributors and notified. `release_notes.py` now wraps every bare mention
  outside code, e-mail addresses and URLs in a code span, including one
  that follows a lone backtick. Real human contributors, listed at release
  time from the repository contributors API (bots dropped), stay mentions;
  the maintainer is the fallback when the lookup fails or returns nothing.


- The desktop app now applies the saved anti-hallucination mode at startup
  (KT-1149). Only the standalone backend armed it, so on desktop the setting
  was ignored until it was saved again in Settings. The arming moved into the
  shared startup config load, so both boot paths run it and cannot diverge.
- Creating an isolated worktree no longer edits the operator's checkout
  (KT-1125). It used to create or append to the project `.gitignore` to hide
  `.kronn/`, which left a new file or a modified tracked file in `git status`.
  The rule now goes into the repository's local `info/exclude` (the shared git
  common dir), once, and nothing at all when `.kronn/` is already ignored.
  The same holds for every other private path Kronn used to add to the project
  `.gitignore` (`.kronn/tmp/`, `.kronn/context-files/`, generated `.mcp.json`,
  `.kiro/`, `.gemini/`, `.vibe/`, `.ai/mcp/`, agent profile files, `docs/var/`
  on project status) and for the startup sweep over all projects.
  A `.kronn/` line that an older version already added to a `.gitignore` is
  left in place: Kronn never removes lines from your files.
- The legacy-docs check recognises the v2 template's `docs/AGENTS.md` again
  (KT-1172). It compared the first line with the template heading, but the v2
  file opens with `<!-- kronn:doc-version -->` comments, so a Kronn-managed
  `docs/` was taken for hand-written docs.
- After a Full audit, the central tech-debt index lists every TD sheet,
  including the ones the seven sub-audits wrote (KT-949). Bench runs had
  indexed 7 of 35, 6 of 37 and 13 of 57. Kronn now rewrites the
  `## Current list` table of `docs/inconsistencies-tech-debt.md` from
  `docs/tech-debt/TD-*.md`, without a model. Each active sheet gets one row
  with its title, area, severity and status, the dimension index that lists
  it, and a link to the sheet. Rejected sheets and accepted trade-offs are
  counted but left out of the table. A row written by hand for a TD that
  has no sheet is kept, and no sheet is deleted or merged. The table is
  rewritten the same way after each TD validation card. A
  `Dimension coverage` row that says `N/A` or `scanned — nothing
  substantiable` while sheets exist for that dimension now reads `findings`.
  The row names the TDs and keeps its previous outcome. A new `unindexed_td`
  warning reports an active sheet the index does not reach. The audit
  summary now counts the TDs of every sub-audit, not only the central rows.
  The sheets in `docs/tech-debt/` stay the source of truth.
- A second Full audit of a repository whose documentation is already up to
  date no longer fails in a loop (KT-1130). A step whose agent had nothing to
  change used to fail with "rewrote nothing", and "Reprendre" replayed it into
  the same failure, so the run never reached Completed. When every other check
  passes, the step now ends **Inchangé**: it counts as done, the run completes,
  a resume skips it, and the validation discussion lists these steps in their
  own section for the human to confirm. The timeline shows a neutral
  "Inchangé" badge and an info toast instead of a red failure. A target that
  still holds a placeholder, or that cannot be read, still fails. The outcome
  is stored on the step (`audit_run_steps.unchanged`, migration 245) and in the
  run's `step_outcomes_json`. A first audit of a blank repository also gets the
  anti-hallucination spec its `docs/AGENTS.md` links to, so the documentary
  check no longer blocks step 1. The outdated "no template to restore" advice
  is gone from the step-failure toast.
- A re-audit now re-checks the documentation it already wrote against the
  current code, instead of looking only for template placeholders
  (KT-1132). When the target of steps 1 to 7 is already filled, the step gets a
  re-verification prompt: check each fact and each citation against the code,
  correct what is false or stale, keep what is still true word for word,
  never touch `owner="human"` sections, and leave a still-accurate file as it
  is so that the step ends **Inchangé**. Before the agent runs, Kronn lists the
  target's citations that no longer resolve (deleted file, line past the end
  of the file) and hands them to the step. Such a document can no longer end
  unchanged: the step corrects it in the same run, or fails after three
  attempts, where it used to end unchanged and block the run at the final
  documentary check. A dead link or citation inside an `owner="human"`
  section is never handed to the agent and never blocks a step or the run,
  since no step may rewrite that section: it is reported as a
  `human_section_reference` warning naming the section, and the validation
  discussion lists it for the section's owner to fix. On a project already
  audited, the timeline's launch
  button reads "Revérifier la doc" and explains what it does before you
  start. A Full audit no longer writes `docs/var/` into the project
  `.gitignore`: it goes into the local `info/exclude`, like Kronn's other
  private paths (KT-1125), so an audit leaves your `.gitignore` byte-identical,
  or absent.
- `kronn dev` stops on Ctrl-C or TERM in every phase (KT-1145). Under bash
  5.2 the backend supervisor could drop a TERM that arrived while it expanded
  a command substitution, right after its Cargo build, and keep running. It
  also waited for a long initial build to finish before honouring the signal.
  It now uses no command substitution once its traps are set and runs the
  build in the background, so the signal stops the build at once.
- In a multi-agent room, an agent launched in parallel on the same message now
  knows who it is and who the message is for (KT-1153). Its prompt gives its
  room alias (`@codex`), the main addressee (the message's first target), and
  the sentences of the message that name it. It is told to answer in its own
  role, without taking over the main agent's or speaking for it, instead of
  "reply directly to the user". It also sees the whole agent thread under the
  message, replies to replies included, not only the direct replies. The
  deeper replies are capped at the 24 most recent and 24 000 bytes.
- An HTTP agent whose endpoint does not answer now fails in under a second
  with the VPN card, and the other agents of the turn start anyway (KT-1154).
  The start runs the KT-697 probe first (0.8 s budget, shared 30 s cache): a
  DNS, refused, TLS, invalid-address or connect failure refuses that agent
  alone, before any model call and without the runner's three retries. A
  timeout or a 5xx lets the run try, so a slow proxy is never refused. Off the
  VPN, LiteLLM used to show its card about 7 s after it was mentioned.
- A model the catalogue refuses before the start now leaves a System card in
  the discussion instead of a toast only. The card names the model and the
  cause (access denied, not found, gone from the catalogue, sign-in needed...),
  gives the date the catalogue recorded it, and the step that applies. The old
  "not found or access denied, choose another model" sentence is gone.
- The composer warns on the mentioned agent while you write: an endpoint the
  last probe could not reach, with the reason, or a model the catalogue
  refuses, with the date of that refusal. The probe runs when the set of
  mentioned agents changes, not on each keystroke
  (`POST /api/agents/reachability`).
- A Full audit no longer leaves its working files in your `docs/` (KT-1165,
  issue #231). The citation originals and the documentary optimization report
  now live in `.kronn/audit/`, which Kronn lists in the repository's local
  `.git/info/exclude` and never in your `.gitignore`, so `git add docs` picks
  up only documentation. Files an older version left in
  `docs/.kronn-citation-originals/` move there on the next audit, after a
  sha256 check of each one, and the old `docs/.kronn-document-optimization.json`
  is removed, as each audit writes it again.
- A full audit can now pass on a project made of documents (KT-1164, #226).
  A binary file (.docx, .pdf, image) has no lines, so it is cited by its bare
  path, `[src: file: Budget 2026.docx]`, and the documentary gate accepts that
  form. Kronn tells a binary file from a text file by its content, not its
  extension. A line on a binary file is refused with a message that says to
  drop the line; a text file still needs one. Percent-encoded links and
  citations (`My%20File.docx`) are decoded before they are resolved, and a
  path that leaves the project stays refused. The audit prompts, the repair
  messages and the citation spec now describe the same form.
- A native agent's `disc_append` during its own turn is checked to stay in
  that turn's thread (KT-1171). With no explicit `reply_to_message_id`, the
  post replies to the message that started its running job, so the other
  agents of the turn see it in their view of the thread. An explicit reply
  wins. A post from a joined CLI, outside a running job, or naming a job of
  another discussion keeps no inherited reply. The orphan reply seen in a
  0.14.3 room came from a backend older than this rule (KT-1151); new tests
  now pin each case.
- A Kronn backend started on its own `KRONN_DATA_DIR`, for a test or a bench,
  no longer rewrites the CLI MCP configs in your home directory (KT-1144):
  `~/.copilot/mcp-config.json`, `~/.codex/config.toml`, `~/.claude.json` and
  `~/.gemini/settings.json` are left as they are, and the log says why. The
  desktop app, `kronn start` and the Docker container sync as before, and so
  does a backend whose `KRONN_DATA_DIR` names the default data directory or
  that sets `KRONN_HOST_HOME`. `KRONN_HOST_MCP_SYNC=1` writes them anyway,
  and `KRONN_HOST_MCP_SYNC=0` still turns the sync off.
- The same isolated backend no longer writes your API keys into
  `~/.codex/auth.json` or `~/.gemini/settings.json` (KT-1162). "Sync agent
  tokens" and the OpenAI and Google override toggles answer HTTP 409 with a
  message naming `KRONN_HOST_HOME` and `KRONN_HOST_MCP_SYNC=1`, and change
  nothing. With `KRONN_HOST_HOME` set, both files are written under that home
  only; Codex used to ignore it outside Docker. The default instance syncs as
  before, `KRONN_HOST_MCP_SYNC=0` included, and "Sync agent tokens" now lists
  only the files it actually wrote.
- The Codex and Copilot syncs keep the MCP servers you added yourself. They
  used to replace the whole `[mcp_servers]` table and the whole
  `mcp-config.json`; Kronn now records the servers it wrote in
  `kronn-mcp-state.json` beside each file and replaces only those. Servers
  left there by an older Kronn whose MCP has since been deleted are not
  recognised as Kronn's, so they stay until you remove them.
- Mistral Vibe in Kronn can call Kronn's own tools again (KT-1158). Its
  permission request names only the call id, so Kronn refused every
  `disc_meta`/`disc_list` call, even with full access. Kronn now reads the tool
  from the update that announced the call. A call to another tool is governed
  as before. A refusal now says what was refused, why, and what the user can
  change. `disc_meta`, `disc_list` and `disc_load_other` refuse an unexpected
  argument and point to the right tool (`disc_meta` reads only the current
  discussion).
- An Agent step inside a foreach sub-workflow no longer crashes the backend
  with a stack overflow (KT-1161). In a debug build each nested workflow run
  takes about 1 MiB of stack, so a foreach child filled the 2 MiB default of a
  runtime worker before its Agent step started. The backend and desktop
  runtimes now give their threads 8 MiB, and the static tool catalogue is
  built once instead of on the stack at every Agent step.
- Automation and Planning no longer stall (KT-1148). Automation re-rendered
  in full on every workflow poll (every 3 to 10 seconds), and these renders
  kept the browser busy for close to a second at a time on a loaded machine.
  Both pages now re-render only when their own data changes. Planning starts
  its first load at once instead of waiting 180 ms for typing to settle. While
  a list or a detail loads, both pages show the spinning Kronn logo instead of
  an empty state or the old spinner. The database-size banner on Automation
  now reads the file size only (a few milliseconds) instead of measuring
  every table. That measurement took 1.7 to 2.4 seconds on an 11 GB database,
  and Settings still runs it, but on a connection of its own: it no longer
  holds up the requests queued behind it.


- A workflow's file and line limits could miss a file rewritten at the same
  size in the instant its git index was last written: on Linux the safety
  snapshot copied the index with a new date, so git trusted stale file data.
- `rustls` 0.23.46 fixes RUSTSEC-2026-0346 to 0349.

## [0.15.0] - 2026-10-10

### Upgrade notes

- Workflow Security settings saved before this version now apply as stored
  (KT-1043); nothing is unticked or disabled for you. Check the warning on
  each affected workflow's page. A workflow with "Sandbox (Docker)" ticked has
  every run refused on a native (non-Docker) install, its Cron and Tracker
  runs included. One with "Approval required" now waits for a human before
  every run: a Cron or Tracker trigger leaves runs waiting for approval
  instead of running unattended. One with "Max files" or "Max lines" is
  refused when its project has no directory or is not a git repository. A run
  that had already started when you upgrade is not paused for approval when it
  resumes (after a Gate, a quota wait or a restart), but it is refused by the
  sandbox setting, and newly set limits measure from the point it resumes.
- Cron and Watch triggers saved before this version are pinned to `UTC`
  (KT-1103, migration 242), so they keep firing at the same instants. A new
  trigger without a timezone follows Kronn's timezone instead: to write a
  schedule in local time, clear the `UTC` of an existing trigger and rewrite
  its hours (e.g. `5-19` UTC becomes `7-21` in Europe/Paris, with no rewrite
  at each DST change). `{{time.now}}` without `tz:` now renders in Kronn's
  timezone; add `|tz:UTC` where a template needs UTC.

### Added

- Kronn has a timezone (KT-1103): Settings > Server, an IANA name, by
  default the machine's zone (`TZ`, then the OS setting, then UTC; a Docker
  container reports UTC unless the compose `TZ` is set). Cron and Watch
  triggers without their own `timezone`, and `{{time.now}}` without `tz:`,
  use it. A local time the spring DST change skips does not fire that day;
  one the autumn change repeats fires once. The trigger editor shows the zone
  in use and the next 3 firings in it (`POST /api/workflows/cron-preview`).
  Tracker intervals stay in UTC.
  A run renders its dates in the zone it started under, through Gate,
  quota and restart resumes and in its child runs; a run pinned before this
  version renders in UTC. The desktop app applies the zone at boot too.
- Live Pages: a dataset can now be emptied, re-limited and deleted
  (KT-1104). `clear` is a publish write for every kind (time-series points
  deleted, snapshot set to `null`, collection to `[]`), also usable in a
  `PublishPageData` step without `value_from`. `PATCH
  /api/pages/{id}/datasets/{name}` changes `max_points` / `max_age_days` and
  prunes the existing points at once. `DELETE /api/pages/{id}/datasets/{name}`
  (MCP `page_delete_dataset`) is refused, with the list of references, while a
  workflow writes the dataset, the Page HTML names it or a Page button binds
  to it; a human can force it from the Page, an agent cannot. The data panel
  now shows each dataset's size, last write, writing workflows and whether the
  HTML names it, with Empty, Delete and limit controls behind confirmations.
  Changing limits and reading usage are human-only. The MCP catalogue stays
  within its byte ceiling (lowered to 85,341 B).

- « Ma Todo » ships with Kronn (KT-1030): a board Page (to do / in progress /
  done) over the planning tasks tagged `todo`, with add, edit, ⤒ ▶ ◀ ✓ ↺,
  tags, one discussion per task, and a chevron that shows a card's
  description as rendered Markdown. It is installed once at first launch,
  never again after you delete it, and never over a todo page of your own;
  the Pages sidebar offers to (re)install it. Its six workflows use only the
  new zero-token `TaskBoard` step and `PublishPageData` (no Python, no URL),
  arrive enabled, and no action is pre-approved: approve « todo-move » once in
  the Page's details to save a drag and drop without its card. A drop moves
  the card at once and puts it back with the reason if the launch fails. A
  first-view notice, dismissible, says the page runs without an agent, on
  Kronn's Tasks (Planning) and Workflows (Automation), and that any configured
  agent can adapt it and its workflows through Kronn's MCP tools (blocks, new
  statistics, a validation or sorting step).
  Editing a task writes only what changed, so a long description is never
  cut. Closing the notice is remembered by Kronn for that Page (a sandboxed
  Page has no storage of its own).
  Cards show tags as chips, a priority badge, a relative date, a description
  preview and the linked discussion; a search bar filters the board live by
  title, description or tag, ignoring case and accents.
- An open Page follows a publish at once (`live_page_data_changed` WebSocket
  event) instead of waiting for its 30-second refresh (KT-1030).
- A skill can belong to one project (KT-1128). "Nouveau skill" joins the
  Automation page's create menu, and a custom skill's sheet gets "Modifier";
  the form takes an optional project (the page's project filter by default).
  A project skill is a custom skill of the library carrying
  `metadata.kronn-project`: same file, same `custom-<slug>` id, so the run
  pins and every reference keep working. It is listed on its project's
  AI & automation tab as a project skill ("Dans Kronn seulement" until it is
  published) without becoming a default of its discussions. No other project
  offers it, in its discussions, workflow steps or tab. An agent launch of
  another project that names it is refused by name, before anything starts.
  The tab proposes the user's global skills before Kronn's built-in ones.
  `POST`/`PUT /api/skills` and the MCP `skill_create`/`skill_update` take
  `project_id`: absent keeps it on update, `null` (or `""` through the MCP)
  makes the skill global, and an unknown project is refused. A `skill:<slug>`
  reference resolves the project's own skill and its repository skill in the
  project scope (both at once is refused as ambiguous), then a global custom
  skill, then a built-in; another project's skill never resolves.
- A workflow Agent step loads the project's repository skills (KT-1128). A
  step may name a `repository:<project>:<slug>` skill, which a run used to
  drop without a word. The run pin (KT-1096) reads it as committed on the
  repository's default branch (the remote one when the clone has it) and pins
  it with the other skills: neither the branch the checkout is on, nor the
  run's worktree, nor a later commit changes what the step loads. A skill the
  pin lacks (another project's, not committed on the default branch, no longer
  used by the project, or a launch outside a run) stops the step by name. The
  step editor offers the workflow project's repository skills.

- Repository profile `kronn/project.toml` (KT-920, ADR-005 slice 7).
  Workflows read what is specific to a repository (validation targets, forge
  labels and rules, tracker statuses and transitions, delivery workflows) as
  `{{project.<path>}}` instead of hard-coding it. Kronn reads the file at the
  commit of the main checkout's default-branch ref, never from a run's
  worktree, so a pull request cannot change the rules of its own run, and
  pins what it read with the run tree, one snapshot per project: a resume or
  any child run sees the same values even if the file changes during a
  pause, and the pinned revision fingerprint covers them, as does a trusted
  Page action's approval: changing a profile value invalidates it, and the
  run it admits pins the snapshot that was checked. The schema is typed and
  refuses unknown keys, malformed files and anything that looks like a
  secret, without ever quoting the file in its error; a run that needs a
  missing key fails before its first step, naming it, and projects without a
  profile are unaffected. A completed Full audit drafts a starter profile
  when the repository has none and keeps it with the audit run, without
  writing into the checkout; the audit view shows it read-only with a Copy
  button. Schema and an example:
  `docs/guides/project-profile.md`.
- A workflow step now delegates a plan's subtasks without an orchestrator
  agent (KT-909). `DelegateSubtasks` takes a parent task, launches each ready
  subtask with the worker named by its `worker:<key>` tag, in plan order,
  within the step's concurrency and the plan's blockers, and waits on the
  executions' durable state with no model call. Each delivery is reviewed by
  the step's agent in one fresh, short session that sees the DoD, the diff and
  the worker's report, and answers approve, request changes, reassign or
  escalate. The diff is cut at 40,000 characters: an HTTP reviewer has no
  tool to read the worktree, so past that cut it does not review the whole
  change; Kronn applies the verdict and integrates approved work into the
  run's branch, validations included, through the existing review and
  integration code. The step ends with OK, or with ESCALATED, CONFLICT,
  BLOCKED, FAILED or TIMEOUT for `on_result` to route, and lists per subtask
  its status, integrated SHA, review rounds and cost. The step timeout also
  bounds a review in flight: a verdict that comes back late is kept, never
  applied or integrated past the deadline. Each review is recorded in the run's
  durable LLM-call count before it starts, so a restart keeps the cap, and
  a refused write ends the run before another review. A restarted step picks
  its campaign back up: nothing is launched twice, a verdict already recorded
  is applied without a new review, a reassignment interrupted midway is
  applied once instead of escalating, and boot recovery no longer wakes a paid
  principal turn in the step's room.
- Workflows can use a `Watch` trigger (KT-1099): on its interval, the
  scheduler polls a source with a GET through the API broker (an API
  configured in Kronn, or a saved Quick API; stored credentials, the API's
  default headers, guarded outbound HTTP) and creates a run only when the
  source changed. The stored ETag / Last-Modified go out as a conditional
  request, so a 304 costs nothing; a 200 is then compared by its validators,
  by a fingerprint of the body, or by a fingerprint of a JSONPath result, so
  volatile fields can be ignored. A poll creates no `workflow_runs` row: the
  validators, fingerprint and unchanged/changed/error counters live in
  `workflow_watch_state` (migration 237) and show on the workflow card, and
  three failed polls in a row show the workflow as failing. The first poll of
  a source records a baseline without a run. Each served project's admission
  of a change is recorded with its run, and the baseline advances only once
  every project has its run, so a change detected again (a restart before
  the poll was acknowledged, a project refused by its concurrency limit or
  preflight) runs once per project and never twice. A Quick API the trigger
  polls counts as a dependency: an agent's edit of it disables the workflow,
  it cannot be deleted while named, it travels with the workflow's export,
  and a human edit of it starts a new baseline. The run receives the triggering response as `{{trigger.body}}`
  (credentials removed, cut at 64 KiB) with `{{trigger.status}}`,
  `{{trigger.fingerprint}}`, `{{trigger.etag}}`, `{{trigger.last_modified}}`
  and, in JSONPath mode, `{{trigger.extract}}`. The trigger is editable in the
  wizard and through MCP `workflow_update`; as for any trigger, an agent's
  edit disables an enabled workflow until a human turns it back on, and
  `workflow_create_draft` defaults a Watch to one concurrent run. Watch
  intervals take five cron fields (at most one poll a minute).
- Cron and Watch triggers take an optional IANA `timezone` (KT-1099), so
  "7h–21h Paris" is `0 7-21 * * *` with `Europe/Paris` and follows the DST
  change. Without one the schedule stays in UTC, as before, and the editor
  says so. On the change days, a local time that does not exist (spring) does
  not fire that day, and a repeated one (autumn) fires once, at its first pass.
- Workflow tools now say whether a saved workflow can start (KT-1138). Every
  create, update, import, read and bundle returns a structured readiness
  verdict (`readiness` in the API envelope, `kronn_readiness` first in agent
  tool results, `readiness` in the bundle response): `ready` plus each blocker
  with its workflow, step, rollback flag, kind (validation error, misconfigured
  step, human approval, unsafe interpolation, missing child, cycle, collection
  error), the runtime reason, the action and whether only a human can lift it.
  It covers sub-workflows, triggered workflows and every `on_failure` chain,
  and reads the run's own validators (the Exec allowlist, path and
  irreversible-operation refusals of the main and setup lines now live in
  functions shared by the run and the verdict; a line with a template is left
  to the run). `GET /api/workflows/{id}/readiness` and the new
  `workflow_validate` MCP tool return it on demand; `workflow_list` keeps the
  `misconfigured_step_count` and `unsafe_step_count` it used to drop, zero
  included, and adds `blocker_count` and `human_approval_count` (the misconfigured
  count now includes rollback steps). Saving or enabling is no longer presented
  as readiness, and `ready` means no known refusal, not a guaranteed run. Agents
  still cannot approve a line, pin a script hash or clear its provenance
  (KT-1017): the `workflow-architect` skill and the manuals tell them to fix
  what they can and to list each pending approval to the human. In the
  workflow view, a line that only lacks a human approval is no longer described
  as a dangerous interpolation; it offers "Review and approve", and blocked
  sub-workflows and rollbacks are named. The Exec step schema explains the
  code/data split and the approval agent-written lines need.
- Runs that change nothing are marked, hidden and purged fast (KT-1100). A
  successful top-level run is stored with `outcome: no_op` when every step
  declared or proved that it changed nothing: an Exec step prints a
  `KRONN_NOOP` line, an Agent step puts `"no_change": true` in its envelope,
  and Kronn infers an identical Page publish, a `GET`/`HEAD` call, a Collect
  step made of Quick API reads and the pure data steps. Anything else, a
  worktree, a preserved branch, a dataset write that changed content, a
  recorded non-`GET` call or any row pointing at the run, keeps it `changed`.
  The outcome is returned by the run API and by MCP `workflow_runs` /
  `workflow_run_get`. The run list hides these runs by default
  (`hide_no_op=true` on `GET /api/workflows/{id}/runs` and `/runs/count`),
  offers "Show runs without changes (N)", and folds a streak of them into one
  greyed row, "N runs without changes since HH:MM". A no-op run keeps the
  first 2 000 characters of each step output and is deleted 24 h after it
  finished by the existing run retention pass. A workflow can carry its own
  retention (`retention: {no_op_hours, success_days, failure_days}`, editor
  card "Run retention", `workflow_update`), which overrides the global
  windows per class; `0` keeps forever. Runs that own a worktree or that
  something references are never deleted. Retention is human-only on a
  stored workflow: an agent's `workflow_update` refuses a changed
  `retention`, and a `kronn/` re-import keeps the stored one.
- Multi-agent discussions now say who is launched and how (KT-1109). While a
  draft names several agents, the composer shows "N agents launched in
  parallel" with one chip per agent, and the sent message's routing line adds
  "N in parallel". When the first named agent is told to delegate to the
  others ("@opencode lance @codex et @claude", "ask", "demande à", "fais
  juger par"…), sending first asks whether that agent should orchestrate
  them. Orchestrating attaches the other agents to the discussion
  (`attach_agents` on `PATCH /api/discussions/{id}`, which never dispatches
  them and is refused to agents' bridge tokens) and sends the message to the first agent alone, which hands off with
  the existing `kronn:handoff` marker; the routing line then reads
  "orchestrates @codex, @claude". The choice is offered only when agent
  collaboration is on, warns when the paid handoff limit is below the number
  of delegated agents, and launching everyone in parallel stays one click
  away. The answer is bound to its discussion and draft: editing the text,
  switching discussion or cancelling while the attachment is pending sends
  nothing, and only the first choice taken runs. A native reply that names an agent in prose without launching it now
  carries a discreet note saying so and why: already scheduled on this turn,
  or a plain mention with no handoff.
- The orchestrate-or-parallel choice is also offered when the first named
  agent is given a role or job over the others (KT-1152): "@opencode tu es
  juge des blagues de @codex et @litellm", "compare les réponses de",
  "arbitre entre", "you are the judge of", "eres el juez de", "评判"… The role
  must reach the next agent within one clause, so a plain list, a parallel
  ask ("@a et @b donnez votre avis") or "@a compare X, @b aussi" still
  launches everyone in parallel without asking.
- The configuration assistants (custom API plugin, workflow and Quick API
  ApiCall step) keep their conversation when closed instead of deleting it
  (KT-1111). Each one is created and filed in one transaction as an assistant
  conversation linked to the plugin or the step it configures (migration 226,
  `assistant_conversations`; `POST /api/discussions` takes an `assistant`
  context). It shows in a new Assistants section of the discussion list rather
  than in Recent or the project tree, and the global search finds it. The plugin
  form and the ApiCall step list their "Assistant conversations" (date, agent,
  whether the last proposal was applied); "Resume" reopens the same
  conversation in the assistant, and deleting one is an explicit, confirmed
  action. Conversations started before a plugin, workflow or Quick API is saved
  are attached to it on save, and stay attachable after a failed save: the
  browser records them as owed to the saved plugin or step (by conversation id,
  never by name), which lists them and attaches one on resume. Without browser
  storage (disabled or cleared), such a conversation stays reachable from the
  Assistants section but is no longer reattached to its plugin or step on its
  own. A saved ApiCall step is known by its durable id, so renaming it keeps its
  conversations. Every write into an assistant conversation (its creation, user
  messages, agent replies and streamed checkpoints, edit-resend and revisions)
  masks the stored credentials of the linked plugin, common token shapes, and
  the form values the assistant names with a message: those are held in memory
  only, per dispatch, until that dispatch's reply is written or the dispatch is
  over (a queued or running one keeps them however long it lasts). The assistant
  masks them on display too. A custom API's literal header values
  reach the agent only for known non-sensitive headers or `${ENV.*}` references
  (KT-1041). The logical export (v7) carries the links; older archives still
  import. The new routes (`GET /api/assistant-conversations`,
  `PATCH /api/assistant-conversations/{discussion_id}`) are not open to agents'
  bridge tokens. Conversations deleted by earlier versions cannot be recovered.
- A plugin's API can now be limited to chosen agents (optionally one model
  each), to local models only, or blocked, as a whole and per endpoint, from
  the plugin's Access tab (KT-1026). Under a policy the broker is strict: only
  declared endpoints (the spec's and the policy's) can be called, with exact
  method and segment matching (a placeholder keeps the literal text around it,
  so `report-{id}.json` never opens `private.csv`; malformed braces are
  refused), so `/blocks/{id}/children` no longer reaches what a rule on
  `/pages/{id}` protects; an encoded slash, a dot segment or a path leaving the
  base URL is refused. Every request the call sends is re-decided: each next
  page and each redirect hop, including one that turns a POST into a GET. The
  decision uses the identity Kronn issued at launch (the bridge token carries
  the agent and its model; a native agent's tools are told the model the
  runner actually sends), never the request; a call without a token is an
  agent with no identity. "Local only" means an Ollama model on a loopback host
  that is not a cloud model, in a discussion whose agents are all local (a
  joined CLI counts as remote), or a workflow whose Agent steps all are,
  rollback steps included, read from the definition the run pinned (a run
  with no readable pin counts as an unknown, hence remote, audience; so does
  any step type that may hand data to an agent Kronn cannot name, including
  ones added later). Requests and rules are compared in one canonical form:
  an encoded unreserved character is decoded (`/users/%6De` is `/users/me`),
  other escapes take uppercase hex, an ASCII character the URL escapes in a
  path (space, quote, angle brackets, backtick, braces) is escaped, and a
  non-ASCII character (a Unicode space included, never trimmed) is its UTF-8
  escapes, as the request URL is sent. A rule holding a control character
  (which the URL drops or escapes) is refused, and a stored one makes the
  plugin refuse every call until it is fixed. A rule is stored in that form, and two rules that reach the same
  form are refused. Workflow ApiCall, BatchApiCall and
  CollectApiData steps, Quick API runs and the MCP `api_call` all pass the same
  gate, before any token exchange or outbound request; a refusal names the
  rule and no secret. The API context, `mcp_list` and `api_endpoints` show each
  plugin's and endpoint's rule. Only a person sets or widens a policy
  (`PUT /api/mcps/servers/{id}/access-policy` is not open to bridge tokens). A
  plugin without a policy behaves as before. The `api_call` description no
  longer claims undeclared paths are refused when they are not. Database
  exports move to v7 and carry the policies; an older export keeps the local
  ones. On a hybrid plugin the panel says its MCP connection keeps its own
  access, outside this restriction.

- A Live Page action can run without its validation card once a human has
  approved it from the Page's details (KT-1029), for example moving a card
  between columns of a Todo page. Only workflow actions whose steps are all of
  a type known to run no agent (any other or future type is refused), without skills,
  profiles, directives or Quick Exec data sources, without a typed or
  project-environment value and in the Page's own project are eligible; the
  panel says why the others are not. The approval is bound to a fingerprint of
  the action block, the Page's project and the workflow's shared revision
  identity, and falls for good, with a visible notice, as soon as the block
  changes or leaves the Page, or the moment its workflow or one of its Quick
  APIs is written, disabled or deleted, even if the change is undone. Each
  trusted launch needs a proven live click, runs only under the approval it
  was claimed with, and its run is admitted, created and pinned to the
  approved definition in one transaction, so a later edit or revocation never
  makes it execute anything else; it is rate-limited per row and per action
  and appears in the button's history. Withdrawing an approval is one click and applies to the next click.
  Neither the Page nor an agent can approve: the routes are outside the
  bridge-token list and refuse an agent identity; `page_get` shows agents which
  actions are trusted.
- The waiting reply bubble now shows what the agent is doing from the first
  message on, for every agent (KT-1108). Before the first word it lists the
  real startup phases with their times: a native ACP runtime being launched,
  `initialize`, `session/new` while the project's MCP servers start (with
  their count), model selection, a Claude or Codex CLI starting with its own
  MCP servers, then the prompt sent and the wait for the model. Once the model
  works, the phase follows it (thinking, using a tool, writing) and an
  expandable list shows its tool calls by category, as in the audit Details
  panel. When the agent is silent, the bubble counts down the inactivity
  delay in force (a startup phase's own bound, the model's delay, or a tool's
  wider one), and a stop by Kronn is announced in the same bubble. Every phase
  comes from the code path that observed it; frames carry categories, counts
  and durations only, never a tool's name, a path, a URL or agent text. They
  travel on the local WebSocket only, coalesced per run (a phase or tool change
  at most every 0.5 s, a mere sign of life at most every 5 s), and a frame
  older than the one shown, or one after the run stopped, is ignored. A page
  opened or reconnected mid-run reads the runs in progress from
  `GET /api/discussions/{id}/run-progress` (not open to agents' bridge
  tokens); reading it never restarts a run's silence. A reply always shows its
  latest attempt, and a run is shown only in the bubble of its own dispatch or
  turn. HTTP agents (Ollama, LiteLLM, OpenAI-compatible) report each request
  with its first-token deadline (each retry attempt with its own, no countdown
  during the backoff), the wait for the model's next answer after a tool,
  reasoning and keepalive chunks as activity, a Kronn tool from the moment it
  starts, and their own inactivity stop. A streamed HTTP run now owns its
  silence bounds the way an ACP run does (first token, then a fresh bound once
  the headers come, then each chunk), so the discussion and workflow
  consumers no longer arm a second text-only timer on it; the global deadline
  still holds.
- HTTP agents (Ollama, LiteLLM, NVIDIA, custom connections) can find, create
  and update Pages: `page_list`, `page_get`, `page_create`, `page_update_html`
  and `page_add_dataset` join their native catalogue and call the same handlers
  as the MCP bridge, within the same scope: project-less Pages and the current
  project's Pages, never another project's. A discussion agent gets them in
  the full catalogue (or in the `pages` family with `KRONN_TIERED_TOOLS=1`); a
  workflow Agent step gets them too, while Planning mutations stay out of its
  catalogue. Asked to find a Page, create one and draft the workflow that
  feeds it, a local `qwen3.8:27b` did all three; the workflow published to the
  new Page on its first run.
- Before a multi-agent discussion or room starts, Kronn checks every selected
  agent in parallel without calling any model (KT-1107): installed, full access
  on for the native ACP agents, signed in where the CLI has a status command
  (`claude auth status`, `codex login status`, `kiro-cli whoami`), and, for the
  native ACP agents, a real `initialize` + `session/new` with no prompt, in the
  project directory, so a project MCP server that blocks the start is caught
  within the launch's own 90 s bound. The form shows ✅/❌/❔ with the reason;
  if an agent is not ready, nothing starts until you fix it, remove it, or
  launch anyway, and the room shows the same state in a compact notice. Results
  are cached for 3 minutes per agent and project, and dropped when the agent's
  settings, full access, key or the project's MCP servers change. A check that
  cannot be made without the model (OpenCode, Gemini, Copilot and Vibe sign-in)
  is reported unknown, never ready. `POST /api/agents/readiness` is not open to
  a launched agent's bridge token.
- Settings → Agents shows the command Kronn actually runs for each agent (the
  installed CLI's path, or the `npx` command it falls back to) and the version
  that command reports, with a warning when it is the `npx` fallback. A run
  that falls back to `npx` records the command and version in its provenance,
  never in the agent's output.
- A Live Page's slug can be renamed: from the slug pill in the Page header
  (with a preview of the new link), through `PATCH /api/pages/{id}` with
  `slug`, or by an agent with `page_update_html({page_id, slug})` (MCP or
  native tools). The new slug
  follows the creation rules (lowercase ASCII, unique across all projects). The
  former slug keeps opening the Page, so links, workflow steps and API calls
  that name it still work, and it stays reserved for that Page until the Page is
  deleted: no other Page, import included, can take over its old links.
  Exports name the Page by id where a workflow still used an old slug, so the
  bundle imports cleanly (KT-1098).

### Changed

- "Invite" in a discussion now copies the `kr-join-…` token alone as soon as
  it is minted, and the modal says so (KT-1146). Three tabs replace the "Full
  handoff" checkbox: Token only (default), Simple instruction and Detailed
  instruction, each with its own copy button. When the browser refuses the
  clipboard, the modal says the copy failed and leaves the text selected for a
  manual copy. The token itself is unchanged. The copy is started inside the
  click, so the desktop app's WebKit view accepts it even when minting is slow.
- A task description in Planning, and in the discussion plan panel, now shows
  as rendered Markdown by default, with the same safe renderer as discussion
  messages (no raw HTML, safe links), instead of raw source (KT-1137). A "Raw"
  switch at the top of the block shows the source, where it can be edited in
  Planning; the chosen mode is remembered in the browser. Switching never
  drops an unsaved edit, and saving is unchanged.
- `{{previous_step.data…}}` and `{{steps.<name>.data…}}` no longer read an
  older step's data after a step that produced no envelope (KT-1105). To read
  an earlier producer, name it with `steps.<producer>.data`, which works as
  long as that producer has not been re-run without an envelope.
- The "Run without confirmation" panel of a Page is now one collapsed summary
  line, for example "4 to approve · 1 approved · 22 not eligible" (KT-1141).
  "Details" opens the list: eligible actions first, with their approve and
  withdraw controls, then the others grouped by reason, each group collapsed
  with its count. The browser remembers whether you left it open. Approving
  and withdrawing work as before.
- Kronn's built-in skills are now listed apart from the user's (KT-1140). On
  the Automation page's Skills cards and on a project's AI & automation tab,
  the skills in use split into "Skills Kronn" and "Mes skills" (custom,
  project and repository skills). Both screens use one shared rule and the
  same badges: "Projet", "Dépôt" and "Pas synchro". "Pas synchro" shows only
  on the project tab, the one screen that knows the sync state. Unused skills
  stay folded below, as before.
- A pull request page now lists only real CI results (KT-1159). Adding a
  label or editing the description no longer starts CI Tests and CI Build,
  whose skipped jobs used to hide the results of the run that really tested
  the change. Those events start CI Verdict instead, which publishes only
  `ci-quality-gates` and `ci-build-gates`, repeating the verdict of the run
  for the same head and base. A label added after a push re-runs that run, so
  its real results appear. CONTRIBUTING explains which checks to read.

### Fixed

- In a multi-agent room, a native agent that posts through MCP during its own
  run no longer starts agents a second time, cancels itself or runs out of turn
  (KT-1151). Its post now belongs to its turn: it replies to the message that
  started the turn and carries the turn's job. Agents already scheduled on the
  same human message are not started again. The bridge sends the turn it was
  launched for, and Kronn checks it against the running job. After a restart,
  the agent's own post no longer cancels its turn, but a newer human message
  still does. Turns in one discussion now run in the order of their messages
  (then creation). Before, whichever turn won a race ran first.
- Under Vibe, Kronn's bridge now knows its discussion: `disc_meta` no longer
  fails with "no disc bound" (KT-1082). Vibe starts MCP servers without its own
  environment, so Kronn declares the discussion id and backend URL for the
  bridge in `session/new`. The bridge token and a workflow step's capability
  are not declared, because Vibe saves that declaration in its session files:
  they go in an owner-only file (mode 0600, in a 0700 directory) that the
  declaration names and that is deleted when the session ends. The other
  native agents are unchanged.
- A workflow Agent step on OpenCode, Vibe, GitHub Copilot, Gemini CLI or Kiro
  whose full access is off now fails at once with
  `native_full_access_required` and a message naming the agent and the fix
  (KT-1086). It is not retried, not read as a quota limit, and the
  `on_failure` chain still runs. The workflow's readiness check lists it as a
  blocker before the run, and the step's agent picker badges such agents
  "Needs full access" until the setting is turned on.
- Kronn's action card names the row in words a Page gives it (KT-1030). A
  Page can add `data-kronn-binding-labels` next to `data-kronn-bindings`; the
  card shows those labels instead of raw selectors such as
  `__col_in_progress__`, with the selectors still in the tooltip and in the
  resolved values. Labels are display only: they never reach the server, and
  the action block and its trust approvals are unchanged. « Ma Todo » labels
  its moves in four languages (task title, position, column). In a narrow
  column the card now puts its title on its own line and wraps the row
  instead of cutting it.
- `agent_list` no longer reports a named HTTP connection as reachable just
  because an address is saved (KT-697). Each connection now gets a short
  network probe (an unauthenticated `GET /v1/models`, 3 s max, all connections
  in parallel, results cached 30 s). A connection whose host does not resolve,
  refuses, times out, fails TLS or answers 5xx is `reachable: false`, not
  `available`, with the `endpoint_unreachable` code the legacy LiteLLM family
  already used. A new `connectivity` field tells `verified`, `unreachable`
  (with `unreachable_reason`: `dns`, `refused`, `timeout`, `tls`,
  `http_status`, ...) and `unverified` (no probe, or a result older than 60 s)
  apart. The connection stays listed with its id and media slots either way.
  The field never contains the address or a credential.
- The desktop app no longer blocks allowed third-party players in Live Pages
  by its own headers (KT-1123). It sent
  `Cross-Origin-Embedder-Policy: require-corp` and
  `Cross-Origin-Opener-Policy: same-origin` on every response, so the webview
  refused any frame whose site does not opt in to that policy, whatever the
  allow-list said. Both headers are gone, as in Docker, which never sent
  them; the frame policy (`frame-src`) is unchanged. They only made
  `SharedArrayBuffer` available, so the local voice workers now run on a
  single WASM thread in the desktop app, as in Docker. Proven: in a native
  macOS WKWebView, a synthetic player without COEP/CORP is blocked under the
  old headers and loads without them, and text-to-speech still produces
  audio without isolation. Not yet checked: the packaged app, a real player
  (YouTube…), Windows WebView2. Local speech-to-text currently fails in
  WKWebView with or without these headers (KT-1143), unrelated to this change.

- The `kronn-internal` MCP bridge no longer hangs on a large request
  (KT-1139). A `workflow_update` of more than 256 KiB, such as a 1 MiB
  workflow, killed the bridge's input reader, and every later call waited
  forever. A request may now carry up to 8 MiB. A larger one is refused with a
  `request_too_large` error that runs nothing, and the connection keeps
  working. If the reader stops on an unexpected error, the process exits
  instead of hanging. The limits are listed by `bridge_info` and in
  `initialize`. Large workflows are now edited one step at a time:
  `workflow_get` takes `step_name` or `step_index` to read one step, and the
  new `workflow_update_step` changes one step through the same save as
  `workflow_update`, with every authorship, approval and enable rule unchanged.
  If another save changed the workflow after the edit read it, the edit is
  refused with a conflict and nothing is written.
  See `docs/operations/mcp-servers/kronn-internal.md`, "Transport size
  contract".

- The header of a Page in the Artifacts view no longer puts the Page id under
  the "Open in new tab" button (KT-1141). The id stays with the title and
  ends in an ellipsis when space runs out; the buttons share one height and
  wrap onto their own row when the view is narrow, and below 480 px "Open in
  new tab" shows only its icon.

- A CLI listening in a room with `disc_wait_for_peer` no longer goes deaf
  between polls (KT-703). The bridge slept the server's pacing delay after
  each quiet 15-second poll: 40 s while a human was active, up to 480 s in a
  quiet room. A message posted during that sleep waited for the next poll,
  so after a calm period a reply could take more than 8 minutes while the
  session still looked present. The bridge now starts the next poll right
  away, so it listens continuously and a new message arrives within one poll.
  The server's pacing values are unchanged. A CLI reading a wake result is
  also no longer told to rotate its session in a shared room. The
  `session_budget` verdict now appears only in a delegated task's execution
  room, where rotating is the intended response. In a shared room, it had
  been read as an order to stop listening.
- On macOS, the `caffeinate` that keeps the Mac awake during a run no longer
  outlives Kronn (KT-1127). It is now started as `caffeinate -i -w <backend
  pid>`, so macOS ends it when the backend exits, however it exits (crash,
  SIGKILL, update, desktop quit, normal exit while a run holds the lease).
  Before, an orphaned `caffeinate` stayed alive forever and the Mac never
  idle-slept again. It also no longer inherits descriptors the backend itself
  inherited without close-on-exec.
- The workflow Security settings now take effect (KT-1043). They were saved
  but nothing read them. "Sandbox (Docker)" refuses to start a run outside a
  container. "Approval required" pauses each run before its worktree, its
  hooks and its first step, until a human approves or rejects it from Kronn;
  an agent's bridge token cannot decide it, and a sub-workflow child with this
  setting fails instead, since it cannot pause. "Max files" and "Max lines"
  compare the run's working tree, by content, with its state before the
  workflow's hooks ran (changes already there are not the run's; hook changes
  are). The run is measured after each step, its declared artifacts included,
  and once more after the `after_run` hook. Files git is told to ignore changes
  to (assume-unchanged, skip-worktree) are still measured, deletions
  included; a flagged path already missing when the run started (a sparse
  checkout) is not counted. The step that goes
  past a limit fails and the run stops there for good: no quota wait, no
  `on_failure` chain, changes kept for review. Such a stop in a sub-workflow
  ends its parent the same way, and a foreach dispatches no further item. A
  step's `---STATE:` output can no longer write Kronn's own `__kronn.*` run
  state, and a recorded starting state that cannot be read stops the run
  instead of being taken again. These limits need a git working tree; without one, or without a
  project directory, the run is refused. The editor and the workflow page say
  which stored settings this host would refuse. An agent that loosens these
  settings on an enabled workflow disables it, as for any other execution
  change.
- Unticking every Security option in the workflow assistant is now saved
  (KT-1044). An all-cleared panel used to send no settings, so the old ones
  came back on reload.
- The reply bubble's Logs panel follows the same no-leak rule as the run
  progress (KT-1120). A tool call is logged by its category only (`→ Read`
  when it starts, `✓ Read` when it ends), never by its name, input, file path,
  URL or command. Kronn reduces the line before sending it, so the client never
  receives those details. When the agent writes to its stderr, the panel shows
  a fixed `⚠ Diagnostic` notice once, never the text: it can name paths and
  URLs. A failed run's error message still carries that text, and the tool
  calls recorded in the transcript are unchanged.
- A `PublishPageData` write fed by an `Exec` stdout no longer publishes a
  truncated document (KT-1105). An `Exec` step a publish reads now keeps up to
  2 MiB of output instead of 100 KB; a stdout cut at that limit, or one that
  looks like JSON but does not parse, fails the publish step with an explicit
  message and the Page keeps its previous data. A JSON stdout is stored as the
  JSON value rather than a string (pages that `JSON.parse` a string keep
  working). The Exec envelope now flags `stdout_truncated` and
  `stderr_truncated`, and Exec output is scrubbed of the project's GitHub
  token by value.
- `Exec` and `ApiCall` no longer read a whole command output or JSON response
  into memory before cutting it (KT-1047). An Exec step drains stdout and
  stderr as they come, keeps its limit plus a small margin and counts the
  rest, so a command writing tens of MB stays bounded and its output ends with
  the truncation marker. An ApiCall JSON response is read chunk by chunk and a
  body past 16 MiB fails the step with an explicit message instead of being
  loaded; an error body is read only as far as its excerpt needs.

- A workflow run now executes only the revision it started with (KT-1096).
  Its first execution freezes the workflow and every Quick Prompt, Quick API,
  sub-workflow, skill, directive and profile it can load, sub-workflows' own
  dependencies included (migration 227). Gate and quota resumes, restarts,
  rollback steps, sub-workflow children and BatchQuickPrompt fan-out (chain
  prompts included) read that revision, so an agent's edit made while a run
  is in flight never reaches it. That covers the skills, directives and
  profiles a fan-out child starts with (a pinned run gets them inline in its
  prompt, never through the shared native skill and profile files a project
  sync can rewrite mid-turn),
  the `ref:` targets and `{{ref:…}}` values the run resolved, and a rollback
  Agent step's Quick Prompt. The edit still disables the workflow for the
  next runs, and a resume of such a run still needs a human. A dependency
  deleted during the run fails its step with a message naming it. A run whose
  workflow an agent's change disabled between its launch and its start does
  not start. A run started before this version is pinned at its next
  execution.
- A workflow run that ends partial, fails, is cancelled or is stopped by a
  guard no longer deletes a worktree holding uncommitted or untracked work,
  in itself or in a worktree created inside it, and neither does the boot
  purge of finished runs (KT-1096). The worktrees and their branches stay,
  the run's last step says where, and a later start removes them once clean.
  A clean set is removed without `--force` and never forced: when git
  refuses (work written after the check, a submodule), it is kept with the
  reason. A fully successful run still discards what it left
  uncommitted, as before: once every step finished, those files are its own
  scratch.
- A Gate with `gate_checkpoint_before` no longer commits the operator's
  checkout (KT-1042). The checkpoint commit is taken only in the run's own
  worktree (workspace isolation). In shared mode no checkpoint is taken and
  the Gate message says so, where Kronn used to `git add -A` the project
  directory and commit the operator's unstaged and untracked work on their
  branch. The checkpoint records the work under review: "Request changes"
  re-runs the target on top of it, after checking that the worktree is still
  exactly that commit. It no longer runs `git reset --hard`, which could only
  discard commits made by someone other than the paused run.
- The anti-loop guards of a workflow run no longer restart from zero at
  every resume (KT-1046). Step visits (`loop_detection_max_revisits`, and
  `{{iter.<step>}}`), the fires of each capped Goto edge, the total iteration
  safeguard and the `max_llm_calls` count are stored on the run. They carry
  over a Gate decision (approve or request changes), a quota wake-up and a
  restart, so a loop through an auto-approved Gate stops where the same loop
  without a Gate stops. A step replayed after a quota refusal or a crash is
  not counted as a new visit, and a call refused for quota does not count
  against `max_llm_calls`. The LLM calls of sub-workflow children are recorded
  on the root run as they happen (a new `tree_llm_calls` column that only
  grows), so a crash in the middle of a foreach no longer forgets what the
  children that already finished spent. If that count cannot be written or
  read, the run stops before its next call instead of continuing on a total
  it cannot trust, and a child whose calls were not recorded is not taken as
  done. That stop is terminal: the run ends Failed without its `on_failure`
  compensation steps, quota wait or recovery rule, since each of those could
  spend further calls. This covers calls that finished: a child still running when the
  backend dies is started again on resume, so its interrupted call can be
  billed twice. Runs paused before this version
  rebuild their counters from their own step history and that of their
  sub-workflow children.
- `agent_list`, `task_exec_prepare`, `task_exec_launch` and the tier pickers
  now read the launch preflight's own catalogue decision (KT-860). A tier the
  preflight would refuse is listed with the reason (`model_unavailable`) and
  is not launchable; a tier whose model disappeared shows the model that runs
  in its place. A run refused at preflight keeps the refused model, the reason
  and the next action in `last_error`, instead of "model catalogue preflight
  refused this model".
- Codex: Kronn now reads the whole `model/list` of the installed CLI, every
  page and hidden models included (KT-667). A tier model absent from that
  complete listing keeps its tier and launches with a warning shown
  beforehand: a "Not listed" label on the tier choice (detail on hover), a
  `model_not_listed` warning in `agent_list` and `task_exec_prepare`, and a
  notice at the head of the run. It is never refused or replaced on that
  evidence, since a listing does not prove account access; only a refusal the
  provider actually returned blocks a model. A listing cut short or a failed
  refresh leaves the evidence unknown, and models an older visible-only
  listing had marked disappeared are available again. When Codex answers
  "requires a newer version of Codex", the error names the model and the
  detected and latest known CLI versions instead of repeating "upgrade".
- A workflow Agent step refused for a provider quota or session limit no longer
  fails the run and loses the steps before it (KT-811). The run waits in a new
  `WaitingQuota` status, shown as "Quota" rather than as a failure, and resumes
  at the refused step after the announced reset (Claude's
  `resets 9:40pm (Europe/Paris)`, a `Retry-After`, Codex's `try again in …`,
  an ISO reset), even across a backend restart. Without a usable reset, past
  the workflow's time limit or after repeated refusals, the run is parked
  with its reason and a "Resume" button; it can be cancelled while it waits.
  Automatic resume covers linear root runs only: a sub-workflow child, a batch
  or an `on_failure` compensation is not resumed, and a child ends `Failed`
  with its step marked as quota.
- On a native macOS backend, an agent CLI installed under a `KRONN_HOST_BIN`
  directory is run instead of being skipped for `npx`: the Darwin host-binary
  guard now applies only inside a container. In a container, resolution goes
  on through the `PATH` after a skipped host copy, so a later Linux copy wins.
- A workflow step with a `TypedSchema` output on an OpenAI-compatible provider
  sends `strict: false`. The envelope schema does not satisfy OpenAI's strict
  subset (every object `additionalProperties: false`, every property
  required), so a provider enforcing it refused the request.
- A reasoning-effort override that differs from the catalogue only by case
  (`High` for `high`) is still refused, and the refusal now names the
  catalogue's spelling. When the catalogue entry itself carries stray
  whitespace, the refusal says so instead of asking to retype the value.
- The custom API helper and the workflow API call helper now show an Apply
  card when the agent wraps the `KRONN:APPLY` marker in its own code fence,
  puts it on the first line inside the json fence, or writes it in another
  letter case, with LF or CRLF line endings (KT-1110). Both helpers share one
  parser, which only accepts a JSON object and ignores the word used inside a
  sentence. When a proposal block cannot be read, even next to a valid one,
  the chat shows a notice with a Retry action and the raw JSON instead of
  dropping it silently. The system prompts in the 4 locales now say that the
  marker is a bare text line outside any code fence.
- Live Pages: the browser itself now refuses to frame a site that is not
  allowed, in desktop, native and Docker alike (KT-1115). Every app document
  carries `frame-src` and `child-src` set to the app plus exactly the allowed
  sites (same rules as the Docker gateway: no wildcard, an `http://` site only
  with its `https://` counterpart, 16 KiB bound). An allowed site that
  redirects, or navigates its player, to another origin is blocked before any
  request reaches that origin. The desktop sets it on the documents its
  embedded backend serves (its Tauri CSP is null), native mode through a Vite
  plugin reading the same backend route, Docker through the gateway as
  before. Removing an allowed site now takes its players down at once in every
  open tab, a visible one included, through a local WebSocket event that
  carries no origin; a tab that was disconnected re-reads the list when it
  reconnects. A site allowed after a page was opened shows a "Reload to show
  this content" notice until that page is reloaded, since a document keeps the
  policy it was served with. Because that policy still admits a revoked site,
  revoking any site takes down every player of the open tabs, not only the
  revoked site's (an allowed player may have been redirected to it), until the
  page is reloaded; a change also hides the players until the new list is
  read, so a failed read never leaves them running. Each document carries the
  exact sources its policy was served with (`<meta
  name="kronn-served-frame-src">`, written with the header in every mode), and
  the page compares later lists against it, so a site revoked before a Page is
  first opened is still treated as revoked; without that marker no player is
  drawn. An allowed `http://` site whose `https://` address is not allowed is
  never framed; its placeholder now says to allow it over https instead of
  asking for a reload. This lifts the two 0.14.3 known limitations on
  embeds, except the one below.

### Known limitations

- An allowed embed site can itself embed other origins inside its own page:
  Kronn controls only what the Page frames directly, redirects included
  (KT-1115).

## [0.14.3] - 2026-10-07

### Upgrade notes

- OpenCode, Vibe and GitHub Copilot now start only with full access. To keep
  using them, tick their full-access box in Config › Agents › <agent> (the same
  applies to Gemini CLI and Kiro).
- P2P federation is now off by default and the upgrade never turns it on. If
  you use it, enable "Accept P2P connections" in Settings › Identity, and add
  the LAN or Tailscale names you open Kronn from to the frontend origins list
  there, or their WebSocket is refused.
- Imported workflows (`.kronn-workflow.json`, bundles, agent proposals) and
  workflows an agent creates or changes arrive disabled. Review them in the
  Automations banner and re-enable the ones you trust.
- Migrations 220 to 223 run at startup and take about a second (220 to 222
  measured at 1.2 s on an 11.5 GB database).
- Secrets leave `config.toml` on the first start and move to the encrypted
  database (see Changed and `docs/operations/key-management.md`).

### Known limitations

- OpenCode, Vibe, GitHub Copilot, Gemini CLI and Kiro require full access: no
  restricted mode can be promised for them. A per-launch isolated runner is
  planned for 0.15.
- Inbound P2P is off by default. While it is on, a peer is identified only by
  its invite code, so anyone who knows an accepted contact's code and can reach
  the port could impersonate it; pairing secrets are planned for 0.15.
- A workflow run already in flight can still load a Quick API or Prompt that
  an agent changed during that run; revision pinning is planned (KT-1096).
- A SubWorkflow foreach read can still be fooled by a process that mutates the
  worktree while it runs (KT-1055).
- With localhost trust on (auth off, or `auth_strict_localhost = false`), a
  local process without a bridge token is indistinguishable from the user;
  strict localhost is the mitigation until positive human authorization
  (KT-1034).
- P2P mirrors joined before 0.14.3 have no recorded host: join them again with
  their code to resume syncing.
- Agent text and tool metadata in transcripts, audit streams and run records
  stay visible to the project's humans and to agents holding a bridge token
  for that project; per-agent filtering is planned for 0.15.
- On Windows, stopping a native ACP agent ends the agent's own process but not
  the MCP servers or tools it started; owning the whole tree (a Job Object) is
  planned for 0.15.
- An allowed embed site can redirect to or frame another origin: Kronn checks
  only the embed URL's starting origin; browser-enforced frame-src across
  redirects is planned for 0.15 (KT-1115).
- Removing an allowed site reaches an open tab at its next focus (KT-1115).

### Added

- Live Pages can show third-party players (a Suno or video embed, for example): a Page writes
  `<div data-kronn-embed="https://player.example.com/embed/x">` and Kronn draws the player itself,
  only for sites listed under Configuration > Artifacts > External content. The Page's sandbox and
  CSP are unchanged. Artifact bundles declare the sites they embed, and the import asks before
  adding any. Adding a site, directly or during an import, needs local access or the API token even
  when authentication is off. Works in Docker too: the gateway lists exactly the allowed sites in
  the app's `frame-src` (an `http://` site only when its `https://` counterpart is allowed too), and
  a newly allowed site plays after a page reload. Contributed by Barbé Rémi.

- When a dangerous Exec step needs a manual fix, its warning now offers a ready prompt to copy and hand to an agent: it names the workflow, each step and value to fix, and the safe pattern (KT-1017).

- Each project now decides whether its agents receive a GitHub token (KT-1006,
  D2). A "GitHub" row on the project's Overview, and a chip in the discussion
  header, show the state: not connected, available but off, connected through
  your gh login, or connected through a token pasted for the project and
  stored encrypted. "Connect GitHub" asks for confirmation, shows the scope
  GitHub reports for the token (OAuth scopes, or the repositories of a
  fine-grained token, or why it could not be verified) and recommends a
  fine-grained token when the gh token reaches every repository. Turning it
  off applies to new launches; agents already running keep what they received.
- A running audit step now has a "Details" toggle listing the agent's latest
  actions, newest first: each one only as a fixed category (read, search,
  edit, command, web, MCP tool, Kronn, plan, other) with its age. Tool names,
  paths, commands, URLs and titles are never shown or kept, whatever the agent
  or runtime. The same categories replace the tool name and target in the live
  tool chip, the audit stream's events, an HTTP agent's label and a workflow
  step's live activity; an activity a workflow run stored before keeps its
  count only when read, in workflow runs and their shared-run projections.
  Agents' bridge tokens get the counts, not the list. Logs and traces of a
  tool call the model made up name its category, never the name it chose. The
  open state is remembered per project for the session. Known limitation: the
  boundary is the project. Agent text and tool metadata in transcripts, audit
  streams and run records stay visible to the project's humans and to agents
  holding a bridge token for that project; filtering them toward other agents
  of the same project is planned for 0.15.
- The Agents page shows a one-time notice listing the agents that really run
  with full access, whether by setting or forced in Docker, with the risks and a
  link to the switches (KT-975).
- Under Docker, Codex always runs without its own sandbox, which cannot start
  inside the container; the full-access switch now shows that state as locked
  and always on instead of "Restricted" (KT-975).

- Run retention (KT-984) is opt-in on every install, new ones included:
  nothing is emptied until you choose a window in Settings → Database, where
  30 days is the suggested value. While it is off, the Automations page and
  Settings → Database show a banner with the database size and a button to the
  setting; it can be dismissed and comes back past 2 GB. Once on, every 6 hours, in chunks that
  leave the database free between them, Kronn empties the step outputs of
  workflow runs finished before that delay and keeps the runs, their
  steps, statuses, timings and tokens. Runs in progress, paused or
  interrupted, batch and compare runs, runs that still own a worktree and runs
  referenced elsewhere (child runs, discussions, ratings, live pages,
  questions, room activity) are never touched. A run's worktree path is
  cleared as soon as the worktree is removed, so a finished run does not wait
  for a restart to become eligible. The delay is set in
  Settings → Database ("keep forever" turns it off). Settings → Database also
  offers to compact the database, which gives the freed space back to the
  disk and reports the size before and after; on a generated 4 GB base the
  file went from 4.1 GB to 833 MB. The opt-in deletion of old runs
  (`run_retention_days`) now follows the same rules in chunks instead of one
  boot-time delete that also removed comparisons and their ratings, and
  deleting a workflow is refused while one of its runs is live, paused or
  interrupted with a worktree.
- Full access is now a visible, accessible switch on each agent card, with a
  risk dialog before it is enabled, and the setup wizard has an Access step
  that offers it agent by agent, off by default (KT-975).
- The plugin catalogue offers MySQL / MariaDB (KT-996, #217), through the
  community server `@benborla29/mcp-server-mysql`: host, user and password,
  with an optional port and database, read-only unless a write flag is set on
  the server.
- A skill can declare variables in the Claude Code format: an `arguments`
  list used as `$name` in its body, an optional `argument-hint`, and Kronn's
  label, default and control for each one as JSON under
  `metadata.kronn-variables`. Kronn reads, validates and writes them back
  unchanged, and such a skill shows a "Variabilisé" badge in every skill list,
  its hover naming the placeholders (KT-906).

- The project card says when the branch has lost its audit evidence while
  another commit still carries `docs/.kronn.json`, names that commit and its
  branches, and restores the file on request (KT-993). A Full audit completed
  on this Kronn instance now counts as audited when the branch has no evidence
  file, and the audit timeline lists the audits the file records (another
  instance, an attestation, legacy evidence) with their date and provenance
  instead of staying empty. The timeline loads in one request instead of up to
  thirteen.
- The audit timeline shows what each step cost, as the agent reported it
  (Claude Code's `total_cost_usd`, OpenRouter's `usage.cost`), summed over the
  step's attempts, and the audit's total: exact when every step reported,
  "≥ x $" naming the unknown steps otherwise. A step whose agent reported no
  cost shows Kronn's estimate where one can be made (see the token figure
  below) and "cost ?" otherwise, never 0; an HTTP step where any response came
  without a cost is never shown as a partial sum. Each run records the model its agent served,
  or the configured one labelled as such, and `step_done` carries the step's
  cost (KT-997).

- Saved workflows whose Exec step puts a value into inline code (`bash -c`,
  `python3 -c`, `node -e`…) are now flagged with an "unsafe interpolation"
  badge, and such a step no longer runs: the run stops at that step, after
  the earlier steps, with an error naming the step, the value and the fix,
  whatever started the run (KT-1017). In the workflow, "Suggest a fix" shows
  the rewrite as a diff, the value moved into a separate argument (`$1`,
  `sys.argv[1]`, or `process.argv[1]` after a `--` that ends Node's options),
  and applies it only when you click
  Apply. When no rewrite is provably equivalent (heredoc, single quotes,
  part of a longer string), it says a manual fix is required and gives the
  recipe. Editing something else in such a workflow keeps working. The
  inline Quick Exec sources of a CollectApiData step are checked, counted and
  fixable the same way.

- Workflows name other resources by slug: `{{ref:<kind>:<slug>}}` in any
  templated step field resolves at run time in the run's project, then the
  global scope, for workflows, Quick Execs, Quick APIs, prompts, skills (the
  repository's included), plugins and pages, and an unknown reference fails
  its step before launch. Sub-workflow, trigger, Quick Prompt and Quick API
  ids are written to `kronn/` as `ref:<kind>:<slug>` and stored as local ids
  at save and import, so a workflow published from one machine and imported
  on another runs its targets without editing.
  `GET /api/resources/resolve?ref=&project=` resolves one for a script
  (KT-917).
- One workflow can serve several projects: `project_scope` lists them (or
  all), the project is resolved when the run is triggered (the request's
  `project_id`, the launching discussion's project, one run per project for
  a cron, the project linked to the tracked repository for a tracker), the
  run executes in that project's worktree, and concurrency limits count each
  project's runs apart. The workflow editor chooses this project only, all
  projects or chosen projects (KT-851).
- Each workflow run has its own artifacts directory, `{{run.artifacts_dir}}`:
  Exec steps write screenshots, logs or reports there, and a Claude Code or
  Codex Agent step whose prompt names it reads it without being able to
  write or delete anything in it (the `read_only_repos` policy). It is
  removed with the run (KT-910).
- A workflow Agent step can declare its tools in `agent_settings.tools`:
  Claude Code built-in tools and Kronn tools by name, or none. A declared
  step starts with exactly those, without the other MCP servers, the skill
  listing or the Kronn catalogue and its instructions; an undeclared step
  launches exactly as before. The step editor and `workflow_step_schema`
  expose the setting, validated at save (KT-908).

- Each agent launch gets its own bridge token instead of Kronn's admin token:
  a random value held only in memory, bound to the launch's discussion, task
  execution or workflow run and their project, revoked when the launch ends
  and forgotten on restart. It opens only the routes the `kronn-internal`
  bridge calls, only for resources in its scope (ids in the path, the query
  and the body are checked), never a route that returns or moves a secret,
  and effects are logged with its id. A workflow it triggers without naming a
  project runs for the room's project when the workflow serves it (KT-851),
  and is refused otherwise. Ids are resolved like the handler resolves them
  (`KT-12` included) and an unknown id is refused; lists, searches and lookups
  only show the token's project; an API call runs for the token's project with
  a config that project can see; deleting the room kills its token; the
  WebSocket bus refuses it. The bridge reads `KRONN_BRIDGE_TOKEN`
  first. Loopback requests without a token keep today's trust until the
  per-action human proof ships in 0.15 (KT-1006).
- An Exec step that runs a repository script can declare the script and the
  modules it loads, as paths relative to the repository of the workflow's
  home project (KT-918). Saving refuses a path outside the repository, a
  missing file or a symlink that leads out of it, and records each file's
  content hash, which enters the workflow's approval fingerprint; a save made
  by an agent never records a hash, so only a human approves. Before the
  command runs, Kronn checks every file against its approved hash and copies
  it into the run's artifacts directory; the command runs from that copy,
  with the run's checkout in `KRONN_WORKTREE`. A file changed since approval,
  even by one line, stops the step before anything runs and the error names
  it; the step editor shows each file as approved or changed and re-approves
  the current content on save. A workflow published to `kronn/` names the
  files and their hashes, never their content. Absolute imports and packages
  found outside the copy are not covered.

- Launching a workflow, you can see and change the agent, model and effort of
  each Agent step, for that run only (KT-1025). The launch card, in a
  discussion or on a Live Page, has a folded "Details" block that lists the
  Agent steps with what is planned and the agent and model selectors; without a
  change the launch request is the same as before. The trigger route, the
  discussion and Live Page action launches and the MCP `workflow_trigger` tool
  accept `step_agents`. An unknown or non-Agent step, an agent that is not
  installed or enabled, or tools or a token budget the chosen agent cannot use
  is refused before the run starts, with a message that says why. The choice
  is stored on the run, so it still applies after a Gate approval or a resume,
  and the step shows the agent it really ran on; the workflow is never
  modified.
- API plugins can declare headers sent on every call, whatever their
  authentication: Notion's mandatory `Notion-Version`, Anthropic's
  `anthropic-version`, the `Accept` Heroku requires. Without one, such an API
  refused every request (Notion: `400 missing_version`) and each workflow
  step or agent had to repeat it. Custom API plugins edit them in the new
  **Headers sent on every call** section, as a literal or `${ENV.KEY}` from
  a field; a header given on a call overrides the default. The 🪄 helper and
  the Workflow architect now look for such a header in the docs and propose
  it. Validation refuses credentials, `Authorization`, `Host`, duplicates and
  undeclared fields, and now also runs on bundle imports, which skipped the
  check refusing CLI-token authentication.
- Agents no longer see an API's authentication keys, or keys already sent as
  headers, listed as "pass as query params" in their API context.
- A Custom API plugin's **Test** button now works: it calls the endpoint
  marked as test endpoint (a round button on each endpoint row), which must be
  a `GET` without path parameters. Kronn selects the most likely one by
  default (`/users/me`, `/me`, `/whoami`…, else the first such `GET`), so
  existing plugins pass the test without being edited. It used to answer "No
  side-effect-free authentication probe is declared" for every custom plugin,
  even a working one.

### Fixed

- A native ACP agent (OpenCode, Vibe, Copilot, Gemini CLI, Kiro) that stops
  answering no longer leaves a discussion silent. Opening a session now waits
  90 s, enough for OpenCode's 30 s per MCP server; the 30 s limit lost that
  race to one slow project server, and the turn was deferred and retried
  without a word. A startup phase that times out or returns an error stops the
  agent, settles the turn as failed and posts a translated message naming the
  phase, the error or the project servers it was starting; a stop during
  startup is honoured at once. A native prompt now stops at the configured
  inactivity delay, not 15 minutes, measured on every update the runtime sends
  (tool calls, thoughts, Claude thinking and Codex reasoning, keepalives), not
  on reply text: the discussion and
  workflow timers leave an ACP run's inactivity to it, parallel tool calls
  each keep their wider bound, and the delay applies as soon as the last one
  ends. A project server named by a bare command found nowhere on PATH is no
  longer declared to the session. A stop by Kronn's inactivity watchdog is no
  longer headed by a wrong "Network error" hint.
- The launch card's step details now show the model and efforts of the
  step's tier (economy or reasoning), not always those of the default tier
  (KT-1095).
- An audit step retried after an attempt that did not report a token counter
  no longer shows a cost estimate: the counter stays unknown in the step's
  total instead of reading as complete (KT-1094).
- The taller model menu no longer runs past the bottom of the window: it
  opens on the side where it fits, or the roomier one, and is never taller than
  that side's room (KT-1032).
- Audit quick wins:
  - Translations with a repeated placeholder (for example "2 dossiers
    sélectionnés") no longer show a literal `{1}` (KT-1053).
  - Two quick clicks on Confirm in the automation import dialog import once,
    not twice (KT-1052).
  - In Docker, the gateway now accepts config and discussion imports up to
    512 MiB, like the backend, instead of answering 413 above 64 MiB; CI
    checks that every backend body limit fits under the gateway's (KT-1064).
  - CI runs `git diff --check` on each pull request, and `make check-diff`
    runs it locally (KT-1063).
  - `make test-backend` runs the whole suite CI runs, integration tests
    included; `make test-backend-lib` keeps the quick library loop (KT-1054).
  - A sub-workflow child respects its own workflow's concurrency limit: a
    refused single child fails the step with the reason; a foreach item waits
    for a free slot and is skipped only shortly before the run's timeout (as
    set when each run started), with a SKIPPED signal that the run keeps. A
    resumed child keeps its concurrency key, and no child is started or
    resumed once its parent's cancellation has settled or its run's timeout
    has passed; every guard stop, and every cancellation, settles the run's
    whole subtree of children (KT-1045).
  - Run retention and a bridge token's workflow list read indexes instead of
    whole tables (migrations 221 and 222, KT-1048, KT-1050).
  - A SubWorkflow foreach file must be a relative path inside the worktree:
    absolute paths, `..` and symlinks leading out are refused on save (editor,
    bundle, restore) and at run time. Foreach reads and writes in the worktree
    never follow a symlink or a hard link (best effort on Windows); a write
    replaces the file through a synced temporary file, keeps its permission
    bits (a new file follows the umask) and refuses sockets, FIFOs and
    devices. Known residual, tracked in
    KT-1055 for 0.15: a read can still be fooled by a process that mutates
    the worktree while it runs (KT-1038).
  - The pre-migration backup now includes the writes still in the
    write-ahead log, checked on the WAL file SQLite itself uses (symlinked
    databases included); when another connection blocks that, the upgrade
    stops and says why instead of saving a stale backup (KT-1049).
  - The desktop app refuses to serve an unauthenticated API on `::`, as it
    already did on `0.0.0.0` (KT-1065).
  - The docs-migration success toast shows again (KT-1076).
  - The CORS allowlist has router-level tests, with and without a domain
    (KT-1058).
  - `docs/stack.md`, `docs/repo-map.md` and `SECURITY.md` match the code
    again, and the tech-debt registry lists open items only, each with its
    detail file, checked in CI (KT-1060, KT-1061).

- Security: a web page the operator visits can no longer open
  `ws://127.0.0.1:3140/api/ws` to read the event bus or inject chat messages
  (KT-1033). The upgrade checks `Origin` against exact origins: the frontend
  on the listening port (the desktop's runtime port included), the gateway
  ports only under Docker, the configured domain, the Tauri webview, the dev
  UI under `kronn start-dev` (which now follows `VITE_DEV_PORT` and keeps an
  operator-set `KRONN_DEV_UI_URL`; Vite no longer falls back to another
  port), and a new list of extra origins in
  Settings > Identity for LAN or Tailscale names, checked with a full URL
  parser. A page on another port gets 403, and a frontend still needs the
  token when auth is on, unless strict localhost is off (unchanged rule).
  The frontend now sends the token as a WebSocket subprotocol instead of
  `?token=` in the URL, so no proxy log can hold it (`?token=` is still read
  from older clients, and dropped from the backend span and the gateway
  access log). Heartbeats are answered on their own socket only.
- Docker detection reads `KRONN_IN_DOCKER` only when it is `1` or `true`.
- Security: P2P federation is now a setting, "Accept P2P connections", off by
  default and never turned on by the upgrade (KT-1033). A peer is identified
  only by its invite code, so anyone who knows an accepted contact's code and
  can reach the port could impersonate it until pairing secrets arrive in
  0.15. While it is off, `/api/ws` refuses every non-frontend client, the
  peer routes (`claim-by-token`, `fetch-file`) answer like an unknown code,
  no contact is dialled, pinged or asked to resolve a join code (the join
  says P2P is off), and an attachment transfer in flight is cancelled. The contacts panel says why contacts are offline
  and enables P2P in one click. When it is on, only an accepted contact is
  admitted, checked again at every frame in both directions and every few
  seconds: deleting or refusing a contact cuts its connection. A shared
  discussion travels only between its members (the contacts it was shared
  with, or on a mirror its host): another accepted contact never receives
  it and cannot write into it or ask to sync it, even knowing its id. A
  peer's attachment must name a message of that same discussion; it is
  downloaded to a staging file in the discussion's own folder, under its
  full file id, and published only if the sender is still authorized at
  that moment. A file served to a peer is checked again right before its
  bytes leave, and the transfer stops if the contact is revoked, removed
  from the discussion or P2P is turned off. Turning P2P off also stops
  connections still being set up and join-code claims in flight. A
  mirror joined before this release has no recorded host: join it again
  with its code to resume syncing. An unknown
  code becomes a contact request (shown as "request", capped and expiring,
  never dialled or pinged until you add its code) and counts toward the ban,
  unadmitted sockets are capped per address, and contact addresses must be
  a bare host and port, requested without following redirects.
- An API call's credentials are scrubbed by value from everything it hands on:
  the step output (successful JSON included), URL summaries, errors and the
  call log, through one set built from every value the call takes from the env
  or the credential store, wherever it lands (base URL included: no plugin
  metadata marks a value public, so a summary may show a masked base URL) plus
  the resolved auth and default headers. Each value is masked raw,
  URL-encoded, hex, base64 and JSON-escaped, case-insensitively from 8
  characters, before any truncation; shorter ones only as whole tokens. Notify
  scrubs its whole response before cutting the excerpt, a token-exchange error
  loses every `${ENV.*}` its body used (the same parser as substitution, so
  `${env.password}` counts), and a successful token response is never quoted.
  Stored text (call log, run detail in the UI and through MCP
  `workflow_run_get`, MCP run status) gets URL query/userinfo stripping and
  the secret heuristics, the most that can be done for output written before.
  Known limits: an endpoint that transforms what it echoes defeats any finite
  list of forms, and a short secret glued inside another token stays visible
  (KT-1035).
- Turning a workflow on is a human decision. A workflow imported from a
  `.kronn-workflow.json` file, an accepted agent bundle (parent and children)
  and an accepted agent proposal land disabled, as ADR-005 and the Artifact
  import already required, so a shared Cron or Tracker trigger no longer fires
  on the next tick. An agent's token can no longer enable a workflow through
  create, `workflow_update` or `workflow_set_enabled` (`force` included): the
  backend refuses and tells it to ask the user, and an agent's write can never
  turn a stored `false` back to `true`, even from a read made before a
  concurrent disable. An agent's change to what an enabled workflow executes
  (steps, rollback, trigger, Exec allowlist, actions, workspace, guards,
  variables, concurrency limit and key, project) disables it until the user
  enables it again, and so does its change to what a Quick API sends or what a
  Quick Prompt runs (prompt, variables, agent, connection, tier, skills,
  profiles, directives, agent settings), or its name's slug or its project,
  and so does an agent's (or an import's, Artifact imports included) creation
  of a Quick API or Prompt that shadows a shared `ref:` such a workflow uses,
  for every enabled workflow, in any project, that names it by id or holds a
  `ref:qa:`/`ref:prompt:` (any field, fan-out or rollback position) with its
  old or new slug or any slug it was published or imported under: no reference
  is resolved, so the rule is a conservative superset that ambiguity can never
  block, and it runs in the same transaction as the write. Quick Exec lines
  keep their own KT-1017 rule: an agent's line waits for a human's approval. A
  disabled definition never runs: a parent refuses a disabled sub-workflow,
  manual and TriggerWorkflow launches, the scheduler and trackers skip it and
  only a human can resume an interrupted run of a disabled workflow. Known
  residual: a run already in flight, a human-resumed one included, can still
  load a Quick API or Prompt an agent changed during that run (rollback and
  fan-out included); revision pinning (the approved workflow and its
  dependencies frozen at approval) is a 0.15 priority. With localhost trust on
  (auth off, or `auth_strict_localhost = false`) a local process without a
  bridge token still counts as the user, the trust model already documented
  for the HTTP API; strict localhost is the mitigation until positive human
  authorization (0.15, KT-1034). The import preview shows the trigger, the
  Exec steps and the Exec allowlist, and the agent banners say the workflow is
  created disabled (KT-1037).
- Kronn now says why it turned a workflow off on its own. Each automatic
  disable (an agent's edit or create, an agent's change to a Quick API or
  Prompt it uses, an agent bundle or proposal, an import, a config restore
  that fails validation) is recorded on the workflow with its reason, who and
  when, and a short summary ("steps changed by Codex", "Quick API « fetch »
  edited by Claude"); migration 223. The Automations page shows a banner when
  any is waiting ("N workflow(s) were changed by an agent or imported and are
  disabled by default"), a details panel with each one's reason, summary,
  author, date and link, a Re-enable button per row and a Re-enable all button
  (a Cron or Tracker workflow is always confirmed first), and a reason badge
  in the workflow list. A human enable clears the record. `GET
  /api/workflows/auto-disabled` and `POST /api/workflows/reenable` (one id or
  many) refuse a bridge token (KT-1037).
- Outbound requests to a URL a user, a plugin, a provider or an agent supplies
  go through one guarded transport (`core::safe_http`): ApiCall (every page,
  retry and redirect), OAuth and token exchange, Notify, gate webhooks, media
  asset downloads, remote MCP probes, page `web_fetch` and the GitHub tracker.
  Its resolver checks every DNS answer and connects only to the checked
  addresses, so a rebinding answer cannot reach the socket; IPv4-mapped IPv6
  forms such as `[::ffff:127.0.0.1]` are refused like their IPv4 host. Each
  redirect hop is re-checked; an https→http downgrade and a cross-origin
  307/308 are refused, as is any cross-origin hop that would resend a body (a
  301/302 on PUT included); a cross-origin hop drops every header and query
  key the plugin, the step or the webhook supplied. IPv6 addresses are
  classified against the IANA special-purpose registry (the local-use NAT64
  `64:ff9b:1::/48`, `2001:2::/48`, `3fff::/20`, `5f00::/16` and everything
  outside `2000::/3` are refused). Peer attachment fetches and remote joins
  use the guarded client and never follow a redirect; repository discovery
  uses it with same-origin redirects, and an imported GitLab host never
  receives the process `GITLAB_TOKEN`: a token only goes to the host it was
  configured with (KT-1039).
- A project whose validation discussion has finished no longer stays stuck at
  Audited: that discussion archives itself on its last word, which hid the
  "Mark audit valid" banner, while the audit timeline's "Validate the audit"
  only opened a form to start a whole new validation. The timeline now reads
  the latest run's linked validation (same terminal-signal check as the
  validate gate), validates the audit directly with an error toast on refusal,
  and opens the finished discussion even when archived. A new validation can
  only be started while no finished one is linked.
- A Kronn-launched agent's bridge token is checked against what each request
  really does: ids nested anywhere in a body or in an imported workflow, task
  references, offers, invites and sessions are resolved before the check;
  shared resources (project-less or serving several projects) and the agent
  library are read but never written; created resources land in the agent's
  project and no update can move them out; effects on shared resources run for
  the agent's project only; General discussions stay private to their own
  launches; every response, whatever the verb, is scoped at any depth with its
  counts; the token's project is frozen at first use; every launch gets a token,
  dies when cancelled or after 12 hours; the operator token is compared in
  constant time (KT-1006). An id field the gate cannot resolve is refused, in
  the body and the query; an import hides only the resources it bundles;
  every route that reaches a room through a session (workspace, history lease,
  link, unlink, transfer, accept-offer, session lookups) checks that room
  first, and a token cannot force a session reassignment; a saved Quick Exec
  of another project is refused on import and at run time; a workflow export
  that bundles another project's resource is refused; refusals no longer name
  another project's ids; the bearer scheme is read case-insensitively and a
  token never reaches the peer-only routes; a token's media discussion and
  learning proposal land in its project. A page or room a workflow step names
  through a template must, once rendered, belong to the run's project (a
  literal id still works whatever its project), whoever triggered the run;
  the keys of a caller's own maps (variables, an external API's path, query
  and headers) are no longer read as Kronn ids; the plugin overview and a
  page's feeding workflows show a token only its project's; any discussion the
  token owns, deleted or moved, ends it; its planning writes are recorded as
  an agent's; a plan proposal from a room only touches tasks of that room's
  project alone, creates its tasks there and names the project on its card. A
  token's workflow may publish only into its own project's pages and rooms; a
  workflow run without a project is private to its launch, even after its
  workflow moves into a project, and a token's run lists, run filters,
  `last_run` and duration estimates (workflow and Quick Prompt) only consider
  runs and launches it may see; peer-join cannot
  end a session another project's room holds; a config opted into General is
  usable by project-less tokens as the plugin overview shows; a page slug can
  no longer look like a page id, a page resolves by id first, and a token's
  slug conflict names no other project.
- Processes Kronn starts for a caller no longer inherit the backend's
  environment: agent CLIs on all three routes, the project and discussion
  terminal, workflow Exec steps and workspace hooks, Quick Exec (task
  validations included), the API-call credential CLIs and every `git` process
  (whose repository hooks run inside it) get a built environment (a reviewed allow-list, then the launch's own
  values). No child receives `KRONN_AUTH_TOKEN`, `KRONN_ENCRYPTION_KEK`, or
  another agent's provider key, nor a GitHub token from the backend's
  environment (only a connected project's, native ACP agents included), and
  the backend no longer exports its admin token into its own environment
  (KT-1006).
- Native ACP agents (Gemini, Copilot, Kiro, Vibe, OpenCode) now receive their
  provider key configured in Kronn, a temporary directory beside the project,
  and their room and workflow-step contexts, like the other routes (KT-1013).
  They start only with full access (next entry).
- **Known limitation: OpenCode, Vibe, GitHub Copilot, Gemini CLI and Kiro run
  only with full access.** These native ACP runtimes load repository plugins,
  custom tools, hooks and MCP servers before any permission check, so no
  restricted mode can be promised for them. Every launch (discussion, room,
  workflow step, Quick Prompt, summary, audit, resume, model discovery)
  requires the agent's own setting in Config › Agents › <agent> › Full access,
  read from the saved configuration at each launch for the agent actually
  started (a workflow reviewer does not inherit its author's access, and
  turning the setting off stops the next spawn of a running audit or
  workflow); without it Kronn refuses before starting anything, with a
  translated message that names the setting, and never turns it on itself. The agent pickers say
  "requires full access" beforehand. An audit's own full access no longer
  counts for these agents. A per-launch isolated runner is the 0.15 plan.
- Copilot receives Kronn's bridge through `--additional-mcp-config` under a
  per-launch name, with `--disable-mcp-server kronn-internal`, so a workspace
  `.mcp.json` server named `kronn-internal` is never loaded in its place; a
  step's tool list reaches the bridge on every native runtime. A project server
  named `kronn-internal*` is dropped, and only the exact bridge id the runtime
  registered is trusted.
- The ACP broker no longer takes a tool's identity from `rawInput`, which holds
  the model's arguments on every native runtime.
- A bridge-token request with no body labelled `application/json`, as the
  bridge sends every GET, was refused with "invalid JSON body": every reading
  tool (`disc_meta`…) failed under a bridge token.
- `KRONN_HOST_MCP_SYNC=0` keeps a second Kronn instance (a test or an isolated
  check) from rewriting the host CLIs' global MCP configs
  (`~/.copilot/mcp-config.json`, `~/.codex/config.toml`, `~/.claude.json`,
  `~/.gemini/settings.json`) to its own bridge path.
- The other processes Kronn starts get a built environment too (KT-1006):
  dependency checks (`npm`, `cargo`, `go`, `bundle`, `dotnet`, `poetry`,
  `composer`, Renovate through `npx`, and Composer through Docker) keep only
  their registry, cache and toolchain settings; `gh` and `glab` (PR creation,
  PR lookup, `gh auth token`, GitLab discovery) keep their own login and the
  connected project's GitHub token, and the git they start inherits nothing
  more; `docker compose` keeps only `DOCKER_*`/`COMPOSE_*` settings, so a
  compose file can no longer interpolate a backend secret; the `cargo
  metadata` run before a validation gets the Quick Exec environment; and the
  agent installers, RTK, ccusage, WSL, Tailscale and system probes get the base
  allow-list. `glab` no longer reads a `GITLAB_TOKEN` exported to Kronn and a
  package manager no longer reads a registry token from Kronn's environment:
  both use their own login or config file. Every process now names its
  environment when it is built: a spawn without one does not compile, clippy
  refuses any other way to start a process (the system opener included), and
  the exceptions declared in the design note start in the temporary
  directory, never in a repository. The desktop app follows the same rule:
  its sleep inhibitor and its login-shell PATH probe no longer pass the
  desktop's whole environment on, and its restart relaunches it without the
  admin token or the raw key in its environment. Model and version
  discovery and the document sidecar now get a built environment too (their
  CLI's own login and settings, no credential under any name), and testing
  an MCP server, which may come from a repository's
  `.mcp.json`, starts it with only its own configured values. An
  operator-set `KRONN_ENCRYPTION_KEK` leaves the process environment at
  start, like the admin token. On the desktop, only an allow-list (display,
  locale, paths, proxies and toolkit settings) stays in the process
  environment, so the system webview's helper processes (Linux, Windows)
  never inherit a credential, whatever its name; Kronn and its agents still
  get every variable, and `KRONN_USE_KEYCHAIN=0` keeps working. Kronn
  warns at start when the admin token or the key came from the environment:
  the process's original environment block keeps them readable by
  same-user processes, so the keychain, the key file or `config.toml` are
  safer. npm registry credentials
  (`npm_config__auth` and its registry-scoped forms) are dropped like any
  other secret.
- `git push` and `gh` PR creation use the project's own GitHub connection,
  never the first GitHub MCP token of any project. The token no longer
  appears in the push URL or in a variable a repository hook can read: it is
  sent as a header scoped to github.com, with hooks and credential helpers
  off for that push (KT-1006).
- The project and discussion terminal no longer runs `env` and no longer
  reads outside the project: `cat`, `head`, `tail`, `find`, `stat`, `grep`,
  `rg`, `wc`, `du`, `file`, `tree` and `ls` refuse a path that resolves
  outside it, symlinks followed, and `find -exec`/`-delete` and
  `git diff --no-index` are refused (KT-1006).
- The encryption key can no longer be lost to an unreadable vault or to
  encrypted data the boot did not look at (KT-1007). A denied or locked
  keychain, or an unreadable `encryption_key` file, now stops Kronn at startup
  with a message saying what to do, instead of being read as empty and
  overwritten; a key is generated only when no encrypted column holds data
  (MCP settings, execution-variable snapshots and stored credentials, all
  listed in one registry checked against the database schema). When no key
  decrypts existing data, Kronn keeps running for a restore but holds no key,
  so nothing new is encrypted under a key that no vault keeps. Two keys that
  each decrypt part of the data stop the startup with nothing written, and a
  vault holding another key is never overwritten; starting once with
  `KRONN_REENCRYPT_FROM=<fingerprint>` moves one key's data under the other
  without deleting either. A stored API token that can no longer be decrypted
  locks the API (only health and the recovery routes answer, the interface
  shows a "Kronn is locked" restore screen, and an exposed install still
  starts) instead of leaving it open; a credential start-up that fails locks
  it too. Invalid key values are never adopted, and a missing `config.toml`
  no longer offers a random key that could be kept for good.
- Replacing the recovery passphrase now asks for the current one, and
  `recovery.key` records which key it wraps, so a blob for another key never
  counts as a recovery copy (KT-1007).
- Restoring a recovery passphrase on a running instance no longer swaps its
  key (which split secrets between two keys): an import keeps the source
  machine's recovery data beside this machine's, and Plugins → "Re-encrypt
  imported secrets" re-encrypts the imported secrets under this machine's key
  (KT-1007).
- Reset keeps a copy of the key that `config.toml` still has to hold, keeps
  the API token so a network-exposed instance stays authenticated, clears
  execution-variable snapshots, provider keys and GitHub tokens, and reports
  a failure instead of answering success (KT-1007).
- Re-importing this machine's own backup no longer deletes the stored GitHub
  tokens of its projects, and an import runs in one transaction: a failing
  project or MCP insert leaves the previous data in place (KT-1007).
- While the encryption key is locked, no provider key, connection key or API
  token is ever written to `config.toml` in clear: such changes are refused,
  key auto-discovery waits, and an operator's `KRONN_AUTH_TOKEN` serves the
  session only (KT-1007).
- A key kept only in a `config.toml` backup or a set-aside file is now found
  when it still decrypts some rows, instead of leaving them unreadable; a
  recovery passphrase that protects another key can be replaced without it;
  re-encrypted provider keys appear without a restart; an export of secrets
  without a recovery passphrase warns; a `config.toml` set aside at start is
  shown in the setup wizard; every backup copy is scrubbed even when one
  fails; and key files are synced to disk with their directory (KT-1007).
- Secrets under an older key kept only in a `config.toml` backup, a set-aside
  value or a corrupt `config.toml` are re-encrypted under the key in use at
  start (the file is kept) instead of stopping the start; a set-aside
  `config.toml` and a credential load failure are shown app-wide; a reset
  while the key is locked sets up a new key at once; a provider key whose
  save fails no longer appears saved; and a recovery passphrase from before
  0.14.3, or a damaged one, can be replaced from Settings (KT-1007).
- A lost key with no recovery passphrase no longer holds the rest hostage:
  "set the locked secrets aside and start a new key" keeps them in a file and
  keeps discussions, projects and workflows. A failed reset while locked keeps
  the API authenticated; moves from kept key files wait for a durable copy and
  never stop the start; connection keys, LiteLLM and discovered keys appear
  only once saved; credentials of an unreadable `config.toml` are recovered;
  a forgotten passphrase can be replaced; and the desktop restart keeps the
  operator's API token (KT-1007).
- Secrets set aside when a key was given up come back through "Re-encrypt"
  once the old passphrase or code is offered; starting a new key or a locked
  reset never turns API auth off (or on), keeps a readable token, stops on an
  unreadable key store before writing anything, and removes only rows that are
  still the ones copied (KT-1007).
- A credential store that cannot be written after starting a new key or a
  locked reset no longer leaves the API open; secrets put back from a
  locked-secrets file survive a failed reload; the restore reports what it put
  back and what still waits; and an export warns that locked-secrets files stay
  on this machine (KT-1007).
- The same key written in upper and lower case is one key (it used to stop
  the start-up as "several keys"), a damaged key value no longer crashes the
  start-up, and an older `config.toml.backup` is kept under a timestamped
  name instead of being overwritten (KT-1007).
- A first start that cannot keep a durable copy of the new key (disk full,
  read-only data directory) stops with what to do instead of encrypting
  under a key that would be gone at the next start; an invalid or retired
  `encryption_secret` in `config.toml` is set aside in a side file and never
  keeps the key in use from being saved; a reset while the key is locked
  lets the next start begin fresh; `config.toml.backup` copies rotated from
  0.14.2 lose their plaintext credentials; an unreadable `config.toml` is
  kept aside and its key salvaged (KT-1007).
- The locked screen tells a remote visitor to open Kronn on its machine,
  restores a lost key, or sets a new API token when only the stored token is
  unreadable (even with strict localhost); Settings → Recovery restores a
  locked key and warns when `recovery.key` protects another key or a key
  store holds another key, and a banner appears when secrets are locked
  (KT-1007).
- Kronn on Windows starting Claude or Codex installed in WSL now passes them
  what they need across the boundary: every variable it sets for the launch is
  listed in `WSLENV` (appended to the user's own list), and the Windows paths
  it puts in the arguments, including the bridge command inside the inline MCP
  configuration, the sandbox settings and Codex overrides, become WSL paths.
  `KRONN_WSL_BACKEND_URL` gives a WSL agent a backend URL it can reach in
  WSL2's NAT mode, and a warning says so when networking is not mirrored. A
  Gemini, Copilot, Kiro, OpenCode or Vibe found only inside WSL is refused
  with a clear message instead of failing to start (KT-981).

- An audit step that only calls tools, without a word of text, now shows the
  category of its last action, its call count and its tokens while it works, for HTTP agents and
  ACP agents alike, through one probe; the counters no longer wait for a text
  line. A silent audit stream sends keep-alive comments every 15 seconds,
  which hold the connection without passing for model activity (KT-950).

- Importing a plugin bundle now shows, per plugin whose bundled command line
  differs from the catalogue's, the usual and the proposed command (secret-looking
  arguments masked) with an unchecked "I accept these arguments" box. Consent is
  per plugin, and re-importing an already imported bundle can add it (KT-1010).
- An old single-plugin JSON from the removed per-plugin export dropped into the
  bundle import is recognised and imported as a one-plugin bundle, with the same
  review; a malformed one gets a clear error (KT-833).

- Large databases stay responsive (KT-1019). The token statistics and the
  workflow list no longer read every run's step results to reach a few
  columns: a covering index answers them, on the read connection. Scheduled
  and manual backups copy a read snapshot with `VACUUM INTO` instead of
  holding the write connection, so runs and discussions keep writing during
  the copy, and they are refused with a clear log when the disk lacks the
  space. The backup taken before a migration is written to a temporary file
  and renamed, so a full disk no longer replaces the previous good backup,
  and a failed copy stops the upgrade instead of migrating without a backup
  (`KRONN_MIGRATION_BACKUP=0` upgrades without one, on purpose).
- The desktop release pipeline now fails before building when the pushed tag
  differs from `VERSION` or a version marker is stale, builds the release job
  from the requested tag on a manual run, and expects exactly the installers
  Tauri is configured to produce (`.exe`, `.dmg`, `.deb`) instead of accepting
  an `.msi` or `.AppImage` in their place; the release notes give the real
  `.deb` file name. The release commit is resolved once and the checkouts,
  the dependency review and the full CI gate (label-gated jobs included) run
  on it, and the release waits for that gate (KT-1023).

- Opening a project shows the last known Git and Dependencies results at once,
  with their date, and refreshes them behind a discreet indicator. A failed
  refresh keeps the previous result instead of blanking the block, and the
  Git block renders local status before the pull-request lookup completes
  (KT-989).
- Plugins page: the toolbar button that rescans the projects' `.mcp.json` files
  is labelled as such instead of "Sync", the preview names how many projects
  are affected, and the report after applying lists created, merged, rewritten
  and removed counts (KT-833).
- Turning on full access for GitHub Copilot CLI failed with "Agent does not
  support access flags". The backend now accepts every CLI agent the interface
  offers, and each one describes what it really widens (KT-975).
- A guarded action (save, create, toggle) now always runs with the current
  props and translations instead of the ones from the first render, and a
  browser with disabled or full storage no longer crashes the Discussions,
  Dashboard, Workflows or Settings pages when they remember a preference
  (KT-1022).

- Listing projects no longer writes `docs/.kronn.json` into a checkout that
  only carries legacy audit markers (KT-993): the status is computed in memory
  and the file is written by audits and validations only, atomically.

- A validation no longer asks again about a TD already decided (KT-938): the
  decision a card writes on the TD sheet (confirmed, rejected, accepted
  decision) is read back, so the full validation after a resume asks only
  about new or undecided TDs and names the partial validation it follows. A
  deferred TD is asked again, since its decision was postponed. Re-audits stop
  carrying rejected TDs and accepted trade-offs in the index, and no longer
  report them as missed. A TD whose status sits only in its YAML front matter
  is read and updated too.

- An audit of an already documented repository no longer fails on dead links
  in documents Kronn does not own (KT-1020): moved `docs/legacy/` documents and
  root instruction files with human content outside Kronn's block are
  reported, not blocking, and the repair step never rewrites them.

- Audits no longer receive the `kronn-internal` and Memory MCP servers
  (KT-935): the `.mcp.json` filter and the ACP broker apply the same exclusion,
  so an OpenCode, Claude or Codex audit gets neither Kronn's write tools nor a
  knowledge graph shared across projects, and the refusal is logged instead of
  appearing as a registry error. Discussions on the audited project keep
  their tools.

- The documentation template and audit are more consistent (KT-934): a
  validation is refused while a document Kronn owns still carries a
  placeholder or a `TODO:` marker, the final review skips the `TEMPLATE.md`
  gabarits like the document gate does, and no root redirector is written
  toward a missing `docs/AGENTS.md`.
  The 800-word budget of the documentation skeleton now counts raw words, HTML
  comments included, because that is what the agent reads; the skeleton went
  from 892 raw words to under 800 by dropping comments that repeated visible
  guidance (KT-934).

- A resumed audit keeps the tokens, duration and cost of the steps it inherits
  and names the run that spent them, refuses to start when it cannot record
  them, and warns when the sources moved since the run it continues (KT-1021):
  each audit run now records its commit, branch and source fingerprint. The
  timeline shows a step whose agent reported nothing as unknown instead of
  hiding it.
- An audit step's token figure is now its fresh traffic, uncached input plus
  output, for the agents whose cache accounting Kronn's pricing knows (Claude,
  Codex); for the others it stays input plus output as reported, and the hover
  says the cache split is unknown. Hovering lists uncached input, output,
  cache read, cache write and the total with cache. The live counter, the
  run's total and the audit recap use the same figure; rows recorded before
  this keep the figure they were stored with, without a breakdown. A step whose
  agent reported no cost gets an estimate from Kronn's rate table for the model
  its run served (shown "≈"), only where that split is known; otherwise the
  reason is shown in the user's language. One estimated step makes the run's
  total estimated.
- Natively, a Claude discussion kept none of its project's MCP servers once
  one of them carried a credential in its environment (KT-1003): the whole
  `.mcp.json` was refused. Each authorized server now stays on its own. Its
  environment values reach Claude as `${KRONN_MCP_…}` references in the
  command line and as values in the Claude process's own environment, never in
  argv, ACP payloads or events. A credential passed in `args` still leaves its
  server out.
- Security hardening (KT-1009). The WebSocket no longer streams every live
  event to any private-network peer: without the API token only loopback (or,
  under Docker, the gateway's local clients) counts as the local UI, and
  `X-Real-IP` is honoured only from the Docker gateway (`X-Forwarded-For`
  never). The container no longer writes the GitHub token into `.netrc` for
  gitlab.com (a `GITLAB_TOKEN` feeds that entry, and a stale one is removed).
  Saving an OpenAI key rewrites `~/.codex/auth.json` atomically, owner-only,
  and keeps a ChatGPT login's mode. Key and recovery temp files are created
  owner-only and never follow a planted symlink, scheduled backups are created
  0600, masked values no longer panic on accented or emoji edges, the agent
  read guard also refuses Kronn's key, config, database, `.mcp.json` and MCP
  backups, and exports drop the failure webhook URL.
- A plugin bundle can no longer change the command a trusted plugin runs
  (KT-1010): custom arguments in a bundle replace the plugin's whole command
  line, so an import now drops them, and says so, unless the importer gives
  explicit consent (`accept_args_override`). Custom arguments, which may hold
  tokens, now travel only in the encrypted bundle, and a manual import can no
  longer claim a `mcp-` or `api-` id reserved for the built-in catalogue.
- Native skill and agent files are safer to write (KT-1011): nothing is
  written through a symlinked folder such as a `.claude/skills` pointing
  outside the repository, every front-matter value is quoted so a newline in
  a skill description can no longer add a key like `allowed-tools`,
  concurrent runs on one project no longer drop each other's entries from the
  ownership ledger, and "Migrate to .agents/skills" no longer offers the
  catalogue copies Kronn synced itself as repository skills.
- The desktop app keeps its local port from one launch to the next, so the
  interface settings stored by the browser no longer reset at every launch or
  after "Allow connections from other devices" restarts it (KT-972). The port
  is saved in `desktop-port.json` in the data directory and can be set from
  Settings → Identity ("Desktop port", 1024 to 65535, desktop app only, with
  a "Restart now" button) or pinned there by hand; a busy port is replaced for
  that launch only. The port is held from
  the moment it is chosen, and the app only opens a backend that proves it is
  the one it just started, never another Kronn answering on the same port.
  Interface preferences (theme, tour progress, folds and sidebars, favourites,
  default project, dismissed update) are also kept by the backend and
  restored on a new origin; drafts and unsent messages stay on the device.

- A task delegated to Gemini, Copilot, Kiro or OpenCode as a launched worker
  ran with the discussion's full access and without its delivery context, so
  it could act beyond the worker scope and never deliver (KT-1012). These
  native ACP agents, and Vibe, are now refused as launched workers with a
  clear reason,
  at preparation and at launch; one worker policy now decides every route, and
  an exact joined CLI session of the same agent stays eligible.
- Agent streams are sturdier (KT-1014). An accented letter or emoji split
  across two network chunks of an HTTP model's reply (Ollama, LiteLLM,
  OpenRouter, NVIDIA, Custom) is decoded intact instead of becoming two `�`,
  which could also corrupt a file path in a tool call. A non-UTF-8 byte on a
  CLI agent's output costs one replacement character instead of stopping the
  reader and leaving the agent blocked until the watchdog; a native ACP agent
  keeps its session. After a Claude or Codex turn exits normally, the
  processes it left behind (stdio MCP servers, background commands) are
  stopped with it instead of piling up.
- When Ollama refused an unreadable tool call and Kronn replayed the request,
  the text the refused attempt had already streamed (a preamble before the
  call) appeared twice in the reply and in the saved message (KT-944). On an
  Ollama turn that offers tools, the first 512 bytes of an attempt are now held
  until the attempt ends: a replayed attempt's preamble is dropped, a
  successful one is shown, and a longer answer streams live as before.
- An audit step on a hosted large-context model (OpenRouter, LiteLLM, NVIDIA,
  Custom) could explore for hours, resending its whole history each round,
  because context pressure was never measured on that wire and the write
  window only opened at round 242 of 250 (KT-998). Pressure is now measured on
  a bounded step budget (the smaller of the model's window and 128 000
  tokens), for audits and HTTP workers alike, and an audit step writes its
  deliverable once it has spent 1 500 000 input tokens. Both budgets can be
  set with `KRONN_HTTP_STEP_CTX_BUDGET` and
  `KRONN_HTTP_AUDIT_STEP_INPUT_BUDGET`.
- The cost an agent reports itself is no longer lost (KT-997, backend part).
  Claude Code names it `total_cost_usd`, which Kronn did not read, and the
  default Claude route dropped it anyway; OpenRouter's `usage.cost` was never
  read. Both now reach the run's usage as integer micro-USD, summed per
  response, and stay unknown (never zero) when not reported. The audit
  timeline shows it per step.

- A workflow run now keeps the project it was launched in (KT-1015). A global
  workflow launched from a project lost that project after a gate approval or a
  resume and continued with no working directory, and its worktree was never
  cleaned at startup. A sub-workflow pinned to another project now runs in that
  project's repository instead of the parent's worktree; as a foreach child it
  is refused, since it would have to share the parent's worktree.
- One failing workflow no longer cancels the scheduler's tick (KT-1016): a
  missing variable or an unreachable tracker stopped the loop, and every cron
  occurrence of the workflows after it was lost for good. A tracker issue is
  now marked processed only once its run is admitted, so an issue refused by
  the concurrency limit or the preflight is polled again instead of never
  running.
- Workflow run lifecycle holes (KT-1018). Approving a gate whose worktree had
  disappeared continued the run in the main checkout; it now fails with the
  reason instead. A run paused on a gate keeps its concurrency slot, and a gate
  approval or an interrupted resume is refused while the limit is reached. A
  run that stops on an error removes its worktree right away (keeping a branch
  that holds unintegrated commits) instead of waiting for the next start, and
  a failing or hung `before_remove` hook no longer keeps the worktree. Adding a
  Gate to a workflow another one uses as a sub-workflow is refused, and a
  workflow imported from a repository's `kronn/` folder goes through the
  editor's save rules. Isolated workflow worktrees get the project's agent
  configs (`.mcp.json` and the others), so an Agent step keeps the project's
  MCP servers and its strict MCP config instead of the host's.
- Workflow worktrees no longer pile up as `prunable` entries (KT-985). A
  worktree a step created inside its run's worktree (`.kronn/pr-N`) is now
  removed with it, and at startup Kronn drops the stale entries of its own
  worktrees under `.kronn/` in every project, leaving the user's other
  worktrees alone. A run still keeps a branch that holds commits no base has,
  whether it succeeded, failed or was cancelled.
- A tracker issue title or a step output can no longer run as code in an
  Exec step (KT-1017). Saving a workflow now refuses any template value in an
  interpreter's inline code (`bash -c`, `python3 -c`, `node -e`…, attached
  forms like `-cCODE` or `--eval=CODE` included), except `{{run.id}}` and
  `{{time.now…}}`, and says how to write it safely: pass the value as a later
  argument the interpreter never parses
  (`["-c", "echo \"$1\"", "_", "{{issue.title}}"]`). A new `{{value|sh}}`
  filter renders one single-quoted shell word, but it is a quoting helper, not
  a way into inline code. Quick Exec applies the same rule when it is saved
  (an unchanged stored line stays editable, and still does not run), and the
  Quick Exec form and the workflow editor now show such a refusal in full,
  with the suggested arguments, instead of a generic error.
  A value may also no longer sit where an interpreter still reads its
  options (`["{{mode}}", "{{issue.title}}"]` with `{{mode}}` rendering to
  `-c`): it is accepted only after the inline code of a shell or Python,
  after `--`, or after a script file, and the run-time check verifies the
  rendered command with the origin of each argument. The same rule now
  sees through programs that launch others (`env`, `sudo`, `timeout`,
  `nice`, `xargs`, `busybox`…) and covers other evaluators (`awk`, `sed`,
  `osascript`, `lua`, `tclsh`, `Rscript`, `find -exec`, `git -c`, `ssh`,
  `docker run`, `npx -c`), whatever path or version suffix names them
  (`/usr/bin/python3.12`, `node18`, `.exe`); a value can never be the program
  itself; and the workflow bundle, the workflow and Artifact imports, the
  Quick Exec import and the `kronn/` import apply it too. An unsafe line is
  kept on save only when it is exactly the stored one (same step, position,
  name and arguments), and an unquoted shell value no longer gets an
  automatic fix, since `"$1"` would not print the same thing. It also knows
  that a shell never glues its script to `-c` (`bash -cx SCRIPT`), covers
  `make --eval` and `VAR=value`, `npm`/`pnpm`/`yarn exec`/`dlx`/`install`/`run`
  and `bunx`, `gdb -ex`, `tar --to-command`, `rsync -e`, `curl -K`, `vim -c`
  and `+cmd`, `sqlite3`, `mysql -e`, `psql -c`, `crontab` and `at`, refuses
  any value given to an interpreter it does not model, and refuses an
  `exec_stdin` value when the program runs its stdin as code (a shell or an
  interpreter without a script or inline code). A config restore imports a
  workflow that fails these rules disabled and leaves such a Quick Exec out,
  and its report names each one and why. Option clusters of launchers
  (`sudo -Eu`, `env -iS`), `docker compose`, git options and subcommands
  that run commands (`rebase --exec`, `submodule foreach`, `bisect run`,
  `git config` values), more launchers (`watch`, `flock`, `kubectl exec`,
  `chroot`, `strace`, `parallel`…) and package fetchers (`pip install`,
  `pipx run`, `uvx`, `go run`, `cargo install`, `gem install`,
  `deno run`/`eval`) follow the same rule.
- A run value can no longer reach a program Kronn does not model unless a
  human approved it (KT-1017). Every program is now either known to read
  its arguments as plain data (`echo`, `printf`, `date`…), parsed by the
  classifier, or refused: an Exec step or Quick Exec that passes a template
  value to any other program is refused at save and at run time, with the
  program named. The step editor and the Quick Exec form show a checkbox for
  such a line ("terraform receives values from the run; I confirm it treats
  its arguments as plain data"); only a human can tick it, an agent's save
  never sets it, and a bundle, an Artifact import or an import through an
  agent drops it.
- A run value given to a data-only program that still reads options (`date`,
  `seq`, `basename`…) is refused at run time when it renders to an option
  (`date {{x}}` as `-s…`), unless a literal `--` precedes it (KT-1017).
- A template value glued to an option (`-{{x}}`, `--{{x}}`, `-v{{x}}`) is
  refused unless the option before it is one the program reads a value from
  (`mysql -u{{user}}`, `git commit -m{{msg}}`, `--name={{value}}`) (KT-1017).
  `sqlite3 --cmd`/`--init`, the command after BSD `script FILE`, and jq's
  `-f`/`-L` files are code like `-cmd`, `script -c` and an inline program.
- An `exec_stdin` value reaching a program Kronn does not model is refused
  unless a human approved the step, as for its arguments (KT-1017).
- `run.*`, `time.*` and `now*` are reserved: a workflow, launch, trigger or
  CollectApiData variable of that name is refused at save and at trigger, and
  `{{run.id}}` / `{{time.now}}` always resolve to Kronn's own values
  (KT-1017). An approved CollectApiData source is no longer refused at run
  time.
- Kronn now trusts a run value without a human only in five exact shapes,
  `bash|sh -c SCRIPT NAME ARGS…`, `python3 -c CODE ARGS…`,
  `python3 SCRIPT ARGS…`, `node -e CODE -- ARGS…` and `node SCRIPT ARGS…`,
  with no other option and no value in the code or script, and in data-only
  programs (KT-1017). Every other line, `git`, `make`, `docker`, `npx`,
  `bash -ec` and wrappers included, needs a human's approval; code, option
  and program positions stay refused, approved or not. A templated
  `exec_stdin` is trusted only by data-only programs and those shapes; a
  shell reading its program from stdin, `/dev/stdin`-style scripts, `-f -`
  and `python -i` count as code.
  An approved Quick Exec now runs from its page, and "Suggest a fix" moves
  shell flags such as `-e` into a `set` line.
- An Exec line or Quick Exec an agent writes (bridge token or Kronn's agent
  tools) needs a human's approval for any run value, whatever its shape
  (KT-1017): the server records who last wrote each line, and an agent can
  neither approve nor launder a value through a `bash -c` script. Such a line
  is saved and the run refuses it until a human approves it; the save result
  names the waiting steps (`notice`, `kronn_notice` for agents), and the
  workflow page and step editor show "written by an agent: needs your
  approval" with the line and an approve action. Inline CollectApiData
  sources get the approval box in the editor.
- Whatever originates from an agent is agent-written, whatever the transport
  that carries a bridge token or an agent signal (KT-1017; residual for 0.15:
  a local agent that drops its bridge token is still trusted as a human through
  loopback): a `KRONN:WORKFLOW_READY` or `BUNDLE_READY` proposal accepted by a
  click, and a new or changed line of a `kronn/` file, wait for an approval in
  the editor; the creation banner and the approve sheet list the Exec lines.
  The writer is tracked per line (main, setup, stdin, each source) and a line's
  identity includes its step type and pinned scripts; fields a step type never
  reads are dropped on save. An agent never supplies a script hash, and an
  empty hash is pinned only by a human's save of that step. A human can approve
  an agent-written Quick Exec (writer and approval are stored apart). A config
  restore keeps approvals only from a backup this instance sealed. Launchers
  that start a default shell (`su`, `script`, `chroot`, `unshare`, `nsenter`,
  `sudo -s`, `newgrp`, `sg`) and stdin paths climbing to `/dev` count as code
  readers, and a script fed by a templated stdin must be a regular file at run
  time. `date` options are matched in clusters and abbreviations. Option
  values never hide a default shell (`sudo -u u -s`, `script -t 0 FILE`), an
  `awk|sed|make|psql -f` or `lua`/`Rscript` program file fed by a templated
  stdin must be a regular file, script hashes carried by an agent-origin import
  or an unsealed restore are blanked, the stdin line has its own writer, and
  the restore seal is compared in constant time. A script
  shape (`python3 tool.py …`) needs its script pinned in `exec_script_files`,
  checked at run time to be a regular file; a shell script given to `-c`
  never starts with `-` or `+`; shells are not trusted shapes on Windows.
  Only `echo`, `printf` (literal format), `test`, `true`, `false`,
  `basename`, `dirname`, `seq` and `date` stay data-only: programs reading or
  writing paths (`cat`, `grep`, `jq`, `cp`, `tee`, `rm`…) or the environment
  (`printenv`) need the approval. Every import drops an approval except a
  restore of this instance's own backup; the `kronn/` import keeps only one
  this instance gave to the very same line. One approval covers the whole
  step: the editor lists every line it covers and an approval no line needs
  is dropped on save. Agent background jobs run a saved Quick Exec with the
  same checks, and a code reader behind `npx`, `kubectl exec -i`,
  `docker compose run`, `runuser`, `xargs` or `parallel` stays refused when
  approved.

- Security: dependency advisories. Frontend overrides now pin `sharp` 0.35.5
  (GHSA-wq5f-xc86-pv6w, librsvg), `source-map-js` 1.2.2 (GHSA-68fv-2mgg-jv7q,
  denial of service), `dompurify` 3.4.16 (GHSA-p98j-92pf-mc4p,
  GHSA-6688-9rhm-gjv2) and `global-agent` 4.1.3, which drops the `sprintf-js`
  chain behind GHSA-hp3w-g68c-fv3c (no patched `sprintf-js` exists). Only
  `onnxruntime-node`'s install script uses `global-agent`.

### Changed

- Settings: in every agent card (agents, Ollama, external APIs) each tier's model picker now spans the card's full width, one tier per line, and its list opens taller. Model names share long provider prefixes such as "OpenCode Zen/…" and were unreadable in the narrow control.
- Agents no longer receive the machine's GitHub token by default (KT-1006, D2):
  `GH_TOKEN`, `GITHUB_TOKEN` and `COPILOT_GITHUB_TOKEN` reach Claude and Codex
  launches only for a connected project, and are removed from the inherited
  environment otherwise, Docker included. On upgrade, existing projects whose
  remote is on GitHub stay connected through the gh login and show a one-time
  notice with a "Turn off" button; new projects start not connected. Workflow
  Exec steps follow the same project setting, and a failed `gh` step says the
  project is not connected. `gh auth token` now runs asynchronously, with a
  5-second limit and a one-minute cache, instead of blocking every launch.
- A request whose bearer token matches neither the operator token nor a live
  bridge token is refused, even from loopback, where a request without any
  token keeps passing (KT-1006).
- The project and discussion terminal runs its command without a shell:
  quotes still group words, but `$VAR`, `~` and globs are passed literally
  (`find . -name "*.rs"` still works) (KT-1006).
- `config.toml` no longer holds secrets (KT-1007): provider and External API
  connection keys and the API auth token are stored encrypted in the database,
  and the encryption key stays in the OS keychain or the `encryption_key` file,
  kept in `config.toml` until two independent copies exist (two key stores, or
  one plus a recovery passphrase for that key); a sidecar-only install
  without a passphrase keeps it there. The first start moves
  existing values, checks each one decrypts back, keeps the previous file
  encrypted as `config.toml.pre-credential-store.enc`, and can be interrupted
  and rerun without loss. The `config.toml.backup` copy made before database
  migrations is written owner-only and without credentials. Downgrading to
  0.14.2 hides the stored keys until the next upgrade. See
  `docs/operations/key-management.md`.
- Plugins page: one export and one import flow, the plugin bundle, where each
  plugin's scope and CLI exposure are chosen on import. The per-plugin JSON
  export and the paste-a-spec import are gone, and a plugin is deleted from
  its detail sheet only, behind its two-step confirmation (KT-833).
- The release notes are now generated from the installers a release really
  carries (KT-1004): one direct download link per attached file, the version's
  CHANGELOG section above the install table, then the Linux and macOS install
  notes. A missing platform or CHANGELOG section fails the
  release job instead of publishing a draft that names absent files.
- A workflow launch card, in a discussion or on a Live Page, shows only the
  values you can fill as fields. The values Kronn resolves itself go into one
  folded line, "N values resolved at launch", closed by default, that lists
  each one's name, description and origin, without greyed-out fields
  (KT-1024).

## [0.14.2] - 2026-10-03

### Added

- The project card's Audit tab is now a timeline (KT-977): briefing,
  template, the audit's steps grouped as the pipeline runs them (documentation
  core, specialised audits, consolidation), validation, validated. Every step
  shows, before it runs, the file it writes and what it covers (from the new
  read-only `GET /api/audit/steps`, built from the chain the pipeline runs),
  then its status, a readable reason when it failed or was interrupted, its
  duration and when it last ran. A resumed run is shown whole: its steps are
  merged with the run it continued. A failed group resumes from its own button,
  and the timeline says that the consolidation reruns after it. The agent panel
  groups installed CLIs (recommended), HTTP agents and local models, shows the
  model of each level (⚡ Eco, 🎯 Standard, 🧠 Advanced, the recommended one)
  and warns about lower levels, local slowness and data sent to an HTTP
  provider. The briefing is filled in and saved from the timeline without
  opening a discussion, and a note explains what changed in the audit.

- Any HTTP agent can now run an audit, at the user's choice (KT-980): NVIDIA
  and named connections such as OpenRouter join Ollama and LiteLLM. Full and
  partial audit requests take an optional `connection_id`; the audit uses that
  connection's endpoint, key and model for the chosen level, and its
  validation discussion keeps the connection. A `Custom` agent without a
  connection is refused by name. Vibe, which has no file tools, still cannot
  audit.

- The Automation page lists the skills. "Skills" is a fifth type in the
  sidebar Filter, with its count, next to Workflows, Quick APIs, Quick Prompts
  and Quick Execs, and covers the built-in skills as well as the ones you
  wrote. A skill sits under every project that lists it among its default
  skills, and under "No project" when none does; the flat lists (Favorites,
  Recent) show it once. Opening one shows its sheet in the main column: name,
  description, category, the projects that use it, and its `SKILL.md` — rendered
  as Markdown without raw HTML (the same rendering as a repository resource) or
  as Source. Name and description are searchable, like the other types. The
  sheet is for reading: no variable, no launch. A skill is still edited in
  Config › Skills, which the sheet links to; a skill you wrote can be deleted
  from its row or its sheet, a built-in one cannot. A skill has no pin on the
  server, so its favorites are kept in this browser. Merging skills with Quick
  Prompts stays KT-906 (KT-914).

- Skills are real Agent Skills, written where agents look for them. Writing a
  skill into the repository now produces `.agents/skills/<slug>/SKILL.md` in the
  standard format (valid `name` and `description`, Kronn's own fields under
  `metadata`), never `kronn/skills/`, which keeps only what has no native home.
  A repository that already has `kronn/skills/<slug>` is offered the move, with
  its lock entry, identity and approvals following the skill and no duplicate
  left behind. The Skills tab gets "Migrate everything to .agents/skills" when
  skills sit in `.claude/skills`, `.gemini/skills`, `.codex/skills`,
  `.github/skills`, `.opencode/skill(s)`, `.cursor/skills` or `kronn/skills`:
  a recap lists every move (source → target) and every conflict (same slug,
  different contents — you pick the version, nothing is overwritten
  silently) before anything is written, and nothing is committed
  (KT-903).

- Each Agent step attempt exposes the CLI session it ran in and what it cost:
  `agent_provenance.attempts[].session_id` is the id Claude Code reports on its
  `init` line, the name of its transcript, and `cost_usd` is priced like a
  discussion reply (KT-894) — `null` with `cost_unknown_reason` when the
  counters or the rate are missing. Callers no longer have to find transcripts
  by the worktree name or a token added to the prompt. `task_exec_status` lists
  the worker's CLI sessions, rework attempts and relaunches included
  (`worker_sessions`, with their cost), and its compact view names the latest.

- The project's repository resources (`GET /api/projects/:id/repository-resources`)
  now describe both sides of every item. Its `status` is one of
  `repository_only`, `kronn_only`, `up_to_date`, `repository_newer`,
  `kronn_newer`, `conflict`, `approval_required` (or `native_skill` for a skill
  found outside `kronn/`). Each item carries the repository date (last commit's
  author and date, else the file's mtime), the Kronn date and `aligned_at`; its
  `required_secrets` with whether Kronn's stored configs hold each name; its
  ADR-005 level; and `write_preview`, every path a publish would write,
  `docs/AGENTS.md` and the router skill included. The listing also reports
  `can_write_repository` with its reason and `uncommitted_managed_paths`. What
  differs is not in the listing: `GET .../repository-resources/comparison?kind=&id=`
  returns, for the three states where the sides differ, a unified diff per file
  (`file_diffs`, the artifact's HTML included) and, for workflows, Quick APIs
  and Quick Execs, a field-by-field diff (`field_diff`). The Compare sheet asks
  for it when it opens and shows a loading state meanwhile.
- The sheet of a resource in the "AI & automation" tab (skill, Quick Prompt,
  Quick Exec, Quick API, workflow, artifact) now shows the resource itself, under
  its details: a "Repository / Kronn / Diff" picker over the file as the
  repository holds it, as Kronn holds it (masked, as a publish would write it) or
  what differs, using the same diff as the Compare sheet. A skill's `SKILL.md` is
  rendered as Markdown, with a "Rendered / Source" switch; every other kind is
  shown as text. A mode with nothing to show is off with the reason on hover
  ("not in the repository", "not in Kronn", "identical"). The sheet opens on
  Repository when only the repository has it, on Kronn when only Kronn has it or
  when the two are identical, and on Diff when they differ, saying which side is
  newer when only one moved. The text comes from
  `GET .../repository-resources/comparison`, which now answers for every
  resource, not only the ones that differ: `files` lists each file with its
  `repository` and `kronn` text (either absent when that side has no file, cut
  and flagged `truncated` past 512 KiB). Both sides are masked the same way,
  the repository's too — a secret typed by hand into a file in Git never
  reaches the texts, the diffs or the field view — while a `secret://NAME`
  reference stays readable. The listing still carries no content (KT-913).
- The skills the Kronn catalog provides that a project does not have yet
  ("Available in Kronn, not in this project": built-in ones and the ones a user
  wrote) open their sheet like every other row: the `SKILL.md` as Kronn holds
  it, rendered or as source, with the repository mode off ("not in the
  repository") and "Attach to the project" unchanged (KT-913).
- A native skill outside `kronn/` can be used in Kronn without `kronn.lock`
  (`POST .../repository-resources/skills/use`: a read-only reference to its
  path) or copied into Kronn as a managed skill
  (`POST .../repository-resources/skills/copy`, which writes nothing into the
  repository and replaces an edited copy only with `overwrite_kronn_changes`).
  The same skill under several skill folders is grouped by slug, every path
  kept, and flagged when the copies differ.
- The Automation sub-tab of a project's "AI & automation" tab filters by type
  (All / QP / QA / QE / Workflow), each chip with its count. It stacks with the
  location filter and the search, and every chip counts what choosing it would
  show given the others.
- The global Automation page filters by state (All / Favorites / Active /
  Inactive; only a disabled workflow is inactive) next to the type and project
  filters, and sorts its sidebar by name, last modification or type (favorites
  stay first). On a screen narrower than 640 px, the project tab's filters fold
  behind one "Filters (n)" button.
- `task_exec_update_validations({task_execution_id, validations, reason})`: the
  principal replaces the validations of an existing execution without
  relaunching it. The set replaces the current one, is held to the launch rules,
  and is journaled (`validations_replaced`) with the actor, the reason and the
  previous set; the room, the worktree, the attempts and the earlier validation
  results are untouched. It is refused while an integration runs, once the
  execution is terminal, and for a campaign run's shared gates.
- `task_exec_reassign({task_execution_id, validations, reason})`: the principal
  replaces the validations of an existing execution without relaunching it, with
  `validations` in place of `worker` (one change per call). The set replaces the
  current one, is held to the launch rules, and is journaled
  (`validations_replaced`) with the actor, the reason and the previous set; the
  room, the worktree, the attempts and the earlier validation results are
  untouched. It is refused while an integration runs, once the execution is
  terminal, and for a campaign run's shared gates. It is a change of an existing
  tool rather than a new one so the MCP catalogue does not grow.
- `task_exec_prepare` accepts the `validations` it will launch with and answers
  `launchable: false` (reason `invalid_validations`) for one that could never run.
- `tool_manual({tool: "task_exec_prepare"})` now states how a validation runs: one
  allowlisted binary and literal arguments, no shell, from the root of the
  worktree, with `pnpm --dir …` / `cargo … --manifest-path … --target-dir …` as
  the forms that replace `cd … &&` and `VAR=…`.
- Resources of a project's repository listing now say what they are linked to
  (KT-905). Each item of `GET /api/projects/:id/repository-resources` carries
  `uses` (what a workflow's steps or an Artifact's action blocks reference:
  Quick Prompts, Quick APIs, Quick Execs, sub-workflows, Artifacts) and
  `used_by`, as `{ kind, id, slug, name, missing }`; a reference to something
  the project does not hold is kept and flagged `missing`. A row shows a
  discreet "3 linked" count and its sheet lists "Uses" and "Used by", each
  entry opening the linked resource. Ticking a resource ticks everything it
  needs (recursively, loops included) with a "3 linked items added" line; a
  resource a ticked one still needs cannot be unticked ("required by
  nightly-triage"); "Align all" follows the same rule. Writing or loading a
  single resource announces its dependencies and includes them by default;
  leaving them out warns that it will only partly work.
- An audit, Full or partial, can run on Ollama or LiteLLM (KT-924). Both were
  refused on the ground that an HTTP agent has no filesystem, which stopped being
  true when Kronn gave them native file tools: the audit now hands the agent
  those tools, scoped to the project. Every path is canonicalised against the
  project and refused when it leaves it (`..`, an absolute path, a symlink), there
  is no shell, and a truncated read says so. The audit's agent is offered only
  `read_file`, `list_files`, `find_files`, `search_text`, `git_status`,
  `git_diff`, `git_log` and the four write tools — no `web_fetch`, no
  `git_commit`, no plan or REST-plugin tools. The model and endpoint come from the
  tiers and endpoints set in Settings → Agents, like a discussion or a workflow
  step. A step whose agent writes nothing is still recorded as failed, whether it
  left its file missing, still the template, or untouched. Stop reaches an HTTP
  agent's request and tool loop, which a process kill cannot. The refusal that
  remains (Vibe, NVIDIA, Custom) now names the agents that are accepted, and the
  audit's agent picker offers Ollama and LiteLLM. NVIDIA and Custom stay refused:
  sending a whole repository to a hosted service is a decision the audit does not
  take for you.

- An installed Ollama model can be updated from its card, and a Mac is offered
  the builds made for it (KT-930). In Config › Agents › Local models › Ollama,
  the download block now lists the installed models, each with an **Update**
  button, except a model confirmed up to date: it asks Ollama to pull that exact
  tag again, with the download's own progress, Cancel and error messages. A badge beside it says **Update
  available** when the official Ollama library's copy of that tag is no longer
  the one you hold, **Up to date** when it is, and **Not checked** whenever Kronn
  could not confirm either way (the registry did not answer, or the model is not
  from the official library): never "up to date" on a guess. The comparison
  downloads nothing: the SHA-256 of the registry's manifest for the tag is the
  digest Ollama reports locally. Answers are cached for hours; Refresh, and a
  finished update, check again instead. The block's folded summary counts the
  updates waiting. On a Mac with Apple Silicon running Ollama 0.34 or later, the `-mlx`
  builds (`gemma4:12b-mlx`, `qwen3.8:27b-mlx`) come first in the suggestions,
  marked "Optimized for Mac". The backend decides (`mlx_capable` and `version` on
  `GET /api/ollama/health`, from the host and the server's own version), never
  the browser's user agent; on any other machine the list is unchanged.

### Changed

- The Ollama card's "Download a model" block is folded once a model is installed
  (KT-930). It was always open, and took the card over even with a full model
  library. It stays open for a first use, remembers your choice in this browser
  and, folded, says how many suggestions it holds and how many downloads are
  running; a download in flight stays visible, with its Cancel. The suggestions
  are now one portable model per hardware tier — `qwen3.5:4b`, `qwen3:8b`,
  `qwen3:30b-a3b` — in place of the former six, each with the repository run that
  shows it exists, and all five are checked against the Ollama library (see
  `docs/operations/ollama-local-models.md`). Each suggestion shows its real
  size, read off the library's manifest rather than typed into Kronn; when the
  library does not answer, no size is shown instead of an invented one. The
  card draws from your local Ollama first and fills in what the library says
  when it arrives (answers are cached for hours, and the only thing sent is a
  library tag name).

- No prompt Kronn sends to a model lists your other Kronn projects any more
  (KT-926). The steps of a Full or partial audit, and every discussion (the
  audit's briefing and validation included), orchestration round and workflow
  Agent step, used to carry the name and absolute path of every other project
  registered in Kronn; the audit steps also asked the agent to read their
  `docs/AGENTS.md` and to write a `## Suggested companion repos` section into
  the audited repository's own `docs/AGENTS.md`. That prompt goes to the model
  provider, which may be a remote service with no relation to those projects,
  and the section landed in a versioned file; for an HTTP agent, whose file
  tools cannot leave the project since KT-924, the instruction to read another
  repository contradicted the tools. The only other repositories a prompt names
  are the ones you linked to the project yourself ("Linked repos" on the
  project): every audit step names them inline, and discussions and workflow
  Agent steps keep reading them from the project's `docs/linked-repos.md`, as
  before. Nothing else about the audit changes: it still describes the
  repository from what the repository says. A `## Suggested companion repos`
  section an earlier audit left in a `docs/AGENTS.md` is not removed by this
  change.
- The Plugins sidebar no longer carries a per-project tree, so each plugin is
  listed once (a global plugin used to appear once per project, and again
  under "No project"). It is a flat list: Favorites and "Recently tested"
  (both collapsible, and taken out of the full list) then "All plugins", each
  row keeping its scope chips ("All projects · 3 projects"). Project, Health
  (error / to check / ready) and Local sync (available in local CLIs / not
  synced) join Type in the filter panel; the filter icon stays lit while one is
  set, and "Clear filters" resets them all. The Project filter drives the
  overview panel, whose summary and "Test all" / "Test the project" button
  follow it. A plugin's scope is now edited only from the Access tab of its
  sheet.
- The global Automation page's search, Filter and Sort are back in the sidebar,
  under the title, as on Plugins and Discussions. The Filter panel unfolds
  under the search with a full-width select each for Type (with counts), State
  and Project, and "Clear filters"; the icon stays lit while one is set. The
  filter bar KT-904 had put above the list is removed, and `/` still reaches
  the search.
- The Automation sidebar is regrouped and lighter (KT-916). Under the search, a
  "Group by" control — Type, Project or None, Type by default and remembered in
  this browser — splits the list into collapsible groups (a coloured dot, the
  name and the count), or keeps it flat. The panel of three selects and the
  separate Sort button are gone: the filters are chips on a line that wraps —
  a type chip that reads "All" until you pick one (its list shows each type with
  its count), "Pinned", "Active" and "Recent" toggles that stack with it and with
  the search, and "+ Project", which turns into a removable `project ×` chip.
  "Clear filters" appears only while a chip is set. Rows are 44 px: name, then
  the trigger, the step count and the state of the last run for a workflow; the
  pin and the ⋯ menu still show on hover. The Favorites and Recent sections are
  replaced by the "Pinned" and "Recent" chips ("Recent" keeps the last 20
  automations you opened, latest first). The order is set from the header's ⋯
  menu: name, last modified, last opened, and reverse. A skill still sits under
  every project that lists it. The type list is now in the order Workflows,
  Quick Prompts, Quick APIs, Quick Execs, Skills, and the "Inactive" state
  filter is gone (an inactive workflow is shown by its ○ icon; "Active" hides
  it).
- `not_published`, `repository_modified` and `kronn_modified` are now
  `kronn_only`, `repository_newer` and `kronn_newer`; a resource that exists
  only in the repository is `repository_only`. A resource that exists on both
  sides but was never aligned is `up_to_date` when identical and `conflict`
  otherwise. `approval_required` is a status of its own, and only for the
  kinds Kronn can execute.
- Importing a repository resource no longer silently replaces a Kronn copy
  that holds edits the repository lacks: the import is refused unless the
  request sets `overwrite_kronn_changes` (the "keep repository version" choice
  on a conflict does).
- The lock records `N2` rather than `N0` for a workflow or a Quick API, and
  `N1` for prompts, skills and Quick Execs.
- The router skill `.agents/skills/kronn/SKILL.md`, written on every
  publication, now briefs an agent that opens the repository without Kronn:
  what `kronn/` is (index, lock, levels N0/N1/N2), how to run a Quick Prompt, a
  Quick Exec (secrets passed by name through the environment, never written)
  and a skill by hand, what only Kronn can run (workflows, Quick APIs, living
  artifacts), why and where to install Kronn (links from the README) and to
  read a Quick Exec before running it. The file carries its model version
  (`metadata.version`); a copy a human edited is still refused, not replaced.
- Claude Code sessions launched by Kronn no longer load the workstation's
  automatic memory (`MEMORY.md`): `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` is set for
  workflow Agent steps, `task_exec` principals and workers, about 8.8k fewer
  tokens on the first call and on every re-read. A native discussion turn is off
  by default too; start the backend with `KRONN_CLAUDE_AUTO_MEMORY=1` to keep it
  there. See [Claude auto-memory](docs/operations/claude-auto-memory.md).
- The repository resources of a project are masked ahead of the first listing
  instead of on it. A background task renders the workflows, Quick Prompts,
  Quick APIs, Quick Execs and Artifacts of every project a couple of seconds
  after the backend starts, and again once they have stopped being edited
  (from the API, an agent tool, an import or a workflow run alike, with a
  debounce), filling the memory Kronn already keeps for that (capped at
  48 MiB, and the task stops when it is nearly full). It never delays the
  startup or a request — it reads the database in short slices, masks off its
  lock, breathes between two resources and stops with the backend — so the
  first listing after a restart reads from memory like the following ones.
  Reads copy less: a rendering shares its document and files with that memory,
  the workflow references, the approval fingerprint and the field diff no longer
  copy the JSON they read, each resource and each repository file is read once
  per listing, and only the project's own rows are read. Nothing changes in the
  answers, byte for byte, nor in what is masked (KT-915).

### Fixed

- Testing a LiteLLM connection no longer fails with "Could not persist the
  saved connection's model catalog" (KT-939). A LiteLLM proxy lists a model once
  per deployment; the second copy broke the catalogue's unique key and the whole
  refresh rolled back, leaving the model pickers empty. A model listed twice is
  now stored once.

- A Full audit in which a step fails no longer invalidates the whole run.
  Until now one failed step — often for an outside reason, such as the Mac going
  to sleep — left the run Interrupted with no validation discussion, even when
  the other fifteen documents existed. The run still ends Interrupted (only a
  complete run can be validated and earn the Validated badge), but it now gets a
  validation discussion for the steps that succeeded, which names the steps to
  redo and tells the agent not to validate their documents — unless the step
  that failed is the one that writes `docs/AGENTS.md`, the entry point every
  other document hangs off: without it there is nothing to validate, so the run
  stays Interrupted with no discussion and the Resume button still names that
  step to redo. The documentary check that refuses a run with an invented link
  still applies. The progress is now the exact number of steps that succeeded,
  the ones after a failure included — a run that lost step 5 of 16 reads 15/16,
  no longer 4 or 16. The Resume button names the steps it will run ("Resume —
  redo step(s) 5"), and a resume runs only those: a resumed run now records the
  steps it carried over, so resuming it again no longer replays the whole
  chain, and a step that was started but never finished is no longer mistaken
  for a successful one (KT-931).

- The project card follows an audit it did not launch, or one still running
  after a page reload (KT-994). The card used to miss it: the launch button
  stayed active (a second audit could start over the first), the running step
  showed as interrupted and the agent panel stayed editable. During an audit
  the panel now shows who runs it (agent, tier, model) and cannot change, the
  button reads "Audit running…", and the briefing waits for the end. An HTTP
  agent's activity shows as it happens (`read_file · package.json (12)`), as a
  CLI's did. Each step shows its tokens. A partial audit marks the step it
  runs, keeps the other results and counts once finished.

- A native Ollama audit can write its documents again (KT-967). Five Kronn
  defects kept a local model from producing an audit step. The main one: the
  output budget (`num_predict`) was sized once, on the small first-turn
  window (about 1,900 tokens), and never followed the window as it grew, so a
  `write_file` holding a whole document was cut off and, since Ollama only
  emits a completed tool call, nothing was written. The model seemed to
  announce its write and stop. The output budget now follows the window. In
  an audit, forced convergence also keeps the write tools, a repeated read
  stays refused without withdrawing `read_file`, the last eight rounds (or
  the last quarter of the context) keep only the writers, and a step that
  wrote its document is no longer failed for reaching the round ceiling. On
  the same audit step, recorded raw, qwen3.8:27b-mlx and qwen3.6:35b-mlx both
  went from failing to writing a complete, cited document.
  A full audit on qwen3.6:35b-mlx then completed 7 of its 16 steps. Most of
  the failures traced back to Kronn, and these are fixed:
  - Two tool calls that Ollama sent in parallel were merged into one call with
    no arguments. The model got "missing required field `path`" and copied the
    empty call from its own history. Each call now keeps its own arguments.
  - Filling `docs/AGENTS.md`, the model also wrote four later steps' documents,
    and those steps found nothing to rewrite. An audit step now writes only its
    own document (the consolidation step reviews them all).
  - The date reached the model through three exact phrasings, and step 8
    matched none, so its TD files were dated 2025. Every step prompt now
    states today's date, and a `{{DATE}}` left alone in a finished document is
    filled by Kronn.
  - Diagnostics now say what to fix: a forgotten field is named instead of the
    file being called an untouched template, a cited directory (with or
    without a line) is reported as a directory rather than a missing path, a
    comment written inside a citation marker is told to move outside it, and
    a link written from the repository root names the link to write from the
    document's folder.
  - Between two attempts Kronn rewrote a step's document itself, so the
    receipt the model held went stale, and the final write window had already
    withdrawn `read_file`: the model could no longer write its own document.
    A step now rewrites its own document without a receipt; every other file
    keeps the requirement.
  - The security step looked for keys by extension only (`*.pem`, `id_rsa*`).
    It now also treats the file beside an `X.pub`, and anything under `.ssh/`,
    as a key: committed keys were found in 0 of 3 runs before, 3 of 3 after.
    During an audit, `read_file` refuses a file holding a private key, so the
    key never reaches the model, which on a hosted model would mean leaving the
    machine.

- Codex, launched by Kronn in a discussion or a room, can use Kronn's own
  tools again (KT-953). Kronn starts Codex non-interactively, so a tool left on
  "ask" was refused ("MCP tool call requires approval, but approval policy is
  never"): Codex could not read a message, post one, attach a file, generate a
  media or create a task — even with full access. Kronn now approves its own
  tools, and only them, in the configuration it hands Codex at launch (so it
  no longer depends on the sync of `~/.codex/config.toml`) and in the Kronn
  entry of that file; your other MCP servers keep Codex's own setting. Claude Code and Copilot CLI
  without full access hit the same wall for a fresh install: they now get
  Kronn's tools, and nothing else, explicitly allowed (Claude:
  `--allowedTools=mcp__kronn-internal`; Copilot: `--allow-tool=kronn-internal`).
  Full access and task workers keep their current permissions.
  Native MCP posts no longer start an extra answer from their own discussion
  agent merely because the CLI supplies a runtime session id. Joined peers
  and explicitly addressed responders keep their routing.
  Native ACP sessions also receive the owned Kronn bridge without a project;
  the project-server filter no longer removes it. Its scoped tool permissions
  cover reads and writes without requiring full access.

- Native tool history now keeps reported names, redacted argument excerpts
  and observed completion/error status, correlating updates by call id.
  Repeated calls remain distinct; missing metadata is shown as unknown.
  Command output, MCP results and patch bodies are not copied into the trace
  (KT-953).

- A link an agent writes to a file on its machine now leads somewhere
  (KT-954). Agents often hand over a file by its path
  (`[the GIF](/private/var/…/loop.gif)`); the link resolved against Kronn's own
  address and opened nothing. When the agent's message is saved, Kronn now
  attaches the files it links that sit in the agent's own folder or in the
  project. Known credential filenames and directories (including `.env`,
  private keys and `.ssh`) and Kronn's data directory are excluded; each
  message can add at most eight files and read 64 MiB in total. Persisted links
  identify the exact attachment, including when two files share a name. Images,
  videos and text open in the attachment viewer; other files download under
  their original names. Unavailable paths show a reason instead of a dead
  link. Project-relative paths open the project viewer at the requested line;
  attached Markdown images render inline. A discussion without a project runs its agent in its own
  folder (`~/.kronn/discussions/<id>`) instead of the system's shared temp
  folder. If that folder cannot be prepared, the turn stops with a visible
  error instead of falling back to shared temporary files. This working
  directory and the attachment filters do not sandbox
  the CLI's filesystem access.

- HTTP audits can write more than twelve findings and their index within a
  dedicated bounded budget. A missing artifact after a tool ceiling now keeps
  that cause in its persisted warning (KT-951). Full audits correct verifiable
  bundled citations, retain originals, and retry remaining documentary blockers
  at most twice. Resume includes previously successful steps whose documents
  failed the final gate; invented paths and invalid lines still prevent
  validation, and human sections remain protected (KT-952).

- An HTTP audit interrupted by a provider error now keeps that cause in the
  step recap alongside any missing-output warning. A 429 identifies a rate
  limit or exhausted quota and no longer suggests incompatible tools. Provider
  bodies stay out of this diagnostic and partial files are preserved. This
  failure does not automatically retry the request or replay tool effects
  (KT-955).

- A Full audit gives the model the exact error when its dimension-coverage
  table is incomplete, using the existing limit of two corrective attempts.
  Resume recomputes that feedback from the saved index. The table must still
  pass every check; provider failures do not trigger this correction, and
  earlier TD files and human-owned sections are preserved (KT-956).

- HTTP audits and discussions can read fresh repository content after writing
  it. Previously only orchestration workers invalidated cached observations;
  an audit could receive a pre-edit file or lose its reader as a repeated call.
  Successful mutations now invalidate those observations and restore readers
  withdrawn for repetition, while call ceilings, error circuits and cached
  write effects remain enforced. HTTP token counters also reach the audit's
  per-step telemetry, summing each provider response once and preserving
  unknown usage instead of showing zero (KT-948).

- Images attached to a discussion now reach HTTP vision models as image input:
  OpenAI-compatible connections receive data-URL parts and Ollama receives
  native image arrays. The model is explicitly told when an image cannot be
  seen (unknown capability, unreadable file, unsupported format or request
  limit), instead of receiving only a path and guessing its content. The model
  catalogue exposes an independent Vision capability and imports image-input
  declarations separately from image generation. Large uploads are downscaled
  for transmission without changing the original. A discussion's own attached
  files are readable outside the workspace, while attachment edits and reads
  of unrelated outside files remain refused (KT-946).

- Agent instruction templates now defer language and test requirements to the
  project's parameters. New adapter files no longer copy an English language
  default, and re-auditing an existing managed block removes its unconditional
  English rule while preserving user content. The testing checklist follows
  the configured test policy, and links to Project parameters reach a real
  Markdown heading.

- The context a local Ollama model is given on a Mac is computed from the model
  and no longer cut from the installed RAM (KT-943). The ceiling used to be one
  slice per RAM size — 65,536 tokens on a 64 GB Mac, for every model — which is
  four times too prudent for `qwen3.8:27b-mlx`: only 16 of its 64 layers cache
  anything (the others keep a constant state), so a token costs its cache 64 KiB,
  and 262,144 tokens take 16 GB next to its 18.2 GB of weights, inside the
  roughly 48 GB macOS lets the GPU use. With nothing configured, the ceiling is
  now the smaller of the model's own window and what the GPU budget
  (`iogpu.wired_limit_mb` when set, else 75 % of memory) leaves once the weights
  and a safety margin (10 %, at least 2 GB) are taken, over the cost of a token
  of cache. That cost comes from the model itself — `/api/show` for a GGUF
  model, the `config.json` in Ollama's store for an MLX one, whose `/api/show`
  does not say — counting only the layers with full attention, and follows
  `OLLAMA_KV_CACHE_TYPE` (q8_0, q4_0) when the server sets it. That model now
  runs at its whole 262,144 on 64 GB, about 76,000 on 32 GB, and a dense 70B at
  about 19,000 on 64 GB. When anything is missing — the attention shape, the
  weights, a cache type Kronn cannot price, a model with a sliding window — the
  RAM slice applies exactly as before, and so does it off Apple Silicon. A
  Settings override and `KRONN_OLLAMA_NUM_CTX_CAP` still win, and the ceiling of
  a native MLX task worker stays at 32,768. The model list says where the figure
  comes from — "model estimate (weights + cache)" next to "model window",
  "machine memory" and the others — and a run held below the model's window
  names it in its notice. See
  [Ollama local models](docs/operations/ollama-local-models.md#the-ceiling-is-computed-per-model-kt-943).

- A native backend that relocates its data directory (`KRONN_DATA_DIR`) keeps
  listening on its configured host instead of `0.0.0.0` (KT-936). The variable
  used to stand in for "running in Docker", so such a backend was refused at
  boot by the LAN guard unless `KRONN_HOST=127.0.0.1` was set. Only a real
  container binds every interface now.

- The model list of Config shows the models OpenCode declares in a project
  too, and a launch runs the model you chose (KT-928). OpenCode builds its
  model list per working directory — its user-level config plus the
  `opencode.json` of that directory — while Kronn read it from a neutral one,
  so a provider only a project declares, a local Ollama for instance, was in
  every run of that project and in no selector. Kronn now also asks OpenCode
  from each registered project that has its own `opencode.json(c)` (or
  `.opencode/opencode.json(c)`; the files are only checked for, never read),
  and adds what comes back: a model only a project offers says so in its
  description, nothing is listed that OpenCode did not report, and a project
  that fails to answer is left out without failing the refresh. The reader also
  accepts a model list grouped by provider, which it used to drop whole. On
  the launch side, a model that the session does not list was silently
  replaced by OpenCode's own default while the discussion kept showing the one
  you picked; that launch is now refused with a message naming the model, and
  nothing is sent to the agent. A value of another session option (an effort
  level, a mode) can no longer be taken for a model.
- An audit on OpenCode reads a versioned environment template and no longer
  aborts when a read is refused (KT-927). OpenCode guards `*.env.*` by pattern
  and asks Kronn about a read without saying which file, so `.env.dist`, like
  `.env.example`, `.env.sample` and `.env.template`, was refused together with
  the real `.env` — and OpenCode ends its whole turn when a question is
  refused, so one template read aborted the step. Kronn now starts OpenCode
  with a read policy: the templates are readable, `.env`, `.env.local` and the
  other real environment files stay refused, and a refusal reaches the agent as
  the tool's answer instead of ending the turn. For the other ACP agents the
  broker refuses a read of a real secret file, or of a link to one, even with
  full access, and allows the templates. A project that already passes its own
  `OPENCODE_CONFIG_CONTENT` keeps it. See
  [auditing with an ACP agent](docs/architecture/audit-acp-agents.md).

- "Cancel" stops an audit on an ACP agent in seconds, and the partial audit can
  be cancelled at all (KT-927). `cancel-audit` killed the process it had on
  record, which for OpenCode — and for Claude and Codex through their adapters —
  is a lifeline that does no work: the audit believed the step over while the
  agent kept reading and writing, for about eight minutes on an OpenCode run. The
  stop now cancels the agent's ACP session and shuts its process down, with
  what it started. The partial audit had no cancellation whatsoever, for any
  agent: Cancel set a flag nothing read and the refresh ran to its end; it now
  stops between steps and during one, ends as Cancelled, and leaves the baseline
  alone.

- The steps of an audit on an ACP agent record the tokens they consumed
  (KT-927). Only Claude's own stream was read, so every step of OpenCode — or of
  any ACP agent, Claude and Codex included — counted 0 tokens, per step and per
  run. The recap now keeps input, output and cache read/written apart, as the
  runtime reports them (migration 205), for the Full and the partial audit. A
  runtime that reports nothing gives an unknown figure (`—`), never 0; the run
  total is unknown until a step has reported.
- A local model can now read a large API response in parts instead of losing it
  (KT-929). The `api_call` tool of the HTTP agents (Ollama, LiteLLM, NVIDIA)
  takes an `extract`, a JSONPath applied to the response, the same one workflows
  and the CLI bridge already took; only what it selects comes back. Until now a
  response too big for the window was shortened with the advice to "ask for a
  part you have not seen", and the tool had no way to ask. The model asked again
  for the same thing, was refused as a repeat, and the turn ended half done: a
  SpeedCurve answer with LCP, FCP, INP and TTFB missing. A shortened API result
  now says what it holds (its keys, with the paging shown as values, the length of
  its main list, the keys of one element down to its nested objects) and gives
  paths that select something on that very response, one of them for a whole
  element. A call that differs from the previous one only by its `extract` or a
  query parameter is a new question and runs; only an identical call is answered
  as a repeat. A result that was already an extract is told to select less
  instead. Measured on a 198 KB answer of a hundred runs in a 32K window: the
  first result is shortened to 8 KB, one targeted call returns the four metrics of
  all runs in 2 KB, and the conversation stays at 19,319 of 32,768 tokens. The
  window itself is unchanged: a discussion already runs `qwen3.8:27b-mlx` at
  65,536 tokens on a 64 GB Mac, and the 32K ceiling applies only to a native MLX
  worker (see `docs/operations/ollama-local-models.md`).

- A room that a CLI peer joined without being identified opens again
  (KT-925). The bridge joins such a peer as `Unknown`; the discussion detail,
  its default targets, native replies and room imports then failed with
  "unknown persisted agent type", and the room never rendered. That peer is
  now skipped as a typed target and logged. The bridge also recognises
  OpenCode, which was joining as `Unknown`, and a discussion whose first load
  fails says why, with a retry, instead of loading forever.

- Frontend dependencies: `brace-expansion` is pinned to 5.0.12, which fixes
  GHSA-qhr7-859c-m2p7 and two related advisories (denial of service by
  recursion, quadratic expansion). It is only used by the lint tooling.

- Backend tests: the workflow test that reads a running step's tool call no
  longer depends on a Claude CLI being installed on the machine. The agent
  preflight now accepts an agent served by a test ACP route, so the test
  passes on a CI runner without `claude` on the PATH. Nothing changes outside
  tests.

- The Automation sidebar folds every group, the first one included (KT-921).
  The group that held the open automation was forced open, and the first group
  (Workflows) almost always does: clicking its header did nothing. A group now
  folds and unfolds like the others, whatever it holds, by type or by project;
  the open automation stays open in the main column. A search or a multiple
  selection still lays the groups open. With "None" there is no group, hence
  nothing to fold.

- The Skills type lists the skills a project actually uses, wherever they come
  from (KT-921). A native skill of a repository that you "used in Kronn" from
  the AI & automation tab (`block-migration` in `.agents/skills/`, say) had no
  place on the Automation page, which only read the Kronn catalog and the
  projects' default skills. It now sits under its project, with where it lives
  ("Repository · .agents/skills"), and its sheet shows the `SKILL.md` read from
  the repository — masked and rendered as safe Markdown like any repository
  file, and read only for a skill the project really uses. So does a skill Kronn
  published into a repository (`kronn.lock`). Such a skill is edited in its
  repository: the sheet offers neither the Config link nor a delete. New routes:
  `GET /api/projects/used-skills` (all projects at once, two small reads each)
  and `GET /api/projects/:id/repository-resources/skills/content`.

- The Automation list no longer shows the whole skills catalog (KT-921). In
  "All" and in Skills, only the skills used by at least one project are listed
  — attached, referenced from a repository, or published into it. The others
  wait at the bottom, folded, under "Voir les skills disponibles (N)", in the
  three groupings. A search still finds them and lays the section open; the
  type and project counters and the library total count what the list shows.

- The skills of a discussion are grouped, searchable, and include the ones a
  repository holds (KT-923). The skill picker of "New discussion" and of a
  discussion's settings listed the whole catalog flat, without the native
  skills of the project's repository (`block-migration` in `.agents/skills/`
  could not be picked). Both now share one picker with the Automation page's
  logic: "Utilisés par ce projet" first (attached, referenced from the
  repository or published, with "Dépôt · .agents/skills" for a repository
  skill), then the skills already ticked, then the rest of the catalog by
  category behind "Voir les skills disponibles (N)". A search on the name or
  the description lays out what matches; a discussion with no project shows the
  catalog by category. Nothing is fixed in the front: the lists are read from
  `GET /api/skills` and `GET /api/projects/used-skills` each time the picker
  opens, the section follows the project chosen in the form at once, and a skill
  used, published or attached since — or gone from the repository — shows or
  disappears on the next opening, without reloading the page. A ticked skill
  that no longer exists stays visible, flagged, so it can be removed. A
  repository skill is stored as `repository:<project>:<slug>` in the
  discussion's `skill_ids`, and the agent really receives it: at each send the
  backend reads its `SKILL.md` from the project's repository, for a path the
  project uses only, never through a symbolic link or out of the repository,
  masked like any repository text and cut at 64 KiB, then injects it in a
  "Repository Skills" block of the prompt (compact for the agents that take
  compact skills). A skill it cannot load — another project's, no longer used,
  file gone — is said at the head of the reply, never dropped silently. A
  `SKILL.md` edited between two messages is read again by the second. Only the
  `SKILL.md` is injected; skills with extra files stay KT-919.

- The AI & automation tab of a project with many automations no longer takes
  seconds to load (about 5.2 s in front_site, the same on every read).
  Each read rendered every automation and masked its secrets again, and built
  the diffs of every differing one. The listing now carries no diff, only the
  status; the diffs come from `.../repository-resources/comparison` when
  the Compare sheet opens. The masked rendering of a resource is kept in memory
  under a fingerprint of the content it was made from, so the same content is
  never masked twice, and text that cannot hold a secret no longer goes through
  the masking regexes (a check on the literal every match must contain, with a
  property test that the output is unchanged). Masking is otherwise the same:
  the same patterns, the same non-leak tests. The links between resources
  (`uses`, `used_by`, the "N linked" badge, the transfer announcements) stay in
  the listing and do not depend on the diffs: on 120 resources, 40 of them
  workflows of 15 steps, they cost about 2 ms when nothing is published and
  about 9 ms when every resource has its repository file, out of about 100 ms.
- An approved delivery the integration sends back (a validation that goes red, a
  merge conflict) no longer stays in `ChangesRequested` with nobody working it
  and nobody told. The send-back now re-activates the worker with the failing
  command, its exit code and its output (a joined CLI is re-offered the next
  attempt, a native worker is redispatched) and posts a notice, with the same
  evidence, to the principal that approved. The principal can also run the
  integration again on the same approved delivery with `task_exec_resume` when
  the failure did not come from it (a flaky test, the environment): no new
  delivery, the validations already green for that candidate are not re-run, and
  it is refused once the worker committed or delivered again.
- `task_exec_launch` no longer accepts a validation Quick Exec can never run
  (`cd frontend && npx tsc -b`, `CARGO_TARGET_DIR=… cargo test`, a pipe, a
  binary off the allowlist). It was accepted, the worker delivered, the review
  approved, and the integration then refused the command (`` `cd` is not in the
  Quick Exec allowlist ``) and sent an approved task back to `ChangesRequested`.
  The launch, the campaign policy and the preflight now refuse it up front, with
  the form that runs.
- The brief of a worker with a shell no longer tells it to "run the validations".
  It runs the targeted tests; the long validations the principal persisted are
  played by Kronn at integration, and the worker commits and delivers in the same
  turn without waiting on a background command. A full `cargo test` started in the
  background outlived the 600 s shell limit, the worker handed the turn back to
  wait for it and ended without delivering (`worker_completed_without_delivery`,
  twice on KT-847).
- The merge commit Kronn creates when it integrates a task branch now carries
  the `Signed-off-by` of the configured git identity, so a repository that
  enforces the DCO no longer turns the release PR red on it.
- `task_exec_commit` (and `git_commit` for native workers) can finish a merge in
  progress: when a worker integrates the target branch into its own, Kronn
  commits the merge with both parents and the sign-off instead of failing on
  git's "cannot do a partial commit during a merge". It refuses, without
  touching the merge state, while a conflict is unresolved or a path outside the
  merge and `files` is staged. The worker brief now says how to integrate the
  target branch and never to erase `MERGE_HEAD`: a single-parent commit made
  the target's files look added on both sides at integration.
- One exhausted provider quota that escalated several executions no longer
  keeps each of them from going back to that provider: reassigning one of them
  to the same provider now counts as the human "the quota is back" signal for
  the whole outage and re-arms it, so the others stop blocking whichever is
  reassigned first. A new real quota failure blocks the provider again.
- When the provider's refusal announces a reset time (Claude Code's
  `resets 4:20pm (Europe/Paris)`), Settings → Agents now shows "Rearmable at
  16:20" beside the re-arm button. It is a hint only; nothing re-arms
  automatically. See [Provider quota re-arm](docs/operations/provider-quota-rearm.md).
- The cost shown for an agent reply is no longer a guess. It was the reported
  token total split 60/40 into input and output at one fixed rate per agent, so
  a Codex run that was 98.6% cache reads (25.2M tokens, about $13.5 at API
  rates) showed $111. The cost is now computed from the four counters the
  runtime reports (input not served from cache, cache reads, cache writes,
  output) at the rates of the model that served the reply, and Codex's
  `cached_input_tokens` is now read. When the counters or the model's rate are
  missing, the cost stays unknown, and the execution card says why (a total
  only, a model with no confirmed rate). Rates cover the GPT-4.1 to GPT-5.6 and
  Claude 3.5 to Fable 5.1 families, checked against LiteLLM's price list; a
  model outside them is unpriced until its rate is confirmed. Replies
  already stored keep their earlier cost.
- The in-app token total no longer hides the cache. The discussion header and
  the execution card show the real input, the cache reads and the output apart
  once every reply reported them, and flag a split that covers only some
  replies. The `session_budget` signal reports the four traffic counters and
  the cache share beside its `traffic_tokens` axis; the axis itself still counts
  cache reads, as it was calibrated to.
- A model that goes silent now fails the run instead of freezing it, and
  stopping a run frees the model (KT-932). On 30/09 a laptop slept in the middle
  of a generation: Ollama was idle when it woke, but OpenCode kept an open,
  mute connection to it and the step stayed frozen until the process was killed
  by hand — the 600 s limit on event streams only covers what Kronn sends to the
  browser. ACP agents and the native HTTP agents (Ollama, LiteLLM, NVIDIA,
  external API) now carry an inactivity watchdog on the model's own output.
  Progress restarts it — every chunk of an HTTP stream, every frame of an ACP
  agent, a reasoning chunk that shows nothing included — so a slow model that
  keeps talking is never cut; a silence of the full delay fails the run with a
  message saying what stopped, for how long, how far it had got and what Kronn
  did about it, and cancels the generation. The delay is the discussion's
  **Agent inactivity timeout** (Config › Server) or the step's
  `stall_timeout_secs`, and never less than 15 minutes in a discussion, so the
  first token of a large model loaded cold gets through; anywhere else it is 15
  minutes. A stalled step is recognised as a stall by its `on_timeout` routing,
  as before. A request that is not streamed (constrained JSON) has nothing to
  watch while it runs and keeps only its own timeout. Stopping an agent — Stop,
  a cancel, a kill — closes its connection to the model, which is what makes
  Ollama stop generating instead of finishing for nobody while the next request
  queues behind it: the HTTP stream is dropped, and an ACP agent is cancelled
  and shut down with its whole process group. Both are covered by tests against
  a simulated Ollama that watches the connection. A long but silent ACP tool
  call — OpenCode running `cargo test` or a build — is not mistaken for a dead
  model: while a tool call is open the watchdog measures silence against a
  bound of its own, eight times the model's delay, and hands the clock back to
  the model the instant a terminal update closes the call; a tool call that
  never closes is still cut, by its own bound, with a reason naming the tool.
  See [Agent timeouts](docs/architecture/overview.md).
- A tool call the model wrote badly no longer ends an Ollama turn, and the
  failure no longer blames the context window (KT-942). Ollama reads the tool
  call itself — Qwen writes it as XML — and when the text is malformed it ends
  the stream with an error such as `XML syntax error on line 13: element
  <parameter> closed by </function>`; Kronn took that for fatal and stopped the
  turn, with the note about the context window (« Kronn is running it at 65536 —
  raise it with `KRONN_OLLAMA_NUM_CTX_CAP` ») ahead of it, pointing at a setting
  that had nothing to do with it. The same request is now sent again, at most
  twice: generation is stochastic and a second try usually yields a valid call.
  Nothing is added to the prompt. Nothing ran for the refused call, so the
  replay is safe after earlier tool rounds too — the tools already run are not
  run again — and each replay is written to the run's retry trace. If the model
  keeps writing an unreadable call, the turn still fails, visibly, and the
  message now says the model produced an unreadable tool call instead of
  leading with the context note. Covered by tests against a simulated Ollama
  that refuses the call once, after a tool round, and every time.

- A LiteLLM model the proxy lists but cannot serve is now caught by the test,
  marked in the catalogue, and explained in the discussion (KT-941). On 01/10
  the proxy listed 96 models and Kronn showed all 96 as available, yet every
  `vertex_ai/…` one answered a 404 ("Publisher model … was not found or your
  project does not have access") and one a 401 ("Not allowed … due to tags
  configuration"): a connection whose default was `vertex_ai/claude-sonnet-5`
  failed every turn, and the error was the proxy's raw, nested and escaped
  JSON, which named no model and said nothing to do. **Test** now sends a
  one-token call to the model chosen for each tier — economy, default,
  reasoning — and shows, under each selector and on the connection card,
  whether that model answers or is not found, refused by the proxy, failing or
  too slow. The connection stays usable when one tier fails: the pickers keep
  the catalogue so another model can be chosen. A bare 401 on every model is
  still reported as a rejected key, not as three refused models, and neither
  the upstream body nor the key is ever in the result. A model that answers a
  real call with a 404, or a 401/403 naming the proxy's own allow-list, is
  marked unavailable in the model catalogue with its reason (not found, access
  denied) and its HTTP code — whether it was found by Test or by a turn that
  failed — and the selectors show it as unavailable with that reason. Being
  listed again does not clear it; a successful call does (the next Test of that
  model, or Retry on the LiteLLM card). A flagged model is refused up front,
  naming it, instead of re-sending a call that cannot succeed, and Kronn never
  runs another model in its place. The discussion now reads "Model “X” is not
  accessible through this proxy (HTTP 404: not found or access denied). Choose
  another model in Config › Agents › LiteLLM." (in the discussion's language),
  with the proxy's raw answer under *Technical details*. That sentence had never
  appeared for a real error: Kronn read the status of `LiteLLM error 404: …` as
  `404:` and found none, so every provider error skipped the model diagnostics
  and surfaced as the raw body; the status is now read correctly, for every HTTP
  agent.

- Releases carry their desktop installers again (KT-970). 0.12.0 to 0.14.1
  were published with no asset: the build workflow only ran on `v*` tags,
  while this repository tags `0.14.1`, so the update banner led desktop users
  to empty release pages. The workflow now runs on both forms, creates a
  draft release with the four installers, and fails unless the published
  release carries one for every platform. It can also attach installers to
  an existing release, built from that release's tag. In the desktop app, the
  update banner only offers a version whose installer exists for your
  platform. See `docs/operations/releasing.md`.

- A question card written correctly is no longer refused as "not valid JSON"
  (#223). Claude Code's text blocks were joined with no separator, so the next
  block — a turn a Stop hook relaunched, or the text after a tool call — was
  glued to the closing fence of a `kronn-question`, which then never closed.
  Each new block now starts on a line of its own, in the stored reply as in
  the live stream, in discussions, orchestration, workflows and the ACP
  adapter. A fence that is really left open is now named as such rather than
  as invalid JSON.

- A discussion no longer says its connection was interrupted while the agent
  is fine (#220). The "Realtime connection interrupted — reconnecting" banner
  showed on every WebSocket close, even one that reconnected within a second;
  it now waits until the reconnect has lasted three seconds. A reply's
  "Stream connection interrupted" note followed the local stream only; it now
  shows only when the server no longer reports the agent as running.

- The Projects page opens without waiting seconds (KT-987). Every refresh of
  the project list, on any page, asked each audited project for its drift —
  which hashes every source the audit mapped — and repeated it on the next
  refresh; the first open measured 3.9 s for one project. Drift is now asked
  only on the Projects page, once per project and audit state, and the
  backend reuses a result for a minute while the audit manifest is unchanged
  (an audit recomputes it at once). The project list, a project, its drift and
  audit details no longer wait behind database writes (a first list measured
  8.5 s while a workflow was writing), and the projects' docs are read in
  parallel.

- Kronn shows one loading screen from launch to ready, and no longer looks
  broken while its local service restarts (KT-986). Starting showed the Kronn
  loader, then unstyled black text, then "Cannot connect to backend" after
  about 10 s — a restart with migrations takes longer — and each tab then
  showed its own "Chargement…". Now the loader painted by the first frame stays
  until the first projects and discussions are in, and only its sentence
  changes ("Connecting to the local service…", then "The local service is
  starting…" with a Retry). It keeps trying instead of giving up, and every tab
  is fetched in the background so switching never waits. When the service
  stops while Kronn is open, a "Local service restarting — reconnecting…" pill
  appears at once (it used to wait for a 30 s poll, leaving Projects or
  Plugins empty with no explanation), and the loads that failed retry on their
  own when it answers again.

- The Discussions page no longer freezes on a large base (KT-983). Opening it
  listed batch runs by reading every workflow run's results, 20 to 40 s on a
  10 GB base, while the first opened discussion waited behind that request; it
  now reads an index (45 ms). A discussion's git status also waited on
  `gh pr view` every time: the pull-request link is now cached for two minutes
  and the lookup gives up after 4 s. Selecting a discussion re-rendered every
  card of the sidebar (about 200 ms per click); only the two cards that change
  now re-render.

- In Docker, agents can no longer control the host's Docker (KT-979). The
  host's Docker socket was mounted into the container, so any agent could use
  it to take over the machine. It is now off by default; the project Docker
  panel says how to turn it on (`KRONN_DOCKER_SOCKET=1` in the `.env` of
  Kronn's own folder, not the project's, then `make start`) and what that
  allows.

- In Docker, the backend's MCP sync no longer writes tokens into the CLIs'
  global configs (KT-965). `~/.codex/config.toml`, `~/.copilot/mcp-config.json`,
  `~/.gemini/settings.json` and `~/.claude.json` are mounted from your home and
  read by every agent in the container, whatever its project; an MCP that
  carries secrets is now left out of them, with a warning in the log. Natively
  nothing changes.

- Kronn's data directory is now readable by its owner only (KT-990, first
  step). On Linux it was `0755`, and the database, its WAL and its backups
  `0644`: any account on the machine could read discussions and the encrypted
  secrets. The directory is set to `0700` and every database file to `0600` at
  start-up. Agents run as your user, so this does not keep them out — that
  isolation is planned for 0.14.3.

- In Docker, a project's MCP file that already held a token gives it up
  (found by the 0.14.2 Docker run-through). An entry Kronn had not written
  itself, by hand or by the old `kronn mcp sync`, was kept as the user's, value
  included, even after Kronn imported that MCP and encrypted its token; and the
  backup taken before the rewrite held the token too. An entry that runs the
  server of an MCP Kronn manages is now rewritten with references, and the
  backups are written without the values.

- In Docker, Codex can run commands in a discussion again. Since 0.13.0 the
  adapter that discussions use kept Codex's own sandbox inside the container,
  where it cannot start ("bwrap: No permissions to create a new namespace"),
  so every command failed; there the container is the boundary, as it already
  was for the direct launch. This covers the later turns of a discussion too,
  which resume the Codex session and could not take the sandbox flag.

- In Docker, an agent in a discussion receives the values its project's MCP
  references stand for. Kronn recorded them under the project's host path,
  while discussion agents start under the container's `/host-home` mount of the
  same directory, so no reference resolved and the project's MCPs ran without
  their tokens.

- In Docker, a Claude Code discussion gets its project's MCPs. The adapter
  that discussions use dropped the whole project registry: it read a
  `${KRONN_MCP_…}` reference as a credential, and the synced `kronn-internal`
  entry, which points at the script path the host can see, as a foreign
  declaration. A pure reference now counts as what it is, and Kronn's own
  bridge replaces the synced copy.

- In Docker, a Claude Code discussion works past its first message. The
  volumes that keep Claude Code's sessions were created owned by root, so
  Claude Code, which runs with your UID, could not save a session and every
  later turn failed with "Claude Code reported an unsuccessful result". The
  image now creates them for your user, and `make start` repairs volumes
  created before.

- `kronn mcp sync` no longer writes tokens in clear into repositories while
  Kronn runs in Docker (KT-963). It generated each repository's `.mcp.json`
  from `~/.config/kronn/secrets.toml`, values included, where every agent of
  the container could read them. It now refuses there and points to Kronn's
  MCPs page, which keeps secrets encrypted; natively it still works and says
  that the tokens are in clear. `KRONN_ALLOW_PLAINTEXT_MCP=1` forces it.

- Kronn no longer writes agent files for CLIs this machine does not have, and
  a project can keep them out of its repository altogether (KT-971). The MCP
  sync wrote `.mcp.json`, `.kiro/`, `.gemini/`, `.vibe/`, `.ai/` and `.gitignore`
  lines into every repository, for every CLI, installed or not, with no way to
  turn it off. It now writes only the files of installed CLIs, and the project
  overview offers **Agent files: in the repository / outside the repository**.
  Outside, Kronn writes nothing in the repository and takes back what it had
  put there — your own MCP entries stay; Claude Code keeps its MCP servers,
  read from Kronn's data directory, while Kiro, Gemini and Vibe have none for
  that project.

- The first `make start` no longer leaves root-owned folders in your home
  (KT-960). Docker created every missing mount source itself, as root —
  `~/.codex`, `~/.config/rtk`, `~/.kiro`… — and turned a missing
  `~/.claude.json` into a directory. They are now created as you before the
  containers start, read from `docker-compose.yml` so the list never drifts.

- In Docker, agents can no longer read the host's credential files through
  the read-only home mount (KT-962). `make start` now covers each credential
  path that exists on the host (`~/.config/kronn`, `~/.ssh`, `~/.aws`,
  `~/.config/gh`, `~/.netrc`…) with an empty read-only mount in the generated
  `docker-compose.override.yml`. Restart with `make start` to apply it.

- In Docker, project MCP files no longer hold credential values (KT-964).
  Claude Code's `.mcp.json` now refers to them (`${KRONN_MCP_…}`), and Kronn
  gives the values only to an agent it starts in that project. Kiro, Gemini
  and Vibe get no credential-bearing MCP in Docker until they are proven to
  read such references. Natively, nothing changes.

- An HTTP agent's file search can no longer flood its own context (KT-959).
  On 02/10 a framing step asked `find_files` for `**/*` over a PHP repository
  with `vendor/`: the answer listed every one of up to 20 000 files, about
  880 000 tokens, which every later turn sent again until the request outgrew
  the model and the proxy failed it nine minutes in. `find_files` and recursive
  `list_files` still walk and count the whole tree, but return only the entries
  that fit in 64 KiB, with the number left out and a hint to narrow the
  pattern. Any other tool answer is cut at 320 KiB, saying so, before it enters
  the history.

- A LiteLLM model that answers 404 is now flagged wherever it is picked, and
  can no longer be saved on a tier by mistake (KT-957). On 02/10
  `vertex_ai/claude-opus-5` was set as the standard tier, failed every message
  with a 404, and stayed "available": a discussion with no connection chosen
  runs on the LiteLLM connection, but Kronn recorded the failure under the
  agent's own catalogue, where no model is listed, so nothing was ever flagged
  and the next message was sent anyway. The failure, the up-front refusal and
  the Retry button now use the connection's catalogue, and the model pickers of
  such a discussion read it too. **Test** on a LiteLLM connection now calls
  every chat model the proxy lists, once and with one token, in parallel and
  within about a minute, and records what each answered: on 02/10 the proxy
  took 9 s to refuse `vertex_ai/claude-fable-5@default` by its tag rules, so
  model calls now wait up to 20 s instead of 6 s, which had read that refusal
  as a timeout. Saving a LiteLLM connection calls each tier model it changes;
  a model the proxy refuses (not found, or not allowed for this key), or that
  the catalogue already knows it refuses when the call proves nothing, is kept
  only after an explicit confirmation that names it. A rejected key does not
  block the save, and an unchanged model is not called again. Lists mark a
  model ✅ once a real call (a test, a save, a reply) has answered, ❌ when the
  proxy refused it, with the reason on hover, and nothing when no call has
  proved either — being listed is not being served. A refused model cannot be
  picked for a tier, nor for the image or video slot. While the test calls
  the models, it shows how far it has got (`12/96`), so a minute of waiting
  never looks like a hang. What each model is for — chat, image or video
  generation, embedding — is now read from the proxy itself (`model_info.mode`,
  from `/model/info` or `/model_group/info`): image and video lists are
  filtered on it as for OpenRouter, and only chat models are called.

## [0.14.1] - 2026-09-26

### Added

- A Claude Code or Codex workflow Agent step can name its room: `room_id` (a
  template, for example `{{steps.jeton.data.room_id}}`) makes the step's agent
  a member and the principal of that discussion without a `kr-join` token. The runner hands the
  agent's bridge a capability through the environment on every launch and every
  resume, the bridge joins with it before the first Kronn tool, and the backend
  accepts it only while that very step of that run is running, for that room.
  The membership ends with the step, a replayed step takes over the executions
  its interrupted session steered (their deliveries wake it), and
  `task_exec_prepare` works again after `/resume` of an interrupted run.
- An isolated workflow run can start from a chosen commit instead of the
  project checkout's HEAD: `workspace_config.base_ref` (`origin/main`, a tag, a
  SHA; "Start from" in the workflow editor). A remote branch is fetched first,
  within 60 s and one fetch at a time per repository, so parallel foreach items
  do not refuse each other on the ref lock. A failed fetch or an unknown ref
  refuses the run with a message naming what to check, rather than starting
  from a stale copy or the main checkout. The worktree of a run left
  `Interrupted` and not resumed within `server.interrupted_worktree_ttl_days`
  (default 7, `0` = never) is reclaimed at boot, except a dirty or detached
  one; commits no base holds stay on a branch listed on the run.
- A workflow step can launch another workflow without waiting for it:
  `TriggerWorkflow` creates the child run through the same path as a manual
  launch (its variables mapped from templates, its snapshot prepared, its own
  concurrency limit and key applied), then continues at once. The child run
  records `triggered_by_run_id` and shows the launching workflow as its origin;
  the step keeps `child_run_id`. Loops between workflows are allowed (a chain of
  more than 20 runs launching one another is refused), and a refused launch
  ends the step with `TRIGGER_REFUSED`, which `on_result` can branch on. A
  phase no longer needs an Exec calling `POST …/trigger` and hanging up after
  `run_start`. Migration 194 adds the column to runs.
- `SubWorkflow` passes values to its child: `sub_workflow_variables` maps the
  child's launch variables to templates rendered in the parent run (in a
  foreach, `{{current_task.*}}` too), and the child's variable snapshot is
  prepared like a manual launch's. A child that declares variables used to fail
  for want of a snapshot. Mapped names must be declared by the child, and a
  parent variable resolved from the project environment or the Kronn context
  is never forwarded.
- A workflow's `concurrency_limit` can be counted per business object:
  `concurrency_key` (for example `"{{ticketKey}}"`) is rendered at each launch
  from the run's launch variables and stored on the run. Runs with different
  keys run side by side; a launch whose key is already at the limit is refused
  with `Concurrency limit reached for key …`, as the per-workflow limit already
  was. The key may read only `user_input` variables: one resolved from the
  project environment or the Kronn context is refused at save, since the key
  is stored in clear. Migration 193 adds the column to workflows and runs.
- A workflow run can carry a plain business label from its launch:
  `POST /api/workflows/{id}/trigger` accepts `state` beside `variables`, and
  `GET /api/workflows/{id}/runs?state_key=…&state_value=…` returns the runs
  holding that entry, newest first. The last run about a ticket now takes one
  call instead of reading the detail of every recent run.
- A Page action's `user_input` field can start from the clicked row's data:
  with a `<page.dataset…>` `source_ref`, Kronn resolves it server-side when the
  card opens and the reader edits it before launching, instead of retyping a
  debrief that is already in the dataset.
- `task_exec_status` can wait for an execution: `wait_for` lists statuses (for
  example `["AwaitingReview", "Done", "Blocked"]`) and the call returns as soon
  as the execution is in one of them, with `wait: {matched, timed_out,
  waited_ms}`, instead of the principal sleeping and re-reading. `timeout_secs`
  bounds it (60 s by default, 170 s at most).
- A workflow Agent step records the prompt-cache tokens Claude Code reports
  beside its input and output: `cached_prompt_tokens` (reads) and
  `cache_write_prompt_tokens` (writes), on the step result and on each attempt.
  `tokens_used` keeps counting uncached input plus output; an orchestrator step
  that declared 21 593 tokens had also read 1 554 330 cached tokens and written
  80 271. While an Agent step runs, its latest tool call (tool, target, time) is
  stored on the in-flight step result as `last_activity` and returned by
  `workflow_run_status` as `current_activity`, so every reader sees what the
  step is doing, not only the client that started the run.
- Workflow templates accept one explicit fallback, `{{path ?? "text"}}` (or
  `'text'`, taken verbatim). It renders the literal when the path is absent or
  JSON null, so a step reading a step that a `Goto` skipped runs instead of
  failing the run; a present empty value stays empty, and an absent reference
  without `??` still fails as before. Saving still refuses an unknown step name
  behind a fallback and now refuses a malformed one; the wizard no longer warns
  about a guarded reference to a later step. `{{run.id}}` gives the current
  run's id. See [the template grammar](docs/architecture/overview.md).
- `ApiCall` and `BatchApiCall` steps can fetch an image or another file through
  the API broker with `api_response: {"type": "Binary"}`: the credentials stay
  on the server and the step returns `{content_type, size, base64, data_uri}`
  instead of failing on JSON parsing. Only the declared media types are
  accepted (`image/*` by default, `*/*` refused), and a body over `max_bytes`
  (256 KiB by default, 2 MiB at most) fails the step rather than being
  truncated. Published as a `data:` URI, a Jira attachment thumbnail shows in a
  Page without opening its image policy to another domain. Steps without the
  option parse JSON as before.
  See [binary responses](docs/operations/deagent-apicall.md#binary-responses-images-and-other-files).
- A room's native agent can prepare and launch a task execution itself, as
  its principal, without a CLI joining the room. Kronn identifies it from the
  turn it is running, so only that room's agent is accepted.
- Workflow Agent results retain execution provenance for initial, repair,
  escalation and debate attempts, including model resolution, structured
  runtime model observations and format fallback. Compact agent/model badges
  follow the retained output; historical runs keep their existing metadata.
  See [workflow agent provenance](docs/operations/workflow-agent-provenance.md).
- A workflow run's Agent step lists every attempt in its details (role, agent,
  reported or resolved model, format fallback, duration, outcome) and marks the
  one whose output was kept. A step with no recorded model shows "unknown
  model" instead of today's step configuration.
- Later workflow steps can read an Agent step's provenance as
  `steps.<name>.provenance` (agent, model, connection, role, whether the output
  was retained), and `PublishPageData` can publish it as a typed value, so a Page
  names the agent behind its analysis instead of hard-coding it. A step without
  recorded provenance exposes none.
- Task execution usage for HTTP agents records the prompt tokens a provider
  served from its cache, when it reports them (`prompt_tokens_details.cached_tokens`
  or `cache_read_input_tokens`). Turns that do not report it stay unknown and are
  counted separately, so no cache rate is inferred for them.
- HTTP task execution usage also records the prompt tokens a provider wrote to
  its cache (`cache_creation_input_tokens`), per turn, per phase and in total.
  Kronn asks LiteLLM to mark Anthropic cache breakpoints on the system prompt
  and the last message of Claude requests, which brought the input cost of a
  replayed Sonnet task to about a quarter of its uncached price.
  `KRONN_LITELLM_PROMPT_CACHE=0` turns it off.
- Open 2–12 selected discussions in a separate mosaic tab, with Artifact-style
  layouts, plan progress, recent messages and saved response checkpoints.
  Each tile scrolls independently and links to its full discussion. The bounded
  read-only monitor shares one WebSocket and batches refreshes without marking
  discussions read or launching agents; a missing room does not block its peers.
  Selecting a tile opens a collapsible input bound to that discussion, with its
  mentions and draft; messages use the durable outbox route.
  [Monitoring limits and behavior](docs/operations/discussion-mosaic.md).
- The discussion asset carousel has a copy button. Text, JSON and log files are
  copied whole (up to 2 MiB), images as PNG, and videos only where the browser
  accepts that type; otherwise the button says why it is unavailable.
- Artifacts can be exported and imported as versioned JSON bundles containing
  current HTML, retained data and linked automation definitions. Import previews
  creation, reuse and conflicts, remaps references into a new Artifact and keeps
  new workflows disabled. Missing local configuration is shown before import;
  stale previews and failed imports leave no partial resources.
- Artifact import shows each new Quick Exec's command and arguments and
  requires explicit approval before creating it. New Quick APIs show their
  method and endpoint in the preview.
- HTML previews in discussion messages can become Artifacts with an editable
  title, unchanged HTML/CSS/JavaScript, and a link back to the source message.
  Repeated titles create distinct Artifacts without overwriting existing ones.

### Changed

- The Pages interface is now named Artifacts in all four languages, including
  workflow publishing and the mosaic. Existing URLs, identifiers, API routes
  and MCP tool names remain compatible.
- Workflow, Quick API, Quick Exec and Artifact exports replace literal credentials
  (authorization headers, secret query or body values, `--token`-style
  arguments) with a marker and list the masked fields in the file, never their
  values. `{{…}}` references are kept. A notice follows the download, and the
  import preview lists the masked fields before confirmation.

### Fixed

- A workflow whose Agent step uses LiteLLM starts when the LiteLLM proxy is
  declared in Settings (`agents.lite_llm.base_url`), even with no local
  `litellm` binary. The pre-flight check refused it as "not installed",
  although that proxy can run on another machine.
- The "RTK not installed" badge of an agent card reads at 4.5:1 in the matrix
  theme: its tinted background took the low-emphasis text to 4.41:1.
- Text typed the instant a discussion's input appears is kept and saved as
  its draft. The input bound its discussion only after the first paint, so
  such text was neither saved nor kept when the discussion finished loading.
- `scripts/check-app-icons.mjs` requires the desktop icons to be 8-bit RGBA,
  which Tauri needs to build the app, and compares them with a fresh render on
  exact pixels. A lossless re-encode no longer fails it; a resample or a
  retouch still does. The shipped icons are unchanged from 0.14.0.
- The boot purge of finished workflow runs no longer removes a worktree that a
  finished sub-workflow shares with its parent while that parent is still
  running, paused at a gate or resumable after an interruption.
- An arbitration card lets the reader take a checked option back, and offers
  a Comment action: the text reaches the agent that asked, marked as not a
  decision, and the question stays pending. Before, a checked radio button
  could not be unchecked and a written reply always settled the question.
- A workflow with `require_isolation` and a SubWorkflow foreach accepts a
  `concurrency_limit` above 1: each run owns its worktree, so two runs overlap
  while each foreach stays sequential. In such a fresh worktree the foreach no
  longer skips every item on `No such file or directory`: it creates the
  untracked `.kronn/` folder before writing `current_task.json`.
- Kronn no longer deletes a repository's own skills and agent files. At every
  startup the native sync removed any `.claude/skills`, `.agents/skills` or
  `.gemini/skills` folder (and any agent file) it had not just written, and
  appended a whole-folder ignore rule such as `.agents/` that cancelled the
  repository's `!.agents/skills/`. It now records what it writes in
  `.kronn/native-files.json` and only removes an unmodified, untracked file
  of its own; it ignores only what it wrote, and drops a whole-folder rule an
  earlier sync appended over a re-included folder.
- A kronn-action block removed from a Page's HTML is no longer listed among
  its actions after the next publication; its launches stay in the history.
- The dark themes pass WCAG AA: axe, plus a re-measure of the text it leaves
  undecided behind gradients, now finds no contrast failure on Projects,
  Discussions, Planning, Plugins, Workflows, Pages, Settings or an open action
  card in `dark`, `gotham` or `matrix`, where it found 23, 404 and 395. Gotham
  and matrix low-emphasis text (`--kr-text-muted` down to `--kr-text-ghost`) and
  a few status colours were lightened, keeping their hue, to at least 4.5:1;
  sakura and euronews ghost text reaches 3:1. Settings' debug switches no
  longer show a light-grey browser button, unavailable models are muted
  instead of faded, and agent names blend their brand colour with the text
  colour. Thirteen `:focus-visible` rules no longer hide the focus ring.
  `pnpm lint:theme` (also in CI) measures every theme and refuses undefined
  custom properties, white or black text pinned on a token fill (in a
  stylesheet or an inline `style={{ }}` object) and removed focus rings;
  `e2e/specs/a11y-dark-themes.spec.ts` scans the rendered screens. The Plugins
  page's scope tip no longer prints white text on the accent.
- The "▶ Launch" button of a native action card, the project git switcher's
  button and the current-branch marker no longer print white text on the
  accent: they use `--kr-text-on-accent`, which reads at 15.97:1 on the default
  lime, 13.58:1 on the gotham yellow and 15.38:1 on the matrix green, where
  white was 1.18, 1.43 and 1.37. The discussion weight panel and the prompt
  variable editor no longer open white in dark themes. The token guard now
  refuses any `var(--kr-*)` that `tokens.css` does not define, even behind a
  fallback, and white text pinned on an accent fill.
- A shell-less worker's edit to a PHP, Twig, SCSS/CSS, TS/JS or JSON file is
  refused before it reaches disk when it leaves an orphan delimiter or an
  unclosed Twig block, or when an `edit_lines` replacement shifts the
  indentation of the first or last line it replaces; the diagnostic sends the
  worker into its one strict correction, as a Rust parser error already did.
  Local models got bounded edits with indented edges wrong on every measured
  case. The prelocalized worker brief no longer carries the human-arbitration
  and parent-milestone sections.
- An `Exec` step's `---STATE:k=v---` and `---ARTIFACT:name---` markers are read
  from the command's raw stdout instead of the JSON-escaped copy in its
  envelope. A multi-line value or artifact now reaches later steps and the run
  state with real line breaks rather than literal `\n`, and quotes and
  backslashes are no longer escaped. Only stdout is read; there a `STATE` value
  may span lines up to its closing `---`.
- A Kronn action card opened from a Live Page no longer closes every 30 s
  when the Page refreshes, and keeps what was typed in it; it now follows its
  row when new data makes the Page redraw. Each row's state carries its launch
  id (`data-kronn-action-launch`), so a Page tells a new attempt from the
  previous one. A field's placeholder reads as an example (`e.g. ollama`)
  instead of passing for the value an empty field would send.
- An accepted delivery from a Claude Code worker names the model its runtime
  reported serving (from the `assistant` event of its stream) instead of
  "Model unknown". A requested model is shown only when none was reported, and
  reassigning the worker clears the previous one (migration 192).
- A restart in the middle of a task execution's integration no longer keeps the
  backend from answering while the interrupted validations are replayed, which
  could outlast the 300 health probes `kronn start-dev` waits for. Boot still
  reclassifies every interrupted execution, but replaying validations,
  rebuilding a candidate, applying and provisioning now start once the server
  listens, in the background and one execution at a time, each logged as it
  completes. A resume requested for an execution already being resumed is
  refused with `a resume of this execution is already running` instead of
  running twice.
- A principal following a task execution no longer reads 10 to 17 thousand
  characters per `task_exec_status` call. `view: "compact"` returns the status,
  attempt, review rounds, delivered `head_sha`, last error, the latest
  candidate's validations (command, exit code, duration) and `next_action` in
  under 1 000 characters. The full view stays the default, for reviews and
  diagnosis.
- `task_exec_reassign` is accepted from `AwaitingReview`. The pending delivery
  is rejected but kept in the attempt history, and the requested worker starts
  the next attempt on the same task, room and worktree, instead of the
  principal cancelling and relaunching the task.
- A worker's delivery now wakes the CLI principal waiting in the parent room.
  The review request, escalations, integration refusals, campaign pauses, the
  undelivered-worker notice and the terminal notice were addressed to the
  room's native agent, so the principal's `disc_wait_for_peer` withheld them
  and timed out. They now address the joined CLI that launched, reviewed,
  resumed or reassigned the execution while it remains in that room, and the
  room's agent otherwise.
- A prelocalized rework no longer edits the launch line numbers on moved
  content. When a delivery changed the file's line count, `request_changes`
  replayed the same range and a local worker deleted the neighbouring rule.
  Before a rework, a resume or a reassignment, Kronn now re-anchors the range
  on the lines around it and tells the worker the new range; if anything
  outside the range changed, it refuses with `stale range: …; relaunch with a
  new worker_scope`, naming the launch range and the observed change.
- A CLI task worker that runs `git commit` itself can no longer deliver a
  commit carrying an invented identity. At delivery, every `Signed-off-by`,
  `Co-Authored-By` or similar trailer in the delivered commits must name the
  repository's git identity, the one `git commit -s` signs with; otherwise the
  delivery is refused with the offending lines and how to fix them, before any
  review or integration. Approval checks it again for deliveries accepted
  earlier, and the CLI worker brief now asks for `git commit -s` and no
  hand-written trailer.
- A task execution no longer stays in `Applying` forever when another one lands
  on the same target branch during its validations: Kronn rebuilds the candidate
  on the new tip, validates it again and applies it (up to three times). Any
  other refusal to apply, or a target that keeps moving, parks it in `Blocked`
  with a reason code and a notice in the principal room; `task_exec_resume`
  then continues from the real target.
- A workflow with launch variables triggered from MCP (`workflow_trigger`) now
  runs. That launcher never prepared the encrypted variable snapshot the UI
  prepares, so the run died at start and stayed "Running" forever, counting
  against the workflow's concurrency limit. MCP now goes through the UI's
  launcher, a variable preflight failure is returned to the caller as with
  `qp_run`, and a run whose execution errors in the background (MCP, UI,
  schedule, tracker, resume) is marked Failed with the reason (KT-786).
- Two workflows of one project that run in its main checkout and start at the
  same moment (crons sharing a minute, for example) no longer make one of them
  fail at once with "Refusing to run in the main checkout". The later run now
  waits its turn, in arrival order, for up to 60 s
  (`KRONN_MAIN_TREE_WAIT_SECS`) and stops waiting if it is cancelled; past that
  delay the refusal names the run still holding the checkout. A workflow that
  never writes the checkout can declare it (`workspace_config.main_tree_read_only`,
  or "Does not write to the project checkout" in its advanced settings) and
  then runs without taking this lock (KT-787).
- A Live Page action whose workflow run was interrupted by a restart no longer
  stays "running" forever and blocks its row. The interruption now reaches
  the run's shared status, runs left in that state by earlier versions are
  repaired at startup, and a row whose last launch finished opens on a fresh
  launch, with the last result one click away.
- A Page opened in its own tab now keeps up with new data. It is read again
  every 30 s and when the tab comes back into view, and the new data is sent
  to the open page without reloading it, so scroll and open rows are kept.
- Opening a discussion no longer downloads every image it contains. An image
  thumbnail, which is the whole file, loads as it nears the screen: on a
  2,000-message room with 12 images, 9.5 MB instead of 15.6 MB at opening.
- An open discussion no longer re-downloads its whole transcript when an
  unrelated workflow or media run reports progress. Every refresh now asks for
  the detail only if it changed, and a burst of events collapses into one
  request. On a 2,000-message room with a workflow running: opening it went
  from 66 MB to 27 MB, and 20 s at rest from up to 27 MB to 1.9 MB.
- In `kronn start-dev`, a build that writes generated sources under a
  `target/` directory (another checkout's Cargo build, for example) no longer
  restarts the backend and cuts the agents it is running. The file watcher now
  ignores `target/`, and a watched build restarts the backend only when it
  actually changed the binary.
- The document exporter (`kronn-docs`) no longer outlives a backend that is
  killed outright (crash, SIGKILL, a hot-reload restart that times out). It
  now exits as soon as the backend's end of its stdin pipe closes, instead of
  piling up orphaned processes across restarts. Development setups that use
  the desktop bundle need `make docs-bundle` once to pick this up.
- `kronn start-dev` no longer moves `/opt/homebrew/bin` and `~/.cargo/bin`
  ahead of your own PATH; it adds them at the end, and only when missing. With a
  second, older agent CLI installed through Homebrew/npm, Kronn used to run that
  copy: an old Claude Code served `opus` as Opus 4.8 while the up-to-date CLI
  serves Opus 5.5. The Agents settings now warn when another copy of a CLI with
  a different version is on PATH, naming the path and version of each.
- A long discussion left open no longer freezes the page every few seconds.
  Unrelated refreshes (room links, the dashboard, background status) re-rendered
  every message; the transcript is now reused while nothing it shows changed.
  On a 2,000-message room at rest: from about 0.9 s pauses every 5 s to short
  ones (production build: 0.9 s of long tasks per 20 s down to 0.35 s).
- An approved task whose integration cannot start no longer sits silently in
  `Approved`. When the target branch is checked out in no worktree (or in
  several), or another precondition fails, the execution records why and the
  principal room gets a notice naming the fix, for example
  `git worktree add <path> <branch>`. The approval stays valid: once fixed,
  resuming the execution or approving again starts the integration.
- An execution interrupted while its merge was being applied can be resumed
  again. If the merge had already landed, even with more commits on the target
  since, resuming now closes it as done instead of staying `Interrupted`; if it
  had not, resuming replays the apply safely. The recovery action Kronn
  proposes is always one that resume accepts.
- The Automations list no longer waits on a scan of every workflow run to find
  each workflow's latest one. A `(workflow_id, started_at)` index answers it
  directly: on a 7 GB database, from 0.85–3.7 s to 19 ms.
- An open discussion no longer re-downloads its whole transcript every five
  seconds. The refresh sends the revision it holds and the server returns the
  detail only when it changed; on a 2,000-message room this removes about
  40 MB per minute of transfer while it sits idle.
- `disc_link` now reports whether the session it just bound is actually usable
  by `task_exec_prepare`/`task_exec_launch`, instead of a bare success that
  left the gap to surface later as an unexplained `rejoin_required`. The
  response now says so at link time and names the exact next call
  (`disc_invite_peer` then `disc_join`) when a rejoin is still needed (KT-737).
- A workflow Agent step run through ACP now records the token usage its agent
  reports instead of 0. When the agent reports none, the step's
  `tokens_used` is `null` (with `tokens_status: "not_measured"` in the MCP run
  status) and the run view shows "tokens unknown" rather than a zero. Run
  totals still add up only the measured steps (KT-735).
- When a Claude or Codex agent run through ACP fails, the error now includes
  the end of what the agent printed on stderr (for example an expired login)
  instead of only "exited with status 1". A prompt that cannot be delivered
  because the agent already quit reports the agent's exit status and stderr
  rather than "Broken pipe". The executed command line is logged at debug
  level with prompts and secret values left out (KT-666).
- A local linked repository whose path does not exist on this machine no longer
  makes the Claude task worker unavailable for the whole project on macOS: it is
  skipped with a warning. A linked repository or project that exists but cannot
  be read as a Git checkout still refuses the worker, and the refusal now names
  it instead of suggesting a reassignment. Saving linked repositories now
  rejects a local path that does not exist; remote URLs are unchanged (KT-741).
- Native ACP replies no longer include echoed user prompts, including Vibe's
  copy of Kronn's injected instructions. Only agent message chunks contribute
  answer text; tool and usage events remain separate (KT-729).
- Codex discussions with a project-synced internal MCP bridge no longer fail
  immediately during bootstrap: the adapter emits the reserved
  `kronn-internal` entry exactly once (KT-730).
- A draft typed in a discussion after sending, then left for another
  discussion, is no longer erased when the earlier message is acknowledged;
  only the sent text itself is cleared.
- Native backend hot reload uses the initial startup readiness budget instead
  of stopping a still-starting backend after roughly 30 seconds. Slow project
  MCP synchronization can finish before the HTTP listener becomes ready;
  diagnostics distinguish readiness timeout from an actual backend exit.
- Workflow HTTP agents recover once from an explicit unsupported structured
  output response by keeping the schema in the prompt and retaining the model,
  tools and local validation policy. A persistent notice records the fallback,
  including when repair or escalation replaces the answer. Generic 501 errors
  are no longer retried as transient failures, and tool-support advice appears
  only when the provider explicitly rejects tools. Invalid schemas, credentials
  and quota errors remain failures.
- Workflow document audits keep native Unix filename bytes instead of failing
  on non-UTF-8 names. Escaped diagnostic labels distinguish these files without
  changing their names, contents or index entries.
- Workflow document audits preserve preexisting and concurrent working-tree
  changes, staged content and untracked files. They compare pre-step content
  fingerprints instead of restoring every dirty document from HEAD or deleting
  it. Changed content with a credential signal now fails the step with a
  persistent, secret-free diagnostic; legitimate documents over 8 KiB are not
  rejected for their size. See the [audit and recovery notes](docs/operations/workflow-docs-audit.md).
- Commits made through a task worker drop `Signed-off-by`, `Co-authored-by` and
  similar identity trailers written by the model, keeping only the sign-off Kronn
  adds from the git configuration. The tool result lists what was removed. A
  worker could otherwise record an invented identity in the history.
- A room wait ended by another Kronn tool call is no longer silent. The bridge
  serves one call at a time, so a host that moved `disc_wait_for_peer` to the
  background stopped listening at its next call while the protocol said the
  wait remained active. That call's result now carries `wait_preempted`, the
  wait's own result says `interrupted`, and the protocol text asks for a re-arm.
- A failed workflow import rolls back every bundled resource, including Pages
  and Quick Prompts created before the error. Late validation or database
  failures no longer leave partial imports or activate an empty Pages library.
- A Live Page's 30-second auto-refresh, and switching to another Page, each
  fetch that Page's detail exactly once instead of twice (KT-736).
- Triggering a workflow from MCP with an argument its tool does not declare
  (for example `vars` instead of `variables`) now fails with an error naming
  the expected `variables` argument, instead of silently dropping the value
  and reporting an unrelated "variable is required" error (KT-738).

## [0.14.0] - 2026-09-23

### Added

- Text, JSON and log attachments open in the discussion carousel from their
  message or the Assets panel. The preview preserves source text, marks files
  truncated at 256 KiB, and keeps the original file available for download.
  Images, videos and text can be browsed together.
- Live Page action history keeps up to 1,000 finished launches per block,
  alongside active launches. New launches, declines and completions prune old
  snapshots atomically; their results and discussions remain available. An old
  pruned card cannot accidentally start another run.
- Agents can discover the versioned discussion action contract through
  `tool_manual({tool: "signals"})`. The native and MCP paths share the same
  schema for proposing existing Quick Prompts, Quick APIs, Quick Execs and
  workflows. Reading it and emitting a proposal leave execution to the human.
- HTTP discussion agents can list and read workflows, consult canonical step
  contracts, create disabled drafts, and patch disabled workflows. Drafts stay
  disabled for human review; omitted fields and project bindings survive edits.
  The MCP bridge and native tools share one step contract, including corrected
  Notify and JsonData examples. Validation includes one successful local-model
  three-step workflow and three failed attempts; it does not establish a general
  authoring success rate. The [retained observations](docs/research/native-workflow-2026-09-22.md)
  document both outcomes.
- The setup wizard shows the folders Kronn can actually reach, and several can
  be chosen at once. Somebody whose repositories live outside the home had only
  a text field, and a browser cannot supply an absolute path — it yields a
  relative name and nothing else. The server lists the home, whatever Docker
  mounted, the configured paths and every top-level directory that is not the
  system's, one level at a time, refusing anything outside them. Under Docker
  this also shows what the container ended up seeing, which is rarely what was
  pictured. The desktop build can open the system's own dialog instead; that
  integration was compiled and tested with doubles, but the system dialog was
  not opened manually during this validation. The server folder browser is the
  exercised path. And
  when the scan finds nothing, the screen names the paths it walked, so an
  empty result can be told apart from a mount that never happened.
- A ceiling that cuts an agent run is now said in the discussion: which one, its
  value, how many calls were refused and what they were after. The same message
  asks whether to go further — more calls or rounds for the agent's next turn, no
  call limit for the rest of the discussion, or keep the partial answer. Keeping
  it wakes nobody. A grant only moves a counter: repeated-call, same-answer,
  error-circuit and duration guards stay exactly as they were, and only a question
  Kronn itself recorded can raise a budget.
- A project declares once how its isolated worktrees are prepared
  (`Project.workspace.hooks`), and every workflow of the project that asks for
  isolation inherits it, overriding it field by field. A worktree is invisible
  to containers mounted on the main checkout, so a validation launched there
  reads the wrong code and passes — green, silent and wrong. The recipe that
  fixes that is the project's, and until now it had to be copied into every
  workflow that needed it. A project that declares nothing behaves exactly as
  before.
- An agent no longer has to name the connection a generation runs on. Omitted,
  Kronn uses the only one configured for that modality; when several can serve
  it, the request is refused with their names rather than a budget being
  chosen for you, and the answer says which connection was billed. Contract
  tests cover selection, ambiguity and idempotent retries. A launch with no
  identifier in the request is now backed by a
  [native check across seven models](docs/research/media-without-connection-id-2026-09-22.md):
  six models were checked on September 22 and the 35b on September 23; all
  created a pending job without asking for an id. The 2b model first
  corrected an invalid resolution. Workers were stopped; image generation
  itself and a before/after comparison are outside this check.
  The bridge also stopped pointing at `mcp_list` for that id, which never listed
  a connection.
- Progressive tool loading is available with `KRONN_TIERED_TOOLS=1`; full
  declarations remain the default. The native dispatcher now reaches
  `tools_load`, which previously failed with "unknown tool". Earlier simulated
  measurements missed that defect and their performance claims are withdrawn.
  A real-executor campaign across six local models succeeded in 35/42 scenarios
  with full declarations and 17/42 with progressive loading. Loading a family
  now reserves its complete JSON size, including separators.
- HTTP discussion agents can list, launch, create and update Quick Prompts.
  Launches retain the saved model and bindings; updates preserve omitted fields
  and the existing project scope. New prompts inherit the room's project unless
  explicitly created as general. Batch launch and deletion remain unavailable,
  and bounded task workers do not receive these tools. Seven native scenarios
  passed on both Sonnet through LiteLLM and Qwen through Ollama on the same final
  executable. Quick Prompt and media cells verify queued jobs, not execution of
  their children; [the report](docs/research/native-qp-litellm-ollama-2026-09-22.md)
  records input-token measurements and the single-observation limits.
- `disc_update`: an agent can rename the discussion it works in, pin it or
  archive it. It cannot change the agent that answers, the model tier, the
  connection, the project or the instructions bound to the room: those decide
  who answers and with whose credentials, and stay a human decision.
- A Quick Prompt backed by an HTTP connection can be compared across agents
  again. Its connection used to leave with every target, so each CLI or local
  one was refused at dispatch: a sandbox comparison ended 0 of 5. The target
  now decides which connection its run uses, and a connection Kronn cannot
  route to yet is shown in the list with the reason rather than dropped from
  it in silence.
- The round ceiling of a discussion agent follows the window its model really has
  instead of one constant: measured for a local model, published per endpoint for
  an OpenRouter one, and the previous 150 where the provider says nothing. In a
  discussion, reaching it now ends on a partial answer rather than a failed run.

### Fixed

- Desktop installers include the internal MCP bridge with its Python runtime
  and direct agent callbacks to the embedded backend's actual port. Claude and
  Codex no longer depend on the build machine's source path for this bridge.
  Claude workers on native Windows report their unavailable required sandbox
  without weakening isolation or disabling ordinary discussions.
- Opening the desktop app no longer saves its temporary listener port into
  the shared CLI configuration. Later CLI starts retain their configured port
  instead of timing out while waiting for an API on a different port.
- Live Pages follow Kronn's selected theme instead of the operating system's.
  Refreshes with unchanged data no longer republish to the iframe and reset
  local page state; newly loaded frames still receive the current data.
- Optional workflow inputs left blank or omitted no longer disappear from
  execution snapshots and fail Gate messages or Exec stdin templates with
  "Unknown workflow template variable" (#213). Declared empty inputs remain
  available, Select defaults still apply when omitted, and required inputs
  and genuinely unknown variables retain their checks. Existing snapshots
  stay immutable; affected runs need a new launch.
- Quick Exec runs retain their measured exit code and captured stderr across
  reloads, including failed commands and invalid JSON output. The run card
  shows the exit code and folds stderr separately from the business result;
  old runs and processes with no measured exit code remain unknown.
- A Quick API cannot be deleted while a workflow references it. The refusal
  names the affected workflows and steps, including collection sources and
  failure handlers. The workflow editor also flags missing Quick APIs left
  by older deletions before a run is launched.
- Expanding a workflow run loads its complete step outputs instead of showing
  the empty output fields from the compact history list. A failed detail read
  is visible and can be retried; collection failures include the saved source
  id alongside the alias and cause.
- API steps accept successful responses with an empty body, including 204
  after an assignment, transition or deletion. They return null data with the
  HTTP code in the summary and signal, so a completed write does not look like
  a JSON parsing failure. Nonempty invalid JSON still fails explicitly.
- Single Quick Prompt launches retain saved effort and output-token limits in
  an immutable launch snapshot. HTTP requests apply those controls on each
  tool round, even after the template is edited. A transport that cannot apply
  an explicit control refuses the launch with an explanation.
- A discussion agent can read its own history even when its room has no
  project. Reading a different room still requires a shared project.
- The setup folder picker can select the mounted root itself, keeps the latest
  requested folder when responses arrive out of order, and reports unreadable
  directories instead of showing them as empty.
- Repositories are found wherever they live. The scan did not follow symbolic
  links, so the obvious workaround — a link in the home pointing at the real
  folder — changed nothing. It follows them now, guarding against walking the
  same directory twice. Identity was also keyed on the repository's name and
  remote, which merged two clones of one repository into a single entry and
  collapsed every local-only repository sharing a directory name, a missing
  remote reading as an empty string rather than as absent. A workstation
  holding `git/<organisation>/<repository>` for several organisations saw one
  of them. It is now the directory itself.
- An agent that read its task three times lost the ability to read it at all.
  The duplicate-call guard does not merely refuse a repeated call, it removes
  the tool's declaration from the request — so after a change made the answer
  different, the agent could no longer see it. The reading tools come back once
  progress actually moves, without ever widening the catalogue the run was
  given.
- A local run is sized from what it actually costs instead of a guess. A prompt
  was priced at three bytes per token for everything; measured across six local
  models, prose runs 4.9 and JSON tool declarations 3.7, so Kronn over-estimated
  a request by 24 to 64% and refused runs that would have fit. The window a
  machine can hold is now computed too, from the model's own weight and the
  cache cost it publishes, rather than read off a memory band: a model that says
  how wide its attention is gets its real window, and one that says nothing
  keeps exactly the ceiling it had.
- The project documentation is no longer copied into every request to an HTTP
  agent. Those agents read files through their own tools now, so the prompt
  carries the doc's section index and the path, and the agent opens it when the
  turn needs it. Measured on six local models plus two remote providers: every
  one of them reads the doc in a single call and answers as well as before, for
  42% fewer prompt tokens on a turn that does not need it. `read_file` was
  already declared to them; the prompt was still telling them it was the only
  file they could see. An agent with no file tools keeps the inline copy, and
  `KRONN_INLINE_PROJECT_DOC=1` restores it for anything else.
- An Ollama request is sized with the tools it carries. The window was computed
  from the messages alone, while the declared catalogue reaches the model in the
  same prompt and is the larger half of a short turn. The guard that refuses an
  oversized prompt, whose whole purpose is to stop Ollama from silently dropping
  the head of a conversation, was reading the same blind estimate. Both count the
  catalogue now, and a request that still does not fit says so in the log instead
  of being quietly truncated.
- The worker mitigations for Ollama's MLX engine apply only to the versions that
  need them. They were sized against a prompt-prefix bug fixed in 0.34, so on a
  newer server an MLX worker explores as long as any other instead of stopping
  eighteen rounds early. Kronn reads the server version once per endpoint; one
  that does not answer keeps the mitigation. The window cap stays either way:
  MLX fixes the slot when the model loads, which is a memory bound, not a
  latency one.
- The `/no_think` control token is no longer sent to a server that honours the
  `think` flag, which Ollama has done since 0.19.
- A tool an agent cannot see is no longer read as a tool that does not exist.
  Asked for two things at once, a local model answered that the image tool "is
  not available in my current catalogue" and stopped, without ever loading the
  family that declares it; another sent `tools_load` with no arguments at all,
  read the refusal as a dead end and abandoned the task. The index now says that
  a tool it names is one load away and that calling it missing is always wrong,
  and a `tools_load` with no family is answered with the families that exist
  rather than an error. Measured on six local models: all six now reach the
  tool, where two of them used to give up.
- A local model that falls into a repetition loop no longer blocks its run.
  Ollama caps nothing on output, so such a model generated until the context
  window was full: measured on a local 12b, a single turn ran past twenty
  minutes and returned nothing, and the same turn answers in eight seconds once
  the output is bounded. One turn now generates at most a quarter of its window
  (1024 to 8192 tokens); `KRONN_OLLAMA_NUM_PREDICT` moves that bound and `0`
  removes it.
- The command Kronn offers to install or update Ollama now matches the machine
  it runs on: Homebrew on macOS, winget on Windows, the vendor script on Linux.
  That script refuses to run anywhere but Linux, so a Mac reading the update
  badge was handed a command that could not work.

---

## [0.13.2] - 2026-09-19

### Added

- The Assets panel of a discussion is split into tabs. **Tout** keeps the
  inventory with its search and filters, **Creator** replaces the "Générer un
  média" button with the generation form, and **Editor** appears once the
  discussion holds two clips or more.
- Editor puts the clips in the order they should play, by drag-and-drop (a
  line shows where the clip will land) or with the arrows, each shown by a
  small thumbnail of its first frame, its length and its price. A clip that
  has nothing to do with the film is moved to "Hors version finale": it stays
  in the discussion and is not played. The order and the clips set aside are
  saved with the discussion, and a clip generated later joins the end of the
  film.
- Editor shows the total length and the total price of the clips in the
  final cut. A clip with no declared price, an upload, or one billed on your
  own key is not added: the total says how many were left out rather than
  counting them as free.
- "Lire la version finale" plays every clip of the film in order in a
  full-screen player, each one starting as the previous ends. It only plays
  them; no video file is produced.

### Fixed

- An agent in a plain discussion can generate an image or a video again, as
  0.13.0 promised. `agent_list`, the only place a media connection id appears,
  refused any agent that was not a member of a room, and an agent Kronn
  launches in a plain discussion never is one. On a live instance an agent was
  refused three times, tried three spellings of the model name, and stopped to
  ask for an id it had no way to see. Reading the catalogue is not a
  delegation: it now answers in every discussion, while `task_exec_prepare`
  and `task_exec_launch` keep their guard.
- A generation accepts the connection's alias or display name, not only its
  opaque id. A name two connections share is refused rather than guessed, and
  every refusal lists the connections that can generate the requested
  modality, with their ids, so the next attempt is the right one. An alias and
  the id it stands for are one generation: a retry that switches between them
  is not billed twice.

## [0.13.1] - 2026-09-18

### Fixed

- A Live Page button now launches the row it sits on. A page listing tickets
  draws one button per row from a single action block, and the first click
  consumed that block for every row: each later click, on any ticket, showed the
  first ticket's success and ran nothing. The block is now an offer that is
  never used up, and each click is its own launch. A row still running is not
  launched twice, a finished run no longer disarms its button, and a button
  without a row binding can be relaunched. Launches recorded before the upgrade
  are kept.

- A Live Page button now shows how its row went, and its card says where the
  run is. The button is marked while its run goes and once it has succeeded or
  failed, including after a reload. Clicking a row that is still running
  reopens that run rather than a blank form, clicking the same button again
  closes the card, and the card also closes with × or Escape. The card names
  the row it is about, says the run is starting before one exists, and shows
  the run's steps and elapsed time while it goes; it used to fold them away
  exactly then. Once a run is over, the card offers to launch the same row
  again.

- An action card tells what its run produced, on a Page and in a Discussion
  alike. A row that has run reopens on its latest run rather than on a blank
  form. A workflow's steps are listed by name, type, status and duration
  instead of a raw JSON result, and the discussions the run opened are shown
  with their agent's state and the beginning of its latest answer, one click
  from the full text.
- A Quick Prompt launched from a card is done when its agent has answered,
  not when its discussion was created. The card said "done" and the Page
  button showed ✓ while the agent was still reading, and kept saying it if the
  agent then failed. The launch now stays running until the agent's first turn
  ends, then succeeds or fails with the reason; later turns in that discussion
  are not the launch's. This holds in Discussions and on Live Pages alike.
- A Quick API card reads as its summary line ("POST …/graphql → 46 items") and
  a table of its first rows instead of up to 20 000 characters of JSON, and a
  Quick Exec card shows its JSON output as key → value. The raw payload stays
  one fold away.
- Agents are told how to put these buttons on a Page where they write its
  HTML. The `page_update_html` tool now has a manual of its own, sharing the
  button contract with `page_create`'s: one block for every row, the button
  states, what the card shows, and why a block's reference must stay stable
  across revisions. It used to say nothing about buttons, though it is the
  tool that adds them to an existing Page.
- `workflow_run_discussions` finds the discussions a workflow's Batch Quick
  Prompt step opened. They belong to a child batch run, and only the run's own
  discussions were looked up, so the tool answered "none" for exactly the runs
  whose work happened there.

## [0.13.0] - 2026-09-17

### Added

- An agent can ask to be called back when a generation settles, instead of
  polling for it. Without it, chaining an image into a video cost a full agent
  turn per step — which is what a room waking up for no apparent reason was.
  It fires on failure too: an agent told only about successes waits for ever on
  a clip the provider refused.

- Settings shows where the database's weight actually sits, one bar per table.
  Row counts mislead badly: one instance held 34 678 messages in 41 MB and
  2 554 workflow runs in 2 620 MB, so ranking by count pointed at the wrong
  thing entirely. Measured on demand — never on page load, since reading the
  b-trees costs about a second on a large database.

- The worker catalogue an agent reads now includes the configured external
  connections, and says which media each one can generate. A connection has no
  local binary, so agent detection produced nothing for it and it was absent
  from the catalogue entirely — an agent could not delegate to a configured
  OpenRouter, and had no way to learn that image or video generation was
  available at all. Modalities are listed one per configured model and stay
  absent otherwise, so an agent is never told it can produce a video that the
  generation request would then refuse.

- HTTP agents author and run automations like CLI agents do: `qe_run`,
  `qa_create_draft`, `qa_update`, `qe_create_draft`, `qe_update`, alongside the
  `qe_list` that was missing. An agent could already start a saved Quick Exec
  through `agent_job_start` and had no tool that could tell it one existed.
  Authoring stays out of worker rooms, where a task is already briefed.

  An update names only what changes: Kronn reads the stored definition and
  overlays the call onto it. Demanding the whole object would have been the same
  defect as an id no tool can produce — `qa_list` returns a compact view by
  design, since it is paid on every turn, and could never have supplied one.

- A `tool_manual` on the native surface, the one the MCP bridge has had. The
  native catalogue is re-sent on every turn, so a description that explains an
  argument shape is paid on every message of every room; the declaration now
  carries the contract and the manual carries the detail. The five new tools
  cost 4 546 B rather than the 12 913 B their bridge equivalents weigh.

- Each media slot in that catalogue now carries what the provider advertises —
  supported durations, resolutions, aspect ratios, frame positions — read from
  the same catalogue the launcher shows. An agent asking for a 15 s clip on a
  model that tops out at 12 s learned the list only from the refusal, one turn
  and one provider round-trip later. An unreadable catalogue leaves the envelope
  unstated rather than empty: empty lists would read as "supports nothing".

- A duration, resolution or ratio the model's catalogue excludes is now refused
  by Kronn, with the list, instead of by the provider a round-trip later. Only
  an explicit list refuses — a field the provider never advertises, or a
  catalogue that could not be read, still leaves the submission to decide.

- Agents are told how to chain clips: a reference picture may be an earlier
  clip's last image, and since Kronn cannot cut that image out server-side
  (KT-550), the surfaces now say to ask the reader to keep it from the Assets
  carousel. Passing a clip id as a reference used to answer "not an image",
  which named the mistake without naming the way through it.

- Installed CLI versions are compared with current stable releases from their
  official sources. RTK and ccusage have separate checks and diagnostics;
  checking never installs an update. Cached results and an explicit recheck
  keep discovery bounded instead of hard-coding the next version to expect.
- Claude model pickers use the installed runtime's account-specific catalogue,
  including newly exposed model identifiers, and share refreshed results.
  A transient discovery failure preserves known available choices; an actual
  authentication or availability failure is still reported.
- Claude and Codex tiers can pair a model with an optional reasoning effort
  advertised by that model. An execution override wins over a same-model tier
  preset; leaving both empty sends no effort flag and keeps the CLI default.
  Changing models clears an incompatible preset in the same save. A Quick
  Prompt launch keeps its explicit effort independently of later prompt edits
  or deletion, bound to that discussion's agent, tier and resolved model.
- **Important message** opens a plain-text form above the ordinary composer:
  Information, Decision or Blocker, with an optional link to an existing task
  in this discussion's plan. No JSON to write and no permanent key field in the
  normal composer. Publishing never creates, edits or completes a task; the
  card's link opens that task in the plan. The ordinary draft stays independent.
  Form drafts survive closing and navigation in memory, not a browser reload.
  An uncertain send keeps its original identity for reconciliation instead of
  blindly publishing again.
- Important messages are persisted objects, not formatting. The structured
  `kronn-important` contract also supports a scope change, a DoD waiver, a blocking
  alert, an action needed from a human, an accepted delivery — and Kronn keeps a
  card the discussion can filter, count and step through, instead of a bold line
  that scrolls away. A worker's delivery report stays a delivery report: when a
  fact inside one matters, a separate card points at it. A replay after a
  restart collapses onto the fact it already recorded rather than doubling it.
- Publishing a card asks who you are. It takes a credential enrolled in
  Settings and a single-use proof bound to the room and to the exact text, so a
  captured request cannot be replayed or aimed somewhere else. A worker reaching
  the room through the agent bridge publishes none while it is working, whether
  it holds a valid credential or not — that path authenticates the session and
  its assignment, and a worker reports through its delivery. The human composer
  takes another route, proving the grant and the single-use proof without a
  session. Caller-authored cards require an enrolled
  credential; without accepted authority the ordinary message still posts and
  the response explains the refused card. Kronn's own orchestration steering
  events use their backend authority and do not require a human credential.
- The publication bootstrap can be rotated, and recovered when it is lost.
  Rotating it from Settings writes the replacement to the operator's private
  file and answers with the path — the secret travels over no wire, and the
  screen locks back because the authority just used is gone. An operator who
  lost it leaves a `recover-admin-secret` file in the Kronn data directory and
  restarts. Credentials already enrolled keep working through both.
- An agent can put a decision to the human and stop, without the question
  scrolling away. A `kronn-question` block becomes a card that stays pinned
  while it waits: the question, what it blocks, the options with their
  consequences, the agent's recommendation — marked, never pre-selected — and
  free text, because the right answer is regularly one nobody listed. The
  answer is a durable message, so whoever picks the work up later reads the
  decision instead of asking again. A malformed block says which field refused
  it rather than vanishing in silence.

- A discussion can be opened for a media generation alone. New discussion
  offers `Generate media` when a compatible model is configured; the room is an
  ordinary one with no agent, and nothing is generated until the form is
  explicitly submitted.

- An image in the assets carousel can become another image or a video. The
  actions appear only for what the configured models can actually do, and the
  source image is carried into the generation form rather than re-attached by
  hand.

- HTML source files preview in place. Projects > Code switches between the
  source and a sandboxed static render — no scripts, no navigation, no network
  — and Live Pages revision diffs offer the same before/after view.

- A provider whose quota escalation was never closed can be re-armed. Tasks
  that reached a terminal state stop holding the lock, and an audited manual
  re-arm releases the rest without replaying any old work.

- A reassigned worker can deliver again after a timeout or unavailability
  interrupted an unreviewed delivery. The next attempt gets fresh review
  identities; an already occupied message ID no longer rolls the delivery
  back. Earlier messages stay intact and the new request names the current
  commit to review.

- Quick Prompts read `{{env.NAME}}` like every other placeholder, and their
  editor offers the project's own environment names rather than a blank field.

- The discussion plan filters on what is running. `Focus / In progress / All`,
  with an indicator on tasks that are actually working, and the choice is
  remembered.

- Kronn accepts support through Ko-fi, from the GitHub funding metadata and a
  card under the version in Settings.

- Search can be told where to look. A term that appears in one discussion's
  title and in twenty transcripts used to drown the room actually named after
  it, and no amount of ranking fixes that — the reader wants to exclude, not to
  re-sort. So the scope is a filter, title / content / both, and it is
  remembered between visits. Under "both", a title match now comes before a
  content match: someone searching for a name is looking for a place, not for
  an occurrence. Both HTTP search endpoints gained the same scope; the MCP
  `disc_search` tool does not offer it yet, so an agent's search stays unscoped.
- An approved delegation now publishes its report. The derivation and the
  store existed but nothing called them, so an accepted delivery produced
  nothing at all. Both approval paths publish it — the ordinary one, and a
  replayed approval that repairs a crash between the approval and its message.
  A new report and its message are written together, so one can no longer be
  created without the other; a record left without its message by an earlier
  run gets one, rendered from the stored payload rather than the caller's.
  Publication is attempted after the approval, which is already durable: a
  failure is logged and can be retried by a later approve replay, not rolled
  back — an unreadable manifest or a database fault means no report yet, not a
  corrupted approval, and a manifest that never parses never produces one. A
  stored report payload that cannot be read back renders as a diagnostic
  instead of vanishing. The
  worker's duration counts from its own assignment, so earlier review rounds
  are not charged to its attempt.
- Workflows, quick prompts, quick APIs and quick execs can be deleted from
  their own row — armed by a first click, done by a second, never before the
  server confirmed — and several at once from the sidebar selection. While
  armed, the control says what goes with it: the past runs a workflow takes
  along (their discussions stay), the workflow steps a prompt or an API is
  used by (they fail on their next run), or that nothing else is touched. A
  count that cannot be read says so, instead of reading as nothing.
- A clip's last frame can be kept as an asset of its own, with a link back to
  the clip it came from. It is decoded in the browser, by the player already
  showing the clip, and runs only from a click in that viewer — there is no
  headless path, so no agent can ask for it through MCP. It works wherever the
  interface is served, Docker included.
- Image and video generation on HTTP connections (LiteLLM, NVIDIA, OpenRouter).
  Media models are configured as their own slots on a connection — modalities,
  not quality tiers — so a text step can never select "tier Image". A
  generation is launched from a discussion's Assets tab or by an agent through
  MCP (`media_generate`, `media_job_status`); each launch gets its own bubble at
  its chronological place in the transcript, which turns on the spot from
  pending into the finished media — or into a stated failure — and comes back
  the same way after a reload. The launcher is free again the moment the job is
  accepted, so a video and two images can progress in parallel without mixing
  up their states. Videos play inline with native
  Picture-in-Picture, and opening any asset browses every image and clip of the
  discussion in one carousel. Media spend is its OWN counter, reported per
  generation from the provider's billed figure, never recomputed from a
  published rate. The estimate shown before sending comes from past billed
  generations, and reads as unknown — never as free — when there is none.
  A finished generation shows the media itself inside its bubble, with the
  price in the corner and a single way out — the asset in the carousel; the raw
  job JSON folds away behind a "Details" toggle, and the only duration on
  screen is the one of a produced clip. A video's soundtrack is now a stated
  choice on both surfaces — a checkbox in the form and `generate_audio` on the
  MCP tool, checked/true by default, which is what the providers were already
  doing silently. That silence had a clip refused for audio copyright with
  nothing in the request to explain it. The launcher's durations, resolutions,
  ratios and audio switch use the provider's own catalogue when it advertises
  them, instead of a fixed list that offered choices the model rejects; a model
  that advertises none keeps the previous defaults rather than leaving an empty
  picker. A video can start from — or end on — an image the discussion already
  holds, picked in the form or named by an agent through MCP. That image is
  referenced by id and travels inline: no local source path or Kronn asset-fetch
  URL is sent to the provider.
  An asset can finally be deleted, from the viewer, in two steps — the control
  removes bytes from disk and sits next to "close", so it arms before it acts,
  the viewer closes rather than silently landing on the neighbouring media, and
  a server refusal leaves the file exactly where it was.
  An image generation can now be drawn from SEVERAL pictures of the discussion,
  up to the number each model advertises, rather than an assumed universal
  limit, and the bubble opens every one of them. Asking for a
  frame on an image, or for several images on one frame, is refused instead of
  being quietly reduced to something else and billed for it.
  A clip's last picture can be kept as a file of the discussion in one click,
  and reused straight away as the starting image of the next generation — no
  download, no re-upload, no dependency to install. It is decoded by the
  viewer's own player, which reads these clips where the backend cannot, and an
  extraction that decoded nothing says so rather than attaching a black
  rectangle. A picture too narrow for the provider blocks the launch before it
  is billed.

- Discussions now report their storage weight, split by what a cleanup could
  actually reclaim: attachment bytes held on disk, extracted document text, and
  message content. The sidebar shows a green / amber / red indicator whose
  detail panel breaks the three masses down and states how much is reclaimable
  without losing any conversation. The indicator is configurable from Settings
  (`[server.discussion_weight]`: `enabled`, `amber_bytes`, `red_bytes`) and
  disabling it removes the queries entirely, not just the badge. Weights are
  served by a bounded batch endpoint — it never scans every discussion.

- Codex and Claude Code run through the same create/resume/stream/cancel/
  close ACP contract as the native ACP agents, and that contract is the normal
  path rather than an opt-in. The per-agent environment variables
  (`KRONN_ACP_ADAPTER_CODEX` / `KRONN_ACP_ADAPTER_CLAUDE`) changed meaning
  accordingly: unset selects the adapter, and returning to the direct CLI now
  takes an explicit `0` or `false` — a deliberate, observable fallback instead
  of the default. Task workers take the same route, with the narrow policy the
  direct builder already applied carried over whole: their own worktree, no
  inherited user configuration, a short tool allowlist, a fresh session, and no
  resume of a room's conversation. A shared, scoped, audited permission broker
  denies filesystem/terminal requests, unbound sessions, out-of-project paths
  and unauthorized MCP server/tools by default, and a worker never receives the
  room bridge an ordinary discussion gets. Project MCP servers are never
  inlined with credentials, prompts travel on stdin, and normal discussions
  persist the native Claude/Codex conversation id so a backend restart resumes
  the same CLI session without reusing it across projects. See
  `docs/operations/acp-adapters.md`.

- A dedicated `http_transport` module now owns the seam between LiteLLM,
  NVIDIA and named Custom connections and the shared OpenAI-compatible chat
  codec, kept deliberately separate from the ACP boundary (`docs/design/
  adr-004-http-transport.md`). The OpenAI Chat codec selection is an explicit,
  single decision point; models positively identified by the catalogue as
  image/video-only are refused before text dispatch with a diagnostic.
  Discussions persist a sticky named connection (`discussions.connection_id`)
  so an ordinary reply with no explicit `@mention` keeps resolving through the
  same connection instead of losing it — previously only the very first
  message of a Custom-connection discussion reliably carried its target.
  Compare's AI judge/prompt-improver launch and multi-agent orchestration
  debates can now address a specific named connection instead of only a bare
  agent type, and orchestration validates that connection and its model against
  the catalogue before each launch, as Quick Prompts already did. See
  `docs/operations/http-transport.md`.

### Changed

- The public-site gallery was rebuilt from the application as it is today:
  twenty-four cards in the three languages, shot against a seeded sandbox with
  real providers rather than mocks. Six captures still showed the shell from
  before the Pages tab existed, and four capabilities — projects, planning, the
  automation library, the database weight — had no card at all. Each caption now
  names what you can do, the condition that makes it possible, and glosses the
  words this project invented. The four animated cards became video with an mp4
  and a webm source, pause when off-screen, and carry a badge; every slide has
  its own shareable `#media=` link, and the carousel stopped skipping the
  videos.

- Projects > Code fetches one folder when it is opened, instead of the whole
  repository up front. The old whole-tree ceiling could silently cut the tree,
  making omitted files indistinguishable from files that did not exist. The
  remaining bound applies to a single answer and is reported when reached.

- A `[src: …]` citation reads as a chip rather than as notation. The file's name
  and lines instead of its whole path, a sha cut to seven characters, a URL by
  its host — with the exact reference on the chip, because a citation exists to
  be checked. It carries the verdict the backend already reached: verified,
  suspect, or honestly unknown.

- The panel strip floats over the conversation instead of holding a column.
  Closed, it reserved its width down the whole height for two buttons sitting at
  the top of it; only the message-search bar now steps aside for it.

- The Kronn mark is drawn rather than resampled, at every size it appears —
  browser tab, desktop icon, app header, share card — and the startup screen
  turns it slowly instead of showing a generic spinner.

- The model catalogue is one sorted table instead of separate stacked lists.
  Models share an alphabetical table, sortable by name or source, invertible, with
  search that matches the exact model id as well as the displayed name, and a
  click on a source narrows to it. The sources keep their re-check control on
  one line each rather than one card each.
- Adding a model by hand moved to the foot of that block, leaving discovery
  and the existing catalogue first. Manual entry stays, because a target
  whose detection returns nothing has no other way to name a model.

- Settings names the three ways of reaching a model. Config > Agents listed
  seven full-width CLI cards, then Ollama as a special case inside the same
  loop, then the external connections in a framed box of their own — one
  undifferentiated list. There are three framed zones now, CLI /
  Local / External API, built the same way so they read as three of a kind, and
  the model catalogue moved below them: a catalogue is what the modes draw
  from, not a fourth way of reaching a model.
- A CLI agent's card shows which model each tier will actually run, the way an
  external connection already did — economy, standard, reasoning, with the
  override you are editing, else the assignment its runtime catalogue carries,
  else an explicit default label — three cases in that order, and never a model
  guessed from a list baked into the frontend. Configuring them stays behind
  the edit control, which now sits next to delete as an icon pair, so a CLI
  agent and an API connection offer the same two actions in the same place.

- The agent cards sit in two independent columns. Laid out as a grid, a row
  was as tall as its tallest card, so a short one left a hole beside a tall one
  — and expanding either pushed both columns down, moving cards the reader was
  not looking at. Each column is its own stack now: a card only ever moves the
  cards under it, in its own column. Below the breakpoint the two collapse back
  into one list in the original order.

- An agent's card says its name once. The title and the mention-colour chip
  beside it both carried it; the title is the colour control now, so picking a
  colour happens on the name that colour applies to. What only matters while
  configuring — the full-access switch, the API keys, the model tiers — folds
  behind a "Configure" button, and a card at half the width stacks its header
  instead of splitting it into a left and a right side.

- The discussion header reads as two lines instead of three. Inviting a peer
  now sits at the right of the title's own line, where an action on the whole
  discussion belongs, and the participant chips moved down to share the second
  line with the control that decides whether the discussion answers by itself —
  first position, since it changes what everything beside it means. What the
  discussion IS rather than what it does — its project, its cost, its worktrees
  — folds behind a "details" button at the right of that second line, and the
  fold is remembered, so anyone who wants those figures permanently opens the
  row once.
- The panel strip lines up with the message-search bar beside it in both
  states — open and closed — its delete keeps the red it had in the header, and
  search moved to the right of the control that opens the strip. That control
  now shows an active state, so the strip says which of its buttons put the
  panel on screen.
- A discussion's title no longer vanishes on a narrow screen. The id pill and
  the session binding shared its line while the title was allowed to shrink
  away. Those two move into the details fold on narrow screens, and the title
  keeps the width it needs.
- A discussion's header stopped acting on the discussion. Search, export and
  delete joined the panels in the strip that sits above the panel column, so
  the header only describes what the discussion IS — its title, its agent, its
  tier, its counters. Message search opens level with that strip rather than a
  few banners lower, because the control and its field belong to the same row.
- The attached-runs list is gone from the transcript. It repeated what the
  Automations page already shows, and cost a slice of the conversation's height
  to do it; a launched action is visible as its own card in the thread.
- A discussion's panels — plan, assets, code, terminal, settings and message
  search — left the header row. It also carries the title, the agent, the tier
  and the counters, and every version narrowed it further. One control now
  opens the panel column, landing on whichever panel was last read, and it
  lives in that column rather than in the header: a control that opens a panel
  has to sit against it, and a row of counters came between the two. Moving
  between panels happens in the same strip, which widens into icons once a
  panel is open. Each panel already draws its own header, so listing those same
  icons up in the discussion header showed every one of them twice. Clicking
  the panel already open closes it, as the header buttons did.
- Eligible conversation turns resume with a bounded delta instead of resending
  the whole thread. A completed checkpoint establishes what the agent has
  already seen; without that proof, Kronn keeps the full-context fallback.
  Five things keep it honest: the delta is everything since the agent's last
  turn, never just the newest message, because the human or another agent writes
  in between; the marker is a message id, so a history that was edited or pruned
  simply fails to match and the full prompt goes out, where a numeric cursor
  would have sent the wrong slice; the cursor only advances once the reply is
  stored, so an interrupted turn is replayed rather than skipped; a dead
  conversation id would fail the turn outright, so a direct Claude CLI turn
  probes its own `--print --resume` session store first and a miss means full
  prompt, while the ACP and adapted routes — where that probe would always miss
  and force a full prompt every time — rely on their checkpoint and a bounded
  fallback when a resume finds a safe absence; and resume never travels without
  its delta, nor a full prompt with a resume. Task workers never resume — a
  worker opens on a fresh worktree, and a room's history is not its business.

- An agent's prompt no longer carries every MCP server's documentation. It
  concatenated all of `docs/operations/mcp-servers/*.md` in full on every spawn
  whatever the discussion was about. It now carries the server listing,
  the `mcp__<server>__<tool>` convention, a pointer to `tool_manual` for the
  Kronn tools, and where to read a server's own notes if the agent is going to
  use it. Only CLI agents received this block, and they can read those files:
  the prompt now points to the documentation instead of embedding it all.
  Discussions without a project already worked this way, and the two paths now
  agree.

- Automatic conversation summaries are gone. They fired after every reply past a
  per-agent threshold, and had been dead in practice: the global default was
  `Off`, acting as a master kill-switch, so a discussion displaying `Auto` never
  summarised — a strategy shown in the interface that could not apply. Removed
  rather than repaired, because every runtime can now read the thread back
  itself (`disc_meta` and `disc_get_message` over MCP, or a declared tool),
  which is cheaper and more
  precise than a summary produced in advance for a need nobody expressed. The
  `Auto` strategy no longer exists; rows written before 0.13.0 read back as
  `OnDemand`, which keeps `disc_summarize` and the summarise action working for
  an agent or a human reopening a long room. When history is trimmed, the notice
  now tells the agent to reread the thread first, and to ask the user only if
  the answer is not there.

### Fixed

- During an ACP turn the discussion's log panel showed nothing but the internal
  thread marker: seventeen `Bash` calls produced seventeen `[acp-tool] Bash`
  lines and nothing else. Routing tool calls through the run's stderr capture
  is what lets the transcript render them under the reply, but the same capture
  feeds the live panel verbatim, so the marker escaped to a surface a human
  reads — filling the panel's fifty-line window and evicting the diagnostics it
  exists for, and leaking into the collapsed status line by default. The task
  and its test now share one predicate, so the two halves cannot drift apart
  again (#210).

- A room with two thousand messages froze on open. Neither the data nor the
  query was the cost — two megabytes in total, answered in under ten
  milliseconds — it was parsing every message's markdown up front. Messages now
  start as text and become markdown as they approach the viewport or the
  browser goes idle. Every message stays mounted, so search, Cmd+F and every
  jump to a message are untouched.

- Replies written by an ACP agent carried their own tool calls inside the prose
  — one held ninety-three of them — because the transport forwarded a call on
  the channel carrying the reply. They now reach the tool group under the
  message, and the replies already written are repaired when displayed.

- Listing runs shipped every step's full output to the browser, two hundred
  rows at a time. On one instance that was 2 620 MB of a 7 200 MB database,
  duplicated from the runs themselves; a migration reclaims it.



- Mention three agents on one message and two of them would answer nothing at
  all. Three separate causes, each hiding the next. A room backed by an external
  connection put that connection on every dispatch in it, including siblings
  explicitly targeting a native CLI, which were then refused for not being the
  agent it serves — an inherited connection that does not match is absent, not
  wrong. A refused start wrote its reason to the job and the room had no way to
  read it: the list of a discussion's agents excluded anything that had failed,
  so the placeholder vanished and nothing replaced it. And ACP held a whole
  prompt turn to the thirty seconds meant for a handshake, while the CLI path
  grants the same work minutes to hours. A refused agent now stays visible and
  says why, in the words the backend wrote.

- An agent was told it could generate images and videos, called the tool, and
  was answered "unknown tool". The tool was declared in the catalogue and
  implemented in its dispatcher; the router between them still listed only the
  two older names. The router now asks the catalogue instead of repeating it, so
  a tool cannot be declared without being reachable.

- The same picture could be bought twice. Media generation keyed jobs by a
  caller-supplied idempotency key and fell back to a random id, so an agent
  retrying after a wake paid again — and the field was declared with no
  description, so no agent could know that reusing it was the point. The key is
  now derived from the request when none is given, on both transports.

- A Live Page became unusable after its first CTA: listing its actions
  reconciled them against their runs, and reconciling meant writing, on the
  read-only connection the endpoint holds. It looked healthy until the first
  launch, then failed for everyone and could not recover — the reconciliation
  that would have moved the state on is exactly what was refused. Reads now
  project the reconciled state without persisting it.

- The child room of a delegated task stopped accepting messages once its worker
  launched. Asking the worker a follow-up, or a second agent for a review, was
  refused because the ROOM hosts a worker — a question about the room deciding
  for a dispatch that was never a launch.

- A durable wake that could not validate was retried every ten seconds
  indefinitely, with the reason written only to a row nothing displays. It is
  logged, and the loop ends after thirty attempts on an explicit escalation.

- An action card opened by a CTA at the end of a row was a few dozen pixels
  wide. Its width was the space between two offsets, so it shrank as the click
  moved right — measured at 42px, and 0 on a narrow shell. The card now keeps
  its width and slides left when there is no room.

- Two dependency overrides were pinning the versions an advisory had just
  named, so the mechanism meant to fix that class of problem had become its
  cause.

- A refused agent start said only "agent execution preflight failed". Kronn
  knew why — a missing project path, an unreachable endpoint, a connection
  without one — and replaced it with a sentence nobody can act on, for every
  case but two. Mentioning several agents and watching two of them vanish
  twenty seconds later left no trace anywhere; finding the cause meant reading
  the database. Refusals now carry the reason, which the neighbouring
  retryable-outage path already surfaced anyway. What is settled and what is
  worth retrying is still told apart — that decision never depended on hiding
  the diagnosis. Two places produced that sentence, and the second is the one a
  room goes through: it settles a tracked run, so its text is what lands in the
  job's last error and in the room. Its fifteen conditions — each of which had
  just established something precise — all reported the same nine words. Each
  now reports what it found.

- A backend restart could silently cancel the agents that had not spoken yet.
  Mention several agents on one message and they share a trigger, but they run
  one at a time: the first to answer posts a message newer than that shared
  trigger, so the restart recovery — which retires a turn once the room has
  spoken past it — retired the ones still waiting. They were answering the very
  same question. A newer message now only retires a turn when it does not come
  from a job triggered by that same message; a genuine new user turn still
  retires what preceded it.

- A configured external connection could not be mentioned in the composer.
  Typing `@open` only ever suggested the native OpenCode agent: the mention
  catalogue was built from a static list of the ten providers that ship with
  Kronn, plus the joined CLI sessions, and a connection had no way in whatever
  its alias. Each one is now offered under its own alias and pinned to its
  connection, so two cannot be taken for one another.

- The list of running discussions reported its own bookkeeping keys instead of
  discussions. A reply registers for cancellation under its dispatch id, not
  the discussion's, so the list missed every durable reply — the ordinary case
  — while counting workflow runs as discussions, which is what made the "N
  running" badge overcount. Keys are now resolved to the discussion they belong
  to, and anything that is not one is left out.

- A stream that went quiet was reported as a lost connection, and the report was
  wrong. The run lives in a spawned task the client cannot stop: it keeps going
  and persists its answer. Believing the agent dead, an operator resends and
  re-bills a whole context while the first reply lands on its own. Three faults
  stacked up, now fixed together: the watchdog's abort did nothing at all — it
  fired on a reference the line before had just deleted; the threshold was 5
  minutes where the backend grants a silent agent 15, so every Codex turn past
  five minutes tripped it; and the decision was made from local text alone,
  although the server's own list of running agents was already polled every 5
  seconds in the same component. The watchdog now asks the server, waits as long
  as the server does, actually aborts, and says what is true — the stream was
  interrupted, the agent is still running.

- A refused arbitration had nowhere to go: `pending` and `answered` were the
  only states, so answering was the only way to clear a question, including one
  that had become pointless. Refusing is now recorded as a resolution and
  reaches the asker through the same dispatch as an answer.

- A room backed by a custom external connection could not be replied to at all.
  Its composer was disabled under "this agent is currently disabled or
  uninstalled", so an OpenRouter answer could be read and never answered.
  `Custom` is an HTTP connection with no local binary, absent from the agent
  table by construction; binary detection returning nothing about it was read
  as evidence that it was missing. Detection silence about a remote provider is
  no longer treated as an answer.

- An ordinary reply in such a room could also fail with "the selected external
  API connection is unavailable", although the connection existed and the
  discussion recorded it. A reply that arrives without a dispatch job carried no
  connection at all; the discussion's own connection — the durable target such a
  reply is meant to resolve to — was never consulted. It is now the fallback,
  and an explicitly dispatched connection still wins over it.

- Agent replies arriving over ACP were shredded, with newlines inside words
  ("Rom", "u"). ACP delivers one fragment per model chunk and forwards it
  verbatim, but consumers put a line separator back between them, because the
  decision was made from the agent's type — which says which CLI runs, not how
  its output is framed. The transport now declares it. This affected every ACP
  agent, not only the one where the pieces were small enough to make it obvious.

- The live agent-log panel was unreadable in the light theme: 2.4:1, dark text
  on a dark ground. It paired a background that stays dark in every theme with a
  text token whose name says "muted" — a role, not a colour, and a dark one
  under a light theme. It now uses the token that means "text on a dark ground",
  as code blocks on that same background already did.

- Discussions could show a pending arbitration nobody asked for, reading "Which
  option should we use?". That is Kronn's own documentation example: when a run
  fails, the agent's raw output is folded away as technical details, that output
  includes the system prompt, and the prompt documents the arbitration format
  with a complete example. Ingestion read the whole message and recorded it —
  and nothing could clear it, since only a human answer closes an arbitration.
  Folded technical context is no longer scanned for questions.

- Launching Kronn on macOS installed a rebuild watcher. `kronn start` runs the
  backend natively there, because Docker cannot reach the host CLIs or the
  Keychain — and it inherited the development file watcher with it, so every
  pull that touched Rust rebuilt and swapped the process, cutting whatever
  agents were running. Hot reload now belongs to `kronn start-dev` and
  `make dev`, where someone editing Kronn wants it.

- Testing an external API connection could report HTTP 400 on an endpoint that
  works. The probe sent a chat completion to the first model the endpoint
  listed, whichever that was; on a proxy that also serves embeddings or
  rerankers, that entry answers 400 because it does not do chat. The configured
  tier models were never sent at all except for two providers. The test now
  probes the models the operator configured, probes nothing when none are set —
  an authenticated catalogue already establishes the credential — and names the
  model that failed, since one model failing and the connection failing are
  different facts.

- `rustls` moves to 0.23.45, clearing RUSTSEC-2026-0285. The dependency had not
  changed; the advisory database had.

- The application icons were not derived from the mark they show. At 512 px the
  shipped icon carried a soft halo and a gradient ground the source does not
  produce; at 32 px the drift was small enough to go unnoticed. Each icon is
  regenerated from its own canonical SVG — the desktop family keeps its dark
  plate, the web family its transparent ground — and a versioned check
  re-renders all of them, compares the images embedded in the ICO and ICNS
  containers against a fresh render, and fails on a hand edit.

- Projects > Code listed nothing under folders that came late in the alphabet.
  pnpm's content-addressable store is not a name the hand-written skip list
  knew, and generated files exhausted the walk's budget, so it stopped
  before reaching `site/`. Git already knows what is generated: the walk asks it
  once and does not enter what it ignores.

- A folder that had not loaded yet was drawn exactly like an empty one. It
  opened onto nothing and its contents turned up seconds later; it now says it
  is loading, and says so differently when the request failed.

- A directory reached through a symlink could serve files from outside the
  project. Symlinked children were skipped, but the directory the caller named
  never was — precisely because it was the one they chose.

- The global search re-ran the same term without noticing the scope had changed.

- A project's Docker link opens the port the container actually published.
  Compose files routinely name that port through a variable, so several
  projects on one machine take turns on 443 and the rest land on 8443 or 9443
  — but Kronn read the compose file's default and sent the link to 443
  regardless. It reached whichever project holds that port, which answers with
  an error from an unrelated application: nothing says you are on the wrong
  project, so the bug gets hunted in the wrong place. The running container's
  own publisher is now the authority, the port is still omitted when it is the
  scheme's default, each published host keeps its own, and an endpoint nothing
  is listening on is shown as unreachable rather than offered as a link.

- OpenCode answers in the room again. Every chunk it streams carries its text
  as a single content object, a shape the ACP reader handled neither as a
  string nor as an array — so the whole reply fell through, the turn was
  recorded as failed with no visible output, and the message offered two
  guesses that were both wrong. Its private reasoning, which arrives the same
  way, is read and deliberately not shown: it is a scratchpad, and folding it
  into the answer would leak it. The turn's tokens are read from the response
  too, where ACP puts them, instead of being dropped with it. Missing cost
  information remains unknown rather than being inferred from those tokens.

- The frontend lint gate is green again, by fixing what it flagged rather than
  by raising its ceiling. The release had added twenty-six warnings to a budget
  that had four left; all twenty-six are gone, and the final frontend candidate
  measures 63 warnings against a ceiling of 63. Nearly all described one habit — state written in an effect to
  correct what the render before it already showed — so those values are
  resolved where they are used, and the ones describing a particular thing now
  carry which thing. Two genuine exceptions are declared at the line with their
  reason: an image array whose identity changes every render, and the registry
  of in-flight AbortControllers, which the rule would have held in state.

- An action card aimed at another project's Quick Prompt launches, and says
  where it will run. The preflight refused it outright, which made a proposal
  unusable for the one thing it was for. The whole mechanism is human-gated —
  the agent proposes, Kronn checks the target, a person decides by clicking —
  and the checks that matter all still run: the target exists, its variables
  match its contract, the proposed project is the target's own, and that
  project exists. What the guard was refusing after all of those is a decision,
  not a risk. The card now carries the target's project, quietly and always,
  because lifting the guard without saying where the action goes would be worse
  than the guard. Discussions and Live Pages changed together: the same gesture
  cannot mean two things depending on where the card is drawn. Server-side
  resolution of a Live Page's dataset-bound values is untouched.

- Notes have a place of their own. An agent could already ask for a clean list
  of a discussion's notes; the route that served it was never called from this
  side, so the person who wrote them could not read them back — theirs were
  mixed into the transcript, behind a switch that showed all or none, with no
  way to list, correct or remove one. There is a Notes panel now, beside the
  others: it lists them, writes them where the list already is, corrects one in
  place and deletes it through the tombstone Kronn already had. A room with
  months of notes loads them a page at a time rather than in one request.
- Search can be pointed at notes alone. The scope filter gains a fourth
  option beside title, content and both: "notes only", for when the note is
  what you are after and the transcript around it is noise. Scoping to notes
  drops title matches with it — a note has no title of its own, and keeping
  them would quietly widen the search back to the whole discussion.

- An edited note says so, with the date. Silently replacing what someone wrote
  for themselves is the one thing an editable note must not do, so the panel
  carries the moment of the last rewrite — and stays quiet on a note that was
  never touched. On a note somebody else wrote, the edit and delete controls
  are hidden and their author is named instead. That is a guard rail in the
  interface, not an authorisation: Kronn has no multi-user authentication, the
  pseudo is declarative, and the endpoints behind those buttons accept any
  caller. It keeps a shared room from being tidied by accident; it prevents
  nothing. An unsigned note counts as this machine's own, so nobody is locked
  out of the notes they wrote before setting a pseudo.
  Successive corrections now share the discussion's ordered revision sequence.
  Updating the text and recording its history are atomic: an audit failure
  leaves the original note intact instead of changing it behind an error.
  Shared-note corrections keep their note semantics on the receiving peer:
  they no longer remove later conversation replies, change the note's written
  date, or replace its routing. Synchronization and the revision trail remain.

- A deleted note leaves the notes list. Its tombstone stays in the transcript,
  where a gap has to be explained, but a list of notes is not a transcript:
  showing the marker there would be listing something its author removed. The
  agent tool reads the same list and stops seeing it too, and the count agrees
  with what the list returns.

- A task can be taken out of a discussion's plan. It could be added, and then
  only moved between "active" and "later" — never removed. A room that runs for
  weeks accumulates work belonging to the next release, and reading its plan
  meant reading past all of it. `task_unlink_discussion` is the reverse of the
  tool that adds one; the task, its history and its other discussions are kept.
  It fits under the MCP surface ceiling rather than over it: the four heaviest
  descriptions it pushed past the line were tightened by nearly what it costs,
  and the ceiling moved by six bytes to admit it, then came back down as the
  surface was trimmed further.

- Kronn stopped telling agents to run linters the project does not have. A
  `composer.json` was enough to write `Lint: phpcs` into all eight generated
  instruction files, but phpcs is an optional Composer package, absent from
  most PHP projects — so every agent read a command that could not run, and
  the contradiction propagated eight files at a time. It is now declared only
  when something proves it: the vendored binary, a `require-dev` entry, or a
  ruleset. Ruff had the same flaw, since it does not ship with Python either,
  and a `lint` script was chained onto `tsc --noEmit` whether or not
  `package.json` defined one — which made the whole command fail where it did
  not. Linters that come with their toolchain, clippy and `go vet`, are still
  assumed from the language.

- Codex and OpenCode list their models again. Both had moved to shapes the
  catalogue reader did not know — Codex now describes each reasoning effort as
  an object instead of a bare name, and OpenCode spells its session options
  `currentValue` and `options[].value`. Neither is standardized, and a
  catalogue left in error refuses every turn for that agent, so both readers
  now accept the old and the new spelling. Codex also supplies a display name
  of its own ("GPT-5.6-Sol"), which beats showing the bare id.
- A message with no one mentioned now says where it goes, and reaches it. In a
  room whose native agent is switched off, an ordinary turn used to resolve to
  no destination at all — the native responder disabled, no peer named — so it
  reached nobody and the writer was told nothing. It now goes to the sessions
  joined to that room, which is what switching the agent off already promised.
  The header names that destination, resolved by the router itself rather than
  guessed from the discussion's configured agent, because that setting survives
  being switched off and announced a reader who received nothing. When there is
  genuinely no one, it says so.
- An agent reached over ACP — OpenCode and the other native ACP runtimes — now
  receives Kronn's own MCP bridge, so it can answer in the room it was invited
  to instead of joining it mute. Only the command travels over the protocol:
  the bridge reads its credentials from the environment it inherits from the
  process Kronn spawned, so none is ever serialized into an ACP payload.
- A generation asking for a source image on a provider that takes none is
  refused at submission, naming what is missing, instead of queueing a job that
  retries the same refusal until its deadline expires.
- A provider failure no longer ends a turn in complete silence. When the API
  is overloaded or a spend limit is hit, Claude Code does not report a
  structured failure — it writes an assistant message of its own, which no
  streaming delta precedes. The stream reader skipped every assistant message,
  rightly so for ordinary ones (they repeat what was already streamed, and
  keeping them would print each reply twice), and in doing so discarded the
  only account of the failure. The turn ended with no visible explanation.
  Errors the CLI writes itself are now read — and only
  those, identified by two independent markers so a build that stops setting
  one still surfaces them.

- An action whose target was deleted can no longer be launched. Preflight runs
  when the proposal is ingested, but the click can come much later — a
  transcript, and a published page, outlive the Quick Exec they name. Nothing
  checked again at launch, so the click was accepted for something that no
  longer existed. The action now says the target is gone instead. The check
  lives in the launch engine both surfaces share, so the guarantee cannot hold
  in a discussion and lapse on a page.

- A prompt's version history no longer outlives the prompt it belongs to.
- A clip recorded as `text/plain` still plays as a clip.
- A Quick Prompt batch item no longer carries a prompt of its own. The field
  was in the contract and nothing ever read it: each run takes the Quick
  Prompt's saved template and fills it from the item's variables. Removing it
  from the contract makes that explicit — a client still sending the field is
  ignored rather than refused, since the request shape accepts unknown keys.
- The agent bootstrap (`docs/AGENTS.md`) is back under its context ceiling
  without the ceiling moving. Verbose task-router rows and pointer-only
  sections were reduced. The router now routes and stops explaining — every
  detail it dropped already lives at the destination it points to — and the sections
  that only carried a pointer became rows of that same table. The inventory
  of root redirector files moved to `docs/repo-map.md`, where repository
  structure is documented.

- Two CLI sessions of the same provider joined to one room — two Claude Codes,
  say — now both appear among the participants, and each stays mentionable by
  its own alias. A session that was working rather than listening read as
  Offline, and the rule that hides the stale row left behind by a reconnecting
  CLI could not tell that row from a live peer: it hid whichever session was
  busy, so one Claude could not see or address the other. A row is now hidden
  only when it is Offline and nobody has heard from it for a while; a working
  session touches `last_seen` on every append and every wait, so it stays.

- Sending a message in a room with joined CLI agents, in a human-only
  discussion, re-sending a duplicate, or revising a message no longer raises
  "SSE stream closed before a terminal event" on every turn. The frontend had
  learned on 1 September to read a stream that closes without a terminal event
  as an interruption — which is what protects a half-written reply across a
  backend restart — while five backend paths still ended their stream on
  purpose without saying so. Those paths now close with an explicit `complete`,
  so the interruption rule stays true and stops firing on finished turns.

- Listing a workflow's runs no longer carries every step's full output just to
  render its name and status. Outputs are blanked inside SQLite on the listing
  paths, avoiding repeated decoding and transmission of complete results.
  `/api/workflows` likewise projects only the last-run fields it uses. Opening
  an individual run still serves its complete results.

- A discussion turn that fails on a saturated provider is retried instead of
  stopping silently. An overloaded turn could end without an explanation or
  another attempt. Saturation now retries with a growing delay,
  and the last attempt keeps the provider's own message in the room rather than
  going quiet. A hard quota is never retried — it is checked first — and `529`
  is never matched on its own, since those digits appear in ids, token counts
  and durations where a false positive would spend a real API call.

- The durable error of a failed turn no longer describes an ordinary room as a
  task worker. Every unsuccessful turn wrote the same "task-worker
  startup/completion failed … use `task_exec_reassign`" text, which sent readers
  looking for a sub-discussion that never existed and overwrote the provider's
  actual reason. Real task workers keep that guidance; an ordinary room now
  states the cause it actually hit.

- An agent that cannot start because of a NUL byte in its command line now says
  what carries it — an environment variable by name, an argument by the flag it
  follows, the program name, or the working directory — instead of repeating
  `nul byte found in provided data` on repeated attempts. The failure is settled
  before the process runs, so it is now a hard preflight failure, surfaced in
  the discussion. Values are never logged, only their carrier.

- The stream now says when a tool STARTS, not only when it finishes. During a
  long-running Bash call, the interface previously sat on a
  frozen placeholder while Kronn already knew which tool was running.

- A Page's inline Kronn action CTAs (`data-kronn-action`) now work from the
  standalone tab and every mosaic tile, not only the embedded viewer: clicking
  one opened only a same-origin link relay with no action handler, so the
  click was silently intercepted and lost. The three surfaces now share one
  `useLivePageActions` hook and the native `LivePageActionCard`, loading and
  validating each Page's own action list, failing closed on a removed
  `action_ref`, and keeping every mosaic tile's action state fully isolated
  from its siblings. A terminal action's "open discussion" jump opens a fresh
  same-origin tab since these surfaces have no Dashboard shell to navigate
  within.

- OpenCode no longer gets locked out of a discussion just because
  `~/.local/share/opencode/auth.json` is missing, empty, or unreadable.
  OpenCode also accepts environment credentials, its own provider config, and
  local or no-auth providers Kronn cannot see from that one file, so the
  absence of a confirmed auth signal now reports "unknown, assume runnable"
  instead of a hard "not ready" that blocked dispatch outright.

- The image/video model pickers for an HTTP connection (Settings > Agents >
  External API) no longer go silently empty for a provider whose catalog
  carries no modality metadata, as with NVIDIA's `/v1/models`: every one of
  its entries used to be treated as chat-only, hiding its real image/video
  models behind a filter that could never match. The picker now reads
  catalog evidence and renders one of three states — known (strict filter,
  unchanged for OpenRouter), unknown (the full catalog behind an explicit
  warning, search and free-text entry preserved), or unsupported (the
  connection proves it has no compatible model). A saved selection is never
  cleared by a refresh or a re-test, whatever the state.

- A task execution parked on a CLI worker's control offer — waiting for the
  exact target session to accept — can now be redirected to another worker.
  It used to refuse outright with "not a resumable worker state", stranding
  real work behind a CLI that never showed up. The same execution, checkout,
  history, attempts and review budget carry over untouched; the stale offer
  is cancelled in the same move, so the original CLI can no longer accept it
  late. Every other blocked reason — a session already committed elsewhere,
  or a protected-merge checkpoint — still refuses reassignment and requires
  a human decision, unchanged.

- An ACP agent that fails to start no longer leaves its process running. Nine
  early returns ended the session without stopping the host it had just
  spawned; `shutdown` killed without reaping, so the entry stayed in the
  process table; and the task draining the agent's stdout owned nothing — a
  dropped join handle detaches instead of cancelling, which left the drain
  alive after its process was gone. A start failure now terminates the host on
  every path while preserving the error that caused it, the process is killed
  and reaped, and the drain is joined under a bound: a panic still surfaces as
  a panic, and only the cancellation Kronn asked for is treated as ordinary.
  Proven against a real subprocess observed over a socket, with no PID polling
  and no sleeps.

- An identity Kronn does not recognize is refused instead of quietly becoming
  a Custom agent. Two database readers turned any unknown `agent_type` into
  `Custom`, and an unknown connection preset took the same road through
  `Other`, so corrupt data was routed as a working agent instead of being
  reported — on every read path that resolves message targets, session rows,
  the peer import and the model catalogue. Those readers now fail closed, the
  way the orchestration reader already did. Explicitly stored `Custom` and
  `Other` keep their established routing, and the error deliberately omits the
  offending value rather than echoing corrupt data back. The rule is written
  down in `docs/decisions.md`, where the next reader will look for it.

- A multi-agent debate can no longer reach a provider without the model check
  every other launch path applies. Orchestration called the runner directly for
  the summary, each participant round and the synthesis, so a model the
  catalogue positively marks as incompatible for that connection — an
  image/video-only one aimed at a text launch — went out anyway. Workflow Agent
  steps ran the check, but the call did not name the connection the step would
  actually use: the step could declare one and the check would still judge the
  agent's own catalogue, clearing a model that target refuses and refusing one
  it serves. A step now resolves its named connection once, fails closed when
  that connection is missing or carries a blank endpoint, and every dispatch
  it makes — normal, repair, escalation, author and reviewer — checks its own effective model
  against that target's catalogue before sending. A reviewer belonging to a
  different agent no longer inherits the author's connection, while a reviewer
  the step declares as sharing it still does. A refusal surfaces on the stream
  as an error instead of silence. And a debate held entirely between HTTP
  connections stops sweeping the machine for local CLI agents it will never
  launch.

- A delegated worker hears its own room again once its task is done. The server
  already moved the session back to the discussion that delegated the work, but
  the agent's bridge kept listening to the closed child room — and refused to
  switch on its own, rightly, since a bridge that changes rooms unprompted is
  worse than one that stops. It can now recover that single hop, and only that
  one: the server proves the exact terminal execution, that this session was
  its worker, and that the orchestrator wrote both return traces, before it
  hands the session back. A bridge deliberately bound to a third room is still
  refused, and a quiet wait no longer reports calm from a room the session has
  left — it follows the return and keeps listening where the work is.

- OpenCode gets a runnable Linux copy on a macOS host, like the agents it sits
  next to. Its Darwin binary cannot exec inside the Linux container, so Kronn
  skips it — but nothing installed a Linux one in its place, and the agent
  quietly fell back to the npx runtime, which re-pays a Node cold start on
  every session. It is now mirrored at container start like Claude, Codex,
  Gemini and Copilot: only when the user actually has it on their Mac, never
  reinstalled when a container copy already exists, and a missing or failing
  npm degrades with a diagnostic instead of stopping the container. The boot
  mirror also gained its first tests — the mechanism had produced two silent
  detection bugs before this one, and a parity check now names any agent left
  skipped without a replacement.

## [0.12.0] - 2026-08-30

### Added

- Settings now manages any number of named OpenAI-compatible connections in
  one External API zone. LiteLLM, NVIDIA and OpenRouter have dedicated presets,
  while `Other` accepts another compatible endpoint; each connection has its
  own discussion mention alias, credential and Economy / Default / Reasoning
  model mapping. Existing LiteLLM and NVIDIA settings migrate into named
  connections.

- Project details include a Docker tab with Compose service status, bounded
  project and service lifecycle controls, published ports and hosts, host-file
  diagnostics, one-click URLs and recent logs. Project cards expose a running
  badge and a matching collection filter.

- Live Pages selected together can open in a standalone mosaic. Two- and
  three-Page layouts offer explicit arrangements, while larger selections use
  a responsive grid without merging the Pages' sandboxed runtimes.

- Full audits now finish with a deterministic documentation-optimization gate
  that measures the context loaded by each detected agent integration and blocks
  validation when mandatory documentation is oversized, broken or ambiguous.

- Delegated task details expose durable native progress phases, reliable signal
  timestamps and honest telemetry availability instead of inferring activity
  from an attached browser stream.

- Ollama model downloads expose streamed pull progress in Settings and can be
  cancelled while the exact pull is still running, with explicit success and
  failure outcomes instead of one opaque request.

### Changed

- Projects, Discussions, Planning, Automation, Pages and Plugins now share the
  same collection sidebar structure: compact header actions, search, separate
  filter and sort controls, Favorites / Recent / All groupings, row actions,
  keyboard navigation, responsive collapse behavior and shortcut footer.

- Project details separate Audit, Docs and Code into direct full-height tabs.
  Audit launch uses the shared agent selector and sixteen-step full-audit
  briefing, documentation health is explained in plain language, and telemetry
  coverage moved from project cards to Settings.

- External API connection cards use one compact visual hierarchy for endpoint,
  credential state and tier mappings, with inline create, edit, test and delete
  actions. Model mappings stay locked until the current endpoint and credential
  pass a connection test.

- Agent and project pickers use the same searchable, keyboard-accessible
  selector across discussions, Quick Prompts, Quick APIs, workflows and audit
  launch. Quick Prompt comparison has one unambiguous launch action, labels
  named external providers and lets users copy run identifiers.

- Compatible frontend, backend and desktop dependencies were refreshed for the
  release. The unused `backoff` dependency and its unmaintained `instant`
  transitive dependency were removed; the remaining allowed Rust maintenance
  advisory is inherited from the PDF extraction stack. The release-time CLI
  freshness registry was also refreshed against each vendor's stable channel.

- The repository-wide duplicated-line ceiling is ratcheted from 4% to 3%
  against a measured 2.62% candidate baseline, preventing gradual copy-paste
  growth as the codebase expands.

- Backend coverage floors are ratcheted to 83% for lines, functions and
  regions, with the security-sensitive key-management module floors tightened
  to their demonstrated 90–99% range.

### Fixed

- Delegated-task worktrees release shared edit locks deterministically, retain
  commit authority through bounded recovery and report native provider progress
  without presenting missing telemetry as a stalled or free session.

- The long-lived `kronn-internal` MCP bridge can reload when its loaded source
  changes through a versioned, owner-only and size/schema-bounded handoff,
  without trusting a mutable replacement artifact between verification and
  execution.

- External connection tests invalidate stale model selections, bound concurrent
  probes and verify an entered credential with an authenticated minimal request
  instead of trusting a public model catalogue. Migrated NVIDIA connections
  retain their executable default endpoint. OpenRouter uses a non-billable key
  validation endpoint, preserves the full key prefix and upgrades already
  receipted databases without violating foreign keys.

- Re-running a Quick Prompt comparison preserves each target's provider and
  reasoning tier instead of collapsing every result onto one agent, while
  resolving the model currently assigned to that tier.

- Audit/template installation now creates the shared `AGENTS.md` entry point
  unconditionally but emits Claude, Gemini, Cursor, Windsurf, Cline, Copilot,
  Kiro and Vibe instruction adapters only when the target repository already
  declares that integration or the user explicitly launches it for bootstrap
  or audit. Generated adapters are rendered without raw placeholders or
  example commands, and a bounded upgrade repairs only recognizable
  Kronn-managed template ranges while preserving user content.
  Localized briefing prompts now consistently reference the canonical `docs/`
  tree instead of the retired `ai/` path.

## [0.11.0] - 2026-08-22

### Added

- Planning tasks can now be delegated through a durable orchestration lifecycle:
  one selected worker receives a child discussion and isolated managed worktree,
  while the parent discussion follows progress, reviews typed delivery evidence,
  requests bounded changes, reassigns on provider failure and integrates only
  through validated fast-forward with target-SHA and backup-ref guards. See the
  [operator guide](docs/guides/task-orchestration.md).

- Quick Prompt comparisons now include reorderable result columns, model,
  duration and token metrics, independent human and blind AI quality ratings,
  rankings over weighted/AI/human quality, time or tokens, and a reasoning-agent
  path that opens a contextual discussion to improve the source prompt.

- Ollama, LiteLLM and NVIDIA HTTP agents can use Kronn's native tool catalogue,
  preserve honest partial evidence when a tool/context limit is reached and act
  as lower-cost or local fallbacks when hosted CLI providers are unavailable.

- Kronn can now tell you which of a plugin's endpoints keep failing. A plugin
  whose endpoints fail repeatedly carries a "spec to check" badge on its card,
  naming the endpoint and the status behind it. It reads the call log Kronn
  already keeps (`GET /api/api-call-logs/drift`), and separates an endpoint that
  has never answered — a spec that was wrong from the start — from one that also
  succeeds, where the endpoint exists and the call is malformed. The two need
  different fixes, so they read differently. The badge stays out of the way until
  failures accumulate: an alarm raised on healthy plugins is one nobody reads.

### Changed

- The Custom API builder must verify an endpoint before declaring it. It used to
  read the documentation and write down what that implied; documentation goes
  stale, and the resulting spec sent agents chasing endpoints that answer 404 or
  parameters the API ignores. It now tests each endpoint with a real call when it
  can, marks anything unverified as such instead of asserting it, and records the
  response shape and the parameter names that actually work.

### Fixed

- The orchestration bridge no longer makes every principal session pay for the
  full Ollama worker methodology and duplicated scope schemas in its MCP
  catalogue. Selection-time contracts stay visible; exact transport, bounded
  scope, validation and fallback examples now load through `tool_manual` only
  when a principal delegates. This restores the ratcheted catalogue budget while
  keeping spawned local workers on their dedicated two-tool surface.

- The `kronn-internal` bridge now fingerprints the script it actually loaded and
  refuses orchestration mutations whose optional security fields could otherwise
  disappear through a stale MCP schema. After upgrading to 0.11.0, reconnect
  every already-running `kronn-internal` MCP process once and verify
  `bridge_info` reports `stale: false`; a pre-0.11.0 bridge cannot protect the
  transition that made this guard available. Recovery and completion reads stay
  available while a bridge is stale, so an existing execution can be inspected,
  cancelled, reviewed or delivered without replaying its launch.

- Spawned host task workers no longer need write access to a linked worktree's
  shared Git objects or refs. Codex and Claude remain confined to the managed
  worktree and commit through an execution-bound Kronn tool before delivery.
  Git commit endpoints now also treat their explicit file list as authoritative:
  unrelated paths already staged in the index are left staged and cannot be
  included accidentally.

- Native `kronn start` no longer leaves the UI and API offline while another
  Cargo command owns the repository's shared build lock. The supervisor serves
  the last successfully-built backend during the wait and only swaps it when
  the completed build actually produced a different binary.

- API calls from General discussions now execute configurations explicitly
  enabled for General instead of advertising them through `mcp_list` and then
  rejecting them for having no project. The shared API executor also rejects
  unknown or missing path parameters before the network call and names the
  exact parameters expected, replacing opaque vendor 404s with an actionable
  broker error.

- Plugin configurations that are global to nothing, available to no general
  discussion, and linked to no project no longer look healthy while remaining
  invisible to every agent. The Plugins page flags the orphan scope, offers a
  one-click repair through General discussions, and prevents the UI from
  removing a configuration's last remaining scope.

- Live Pages workflow Sync now distinguishes its three outcomes at the action
  itself: a spinner while running, a green check on success, and a red cross
  with the returned error message on failure. A successful run no longer looks
  like a failed validation.

- The discussion plan's compact “+N more in progress” and “+N more ready”
  indicators are now controls: they reveal the remaining tasks in rank order
  and can collapse the list again. Their state resets when switching
  discussions.

- A tool result that had to be trimmed no longer lets an agent report a cut list
  as a whole one. Trimming a document loses text and it shows; trimming a
  collection changes its meaning — one entry out of forty-three reads as "there
  is one", which an agent then states as fact. Kronn now keeps every entry as a
  compact identifier record when that fits; otherwise it emits valid JSON for
  the retained prefix, says exactly how many items it kept out of the total, and
  warns that the count is not final. The Fastly service endpoint also tells
  agents to project `id`, `name`, and `version` instead of loading every
  service's full version history.

- A discussion whose agent is actually working now shows as working, even when
  this browser never opened its stream — a run started from the API, from
  another tab, or before a reload used to sit under the queued hourglass
  alongside the ones genuinely waiting. The sidebar reads the dispatch's real
  status instead of relying on a live-stream flag it may never have received.

- The SpeedCurve plugin describes its API as it actually behaves. Its spec named
  `site` and `since`/`until` where the API wants `site_id` and
  `start_timestamp`/`end_timestamp` — and an unknown filter is accepted and
  silently ignored, so agents analysed another site's data believing they had
  filtered. Four LUX endpoints that answer 404 were removed, pagination is
  documented, and the guidance no longer points at them.

- A model whose tool budget is spent is now made to answer rather than asked to.
  Refusing the call left the declarations in place, so it simply asked again —
  eleven more times, until the round cap. The declarations are withdrawn once a
  whole turn has been refused, which is what the "you used tools but wrote
  nothing" retry already did.
- The workflow detail pane no longer shows a second scrollbar inside the page's
  own. The panes declared `overflow-y: auto` with `overscroll-behavior: contain`
  while having nothing to scroll, which swallowed the wheel; the surrounding
  viewer is the single scroller again.

- A model circling the same tool is stopped after twelve calls to it, instead of
  running until the round cap. The existing guard only caught a call repeated
  argument for argument, so varying one parameter each time slipped past it —
  observed as 47 `api_call`s over 47 minutes, ending with nothing. Kronn now
  refuses the thirteenth and tells the model to answer from what it already has.
- Tool traces name the route an API call took — which plugin, which endpoint,
  which method — instead of a bare `api_call() → ok`. Query strings and bodies
  are still never shown: the route identifies a call, the values are the part
  worth protecting.

- A short question to a local agent no longer dies on its first tool call. The
  context window was sized from the prompt alone, so a one-line question got a
  near-floor window that the first tool result blew past — and since Ollama fixes
  that window when it loads the model, raising it afterwards bought nothing. A
  turn that declares tools now asks for the full ceiling up front, and oversized
  results are trimmed against the window actually granted rather than the one
  that was theoretically available.

- An agent working through tool calls no longer looks dead. A batch progress
  tick was clearing the per-discussion "running" state, which unmounted the
  streaming bubble mid-run — taking the live tool traces and the elapsed counter
  with it — and flipped the sidebar card back to the queued hourglass while the
  job was still running. A progress tick means the batch advanced, not that this
  discussion finished.
- The workflow detail pane scrolls with the wheel again. Its container had an
  automatic height, so the pane grew with its content instead of overflowing:
  nothing scrolled inside it and reaching the bottom meant dragging the page
  scrollbar.

### Changed

- An agent exploring a repository is no longer cut off after eight tool rounds.
  That ceiling was written for an agent calling one API — "list, then call, then
  maybe retry once" — and never revisited when HTTP agents gained file and git
  tools: finding files costs two or three rounds before the first read, so a
  triage that was genuinely working died with its report unwritten. The
  configured execution duration is now the real limit; the round cap remains as
  the anti-runaway backstop underneath it.
- Tool traces name what they did: `find_files({"pattern": "..."})` rather than
  `find_files()`. Only the workspace tools, whose arguments are paths and globs
  in your own repo — `api_call` and friends stay name-only, since their
  arguments can carry secrets. Eight identical-looking `find_files() → ok` lines
  said nothing about what was actually searched.

- A batch item now gets the execution ceiling the operator configured, instead
  of a fixed twenty minutes. A batch item is one agent run, so "maximum agent
  execution duration" applies to it too — a local model legitimately spending
  many tool rounds was being cut off well before that setting. It remains a
  guard, not a switch: the value stays clamped to 1–120 minutes.
- A run stopped by that ceiling no longer claims the user interrupted it. The
  cancel signal carries no reason, so the message states what happened and names
  both causes rather than asserting one it cannot know.

### Added

- Each agent now carries its own concurrency limit, set on its card in Settings.
  A local agent is capped because the machine is the limit — Ollama defaults to
  1, since it serves a single inference slot and a second run only queues and
  discards the KV cache the first one warmed; a CLI agent defaults to 5. Remote
  providers stay unlimited: LiteLLM and NVIDIA are endpoints someone else
  scales, and a cap there is about spend, not this machine. Admission is atomic,
  so a job whose agent is at its limit stays queued and no request is sent.

### Fixed

- An Ollama agent that read a large file or diff no longer fails with a bare
  "API server error". The context window was sized once from the system context
  and the user prompt, then never re-sized as the tool loop appended results, so
  Ollama truncated the history until the user turn itself was gone and rejected
  the request. The window is now re-sized from the messages actually being sent,
  and the truncation failure reports what happened instead of pointing at tool
  calling. A single result too big for the window at its widest is trimmed rather
  than dropped, and says how many bytes went missing so the model does not reason
  on a silent truncation.

- Local Ollama steps no longer pay for reasoning tokens they discard. Kronn sent
  qwen3 models the `/no_think` control token, which recent Ollama runtimes have
  made nearly inert; the request now also carries `think:false`, which they do
  honor. On a classification prompt the generated-token count drops from 240 to
  2 (`qwen3:8b`), 226 to 1 (`qwen3.6`) and 82 to 1 (`qwen3.8`) for the same
  answer. The flag is only ever sent to turn reasoning off, so a model Kronn
  makes no claim about keeps its own default.
- The agent freshness pill works again. Every latest-known-version constant had
  fallen behind — Ollama was pinned to 0.4.7 against a current 0.32.14 — so no
  agent was ever reported as out of date.

## [0.10.0] - 2026-08-14

Kronn can now turn scheduled API collection into a readable, continuously
updated HTML report without sending mechanical data work through an agent.

### Added

- **Live Pages** provide versioned HTML reports backed by named JSON datasets.
  Pages render in a credential-free sandboxed iframe, retain data and HTML
  history independently, and can be linked to workflows or discussions. MCP
  agents may also create standalone Pages without first joining a Discussion;
  the current or an explicit Discussion remains an optional provenance link.
- The Pages library reuses the Discussion navigation model with search,
  favorites, multi-selection, archive and explicit deletion. Its navigation
  entry appears only after the capability has been activated. Each Page also
  exposes a compact header dropdown for its three latest successful workflow
  refreshes, with publication time, data revision and dataset-level `modified`
  / `unchanged` deltas, per-dataset retained JSON size, and direct navigation
  to the exact originating run. A linked workflow can also be relaunched from
  this dropdown without leaving the Page. The HTML studio adds line numbers, syntax
  highlighting, revision history, side-by-side comparison and restore-to-draft.
- Three deterministic workflow steps cover the complete data path:
  `CollectApiData` runs saved Quick APIs and saved shell-free, allowlisted CLI
  collectors concurrently under stable aliases, `TransformData` selects and aggregates typed JSON with bounded
  JSONPath recipes, and `PublishPageData` atomically updates one or more Page
  datasets. All three consume zero model tokens.
- **Quick Execs** are now reusable Automation resources with create/edit/test,
  project binding, declared variables, safe literal argv, bounded execution and
  JSON/CSV/text/lines normalization. Agents receive symmetric `qe_list`,
  `qe_create_draft`, `qe_update` and `qe_run` MCP tools, and Workflow Architect
  composes them through `CollectApiData.sources[].quick_exec_id`.
- Workflow authors can test a complete collection, reuse the previous step's
  real sample, map fields from an interactive JSON tree, preview the transformed
  result, and add a Transform or Page step directly from the collector.
- Page headers export a browser-rendered capture of the materialized report
  (runtime dataset content, authored CSS, SVG and canvas charts) to PDF or
  fixed-layout DOCX, preserving CSS that the document sidecar cannot interpret. Dataset totals
  open an inline viewer with a dataset selector, tabular preview, retained size,
  and CSV/JSON export; the refresh dropdown remains a second entry point.
- Workflow export bundle v3 now carries and remaps referenced Quick Prompts,
  Quick APIs, Quick Execs, Page templates/contracts and transitive sub-workflows. Credentials
  and retained Page observations remain local by design.
- Quick APIs and workflow API steps support vendor-neutral, run-anchored time
  expressions with signed offsets, IANA timezones, minute/hour/day flooring and
  RFC 3339, local ISO, date or Unix formats. Parallel collectors and resumed
  runs reuse one durable timestamp, so rolling cron windows cannot split across
  an hour boundary.
- The Kronn MCP and Workflow Architect expose Page discovery/authoring and the
  full data-pipeline schema, allowing an agent to create standalone or
  mock-backed Pages and then wire them to real workflow data.
- **Continual Learning** ships as an explicit, default-off beta. Once enabled,
  agents may propose durable facts, preferences or pitfalls through a typed MCP
  tool, but evidence checks and a human decision are required before Kronn
  writes to the dedicated user or project learning document. Pending candidates
  remain visible from a global badge and stale evidence is rechecked on a
  bounded background sweep.
- Every Discussion header now opens a searchable **Assets** inventory for all
  shared or agent-generated files in that room. Images keep the in-app
  carousel, filters separate images/files/pending uploads, large histories load
  forty cards at a time, disk-backed files can be downloaded, and each attached
  asset links back to its source message. The Assets and modified-files header
  actions stay hidden while their respective counts are zero.

### Changed

- Quick Prompt Compare now selects explicit agent + model-tier targets with
  the same picker used across Kronn, including comparisons of two tiers of the
  same agent. A launch opens a dedicated in-app comparison workspace with rich
  Markdown columns, live run states and links to each durable child discussion;
  any existing batch can reopen the workspace from its actions menu.
- The public-site screenshot gallery now opens in an accessible in-page
  carousel with keyboard navigation while preserving modified-click new-tab
  behavior. Its reproducible demo seed includes public-safe repository content
  plus an Automation showcase and isolates MCP sync from the real user home.
- The Automation library now follows the same sidebar + detail interaction as
  Discussions and Pages. Workflows, Quick APIs, Quick Prompts and Quick Execs
  share one ordered, searchable, project-filterable navigation surface instead
  of four unrelated tab layouts. Selecting a Quick API, Prompt or Exec opens its
  editor immediately in the detail pane; launch, compare, batch, history, ID,
  export and delete controls remain available in a compact command header. Long
  Quick Exec invocations stay on one ellipsized, inspectable line so AWS queries
  and structured arguments cannot make that header consume the viewport. The
  library labels them as `Quick Execs (CLI)` and their Test action now uses the
  same primary CTA treatment as Quick Prompt launches. The guided tour now
  introduces the unified library, follows the sidebar order and includes Quick
  Execs instead of describing the former tab layout.
- The primary navigation now follows the product flow: Projects, Discussions,
  Planning, Automation, Pages, Plugins, then Config. Pages therefore sits next
  to the workflows that publish it, while infrastructure remains grouped last.
- `CollectApiData` now surfaces a failed Quick Exec's stderr in its summary,
  gives expired AWS SSO sessions an actionable `aws sso login --profile …`
  diagnostic, and fails an entirely empty collection even when every source is
  optional. Optional failures remain `PARTIAL` only when another source
  actually produced data.
- Page destinations are shared resources rather than workflow-owned children:
  several workflows can publish different datasets to the same Page, while
  both Workflow and Discussion links remain visible from the Page library.
- Workflow previews now label data steps with their human-readable type and
  useful source/field counts. A `PublishPageData` preview links directly to its
  target Page.
- Disabling Continual Learning stops capture and removes its injected project
  pointer without deleting previously validated learnings; existing pending
  candidates can still be reviewed so the queue can be drained safely.

### Fixed

- Discussion runs now distinguish the configurable inactivity watchdog from a
  separately configurable absolute execution duration (1–120 minutes). The
  former hidden 30-minute constant no longer terminates healthy, actively
  streaming agents after operators explicitly allow longer runs.
- Joined CLI agents can publish local images and files with `disc_append`.
  Kronn uploads them through the authenticated context-file path, pins only
  those files to the exact message, and refreshes the open discussion live.
  Clicking a thumbnail opens an in-app gallery with previous/next navigation,
  keyboard controls, an image counter, and an explicit new-tab action.
- Historical message attachments no longer consume the 20-file composer
  staging limit, returning to an already-open Discussion refreshes a stale
  attachment cache, and a failed multi-file MCP append compensates every upload
  from that batch instead of leaving hidden pending files behind.
- Time-series retention preserves append order when several points share the
  same observation timestamp instead of using random UUID order as a tie-breaker.
- Quick API POST bodies are sent as their typed JSON value instead of being
  serialized twice. Manual Quick API calls and workflow `ApiCall` steps now use
  the same body contract, including audit-log attribution.
- Global Quick APIs can be tested from a collector even when the workflow has
  no project, while project-scoped APIs still fail closed without their project.
- Transform previews now preserve the selected JSONPath result instead of
  presenting a misleading nested projection.

## [0.9.7] - 2026-08-13

This release is a reliability sweep across discussions, workflows, project
audits, plugins and desktop packaging. GitHub Copilot CLI issue #150 remains in
the backlog because that provider is no longer available in the test
environment; it is not presented as fixed.

### Added

- LiteLLM and Ollama Agent workflow steps can use a bounded set of Kronn-native
  tools for configured APIs, Quick APIs and read-only Planning. Tool execution
  stays project-scoped, secrets remain server-side and run details retain only
  the tool name and outcome—not arguments or credentials. A completed HTTP
  Agent step with no recorded call says so explicitly and points operators to
  a tool-capable model or deterministic `ApiCall` step when external data was
  expected.
- Plugin imports now end with an explicit assignment table. Every imported
  configuration starts with **Global** selected for convenience, but Kronn
  applies that scope only after confirmation; operators can instead select one
  or more projects.
- Context Audit snapshots make documentation drift visible on project cards,
  and existing documentation can be explicitly attested without pretending an
  AI audit ran.
- Desktop CI now smoke-tests PDF and DOCX generation before Tauri packaging,
  preserves platform diagnostics and requires non-empty Windows, macOS Intel,
  macOS ARM and Linux installers before a release can proceed.

### Changed

- All discussion agents now receive the same compact rich-output contract.
  Native and CLI agents can intentionally produce Mermaid diagrams, sandboxed
  HTML previews with PDF/DOCX actions, or CSV/XLSX/PPTX export cards without
  relying on the document-generation skill having been auto-selected. Mermaid
  diagrams now expose shared 50–250% zoom controls in inline and fullscreen
  views, with scrollable overflow for dense graphs.
- HTTP discussion agents are told that configured REST APIs are Kronn-native
  tools, not MCP servers, and are directed through API/Quick API discovery
  before inventing an unavailable vendor integration.
- Plugin cards expose registry/configuration drift and retired registry entries
  instead of silently rewriting encrypted configuration. Microsoft Graph's
  Docker CLI-token path again uses the authenticated Azure CLI when available.
- Workflow documentation now describes the exact, limited overlap with OpenAI
  Symphony: four workspace-hook names are shared, but Kronn does not import
  `WORKFLOW.md` and does not implement Liquid templates.
- Serious/critical axe findings on the five main pages now have a zero baseline;
  future browser failures attach the precise violation targets as diagnostics.

### Fixed

- Native discussion-agent startup failures are no longer left as silent,
  indefinitely pending targets. Catalogue/model errors and temporary provider
  outages now share one compact diagnostic card; the latter can retry only the
  failed agent against the original user turn without replaying successful
  sibling agents. Legacy structured LiteLLM 404 messages remain readable.
- Resuming a CLI session can no longer rotate credentials into a different
  discussion. Peer traffic receipts are cursor-based and content-free, so an
  agent can detect unseen work without rereading the transcript.
- Shared and inherited workflow worktrees retain durable ownership while child
  jobs need them. Restart reconciliation cancels stale workflow children,
  refuses unsafe fire-and-forget fan-out and purges only managed terminal
  worktrees.
- Unknown workflow template variables, malformed filters and unclosed
  placeholders fail before a step performs an API call, command, notification,
  gate or agent invocation.
- Project audit badges distinguish installed templates, bootstrap evidence,
  completed audits, human attestations and validation without allowing legacy
  backfill markers to overwrite a newer state.

## [0.9.6] - 2026-08-12

Kronn's own token cost, measured and then bounded. Every figure below is a byte
count from this machine; token counts are estimates and gate nothing.

Full release documentation, including what each measurement does NOT prove and the
rollback matrix: `docs/operations/token-economy-0.9.6.md`.

### Added

- Workflow step details now open as a compact inspector with a familiar
  Preview/Edit switch. Preview remains the default; Edit embeds the canonical
  step editor in place, keeps long forms scrollable, saves without walking the
  whole wizard, and preserves Cancel as a no-write action. A selected late step
  in a long workflow opens directly without rendering every sibling editor.
- `BatchQuickPrompt` receipts expose each child's queued, claimed,
  agent-started and settled timestamps, plus monotonic active time, calendar
  wall time and estimated machine suspension. The 10/15-minute objectives are
  explicit; a 20-minute active-time overrun fails with
  `LATENCY_BUDGET_EXCEEDED` and transactionally cancels/settles every child so
  no orphan agent can continue spending tokens.
- Planning dependencies can now be removed explicitly from the Planning UI,
  the REST API and the `kronn-internal` MCP through the narrow,
  retry-safe `task_remove_blocker` operation. It removes only the selected
  dependency edge, preserves task status and blocked reason, and records the
  acting agent when a relation actually changes.
- **Quick Exec** — runs a deterministic command (tests, typecheck, lint, PR and CI
  collection) and returns a bounded summary instead of a full log, with the streams
  kept as an artifact on disk. No shell, ever: an allowlist of binaries by bare
  name, a denylist consulted first so a shell added later is still refused, a
  literal argv, a cwd that must canonicalise inside a declared root, and an explicit
  stdin. `Passed` means exit 0 and nothing else — a timeout, a cancellation, a
  signal death and a binary that never spawned are four distinct states and none is
  a pass. A truncated stream says so on the summary's first line.
- **Review ledger** — a finding is keyed to a CAUSE, not to a comment, so five
  comments about one unwrapped error are one finding with five symptoms. The ledger
  is pinned to a head SHA, so a re-review replays only what the diff touched. A
  re-review of the two reference discussions costs 564 B per pass at the measured
  p90, against 40.9 MB for a cold pass over the whole thread.
- **Deterministic PR collection** — six templates fetch metadata, changed files,
  both comment streams, checks and reactions with no agent pass, leaving the payload
  in an artifact rather than in a context.
- **Context Architecture Audit** (`GET /api/projects/{id}/context-audit`) — what
  each of nine agent conventions actually loads in any monitored project, with
  sizes, duplication, dead references and redirect cycles. It proposes a tier split
  and never writes: a Critical section is never proposed for a move, however large.
- **RTK adoption state** (`GET /api/rtk/state`) — folds five RTK commands into one
  bounded panel. A source that cannot answer says why AND what to do; two currently
  cannot on this machine, and both are named rather than shown as empty.
- **Discussion token cost in the header** — two figures, never a total. A Kronn
  agent reports a cost per reply; a joined CLI reports a running total for its whole
  session, which also covers files read, tests run and work in other rooms. Adding
  them would double-count and misattribute.
- **CLI telemetry** — a joined CLI reports its own vendor counters. On one real
  session 4 308 007 075 tokens of traffic had been stored as `0`; unmeasured is now
  `NULL` and renders as "unknown", never as free.
- **Benchmarks and gates** — review-pass input (cold and warm), RTK compression
  floors with residual ranking, the instruction-file ratchet, and the MCP surface
  ratchet.
- **Planning parity for discussion agents** — CLI agents receive the exact
  discussion id on their first turn and can use it even when an MCP runtime
  binding is stale. Ollama and LiteLLM expose compact native Planning reads and
  writes executed inside Kronn, scoped to the current room and attributed to the
  triggering message. Vibe emits the existing human-gated proposal fence because
  its runtime deliberately runs without MCP.

### Changed

- `docs/AGENTS.md` went from 84 224 B to 13 471 B behind a ratchet that tightens on
  every gain and refuses growth.
- The manual "linked CLI session" form is gone. The binding is provenance — where a
  thread came from — established automatically at join and now shown read-only. The
  cross-agent memory API is untouched: it is what lets one agent pick up a
  discussion another started. Unlink survives alone, because a stale binding needs
  a human escape hatch.
- A silent room hands a waiting agent nothing to answer, asserted field by field.

### Fixed

- Databases opened by pre-rebase 0.9.6 builds now reconcile the former
  migration names with their final 113–119 identifiers before startup checks.
  Existing columns and tables are recognized instead of replaying their SQL
  and failing on a duplicate column.
- Three unbounded paths found by measuring rather than by reasoning: a debate
  context that sent 1 320 210 B to a model, `disc_load_other` returning whole
  discussions, and CLI sessions with no ceiling.
- Awareness backlogs are capped by bytes as well as by message count, with a
  starvation guard so one oversized message cannot block the queue behind it.
- Windows desktop builds use MSYS2's UCRT64 Pango runtime, matching Python.org
  CPython instead of mixing it with legacy MSVCRT DLLs. The docs exporter is
  now built and smoke-tested before the expensive Tauri compile.
- macOS applications are ad-hoc signed by Tauri before the DMG is assembled.
  CI verifies the uploaded image checksum and the strict signature of the app
  mounted from that image, preventing another internally invalid installer.
- The desktop shell no longer navigates to a dead random port or reuses an
  unverifiable CLI/dev/Docker listener. It acquires the shared data-directory
  lock before launch, renders a clear conflict or startup error in its embedded
  UI, and restarts the native process on Retry. Missing optional Docs-sidecar
  resources degrade without terminating the desktop shell. First boot now has
  a visible loading state and a realistic bounded startup window for database,
  keychain or antivirus initialization instead of failing after 15 seconds.


## [0.9.5] - 2026-08-11

### Changed

- Frontend lint debt is ratcheted down: all React dependency-array warnings are
  resolved, Oxlint is a zero-warning gate, and the stricter ESLint baseline is
  pinned in CI. TypeScript tooling and compatible Rust lockfile dependencies
  are refreshed to their current releases.
- Starting a discussion with several explicit `@aliases` now fans the same
  request out to independent agents. Kronn no longer turns that intent into an
  implicit debate or synthesis; agents collaborate only when the discussion
  setting allows it and one agent explicitly delegates to another.
- Multi-agent discussions explain their current collaboration policy before
  launch and link directly to the relevant discussion setting. Sibling replies
  receive bounded context so they can complement one another without repeating
  an unbounded transcript.
- Agent-to-agent delegation now uses an internal marker instead of interpreting
  ordinary generated `@alias` text as an instruction. The marker is removed
  before the response is displayed.

### Fixed

- Desktop releases once again reach the platform build matrix after dependency
  review. The security gate now names each failing backend, desktop or frontend
  audit explicitly and still completes the ordinary version-drift report before
  blocking a release; macOS packaging also opts into Tauri's deterministic
  headless DMG path explicitly. Desktop builds cache the active shared Cargo
  target and clear current plus legacy bundle paths before artifact upload.
- Duplicate root handoffs are ignored, while each explicitly targeted native
  agent still receives one durable dispatch and keeps its requested reasoning
  tier.
- LiteLLM responses no longer expose a leading private DeepSeek-style
  `<think>`/`<thinking>` block. Identically named tags later in the actual
  answer remain untouched.
- Open tabs recover cleanly after a backend restart or half-open network
  connection. The WebSocket client detects missing heartbeat acknowledgements,
  reconnects with bounded exponential backoff, ignores stale socket callbacks
  and resynchronizes the active discussion, sidebar and contact presence after
  reconnecting. A visible banner explains the temporary state without blocking
  draft editing.
- Backend availability is detected quickly without adding healthy-state noise.
  The global status retries every two seconds during an outage and probes
  immediately when the browser comes online or its tab becomes visible.
- A message is no longer considered sent before the backend confirms durable
  persistence. If the request fails before that receipt, Kronn removes the
  optimistic transcript row, restores the exact draft and surfaces the error.

## [0.9.4] - 2026-08-11

### Added

- LiteLLM is a first-class agent with encrypted endpoint credentials, live
  model discovery, independent Economy/Default/Reasoning assignments, cost
  estimates, retained configuration during VPN or proxy outages, and a model
  failure ledger with retry and removal actions.
- Ollama and LiteLLM can call Kronn's bounded native tools for MCP discovery,
  Quick APIs and Quick Prompts while credentials remain server-side.
- ccUsage discovery now supports native, Docker, macOS, Linux and legacy paths.
  Its redesigned panel filters by agent and model, separates detail and
  analysis tabs, compares token use and cost, and ranks the top two models in
  each category.
- Simplified Chinese joins French, English and Spanish as a fully separated,
  lazy-loaded interface locale. Interface language remains independent from
  the output-language context sent to non-CLI discussion agents.
- Workflow steps receive durable UUIDs distinct from editable aliases. Existing
  workflows are backfilled, imports get fresh identities and every relevant
  workflow surface exposes a consistent copy action.
- MCP planning tools accept an explicit discussion target, so agents can create
  plans and tasks in the intended room even when their runtime is not currently
  bound to it.

### Changed

- Settings now follow a clear product hierarchy: Identity, Agents, beta context
  features, Capabilities, Interface, Experience & projects, then System & data.
  Agent defaults, usage, cost, mention colours and reasoning tiers are grouped
  on the relevant agent cards with consistent contextual help and warnings.
- Skills, directives and agent profiles share one searchable capability view
  with filters for kind and Kronn/personal origin, preparing project-scoped
  import and export without conflating MCP servers with skills.
- Model and reasoning selection use the same compact picker in new discussions,
  chat aliases, Quick Prompts and workflow steps. Per-target tiers are persisted
  on each message and remain visible in the transcript instead of inheriting an
  unrelated agent's latest choice.
- New-discussion, chat and workflow prompt editors now share Markdown editing,
  preview tabs, syntax help, clickable examples, emoji completion and alias
  behaviour. Message editing uses the same responsive sizing conventions.
- The workflow wizard uses a larger workspace, sticky navigation, direct access
  to completed stages and individual steps, save/cancel actions from every
  stage, and clearer progressive disclosure for advanced step types.
- Multi-model sends reserve and order one response slot per requested agent, so
  a slow local model cannot make its placeholder disappear or place its answer
  under a later user message.
- Agent collaboration limits are expressed in user-facing terms, configurable
  globally and per discussion, with paid-agent safeguards and explicit
  transparency for unaffected CLI agents.
- Fastly and GitLab cards now document their current CLI authentication flows
  (`fastly auth login`, `glab auth login`) and visually separate credentials
  required by Kronn APIs from optional CLI-token backup fields.

### Fixed

- LiteLLM configuration and assigned tiers remain visible when the proxy or VPN
  is temporarily unavailable; models removed from the catalogue can be retired
  from the remembered failure list.
- GitLab repository discovery follows the authenticated `glab` flow instead of
  treating optional stored credentials as the only source of access.
- Kronn detects when Vibe workspace trust would silently reject the generated
  `.vibe/config.toml`, and reports the blocked directory in host sync, the agent
  card and `kronn doctor` without modifying Vibe's trust store.
- Native multi-model attribution, placeholders and turn ordering now follow the
  exact requested agent/model pair rather than falling back to the discussion
  agent or exposing native tool identities as respondents.
