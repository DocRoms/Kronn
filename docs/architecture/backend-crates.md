# Backend crates

The backend is a Cargo workspace of thirty-eight crates: nine base crates, three layers,
twenty-three feature crates, two crates that hold only tests, and the server. One rustc process compiles one crate and its peak memory
follows the crate's size: as a single crate of about 875 000 lines, the
instrumented test build needed 17 to 21 GB and was killed on the 16 GB CI
runner (KT-1854). No crate may grow back
to that size: two CI gates enforce it (see "Limits enforced in CI").

## Layout

| Crate | Root file | Depends on |
|---|---|---|
| `kronn-redact` (base: the redaction of secrets) | `backend/src/redact.rs` | external crates only |
| `kronn-host` (base: processes, files, environment, the data directory) | `backend/src/host.rs` | external crates only |
| `kronn-models` (base: the models and the types they share) | `backend/src/domain_models.rs` | `kronn-host`, `kronn-redact` |
| `kronn-repository` (base: the scan of a repository, its docs and its versions) | `backend/src/repository.rs` | `kronn-models` |
| `kronn-secrets` (base: keys, encryption, confirmation codes, safe outbound requests) | `backend/src/secrets.rs` | `kronn-models` |
| `kronn-store` (base: the database, its migrations, connections and shared rows) | `backend/src/store.rs` | `kronn-secrets`; `kronn-repository` for its tests |
| `kronn-config` (base: the settings, the key store and the saved credentials) | `backend/src/settings.rs` | `kronn-store`; `kronn-repository` for its tests |
| `kronn-runtime` (base: agent detection, audit runs, the clean-up of processes) | `backend/src/runtime.rs` | `kronn-store`, `kronn-repository`; `kronn-config` for its tests |
| `kronn-conversation-store` (base: the storage of discussions and of the planning) | `backend/src/conversation_store.rs` | `kronn-runtime`, `kronn-store` |
| `kronn-access` (feature: what an agent may reach) | `backend/src/access.rs` | `kronn-host`, `kronn-models` |
| `kronn-git` (feature: Git, worktrees, a worker's lane) | `backend/src/git.rs` | `kronn-access`, `kronn-config`, `kronn-repository` |
| `kronn-resources` (feature: the reusable definitions and their storage) | `backend/src/resources.rs` | `kronn-git`, `kronn-conversation-store` |
| `kronn-agents` (feature: the agent runners and what connects them) | `backend/src/agent_runtime.rs` | `kronn-resources` |
| `kronn-l1` | `backend/src/layer1.rs` | `kronn-resources`, `kronn-agents` |
| `kronn-lanes` (feature: the warm worker lane) | `backend/src/lanes.rs` | `kronn-agents` |
| `kronn-audit` (feature: the project audit) | `backend/src/audit.rs` | `kronn-agents` |
| `kronn-portability` (feature: what an export carries) | `backend/src/portability.rs` | `kronn-resources` |
| `kronn-federation` (feature: the WebSocket bus and the federation between instances) | `backend/src/federation.rs` | `kronn-agents` |
| `kronn-pinned-config` (feature: what a workflow run keeps of the configuration it started with) | `backend/src/pinned_config.rs` | `kronn-l1`, `kronn-lanes` |
| `kronn-task-journal` (feature: the journal of task executions, their workers and offers) | `backend/src/task_journal.rs` | `kronn-l1`, `kronn-lanes`, `kronn-pinned-config` |
| `kronn-workflow-steps` (feature: the steps of a workflow run, their workspace and the shadow runs) | `backend/src/workflow_steps.rs` | `kronn-l1`, `kronn-portability`, `kronn-pinned-config` |
| `kronn-agent-jobs` (feature: the jobs an agent starts, commands and media) | `backend/src/agent_jobs.rs` | `kronn-l1`, `kronn-task-journal`, `kronn-workflow-steps` |
| `kronn-orchestration` (feature: the execution of planned tasks by workers, and their publication) | `backend/src/task_orchestration.rs` | the four above, `kronn-lanes`, `kronn-audit`, `kronn-portability` |
| `kronn-workflows` (feature: the workflow engine, the endpoints of workflows and Quick items) | `backend/src/workflow_engine.rs` | the five above, `kronn-audit`, `kronn-portability` |
| `kronn-l2` | `backend/src/layer2.rs` | `kronn-l1`, `kronn-lanes`, `kronn-audit`, `kronn-portability`, `kronn-federation` |
| `kronn-plugins` (feature: plugins) | `backend/src/plugins.rs` | `kronn-l2`, `kronn-lanes`, `kronn-audit`, `kronn-portability`, `kronn-federation` |
| `kronn-artifacts` (feature: the actions of Artifacts and discussions, the export and import of an Artifact) | `backend/src/artifacts.rs` | `kronn-l2`, `kronn-lanes`, `kronn-audit`, `kronn-portability`, `kronn-federation` |
| `kronn-rooms` (feature: the rooms, their invitations and introspection, what a room reaches and the prompts of a discussion) | `backend/src/rooms.rs` | `kronn-l2`, `kronn-lanes`, `kronn-audit`, `kronn-portability`, `kronn-federation` |
| `kronn-documents` (feature: the rules a project's documentation follows) | `backend/src/documents.rs` | `kronn-l1`, `kronn-audit` |
| `kronn-cards` (feature: the question cards of a discussion) | `backend/src/cards.rs` | `kronn-l2`, `kronn-documents`, `kronn-artifacts` |
| `kronn-agent-tools` (feature: the Kronn tools of an HTTP agent) | `backend/src/agent_toolbox.rs` | `kronn-l2`, `kronn-documents`, `kronn-cards`, `kronn-artifacts`, `kronn-plugins`, `kronn-rooms` |
| `kronn-discussions` (feature: the discussions, their turns and who may do what in them) | `backend/src/discussion_turns.rs` | those of `kronn-agent-tools`, and `kronn-agent-tools` |
| `kronn-projects` (feature: the projects, their folders and their documentation template) | `backend/src/project_folders.rs` | `kronn-l2`, `kronn-documents`, `kronn-artifacts` |
| `kronn-audit-runs` (feature: the runs of a project audit) | `backend/src/audit_runs.rs` | those of `kronn-discussions`, `kronn-discussions` and `kronn-projects` |
| `kronn-l3` | `backend/src/layer3.rs` | every crate above in this table |
| `kronn-orchestration-tests`, `kronn-agent-tests` (tests only) | `backend/src/orchestration_tests.rs`, `backend/src/agent_tests.rs` | `kronn-l3` |
| `kronn` (server binary, integration tests) | `backend/src/lib.rs` | all but the two test crates |

`backend/Cargo.toml` is the workspace root and the `kronn` package; every other
crate has a manifest under `backend/crates/<name>/` whose library path points
back to its root file. Source files did not move: every
crate's modules live in `backend/src/<top>/`, and a file belongs to the crate
whose root declares its module.

## Layers and feature crates

`kronn-redact` sits below every layer and uses nothing else of Kronn: the
redaction of secrets (`core::redact`, `core::export_secrets`,
`core::baseline`) and the `debug_without_secrets!` macro. The crates above
re-export its modules in `core`, so their paths
do not change. The export reads models it cannot name through a trait,
`export_secrets::Resource`, that kronn-models implements for `Workflow` and the
quick items; its `core::export_secrets` adds the `RepositoryResource` of
those models. Its tests build real models through a dev-dependency on kronn-models,
the one dependency cycle of the workspace, which Cargo allows for tests.

The base crates hold what most of the backend uses: storage, models, the
process plumbing. The sections below say how each feature crate was extracted,
in order; the `kronn-l0` they name was the lowest layer until 0.15.5, and is
now eight of the base crates (see "The split of kronn-l0"). A feature crate holds one
feature: it sits above the layers it uses and below the ones that use it, and
nothing under it may name it. `kronn-lanes` is the first one (KT-2135): the
warm worker lane, its integration seed and the portability of a seed's target
(`core::task_worker_lane_warm`, `core::integration_seed`,
`core::task_worker_seed_align`, `core::task_worker_seed_portable`,
`core::task_worker_warm_plan`). It took kronn-l1 back under the size limit
without moving a file. Its manifest is `backend/crates/lanes/Cargo.toml`, and
`kronn-l2` re-exports its modules in `core`, so the paths of the code above do
not change. What a lower crate needs of a feature moves down with it: the
`CARGO_BUILD_JOBS` of every worker launch (`worker_build_jobs`) lives in
`core::task_worker_lane_settings`, in kronn-git.

KT-2269 moved two more lane modules from kronn-l2 into kronn-lanes: the lane
seeds a task worktree copies from the main checkout
(`core::task_worker_lane_seeds`) and the fetch of what a worker's lock files
reference (`core::task_worker_dep_fetch`). They use kronn-l1's
`core::worktree` and `core::task_worker_env`, and kronn-lanes'
`api::agent_workspace_tools`, `core::integration_seed` and
`core::task_worker_lane_warm`; `kronn-l2` re-exports them in `core`. The
second KT-2269 round moved `core::task_worker_warm_skip` (a lane whose
validations start no build is not warmed) up from kronn-l1: it uses no other
module, and kronn-lanes' `core::task_worker_lane_warm` and
`core::task_worker_warm_plan` and kronn-l2's `api::orchestration` use it.

In 0.15.4 kronn-l1 went over the size limit, and the workspace tools of an
HTTP worker (`api::agent_workspace_tools`: read, search, edit and commit in
its worktree, fetch a page) moved up from it into kronn-lanes. They use
kronn-l0 and kronn-l1; the lane seeds' tests, kronn-l2's `api::orchestration`
and kronn-l3's agent tools use them, and `kronn-l2` re-exports them in `api`.
The marker of a Rust syntax refusal, which kronn-agents' `agents::runner` reads,
moved down to kronn-l0's `api::agent_workspace_structure`, beside the
structure one; `api::agent_workspace_tools` re-exports it.

`kronn-audit` is the second (KT-2135): the project audit, its detectors and
the facts it checks (`core::audit_baseline`, `core::audit_detectors`,
`core::audit_ecosystems`, `core::audit_state`, `core::ci_facts`,
`core::secret_facts`, `core::project_rules`, `core::resolution_proof`), the
tech-debt index (`core::td_index`) and the docs it writes with their
provenance (`core::doc_provenance`, `core::docs_folder`, `core::docs_merge`,
`core::legacy_docs`). Nothing in kronn-l1 uses them; they use kronn-git's
`core::worktree`. `kronn-l2` re-exports its `core` beside kronn-l1's. The citation checker, `core::docs_citations`,
is in kronn-git: the worktree and Git code there use it.

KT-2269 moved the rest of the audit from kronn-l2 into kronn-audit: the
validation of an audit (`core::audit_validation`), the cross-agent audit
(`core::cross_audit`, `core::cross_audit_decision`, `db::audit_cross`), the
cost of an audit run (`db::audit_run_cost`), the tasks, decisions and review
of tech debt (`core::td_tasks`, `core::td_decisions`, `core::td_review`) and
the browser of a project's docs folder (`api::ai_docs`). They use kronn-l0,
kronn-l1 and the audit's `core::td_index` and `core::doc_provenance`.
kronn-audit declares its own `api` and `db` for them, and `kronn-l2`
re-exports `api::ai_docs` and `db::{audit_cross, audit_run_cost}` beside
kronn-l1's modules.

The second KT-2269 round moved the deterministic checks of the audit docs up
from kronn-l0 into kronn-audit: the stack versions they state
(`core::stack_consistency`), the commands they cite (`core::doc_commands`),
the generated paths the detectors skip (`core::generated_paths`) and the CI
YAML reader of `core::ci_facts` (`core::yaml_lite`). From kronn-l2 came the
repository facts several audit steps state (`core::repo_facts`) and the
documentation locations of the briefing (`core::briefing_docs`). They use
kronn-l0, kronn-resources' `core::repository_resources` and the audit's
`core::ci_facts` and `core::secret_facts`; nothing in kronn-l0 or kronn-l1 uses
them.

In 0.15.4 kronn-l0 went over the size limit, and three more modules moved up
from it into kronn-audit: the commit conventions a repository's history shows
(`core::commit_facts`), which the audit states; the project conventions a
worker's brief states from them (`core::brief_conventions`); and the secret
check of the docs an agent writes (`core::docs_write_filter`). They use
kronn-l0 only. kronn-l2's `api::orchestration` and `workflows::runner` and
kronn-l3's audit reach them through the `core` that `kronn-l2` re-exports.
The tests of `core::docs_write_filter` that read the upstream through its
public API moved with it, from kronn-l1's `mod uptests` to kronn-audit's.

`kronn-plugins` is the third (KT-2135), above kronn-l2 and below kronn-l3:
the API of plugins, MCP servers and API connections (`api::mcps`), the
portability of a plugin selection (`api::plugin_portability`) and the checks
of connection tokens (`core::token_checks`). `kronn-l3` re-exports its `api`,
`core` and `db` (kronn-l2's and the plugin modules) in place of kronn-l2's;
the agent tools in kronn-l3 use them. The second KT-2269 round moved the MCP
scan into it: the deterministic L0 scan of MCP servers and skills
(`core::l0_scan`), the pinned `tools/list` answer of each connection
(`db::mcp_tools_pins`) and the discovery of the MCP entries of the host CLI
configs (`core::host_mcp_discovery`) from kronn-l0, and the check of a
plugin's CLI access (`core::cli_access_probe`) from kronn-l2. They use kronn-l0
and kronn-l1's `core::quick_exec`; only `api::mcps` and `api::security_scan`
use them. kronn-plugins declares its own `db` for `db::mcp_tools_pins`. In
0.15.4 the check of whether a plugin save reaches further than the stored row
(`core::plugin_reach`) moved up from kronn-l1 into it: only `api::mcps` uses
it. Two modules of the server crate, which neared the limit, moved down into
it too: the named external API connections (`api::external_api_connections`),
which use kronn-l0 and kronn-l1 only, and the tests of kronn-l1's MCP scan
(`core::mcp_scanner_test`), which reach `core::mcp_scanner` through its public
items.

`kronn-portability` is the fourth (KT-2206), between kronn-l1 and kronn-l2:
what an export carries (`core::export_report`), the objects its scripts cite
by id, followed transitively (`core::export_graph`), and the skill and binding
bundles it writes (`core::binding_bundle`). It took kronn-l2 back under the
size limit without moving a file. They use kronn-resources' `core::directives`,
`core::profiles` and `db`; nothing in kronn-l1 uses them. `kronn-l2`
re-exports its modules in `core` and `db`, so the workflow export (kronn-l2)
and the Artifact export (kronn-artifacts) keep their paths. The second KT-2269
round moved the rest of what an export carries and an import binds into it:
the custom skills a bundle carries (`core::skill_bundle`) and which repository
bundle an import came from (`db::repository_bundles`) from kronn-l1, the
bundles a team commits in its repository (`core::repository_bundles`) from
kronn-l2 and the connections an imported file names
(`core::connection_import`) from kronn-l0. They use kronn-l0 and kronn-l1's
`core::skills`, `core::skill_versions`, `core::repository_resources` and
`db::workflows`. kronn-portability declares its own `db` for
`db::repository_bundles`.

`kronn-federation` is the fifth (KT-2269), between kronn-l1 and kronn-l2: the
WebSocket endpoint of the frontend and the peers (`api::ws`), the outbound
connections to the contacts (`core::ws_client`), the contacts and their
pairing (`api::contacts`) and the federation of a shared discussion's
messages (`api::federation`). It took kronn-l2 under 190 000 lines with the
moves above and below. They use kronn-l0 and kronn-l1's `core::bridge_token`,
`core::net_expose`, `core::context_files` and `http_transport`; nothing in
kronn-l1 uses them. `kronn-l2` re-exports them in `api` and `core`, so the
discussions (kronn-l3) and the server keep their paths. Its manifest is
`backend/crates/federation/Cargo.toml`.

The same change moved modules between layers, each to a crate that holds
everything it uses. Up from kronn-l1 to kronn-l2: the step templates and
executors nothing in kronn-l1 calls (`workflows::big_ticket_template`,
`workflows::gate_step`, `workflows::json_data_step`, declared in
`backend/src/workflows/mod.rs`) and the retention of runs
(`db::run_retention`, used by kronn-l2's `core::run_retention`). Down from
kronn-l3 to kronn-l2: the Ollama endpoints (`api::ollama`, which uses kronn-l1
only), and the Live Page actions and their trusts, which the second round then
moved on to kronn-artifacts.

`kronn-artifacts` is the sixth (KT-2269, second round), above kronn-l2 and
below kronn-l3, beside kronn-plugins. An Artifact is a Live Page
(`docs/architecture/live-pages.md`). From kronn-l2 came the Kronn actions a
Page or a discussion proposes (`db::live_page_actions`,
`db::discussion_actions`), the launch engine they share
(`db::kronn_action_engine`), the trusted Page actions
(`db::live_page_action_trusts`) and the catalog of their contracts
(`api::signal_catalog`); from kronn-l3, the export and import of an Artifact
(`api::artifact_portability`). They use kronn-l0, kronn-l1, kronn-portability
and kronn-l2's `api::workflows`, `api::live_pages`, `api::quick_execs`,
`core::project_profile`, `core::inline_code`, `workflows::connection_pairs`,
`workflows::run_pins` and `workflows::shadow`; nothing in kronn-l2 or
kronn-plugins uses them. `kronn-l3` re-exports them in `api` and `db`. Its
manifest is `backend/crates/artifacts/Cargo.toml`.

The board Kronn installs by default (`core::default_todo`) followed from
kronn-l3 in 0.15.5 (KT-1926): it only uses workflows, Artifacts and their
import. The tests of `workflows::runner` and `workflows::readiness` that
install it, and its test of the recorded page actions, stay in kronn-l3.
Installing it stores the Page's actions through the `PageActionIngest` hook,
which kronn-cards' `db::message_ingest` provides: in the test binary of a lower
crate that hook is absent, and those tests fail. To keep kronn-l3 under the
limit, four of its uptests moved up, and are now in `kronn-agent-tests`, whose
test binary links the same hooks: `uptests::core__anti_halluc__tests`,
`uptests::core__api_access__tests`, `uptests::core__adr__tests` and
`uptests::core__td_index__tests`. They reach kronn-l3's `api::audit` and
`api::agent_tools` through public items only.

The second round also moved modules down from kronn-l1 to kronn-l0, each of
which uses kronn-l0 only: what an audit run can prove it read and the trace of
the tool calls it reads it from (`core::run_provenance`, `agents::tool_trace`),
the contribution settings of the autoCode workflow (`core::contribution`), the
Ollama library lookup (`core::ollama_registry`), the docs sidecar
(`core::docs_sidecar`) and the storage of agent decisions, API call logs, step
Artifacts, task boards and workflow step rooms (`db::agent_decisions`,
`db::api_call_logs`, `db::step_artifacts`, `db::task_boards`,
`db::workflow_step_rooms`). With these moves kronn-l1, kronn-l2 and kronn-l3
are under 190 000 lines each and kronn-l0 under 192 000.

`kronn-rooms` is the seventh (KT-2553, 0.15.5), above kronn-l2 and below
kronn-l3, beside kronn-plugins and kronn-artifacts. At the 0.15.4 tag kronn-l2
was at 198 609 lines and kronn-l3 at 199 996. From kronn-l2 came the
invitation of a peer into a room (`api::disc_invite`) and the introspection
endpoints a room's agents query (`api::disc_introspection`); from kronn-l3,
what a room's native CLI agent reaches of the projects granted to its
discussion (`agents::room_reach`, with its launch matrix test) and the pure
prompt builders and helpers of a discussion turn (`api::disc_prompts`,
`api::disc_helpers`). They use kronn-l0, kronn-l1, kronn-federation's
`api::contacts`, `api::federation` and `api::ws`, and kronn-l2's
`api::strong_confirm`, `db::orchestration` and `db::discussion_scope`; nothing
in kronn-l2, kronn-plugins or kronn-artifacts uses them. `kronn-l3` re-exports
them in `agents` and `api`. `RoomReachPlan::prompt`, which kronn-l3's tests of
the HTTP roots read, is built under `test-support` as well. After the move
kronn-l2 is at 189 312 lines and kronn-l3 at 193 290. Its manifest is
`backend/crates/rooms/Cargo.toml`.

`kronn-access` is the eighth (KT-1926, KT-2135), between kronn-l0 and
kronn-l1. It holds what an agent may reach and what holds it there: the access rule (`core::access`), what
a trust level approves (`core::trust`), the OS sandboxes
(`core::trust_sandbox`, `core::task_worker_sandbox`), the credentials and the
data directory hidden from an agent (`core::home_credentials`,
`core::vault_guard`), the run directories it reads (`core::artifacts_reach`)
and the projects opened to it (`agents::read_only_repos`). They use kronn-l0
only. What tied them to kronn-l1 was cut this way:

- `core::process_probe` holds the runner of one bounded command, which was in
  `core::task_worker_env`; that module re-exports it.
- The worker sandbox reads a lane through the trait
  `core::task_worker_sandbox::SandboxLane`, which kronn-git's `WorkerLane`
  implements. The lane answers with facts; the policy, and the order in which a
  launch is refused, are built in kronn-access, and no constructor takes a
  policy made elsewhere for a `Confinement`.
- `core::run_dirs` holds where the run directories live and how one is opened;
  `workflows::run_artifacts`, in kronn-resources, keeps the sweep and the migration,
  which read the database, and re-exports the rest.
- `core::agent_route` holds how each agent runs (`production_route`), read by
  the access rule and by the dispatch in `acp`. `BrokerRoot` sits beside
  `agents::read_only_repos`, which fills it; `acp` re-exports it.

`kronn-l1` re-exports its modules in `agents` and `core`, so their paths do not
change. The tests that need a real lane, a Quick Exec or the runner are in
kronn-l1's `mod uptests`. kronn-l1 went from 194 803 lines to 174 516. The
manifest is `backend/crates/access/Cargo.toml`.

`kronn-git` is the ninth (KT-1926, KT-2135), between kronn-access and
kronn-l1. It holds Git as Kronn uses it and the lane a task worker runs in:
worktrees (`core::worktree`), the guard in front of an agent's git
(`core::git_guard`), the commit rules and hooks (`core::commit_policy`,
`core::commit_hooks`), the Git routes (`api::git_ops`), the lane's environment
and settings (`core::task_worker_env`, `core::task_worker_lane_settings`), the
agent configuration a lane gives to its worker (`core::agent_user_config`) and
the citation checker a merge calls (`core::docs_citations`). They use kronn-l0
and kronn-access. One link to kronn-l1 was cut: `ensure_local_exclude`, which
the guard calls, moved from `core::mcp_scanner` to `core::worktree`, beside the
function it wraps; `core::mcp_scanner` re-exports it. `kronn-l1` re-exports
these modules in `api` and `core`, so their paths do not change. The sandbox
tests that need a real lane are in kronn-git's `mod uptests`; those that also
run a Quick Exec, and the check of the lane's variables against the MCP
bridge's, are in kronn-l1's. kronn-l1 went from 174 516 lines to 138 590. The
manifest is `backend/crates/git/Cargo.toml`.

`kronn-resources` is the tenth (KT-1926, KT-2135), between kronn-git and
kronn-l1. It holds what a user or a repository defines once and reuses, and
where it is stored: skills, profiles and directives with their versions and the
native files written from them, the resources of a repository, the references
between them (`core::resource_refs`, `workflows::refs`), the templates
(`workflows::template`, `workflows::step_output_format`), and the rows of
workflows and their runs, Quick Prompts, Quick APIs, Quick Execs and live
pages, with the sweep of the run directories (`workflows::run_artifacts`). What launches or runs them is above. Its links to kronn-l1 were cut
this way:

- `db::batch_launch`, in kronn-l1, holds the launch and the retry of a batch,
  which were in `db::workflows`: they read the launch settings and the model of
  a connection. Each still writes its run, discussions and dispatch jobs in one
  transaction.
- `BridgeCaller::trust_origin`, in kronn-agents' `core::bridge_origin`, replaces
  `TrustOrigin::from_caller`. It is apart from `core::bridge_token`, which
  never reads a trust level (`core::trust` tests it).
- `atomic_write`, `ensure_local_exclude` and `normalize_repo_url` are called
  where they are defined, no longer through a module above.

`db::trust`, the storage of the trust levels, is there because the approval of
a repository's resources reads it; what a level approves stays in kronn-access.
Its tests run in kronn-l1's `mod uptests`: some compare it with the launch
rule (`core::access_launch`). kronn-l1 went from 138 590 lines to 107 323. The
manifest is `backend/crates/resources/Cargo.toml`.

`kronn-agents` is the eleventh (KT-1926, KT-2135), between kronn-resources and
kronn-l1. It holds how Kronn launches an agent, what it is given and what connects it: the runner
(`agents::runner`) and the ACP adapters (`acp`), the model catalogue
(`core::model_catalog`), the files attached to a prompt (`core::context_files`),
the MCP configuration (`core::mcp_scanner`), the
bridge token of a launch (`core::bridge_token`), the HTTP models
(`http_transport`, `api::lite_llm`, `api::nvidia`, `api::ollama_health`) and
the state the server shares (`state`), with what it holds
(`core::ollama_registry`, `core::peer_links`, `workflows::step_room`). The
runner and the adapters stay in one crate: each builds the other, and the
checks of a launch are between them. Its links to kronn-l1 were cut this way:

- `core::api_access_text` holds the words for an API policy, which the MCP
  configuration writes; `core::api_access`, in kronn-l1, decides what a policy
  allows and re-exports them.
- `core::comfyui_references` holds the names of the local ComfyUI
  (`names_local`), which the bridge token reads; `api::comfyui` re-exports them.
- `workflows::step_outcome` holds `StepOutcome`, which a step's room receives;
  `workflows::steps` re-exports it.
- `is_stall_error` sits in kronn-runtime's `agents::idle_watchdog`, which writes the
  message it recognises.

Its root file is `agent_runtime.rs`: `agents.rs` would clash with the folder
`backend/src/agents/`. kronn-l1 keeps what runs a workflow step and calls an
API. It went from 107 323 lines to 36 267. The manifest is
`backend/crates/agents/Cargo.toml`.

With these four crates, `kronn-lanes`, `kronn-audit` and `kronn-federation`
depend on kronn-agents, and `kronn-portability` on kronn-resources, no longer on
kronn-l1: they compile beside it, and a change in the execution of a workflow
step does not rebuild them. The sections above describe each of them as it was
extracted, when the modules it uses were in kronn-l1. What is left in
kronn-l1 is the execution of a workflow step (`workflows::steps`,
`workflows::triage`), the calls to an API and who may make them
(`workflows::api_call_executor`, `core::api_access`), Quick Execs, the launch
of a batch, and a few endpoints and tables nothing below reads.

### The split of kronn-l0

In 0.15.5 kronn-l0, 196 119 lines, became eight crates and no longer exists
(KT-1926, KT-2135). kronn-repository and kronn-secrets do not depend on each
other, and neither do kronn-config and kronn-conversation-store. kronn-access
needs kronn-host and kronn-models only; kronn-git needs neither kronn-runtime
nor kronn-conversation-store. The other crates above still use the eight, most
of them through kronn-resources.

What tied the domains together moved down, without a hook:

- `core::process_env` holds the environment a process gets, below the start of
  an agent (`core::child_env`); `core::data_dir` the data directory and the
  refusal to use the real one in a test; `core::dispatch_identity` the tags of
  a launch, read by its clean-up.
- `core::config_key` reads the key line of a settings file, for the settings
  and for the copies Kronn keeps of them; `core::saved_language` the language.
- `core::host_paths`, `core::github_remote` and `core::lint_types` hold what the
  repository scan shared with the models and the storage.
- `db::proposal_ingest` stores the proposals of a message on the connection that
  writes it; `db::planning_proposals`, above, applies the decisions.

A test binary is recognised when the process runs (`core::test_mode`): every
crate above kronn-host submits `UnitTestBinary` in its root file, and a test
names the crate that forgets it. Without it, that crate's tests would use the
real data directory.

`backend/Cargo.toml` names its members one by one, and a test compares the
list with `backend/crates/`. A glob made Cargo fail on a folder that only holds
the ignored `bindings/` of a crate that is gone.

### The split of kronn-l2

In 0.15.5 kronn-l2 went from 199 793 lines to 10 407 (KT-2135, KT-1926).
Six feature crates took its domains. kronn-task-journal and
kronn-workflow-steps do not depend on each other: a change of a workflow step
does not rebuild the storage of the task executions. The engine is above the
orchestration, because a workflow step can launch a task execution; the
orchestration never starts a workflow. What is left in kronn-l2 is a few
endpoints, the re-exports the crates above read, and uptests.

What tied the domains together moved down, without a hook:

- `core::orchestration_messages` holds the text formats the journal and the
  orchestration both read, `core::workflow_discussions` the identifiers of a
  delegation and the notice of a batch's progress.
- `workflows::gate_step` holds the feedback of a gate, read by the main step
  and by its shadows; `core::quick_exec_rules` what a Quick Exec may run, read
  by an agent's command and by a workflow step.
- `db::orchestration` registers the lookup of a task's execution and the
  adoption of its checklist, two hooks the planning reads.
- The tests of a step that need the engine (`*_engine_tests_up.rs`) are
  uptests of kronn-l2; the fixtures both sides use are in
  `*_engine_tests_fixture.rs`.

`backend/src/workflows/mod.rs` belongs to kronn-workflows; the crates below it
declare their part of `workflows` in their root file.

### The split of kronn-l3

In 0.15.5 kronn-l3 went from 199 160 lines to 29 031 (KT-2135, KT-1926). Six
feature crates took its domains. A crate depends on what it uses: a change in
the discussions does not rebuild kronn-projects, and kronn-documents sits below
kronn-l2. What is left in kronn-l3 is the health endpoint, the re-exports the
server reads, and the uptests of lower modules.

What tied the domains together was cut this way:

- The steps of an audit and the documents they write are in
  `core::audit_steps`, the sections a human owns in `core::document_sections`,
  the lease of whoever writes a project's documentation in `core::docs_write`.
  Projects, discussions and audits read them; none reads the other for them.
- Hooks (see "Calling up") carry the calls that must act above: the message a
  workflow step posts in its room, the stop of the validation turns while a
  writer holds the lease, the save of a reviewed briefing, and what an answered
  question card does. The answer is decided in the transaction; its effect on
  the disk runs once after the commit, never on a rollback.
- `api::discussion_scope_request` holds what an agent may do about a room's
  reach: read it and ask. Changing it stays in `api::discussion_scope`, which can
  stop a running turn.
- `api::discussion_questions` and `db::discussion_questions` stay in one crate:
  the route is the only caller that checks the confirmation of an answer.

`kronn-orchestration-tests` and `kronn-agent-tests` hold uptests that need
kronn-l3 and nothing of the server: 105 000 lines that were compiled inside the
server's own test build. They have no production code and depend on nothing
outside a test build.

Every crate exposes the same paths. A layer root re-exports the layer below
and adds its own modules:

```rust
pub mod core {
    pub use kronn_agents::core::*;
    pub mod quick_exec;         // a module owned by this layer
}
```

so `crate::core::config` and `crate::core::quick_exec` are written the
same way in every crate that can see them. The lowest crate that owns part of
a top-level module declares it in `backend/src/<top>/mod.rs`; the layers above
declare theirs in their root file.

A crate sees its own modules and those of the layers below, never above:
Cargo refuses a dependency cycle, so a module that starts using something from
a higher layer no longer compiles until it is moved up or the call is inverted.

## Adding or moving a module

- A test that checks the source of another crate reads it when it runs, with
  `core::test_mode::repository_source("src/main.rs")`. `include_str!` of that
  file would rebuild the crate that holds the test, and all those above it, at
  each change of the file (KT-2631).
- A new module goes in the lowest crate that holds everything it uses, as long
  as that crate stays under the size limit. Declare it in that crate's root
  (`pub mod <top> { … pub mod <name>; }`), or in `<top>/mod.rs` for layer 0 of
  that top-level module.
- To move a module, move its `pub mod` line from one root to the other. Paths
  in the rest of the code do not change.
- Items used from another crate must be `pub`: `pub(crate)` stops at the crate.
  Everything else stays `pub(crate)`: the compiler then reports what nothing
  calls, which it cannot do for a `pub` item.
- `impl` blocks of a type stay in the crate that defines the type.
- A test binary links the hooks (see below) of its own crate and of the
  crates below it only. Run a module's tests in its new crate before moving
  it: a test that needs a hook of the crate it leaves fails there.

## Calling up: hooks

A lower crate cannot name a higher one. When it needs code that lives above
(a route handler, a workflow tool), the lower crate declares a hook type and
the higher crate registers its implementation with `inventory`:

```rust
// lower crate — backend/src/core/uplink.rs
pub struct PageResources(pub fn(&Connection, &str) -> Result<Option<Vec<LivePageResource>>>);
inventory::collect!(PageResources);

// higher crate
inventory::submit! { crate::core::uplink::PageResources(list_resources) }

// caller, in the lower crate
let hook = crate::core::uplink::required::<PageResources>()?;
```

Hooks that take the application state are in `core::uplink_state`; the
database boot steps use the same mechanism (`db::BootStep`). The server lists
every hook in `kronn::missing_uplinks()` and refuses to start when one has no
provider; a test fails when a declared hook is missing from that list.

## Tests

- **Own tests** stay beside the code, in the crate of the module.
- **Test helpers used by other crates** are behind the `test-support` feature
  of the layer crates (`#[cfg(any(test, feature = "test-support"))]`). The
  crates above enable it through their dev-dependencies only; the server is
  linked without it, and CI checks that (`cargo tree`, quality job).
- **Tests that reach into a higher layer** are compiled by the crate of that
  layer. The test code is in a `*_up.rs` file next to the module; a wrapper in
  `backend/src/uptests/` gives it the scope of the module it tests, and the
  higher crate's root lists the wrapper in `mod uptests`. Such a test is named
  `uptests::<top>__<module>__<tests>::…`.
- **Behaviour that differs in a unit-test process** (short timers, refusal to
  write the real config) asks `core::test_mode::on()` when the process runs,
  not `cfg(test)` alone: a test binary of a higher crate links the lower
  crates as ordinary libraries, and the integration binary and the server
  must keep the real behaviour.
- **Repository paths** in code and tests come from `crate::BACKEND_DIR` (the
  `backend/` folder in every crate), not from `CARGO_MANIFEST_DIR`, which is
  `backend/crates/<name>` in a layer or feature crate.

Every crate is a default member of the workspace, so a bare `cargo clippy` or
`cargo test --lib <filter>` in `backend/` covers all of them; CI and the
Makefile still say `--workspace`. The server is built with `-p kronn`, which
resolves the features of the server and nothing else. Commands: `cargo nextest run
--workspace`, `cargo clippy --workspace --all-targets`, and `make typegen`
exports the TypeScript bindings of every crate into `backend/bindings/`.

## Limits enforced in CI

| Gate | What it refuses | When |
|---|---|---|
| `backend/scripts/ci/crate_size.py` | A crate over 200 000 lines (its root and every module file reached from it, tests included) | Quality job, before any compilation |
| `backend/scripts/ci/rustc_memory.py` | A crate whose compilation peaked over 7 GB of resident memory (highest peak measured in CI: 5.76 GB) | After the instrumented build, from the peaks `scripts/ci/rustc_one_at_a_time.sh` records |

When the size gate fails, move modules to another crate (the lowest one that
can hold them), carve a feature out into a feature crate (as `kronn-lanes`) or
add a layer crate: a new `backend/crates/<name>/Cargo.toml` and its root file. Raising the limit is not the fix: the memory gate measures
what the limit is there to prevent.
