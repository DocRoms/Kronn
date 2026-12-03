# Resource identity table and symbolic references (ADR-005 slice 3)

`resource_identities` (migration 196) generalises the Artifact-bundle-only
`artifact_import_origins` (migration 188) into `(project_key, kind, slug) ->
target_id`, with at most one target per key. See
`backend/src/db/sql/196_resource_identities.sql` and
`backend/src/db/resource_identities.rs`.

- `project_key` is the destination project's normalised `repo_url`
  (`api::discover::normalize_repo_url`), else its path, else `""` — never the
  local project UUID, which does not survive a clone onto another machine.
  Limitation: the key is computed at lookup time from the project's current
  `repo_url`/path, not stored on the project — a project that gains a
  `repo_url` after some identities were recorded under its former path-based
  key no longer matches those rows (they stay reachable only through the
  global-scope fallback below, keyed on `slug` alone).
- `slug` is an Artifact's real, declared `slug` field; for Workflow, Quick
  Prompt, Quick Api and Quick Exec — which don't carry a separate slug field
  yet — it is the bundle's own `id`, the identity already stable across
  re-exports of the same resource (`Resource::slug` in
  `backend/src/api/artifact_portability/import.rs`).
- `resource_identities::upsert` is an `INSERT ... ON CONFLICT DO UPDATE`:
  reimporting the same `(project_key, kind, slug)` updates that one row
  instead of accumulating a duplicate mapping, unlike the table it replaces.

See also [resource-library-identity](resource-library-identity.md) (ADR-005
slice 1, custom skill / directive / profile identity) for the companion,
filename-derived identity that predates this table and that this slice's
symbolic references resolve against.

## Candidate matching in the Artifact bundle importer

`artifact_portability::import::prepare_plan` looks up
`resource_identities::lookup_scoped(project_key, kind, slug)` to find a
prior local copy of a bundled dependency, replacing the former unscoped
`(kind, source_id)` scan. `lookup_scoped` tries `project_key` first, falling
back to the global scope (`""`) when it is non-empty and the project-scoped
row misses — the same rule `resolve_symbolic_reference` uses, factored into
one function so both call sites and the migration's global-scope rows agree.
This matters because migration 196 placed every identity that predates this
table into the global scope: without the fallback, importing a
previously-imported slug into a project would never find that row and would
create a duplicate copy instead of reusing it. Two imports of the same
bundle into two different projects still don't share or collide on *new*
identities — each project's own import still records its own
project-scoped row (`record_origin`, called only for a `Create`
disposition). The root Artifact keeps its existing "always a fresh copy"
behaviour (`artifact_roundtrip_imports_legacy_values_exports_bare_and_reuses_previous_import_identities`);
only the anti-stale-preview observation changed, from a growing "generation"
counter to observing whichever identity the slug currently maps to
(`prepare_plan` in `backend/src/api/artifact_portability/import.rs`).

## Symbolic references

`resource_identities::resolve_symbolic_reference` resolves `prompt:<slug>`,
`workflow:<slug>`, `qe:<slug>`, `qa:<slug>`, `skill:<slug>` and
`plugin:<server>` to a local identifier, using the same `lookup_scoped`
project-then-global rule described above. `plugin:<server>` reuses
`mcps::find_config_for_server`; `skill:<slug>` tries `custom-<slug>` first
(ADR-005 slice 1 ids) then the bare slug (builtin skills, embedded at
compile time, e.g. `rust`).

## Instance-bound requirements reused, not reinvented

The Artifact bundle importer already reused `remap_html`
(`artifact_portability::import::remap_html`) for ids embedded in HTML
actions.

### Plugin and model connections (KT-2203)

A plugin config id (`api_config_id`, an Agent step's `mcp_config_ids`, a Watch
trigger's `api_config_id`, a Quick API's `api_config_id`) and a model
connection id (`connection_id` of a step's `agent_settings`, `decide`, each
shadow's agent and the shadow merge's agent, and a Quick Prompt's own
`connection_id` and `agent_settings.connection_id`) are local to the Kronn that
made them. `backend/src/core/connection_import.rs` walks every one of them in
one place, for both the Artifact import and the workflow import:

- **Export.** Both bundles carry `connection_plugins`, a map config id → plugin
  id for every plugin config the content names that the exporting Kronn has
  (`connection_import::connection_plugins`). An Agent step's
  `mcp_config_ids` has no `api_plugin_slug` next to it: the map is how the
  import knows its plugin.
