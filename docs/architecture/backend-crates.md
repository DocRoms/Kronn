# Backend crates

The backend is a Cargo workspace of eleven crates: a base crate, four layers,
five feature crates and the server. One rustc process compiles one crate and its peak memory
follows the crate's size: as a single crate of about 875 000 lines, the
instrumented test build needed 17 to 21 GB and was killed on the 16 GB CI
runner (KT-1854). No crate may grow back
to that size: two CI gates enforce it (see "Limits enforced in CI").

## Layout

| Crate | Root file | Depends on |
|---|---|---|
| `kronn-redact` (base: the redaction of secrets) | `backend/src/redact.rs` | external crates only |
| `kronn-l0` | `backend/src/layer0.rs` | `kronn-redact` |
| `kronn-l1` | `backend/src/layer1.rs` | `kronn-l0` |
| `kronn-lanes` (feature: the warm worker lane) | `backend/src/lanes.rs` | `kronn-l0`, `kronn-l1` |
| `kronn-audit` (feature: the project audit) | `backend/src/audit.rs` | `kronn-l0`, `kronn-l1` |
| `kronn-portability` (feature: what an export carries) | `backend/src/portability.rs` | `kronn-l0`, `kronn-l1` |
| `kronn-federation` (feature: the WebSocket bus and the federation between instances) | `backend/src/federation.rs` | `kronn-l0`, `kronn-l1` |
| `kronn-l2` | `backend/src/layer2.rs` | `kronn-l0`, `kronn-l1`, `kronn-lanes`, `kronn-audit`, `kronn-portability`, `kronn-federation` |
| `kronn-plugins` (feature: plugins) | `backend/src/plugins.rs` | `kronn-l0` to `kronn-l2`, `kronn-lanes`, `kronn-audit`, `kronn-portability`, `kronn-federation` |
| `kronn-l3` | `backend/src/layer3.rs` | `kronn-l0` to `kronn-l2`, `kronn-lanes`, `kronn-audit`, `kronn-portability`, `kronn-federation`, `kronn-plugins` |
| `kronn` (server binary, integration tests) | `backend/src/lib.rs` | all ten |

`backend/Cargo.toml` is the workspace root and the `kronn` package; the layer
crates have a manifest each under `backend/crates/l<k>/` whose library path
points back to `backend/src/layer<k>.rs`. Source files did not move: every
crate's modules live in `backend/src/<top>/`, and a file belongs to the crate
whose root declares its module.

## Layers and feature crates

`kronn-redact` sits below every layer and uses nothing else of Kronn: the
redaction of secrets (`core::redact`, `core::export_secrets`,
`core::baseline`) and the `debug_without_secrets!` macro. It took kronn-l0 back
under the size limit. kronn-l0 re-exports its modules in `core`, so their paths
do not change. The export reads models it cannot name through a trait,
`export_secrets::Resource`, that kronn-l0 implements for `Workflow` and the
quick items; kronn-l0's `core::export_secrets` adds the `RepositoryResource` of
those models. Its tests build real models through a dev-dependency on kronn-l0,
the one dependency cycle of the workspace, which Cargo allows for tests.

Layers hold the shared base that most of the backend uses: storage, models,
the agent runners, the process and sandbox plumbing. A feature crate holds one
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
`core::task_worker_lane_settings`, in kronn-l1.

KT-2269 moved two more lane modules from kronn-l2 into kronn-lanes: the lane
seeds a task worktree copies from the main checkout
(`core::task_worker_lane_seeds`) and the fetch of what a worker's lock files
reference (`core::task_worker_dep_fetch`). They use kronn-l1's
`core::worktree`, `core::task_worker_env` and `api::agent_workspace_tools`,
and kronn-lanes' `core::integration_seed` and `core::task_worker_lane_warm`;
`kronn-l2` re-exports them in `core`.

`kronn-audit` is the second (KT-2135): the project audit, its detectors and
the facts it checks (`core::audit_baseline`, `core::audit_detectors`,
`core::audit_ecosystems`, `core::audit_state`, `core::ci_facts`,
`core::secret_facts`, `core::project_rules`, `core::resolution_proof`), the
tech-debt index (`core::td_index`) and the docs it writes with their
provenance (`core::doc_provenance`, `core::docs_folder`, `core::docs_merge`,
`core::legacy_docs`). Nothing in kronn-l1 uses them; they use kronn-l1's
`core::worktree`. `kronn-l2` re-exports its `core` (kronn-l1's and the audit
modules) in place of kronn-l1's. The citation checker, `core::docs_citations`,
stays in kronn-l1: the worktree and Git code there use it.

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

`kronn-plugins` is the third (KT-2135), above kronn-l2 and below kronn-l3:
the API of plugins, MCP servers and API connections (`api::mcps`), the
portability of a plugin selection (`api::plugin_portability`) and the checks
of connection tokens (`core::token_checks`). `kronn-l3` re-exports its `api`
and `core` (kronn-l2's and the plugin modules) in place of kronn-l2's; the
agent tools in kronn-l3 use them.

`kronn-portability` is the fourth (KT-2206), between kronn-l1 and kronn-l2:
what an export carries (`core::export_report`), the objects its scripts cite
by id, followed transitively (`core::export_graph`), and the skill and binding
bundles it writes (`core::binding_bundle`). It took kronn-l2 back under the
size limit without moving a file. They use kronn-l1's `core::skill_bundle`,
`core::directives`, `core::profiles` and `db`; nothing in kronn-l1 uses them.
`kronn-l2` re-exports the three modules in `core`, so the workflow export
(kronn-l2) and the Artifact export (kronn-l3) keep their paths.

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
kronn-l3 to kronn-l2: the Live Page actions and their trusts
(`db::live_page_actions`, `db::live_page_action_trusts`, which use kronn-l2's
`db::discussion_actions`, `db::kronn_action_engine`, `core::project_profile`
and `workflows::run_pins`)
and the Ollama endpoints (`api::ollama`, which uses kronn-l1 only).

Every crate exposes the same paths. A layer root re-exports the layer below
and adds its own modules:

```rust
pub mod core {
    pub use kronn_l0::core::*;
    pub mod access;             // a module owned by this layer
}
```

so `crate::core::config` and `crate::core::access` are written the
same way in every crate that can see them. The lowest crate that owns part of
a top-level module declares it in `backend/src/<top>/mod.rs`; the layers above
declare theirs in their root file.

A crate sees its own modules and those of the layers below, never above:
Cargo refuses a dependency cycle, so a module that starts using something from
a higher layer no longer compiles until it is moved up or the call is inverted.

## Adding or moving a module

- A new module goes in the lowest crate that holds everything it uses, as long
  as that crate stays under the size limit. Declare it in that crate's root
  (`pub mod <top> { … pub mod <name>; }`), or in `<top>/mod.rs` for layer 0 of
  that top-level module.
- To move a module, move its `pub mod` line from one root to the other. Paths
  in the rest of the code do not change.
- Items used from another crate must be `pub`: `pub(crate)` stops at the crate.
- `impl` blocks of a type stay in the crate that defines the type.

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
`cargo test --lib <filter>` in `backend/` covers the eleven of them; CI and the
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
