# Routes that return a secret or destroy data (KT-1496)

An agent process on the same machine can call the Kronn API on `127.0.0.1`
without its bridge token, and loopback is trusted as the human
(`auth_allows`, `local_trusted` in `backend/src/lib.rs`). Once the data directory
is closed to agents (`core::trust_sandbox`), the API is the easiest way out for
secrets and the easiest way to destroy data. When the owner has enrolled the
strong confirmation of KT-1492 (a TOTP authenticator, see
[trust-levels](trust-levels.md)), the routes below ask for it.

**Owner rule: never bridle more than before.** Without an enrolment nothing
changes for anyone, a request carrying a code anyway is untouched, and the UI
only suggests enrolling (Settings › Security). Agents keep everything else.

## What is protected

`core::strong_confirm::protection` decides, from the method and the matched route
pattern. [src: file: backend/src/core/strong_confirm.rs#protection]

| Class | Routes |
| --- | --- |
| Always | `POST /api/config/recovery/set` (the passphrase that wraps the encryption key), `GET /api/config/export`, `POST /api/exports/{approval}/kept` (KT-2580, an export that keeps masked values in clear: from the screen only, and refused with no authenticator), the three `…/reveal` routes (plugin env, provider API key, run variables), `POST /api/config/auth-token/regenerate`, `POST /api/config/network-exposure`, `POST /api/config/sync-agent-tokens`, `POST /api/config/server`, `PUT /api/projects/{id}/github`, `POST /api/human-credentials/revoke`, the instance operations (`POST /api/setup/reset`, `POST /api/config/import`, `POST /api/config/recovery/reencrypt`, `PUT /api/projects/{id}/lane-seeds` (KT-1438, which copies files of the main checkout into task worktrees; the owner may release this one route, see **Lane seeds** below), `POST /api/agents/uninstall`, `POST /api/pages/import`, which can bring code) and **the sensitive deletions** below |
| Conditional (the handler decides) | `POST /api/mcps/playwright/install-browser` once the catalogue version matches and the installer is free (KT-1975). The five **Contact grants** below, after the request passes validation (KT-2369). `POST /api/projects/bootstrap` when it links plugins (KT-2342). `POST /api/mcps/bundles/export` with `include_values` (a passphrase the caller chooses is the same as plaintext); `PUT /api/mcps/custom/{server_id}` when `base_url` changes and `PUT /api/external-api/connections/{id}` when `endpoint` or `media_endpoint` changes (the stored credentials are then sent to the new place); `POST /api/quick-execs` and `PUT /api/quick-execs/{id}` when the request sets the human approval flag (`unmodelled_args_approved`) on a line a human has not already approved; `POST /api/workflows/approve-lines`, the Automation review's approval of the Exec lines it shows across workflows and the enable of those workflows, on every call once the handler finds the lines still those shown, so one code covers the whole list and a list that moved spends none; its proof is the code itself, spent on the one request that names the selection, or a confirmed window whose code was typed for an approval (that code is spent when the window opens, even if the list then moved), and a grant, bound to the route only, is refused (KT-2152, KT-2713; human-only, and the bridge gate refuses a bridge token before its code is spent); `PUT /api/projects/{id}/validations-access` unless it is a strict lowering or changes nothing (KT-2332, **Validations access** below); `POST /api/agents/install` on every call, once the agent's prerequisite is found (KT-2332, **Agent install** below); `PATCH /api/mcps/configs/{id}`, `PATCH /api/mcps/configs/{id}/projects` and `PUT /api/mcps/servers/{server_id}/access-policy` unless the save narrows the plugin's reach or leaves it as stored (KT-2342, **Plugin reach** below); every write of a plugin launch other than the catalogue's own once an authenticator is enrolled: the same `PATCH /api/mcps/configs/{id}`, `POST /api/mcps/configs`, `POST /api/mcps/bundles/import` and `POST /api/mcps/host-discovery/adopt`, and `POST /api/mcps/configs/{id}/approve-launch` (KT-2355, **Plugin launch** below) |
| Asked by the handler, human-only (KT-1491) | `POST /api/discussions/{id}/scope/grants` and `POST /api/discussions/{id}/scope/requests/{request_id}/approve` when the access granted is `code` (a room then edits another project's files); a planning grant, or narrowing a code request to planning, asks nothing. `POST /api/discussions/{id}/questions/{question_id}/answer` when it answers Kronn's Docker elevation card with « this discussion » or « the project » (KT-2332, **Docker elevation card** below); a refusal, and every other card, asks nothing. These routes are not in the gate's list on purpose: they stay human-only, so a bridge token is refused before the handler even with a code, and the proof is read from the headers (`X-Kronn-Confirm`, `X-Kronn-Grant`) |
| Open on purpose | the non-secret maintenance routes `is_destructive` gates (debug log clear, API call log purge, provider quota rearm, audit-runs cleanup, rtk deactivate, `embed-origins`, context-audit baseline, audit attestation, `cleanup-orphan-env`), every plugin write that returns no secret and the host CLI scan (KT-2333: one rule in `is_destructive` gates any `POST`, `PUT`, `PATCH` or `DELETE` under `/api/mcps` and `GET /api/mcps/host-discovery`; only the probes, `test-all`, `check-tokens` and the two bundle previews stay open, and the bundle import, the creation, the host adoption and the launch approval are *Conditional* (KT-2355); the rule reads the route pattern and a source scan requires every plugin writer to sit on a gated route) and every everyday `DELETE` (below); `/api/trust/*` and `POST /api/config/agent-access` (KT-2103: a raise of the old full-access switch is a trust write; these routes ask for the code themselves and refuse a raise while no authenticator is enrolled; asking twice would spend two codes), `POST /api/config/recovery/restore` (it carries the recovery passphrase, its own proof), `POST /api/config/recovery/start-new-key` (the key is lost, so is the seed that would be checked) |

**Lane seeds (KT-1438).** `PUT /api/projects/{id}/lane-seeds` is in `ALWAYS`: a
seed puts files of the main checkout where a task worker and its validations
read them. It is on no bridge token's route list (a bridge token reaches it only
with a code, like every `ALWAYS` route). Three global settings in Settings ›
Worktrees (`server.lane_seeds_*` in `config.toml`) govern it:

- `lane_seeds_copy_enabled` (default on): off seeds nothing into any task
  worktree, whatever a project declared;
- `lane_seeds_adopt_suggested` (default off): on seeds Kronn's suggested
  candidates (`suggest_seeds`) into every project that declared no seeds of its
  own (an empty declaration is a declaration and stops it). A candidate holding a
  secret-looking file is held by the same per-file confirmation as a declared
  seed, until a human confirms that file;
- `lane_seeds_strong_confirm` (default on): off waives the code for the
  lane-seeds save only, and only for the human's own request (`is_lane_seeds_save`
  in `api::strong_confirm::strong_gate`; a bridge token keeps the gate). The
  route stays behind the destructive gate (`is_destructive`: local or token).

