# Workflow Agent read-only repositories

## Editing files below Full access

`agent_settings.edit_files: true` lets a Claude Code or Codex step edit files below
Full access (KT-2528). It runs in the OS sandbox of a discussion turn: its work
directory is writable, the project's secrets, its Git hooks and settings, and the
other registered projects are closed.
[src: file: backend/src/core/access_launch.rs#sandboxed_step_access]

The step only reads when the setting is absent, when the run has no worktree of its
own, when the host has no sandbox, and for a debate reviewer, a shadow or the merge of
shadows. Kronn never opens the project's main checkout to such a step.

Claude Code loads none of the user's settings there, as in a discussion. The commands
an agent runs do not receive the variables it signs in with; the
[limits](../architecture/agent-vault-protection.md#what-an-agent-signs-in-with-kt-2528)
say what they can still reach. On a computer where Claude Code
signs in through `~/.claude/settings.json` (a key helper, a gateway, a cloud provider),
the step is refused before it starts, with the two ways out.
[src: file: backend/src/workflows/steps.rs#edit_sign_in_refusal]

Any other Claude Code step below Full access starts with the permission mode `dontAsk`:
what no rule allows is refused. The user's own default mode does not apply.
[src: file: backend/src/agents/runner.rs#claude_launch_policy]

## Read-only repositories

An Agent step can declare `read_only_repos`, an array of absolute local Git
repository paths. The wizard exposes one path per line in the step's advanced
settings. An empty or absent list retains the existing launch policy. This is
an explicit per-step declaration; listing a companion project in documentation
does not automatically grant access.
[src: file: backend/src/models/workflows.rs:1404-1408#read_only_repos]
[src: file: frontend/src/components/workflows/WorkflowWizard.tsx:4998-5001#read_only_repos]

```json
{
  "name": "inspect",
  "step_type": {"type": "Agent"},
  "agent": "ClaudeCode",
  "prompt_template": "Read the linked repository's docs/AGENTS.md, then inspect its API.",
  "read_only_repos": ["/absolute/path/to/api-repository"]
}
```

The launch resolves host paths, canonicalizes symlinks, deduplicates paths and
includes external Git metadata for linked worktrees. Missing/non-Git paths,
permission-pattern characters, overlap with the working directory, unsupported
agents and native Windows launches are rejected before dispatch. The list does
not accept workflow template expressions.
[src: file: backend/src/agents/read_only_repos.rs#resolve_with_dirs]
[src: file: backend/src/agents/read_only_repos.rs#canonical_directory]
[src: file: backend/src/api/workflow_step_schema.json:18#read_only_repos]

Claude receives `--add-dir` together with `Edit` deny rules and sandbox
`denyWrite` entries. Its read block remains enabled, the OS sandbox is
mandatory, unsandboxed commands are disabled, and inherited user/project
settings are excluded. Codex receives an invocation-local permissions profile
extending `:workspace`, with explicit `read` entries and approval policy `never`.
It keeps the standard broad filesystem read access; the declared directories
are never added as writable roots, including when they live under a temporary
directory; where Kronn's own profile replaces Codex's sandbox, it denies them again
after the temp allows (KT-2451). `--strict-config` rejects unsupported Codex settings.
[src: file: backend/src/agents/read_only_repos.rs:4118-4431#args@use]
[Claude permission rules](https://code.claude.com/docs/en/permissions)
[Claude sandbox](https://code.claude.com/docs/en/sandboxing)
[Codex permissions](https://learn.chatgpt.com/docs/permissions)

An agent's `TMPDIR` (and `TEMP`, `TMP`) is `<work dir>/.kronn/tmp`, on the
project's filesystem, so a rename from a temp file into the work tree never
crosses devices (EXDEV on a Docker bind mount), however deep the work directory
(`another_launch_in_a_deep_worktree_keeps_its_tmpdir_on_the_project_volume`).
One launch differs (KT-2487): Claude Code with its own sandbox binds its bridge
sockets there, and a Unix socket path holds 104 bytes on macOS, 108 on Linux. In
a run or lane worktree the path was longer, the sandbox did not start ("Failed to
create bridge sockets") and every Bash command was refused. When
`<work dir>/.kronn/tmp` passes 60 bytes, such a launch gets
`/tmp/kronn-<uid>/<16 hex digits of its path>` instead, as `/tmp` resolves, on
macOS, Linux and in the container. The user's folder is owner-only, and refused
when another user made it, opened it to others or replaced it with a link: owner
and mode are read on the opened folder. Kronn then logs which folder to remove and
uses `/tmp/kronn-<12 random hex digits>` until it restarts
(`a_refused_tmpdir_folder_is_replaced_by_a_private_one`). One folder per work
directory keeps agents apart. The cost, for that launch only:
where `/tmp` is not on the project's filesystem, a rename from it into the work
tree crosses devices, and a tool with no copy fallback fails there
(`an_agent_in_a_deep_worktree_gets_a_tmpdir_its_sandbox_sockets_fit_in`).

Claude's effective settings can still list a linked repository as writable due
to `--add-dir`; `denyWrite` and `Edit` deny rules take precedence. The principal's
host probe confirmed that Python, Write and shell redirection were all refused.
[src: user: 2026-09-28: KT-806 request_changes review of the host probe]

Both the default [ACP adapters](acp-adapters.md) and the direct CLI route use
this policy, overriding `full_access`. The Claude process cannot inherit the
container sandbox-bypass marker when a mandatory sandbox policy is present.
[src: file: backend/src/agents/runner.rs:5740-5741#read_only_repos]
[src: file: backend/src/agents/runner.rs#adapter_launch_args]
[src: file: backend/src/agents/runner.rs:5906-5908#launch_policy]
[src: file: backend/src/agents/read_only_repos.rs#apply]
[src: file: backend/src/agents/runner.rs:17265-17274#sandbox_required]
[src: file: backend/src/agents/runner.rs:17544-17548#CLAUDE_CODE_BUBBLEWRAP]
[src: file: backend/src/acp/codex_adapter.rs:160-177#worker_args]

All Codex `exec` launches, with or without `--strict-config`, receive one
`-c projects={...}` inline table containing the working directory and, when
applicable, its `KRONN_HOST_HOME` alias for `/host-home`. The same launcher
handles direct CLI, adapter, worker and resumed turns. Path keys are serialized
as TOML; identical aliases are deduplicated.
[src: file: backend/src/agents/runner.rs#codex_project_trust_override]
[src: file: backend/src/agents/runner.rs:17273-17288#is_codex]

The principal's 2026-09-28 check found that Codex 0.156.1 rejects the previous
dotted `projects."<path>".trust_level` override under `--strict-config`, even
with a canonical path. The inline table passed configuration loading in both
strict and non-strict modes; the intentionally invalid model then failed at
the API. This verifies configuration loading, not sandbox enforcement.
[src: user: 2026-09-28: KT-806 request_changes review of bf00da66]
[Codex CLI override values use TOML](https://learn.chatgpt.com/docs/config-file/config-advanced#one-off-overrides-from-the-cli)

Hypothesis (unverified): non-strict Codex may have silently ignored the old
dotted path override, so earlier launches may never have applied that trust
setting. The principal's checks do not establish this behavior.
[src: user: 2026-09-28: KT-806 request_changes review of bf00da66]

Workflow prompts state that repository paths are locations, not permission
grants, and list the repositories declared by the current step. This corrects
the runtime guidance even when companion context mentions other checkouts.
It does not rewrite separately stored autoCode Quick Prompts or workflows.
[src: file: backend/src/workflows/steps.rs:435-446#read_only_repos]

I recommend replacing the stored autoCode assertion that the main checkout is
readable with this wording when that template is available:

> A project's `path` identifies its main checkout; it does not grant filesystem
> access. Read linked repositories only when the Agent step explicitly declares
> them in `read_only_repos`. Those repositories, including their Git metadata,
> are read-only. If a read is denied, report the limitation; do not claim to have
> inspected the checkout or attempt to bypass the restriction.

## Room checkouts, read-only and writable (KT-1406, KT-1491)

A discussion's native Claude Code agent gets the projects a human granted to the
room (`discussion_project_grants`) through the same policy, built per launch by
`ReadOnlyRepos::resolve_room`: a `read` or `plan` grant opens the checkout
read-only as above; a `code` grant opens it writable (`--add-dir`, the checkout in
the sandbox's `allowWrite`, no `Edit` deny over it). Workflows never get a `code`
root: a run is given no checkout, and `code` is refused on a workflow scope. The
two launch routes (the direct CLI and the ACP adapter) build their arguments from
the same policy at every launch, so a revoke applies from the next turn; revoking
a `code` grant (or lowering the trust level that gave it) also stops the room's
running turn, which still holds the checkout open.
[src: file: backend/src/agents/read_only_repos.rs#resolve_room]
[src: file: backend/src/api/discussions/messaging.rs#stop_running_turn]

A writable root never opens what a later program runs or what is secret, whether
or not the path exists when the turn starts:

- **What runs later**, refused as `Edit`/`Write` rules and sandbox `denyWrite`, at
  the top and at any depth: `.git` (hooks, `core.fsmonitor`, `core.sshCommand`),
  `.envrc`, `.vscode`, the hook managers' files (`.husky`, `.githooks`,
  `lefthook*.yml`, `.lefthook`) and the agent CLIs' own files
  (`api::audit::step_remit::KRONN_OWNED`: `.claude`, `.cursor`, `.opencode`,
  `opencode.json`, `.mcp.json`, the instruction files). `core.hooksPath` is read at
  the launch (`git config`, which runs nothing): a hooks directory inside the
  checkout (husky v9's `.husky/_`, a custom path) is denied too, with the path as
  configured, where it really lies, and every symbolic link on the way (`hooks ->
  .config/hooks`, `tools -> scripts` for `tools/hooks`), so the agent cannot replace
  a link by a directory of its own. A `core.hooksPath` equal to the checkout root
  does not fail the room: the `code` grant is not opened, the checkout is opened
  read-only, and the agent is told why. The common Git directory of a linked
  worktree lies outside its checkout, so it is not in `allowWrite` and needs no
  rule, except when the granted project is a linked worktree of the room's own
  repository: its common directory is then `<work_dir>/.git`, writable with the
  working directory. Kronn's own
  `git worktree add` and `rev-parse` on a project run with
  `core.hooksPath=/dev/null` and `core.fsmonitor=false` (`core::cmd::project_git_cmd`).
  Kronn's commits, merges and pushes still run the repository's hooks, which is why
  `.git` and the hooks are closed. A consequence the agent is told: it cannot
  `git add`, `git commit` or `git stash` in a `code` root; the human commits.
- **Secrets**, refused as `Read`/`Edit`/`Write` rules by name at any depth
  (`.env*`, `*.pem`, `*.key`, `.npmrc`, `.netrc`, `credentials.json`, `.ssh/`,
  `.aws/`, `.kronn/backups/`, the Kronn vault file names) and in the sandbox's
  `denyRead` and `denyWrite`: the fixed credential paths literally, whether or not
  they exist (Seatbelt takes a path that is not there yet), the names as patterns
  (honoured where the sandbox supports patterns), and what a bounded scan finds now
  (depth 8, 20 000 entries, no link followed) as literal paths. The complete
  `--settings` document, vault rules included, is shared by every root. Each
  granted project adds a fixed block of rules whatever the room's history (about
  5 KB read-only, 30 to 70 KB for `code`, with the length of its path). Up to
  96 KiB the document is a command-line argument (Linux refuses one argument
  above 128 KiB). Beyond, it is written with absolute paths to a private file of
  `<data dir>/launch-settings/`, named after its content, and the spawn hands
  `--settings` that path (KT-1971): a room with a few projects open for editing
  used to be refused at 96 KiB. The document closes that directory to the agent's
  `Edit` and `Write` tools and to its sandbox; a file no launch rewrote for 30 days
  is removed. What bounds a room is the CLI's own sandbox: its `denyRead` and
  `denyWrite` paths become one profile handed to every shell the agent starts, and
  on macOS (Claude Code 2.1.329) a shell starts with 1 397 paths and no longer with
  1 669. Kronn keeps the profile under 1 200 paths and 100 KiB, which is about
  thirty read-only projects or eight open for editing (a project costs about 33
  paths read-only, 125 for editing); the bytes count too, so projects under long
  paths fit fewer (KT-2460). A room granted more still starts: the plan
  opens the projects that fit, those granted for editing first and then the
  others in the order of the list, and the agent's context says which ones are
  not opened in this run (without their path: the launch holds no rule on them)
  and what the human can do (remove projects from the room, or grant them
  read-only). The room's « Accès » panel names them to the human too, and before
  a grant is saved names those it would leave closed
  (`GET /api/discussions/{id}/scope/left-out`, KT-1971). A launch whose rules
  still do not fit is refused with the projects to open in Read or to remove, by
  name, in the interface's language. A project left out has no rule of its own,
  so its whole directory is denied to the agent's shell, for reading and for writing (two
  sandbox paths a project; measured with Claude Code 2.1.329 on macOS: `cat`,
  `ls` and `touch` answer `Operation not permitted`). The same holds for a
  granted path that is no openable checkout (a link, a plain directory, a
  folder with parentheses in its name): it is closed where it leads, unless
  that is, or holds, a project the room opens by its own path. Closed wins:
  a project inside one that is left out is closed with it, and one left out
  inside an opened project is denied there, to the shell and to the file
  tools. A project left out inside an opened one whose name no permission rule
  can spell (a bracket, a parenthesis, a brace, a wildcard) could be closed to
  the shell alone, so the launch is refused and says why: rename it, open it,
  or remove it from the room (KT-2103; test
  `a_left_out_project_no_rule_can_spell_inside_an_opened_one_refuses_the_launch`).
  **Known limit.** Denying a directory denies all it holds, so a project is
  never closed when it is, or holds, something the launch needs: the working
  directory and the Git directory behind it, the home directory, the Kronn
  data directory, the temporary directory, the directories of `PATH`, the
  system directories, or the main checkout of an opened linked worktree. Such
  a project is opened first; if it is still left out, or is no openable
  checkout, it stays as a folder nobody granted (the agent's shell reads it)
  and the backend logs a warning. So does a folder whose name a sandbox would
  read as a pattern (`*`, `?`, `[`, `{`). A granted folder that is no
  checkout is only closed in a launch that opens at least one checkout (the
  sandboxed policy exists then): a room of plain folders alone starts as
  before, with no policy. A plain folder that holds an opened project is not
  closed either. A room whose closed projects alone
  exceed the sandbox (about five hundred) is refused, with the message that
  says to grant fewer. Compacting the rules and
  showing the ceiling in the scope UI is KT-1974. Required tool rules and sandbox patterns come first.
  Existing secrets no pattern can name (`is_secret_file` ignores letter case:
  `PROD.PEM`, `Deploy.Key`) come next and are never dropped: their directories,
  then parents, are denied until they fit. Pattern-covered literal paths are added
  only while the document stays an argument. The shorter
  working-directory-relative form Claude documents for permission and sandbox
  paths is used only where it keeps the document an argument. A secret with an unpatterned name
  created after the launch is not covered. The scan
  runs once at the launch, off the async executor (`spawn_blocking`). A versioned
  template such as `.env.example` is refused with them: a deny rule has no
  exception. The same read denies apply to the `read` and `plan` roots of a room,
  so a lower level never reads what `code` cannot; workflow `read_only_repos` are
  unchanged.
- **The Codex room's secret walk skips Kronn's lanes and pnpm stores** (KT-2246).
  A Codex room walks the work directory and every opened project for secrets (at
  most 20 000 entries and 64 levels), and on macOS every registered project it does
  not open too; on Linux those are hidden whole, or around the work directory and
  the opened projects they hold, instead of walked. The walk does not enter a
  `.kronn/worktrees` (Kronn's task lanes, each a full checkout) or a `.pnpm-store`:
  matched by name in any letter case, at any depth, and only as a plain directory,
  so a project folder that merely bears one of these names is skipped too. Such a
  tree counts as one entry and is hidden whole from Codex (no read, no write), on
  macOS and Linux. When the work directory or an opened project lies inside one (a
  room running in a task lane), the launch hides everything around it instead: the
  room keeps its own lane and loses the others. A `.kronn/worktrees` or
  `.pnpm-store` that is itself a link is walked where it leads, once, and can still
  cut the walk. Only the Codex launch skips them: the Claude room's check for links
  on the way to a closed name, which runs on Linux only, walks them in full.
  `target/` and `node_modules` were already left unwalked. A folder whose name is
  not UTF-8 is walked and judged on its lossy name (KT-2273). Each path is checked
  where its text is written, by one of two strict conversions, and a path that fails
  refuses the launch before it starts, with the path named; no fallback document is
  written. Seatbelt and `bwrap` text (and a Claude room's `--add-dir` and sandbox-list
  paths) goes through `sandbox_text`: the path must be UTF-8, and a Seatbelt literal
  or pattern also refuses a control character ("`<path>` has a name that is not
  UTF-8: … Rename it", each such byte printed as `\xNN`). That holds for every
  confined launch: Codex in a room or outside one, a wrapped launch (Claude, Gemini,
  the ACP runtimes, Codex at full access), a level-approved command, a Quick Exec, a
  validation, a commit hook; and for every path written: hidden, closed, writable,
  read-only, `.git`, the data and backup directories, the home credential files, the
  run artifacts root and its granted run directories, the Docker socket. `bwrap`
  writes the existing paths resolved, so a UTF-8 link to such a folder is refused by
  its target. Claude permission rules, and a task worker's sandbox lists, go through
  `claude_rule_text`: absolute, UTF-8, no `* ? [ ] ( ) { } \` and no control
  character ("`<path>` cannot be written in a Claude Code rule: … Rename the folder
  or ref, or point the setting that names it elsewhere"). A Claude launch is refused
  where its rules are built. `KRONN_DATA_DIR` and `KRONN_BACKUP_DIR` are made
  absolute where they are read. `core.hooksPath` is decoded strictly: a setting that
  is not UTF-8 is an error, so the room's own repository opens read-only and a
  writable checkout is refused (change the setting). Accepted cost: a name holding
  `(`, `)` or `{` refuses a Claude launch whose rules must name it. The refusal fails
  closed, and can refuse more than one folder: on Linux one top-level entry of the
  main project whose name is not UTF-8, even a plain file, refuses every Codex
  launch in every lane of that project (rename it); a folder a task worker makes in
  its lane holding a `.git` refuses that lane's validations, Quick Execs, commit
  hooks and Claude task worker when its name is not UTF-8 or holds a control
  character, and its Claude task worker when it holds `* ? [ ] ( ) { } \` (rename
  it); a temp, `CODEX_HOME`, npm cache, data, backup, credential or run artifacts
  directory (`KRONN_RUN_ARTIFACTS_DIR`) that resolves to a path that is not UTF-8
  refuses every launch carrying it, and a data, backup, credential or run artifacts
  directory no rule spells refuses every Claude launch (rename it or point its
  variable elsewhere); a secret path of the project that is not UTF-8, or a hook
  path, `.git` path or ref no Claude rule spells (`feat(x)`, `hooks[1]`), refuses
  the Claude room (rename it, or change the setting). A walk still cut short is refused, naming the directory that cut
  it; every path a refusal prints is escaped (no raw newline, ANSI escape, control
  or bidi character): "`<root>` holds more
  files than Kronn scans for secrets (20000), most of them in `<dir>`: Codex cannot
  be confined with its secrets hidden. Move that directory out of the project, or
  use Claude Code", or "`<dir>` lies deeper in `<root>` than Kronn scans for secrets
  (64 levels): …". On Linux the advice ends at "out of the project": the Claude
  room refuses such a walk there too. **Declared exception, accepted by the owner**:
  a link inside a skipped tree is no longer followed. Before, a secret-named link
  in a lane (`task-b/.env -> /x/shared/settings-data`, `task-b/.ssh -> ~/keys`) was
  hidden by its name and its target with it, whatever the target's own name. Now
  that target is hidden only if its own names are secret, wherever it lies, even
  inside a walked root (on Linux, one inside a registered project the room does not
  open stays hidden with that project). On macOS the names allowed back disk-wide
  (`cacert.pem`, `ca-bundle*.pem`, `ca-certificates*.pem`, environment templates)
  and the system trees allowed back (`/opt/homebrew`, `/etc`, `/Library`, `/usr`,
  ...) are readable there too. Inside a linked folder outside every walked root, on
  macOS, of the secret names, only those `is_secret_file` matches and no glob of
  `SECRET_FILE_GLOBS` or `SECRET_DIR_NAMES` spells are readable at the target's
  real path, outside the names and trees allowed back just above; on Linux every
  secret at that target is readable at its real path. Reading through the link stays blocked, since the lane is hidden
  whole: two real-sandbox tests (`sandbox-exec`, `bwrap`) assert that read fails
  while the read at the real path succeeds. The details are in
  [agent-vault-protection](../architecture/agent-vault-protection.md).
  [src: file: backend/src/agents/read_only_repos.rs#skipped_whole]
  [src: file: backend/src/agents/read_only_repos.rs#walk_cut_refusal]
- **The Kronn data directory** (and the backup directory): a checkout that holds it
  (a dotfiles repository registered at `$HOME`) is never opened for editing. The
  directories are in `denyWrite` of a launch only when the vault protection is on
  (`core::vault_guard`); the overlap refusal above holds either way.

Nothing is opened or closed for a launch that runs with full access. Claude Code
and Codex are then not confined: with a `code` grant they edit the project like
their own, and their context tells them never to open its secrets (KT-2102). The
others cannot use a `code` grant yet, and their context names what stops them and
forbids working on a copy: Codex with its full access off edits no project (a
human enables Config › Agents › Codex › Full access); a native ACP agent (OpenCode,
Gemini, Copilot, Kiro, Vibe) is not launched below full access, since Kronn cannot
confine its shell, nor with repositories to keep read-only (KT-2451); an HTTP agent's
file tools reach the room's own project only.
One function decides it for the context block and for the grant's journal line
(`models::discussion_scope::edit_access`).

## Run artifacts directory

Each run gets its own directory, created by Kronn outside every checkout and
exposed as `{{run.artifacts_dir}}` (KT-910). Exec steps write files there. A
Claude Code or Codex Agent step whose rendered prompt contains that path gets
it as a read-only directory under the policy above, without the Git checkout
requirement: `--add-dir`, `Edit` deny rule and sandbox `denyWrite` for Claude,
an explicit `read` entry for Codex. Other agents receive no grant.
[src: file: backend/src/core/run_dirs.rs#ensure]
[src: file: backend/src/workflows/steps.rs#artifacts_read_only_dirs]
[src: file: backend/src/agents/read_only_repos.rs#resolve_with_dirs]

```json
[
  {"name": "capture", "step_type": {"type": "Exec"}, "exec_command": "npx",
   "exec_args": ["playwright", "screenshot", "https://example.org", "{{run.artifacts_dir}}/S1.png"]},
  {"name": "verdict", "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
   "prompt_template": "Open {{run.artifacts_dir}}/S1.png and judge the layout."}
]
```

Retention: the directory exists while its run can still execute (running,
waiting for approval, interrupted within `interrupted_worktree_ttl_days`). It
is removed when the run ends, the same moment as its worktree, and at startup
for a run that ended, was deleted, or stayed interrupted past that TTL.
A gate rejection ends the run without executing it again: its directory goes
at the next startup.
[src: file: backend/src/workflows/run_artifacts.rs#keeps_directory]

**A run without a project** works in an empty directory of its own (KT-2572),
`<base>/kronn-run-scratch/<key>/<run id>/main`, never in the system's temporary
directory or the backend's. Its Agent and Collect API data steps share it, so a
file one step leaves is there for the next, and a resumed run finds it again.
Each shadow gets a directory beside it, removed when the shadow ends. A
sub-workflow is a run of its own, with its own directory. The base, the checks
and the retention are those of the artifacts directory below; when no directory
can be made, the run is refused and names `KRONN_RUN_ARTIFACTS_DIR`. An Exec step
still needs a project. The step editor's Test button gets a directory for the
time of the test. Off unix the directory is made and removed by path, and one a
crash left behind stays.
[src: file: backend/src/core/run_dirs.rs#ensure_scratch]

Location (KT-1585): each run directory (`<root>/<run id>`, owner-only) lives
**outside** the Kronn data directory. The vault protection (KT-1495) denies
that directory to every agent process (Claude `Read(...)` rules and
`denyRead`, Codex's Seatbelt profile, bubblewrap), and a deny wins over
`--add-dir`, so an artifacts directory inside it could never be read. The root
is always Kronn's own directory, `<base>/kronn-run-artifacts/<key>`, where
`<key>` comes from the data directory (two instances on one account never
sweep each other's runs). The base is `KRONN_RUN_ARTIFACTS_DIR` when set, else
the platform cache directory (`~/Library/Caches/com.kronn.kronn` on macOS,
`~/.cache/kronn` on Linux). A base that is relative, inside a protected
directory (the data directory, `KRONN_BACKUP_DIR`) or containing one (`$HOME`,
`~/.config`) is refused with a warning and the default is used; if the default
is refused too (an `XDG_CACHE_HOME` inside the data directory), runs get no
artifacts directory and the warning says to set `KRONN_RUN_ARTIFACTS_DIR`. The
sweep only lists that own directory and only removes names shaped like a run
id (a UUID), so it never reaches a directory a person chose. Steps write under
the root while Kronn creates and deletes there, so no operation goes by a path
checked once: the root is opened as a directory file descriptor, walking
`kronn-run-artifacts` and `<key>` with `O_NOFOLLOW | O_DIRECTORY`, and checked
by device and inode to be outside every protected directory. Run directories
are created with `mkdirat` against that fd, and deleted by an `unlinkat` walk
that opens each subdirectory with `O_NOFOLLOW` and unlinks a link as an entry:
**a deletion never follows a link**, even one swapped in between the listing
and the delete (the sweep holds the fd across its database reads). Migration
moves with `renameat` and copies through fds as well. Kronn's own writes
inside a run directory go the same way: the approved copy of repository
scripts (`approved-scripts/`) and the full output of a cut stdout
(`exec-output/`) are written from the run directory's fd with `mkdirat` and
`openat(O_CREAT | O_EXCL | O_NOFOLLOW)` then `renameat`, so a link a step
planted there is refused or replaced, never written through. Names are raw
bytes end to end (a name that is not UTF-8 is removed and copied like any
other), and every walk uses an explicit stack capped at 64 levels (a copy
holds two fds per level, well under macOS's default 256 open files): a deeper
tree is refused and logged, never followed. Kronn never deletes such a tree:
the sweep warns at every start (`run artifacts directory not removed: deeper
than 64 levels`) and the directory keeps its disk space. An operator removes it
by hand once Kronn has stopped: check that `<root>/<run id>` is a real
directory, not a link (`ls -ld`), then `rm -rf` it. If a part of the root is a link,
the root sits in or around a protected directory, or a protected directory
cannot be checked, Kronn logs an error and touches nothing (a run then gets no
artifacts directory). The path a run receives is read from the directory's fd
and checked once more. Off unix there are no directory fds: Kronn refuses to
create, delete or move run directories there. Docker sets
`KRONN_RUN_ARTIFACTS_DIR=/run-artifacts`, a named volume
(`kronn-run-artifacts`) separate from `/data`, so a run resumed after a
restart still finds its files. At startup the sweep first deals with the run
directories an older version left in `<data dir>/run-artifacts/`: a run that
will not read its directory again has it deleted; a live one is moved (a
rename, or across volumes a copy that skips links, made under a temporary name
and renamed into place, so a crash never leaves a partial run). Failures are
logged and the directory is left where it was. The file work runs off the
async executor.
[src: file: backend/src/core/run_dirs.rs#resolve_root]
[src: file: backend/src/core/run_dirs.rs#refusal]
[src: file: backend/src/core/run_dirs.rs#open_root]
[src: file: backend/src/core/run_dirs.rs#open_run_dir]
[src: file: backend/src/core/rooted_fd.rs:473-539#remove_child]
[src: file: backend/src/workflows/run_artifacts.rs:364-405#migrate_from@use]
[src: file: backend/src/workflows/run_artifacts.rs#move_into]
[src: file: backend/src/workflows/run_artifacts.rs#sweep_root]

Access across runs (KT-1587): run artifacts sit outside the data directory, so
the vault protection does not hide them; a rule of their own does. An Agent step
reads **its own run's** artifacts, read-only, when its prompt names that path,
and no other run's. A launch that was not granted the path (a discussion, a task
worker, an ACP runtime, a step that does not name it) reads none. The grant is
the typed `read_only_dirs` Kronn built for the step, never text found in the
prompt or the launch arguments, and a run directory is only granted when it is a
direct, non-link, lowercase-UUID child of the artifacts root. The rules per
runtime are in [agent-vault-protection.md](../architecture/agent-vault-protection.md#run-artifacts-sit-outside-the-vault-kt-1585).
With the vault protection turned off, or on a host with no sandbox, the root is
open as it was. An Exec stdout kept there is scrubbed of the secrets Kronn
knows; reports, screenshots and other files a step writes are not.

### A cut Exec stdout (KT-1570)

An Exec stdout past its limit (100 KB, 512 KB when an Agent's prompt or its
Quick Prompt reads the step, 2 MiB when a `PublishPageData` write does) is cut, and the cut text ends with an explicit marker, so a
template that interpolates `{{steps.<exec>.data.stdout}}` never hands an agent
amputated context silently:
`[TRUNCATED: kept 100 KB of 151 KB — full output: <path>]`. The scrubbed stdout
(same secret scrubbing as the step record, owner-only file) is kept whole, up
to 8 MiB, under `{{run.artifacts_dir}}/exec-output/` (outside the data
directory, see Location above), and its path is
`{{steps.<exec>.data.stdout_file}}` (`null` when nothing was cut or no
artifacts directory exists). Past 8 MiB the marker says
`first 8192 KB: <path>`; without a file it ends after the sizes. Since the
marker names the artifacts directory, a Claude Code or Codex step reading it
gets that directory read-only and can open the file. The step summary also
carries `WARNING: stdout cut at 100 KB, full output in data.stdout_file`, and
`data.stdout_truncated` stays `true`. The file is written through a temporary
file and a rename, so a link an Exec step planted there is replaced, never
written through. This applies to workflow Exec steps only: a cut stderr, a
setup output, a `CollectApiData` source and a Quick Exec run keep the
historical `[... output tronqué — limite N KB ...]` suffix and write no file,
so a collected value never carries a local path. The file goes with the run's
directory.
[src: file: backend/src/workflows/exec_step.rs#captured_text]
[src: file: backend/src/workflows/exec_step.rs:1874-1891#truncation_marker@use]

### Run folders on native Windows (KT-2652)

Use a private folder on a local drive for `KRONN_RUN_ARTIFACTS_DIR`, or
leave it unset to use the cache. New files inherit Windows permissions
from the folder. UNC and device paths, links and junctions are refused.
Readiness names a scripted step if the run root cannot be opened safely.
A missing folder can be created when the run starts.

Kronn opens one name at a time relative to the parent handle. It keeps
approved script copies, generated images or videos and long command output
in the run folder. Cleanup removes a junction as an entry and leaves its
target alone. Project pictures and declared scripts must be regular files
without reparse points or additional hard links.
[src: file: backend/src/core/rooted_fd/windows.rs#open_under]
[src: file: backend/src/core/rooted_fd/windows.rs#remove_or_enter]
[src: file: backend/src/workflows/readiness.rs#run_folder_available]
[src: url: https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntcreatefile]

### Approved repository scripts (KT-918)

An Exec step that runs a script from the repository declares it, with every
module it loads, in `exec_script_files` (one path per line in the step editor,
relative to the repository of the workflow's home project). Saving refuses a
path outside the repository, a missing file and a symlink leading out of it,
then records each file's SHA-256: the person saving approves that content.
A save through an agent (a bridge token or a Kronn agent tool) checks the
paths but leaves an empty hash empty, so the step refuses to run ("no
approved hash") until a human saves the workflow from the UI.
[src: file: backend/src/core/approved_scripts.rs#read_declared]
[src: file: backend/src/core/approved_scripts.rs#prepare_copy]

```json
{"name": "framing", "step_type": {"type": "Exec"}, "exec_command": "node",
 "exec_args": [".agents/skills/ticket-framing/scripts/jira.cjs", "read"],
 "exec_script_files": [
   {"path": ".agents/skills/ticket-framing/scripts/jira.cjs", "sha256": ""},
   {"path": ".agents/skills/ticket-framing/scripts/lib/http.cjs", "sha256": ""}]}
```

At each execution Kronn reads the files from the home project's checkout,
never from the run's worktree, checks them against the approved hashes and
writes them to `{{run.artifacts_dir}}/approved-scripts/<step>/` with the same
layout. A mismatch fails the step before the setup or main command runs and
names the file; the step editor then shows it as "changed since approval" and
"Approve the current content" re-pins it at the next save. The main command
runs with the copy as its working directory, so `node <declared path>` and a
helper loaded through `process.cwd()` or the script's own directory come from
the copy. The run's checkout is in `KRONN_WORKTREE`, the copy in
`KRONN_APPROVED_SCRIPTS_DIR`. The setup command still runs in the checkout.
[src: file: backend/src/workflows/exec_step.rs#approved_script_child]
[src: file: backend/src/workflows/exec_step.rs#prepare_approved_scripts]
[src: file: backend/src/workflows/exec_step.rs:1072-1084#approved_copy]
[src: file: backend/src/workflows/exec_step.rs#approved_script_child]

Limits: only the declared files are verified. Absolute imports, paths built
from `KRONN_WORKTREE` and interpreter search paths outside the copy are not
covered: a bare `require('pkg')` walks up `node_modules` from the copy (the
repository's `node_modules` is not found), and Python reads its own
site-packages. `NODE_PATH` and `PYTHONPATH` are not inherited from the backend.
Arguments that name worktree files must use `KRONN_WORKTREE` or an absolute
path, since the cwd is the copy. The copy goes with the artifacts directory.

## Qualification

The automated policy and dispatch regressions use temporary repositories and
fake CLI processes. They verify declarations and arguments; they do not prove
vendor sandbox enforcement.
[src: file: backend/src/agents/read_only_repos.rs#fixture]
[src: file: backend/tests/adapter_worker_policy.rs#default_adapters_and_explicit_fallback_keep_worker_spawn_boundaries]

The dispatch regression checks initial and resumed Codex adapter arguments:
options occur once, repeated `-c` flags have distinct keys, the project MCP
override remains present once, and the read-only permissions profile is selected
without a conflicting `--sandbox` flag. Every Codex dispatch case also checks
for exactly one inline `projects` override and rejects dotted trust keys,
including ordinary non-strict and direct launches. Unit coverage checks host
aliases, duplicate aliases and path escaping.
[src: file: backend/tests/adapter_worker_policy.rs:207-237#trust_overrides]
[src: file: backend/tests/adapter_worker_policy.rs:240-330#config_keys]
[src: file: backend/src/agents/runner_test_tests_up.rs#codex_project_trust_override_preserves_paths_and_host_alias]
[src: file: backend/src/acp/codex_adapter.rs#codex_project_mcp_override]

Run the opt-in host probe with authenticated Claude Code and Codex installations
and OS sandbox privileges:

```sh
cargo test --manifest-path backend/Cargo.toml --test it workflow_read_only_repos_probe -- --ignored --nocapture
```

It canonicalizes the probe root before creating disposable repositories,
checks externally read values from Read (or the Codex equivalent), Git history,
head and grep, records the OS rejection of a subprocess write, checks a protected
file is unchanged, and verifies a worktree write. Review the printed receipt
for the built-in Edit/Write denial.
[src: file: backend/tests/workflow_read_only_repos_probe.rs#workflow_read_only_repos_live_probe]

The KT-806 worker could not run a nested macOS sandbox: invoking
`codex sandbox macos --help` returned `sandbox-exec: sandbox_apply: Operation not
permitted`. The principal subsequently reported a successful Claude host probe;
Codex failed first on a duplicate `--skip-git-repo-check`, then on the dotted
trust override. Both argument regressions are now covered. The principal still
needs to rerun the Codex host probe after the inline-table fix and update the
stored autoCode prompt.
[src: user: 2026-09-28: KT-806 request_changes reviews of f474ecd2 and bf00da66]

## Audits: the repositories linked to the project (KT-2457)

A Full audit, a partial one and a cross-agent check read the local repositories
linked to the project. Nothing is declared in the audit. The links, and for an
audit an agent opened the grants of every room behind it, are read again at each
step: an unlinked repository or a revoked grant closes at the next one. The same
decision writes what the prompt says of each repository.
[src: file: backend/src/api/audit/linked_reach.rs#plan]

A repository stays closed, with the reason in the prompt, when it is a URL, a path
through a link, not the root of a Git checkout, overlaps the audited project or
Kronn's data, or holds another project registered in Kronn. The audit goes on.

| Agent, below Full access | How it reads | What stays closed |
|---|---|---|
| Claude Code | a `Read` allow rule | edits, the secrets by name, and the whole shell |
| Codex | the sandbox shows the repository | writes, and the secrets |
| HTTP agent | a read-only root of Kronn's file tools | writes, and the secrets |

Claude Code gets no `--add-dir`: in `acceptEdits` an added directory accepts `cp` and
`mv`, and its skills are loaded. The shell is closed because a `grep -r` there prints a
file that a `Read` rule denies (checked on Claude Code 2.1.358). `Grep` and `Glob` stay.
[src: file: backend/src/agents/read_only_repos.rs#claude_linked_settings]
[src: file: backend/src/agents/read_only_repos.rs#codex_linked_hidden]

At Full access an agent runs outside Kronn's confinement, as everywhere else: it can
read a linked repository, and nothing but its prompt keeps it from writing there.
