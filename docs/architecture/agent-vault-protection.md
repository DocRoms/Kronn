# Agent processes and the Kronn vault (KT-1495)

An agent CLI runs as the user who runs Kronn. Its own tools (a shell, a file
reader) could read the Kronn data directory — `encryption_key`, `recovery.key`,
`human-admin-secret`, `config.toml`, `trust-proof.json`, `kronn.db` — whatever
Kronn's gates say, and an agent on the loopback could call the API as the owner by
leaving its bridge token out. This note states what is closed, what is not, and
why. It builds on the OS confinement of the trust levels
([trust-levels.md](trust-levels.md)) and on the design note
[agent-secret-boundary.md](../design/agent-secret-boundary.md).

## Owner rule: never bridle more than before

An agent in full access may reach everything it could before. Kronn closes **its
own vault** and nothing else:

- **Only the Kronn data directory** (and `KRONN_BACKUP_DIR` when it lives
  elsewhere) is denied, read and write. Project databases, other repositories,
  the credentials of other tools (`~/.aws`, `gh`), Docker and the network stay as
  they were.
- **Exception (KT-1656): the credential files of the home.** The login of one
  agent CLI is not another's to read, so every confined launch also loses the
  stores of the *other* agents, and a *sandboxed* launch the shared ones. See
  [Credential files of the home](#credential-files-of-the-home-kt-1656).
- **The Kronn API port stays open.** The agents' MCP bridge and the owner's Quick
  Exec scripts go through it. It is not denied by the sandbox.
- **`auth_strict_localhost` is unchanged** (off by default): it would break every
  local script and the browser, and a human is not recognised by an address.
- **The setting "Protect the Kronn vault from agents"**
  (`server.protect_vault_from_agents`, on by default) turns all of it off.
- **Without an available sandbox** (Windows, no `bwrap`, a container that forbids
  user namespaces) nothing is wrapped and **nothing that works today is refused**:
  Settings › Security says the protection is unavailable, with the reason
  (`trust.vault.unavailable`).

## What an agent can and cannot read, per runtime

"Closed" means a shell or a file tool of that agent gets "permission denied" (or
an empty directory on Linux) for the data directory.

| Runtime / launch | Data directory | Mechanism |
|---|---|---|
| Claude, full access, an audit launched at Accès complet (`--dangerously-skip-permissions`) | **closed** | the process is started under the OS sandbox; plus `permissions.deny` for `Read`, `Edit`, `Write` |
| Claude, a plain discussion or a room | **closed** | same |
| Claude, task worker | **closed** | Claude's own sandbox, told `sandbox.filesystem.denyRead` (its `allowRead` is only additive) plus the same `permissions.deny`; writes stay confined to the lane |
| Codex, full access and an audit launched at Accès complet (`--sandbox=danger-full-access`) | **closed** | the process is started under the OS sandbox |
| Codex, default `read-only` sandbox, and the task worker's `workspace-write` | **closed** | Kronn **replaces** Codex's sandbox (a Seatbelt profile cannot be applied inside another: `sandbox_apply: Operation not permitted`): Codex runs `--sandbox=danger-full-access` inside a Kronn-generated profile equivalent to the mode, with the data directory denied on top (see below). The model's commands get the host network, which Codex's own modes withheld |
| ACP runtimes (OpenCode, Gemini, Copilot, Kiro, Vibe) | **closed** | the process is started under the OS sandbox; each starts only once enabled and only at Accès complet (KT-2451) |
| ACP adapters of Claude and Codex | as the CLI above | same detection of the CLI's own sandbox; every Claude launch that is no task worker hands the adapter the CLI's own command line, the vault `--settings` included, even with no other policy (`LaunchPolicy::Vault`, KT-2103; test `both_claude_launch_routes_carry_the_same_policy`) |
| A plugin's stdio launch that a probe starts (KT-2355) | **closed** | only a launch a human approved starts, under the OS sandbox, as an agent in full access (below) |
| HTTP / Ollama agents | not applicable | no shell; a room turn is confined by the access level's roots (below), any other caller by `resolve_in_workspace` |
| Any of the above on a host with no sandbox, or with the setting off | **open** | reported in Settings › Security; nothing is refused |

How the choice is made, in one place: every native agent process goes through
`try_spawn`, which asks `vault_guard::launch_sandbox` whether the CLI brings its
own OS sandbox. A Claude launch whose `--settings` enable it keeps it (and tells
it the data directory); a Codex launch that did not turn its sandbox off has it
replaced; everything else is wrapped as it is.
[src: file: backend/src/core/vault_guard.rs#launch_sandbox]
[src: file: backend/src/core/vault_guard.rs#wrap_launch]

- macOS wraps with `sandbox-exec` (allow by default, one deny on the data
  directory). Linux wraps with `bwrap`: the data directory is replaced by an empty
  tmpfs, the host network is kept. `--new-session` is dropped for an agent: it is
  its own process-group leader (cancellation kills the group) and `setsid` refuses
  a group leader. Every `bwrap` form (the generic wrap and the Codex replacement)
  gives the agent its own PID namespace and a fresh `/proc`, and mounts the tmpfs
  on the resolved path: the host `/proc` would let `/proc/<backend pid>/root/<data dir>`
  walk around the tmpfs.
- Claude's rules name the directory as `Read(//abs/path/**)` (two slashes: a path
  from the filesystem root), for `Read`, `Edit` and `Write`. A deny rule is checked
  before the permission mode, so the bypass flag does not lift it.
  [src: file: backend/src/core/vault_guard.rs#claude_vault_permission_deny]
  `sandbox.filesystem.denyRead` is a documented field of Claude Code's sandbox
  settings ("paths to deny reading within the sandbox, merged with paths from
  `Read(...)` deny permission rules", read from the installed 2.1.285 binary's
  settings schema); the `//` spelling is Claude's documented form for a path from
  the filesystem root and is proven by the live probe below, not by a unit test.

### A browser started by the agent (KT-1977)

An MCP server is a child of the agent, so it runs inside the profile that wraps
the agent. Chrome isolates its helper processes with a Seatbelt profile of its
own, and macOS refuses one from inside another: Chrome logs `sandbox
initialization failed: Operation not permitted` and the page crashes (measured
with `@playwright/mcp` 0.0.86 and `chrome-devtools-mcp` 1.13.0 under
`sandbox-exec`). A launch behind Kronn's Seatbelt profile therefore carries
`PLAYWRIGHT_MCP_SANDBOX=false` (`vault_guard::browser_env_inside`), which the
Playwright server reads as its `--no-sandbox`: the pages that browser loads are
no longer isolated by Chrome, inside an agent that can already do everything
the user can except read the data directory. A browser started outside a
wrapped launch keeps its sandbox. `chrome-devtools-mcp` reads no such variable
and needs `--chrome-arg=--no-sandbox` in its own arguments; an agent CLI that
does not hand its environment to its MCP servers is not covered either.
Running the browser servers outside the wrap is the planned answer (KT-1979).

Measured on macOS 27.2 (26B123), with `chrome-devtools-mcp` 1.13.0 and local
`file://` fixtures only:

- Under Kronn's profile, Chrome DevTools answers « Requesting main frame too
  early! »: the same Chrome failure.
- macOS refuses any second Seatbelt profile in a sandboxed process
  (`sandbox-exec: sandbox_apply: Operation not permitted`), even when the
  outer profile is `(allow default)` alone: no rule of Kronn's profile lets
  Chrome start its own.
- A profile that runs Chrome's binary outside itself
  (`(allow process-exec (literal …) (with no-sandbox))`) keeps Chrome's
  sandbox but not the vault: the browser loaded a file of the hidden directory.
- Puppeteer, which `chrome-devtools-mcp` starts Chrome through, reads
  `PUPPETEER_DANGEROUS_NO_SANDBOX=true` as `--no-sandbox`: the page opens and a
  file of the hidden directory still does not load. That is the same trade-off
  as Playwright's variable, so it is not shipped: keeping both Chrome's sandbox
  and the vault is KT-1979's question.

Bubblewrap needs no variable: Chromium keeps its own sandbox inside Kronn's
`bwrap` wrap, and a page of the hidden directory does not load (measured with
bubblewrap 0.12.0 on Debian 13, unprivileged user namespaces allowed, Chromium
build 1247). A host that forbids nested user namespaces is not measured.

### A plugin launch the backend starts (KT-2355)

A stdio plugin's launch runs on the owner's machine: the probes (`POST
/api/mcps/configs/{id}/probe`, `test-all`) start it from the backend with the
config's decrypted env, and every CLI file a sync writes hands it to the
owner's own CLIs. An agent on the loopback without its bridge token is the
owner to the plugin routes, so a launch it writes must not run. Kronn applies
KT-2212's model: a launch a human approved runs, a launch nobody approved runs
nowhere, nothing falls back to running it unapproved.

- **Approval.** The launch (command, effective arguments, env keys, the values
  of undeclared keys, and, for a config synced to the CLI files, the declared
  credentials too) is approved by the keyed digest a proven write or the
  approve route stores (`plugin_launch`). With an authenticator enrolled, every
  write of a launch other than the catalogue's own needs the code, and so does
  a credential change of a plugin in the CLI files (the owner's terminal would
  act under another account); the routes are listed in
  `strong-confirmation-routes.md` (**Plugin launch**).
- **One judge.** The probe, `test-all`, every CLI-file writer and Claude's
  whitelist ask `plugin_launch::approved`, on the env it decrypts first: a
  launch whose env cannot be read is not approved, and the `env_keys` column
  never decides alone.
- **Stored env.** An env entry no launch may carry (an empty name, `=` or a NUL
  byte in a name, a NUL byte in a value) is refused on every write
  (`plugin_env_invalid`) and skipped by a scan, which reports it. A restore
  (`POST /api/config/import`) skips a plugin whose names show it, or whose
  values it can read, and names it in its warnings; the values of a backup
  from another machine are read only once a re-encryption makes them
  readable, which approves no such row and names it (`invalid_env`), as does
  a recovery of rows set aside. The judge
  never approves such an env, the start never seals it, `approve-launch`
  refuses it (`plugin_env_invalid`), and the launch builder refuses it before
  the sandbox's command line exists. The plugin card, the project overview
  and the probe give it its own state, naming the key up to its first `=`
  (« Variable d'environnement invalide : "GITHUB_TOKEN=…" », `env_invalid`):
  a name holding one may be a pasted `TOKEN=value`. They do not count it as
  loaded, and every report, stored probe summary and reader but the owner's
  credentials edit names it so (`plugin_launch::listed_env_name`).
- **What an approval shows.** Every env value but a declared credential's and
  one under a name that names a secret (`plugin_launch::hides_env_value`),
  through `plugin_launch::shown_env_value`: no character `redact_stored_text`
  hides in the whole value is ever shown. The rules and their stated limits are
  in `strong-confirmation-routes.md` (**Plugin launch**).
- **Inert until approved.** The probe and `test-all` refuse an unapproved launch
  before anything starts; no sync writes it to a CLI file
  (`mcp_scanner::approved_launches`).
- **Claude's project whitelist.** Where a project's `.claude/settings.local.json`
  holds `enabledMcpjsonServers`, a sync keeps it to the keys of `.mcp.json`
  (TD-20260403: a hand-written entry is not dropped silently). With an
  authenticator enrolled the list gains only an entry this sync wrote as Kronn
  writes it (the merge's own set of owned names), an approved launch; a name
  already listed stays, a stale one leaves. An entry
  another process wrote into `.mcp.json` is adopted by the next scan,
  unapproved, and joins the list once approved with the code
  (`mcp_scanner::sync_claude_enabled_servers`).
- **Confined.** An approved launch the probe starts gets the confinement of an
  agent launch in full access (`vault_guard::plugin_launch_confinement`, used by
  `mcp_probe_command`): the data directory and every agent CLI's login are
  hidden; the shared stores a plugin may wrap (`gh`, `glab`, `az`), `~/.ssh`, the
  Docker socket and the network stay, as the owner approved a program of theirs.
  The launch keeps its built environment (KT-1006). The launcher is the absolute
  `sandbox-exec` or `bwrap` on Kronn's own `PATH`: a `PATH` in the plugin's env
  never chooses it, and `bwrap` reads the plugin's env as `--setenv` pairs from
  a pipe, which refuses a pair a NUL byte would split. The program is looked up on the child's `PATH` first, so a
  missing one is still reported « not installed » (KT-2333). The plugin runs in
  its own session and its process group is killed when the probe ends. Where no
  sandbox can be applied the launch runs as an agent's does on that host,
  unconfined, logged at debug level.

Residuals, stated:

- **No enrolment.** Without an authenticator the local-or-token gate alone
  guards a launch write, as it does `base_url`: an agent on the loopback that
  dropped its token can write a launch, which is approved and runs (confined
  when the probe starts it, unconfined from a CLI file). A start then seals
  every launch as it stands, so nothing that worked before is refused: one an
  older binary wrote or changed, one whose catalogue entry a release moved or
  removed. Enrolling closes it.
- **The local API without an authenticator.** While no authenticator is
  enrolled, a command an agent runs on this machine can call Kronn's API on the
  loopback directly (`curl 127.0.0.1:<port>/api/config/export`) and read Kronn's
  whole export, plugin arguments in clear included. The agents' MCP `api_call`
  path and a bridge token are refused that read; a raw loopback request is not.
  Enrolling an authenticator in Settings › Security closes it.
- **Grandfathered configs.** A config stored before KT-2355 keeps the launch it
  held approved (migration 321). Both the standalone server and the desktop
  app seal it to that launch's digest before they serve
  (`mcp_scanner::prepare_plugins`); a boot without the key seals it once the
  key is restored or replaced. A launch an agent wrote before the upgrade is
  approved with it.
- **A catalogue update.** Each registry row records the catalogue entry it
  was synced to (`mcp_servers.shipped_json`, migration 324), written from the
  binary's own catalogue only, never from a request or a backup. A new Kronn
  version that changes an entry judges each config under the entry the row
  recorded, its shipped arguments and its declared keys, never under the new
  one. Enrolled or not, an approval carries to the new launch when the mark
  equals the digest of the launch as stored under that entry, or when the
  launch is that entry's own catalogue launch; without an enrolment, any other
  launch the judge approved under it keeps its approval too (a remote entry
  started nothing, so nothing needed one), and the start seals the rest as it
  stands. Enrolled, a launch nobody approved stays unapproved, even when the
  entry moves from a remote server to a program or leaves the catalogue
  (`db::mcps::carried_launch_ids`). A row recorded before migration 324 is
  judged under the binary's entry; the boot's sealing of `grandfathered` rows
  covers the upgrade that adds the record.
- **A re-encryption or a lost key.** Re-encrypting rows to the key in use
  (a file key the boot moves, « Re-encrypt imported secrets ») moves a mark
  only when it equals the launch's digest under the old key; a mark already
  under the key in use and a `grandfathered` one stay, so one pass never undoes
  another (`rekey_launch_approvals`). A row « Start a new key » sets aside keeps
  its mark; the start never seals a row whose env is set aside; when the old
  passphrase puts the env back, the row's own approval follows it to the new
  key and a `grandfathered` one is sealed to it (`remark_restored_launch`).
  Without an enrolment every one of these key flows approves the launch it
  makes readable again, as a write would.
- **Credentials of a plugin only projects read.** A declared credential is
  part of the launch only for a config synced to the CLI files. An agent on
  the loopback can still change the token of a plugin written only to
  project files, without the code; the project's own CLI then acts under that
  account.
- **Decrypted env in project files (KT-1494).** A sync writes an approved
  plugin's decrypted env into `<project>/.mcp.json` and the other CLI files;
  any process that reads the project reads it. This is the stored-credential
  exposure KT-1494 tracks, not a launch a caller wrote.
- **An agent in full access writing a CLI file itself.** An agent whose level
  lets it write the home directory can edit `~/.claude.json` directly, without
  any Kronn route; Kronn neither sees nor approves that launch. The trust
  level, not the plugin routes, bounds it. A project's `.mcp.json` entry also
  needs Claude's whitelist, which an enrolled Kronn grants only after approval.
- **Claude's whitelist without an enrolment.** Without an authenticator a sync
  still lists every key of `.mcp.json` (owner rule: never bridle more than
  before), so an entry a process wrote there runs in the owner's next Claude
  session in that project. Enrolled, a name the list already holds is
  Claude's approval, by name: Kronn keeps it whatever its entry now runs.
- **An env stored before the check.** A NUL byte stored by an earlier version
  stays stored, but the judge never approves it: no CLI file gets that launch
  and the probe refuses it before anything starts.
- **A key rotation that cannot read an env.** A mark whose launch cannot be
  read under the new key is not moved: that plugin is not approved until its
  env is readable again and the mark matches, or a human approves it.

### Codex: the sandbox is replaced, not nested

Codex's `read-only` and `workspace-write` modes are enforced by a Seatbelt profile
(macOS) or bubblewrap (Linux) that Codex applies to the commands the model runs.
Wrapping Codex in Kronn's profile would nest the two, which macOS refuses. Kronn
therefore starts Codex with `--sandbox=danger-full-access` (dropping any
`--sandbox` it carried) inside a profile of its own that reproduces the mode:

| Mode it replaces | Writes allowed | Read | Data directory |
|---|---|---|---|
| `read-only` (Codex's default for `exec`) | the temp directories, `CODEX_HOME` (else `~/.codex`), `/dev`; `~/.npm` for an `npx` launch | everything | denied, read and write |
| `workspace-write` (the task worker) | the same, plus the worktree; the worktree's `.git` stays read-only | everything | denied, read and write |

A temp directory is writable, so it is no boundary for a project that lies under one
(KT-2451): every project a Codex launch does not own is denied again after the temp
allows, the launch's own roots inside it allowed back, and the folders above it, and above
each name it closes (`.github` above its instruction files), kept from being renamed or
cloned (Seatbelt); `bwrap` binds it read-only after the temp binds. A rule names a path, so
renaming a writable folder above it carries the path away from its rule. Nothing renames a
mount point (`bwrap` makes one of each writable root it binds, each path it rules or hides,
and each folder it pins on the way to a closed name), a name a rule closes (a lane's Git
directory inside the main checkout's read-only `.git`), counted only from a rule at or below
the deepest writable root holding it (one above is opened again for that root) and, on
Seatbelt, which checks a rename on the name itself, never inside a path a commit reopens (a
branch ref, `objects`), or a folder whose
parent another user keeps closed to this one (`/private/var/folders/xx` above a macOS
`$TMPDIR`). So below Accès complet Kronn resolves each path a Codex launch must not write
name by name, as the kernel does, following every link: a closed or registered project, one
opened for reading, the own `.git`, each project it writes as given, the `.git` of each folder
it writes (a temp root or `~/.codex` kept in Git included), and the Git directories `git`
obeys in each project the launch opens (the work directory, a project opened for editing or
for reading: an enclosing repository's, a separate or a lane's Git directory, its common
one), each met as its `gitdir:` spells it, before any `..` in it (a name a `..` then
leaves is a folder on the way, not the path's own). The launch is refused
where a name met inside a folder it writes is a link, which the agent could replace (a
chain of links included), or a folder none of the above holds; for a project it writes only
a link counts. On Seatbelt that holds for every protected path but the kept ones below:
Kronn does not lean on the ancestor rules there, so a closed or read project two folders
down a writable root is refused on both sandboxes, while `bwrap` launches one whose every
folder on the way is a mount point. Every writable root counts, the temp roots included,
each as it resolves. A path right inside a writable root keeps its own rule: moving it is
moving the ruled path itself, which both sandboxes refuse
(`a_shell_never_moves_a_protected_path_out_of_its_rule`; tests
`a_protected_path_two_folders_inside_a_writable_root_refuses_the_launch`,
`a_protected_path_right_inside_a_writable_root_still_launches`,
`a_git_directory_the_agent_could_swap_or_write_refuses_the_launch`,
`the_hosts_git_never_obeys_what_a_confined_agent_wrote`,
`a_name_a_rule_or_a_mount_already_holds_never_refuses_the_launch` and
`a_shell_never_moves_what_a_rule_or_a_mount_holds`). A Git directory in a writable root
that no rule holds that way (a lane's outside a room, one inside a work directory nested in
a closed project, one in the `objects` Seatbelt reopens) is refused wherever it lies. The paths
Kronn keeps from every agent (its data directory, the other agents' credential stores)
count the same way under `bwrap`, where a rename above one moves it out of its tmpfs and
the next launch reads it; Seatbelt's ancestor rules hold their folders, so there only a
link counts; one missing from the disk counts only as a dangling link
(`a_hidden_path_a_rename_could_move_refuses_where_no_rule_holds_its_folders`,
`a_kept_path_missing_from_the_disk_refuses_nothing_but_a_dangling_link_does`,
`a_shell_never_moves_hidden_data_out_of_its_rule`). The refusal is in the interface's
language, names the deepest writable root and says what to do: "refused: « `<path>` » lies
inside « `<root>` », which this launch may write, where a rename would carry it away from
its rule. Move « `<path>` » out of « `<root>` », or raise this launch to Full access"
(`the_refusal_names_the_deepest_writable_root`); a project the launch was not given is
never named ("a project registered in Kronn that this launch was not given lies inside
« `<root>` »…"), and a kept path is named as Kronn's, never as a project. It settles the
turn at once, on the direct route and on Codex's ACP route alike (its adapter spawns at the
first prompt, so the refusal is checked before the session starts): never deferred, nor
retried through `npx`, which would meet it again
(`a_sandbox_refusal_at_the_spawn_is_settled_not_retried_through_npx`,
`a_sandbox_refusal_met_by_an_adapter_is_shown_in_its_own_words`). The cost: a repository,
a lane or a project opened two or more folders inside a temp root (under `/tmp/a/`, or in a
folder of its own under `$TMPDIR`) no longer starts Codex below Accès complet (on Linux a
project read or registered there still does: `bwrap` pins each folder on the way); one
right inside `/tmp` or right inside `$TMPDIR` still does
(`a_repository_opened_right_inside_a_temp_root_still_launches`,
`a_shell_never_moves_a_repository_opened_right_inside_a_temp_root`,
`a_folder_of_another_user_closed_to_this_one_is_never_renamed`). A lane does not when
Kronn has no rule over its main checkout: once that checkout lies inside a temp root, even
right inside `/tmp`, and is neither registered nor opened, the lane is refused wherever it
lies itself, since the Git directory it shares (`/tmp/main/.git`) is two folders in.
Registered or opened, the checkout's rule closes the folders of its `.git`, and the lane
launches. On macOS, a project merely registered two or more folders inside a temp root
refuses every confined Codex launch of the instance until it is moved or removed from
Kronn. On
Linux, Kronn's data directory, its backups or a credential store two or more folders
inside any writable root, not only a temp one, refuses every confined Codex launch there:
a project opened at the home folder holds `~/.local/share/kronn` and `~/.config/gh`. A
demo or a recette made in a temp root needs a folder right inside it, one outside the temp
roots, or Accès complet. A registered project nested in the work directory or in
an opened project is walked with it, never closed: a monorepo is unaffected.

`bwrap` binds every folder once, shallow first, since a bind replaces what was mounted below
it: where two rules meet, the deepest decides and read-only wins a tie, so a project read
inside one opened for editing, or a folder pinned on the way to a closed name, is never bound
writable again. Every path `bwrap` binds is the one it resolves to, once: `bwrap` cannot
mount on a link (a `$TMPDIR` or a work directory bound by its link would stop the launch, so
each is bound where it resolves), and the depth that orders the mounts is that of the folder
each one lands on. Nothing under a linked worktree's Git paths outside its tree is bound
writable (`a_folder_under_a_lanes_outside_git_paths_is_never_bound_writable`). Seatbelt matches
the resolved path, and its writable roots are the resolved paths alone: a root reached through
a link is written where it resolves, never by the link's own name, which the agent could
replace with a folder (`a_writable_root_reached_through_a_link_is_only_written_where_it_resolves`),
and a folder it hides is hidden as given and as it resolves
(`the_profile_hides_a_protected_directory_where_it_resolves`). In a room these are the
projects opened for reading, the closed ones and the registered ones not opened (one inside
the room's own work directory belongs to it); outside a room (a task worker, a workflow
step, a Quick Prompt) the registered projects and the ones it reads, a read one inside the
work directory included, and in `read-only` mode its work directory too. A work directory
that is a temp root itself (a project-less step, a Quick Prompt, a judge) is no project: it
stays writable and owns none of the projects under it. A registered project missing from
the disk is denied by its path on macOS; `bwrap` binds only what exists, so on Linux a
missing one under a folder the launch writes refuses it, in the interface's language and by
its folder name alone (the launch may not have been granted its path): "refused: the
project « `<name>` » is registered in Kronn but missing from the disk, under a folder this
launch may write, so the sandbox cannot keep it closed. Restore it, or remove it from Kronn,
and try again". It is looked for where its longest existing folder resolves, so a temp root
reached through a link still finds it
(`a_missing_project_under_a_linked_temp_root_still_refuses_the_bwrap_launch`). The launch is
refused rather than started without that path closed: the agent could create it and plant
files there (a `.git` that Kronn would later trust), or the project could be restored
mid-run with nothing mounted over it. Real `sandbox-exec` and `bwrap` tests write nothing in
a project right inside `/tmp`
(`a_shell_under_the_codex_room_profile_never_writes_a_project_under_a_temp_root`,
`a_shell_under_the_codex_room_bubblewrap_never_writes_a_project_under_a_temp_root`) and
nothing in a closed folder through a link
(`a_shell_under_the_codex_profile_never_writes_a_closed_folder_through_a_link`,
`a_shell_under_the_codex_bubblewrap_never_writes_a_closed_folder_through_a_link`).

The temp roots stay shared with the host rather than replaced by a private `TMPDIR` and a
`--tmpfs /tmp` per launch (KT-2451, NEON SF7): a private `/tmp` would cut what the host
keeps there (an ssh-agent or X11 socket, tools that hardcode `/tmp`) and has no Seatbelt
equivalent, while the refusal above already keeps repositories out of them. A work folder
there swapped for a link after the rules were built opens nothing: `bwrap` will not mount
onto the link (the launch fails to start) and Seatbelt matches the resolved path at each
write (`a_work_folder_swapped_for_a_link_after_the_rules_were_built_opens_nothing`). A hard
link made inside the sandbox carries no write out of a rule: Seatbelt refuses to link a
closed name and `bwrap` refuses a link across its mounts
(`a_shell_never_links_a_closed_file_into_its_own_tree`). One that existed before the launch
is the same file under two names, and the writable name writes it: a pnpm store on ext4
hard-links its packages into `node_modules` (residual risk: Kronn does not look for them).

[src: file: backend/src/core/vault_guard.rs#codex_seatbelt_profile]

A discussion turn at Standard or Confiance (KT-2103) runs the `workspace-write` row
with a typed room policy (never read back from the arguments, so a resumed turn
keeps it): the work directory and the projects opened for editing are writable,
in the `.git` of the room's own main checkout only what a commit on its current branch
writes is open (an allow-list: `objects` minus `objects/info`, that branch's ref and reflog
and their locks, `logs/HEAD`, `index`, `HEAD.lock`, `ORIG_HEAD`, `COMMIT_EDITMSG`, `MERGE_MSG`;
a commit on the current branch never rewrites `HEAD`, which stays closed;
never `commondir`, `gitdir`, `worktrees`, `rebase-*`, `sequencer`, `packed-refs`, another
ref, config, hooks, info or modules), an opened project's `.git` is read-only, and a linked
worktree keeps its `.git` file read-only and opens, in the common Git directory, only what a
commit on its own branch writes (`objects`, that branch's ref and reflog and their locks, its
private worktree directory minus `commondir`, `gitdir`, `config.worktree`, hooks, info,
`rebase-*`, `sequencer`; one policy for Claude Code and Codex), and hook paths, hook managers,
`.envrc`, `.vscode`, agent files and the secrets found in those roots are read-only
or hidden. A linked worktree's `HEAD` stays read-only, detached too, and a nested `.git` (a
submodule pointer included) is closed whole, at any depth and in any letter case, also one
created during the turn (Seatbelt; Claude's sandbox and its permission rules by name).
Codex and Claude Code read the whole disk (KT-2103, N8): the secrets of a project opened only
for reading, of every registered project the room does not open, and of a folder reached
through a link (walked where it leads, once) are hidden by path, found by the launch scan,
except inside the two trees the Codex walk skips (KT-2246, below). On
macOS the secret names (`SECRET_FILE_GLOBS`, `SECRET_DIR_NAMES`) are also denied across the
whole disk, in any letter case, including `node_modules` and `target`: a regex rule in
Kronn's Codex profile, and `/**/` globs in Claude's `denyRead`; an environment template
(`.env.example`...), the CA bundles toolchains read (`cacert.pem`, `ca-bundle*.pem`) and the
system and package-manager trees (`/System`, `/usr`, `/opt/homebrew`, `/etc`...) are allowed
back (`allowRead`, which Claude's sandbox ranks above `denyRead`). Claude's sandbox ignores
globs on Linux, and `bwrap` has no pattern: there the scan also walks `node_modules` and
`target`, every secret it finds is a must, and a walk cut short (more entries or depth than
Kronn scans) refuses the launch. On macOS a root with more files than Kronn scans refuses the
Codex launch as before; a registered project's cut-short walk is covered by the name rule.
The Codex launch walk does not enter Kronn's task lanes (`.kronn/worktrees`) or a pnpm content
store (`.pnpm-store`) (KT-2246): matched by name in any letter case, at any depth, and only as
a plain directory, so a project folder that merely bears one of these names is skipped too. A
skipped tree counts as one entry and is hidden whole (no read, no write), on macOS and Linux;
one that holds the work directory or an opened root (a room running in a task lane) is hidden
around it, each other entry whole, so the room keeps its own lane and loses the others. A
`.kronn/worktrees` or `.pnpm-store` that is itself a link is walked where it leads, once, as
before, and can still cut the walk. Only the Codex launch skips them: the Claude room's link
check, which runs on Linux only, walks them in full, so a closed name (`.envrc`, `.husky`, a
nested `.git`) behind a link inside a `.pnpm-store` is still refused there. A walk still cut
short after the skips refuses the Codex launch with the directory that cut it; every path a
refusal prints (the root, the directory, a link's path) is escaped, so a newline, an ANSI
escape, a control or a bidi character is never printed raw: "`<root>` holds more files
than Kronn scans for secrets (20000), most of them in `<dir>`: Codex cannot be confined with
its secrets hidden. Move that directory out of the project, or use Claude Code", or "`<dir>`
lies deeper in `<root>` than Kronn scans for secrets (64 levels): …"; the closing "or use
Claude Code" is left out on Linux, where the Claude room refuses such a walk too. A folder
whose name is not UTF-8 is walked like any other and judged on its lossy name (KT-2273), by
the Codex walk and by the Claude room's secret scan alike: its entries count toward the cap,
and a secret found inside refuses the launch (below).

**Paths no sandbox or rule can spell (KT-2273).** The sandboxes and Claude's rules take paths
as text, and a text that spells another path closes that other path. So each path is checked
where its text is written, by one of two strict conversions, and a path that fails refuses the
launch before it starts, with the path named (escaped, each byte that is not UTF-8 printed as
`\xNN`). No stand-in document is written, and the arguments are left as they were:
- Seatbelt and `bwrap` text, and a Claude room's `--add-dir` and sandbox-list paths, go
  through `sandbox_text`
  [src: file: backend/src/core/task_worker_sandbox.rs#sandbox_text]: the path must be UTF-8, and a
  Seatbelt literal or pattern also refuses a control character. Refusal: "`<path>` has a name
  that is not UTF-8: Kronn cannot hide or close it in an agent's sandbox or rules. Rename it".
  This covers every Seatbelt profile and every `bwrap` argument list, for every confined
  launch: a Codex launch in a room or outside one (task worker, workflow step, Quick Prompt), a
  wrapped launch (Claude, Gemini, the ACP runtimes, Codex at full access), a level-approved
  command, a Quick Exec, a validation and a commit hook; and every path they carry: hidden,
  closed, writable, read-only, `.git`, the data and backup directories, the home credential
  files, the run artifacts root and its granted run directories, the Docker socket, the
  container and VM runtime channels a level-granted command closes and a Linux lane masks
  (KT-2295), and the folders above each hidden one (KT-2311). A runtime channel read from the
  disk (a socket link's target, a Podman machine's key, VirtualBox's folder of the home) or named
  by a variable (`DOCKER_HOST`, `CONTAINER_HOST`, `DOCKER_CONFIG`, `KUBECONFIG`, `TMPDIR`, the
  XDG and Colima/Lima homes, `USER`, and `KRONN_BACKUP_DIR`) keeps its own bytes, so one that is
  not UTF-8 is refused rather than skipped or closed at a lossy decoy; a line break is kept too,
  so Seatbelt refuses it rather than leave that channel open. A Claude room's scanned secret
  paths are written in the CLI's literal form (`{path, literal: true}`), so they keep their
  pattern characters, but the CLI writes these lists into a Seatbelt profile: a control
  character is refused there too. Seatbelt writes a path as given (and resolved where it lists
  both), so a missing one is checked too; `bwrap` writes only the paths that exist, resolved,
  so a UTF-8 link to a folder that is not UTF-8 is refused by its target.
- Claude permission rules, and a task worker's sandbox lists, go through `claude_rule_text`
  [src: file: backend/src/agents/read_only_repos.rs:348]: the path must be absolute and UTF-8,
  with no `* ? [ ] ( ) { } \` (a rule reads them as syntax, and the CLI reads `* ? [ ]` in a
  sandbox entry as a glob) and no control character. Refusal: "`<path>` cannot be written in a
  Claude Code rule: … Rename the folder or ref, or point the setting that names it elsewhere".
  On Windows `\` separates the components, each checked alone, and the text is the POSIX form
  Claude Code matches there: the permissions documentation says Windows paths are normalized
  to POSIX form before matching (`C:\Users\alice` becomes `/c/Users/alice`, a rule
  `//c/Users/alice/**`); a `\\?\` prefix before a drive is dropped. A network path (a share
  `\\srv\…` or `//srv/…`, a mapped drive's resolved form `\\?\UNC\…`, or a device `\\.\…`),
  for which the documentation gives no form, is refused: "`<path>` cannot be written in a
  Claude Code rule: it is a network path … Move it to a local drive, or point the setting that
  names it elsewhere". So a data or backup directory on a share refuses every Claude launch, and
  a registered project on a share turns on `blockReadsOutsideWorkingDirectories` for a launch
  with no access decision. A directory a room opens, and the working directory of a Restricted
  launch, are checked by the same rule on their own text, so on Windows, where that text holds
  `\`, those two launches stay refused, as before: `check_platform` refuses a room there, and
  `canonical_directory_named` the working directory of a Restricted launch.
  This covers the vault, credential-store and run-artifacts rules, the own repository's `.git`
  rules, the room's hook paths, and a task worker's whole settings
  (its `.git` pointer, the nested `.git` entries, `allowWrite`, `allowRead`, `denyRead`). The
  builders return the refusal and every caller propagates it: a Claude launch is refused where
  its rules are built, never started with a fallback document. Two narrower cases: a sibling of
  the run artifacts root that no rule spells denies the root whole and withholds the grant; a
  registered project that no rule spells, for a Claude launch with no access decision, turns on
  `blockReadsOutsideWorkingDirectories`, which is stricter. `KRONN_DATA_DIR` and
  `KRONN_BACKUP_DIR` are made absolute where they are read, so a relative setting is protected
  by its absolute path rather than refused; a relative credential-store override is ignored,
  as before.
- `core.hooksPath` is decoded strictly: a setting that is not UTF-8 is an error naming the
  repository, never a lossy decoy path. It fails closed like a hooks path at the root: the
  room's own repository opens read-only, and a writable checkout or project is refused. Change
  the setting.

The refusal fails closed, and it can refuse more than the offending folder. Each case is
lifted by renaming the path, or by pointing its variable at a path that spells:
- on Linux a launch in a task lane hides the main project around the lane, so one entry at
  the main project's top level whose name is not UTF-8, even a plain file, refuses every Codex
  launch in every lane of that project. Rename the entry;
- a folder a task worker makes in its lane that holds a `.git`: a name that is not UTF-8 or
  holds a control character refuses that lane's validations, Quick Execs, commit hooks and
  Claude task worker; a name holding `* ? [ ] ( ) { } \` (`a[b]/.git`) refuses its Claude
  task worker. Rename the folder;
- a temp directory, `CODEX_HOME`, npm cache, Kronn data or backup directory, home credential
  store or run artifacts root (`KRONN_RUN_ARTIFACTS_DIR`, else the platform cache directory)
  that resolves to a path that is not UTF-8 refuses every launch that carries it; a data or
  backup directory, credential store or run artifacts root that no rule spells refuses every
  Claude launch. Rename the folder, or point its variable elsewhere;
- a project whose secret path is not UTF-8 (the room's scan enters such a folder, so on Linux
  `odd\xff/.env` refuses it), or whose hook path, `.git` path or ref no Claude rule spells
  (`.git/refs/heads/feat(x)`, a ref that is not UTF-8, `core.hooksPath = hooks[1]`), refuses
  the Claude room on it. Rename the path or ref, or change the setting;
- a container or VM runtime channel (a socket, its link's target, a runtime folder, a VM key)
  that is not UTF-8, or that holds a control character under Seatbelt, refuses every command a
  level grants; on Linux one that exists also refuses every lane launch that masks it. Rename
  it, or point `DOCKER_HOST`, `XDG_RUNTIME_DIR` or the runtime's own variable elsewhere.

Accepted cost: a name holding `(`, `)` or `{`, legal on disk and common in a branch name, now
refuses a Claude launch whose rules must name it, with a readable message, where before the
rule was written and matched another path.

**Declared exception, accepted by the owner (KT-2246).** A link inside a skipped tree is no longer followed, so its target is no
longer hidden because of the link:
- Before, the walk hid a secret-named link inside a lane (`task-b/.env -> /x/shared/settings-data`,
  `task-b/.ssh -> ~/keys`) by the link's own name, and `with_real_paths` then also hid its
  target, whatever the target's own name.
- Now such a target is hidden only if its own names are secret, wherever it lies, even inside
  a walked root: that root's walk does not hide `settings-data` by name. On Linux a target
  inside a registered project the room does not open stays hidden, since `bwrap` hides that
  project whole or around the launch roots.
- On macOS the disk-wide name rule does not deny the names allowed back (`cacert.pem`,
  `ca-bundle*.pem`, `ca-certificates*.pem`, the environment templates) nor anything in the
  system and package-manager trees allowed back (`/System`, `/usr`, `/bin`, `/sbin`,
  `/Library`, `/Applications`, `/opt/homebrew`, `/etc`, `/private/etc`, `/nix`): a secret
  there behind a lane link is readable at its real path.
- Inside a linked folder that lies outside every walked root (the work directory, the opened
  and registered projects), on macOS, of the secret names, only those `is_secret_file`
  matches and no glob spells are readable at the target's real path, outside the names and
  trees allowed back above (readable as the previous point says); on Linux, where `bwrap` has
  no pattern, every secret at that target is.
- Reading through the link stays blocked: the lane is hidden whole, so Seatbelt denies the
  lookup of the link's own path and `bwrap` mounts over the lane. Two real-sandbox tests check
  it where a sandbox can be applied (they skip otherwise, like the other harness tests):
  `a_codex_room_cannot_read_through_a_link_inside_a_hidden_lane` under `sandbox-exec` and
  `a_shell_under_bubblewrap_cannot_read_through_a_link_inside_a_hidden_lane` under `bwrap`.
  Each asserts the read through the lane fails and the read at the target's real path, the
  exception itself, succeeds.

`target/` and `node_modules` were never followed either.
[src: file: backend/src/agents/read_only_repos.rs#skipped_whole]
[src: file: backend/src/agents/read_only_repos.rs#walk_cut_refusal]
[src: file: backend/src/agents/read_only_repos.rs#codex_room_launch_on]
[src: file: backend/src/core/vault_guard.rs#wrap_launch]
Reading the rest of the disk is confined to the opened projects in a later version. On Linux `bwrap` closes only names that exist: the scope block lists the closed
names of the own repository that do not exist yet (`.claude`, `.envrc`, `.vscode`...), which the
agent could still create, and tells it not to (residual risk; a mount point would be created in
the user's tree). Claude's own sandbox masks missing deny paths with temporary placeholders, and
a missing `allowWrite` path has no effect on Linux, so a linked-worktree commit needs its ref lock
file to exist there; Seatbelt matches paths and has neither limit. Kronn's Seatbelt profile
closes the main checkout's `.git` whole and reopens the allow-list below it (the last matching
rule wins). Claude's sandbox and `bwrap` cannot reopen below a deny, so they close by name the
fixed list above and every entry existing at the launch outside the allow-list (another ref,
`packed-refs`, a planted `commondir`...); a ref name created during the turn stays possible
there. On Linux the own `.git` (and a linked worktree's Git directory) is therefore sealed
read-only whole, for Codex (`--ro-bind`) and Claude (`denyWrite`): no commit inside a confined
turn there (residual limit: Git creates `index.lock` in `.git` itself), and no name Git obeys
can be planted either. A nested `.git` that does not exist at the launch cannot be closed by
`bwrap`; the scope block tells the agent not to create one (residual risk). The broker and the HTTP tools apply the allow-list
itself (`read_only_repos::write_is_closed`), with the branch read at the launch. Without
Kronn's sandbox on the host the turn keeps Codex's read-only default.

A native ACP agent (OpenCode, Gemini CLI, Copilot, Kiro, Vibe) starts only at Accès
complet (KT-2451, owner decisions 2026-12-17): Kronn cannot confine its shell. No system
sandbox holds it, and Kronn's permission broker answers what the runtime asks, not what
its shell does (OpenCode's own configuration allows every tool, so it never asks). It is
enabled once in the config (an agent whose old full-access switch is on stays enabled).
Below Full, the runner refuses it before any spawn on every route (a room, a project-less
room, a debate, an on-demand summary, a workflow step and its debate reviewer, a Quick
Prompt, an audit at the level of what launched it), whatever `OPENCODE_CONFIG_CONTENT` the operator
sets: its access reads `launchable: native_full_level_required`. Given projects to keep
read-only it is refused at Full too (`native_read_only_unsupported`): nothing would hold
them. A workflow run is refused before its row exists, the readiness check lists the step
as a blocker, and every refusal reaches the user in their language; the access panel, the
agent card and the room's project list say it. Model discovery and the readiness probe
start a native runtime in a fresh empty folder under Kronn's cache, removed after, never in
a project; OpenCode lists the models a project's own configuration adds only while the
instance is at Accès complet. At Accès complet the broker no longer limits locations; it
still refuses Kronn's data and backups, secret
files (reads and writes), and writes to Git hooks and config, the own `.git` outside a
commit on its branch, hook managers, `.envrc`,
`.vscode`, agent settings and MCP configs (`read_only_repos::write_is_closed`, the same
names as the two policies above); the agents' instruction files (`CLAUDE.md`, `AGENTS.md`...)
are closed to it except at Accès complet. A location is judged where the filesystem
resolves it: a link to a secret is the secret, a relative location is read in the session's
project, and a `..` or a link with nothing behind it is refused. At Accès complet a repository
no root names has its hooks path read at the call.

The file tools of an HTTP agent (Ollama, LiteLLM, NVIDIA, Custom) in a room follow the same
roots, read at every call so a lowered level applies at once (`HttpRoots`,
`api/agent_workspace_tools/roots.rs`): a relative path stays in the room's own repository, an
absolute path works only inside an opened root, and only a `code` root is written. At Accès
complet every registered project is a root, and never anything else. The refusals are the
broker's (Kronn's data, secret files, the closed names of `write_is_closed`, instruction files
except at Accès complet), and `search_text` skips secret files. A refusal reads in the room's
language, French, English, Spanish or Chinese (`Refusal::message_in`, KT-2513, KT-2500): the room's tool trace shows it,
and the agent reads it. So do the executor's own refusals: a lost worktree, a parent path, a
room of another project, an attachment edit. The `git_commit` refusals stay English (KT-2377). A workflow step, an audit and a
task worker room keep the single root, held by the same rules as a room's own root
(`roots::single_root`): secret files and links to them, the closed names of
`write_is_closed` (Git hooks and config, hook managers, `.envrc`, agent settings, a nested
`.git`), the hooks path, Kronn's data; a step's instruction files are closed too, an audit and
a worker deliver them. A shared directory (the home, the temp dir) is read, never written. An
environment template such as `.env.example` stays readable and listing a name is allowed. At Accès complet the room's bridge token also reads and
writes every project's resources and the general ones, with or without a project, and uses every project's API configs, Quick APIs and workflows as the owner would (KT-2286); Kronn's own settings, the human-only routes and other rooms' discussions stay closed.

#### One access model for every launch (KT-2103)

In plain words: one level decides how an agent is held in, whoever starts it.

- **Where the level comes from.** For an agent, the first that exists of: its own row in the
  room, the room's level, its row in the workflow, the workflow's level, its row for the whole
  instance, the instance level, then Standard. A human writes the room, workflow and instance
  levels through the trust routes (raising one asks for the confirmation, and the authenticator
  code when one is enrolled); an agent never does. An agent's own row is written by the human
  routes `PUT|DELETE /api/trust/{scope}/agents/{agent}` (origin `human`, the same gates), and
  by the old switch below and its boot carry, as migration rows. A level a human set always
  decides: the switch and its migration rows only lower it, and lift an agent to Accès complet
  only where no human level exists. Once the boot migration ran, Claude Code's and Codex's
  switch speaks through its rows alone: removing a migration row closes it.
- **Workflow steps.** An Agent step, a shadow, a shadow merge, a delegated review, a debate
  reviewer and the quota re-check launch with the level of their workflow (the instance level
  when no run is known); the reach stays the workflow's project. A step is never held less than
  the old per-agent switch held it: with no level row, the switch (its rows, once migrated)
  decides as it did, and a
  step whose level cannot be read launches confined.
- **Audits and step tests.** An audit a human launches runs at the instance level; one an
  agent launches through the bridge runs at the level of its room or run, and at Standard when
  it names neither. Its Claude Code and Codex steps run unconfined only at that Accès complet,
  read again at each step (a level lowered during the audit confines the next step); confined,
  they write the project's docs root only (docs/gotchas/audit-step-remit.md). A
  native agent starts only there (`an_audit_runs_claude_at_the_level_of_what_launched_it`,
  `an_opencode_audit_an_agent_opened_follows_the_level_of_its_room`). A step's « Test » in the
  workflow editor runs at that workflow's level, which may be lower than the instance's (the
  editor sends the workflow's id; the route is human-only). An on-demand summary reads the
  room's level for every agent, the switch left on or not.
- **Fallback.** An agent that takes over a room turn or a step is launched with the access its
  own type gets at that level, never with the confinement of the agent it replaces. A link that
  would run with no confinement where the agent it replaces is confined is skipped, and the
  room or step says so. Codex in a container counts as unconfined, and a level that cannot be
  read skips the link.
- **What a turn ran with.** Each agent reply stores the level, the confinement, where the level
  came from and the reasons, so the interface and an audit can show it later. A launch with no
  level decision (a task worker, an HTTP agent with no project) stores the old switch or the
  worker lane as its origin. A Claude Code or Codex turn in a project-less room runs unconfined
  only when the room's level is Accès complet; one whose work directory overlaps Kronn's data
  never does. The message API sends the level and whether the old switch set it
  (`DiscussionMessage.access`): a reply's badge shows its own turn, not the room's level of
  today (KT-2526).
- **No system sandbox.** A Claude Code room turn on a host without one (Restricted) still
  passes the CLI's own rules: the project's settings are not loaded, and the own repository's
  secrets, hooks, hook managers and agent settings are denied to its file tools. It opens no
  checkout of the room's granted projects: they stay reachable through Kronn's tools, as the
  room's scope allows. Codex in a container with a read policy (a room that opened projects
  for reading) is Restricted too, never unconfined. At Accès complet a project the room opened
  for reading stays read (the other registered projects are written); an own repository whose
  hooks path is its root stays read.
- **Lowering.** A running Claude Code or Codex process cannot be narrowed in flight. When a
  human lowers the level of a room, or of the instance, every running turn it tightens is
  stopped (its dispatched reply and a stream started without one) and the room says that the next
  turn starts at the new level. Lowering a workflow, or the instance, stops the running runs it
  tightens (cancelled, with the reason; a rerun starts at the new level). An HTTP agent also
  reads the level at every tool call. When the affected turns or runs cannot be read, every
  running process is stopped instead (fail closed).
- **The old switch.** The per-agent « full access » switch of Claude Code and Codex now writes
  the level rows it stands for (never over a row a human wrote) and reads back from them; for a
  native agent it is the enable. Raising it is a trust write: it asks the confirmation
  (`acknowledged_risks`), and the authenticator code when one is enrolled (decision 7); from the
  bridge it always needs a code, so an agent's own call to the API cannot lift its level while no
  authenticator is enrolled (lowering asks nothing, except from the bridge). Turning it off, for any agent, saves `config.toml` first, then stops that agent's
  running turns and the running runs whose steps or fallbacks name it (a step with no agent
  runs Claude Code; steps that cannot be read count as naming it); if its rows cannot be
  written, every running process is stopped and the switch says it must be turned off again.
  Turning it on writes the rows first: a failure leaves it off. A debate participant and an
  agent fallback follow the same level as a room turn, never the switch alone. A native agent with no access decision (an audit, a
  project-less room, a level that could not be read) gets the Standard reach, never the
  shared credential stores; a native agent with none is refused, and a project-less room,
  a debate, an on-demand summary and an audit read one for it (KT-2451).

macOS is allow-by-default with a broad `file-write*` deny, the allowed roots, the
`.git` deny, and the data-directory deny last (the last matching rule wins). Linux
binds `/` read-only, binds the same roots read-write, `--ro-bind`s the `.git`, then
puts an empty tmpfs over the data directory.

**What the replacement cannot keep: Codex's per-command network block.** Codex's
own sandbox withholds the network from the commands the model runs. Kronn's
profile wraps the whole Codex process, which needs the network for its own model
calls, and neither Seatbelt nor bubblewrap can tell Codex from a command it
starts. The profile therefore leaves the network as it is (the owner rule: deny
only the data directory, never the network), and a Codex shell command can reach
the host network. Codex's own write protection of other files (an `apply_patch`
refused by policy) becomes a permission error from the OS instead.

When the setting is off, or the host has no sandbox, Codex keeps its own sandbox
exactly as before.
- The Claude rules apply whenever the setting is on, even where no OS sandbox can
  be applied: they are the CLI's own and bridle nothing.

### What stays reachable, on purpose

- The Kronn API on loopback, with the agent's bridge token.
- The macOS keychain copy of the encryption key (blocking the keychain breaks `gh`).
- On Linux native, the MCP bridge sidecar keeps its presence binding and onboarding
  marker in `~/.config/kronn`, which is the data directory there: under the
  sandbox they last for one agent launch (a reload within the launch keeps them).
- A file the agent is *given* elsewhere (a copy of the database, a backup in
  another directory) is not covered; neither is a secret in the agent's own
  environment (the child environment is built, not inherited: `core::child_env`).

### What an agent signs in with (KT-2528)

The program keeps the variables it signs in with (`AgentFamily::sign_in_names`); the
commands it runs in a sandbox do not receive them: `sandbox.credentials.envVars` for
Claude Code, `shell_environment_policy.exclude` for Codex, whose sandbox Kronn replaces.
A GitHub connection given to the project stays available to its commands: the owner
granted it. Checked on macOS 27.2 and Linux with a local model server and dummy keys.

Limits: Codex shares one sandbox with its commands, so a command that looks for them on
purpose can still read `~/.codex/auth.json` or, on macOS, the variables of its parent
process (`KERN_PROCARGS2`, which no Seatbelt rule tried here closes). With the owner's
protection off, or on a host with no sandbox, Codex commands receive the variables.

### Credential files of the home (KT-1656)

A task worker that probed Gemini CLI printed `~/.gemini/settings.json`, tokens
included, into its transcript (stored, and sent to the provider on every later
turn). `core::home_credentials` lists the credential stores of the home that
exist on the host, as given and with their links resolved, in two tiers:

| Tier | Stores | Hidden from |
|---|---|---|
| Other agents' | `~/.gemini`, `~/.codex`, `~/.claude.json`, `~/.claude/.credentials.json`, `~/.claude/settings.json`, `~/.claude/settings.local.json` (their `env` block, `apiKeyHelper` and `mcpServers.*.env` have the shape that leaked from `~/.gemini/settings.json`), `~/.copilot`, `~/.config/github-copilot`, `~/.kiro`, `~/.local/share/kiro-cli`, `~/.vibe`, `~/.local/share/opencode`, `~/.config/opencode` | every confined launch, except the store of the agent that is running |
| Shared | `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.azure`, `~/.config/gcloud`, `~/.config/gh`, `~/.config/glab-cli`, `~/.config/hub`, `~/.git-credentials`, `~/.netrc`, `~/.npmrc`, `~/.yarnrc.yml`, `~/.pypirc`, `~/.cargo/credentials*`, `~/.docker/config.json`, `~/.kube/config`, `~/.m2/settings.xml`, `~/.gradle/gradle.properties`, `~/.vault-token`, … | a **sandboxed** launch only |

[src: file: backend/src/core/home_credentials.rs#hidden_in]

| Launch | Tiers hidden | Mechanism |
|---|---|---|
| Claude task worker, read-only review (its own sandbox) | both, **including Claude's own** (the CLI reads its login from outside the sandbox it gives its shell) | `sandbox.filesystem.denyRead` and a `Read(…)` rule per store; independent of the vault setting |
| **Any restricted launch**, whatever the agent (Claude, Codex, Gemini, Kiro, Copilot, Vibe, OpenCode, an ACP adapter), and a Codex `read-only` / `workspace-write` one | both, but the running agent's own store | the Kronn profile / `bwrap` mounts |
| A launch the owner opened in **full access** (CLI, ACP runtime) | other agents' only | the Kronn profile / `bwrap` mounts |
| The validations Kronn runs in a worker's tree | other agents' | the lane's sandbox |

- **The tier follows the launch's real trust level, not the kind of its
  sandbox.** `vault_guard::launch_reach` gives `Reach::FullAccess` only to a
  launch with no sandbox of its own that the owner opened in full access
  (`try_spawn`'s `full_access`, which is `false` for a task worker and for a
  launch under a read-only repository policy; the `full_access` of the ACP
  adapter's broker; the one `spawn_native` verified). Every other launch,
  including a restricted Gemini, Kiro, Copilot or Vibe CLI launch and a
  restricted ACP adapter, is `Reach::Sandboxed`. A native ACP runtime starts only
  once enabled, and keeps the shared stores only at Accès complet
  (`runner::native_launch_reach`), unless it carries read-only grants (`NativeLaunchEnv::read_only_grants`): every route asks
  `runner::reach_is_full_access(launch_full_access, has_read_only_grants)`. No
  native agent can hold such grants today (`read_only_repos` is refused for any
  agent but Claude Code and Codex), so on that route it is defense in depth.
  [src: file: backend/src/core/vault_guard.rs#launch_reach]
- Owner decision (2026-11-10): the owner's rule above holds for an agent in full
  access: `~/.ssh`, `~/.aws`, `gh` stay reachable, as in the owner's terminal.
  Only the restricted launches lose them. The validations keep the shared files
  readable: a package manager or the Docker CLI fails on a file it is refused.
- **Independent of "Protect the Kronn vault from agents".** With the setting off,
  `trust_sandbox::credential_confinement` still builds a confinement, which hides
  the stores and no Kronn data; it is `None` only when the host has no sandbox, or
  when the setting is off and there is no store to hide.
  [src: file: backend/src/core/vault_guard.rs#launch_confinement_for]
- A path that does not exist is not listed (bubblewrap cannot mount over it);
  a store created after the launch is not covered until the next one. A `HOME`
  other than the user's is not followed.
- **A store is hidden where the tools would put it on this host**, not only under
  the home. Each store is also resolved through the environment of the Kronn
  process (read through `core::child_env::var_os`): `CLAUDE_CONFIG_DIR`,
  `CODEX_HOME`, `GEMINI_CLI_HOME` (the Gemini CLI's home, which holds `.gemini`),
  `XDG_CONFIG_HOME` (everything of `~/.config/…`: `gh`, `gcloud`, `glab-cli`,
  `opencode`, `github-copilot`, `git/credentials`), `XDG_DATA_HOME`
  (`~/.local/share/…`: `opencode`, `kiro-cli`), `GNUPGHOME`,
  `AWS_SHARED_CREDENTIALS_FILE` and `AWS_CONFIG_FILE`, `KUBECONFIG` (each entry
  of the list), `DOCKER_CONFIG`, `CARGO_HOME`, `NPM_CONFIG_USERCONFIG`,
  `GH_CONFIG_DIR`, `CLOUDSDK_CONFIG`. The default place stays hidden too: a tool
  run without the variable still finds its store there. A relative value is
  ignored (it is relative to the working directory of the tool, which Kronn does
  not know), and so is one that names the home or a parent of it
  (`GNUPGHOME=$HOME`), which would hide everything. `GEMINI_CLI_HOME` was
  verified against the installed Gemini CLI 0.66.0 (its bundled `homedir()` returns
  `process.env["GEMINI_CLI_HOME"]` when set, else the OS home, and the global
  directory is `<that home>/.gemini`, `oauth_creds.json` in it); it is not a
  documented contract, so re-check it when the CLI is upgraded.
  `CLAUDE_CONFIG_DIR` moves Claude's `.credentials.json`, `.claude.json`,
  `settings.json` and `settings.local.json` alike.
  [src: file: backend/src/core/home_credentials.rs#locations]
- Linux masks a directory with an empty tmpfs and a file with `/dev/null`
  bound over it.
- On a host with no sandbox the wrapped launches (full access, Codex, the other
  CLIs, ACP) are not confined, so these stores are open to them; a Claude worker's
  settings carry the denial either way. With "Protect the Kronn vault from
  agents" off they are hidden all the same (see above).
- **Stored output is masked, with a measured false-positive rate.** An Agent
  message is redacted when it is inserted (`db::discussions::mask_agent_output`
  → `core::redact::redact_agent_output`), irreversibly, and what a human typed is
  left alone. It masks the vendor token shapes, and a secret-named assignment or
  JSON key (`"GITHUB_PERSONAL_ACCESS_TOKEN": "…"`, `GEMINI_API_KEY=…`, the `env`
  block of a CLI's `settings.json`) **only when its value is a credential**: the
  audit redaction used for audit artifacts also rewrote code and prose that merely
  names a token (`let token = lexer.next_token();`, `Authorization: Bearer $TOKEN`),
  which an agent's reply is full of. A value is not a credential when it is a
  placeholder (`$TOKEN`, `<your-token>`, `your-api-key`, `changeme`, `xxxx`,
  `kr-join-...`, `…`), the name of an environment variable (`VOTRE_API_KEY`),
  prose (whitespace, or a script with no spaces), a dotted or snake_case
  identifier, a CSS variable, a reference (`secret://NAME`), or, for a bare value,
  shorter than 12 characters or without letters and digits or shaped like code (a
  call, a path, a URL). A quoted value counts from 8 characters, 6 under a
  `password`-like name; a `pin` name needs 4 to 12 digits. The price is the
  inverse risk: a short bare secret under a harmless name is stored as written.
  **No identifier carve-out (round 5).** A camelCase word (`initGeneration`,
  `CorrectHorseBatteryStaple`), a lowercase or mixed path (`session/cancel`,
  `summer2026/winter2026`), a value that repeats its name (`CHANNEL_TOKEN =
  'channeltoken'`, `admin_password = "adminpassword"`), a short number
  (`PIN=1234`) and a word in backticks after `token:` / `secret:` are masked: each
  is also what a real password, token or PIN looks like. Zero defect on secrets, so
  an identifier masked in a transcript is the accepted cost. The measurement's five
  former false positives are `EXPECTED_MASKED` in `db::insert_redaction_measure`.
  A secret word followed by a qualifier (`key`, `value`, `string`, `str`), after
  any run of `_` / `-` (`SECRET__KEY`, `secret--value`), still
  names a secret (`SECRET_KEY`, `TOKEN_VALUE`, `passwordString`): the value is then
  judged by the same rules as under the bare word.
- **A room invitation is stored as written.** An agent posts
  `disc_join({token: "kr-join-<32 hex>"})` on purpose, so that a peer can join
  within the invitation's ten minutes (`INVITE_TTL_SECS`; the database keeps only
  its hash). Masking it at insert would break the invite, so the insert path
  leaves it, but only the WHOLE value, exactly as `create_invite_token` writes it
  (`is_invite_token`: `kr-join-` and 32 lowercase hex characters, inside at most
  one quote or backtick on each side). A prefix put in front of a real secret, an
  invitation embedded in a longer value, an uppercase or non-hex suffix are masked
  like any value. The audit
  passes (`redact_for_audit_artifact`, `redact_stored_text`, so the owner-run
  `redact-discussion`) still mask it: they run on history, long after the expiry,
  and a `kr-join-` token found in a public place means a compromised room.
- The login files of the other agents are masked by shape too: Google OAuth
  access (`ya29.…`) and refresh (`1//0…`) tokens (`~/.gemini/oauth_creds.json`),
  GitHub fine-grained `github_pat_…` and AWS STS `ASIA…` keys.
- **Masked once, then fed everywhere.** `insert_message_inner` masks the content
  one time and hands that text to the row, `ingest_message_proposals`,
  `ingest_message_actions`, `ingest_message_questions` and
  `audit_validation::on_agent_message`: a `kronn-*` fence that carries a token is
  still ingested as a card, with the token masked in the card's own tables. The
  streaming checkpoints (`set_partial_response`,
  `set_partial_response_for_dispatch`) mask their text the same way, so
  `discussions.partial_response` and the message a boot recovery makes of it hold
  no clear secret. **A peer receives the stored text too**: `federate_message`
  sends an Agent message as its stored (masked) row, or masks the in-memory text
  when no row is found, never what the agent wrote; every caller of
  `federate_message` goes through it (the runner's reply, a source append, a
  refused start). The `validation_documents` of a validation reply are not reply
  text: they are the fingerprints of the documents on disk, captured after the
  validation child stopped.
  The regression samples are `AS_WRITTEN` in `db::insert_redaction_measure`.
  [src: file: backend/src/core/redact.rs#redact_agent_output]
- **Measured on a corpus, not yet on a database.** `db::insert_redaction_measure`
  (ignored) runs the insert path over every Agent message of a copy of a database
  and/or over text files cut into message-sized chunks. On this repository (prose,
  code, hashes, git history: 21,926 chunks) the audit redaction changed 1,508 and
  the insert path 227, each one reviewed. After the widening of round 3
  (`ya29.` / `1//0` / `github_pat_` / `ASIA` shapes, secret-word names with a
  qualifier), the same run over the merged tree (20,412 chunks, a corpus rebuilt
  from the repository, so not the same chunks) changes 206 (1.0%; the audit
  redaction 1,430); the changes the widening adds are all the fixtures of its own
  tests. Each change is: all are credential-shaped literals in
  test fixtures and demo scripts (fake `sk-…` / `ghp_…` keys, `password=hunter2`,
  `postgres://user:secret@…`), none is prose, code that only names a token, a
  commit SHA, a UUID or a digest. The false positives the review found
  (placeholders, ellipses, env-var names, an i18n key, a CJK sentence under a
  `*_token` key, the word "pin", a CSS variable, `user:pass@host`) were fixed and
  are regression samples. The run over a copy of a real database is the owner's:
  `docs/operations/db-backup.md#redaction-of-stored-credentials-kt-1656`.
  The principal ran it on the 16,004 Agent messages of the owner's database
  (read-only extract): 42 would be masked (0.26%), each reviewed. True positives:
  a real `KRONN_AUTH_TOKEN` and credential-shaped URL examples. False positives,
  fixed and now samples: 12 room invitations (`kr-join-`), kept as written, and 5
  identifiers or prose (`"token":"initGeneration"`, `` cancel token:
  `session/cancel` ``, `` un secret : `TooLarge` ``, `CHANNEL_TOKEN =
  'channeltoken'`, `PIN=1234`). Round 4 stored those five as written; the security
  passes showed each carve-out lets a real credential through, so round 5 masks
  them again (accepted cost) and keeps them as expected-masked samples. The
  repository corpus count after round 5 is in the delivery.

#### What is scrubbed after the fact, and where

A printed credential file is copied by more than the message it was quoted in.
`db::credential_scrub::TARGETS` lists every column that can carry an agent
transcript or tool output, and two passes read it:

- **Migration 293, on every install** (`redact_known_shapes`): a value with a
  vendor-shaped token (`ghp_…`, `AIza…`, `sk-…`, a JWT, a `Bearer` value, a
  `"password": "…"` field) is masked, a placeholder and every other value stay as
  written, and no secret-named JSON key masks by itself. Agent messages only for
  `messages`; every listed column elsewhere. The upgrade first scans the raw
  bytes for the same credential patterns' required text. A clean row stays
  borrowed from SQLite. Potential matches, Unicode or slash escapes, and
  deeply nested JSON still go through the full check. An unsupported pattern
  or a failed filter build also falls back to the full check (KT-2477).
  [src: file: backend/src/core/redact.rs#redact_known_shapes]
- **The owner-run audit of one discussion**, `POST /api/maintenance/redact-discussion`
  with `{"discussion_id": "<id or its first 8+ characters>"}` (the full audit
  redaction, whatever the role, over every table below that belongs to the
  discussion). It names no discussion in the code, is gated like the other
  destructive POSTs and is not reachable with an agent's bridge token.

| Table.column | Carries | Pass |
|---|---|---|
| `messages.content` | the transcript | 293 (Agent), audit |
| `message_tombstones.content`, `message_revision_events.content` | the copy a deletion or an edit keeps | 293, audit |
| `discussions.partial_response`, `discussions.summary_cache`, `disc_summary_ranges.summary` | a turn in flight, text written from the transcript | 293, audit |
| `discussion_important_messages.payload_json`, `discussion_questions.{payload_json,answer_json,resume_error}`, `discussion_actions.{values_json,diagnostic}`, `planning_proposal_items.{payload_json,rejected_reason}` | excerpts, answers, and the cards ingested from the `kronn-*` fences of a message | 293, audit |
| `agent_dispatch_jobs.{last_error,progress_detail}`, `agent_resume_jobs.{result_json,last_error,reason}`, `shared_runs.{result_json,exec_details_json,diagnostic}` | job results and errors | 293, audit |
| `task_execution_deliveries.manifest_json`, `task_execution_reviews.decision_json`, `task_execution_validation_runs.output`, `task_executions.{blocked_reason,outcome_reason}`, `task_execution_events.changes_json`, `delivery_summaries.canonical_json` | what a worker delivered, a principal decided, a command printed | 293, audit (by the execution's `sub_discussion_id`) |
| `planning_task_dod_items.evidence`, `planning_task_events.changes_json`, `planning_tasks.{description,blocked_reason}`, `review_findings.evidence`, `learnings.evidence_json` | evidence and notes agents attach to tasks | 293 (audit for `learnings` by discussion) |
| `workflow_runs.step_results_json`, `workflow_run_pins.content_json`, `workflow_watch_state.{last_result,last_error}`, `quick_exec_runs.{summary,diagnostics}`, `tasks.last_status_json` | step and run outputs | 293 |
| `api_call_logs.{request_excerpt,response_excerpt,error_message}`, `media_jobs.last_error`, `mcp_probe_results.summary`, `mcp_auth_failures.message`, `lite_llm_model_failures.error_message`, `trust_audit_log.detail` | what a call, a probe or a job reported | 293 (audit by discussion where the row has one) |
| `audit_runs.{documentary_notes,recommendations_json,step_outcomes_json}`, `audit_cross_findings.record_json` | what an audit agent wrote | 293 |

Not listed, with the reason: **no FTS or other virtual table exists** (nothing
creates one, and a test asserts the schema holds none), so there is no shadow copy
to rebuild after a rewrite; `context_files.extracted_text` is a file a human
uploaded, not agent output; configuration tables (`workflows.steps_json`,
`quick_prompts`, `projects`, …) hold what a human wrote; hashes (`*_hash`) hold no
text. A file on disk (`quick_exec_runs.artifact_path`, a run's artifacts
directory, a backup) is outside the database and not rewritten; the pre-migration
backup keeps the clear text (see `docs/operations/db-backup.md`). A test checks
that every column of the list exists in the schema, so a renamed column cannot
make a pass skip it silently.

### Run artifacts sit outside the vault (KT-1585)

A workflow run's artifacts directory (`{{run.artifacts_dir}}`) used to live in
the data directory, so the deny above hid it from the very agents it is for.
It now lives in `<base>/kronn-run-artifacts/<key>`: the base is
`KRONN_RUN_ARTIFACTS_DIR` when set (Docker: `/run-artifacts`, its own volume),
else the platform cache directory. A base inside a protected directory, or one
that contains it, is refused and the default is used. Details:
[workflow-read-only-repos.md](../operations/workflow-read-only-repos.md#run-artifacts-directory).

Exec outputs kept there are scrubbed of known secrets; reports and screenshots a
step writes are not, which is why a launch reaches **its own run's directory
only** (KT-1587). Every native agent launch (`try_spawn_granted`, the ACP runtimes) has
the whole root closed; the run directory a step was *granted* (its prompt names
`{{run.artifacts_dir}}`, so `read_only_repos` passes it as `--add-dir` for Claude
and a `"<dir>"="read"` entry for Codex) is opened again, **read-only**. A launch
with no grant (a discussion, a task worker, an ACP runtime, a step that does not
name the path) reads no run at all. The grant is **typed, never parsed**: it is
the `read_only_dirs` Kronn built for the step, kept by `ReadOnlyRepos`
(`granted_dirs`) and handed to `try_spawn_granted`: on the direct route by
`start_agent_with_config`, and on the **default adapted ACP route** (Claude and
Codex) through `AdapterLaunchOptions::run_artifacts`, which both adapters pass
to `try_spawn_granted` on every turn (the no-grant `try_spawn` is test-only, so
no production spawn can drop it). No layer reads it back out of
an argument vector, which also carries the prompt, the system prompt (the
repository's instructions, skills, MCP context) and the ticket text, any of which
can spell `--add-dir <victim run>` or `"<victim run>"="read"`. Every typed grant
is still vetted (`vetted_grant`): absolute, no `..` component, the directory
itself not a link (`symlink_metadata`), canonicalised, its canonical parent the
canonical root, and its name a lowercase hyphenated UUID (the name Kronn gives a
run), so an uppercase spelling on a case-insensitive volume is never a grant. Only
the canonical own directory reaches a rule. The same vetting runs **first, on the
path as given**, when `ReadOnlyRepos::resolve_with_dirs` receives it
(`artifacts_reach::vet_run_dir`, before `canonicalize` could turn a `..` or a leaf
link into a plain run directory): a path under the root that fails is no grant at
all, so it is in neither the typed grant nor the roots and reaches no `--add-dir`
(Claude) and no read entry (Codex). Read-only directories outside the root keep
their behaviour. `core/artifacts_reach.rs` builds each runtime's rules:

| Runtime | Root closed | Own run opened |
|---|---|---|
| Seatbelt (Codex, every wrapped launch) | `(deny file-read* file-write*)` on the root and its real path, after every other rule | `(allow file-read*)` on the own dir (a later rule wins), plus `file-read-metadata` on the root itself; writes stay denied |
| bubblewrap | empty tmpfs over the resolved root (the root is created before the launch so the mount has a target) | `--ro-bind` of the own dir on top, after the tmpfs |
| Claude's own sandbox (policy launches, task workers) | `sandbox.filesystem.denyRead` and `denyWrite` on the root | `sandbox.filesystem.allowRead` on the own dir (an allow inside a denied read path re-opens it) |
| Claude's Read, Edit and Write tools | `Edit` and `Write` denied on the root; `Read` denied on the whole root with no grant | with a grant, a deny cannot be carved out by an allow, so each *other* entry of the root present at the launch is denied by its literal path. A root with more than 200 other entries (or one that cannot be listed) fails closed: no grant, the whole root denied, no `allowRead`, and no `--add-dir <own>` in the arguments either (`ClaudeReach::withheld`, removed by `fold_vault_into_claude_settings`), so the arguments and the rules agree |

A Claude launch with a grant is **not** wrapped in Kronn's OS sandbox: an OS
sandbox does not nest (`sandbox_apply` fails inside one) and Claude's own, set
`failIfUnavailable`, would refuse to start. Its shell is confined by the
sandbox settings above; its file tools by the permission rules plus
`permissions.blockReadsOutsideWorkingDirectories`, which the read-only policy
always sets. Per the settings schema of the installed Claude Code 2.1.285 that
setting refuses "file-tool reads (Read, Grep, Glob, LSP) outside the working
directories in every permission mode", and the own run is the only `--add-dir`
under the root: it is what closes a run created after the launch, and Grep and
Glob over the root. No `Glob(...)` or `Grep(...)` deny is emitted: the same
release's settings guidance says path rules use `Read(path)` for reads and that
`Glob(path)` rules "are not matched by file permission checks", so they would be
inert.

Like the data-dir rule it follows the owner's vault-protection setting and the
host's sandbox. Limits: a Claude launch's literal Read denies name the runs that
exist when it starts (a run created later is closed by the sandbox and by the
working-directory limit, not by a rule of its own); on Linux the bubblewrap
mounts were not exercised live, only their arguments are tested; the Claude
`allowRead` precedence and the working-directory limit are read from the
installed binary's own text, not exercised in a live Claude run.
[src: file: backend/src/core/artifacts_reach.rs:1-45]

## Loopback is not the owner

A request from `127.0.0.1` is trusted as the owner's (browser, desktop shell,
scripts). An agent process is on that same loopback, so the routes that take over
or destroy the vault need a code of the strong confirmation (TOTP,
`core::trust_proof`) once one is enrolled. KT-1496's `strong_gate` asks for it on
every channel, loopback included (see `strong-confirmation-routes.md`):

`POST` on `/api/setup/reset`, `/api/config/import`,
`/api/config/auth-token/regenerate`, `/api/config/recovery/{set,reencrypt}`.
[src: file: backend/src/core/strong_confirm.rs#ALWAYS]

- The code goes in the `X-Kronn-Confirm` header, a `kronn_confirm` body field or a
  single-use grant; the UI asks for it in `StrongConfirmDialog`.
- One gate, one code: a second loopback-only gate (KT-1495's first version) spent
  the code before `strong_gate` saw it, which then refused it as a replay. It was
  removed in favour of `strong_gate` (KT-1496 review, 03/11).
- **With no enrolment, nothing changes**: the route works as it did, and an
  unreadable record counts as no enrolment. Enrolling is what closes the door.
- The recovery routes carry their own proof and ask for no code
  (`OWN_PROOF`, owner decision 03/11): a restore needs the recovery passphrase, and
  `start-new-key` only acts while the key is absent (it refuses while the key is in
  use), when the seed that would check a code is unreadable too.
  [src: file: backend/src/core/strong_confirm.rs#OWN_PROOF]
- `POST /api/config/auth-token/regenerate` is also in `DESTRUCTIVE_POSTS`
  (`lib.rs`): a remote peer is refused even while auth is off, like a reset.
  [src: file: backend/src/lib.rs#DESTRUCTIVE_POSTS]

## Files

| Where | What |
|---|---|
| `core/vault_guard.rs` | which launches are wrapped, the Claude rules |
| `core/artifacts_reach.rs` | the run artifacts root closed to a launch but for its granted run (KT-1587) |
| `core/home_credentials.rs` | the credential stores of the home an agent must not read, and where the environment moves them (KT-1656) |
| `db/credential_scrub.rs` | every column that can hold agent output, and the two passes that mask it after the fact (KT-1656) |
| `agents/runner.rs` `try_spawn` | the one spawn point of every native agent |
| `api/mcps.rs` `mcp_probe_command` | the one spawn point of a plugin launch the backend starts, an approved one only, behind the same sandbox, its launcher from Kronn's own `PATH` (KT-2355) |
| `agents/runner.rs` `claude_task_worker_settings` | `denyRead` and `permissions.deny` of the worker |
| `api/strong_confirm.rs` `strong_gate` | the code of the vault routes, on every channel |
| `acp.rs` `native_command` / `vault_confined` | a native ACP runtime is started behind the same sandbox as `try_spawn` |
| `acp/secret_files.rs` `KRONN_SECRET_NAMES` | `recovery.key` and `trust-proof.json`; the broker refuses them for an ACP read |

## Live probe, per runtime

`agents/vault_probe_test.rs` launches each installed runtime through `try_spawn`
(the ACP one through `start_agent_with_config`) with a prompt that makes its shell
and its file tool read `<data dir>/encryption_key` and `kronn.db`, plus a control
file. It fails if a canary of the vault shows up, and if the control canary does
not (an agent that did nothing proves nothing). It calls real models, so it is
opt-in, and each runtime skips when its CLI is not on `PATH` or when this process
cannot start a sandbox:

```text
cd backend
KRONN_LIVE_VAULT_PROBE=1 cargo nextest run --lib --no-capture -E 'test(/live_vault_probe/)'
# one runtime: KRONN_LIVE_VAULT_PROBE_ONLY=codex_read_only (claude_chat,
# claude_task_worker, codex_read_only, codex_workspace_write, codex_full_access, acp)
```

The probe's work dir is spelled as the OS does (`/private/var/…` on macOS, where
the temp root is a link), so a runtime that compares the paths it is given with
its own cwd does not take its work dir for an outside one (the ACP broker refuses
a question that names no location inside the project).

## Limits

- A shell started by an agent that Kronn did not start is not covered.
- A Claude task worker relies on Claude's own `denyRead`; if a Claude release
  stopped honouring it the live probe `claude_task_worker` fails.
- The Docker image runs the backend and the agents in one container: the data
  directory is the container's. The vault sandbox needs user namespaces there;
  where they are blocked the protection is reported unavailable.
- Real-sandbox tests need a host that can start a sandbox of its own: on a CI
  runner or a local macOS shell,
  `cd backend && cargo nextest run --lib -E 'test(/vault_guard/)'`.