Changing any of the three is a `POST /api/config/server`, which is `ALWAYS`: it
asks for the code whatever the setting says, so releasing the lane-seeds route
needs the code once. A reset keeps the owner's three values.
[src: file: backend/src/core/strong_confirm.rs#LANE_SEEDS_ROUTE]

The handler's own secret check stays on top of the code. `PUT /api/projects/{id}/lane-seeds` saves nothing for a newly declared path that is, or holds (bounded walk of its tree), a secret-looking file (`.env`, a key) until the request names that seed in `confirm_secret_paths`, and refuses the save when the tree cannot be checked. The confirmation is stored per file (`lane_seeds_confirmed_json`): provisioning scans the seed again (cached by the source fingerprint) and does not copy a seed holding a secret-looking file nobody confirmed, naming it in the seeding record, until the human confirms it in the settings. The `[lane_seeds]` table of `kronn/project.toml` is only proposed (`profile_seeds`): it never seeds on its own, and adopting it is this same save.

**Validations access (KT-2332).** `PUT /api/projects/{id}/validations-access`
sets `access` (sandbox < docker < full) and `trust_docker` (off < on, KT-2295).
The handler reads the stored pair and judges the request against it in the same
`IMMEDIATE` transaction on the write connection that then writes it
(`reach_change`): a request that narrows a field and widens none is a strict
lowering, saved without a code; a request that widens either field asks for the
code, even if it narrows the other; a request that changes nothing writes nothing
and answers the stored pair without a code (it widens nothing). Nothing a client
sends says "lowering": only the stored values decide, so a forged body cannot
skip the code, and no other save can slip a widening between the comparison and
the write. A proven widening writes both fields and reads them back in one
`IMMEDIATE` transaction (`write_all`): a write that fails halfway leaves the
stored pair as it was. An unknown project answers `not_found` before any code is
asked: the stored pair is read first. A bridge token never reaches this route
without a code (the gate proves it first, so it spends the code even for a
lowering, a no-op or an unknown project: fail-closed), and without an enrolment
nothing asks, as before. The screen confirms a widening itself when no
authenticator is enrolled, and reads the enrolment at the click, not when the
page opened: « Docker autorisé » and the trust-level Docker box open the dialog
the instance raise shows, « Accès complet » keeps its warning.
Tests: `a_save_is_a_lowering_only_when_nothing_widens` (the judge),
`a_projects_validations_ask_only_when_they_widen` (the production router),
`a_proven_save_that_fails_halfway_leaves_the_stored_pair_as_it_was`.

**Plugin reach (KT-2342).** A plugin's credential reaches what its scope, its
project links, its host sync and its agent access policy let through; with an
authenticator enrolled, a save that widens any of them asks for the code, as
validations access does. The judges are pure functions of `core::plugin_reach`,
each comparing the request with the whole stored row:

| Route | Widens (asks) | Narrows or unchanged (no code) |
|-------|---------------|--------------------------------|
| `PATCH /api/mcps/configs/{id}` (`config_widens`) | `is_global` or `include_general` turned on; `host_sync` raised (`None` < `GlobalOnly` < `MirrorAll`: the CLI files, then every project) | a flag turned off, the host sync lowered or kept; `label`, `pinned`, `preferred_interface`, `env`, `args_override` (a new launch is judged apart, **Plugin launch** below) |
| `PATCH /api/mcps/configs/{id}/projects` (`links_widen`) | any project the stored links lack, even when the list keeps its length | a subset of the stored links, in any order |
| `PUT /api/mcps/servers/{server_id}/access-policy` (`policy_widens`) | removing the policy (no policy lets every agent call every path); a rule that admits a caller the stored one refused (`Blocked` < `LocalOnly` < `All`, `Blocked` < `Agents` < `All`, an agent added or a model pin removed or changed); an endpoint added unless `Blocked`; an endpoint removed whose rule was not `All` | setting a first policy; a rule that admits fewer callers; a `Blocked` endpoint added |
| `PUT /api/mcps/custom/{server_id}` (`spec_widens`) | besides a new `base_url` (KT-1496), under a stored access policy, an endpoint (method and path) the stored spec lacked: the broker calls only declared endpoints, so a new one is a path agents may call | the same endpoints, or fewer; any endpoint while no policy is stored |
| `POST /api/projects/bootstrap` | any `mcp_config_ids`: each links an existing plugin, and its credential, to the new project and its agent | no plugin linked |

`LocalOnly` and `Agents` cannot be ordered: a move between them asks, and so
does any change to a stored policy holding an endpoint Kronn can no longer
normalise. A stored policy that cannot be read at all refuses every call through
the plugin, so any request widens it: the owner can still replace or remove it
with the code. The handlers judge in the closure that writes, on the write
connection, after their own validations (a namesake, an unknown interface, a
masked argument, a project or plugin that does not exist): a widening writes
nothing and returns, `Strong::require` asks, and the same closure runs again
proven, so no save can slip between the comparison and the write. A save that
fails one of those validations is refused before any code is asked. A plugin row
that cannot be read is an error, never « not found »: `db::mcps::get_config`
reads that one row and returns a decoding error, so no link is written unjudged
(`list_configs` still leaves such a row out of the overview and the syncs).
Deleting it still works with the code: a delete never widens, so the row goes by
its id and every project is synced again, its reach being unknown. The custom
spec is judged the same way, in the closure that writes it. Bootstrap checks the
agent it names, then that every listed plugin exists, then asks, before it
creates the directory or writes a row: no code is spent on an agent that cannot
run or a plugin that is missing.

Only a person widens a plugin's reach (KT-1026): the three plugin routes and
bootstrap refuse a bridge token, with or without a code, as they did before they
asked for one. The bridge gate refuses them first (`PERSON_ONLY_ROUTES` in
`core::bridge_token`), so a bridge token's code is never spent there. A
request an agent marked comes on the owner's local token and is judged as the
owner's: a widening asks. Without an enrolment nothing asks. The import dialog and a custom
API's form send the scope and the links in one `PATCH`, so a save asks once; a
custom API whose base URL, or declared endpoints under a policy, change in the
same save asks a second time, for the `PUT` of its spec. Declining keeps the
stored scope: the form stays open and says so, and the dialogs show no error.

Out of scope, and why it is accepted:
- a plugin's creation, which brings its own credential. A create that merges
  into a stored row needs the same server, arguments and env; with an empty env
  (a plugin that uses the host's own sign-in) it adds links with no code, as
  there is no stored secret to protect.
- a bundle import, which creates its configs unscoped: not global, outside the
  general discussions (`include_general` is reset, whatever the bundle says:
  the exporter's machine chose it, KT-2333), in no project and with no host sync.
- an adopted host entry, which never widens: a project-local Claude entry is
  linked to the Kronn project at its path when exactly one is there, and no
  adopted entry is written into a CLI file (`host_sync` `None`).

Tests: the `config_widens`, `links_widen`, `policy_widens` and `spec_widens`
unit tests in `core::plugin_reach`; `a_plugin_scope_asks_only_when_it_widens`,
`a_plugin_link_asks_only_for_a_project_it_lacked`,
`removing_the_last_project_narrows_while_the_host_sync_is_on`,
`one_save_carries_the_scope_and_the_links_for_one_code`,
`an_unreadable_plugin_is_never_linked`, `an_unreadable_plugin_is_still_deleted`,
`an_access_policy_asks_only_when_it_lets_more_through`,
`an_unreadable_policy_asks_then_yields_to_the_owner`,
`a_new_endpoint_under_a_policy_asks`, `a_bootstrap_that_links_plugins_asks_first`
and `without_an_enrolment_a_plugin_widens_as_before` (the production router; a
code sent in the `kronn_confirm` body field, which only the gate of a
*Conditional* route reads, proves each route's entry);
`an_adopted_local_entry_never_reaches_the_claude_top_level`.

**Plugin launch (KT-2355).** A stdio plugin's launch is a program Kronn starts
on the owner's machine: from the backend (the probes, `POST
/api/mcps/configs/{id}/probe` and `POST /api/mcps/test-all`, with the config's
decrypted env) and from every CLI file a sync writes (`~/.claude.json`, the
project and general `.mcp.json`, Kiro, `.ai`, Gemini, Vibe), which the owner's
own terminal starts outside any sandbox. It follows KT-2212's model for a Quick
Exec line: a launch a human approved runs; a launch nobody approved runs
nowhere; nothing falls back to running it unapproved.

- **What the launch is.** The command, the effective arguments, every env key,
  and the value of each key the catalogue entry does not declare. A value under
  a declared key is a credential the launch reads, not part of it, except in a
  config synced to the CLI files (`host_sync` other than `None`), where it
  picks whose account the owner's terminal acts as and is part of the launch.
  The catalogue's own launch (a registry server as shipped, no other
  arguments, declared keys only) is always approved, unless it is synced to
  the CLI files with a credential (`plugin_launch::launch_identity`).
- **Approved.** `mcp_configs.launch_approval` holds the keyed digest of the
  launch a human approved (`plugin_launch::launch_digest`, under the instance
  key). A launch is approved when its digest equals the mark; any change of the
  launch makes it unapproved.
- **Asked.** With an authenticator enrolled, every write of a launch other than
  the catalogue's own asks for the code, in the closure that writes (as for
  **Plugin reach**): nothing is written before the code; the proven write
  approves the launch it wrote, but a `PATCH` only over a launch that was
  approved or the catalogue's: a pending launch waits for « Approuver », which
  shows it whole. Without an enrolment `Strong::require` passes,
  so every write approves its own launch, as before.

| Write | Asks when |
|-------|-----------|
| `PATCH /api/mcps/configs/{id}` | the arguments (once KT-2343 put back the masked ones), the env keys or an undeclared value change the launch; an env-only save included; for a config synced to the CLI files, a declared credential too. A move in or out of the CLI files keeps the approval the launch had |
| `POST /api/mcps/configs` | the new config's launch is not the catalogue's (a synced one with a credential included), or it merges into a config whose launch is not approved |
| `POST /api/mcps/bundles/import` | a first import, a re-import, or a late consent (`accept_args_for`) writes a launch that is not the catalogue's; the import is one transaction, rolled back on refusal; a bridge token's import of one needs a code (N1) |
| `POST /api/mcps/host-discovery/adopt` | the adopted launch, new or already stored, is not approved |
| `POST /api/mcps/configs/{id}/approve-launch` | always; the body names the digest the page showed, and a launch changed since is refused |

- **Unapproved = inert.** The probe and `test-all` refuse an unapproved launch
  before the program is looked up: « This launch has not been approved by a
  human; nothing was started. Approve it to use it. » (`launch_unapproved`). No
  sync writes it to a CLI file; an entry the user wrote there, which Kronn does
  not own, stays as it is.
- **Adopted by a scan.** `POST /api/mcps/refresh` asks no code: with an
  authenticator enrolled (or an enrolment that cannot be read, read inside its
  write transaction as a start reads it) a launch it adopts is unapproved and
  waits on the plugin card (« Lancement à approuver »); without one it is
  approved. A restore (`POST /api/config/import`) follows the
  same rule, and skips a plugin whose env names no launch may carry, or whose
  readable values none may, naming it in its warnings; a backup from another
  machine is read by value once a re-encryption makes it readable, which
  approves no such row and names it. A key rotation, a re-encryption of imported rows and a recovery of
  rows set aside carry each approval to its own launch under the key in use,
  and leave every other mark as it is (`rekey_launch_approvals`,
  `remark_restored_launch`); without an enrolment they approve the launch they
  make readable, as a write would. A catalogue update judges each config
  under the entry its row recorded (`mcp_servers.shipped_json`, from the
  binary's catalogue only), never under the new one: a mark of the launch as
  stored under that entry, or a launch that is that entry's own catalogue
  launch, carries to the new launch, enrolled or not. Without an enrolment any
  other launch the judge approved under it keeps its approval, and the start
  then seals every launch as it stands, as a write would: one an older binary
  wrote or changed after a downgrade, one whose entry a release moved or
  removed (`seal_grandfathered_launches`); a row it cannot read keeps its
  mark. Enrolled, a launch nobody approved stays unapproved.
- **One judge.** The probes, `test-all`, every CLI-file writer and Claude's
  whitelist decide with `plugin_launch::approved`, on the env decrypted first;
  an env that cannot be read is not approved.
- **An env no launch may carry.** A name that is empty or holds `=` or a NUL
  byte, or a value that holds a NUL byte, is refused before anything is
  stored, on every write (create, merge, `PATCH`, import, adopt), with
  `plugin_env_invalid`; the scan skips such an entry and lists it
  (`env_invalid`). One stored before is never approved: `approve-launch`
  refuses it, the probe answers `env_invalid` naming the key (`test-all` too,
  from the stored names of a row it cannot read), and the plugin
  card and the project overview show « Variable d'environnement invalide :
  NOM » and do not count it as loaded.
- **Confined, and never hijacked.** An approved launch the probe starts runs
  under the vault sandbox of an agent launch in full access
  (`vault_guard::plugin_launch_confinement`). The launcher is the absolute path
  found on Kronn's own `PATH`, never the plugin's; `bwrap` gets the plugin's
  built env through `--args <fd>` (`--setenv` pairs), off its command line, and
  the stream refuses a pair a NUL byte would split. The probe starts the plugin in its own session (`setsid`) and
  kills the whole process group when it ends.

The plugin card shows the launch to approve, masked by KT-2343's rules. Every
env value is shown, but a declared credential's and one under a name that
names a secret (`plugin_launch::hides_env_value`): a segment of the key,
split at `_`, at a lower-to-upper change and where an acronym meets a word
(`SSHKey`, `OAuth`), that is `KEY`, `PASS`, `PWD`, `PW`, `AUTH`, `SESSION`,
`PAT`, `OTP`, `PSK`, `SEED`, `SALT`, `HMAC`, `PRIVATE`, or `PIN` but before
`VERSION`, `VERSIONS`, `DEPENDENCIES` or `DEPS` (`PIN_CODE`, `APP_PIN`; not
`PIN_VERSION`), or holds `TOKEN`, `SECRET`, `PASSWORD`,
`PASSCODE`, `CREDENTIAL`, `COOKIE` or `MNEMONIC` (among others; `PWD`,
`OLDPWD` and `GOOGLE_APPLICATION_CREDENTIALS` hold paths, and in
`GIT_CONFIG_KEY_<n>` `KEY` is a git setting's name). When its last segment
names a location, the value of `*_FILE`, `*_PATH`, `*_DIR`, `*_HOME` or
`*_SOCK` is shown only when it reads as a path (it starts with `/`, `\\`,
`./`, `../` or a drive letter, or is a home or a variable that ends there or
at a separator: `~/`, `~user/`, `$HOME/`, `${HOME}`, `%APPDATA%\`; a
variable's name in capitals), and that of `*_URL`, `*_URI`, `*_HOST`,
`*_COMMAND`, `*_CMD`, `*_PROVIDER` or `*_ASKPASS` always, since it steers the
launch (`AWS_CONTAINER_CREDENTIALS_FULL_URI`, `SOPS_AGE_KEY_CMD`,
`CARGO_REGISTRY_CREDENTIAL_PROVIDER`). Such a value is never sent (« valeur
masquée »), a credential by its key alone.

A shown value masks every character `redact_stored_text` hides in the whole
value (`plugin_launch::shown_env_value`): the literal text between its marks
is placed back in order; what it rewrites without a mark (`ghp_…` written
`gh*_…`) is placed by a longest common subsequence read from the start and
widened to each run of letters, digits, `-` and `_` it touches, and a word
left with two masked parts masks the whole value, so that no piece of what
it hid shows between them. Of an `http(s)://` URL, the pass drops the
userinfo, the query and a fragment holding `=` or `&` without a mark: they
are read apart, the userinfo masked whole and, of the query, only the values
(`https://h/sse?team=••••••&env=••••••`): its `?`, `&`, `;`, `=` and names
stay shown, a part that is no `name=value` is masked whole, and a query after
a hidden character is masked whole (`{"token":"https://…"}`).
Then word by word as a shell reads it. One reading of the shell
(`plugin_launch::shell_read`) gives the words (split at a space, a tab or a
newline outside quotes and substitutions; `'…'` literal, `"…"` honouring
`\"`), what the shell runs, and whether it can follow the value at all, to
every rule below. The word after one that names a secret (`--api-key x`,
`token: x`, `-u x`, through a lone `=` or `:` and an HTTP auth scheme, which
stays shown: `Authorization: Basic ••••••`) is masked whole, an option too
after a bare short option or a `--long` one holding no `=` or `:`, which
takes the next word as getopt reads it (`-ltoken:` carries its own glued);
a word masked as a
value names nothing (`--token •••••• --require /tmp/m.js`), nor does
`-D<name>`, which carries its value glued: the value is read again with each
`-D<name>` blanked, an option after one takes that reading alone
(`java -Dpassword -javaagent:x` shows it all, `mysql -Dapp -phunter2` shows
`-p••••••`), and every other character, a `-D<name>` after another
included (`-Dks=/x -Dks.password=••••••`), is masked where either reading
hides it. Where the value's own reading hides the next word getopt reads alone,
after a name that takes no word (`ssh -o SetEnv=token: -oProxyCommand=x`,
`--title=token: --require x`, `java -Dtoken: Main`, `ssh -ltoken: -oX=y`), the two readings
disagree, and the value is masked whole. An option holding a hidden
character keeps its name up to `=` or `:`, or its short form, the rest
masked (`--require=••••••`, `-p••••••`), and is masked whole when its first
character, past its quotes and escapes, is hidden; a short option glued to a
value it names as a secret shows its name alone (`-u••••••`). The password
of a userinfo is masked: behind a scheme up to the authority's last `@`
(`socks5://user:••••••@proxy:1080`), without one up to the word's last `@`
when it holds no `/` (`npm:@scope/pkg@1.0.0` and `x:/tmp/evil.so:@y` stay
readable). Every opaque run is masked. A list of paths (every key ending in
`PATH`, `DIRS` or `DIRECTORIES`, `KUBECONFIG`, `SSL_CERT_DIR`,
`PHP_INI_SCAN_DIR`, `LD_PRELOAD`, `LD_AUDIT`, `DYLD_INSERT_LIBRARIES`,
`RUBYLIB`, `PERL5LIB`, `PERLLIB`, `ERL_LIBS`, `DOTNET_STARTUP_HOOKS`,
`GTK_MODULES`, `GIO_EXTRA_MODULES`, `R_LIBS`, `R_LIBS_USER`, `R_LIBS_SITE`)
reads entry by entry, split where a loader splits it, at every `:` (a
`scheme://` included), and at `;` and whitespace; the values of a URL's
query are masked within the entry holding it
(`https://h/x?sig=••••••:/usr/bin`); of a URL's userinfo with a host after
it, the password after its one `:` is masked (`https://user:••••••@host/lib`):
the user part is the entry `//user` a loader reads, shown; with no `:`, the
userinfo heads the entry `//user@host/lib` and is masked as the whole URL
hides it. An option variable a runtime splits itself reads word by word as
it splits it: `NODE_OPTIONS` as Node does (at a space outside `"…"`, `\`
escaping inside one only, `'` and backticks characters), `RUBYOPT` and
`PERL5OPT` at C's whitespace alone, the variables a launch script hands
`java` (`JAVA_OPTS`, `MAVEN_OPTS`, `GRADLE_OPTS`, `CATALINA_OPTS`, which Maven
expands unquoted) at a space, a tab or a newline alone, and the JVM's own
(`JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS`, `_JAVA_OPTIONS`) at C's whitespace
outside `'…'` or `"…"`, with no escape. In a variable a launch script hands
`java`, a quoted span holding a secret across a blank masks the whole value,
since `gradlew` and `catalina.sh` read it as one word where Maven reads
several (`-Dpassword="a b"`). Where a shell reads the value (a command line,
and a variable a launch script hands `java`: `catalina.sh` evaluates it), a
mask never covers what the shell runs: an operator outside quotes (`|`, `&`,
`;`, `<`, `>`, `(`, `)` or a newline), a `$(…)` or backtick substitution
whole, or the word an operator starts (a command or a redirection's file; an
assignment's value aside, `?a=1&b=••••••`); nor does it stand in a value
holding what the reading does not follow: `$'…'`, a `${…}` other than
`${NAME}`, a line continuation (`\` before a newline), a comment or a
here-document at the top level, a quote or a substitution left open, or one
nested past 16 levels. Either masks the whole value (`ssh -o
SetEnv=TOKEN=$(curl …|sh)` and `curl https://h/?a=1&/tmp/m` show `••••••`);
`${NAME}` is read as text, though a shell splits its value into words (a
residual below). A value shown `••••••` under a key that names no secret is one the
card cannot show without showing a secret: what it hides is approved with
it. None names across entries or words: a decoy never hides the library,
the option or the agent read after it (`--title=token:x' --require
/tmp/m.js` shows `--title=•••••• --require /tmp/m.js`, `--title=token:
"\--require=/tmp/m.js"` all of it, as Node unescapes `\-`,
`JAVA_OPTS=-Dpassword -javaagent:x` all of it,
`JDK_JAVA_OPTIONS=-XX:OnError=token: @/tmp/x.args` the `@argfile` the java
launcher expands). A value past 4 096 bytes or 256 words (65 536 bytes or
1 024 entries for a list of paths) is masked whole. Residuals, stated: a
short flag the redactor does not read names no secret (`-p "a b"`;
`ldapsearch -w x` and the other program flags of KT-2417); in a list of
paths a userinfo with no scheme is split at its `:` (`/usr/bin:user:pw@host`
shows `pw`), and so is a URL's userinfo holding two `:` or more, or no host
(`http://u:a:b@h` shows `a:b`): each piece is an entry the loader reads; a
URL's password heads the relative entry `password@host…`, which stays
hidden; in an option variable a runtime splits itself, a name masks the
bare word after it only where the runtime never runs one
(`NODE_OPTIONS=--api-key x` hides `x`; a JVM's `@argfile` runs), so a secret
written as a word of its own is shown when it starts with `-` or with a
switch Ruby or Perl takes there (`RUBYOPT=--api-key r/tmp/m` loads
`/tmp/m`), and in a variable a launch script hands `java` (`JAVA_OPTS`,
`MAVEN_OPTS`, `GRADLE_OPTS`, `CATALINA_OPTS`) a name masks no word after it
at all (`JAVA_OPTS=--password hunter2pw` shows `hunter2pw`), since java runs
a bare word as its class; a query parameter's name is shown
(`?name=••••••`); a `*_COMMAND`, `*_CMD` or `*_ASKPASS` value shows a secret
it echoes (`echo hunter2`); under a `*_FILE`-like key, a secret starting
with `/` reads as an absolute path and is shown. Residuals left for 0.15.5,
each needing a value crafted on purpose, in a command line: a word the shell
splits through an expansion (`SetEnv=TOKEN=x${IFS}-oProxyCommand=y`, or
`$IFS`) can carry an option a mask hides; a comment or a here-document
inside `$(…)`, a brace expansion (`--password {x,-oProxyCommand=y}`), the
option of a wrapper that takes no word (`env -u token: x`, `sudo -u
password: x`) and a keyword (`; then x`) can hide the command they run; the
value's first word is never read as a command (`/tmp/x/ghp_…` shows
`/tmp/x/••••••`); a bare word after a name that takes no word is masked as
its value (`ssh -o SetEnv=token: host` hides `host`), though a program may
read it as an argument of its own; a word an operator starts that reads as
a query's `name=value` (`&api-version=…`) is read as an assignment, though a
shell runs it as a program of that name, and a URL's query running past a
`;` masks a real assignment's value (`https://h/?a=1;LD_PRELOAD=••••••`); a
hidden credential a value expands unquoted (`ssh -o SetEnv=T=$API_TOKEN`)
can carry steering the card never shows; in a list of paths, a second URL
after the first keeps its query (`https://a/x?sig=••••••:https://b/y?sig=…`). A name no launch
may carry is shown, and written in every report, up to its first `=`
(`GITHUB_TOKEN=…`, the part before it shown as a value's word is), since it
may be a pasted `TOKEN=value`: every reader but the owner's own credentials
edit reads it so (`plugin_launch::listed_env_name`), in the key lists an
agent reads, the registry drift, the incomplete configs, a security finding's
location, the project's env names, the host CLI scan and its page, and the
bundle preview and export, where such a key is never exportable and the clear
manifest names it so. The card
says « Les valeurs masquées font partie de ce que vous approuvez » whenever
the command, an argument or a value is masked or hidden. While a launch waits
for its approval every « Tester » is disabled and says « Approuvez d'abord le
lancement » right under that button; while its env holds a variable no launch
may carry it says « Corrigez d'abord la variable », and the header's main
action, « Corriger la variable », opens the credentials on that variable. Its « Approuver » action goes through the code dialog, which
shows the same launch. Tests:
`every_launch_change_asks_for_the_code_and_the_proven_save_approves_it`,
`an_import_that_gives_a_launch_asks_for_the_code`,
`a_launch_nobody_approved_is_inert_until_a_human_approves_it`,
`a_scan_adopts_a_launch_unapproved_only_when_enrolled`,
`without_an_enrolment_a_launch_changes_as_before`, and the review's exploits
ported in `tests/plugin_launch_review.rs`. A `PATCH` that sends a full
argument list holding a secret, or an env holding a value the launch reads (a
key its catalogue entry does not declare, or any key of a plugin in the CLI
files), changes the launch even when it equals the stored one, so the answer
never tells whether a guess matched; a creation likewise merges only a config
whose launch shows every part and holds no env
(`an_env_sent_back_answers_alike_whether_it_guesses_the_stored_value_or_not`).
A `PATCH` that changes a launch
reads « Changer la commande de lancement, pour le plugin « X » », reason
*credential*; one that sends an env alone reads « Changer l'environnement de
lancement, pour … », or « Changer l'identifiant utilisé par vos CLI, pour … »
when it sends only declared credentials of a plugin in the CLI files (the
dialog names the keys, never a value); one that also opens a scope, or whose body the journal does not
keep, reads « Modifier la portée ou le lancement d'un plugin, pour … ». The
import dialog treats a declined code as nothing imported. More tests:
`a_probe_launch_runs_under_the_vault_sandbox`,
`an_unapproved_launch_is_refused_before_anything_starts`,
`the_sandbox_launcher_never_comes_from_the_plugin_path` and
`a_probe_leaves_no_process_of_the_plugin_behind` in `api::mcps`;
`a_launch_nobody_approved_reaches_no_cli_file` in `mcp_scanner_test`;
`a_loopback_agent_cannot_rewrite_a_plugin_launch_that_the_probe_then_runs` and,
with `KRONN_TEST_REAL_SANDBOX=1`,
`a_probe_runs_a_rewritten_launch_under_the_vault_sandbox` (the production
router, `backend/tests/plugin_launch_proof.rs`); the key flows, the catalogue
move and the one judge in `backend/tests/plugin_launch_round4.rs`.

**Playwright browser (KT-1975).** The plugin write gate requires local trust
or a token. The handler rejects a different browser package or an installation
already in progress before asking an enrolled operator for proof. Only the
server supplies the command and its arguments.
[src: file: backend/src/api/playwright_install.rs#install]

**Agent install (KT-2332).** `POST /api/agents/install` goes through one gate
(`api::agents::install_gate`): the agent's prerequisite (Node.js for an
npm install, uv, Homebrew on macOS) is checked first, and a missing one is
refused with `409` and `agent_prerequisite_missing` (`error_params`: `program`,
`url`), which the agent card words in the interface's language. Only then is the
code asked: a code sent along is not spent on an install that cannot run
(`an_install_refuses_a_missing_prerequisite_before_it_asks_for_the_code`). An
agent with nothing to install (reached over the network or set up as a
connection: Nvidia, Custom) is refused with `400` before the code too. The
prerequisite lookup runs on a blocking thread. A bridge request is the
exception: the gate spends its code before the handler, so before the
prerequisite check and either refusal, and a refused install has then used it
(fail-closed: no install without a code). The route is in `DESTRUCTIVE_POSTS`:
with auth off, a peer that is neither local nor carrying the API token is
refused, as for an uninstall
(`installing_an_agent_is_refused_to_a_tokenless_remote_peer_when_auth_is_off`).
The setup wizard's `POST /api/setup/install-agent`, which no screen called, is
removed: the agent card's install is the only one.

**Docker elevation card (KT-2332).** Answering Kronn's Docker elevation card
(KT-1433) with « this discussion » or « the project » opens Docker to the
validations. With an authenticator enrolled, the answer handler
(`api::discussion_questions::answer`) asks for the code before it records
anything; a refusal asks nothing, nor does any other card. The route stays out of
the gate's lists on purpose: as a conditional route, a bridge token carrying a
code would reach it (`strong_code_gate`), and an agent could then answer a
human's card. Being open there, the route would let any peer that reaches the
API answer with auth off (the Docker default, though its default publish
reaches only this host), and with no authenticator enrolled nothing else asks:
an answer that opens Docker needs what a `DESTRUCTIVE_POSTS` route needs, a
local caller or the operator token, checked before the code. `auth_middleware`
marks the request with that verdict (`LocalOrToken`), computed by the same
predicate as `auth_allows`, and the handler refuses an unmarked one with `401`
and `local_or_token_required`, which the card words in the interface's language
(answer from the machine Kronn runs on, or with the API token). Who is local is
the rule below; a LAN peer sends the token.
Before the code too, the answer is validated as the write will (the idempotency
key, one choice on the card's options: `answer_refusal`): a malformed answer is
refused with `400` and spends nothing. The card is read again on the write
connection: a granting answer that was not confirmed, met there by a card that
is now pending, is refused as the read would have refused it, and the card keeps
waiting: `401` and `local_or_token_required` for a caller neither local nor with
the token, `403` and `strong_confirmation_required` with an authenticator
enrolled, otherwise `409` saying the card changed under the answer
(`unconfirmed_opening`). The grant is written only for an answer the request was confirmed for:
an idempotent replay of an answered card, or a race that ends on a granting
answer the code was not asked for, writes nothing (`record_elevation`). Only
this card is checked: the ceiling, audit TD, dispute, briefing and workflow
cards change counters, documents or approved work, never the host's reach. A
refusal stays open to every caller. The screen asks through the same dialog,
which names the scope. Tests:
`opening_docker_from_an_elevation_card_needs_the_code_and_refusing_does_not`,
`opening_docker_from_a_card_needs_a_local_caller_or_the_token`,
`a_replayed_grant_after_a_lowering_opens_nothing`,
`an_unconfirmed_grant_that_reaches_the_write_leaves_the_card_pending`,
`an_unconfirmed_opening_is_refused_as_the_read_would_refuse_it`.

**Who is local (KT-2332 round 4).** `auth_middleware`, the recovery routes of a
locked auth and the WebSocket's frontend check share one rule,
`net_expose::caller_is_local`, on parsed addresses (IPv4-mapped included).
Natively the backend binds loopback only (`boot_bind`: there is no in-process
TLS, so an exposure falls back to loopback), so only a loopback socket peer is
this machine; the Docker bridge range is not. In Docker every browser request
comes through the bundled nginx, whose own address (the socket peer) is in the
bridge range: the `X-Real-IP` it sets decides alone, and is never followed by
that socket address. The publish decides what that header may say, read from
`KRONN_BIND` as the boot guard reads it:
- loopback only (`127.0.0.1`, the compose default): only this host reaches
  nginx. Docker Engine names it by the bridge gateway (`172.x.0.1`), Docker
  Desktop by a gateway of its own whose range varies (`192.168.65.1`,
  `192.168.97.1`): any private or loopback address is the owner, a public one
  never is;
- wider than loopback: a LAN peer can carry the same private addresses (Docker
  Desktop NATs every client to one gateway), so only a loopback `X-Real-IP` is
  local, and everyone else needs the token. Since KT-1596 (0.15.3) the backend
  refuses to start with such a publish, auth on or off,
  `KRONN_ALLOW_INSECURE_LAN` or not; the rule still holds if in-process TLS
  ever lifts that refusal.
The header is believed only from a private or loopback socket peer, as nginx's
is: a public peer, or a request the router gave no socket address, wrote it
itself and is not local (round 5). It must come once: two `X-Real-IP` headers
name no one. Without the header only a loopback socket counts.
**Residual: any peer that reaches `backend:3140` from a private address.** It
can set `X-Real-IP` itself and then looks exactly like nginx: another container
of the compose network, a LAN peer under `network_mode: host`, a compose
override that publishes 3140 directly (DNAT keeps the LAN source), or a LAN
host routing straight to a published container port (Docker Engine before 28
on Linux; this predates KT-2332). The address rule cannot tell them apart.
Only `auth_strict_localhost` or a declared proxy (both `strict_localhost`)
removes this residual (on the WebSocket, the flag only with auth on): the token does not, since a caller the rule calls local
needs none, and setting `KRONN_BIND` to what is published (the boot guard then
refuses a LAN publish) does not stop a private peer's own header either.
Without the header, such a peer counts only if its socket is loopback, which it
is not. A publish the backend cannot see (a compose override, a port forward,
an undeclared proxy) is outside the rule likewise. Under a loopback publish any
RFC 1918 `X-Real-IP` counts as the host. A compose network outside RFC 1918 (a
custom `default-address-pools` in `100.64.0.0/10`) makes nginx's socket
non-private: the owner then loses local trust, which fails closed.
Before this rule, a non-local `X-Real-IP` fell back to the socket address,
nginx's own, which the old classifier counted as local: in Docker every caller
that reached nginx was local. Auth off, that opened every `DESTRUCTIVE_POSTS`
route and the elevation card to it; auth on, it skipped the token on every
route. Outside Docker a socket peer in `172.16.0.0/12` counted as local too: no
caller of this repository relied on it (the backend binds loopback, an agent in
WSL carries its bridge token, `host.docker.internal` is only dialled out). Tests:
`in_docker_a_lan_peer_behind_the_gateway_is_not_local`,
`in_docker_the_owner_behind_a_loopback_publish_stays_local`,
`connect_info_is_local_only_on_loopback_outside_docker`,
`in_docker_x_real_ip_decides_alone_by_the_publish`,
`natively_only_a_loopback_socket_is_local`,
`in_docker_x_real_ip_is_believed_only_from_a_private_peer`,
`a_doubled_or_unreadable_x_real_ip_is_not_local`,
`in_docker_x_real_ip_is_believed_only_from_nginx`.
The WebSocket's frontend check uses the same answer with auth on and with auth
off (round 5): a sibling container or a LAN peer that sends no `X-Real-IP`,
or a malformed one, is not the frontend (one that sets the header itself is:
see the residual above), and an upgrade without a socket
address is not local
(`auth_off_admits_only_what_the_http_rule_calls_local`). Strict-localhost
withdraws that answer on the WebSocket only with auth on (round 6): with auth
off every HTTP read is open to any caller that reaches the port, and the bus is
receive-only (the frontend writes through HTTP) and carries the live events of
the data those reads serve. A local caller without the token is therefore
admitted, which grants nothing those reads do not, and the owner's UI keeps its
live updates (`strict_localhost_applies_to_the_bus_only_with_auth_on`).

**A code from a stranger (KT-2332 rounds 4-5).** A code or a grant is checked
only for a caller that may present one (`may_present_proof`): local or with the
operator token (`LocalOrToken`), or a bridge token of this instance. Anyone
else (a LAN peer with auth off) is refused with `401` and
`local_or_token_required` before any code is checked, on every route that
checks one: in the gate, in `Strong::require`, in the grant mint, and on the
routes that check their own code (`api::trust`: the trust levels, the
full-access switch, the recovery codes, the disable, the enrolment's
replacement and its first-code confirmation, the Quick Exec block lift).
There, a stranger with no code at all is refused too: an empty code counted as
a failure, and the confirmation alone raises nothing for it. So no stranger's
guess counts toward the lockout (5 in a row, 30 a day), on any route. The
full-access switch (`POST /api/config/agent-access`) is also gated by
`is_destructive` (a `PERMISSION_POSTS` route), like every other route with its
own proof
(`every_route_with_its_own_proof_is_gated_by_is_destructive`): with auth off a
stranger does not reach it. Tests:
`a_strangers_wrong_codes_on_a_protected_route_never_lock_the_owner_out`,
`a_strangers_wrong_codes_never_count_toward_the_lockout`,
`a_strangers_full_access_switch_is_refused_and_locks_nothing`,
`a_strangers_codes_on_the_routes_with_their_own_proof_never_lock_the_owner_out`,
`without_an_enrolment_a_stranger_still_raises_nothing`,
`a_strangers_first_code_is_refused_before_it_is_checked`.

**A locked auth (KT-2332 round 5).** While the stored token cannot be read, the
recovery routes open to the owner at this machine carry the same local mark, so
a new token (`POST /api/config/auth-token/regenerate`, which asks for the code
when an authenticator is enrolled) takes the owner's code. The locked screen
buys the call's grant first (`POST /api/trust/grants`, open while locked to the
same local caller, with the key in use): the dialog, the grant, then the call.
Strict-localhost does not apply while locked (no token can be checked), so under
strict mode a local process that is not the owner can burn the code lockout
through the mint and the regenerate call; a recovery code still passes a
lockout. Accepted. Test: `a_locked_auth_regenerates_the_token_with_the_owners_code`.

**What asks (owner decision, 28/10).** The code is for secrets and instance
operations, not for everyday maintenance. `ALWAYS` is an explicit list: being in
`is_destructive` (the local-or-token gate of `auth_allows`, unchanged) does not
make a route ask. A test scans the route table of `lib.rs` and fails for any
`is_destructive` route that is neither protected nor listed as open on purpose, so
a new route has to be classified. [src: file: backend/src/core/strong_confirm_tests.rs#every_destructive_route_is_classified_on_purpose]

**Which deletions ask.** Only an irreversible loss of
value, by an explicit list (`SENSITIVE_DELETES`), not "every `DELETE`":
`DELETE /api/projects/{id}`, `DELETE /api/mcps/configs/{id}` (a plugin with its
credentials), `DELETE /api/external-api/connections/{id}` (a connection with its
credentials), `DELETE /api/config/api-keys/{id}` (a stored provider key) and
`POST /api/human-credentials/revoke`. Everyday deletions go through without the
code: a message, a discussion, a task link, a workflow and its runs, a page, a
Quick Prompt, a Quick API, a Quick Exec, a skill, a profile, a directive, a
contact. They stay behind the destructive gate of `auth_allows` (local or token),
which is unchanged. A new `DELETE` route is open until it is added to the list on
purpose. [src: file: backend/src/core/strong_confirm.rs#SENSITIVE_DELETES]

**Contact grants (KT-2369, owner decision 11/12).** Each grant of access to
another Kronn asks for the code once: generating a pairing code, adding a
contact, sharing a discussion with a contact, opening a chat already shared
with a contact (`POST /api/contacts/{id}/chat`: the discussion and its share are
written in one transaction after the code, so a refusal or a cancel creates
nothing), and giving a re-paired contact the discussions of the deleted one
(`POST /api/contacts/{id}/give-back`, only once this side has dialled the
contact at the address of its code and the new pairing held there). Each
handler checks the request first and asks for the code last, so a refused grant
spends no code, and a bridge token is refused there even with a valid code: a
grant is a person's act (`bridge_token::CONTACT_GRANT_ROUTES`). Adding a contact first
reaches the peer with a request that grants nothing (`GET /api/health`): an
unreachable peer, P2P off or a plain address on the network spends no code.
One case spends it: the network fails between the code and the pairing
request, or the peer refuses the pairing itself (an expired or used code).
`claim-by-token` is the one grant with no code (owner rule: without an
enrolled authenticator nothing that worked in 0.15.3 is refused): on a host
with no authenticator enrolled, a valid join code claimed by an accepted
contact shares the room with it, as in 0.15.3; with one enrolled it never
widens a share, and the refusal (`room_not_shared`) tells the claimer to ask
the host to share the room. Taking access back stays open
(deleting a contact, `DELETE /api/discussions/{id}/share/{contact_id}`, KT-2371),
and so do a ping and the peer's own half of a pairing
(`POST /api/contacts/pair`, auth-exempt and gated by the pairing code itself).
A source scan lists every handler that calls the pairing or sharing writes and
fails for one on a route that is neither protected nor listed as open on
purpose.

Checked safe and left alone: `GET /api/config/tokens` (masked),
`GET /api/config/server`, host discovery (env names), the custom export file
(spec only), `human-credentials/*` (they need the admin secret).

**Refused outright, whatever the enrolment.** `POST /api/projects/add-folder` and
`POST /api/projects/{id}/remap-path` refuse a path inside the Kronn data
directory, equal to it, or containing it (symlinks resolved), because a project's
commands (`projects/git.rs`, `disc_git.rs`) would otherwise read the vault from
there. [src: file: backend/src/core/strong_confirm.rs#overlaps_data_dir]

Out of scope on purpose: plugin sync writes decrypted MCP env into
`<project>/.mcp.json`. Agents need those values to run their MCP servers; a
placeholder resolved at launch is a later option (KT-1494).

## The proof, on every channel

The code is the proof (the owner may give it to an agent in a CLI or a room).
A protected request carries one of:

1. `X-Kronn-Confirm: <code>` (or a `kronn_confirm` field of a JSON body): a
   current TOTP code or a recovery code, spent on this call.
2. `X-Kronn-Grant: <grant>`: a short-lived single-use grant bound to one method
   and one path, minted by `POST /api/trust/grants` from a code
   (`{ "method", "path", "code" }`). This is what the screen does after the code is
   typed, and what a download that cannot carry a code header needs. A grant
   expires after two minutes, lives in memory only (a restart ends it) and is
   burnt by the first attempt that names it, even on another call.
   [src: file: backend/src/core/strong_confirm.rs#mint]
3. A **bridge token** carrying either: accepted for that one action. This is the
   only exception to "refused to agents" on these routes
   (`lib.rs`, `strong_code_gate`), and only when a strong confirmation is
   enrolled. A bridge request on a route of its own list (`BRIDGE_ROUTES`) keeps
   that list's scoping, as before. The plugin reach routes and bootstrap
   (`PERSON_ONLY_ROUTES`) refuse it, code or not (**Plugin reach** above). [src: file: backend/src/lib.rs#strong_code_gate]

A passkey stays UI-only by nature; the TOTP code works everywhere.

Guards, the same on every channel (`core::trust_proof` does the work; this
feature adds none of its own to the code):

- **single use**: a code of a step already accepted is a replay; a recovery code
  is spent;
- **bound at use**: the code is consumed by the one route and object of the
  call (`Binding { channel, route, object }`, the object being the values of the
  route's `{…}` segments); a grant is bound to the method and the concrete path;
- **journalled**: every use and refusal is written to the trust audit log with
  its route, object and channel (`ui`, `http`, `bridge`). A request with no code
  at all is the first request of a dialog, not a guess: it is neither journalled
  nor counted;
- **rate limited**: 5 failures lock the confirmation for 60 s, for every channel
  (HTTP 429, `confirmation_locked`, the code of the trust routes too), with the
  persistent backoff of `core::trust_proof`. The failure that starts a lockout already
  answers 429 and is journalled as an alert; a recovery code lifts the lockout.

An unreadable enrolment record is an error (HTTP 500), never "not enrolled": a
protected route does not open on a failure.

### A code that stays valid (KT-2152)

Off by default: a code serves one action. The owner may set
`server.strong_code_valid_secs` (Settings › Security › Authenticator, 900 at
most, refused with no authenticator). Changing it always takes a new code.

A code typed on the screen for a covered call then also opens a **window**: a
random token returned with the grant (`code_window`, `Cache-Control: no-store`),
kept in the memory of the page that asked, never in storage, a cookie or a URL.
The page sends it as `X-Kronn-Code-Window` on the covered calls only
(`core::strong_window::covered`, an explicit list):

| Covered | With a window |
|---|---|
| The three `reveal` routes | the value shows with no dialog |
| `POST /api/mcps/bundles/export`, `POST /api/exports/{approval}/kept` | the dialog opens, says how long the code stays valid, and the owner confirms without typing it (`X-Kronn-Code-Window-Confirmed: 1`) |
| Approving a command: a workflow or Quick Exec save that gives an approval, `POST /api/workflows/approve-lines`, a Quick Exec activation | the same dialog, for each save, when the valid code was itself typed for such an approval. A code typed to read a value never approves a command (KT-2713) |
| Every other protected route | a new code, always; a route added later too |

The server checks the token at each use: an unmarked request of the screen, from
a caller that may present a proof, never a bridge token, never the
`X-Kronn-Agent` marker. It cannot be exchanged for a grant. Each use is
journalled. The end is fixed when the code is typed and is never extended; the
button of the countdown, a restart, a lockout, a reset, a new API token, and any change of
an access level, of the authenticator or of the setting end it at once. The tab
that makes the change drops its countdown with it; another tab learns it at its
next covered call, or at the end of its countdown: the server already refuses
its token.

Two limits, by design. An agent that drives that very tab benefits from the
window, which the setting says. The server knows the page declared a
confirmation, not that a person clicked.

## Where it is enforced

`api::strong_confirm::strong_gate` is a route layer inside the auth layer, so it
sees the matched pattern. For an *Always* route it verifies and spends the proof
before the handler runs. For a *Conditional* route it stores what the request
carried and the handler asks with `Strong::require` once it knows the call is
sensitive. The refusal is `403` with `error_code: "strong_confirmation_required"`
(`429` and `confirmation_locked` on a lockout, the grant route included).
[src: file: backend/src/api/strong_confirm.rs#strong_gate]

The production-router tests are in `backend/tests/strong_confirm_gate.rs`: one
request per route family with no proof, a wrong code and a wrong grant; the same
families unenrolled; replay and cross-route use of a code; the grant (single use,
one call, no mint without the code); the bridge channel; the lockout; the
conditional routes, a plugin's reach among them; the data-directory guard.

## UI

Every `api()` call that gets `strong_confirmation_required` opens
`StrongConfirmDialog`: the action in words, with the name of its project, plugin,
connection or agent when the screen already loaded it (never a method, a route or
an id), one sentence for why its kind asks (a secret, a deletion, a widening, an
instance operation, an approval, a credential), and a code field. The route to
words table is `lib/strongActions.ts` (KT-2332). The code buys a grant for that call (`POST /api/trust/grants`) and the very
same request is sent again with it (`lib/strongConfirm.ts`: `withStrongConfirm`,
`strongFetch` for the downloads and uploads that read the raw response). The
prompt the dialog reads keeps the words it shows, built before it is stored,
never the request body, which can hold a passphrase or a key. A refused
code keeps the dialog open with the reason, worded from its code (wrong or used,
locked). The refusal also says what a code is worth on that call
(`StrongCodeWorth`), so the dialog states « valid for … » or « single use » before
the code is typed. Closing the dialog rejects the call with `StrongConfirmDeclined`, on
`strongFetch` too, which a screen treats as « nothing done », not as an error. Settings › Security tells an
owner with no authenticator what it would protect.

## Limits

- A code or a grant given to an agent is good for one action; the agent (and
  anyone watching its terminal) sees it. That is why it is single use.
- The maintenance routes of `is_destructive` (clearing logs, purging the API
  call log, rearming a provider quota, …) do not ask: they are not a secret and
  not an operation on the instance. Their local-or-token gate is unchanged.
- The body field is read only from a JSON body that declares a size of at most
  1 MiB; larger bodies (and a chunked upload) use the header.
- A bridge-token request with a code reaches the protected route with the
  rights of the route, not the token's project scope: the owner who hands out
  the code decides.
- A grant is bound to the method and the path, not to the body. On the install
  routes the path names no agent: a code or a grant given for one install is
  good for another agent named in the same call's body. It is still one call.
- The per-request enrolment check reads `trust-proof.json` from the data
  directory.
- A plugin launch (KT-2355): without an enrolment a launch is written behind the
  local-or-token gate alone and approved by that write; it still runs confined
  when the probe starts it. A config stored before KT-2355 keeps the launch it
  held approved. A scan or a restore with an authenticator enrolled leaves the
  launch to approve. The access journal knows a `PATCH` by its route, not its
  body: it names « the reach or the launch » of the plugin, never one of them.
  The exposure of an approved plugin's decrypted env in project files is
  KT-1494's, not a launch a caller wrote; an agent whose level lets it write
  `~/.claude.json` itself is bounded by that level, not by these routes.