- **Preview.** `connection_import::needs` lists each foreign id this Kronn
  lacks, once, as a `ConnectionImportNeed`: the plugin and its name (local
  server, else the built-in registry), the usages grouped by owner id (the
  steps by name, and `trigger` for a Watch trigger), and the candidates. A
  plugin config's candidates are this Kronn's configs of the same plugin, the
  project-linked and global ones first. A model connection's are the ones
  every use can run on: the agent it pairs with
  (`external_api_connections::agent_mismatch`), or for a Decide step an
  OpenRouter connection whose decision model is the step's; `for_agents` and
  `for_decision_models` say which, and the dialog words its hints « compatible
  » then. A Quick Prompt's `agent_settings.connection_id` gets no agent rule:
  neither the save nor a run reads it. A model connection this Kronn has but
  that cannot run where the file uses it (a pair saved before KT-2032) is a
  row too, with `local_label` naming it and `local_misfit` saying why
  (`agent`: another agent's; `decision`: not the Decide step's decision
  model). Ids are read as the run reads them: a blank one is no connection.
  `preselected` is set when exactly one
  candidate exists. A usage that is a Quick Prompt's own connection carries
  `prompt_agent`. A created resource's connections are not in
  `execution_requirements`' warnings any more; a reused one keeps what it has,
  and its missing connections are still warned about there.
- **Import.** The requests carry `connection_choices` (`kind`, `source_id`,
  `target_id`, `null` = configure later). `ConnectionRemap::new` refuses an
  unknown, duplicate or non-candidate choice, and says whether the target is
  absent here, another plugin's config or a model connection that cannot run
  there, before anything is written: at the top of `commit_plan` in
  `backend/src/api/artifact_portability/import.rs`, before the skill and
  binding files; before `skill_bundle::apply` in `import_workflow_written` in
  `backend/src/api/workflows.rs`. The chosen id then replaces the foreign one
  everywhere. Nothing left to configure refuses the import, as before KT-2203.
  A connection left for later keeps the file's id, except a Quick Prompt's own
  `connection_id`: it is a foreign key
  (`backend/src/db/sql/153_quick_prompt_external_connection.sql`,
  `ON DELETE SET NULL`), so `connection_import::clear_unusable_prompt_connection`
  stores it empty when it is absent here or goes with another agent, as after
  its connection is deleted; the prompt then runs on its agent's default
  endpoint here (a Custom one cannot run).
- **What is left to configure.** Read from what is stored, once the choices
  and the legacy rebind are applied, as `ConnectionImportNote`s (`reason`,
  owner, step and `part`: `shadow`, `merge`, `decision` or `trigger`, the
  connection, the agents or decision model, and an English `message`):
  `workflows::connection_pairs::import_notes` per workflow (each pair the run
  refuses, from the save's pair list; each Decide step whose connection is
  absent or lacks its decision model, by `decide_step::callable_decision_model`;
  each plugin config absent here, by `connection_import::workflow_plugin_notes`),
  `connection_import::quick_api_note` per Quick API, and the Quick Prompt
  note above. They are the Artifact result's `connection_notes` and the
  workflow import's `ApiResponse.connection_notes` (its `notice` repeats the
  messages). A Decide step that names no model of its own has
  `decision_model: null`: no connection serves it, and its sentence says so.
  The dialogs show these notes only, in the UI's language
  (`connectionNoteText` in `frontend/src/lib/connectionImport.ts`), in one
  « Importé. Reste à configurer » box (`ConnectionImportFollowUps` in
  `frontend/src/components/ConnectionImportRows.tsx`): the Artifact dialog
  and the workflow import drawer both stay open on it. Not one toast per
  note: `useToast` keeps at most 3 transient toasts and evicts the oldest.
- **Legacy rebind.** `rebind_api_configs_except` /
  `rebind_quick_api_config_except` (`backend/src/api/workflows.rs`) still
  retarget a step's or a Quick API's `api_config_id` with no choice to a local
  config of the same plugin (`api_plugin_slug`), for API clients that send no
  `connection_choices`; they skip the ids the importer chose to configure
  later. A Watch trigger's `api_config_id` is only replaced by a choice.

A newly created Workflow step's `skill_ids` / `profile_ids` / `directive_ids`
are filtered through `core::skills::get_skill` / `core::profiles::get_profile`
/ `core::directives::get_directive` at commit time
(`resolve_step_requirements`): a reference that resolves locally is kept
unchanged (ids already double as slugs, per ADR-005 slice 1), one that
doesn't is dropped rather than carried over dangling. `execution_requirements`
reports the same gap as a non-blocking `ArtifactImportWarning` in the
preview, for skills, profiles and directives, and for the connections of a
reused resource — missing instance-bound requirements are signalled, never
silently kept or blocked on.
