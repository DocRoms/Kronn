# Artifacts architecture (formerly Live Pages)

## Product naming and compatibility

The UI calls this library **Artifacts**. Existing `page_*` MCP tools,
`/api/pages` endpoints, `/standalone/pages/…` and `/standalone/pages/mosaic?…` URLs, `PublishPageData`
workflow steps, stored IDs and sandbox event names keep their established
contracts. An Artifact is the same persisted resource; renaming its product
label does not migrate or duplicate it. Code identifiers keep
“page” for that domain model (`live_page_*`, `page_*`, `/api/pages`).
[src: file: frontend/src/lib/i18n/locales/en.ts:503-601#nav.pages]
[src: file: frontend/src/lib/live-page-navigation.ts#standaloneLivePageUrl]

## Portable JSON bundles

The Artifact export action downloads a `kronn.artifact` version-2 JSON bundle
(version 1, without bundled skills, still imports).
It contains the current HTML and each dataset's definition: name, kind,
schema and retention settings. It carries no dataset value unless the person
includes it, dataset by dataset, in the export dialog (#273, #1068).

What each dataset expects always travels. A declared schema is used as it is.
Otherwise Kronn reads names and types from the values, never a value, and the
dialog lists every one of them: a name that is itself data (a client, a city)
is taken out by reading its object as a table. An export nobody saw in a dialog,
such as an agent's, carries no format read from the values. The one shown is
kept as the dataset's own once the file left.
[src: file: backend/src/core/data_format.rs#bare]
[src: file: backend/src/db/data_export.rs#read]
[src: file: backend/src/db/data_export.rs#accept]
[src: file: frontend/src/components/ExportDataChoices.tsx#ExportDataChoices]

An import says which datasets arrive empty and which step of which workflow
fills them. An update keeps the values already here. Where both sides have
values, the person can merge them or, once confirmed, replace them. A merge is
offered only when it cannot make duplicates: points already here are
recognized, an object is merged by name, a list by a field that identifies each
of its records on both sides.
The preview says how many points the limits of the dataset will drop, and names
the values it compared (`seen`): a choice made for others is refused, so nothing
published meanwhile is lost unseen.
[src: file: backend/src/db/data_import.rs#offered]
[src: file: backend/src/db/data_import.rs#without_values]
[src: file: backend/src/db/data_import.rs#write]
[src: file: frontend/src/components/ImportDataChoices.tsx#ImportDataChoices]

An imported Artifact or workflow whose name is taken gets the free one the
preview gives (`suggested_name`), unless the request names it. The import asks
for the strong confirmation, its preview does not.
[src: file: backend/src/api/artifact_portability/import.rs#distinct_name]
It follows parsed action targets and workflow dependencies transitively,
including saved workflows that publish into the root Artifact, their failure
steps, sub-workflows, Quick Prompts, Quick APIs, Quick Execs and secondary
Artifacts. Secondary Artifacts do not pull in unrelated incoming publishers.
Export uses one read transaction. Missing dependencies, unsupported bundles and
bundles exceeding 64 MiB or 512 resources fail explicitly; nothing is silently
truncated. Historical HTML revisions, run/publication history and discussion
links are not included. A bare export reads only the page, its current revision
and its dataset definitions: no value or point is loaded, and the 64 MiB
estimate counts that exported metadata.
[src: file: backend/src/models/artifact_portability.rs#ArtifactBundlePoint]
[src: file: backend/src/models/artifact_portability.rs#ArtifactBundle]
[src: file: backend/src/api/artifact_portability.rs#MAX_BUNDLE_ITEMS]
[src: file: backend/src/api/artifact_portability.rs#export_bare_page]
[src: file: backend/src/api/artifact_portability.rs#export_bundle]

Import is available in the library and in a workflow's publishing step before
the library is activated. The user selects a project and reviews each planned
creation, reuse or conflict before committing. Reuse requires a matching source
identity (or a recorded earlier import) and definition; names alone never match.
Changed definitions require an explicit local-version or new-copy choice.
The root Artifact is always new. Publishers and action-bearing dependencies
that need different destinations are copied, with typed references remapped;
literal text, CSS and unrelated JavaScript are not rewritten. An explicit reuse
that cannot target the new destination is rejected. New workflows are disabled;
existing workflows keep their state and no automation is executed by import.
For every Quick Exec that will be created, the preview shows the exact saved
command and argument array. The user must approve each command and refresh the
preview before import is enabled. The server requires these explicit source
identities in `approved_quick_exec_ids`; the reviewed digest includes approvals
and bundle content, so changing either invalidates the previous review.
Reused local Quick Execs require no new approval. Choosing another file clears
all approvals. New Quick APIs show their saved method, endpoint and plugin;
an unspecified method is shown as unknown, not inferred.
The custom skills of bundled workflows and Quick Prompts travel as
`referenced_skills` (file, name, version, sha256): those in steps' `skill_ids`,
Quick Prompts, shadow variants and `refs`, plus any whole custom skill id
(`custom-x`, `custom-x@N`) a step text or a JsonData payload writes, and the
custom skills a bundled skill names in turn. The preview shows each one as
reused (same content here), created, or in conflict (same name, other content),
where the user picks a copy (default) or the local skill (`skill_choices`, part
of the reviewed digest). Steps, JsonData payload values and Quick Prompts are
remapped to the resulting ids; see the glossary's "Bundled skill".
The custom directives and profiles that steps, Quick Prompts and Quick APIs
bind travel as `referenced_directives` and `referenced_profiles`. An import
reuses the local custom entry that says the same thing (a directive's category
and content; a profile's category, role, persona prompt and default engine),
whatever its name, and creates the others under a free name: importing a file
twice never makes a second copy. The preview lists each as reused or created
(`bindings`); there is nothing to choose.
An id of a saved Artifact, workflow or Quick object written in a text the file
carries is followed too (KT-2206). Such texts are a step's script, stdin,
prompt, a shadow's inline prompt and JsonData payload (its typed fields aside),
a Quick Prompt's template, and the content of a bundled skill, directive or
profile, as the file writes them: an id inside a masked secret cites nothing.
Both exports walk one graph. First come the typed dependencies, which is what
the file held before; one of them that cannot be read still fails the export.
Then each cited object is added with what it uses, transitively, unless
`?exclude=<id,…>` names it. A cited object is left out with a reason code, and
the export goes on, when it or something it uses cannot be read
(`unreadable`), would break the 512-object (`too_many`) or 64 MiB
(`too_large`) limit, or is outside a bridge token's reach (`out_of_scope`).
For a bridge token, each object a cited one brings is admitted before it is
read, so one the token may not see is only ever `out_of_scope`; so is one the
token sees but whose response scoping would cut it (it names a config or a
room the token may not see), since a workflow export cut anywhere is refused
whole. A typed dependency out of reach still refuses the export.
Both exports hold cited objects to these limits and keep 1 MiB of the 64 for
the summary and the envelope; skill, directive and profile texts count too.
What a workflow uses by type is not held to them, as before KT-2206. `cited`
has one row per object a text cites and nothing reaches by type. Each row gives
its kind, id, name and project, `included`, a `reason` when it could not be
carried, and every citing step or text. What a cited object brings by type is
no row of its own: removing that object removes it too. A removed object that
another cited object uses by type stays in the file: its row says
`brought_back` and names that object (`brought_by`). A custom skill, directive
or profile that no longer exists here is a `missing` row. `not_carried` still
lists, per place, what the file names and does not hold. A bridge token gets
no name or project for a row the file does not carry; the reason codes name
nothing. The Workflows and Artifacts pages show `cited` as a summary before the
download, with the reasons in words. Removing or putting back a row rebuilds
the file with `exclude`; the summary says « updating » while it waits, drops
an answer that lands after Cancel or a newer change, shows a failed rebuild
inside the dialog, and then shows what the server sent back, so the file that
downloads is the one the summary describes. No summary appears when nothing is
cited outside the typed fields and `refs`. Declaring the dependency in `refs`
is the durable fix. Both imports rewrite every whole pasted id of an object the
file carries to the copy's id. This covers the same texts, and the skills,
directives and profiles the import creates (not those it reuses). An object the
Artifact import reuses keeps its pasted ids, so "must be copied" is decided on
typed fields as before. A second import of the same file reuses what the first
wrote: a local object is identical when it equals the file remapped with or
without its pasted ids (to this import's copies). One that equals it only with
the earlier import's copies (a pasted root Artifact, or an object each import
copies again, such as the root's publisher) is copied again (`retargeted`),
wired to this import's copies, as a typed dependency that moves is. A skill,
directive or profile is the same only when, where the file pastes an object's
id, it writes that id or a copy some earlier import made of that very object;
any other id is another text. Both imports keep a history of what they wired
each carried object to: the workflow import records every copy it made, the
Artifact import every object it copied or reused. It is one row per kind,
source and copy in `resource_identities` (kind `import_copy:<workflow |
quick_prompt | quick_api | quick_exec | page>`, slug exactly
`<source>><copy>`, both lowercase; `target_id` keeps the copy's own case),
scoped like every identity by the destination's project
key (its repository URL, else its path, else the global scope), and never
overwritten. A text an earlier import wrote and a later one reused still names
the copy it was first wired to, so it stays reused on every later import
instead of turning into a conflict or a second copy. This is by design: the
price of not duplicating texts is that a reused text keeps naming the first
import's copy. A row counts only while its copy exists and belongs to the
destination project; nothing deletes rows. A deleted copy, or the copies of a
deleted project (which fall back to the global scope, so a project recreated
on the same repository does not own them), make the text another one again: a
skill conflict, a new directive or profile. An object this very Artifact plan
reuses is this import's target whoever owns it (a global copy a project import
falls back to, an explicit Reuse choice), so a text naming it stays reused.
Any other earlier copy counts only through the history and its owner check:
a global copy a project import reaches as a conflict it does not reuse makes
the texts naming it another text. Every Artifact import records the history
pair of each object it writes or reuses, together with its identity. An
identity another writer made (the repository sync, the Quick API or Quick
Prompt routes) has no history row, so a text naming it is another text: a
conflict, never a wrong rewire. Directives and profiles are then written as
the plan decided, never matched again. The preview counts the
rewrites (`pasted_ids_replaced`). The MCP `workflow_clone` exports
with `follow_cited=false` and imports with `keep_pasted`, so a clone's scripts
keep calling the originals.
[src: file: backend/src/core/export_graph.rs#walk]
[src: file: backend/src/core/export_graph.rs#rows]
[src: file: backend/src/core/export_report.rs#report]
[src: file: backend/src/core/export_report.rs#replace_pasted_ids]
[src: file: backend/src/core/export_report.rs#replace_pasted_ids_in_files]
[src: file: backend/src/core/skill_bundle.rs#same_but_pasted]
[src: file: backend/src/core/binding_bundle.rs#apply_decided]
[src: file: backend/src/core/bridge_token.rs#ReadScope]
[src: file: backend/src/core/bridge_token.rs#keeps_whole]
[src: file: backend/src/db/resource_identities.rs#CopyKind]
[src: file: backend/src/db/resource_identities.rs#copy_is_live]
[src: file: backend/src/db/resource_identities.rs#record_import_copy]
[src: file: backend/src/db/resource_identities.rs#import_copies]
[src: file: backend/src/api/artifact_portability.rs#export_bundle_masked]
[src: file: backend/src/api/artifact_portability/import.rs#remap_value_counted]
[src: file: backend/src/api/artifact_portability/import.rs:1169-1172#identical]
[src: file: frontend/src/components/ExportCitedDialog.tsx#ExportCitedDialog]
[src: file: frontend/src/hooks/useExportFile.tsx#rebuild]
[src: file: backend/scripts/disc-introspection-mcp.py#call_workflow_clone]
[src: file: backend/src/api/artifact_portability/import.rs:854-856#approved_quick_exec_ids]
[src: file: backend/src/api/artifact_portability/import.rs:1369-1371#digest]
[src: file: frontend/src/components/ArtifactImportDialog.tsx:120#setApprovedExecIds]

An export carries no dataset values. A file exported before #273 still does:
its imported snapshots retain the publisher's values, including any identity a
workflow previously collected from an API's current-user endpoint. They are
not the recipient's identity: import copies those values as initial data,
and the runtime delivers those stored datasets without resolving a viewer.
When an Artifact uses such a dataset for a personal default, recollect using the
recipient's configured connection and reopen the Artifact before checking that
default; do not infer the viewer from an imported identity snapshot.
[src: file: backend/src/api/artifact_portability.rs:132-136#has_current]
[src: file: backend/src/api/artifact_portability/import.rs:1629#initial]
[src: file: frontend/src/lib/live-page-sandbox.ts#runtimeData]

Configured connections, their stored credentials, agent-library entries and
local files are not bundled. Definitions retain those references; preview lists missing known
plugin/model connections, skills, profiles and directives, and offers an
explicit import-and-configure-later confirmation. File paths and endpoint
availability are not checked. Copied webhook approval tokens are cleared.
A literal credential typed into an embedded Workflow, Quick Prompt, Quick API
or Quick Exec (authorization header, secret query/body value, `--token`-style
argument, `user:password@` in a URL) is replaced by a marker and listed in
`redacted_fields`, never its value; the import preview shows that list. `{{…}}`
references are kept. A Notify step's URL and a Gate's notify URL are always
replaced: a URL can be the credential itself.

The export dialog lists each masked value by its place (step, field, line) with
the masked text around it, and the user may keep some in clear (KT-2580). None is
kept by default, nothing is remembered, and it takes an authenticator: without
one the masked file is still there. `POST /api/exports/preview` answers the
choices and an `approval`, a keyed tag of the exported content and of the
selection, good until Kronn restarts. `POST /api/exports/{approval}/kept` writes
the file for the owner's confirmation code: another content or selection gets 409
`export_keep_changed`. Both routes answer the screen only: an agent or a script
gets 403 `export_keep_forbidden`, and a download with `?keep=` is refused the same way. The file lists what it holds in
clear in `kept_fields`, by place, and the import preview says so first.

A command or a prompt is masked whole. So is a script, unless each value in it
is a whole quoted text shown nowhere else: then only the values are masked, and
each row names its line (KT-2126). In a `python -c` script, a line
that only calls a function (`pin = json.load(f)`) or sets `None` is read without
its variable's name: it holds no literal (KT-2126)
[src: file: backend/src/core/script_code.rs:23#CODE_LINE]. One of its values can be kept
only when its bounds are certain and the export's masks, run again on the rest,
find nothing more there; the dialog shows that rest, which the file then holds.
[src: file: backend/src/core/export_keep.rs#opened]
[src: file: backend/src/core/export_keep.rs#keep]

Every string of those definitions is read: each is exported as JSON and walked
with a rule table that says how a field is read (header map, argv, shell line,
JSON) and which identifiers are never scanned (ids, enum tags, dates, agents,
models). Any other field, including one added later, is read as free text. The
same masking applies to a workflow export, a single Quick Prompt export and a
repository render, except that a render replaces a secret inside free text by a
`secret://NAME` reference itself and keeps the rest of the text. A field that
cannot take the marker back fails the export with a message instead.
[src: file: backend/src/core/export_secrets.rs#redact_as]
The selected project applies to newly created automation definitions and
Artifact action scopes. A deliberately reused local definition is unchanged.
[src: file: backend/src/api/artifact_portability/import.rs#remap_value]

`GET /api/pages/{id}/export`, `POST /api/pages/import/preview` and
`POST /api/pages/import` retain the established Artifact API naming. Import requires
the digest from the reviewed preview, recomputes it against current local
definitions and import identities, and refuses stale decisions. All resources,
datasets, points, origin mappings and the library activation commit in one
SQLite transaction; an error rolls everything back. Origin mappings identify
earlier imported copies without overwriting their source or local definitions.
[src: file: backend/src/lib.rs:1364-1373#artifact_portability]
[src: file: backend/src/api/artifact_portability/import.rs:2176-2179#preview_digest]
[src: file: backend/src/db/sql/188_artifact_import_origins.sql:4-9#artifact_import_origins]

## Status

Shipped in the first v0.10.0 vertical. Later phases may extend the rendering
catalogue, but they must preserve the storage and isolation boundaries below.

## Product boundary

An Artifact is a readable HTML report. It may be standalone HTML, use persisted
mock datasets during design, or receive production data from Kronn workflows.
It is not a monitoring backend and it does not call third-party APIs from the
browser. `ApiCall` and `CollectApiData` are responsible for collection,
`TransformData` can shape their typed JSON, and `PublishPageData` is responsible
for the durable hand-off to an Artifact.

An Artifact is a shared destination, not a child owned by one Workflow. Each
`PublishPageData` step stores the target Artifact ID (or legacy slug), so several
Workflows may publish different datasets into the same Artifact. The UI exposes
that configured relationship in both directions: a selected Artifact can be opened
from the step, and the Artifact viewer lists every saved Workflow step that targets
it. This is a configuration link; the publication ledger remains the source of
truth for actual run provenance. A compact status control in the viewer header
opens the three newest ledger entries as a vertical timeline without
permanently reducing the report viewport. Each entry distinguishes datasets
whose JSON actually changed from datasets that were checked but stayed
identical, includes append/retention point counts, and links to the exact
Workflow run when that provenance still exists. A publication that changes no
dataset at all writes no ledger entry (KT-1819), so the timeline lists data
updates; the "Synced" time next to it is the Artifact's `last_published_at`, which
every successful publication moves, changed or not.
`[src: file: frontend/src/pages/PagesPage.tsx#lastRefreshAt]`
Every enabled linked Workflow also exposes a compact run
action in this control; disabled Workflows remain visible but cannot be launched
until the operator enables them from the Workflow screen.

The header also reports the compact JSON payload size retained by all datasets.
The dropdown breaks that total down per dataset so operators can spot an
unbounded collection or time series before it becomes expensive. The measure
includes current snapshot/collection JSON and retained time-series payloads;
it excludes schemas, SQLite row metadata and indexes.

The first vertical targets small operational reports such as an Adobe analytics
follow-up: current indicators, a bounded time series and a table that changes
after each manual or cron run.

Artifacts form a library with persistent `pinned` and `archived` state. Deletion is
explicit and cascades the Artifact's revisions, datasets, points, publications and
links. The library deliberately reuses the Discussion sidebar interaction
model: search, favorite shortcuts, a canonical active section, multi-selection
actions and a collapsed archive section.

An Artifact's slug can be renamed (`PATCH /api/pages/{id}` with `slug`, the Artifact
header, or `page_update_html` with `slug`) under the creation rules: same ASCII
format, unique across all projects. The former slug is kept in
`live_page_slug_aliases`, so links, workflow steps and API calls that still
name it reach the Artifact. Resolution tries the id, then a live slug, then a
former slug, so an alias never shadows another Artifact. A former slug stays
reserved for its Artifact (only that Artifact may take it back) until the Artifact is
deleted, so no other Artifact, import included, can capture its old links.

Multi-selection can also open two or more Artifacts in one external mosaic route.
Two-Page presets support columns or rows; three-Page presets place the first
selected Artifact above, below, left or right of the other two; four or more Artifacts
use a responsive automatic grid. Every tile independently reuses the same
opaque `sandbox="allow-scripts"` rendering and parent-fed dataset bridge as the
single standalone Artifact, so combining reports does not merge their HTML, CSS or
JavaScript contexts. Each tile names its Artifact in a one-line caption above
the frame (KT-1990); before, the title was only the frame's `title` attribute,
which a reader does not see.
[src: file: frontend/src/pages/StandaloneLivePageMosaic.tsx:154#standalone-live-page-mosaic-caption]

An Artifact may also be linked to one or more Discussions. `created_from` records
the room where an agent authored the Artifact; `attached` is an explicit later
association. These links are independent from Workflow publisher links and are
deleted automatically if either side is removed.

An HTML preview in a persisted discussion message can be promoted with
**Make an Artifact**. The title is editable; the preview's HTML, CSS and JavaScript
are copied unchanged to a new Artifact, with no workflow or command execution.
The creation request includes `discussion_id` and `source_message_id`; the
server verifies their relationship, inherits the discussion's project when no
project was supplied, and resolves title/slug collisions with a fresh suffix.
The Artifact, initial revision and source link are created in one transaction.
The library's source link opens the discussion at that exact message. Removing
the message clears only its source anchor and preserves the Artifact and its
discussion link. Streamed previews without a persisted message id do not offer
this action.
[src: file: backend/src/api/live_pages.rs:720-738#source_message_id]
[src: file: frontend/src/hooks/useDocArtifact.ts#create]
[src: file: frontend/src/components/DocPreview.tsx:157#DocPreviewArtifact]

### Run folders (KT-1990)

The run view of a workflow makes an Artifact from the HTML an execution of a
step wrote, the main execution or a shadow (see
[step shadows](../guides/shadow-runs.md#see-the-renders-side-by-side-kt-1990)).
Kronn reads the stored output and copies its last complete HTML block; the
execution never calls a tool for it. `step_execution_artifacts` (migration 302)
links the Artifact (`page_id`, its key) to the run, the step result index and
the execution (`shadow_id`, `''` for the main one), unique per execution, with
the execution's label and model as they were.
[src: file: backend/src/db/sql/302_step_execution_artifacts.sql:12-24#step_execution_artifacts]

| Route | What it does |
|---|---|
| `POST /api/workflows/{id}/runs/{run_id}/step-artifacts` | `{result_index, shadow_id}`: the execution's Artifact, made once (`created: false` when it already had one) |
| `POST /api/workflows/{id}/runs/{run_id}/step-artifacts/mosaic` | `{result_index}`: the Artifacts of every execution with a render, made where missing, main first then the shadows in start order; refused under two |
| `GET /api/step-artifacts` | the run folders of the library |
| `DELETE /api/workflow-runs/{run_id}/step-artifacts` | « Delete the folder »: the run's Artifacts; the run stays |
| `GET /api/workflows/{id}/step-artifacts/count?run_id=` | how many Artifacts deleting one run, or every run, takes |

The writing routes are human only: they are not bridge-token routes and refuse
a caller marked as an agent. The comparison (`…/step-shadows`) carries, per
execution, its HTML state (`html`: `none`, `complete`, `cut_unclosed_fence`,
`cut_no_closing_tag`, `cut_output`) and the id of its Artifact.
[src: file: backend/src/api/step_artifacts.rs#ensure]
[src: file: backend/src/db/step_artifacts.rs#list_folders]

**The library** shows one folder per run, `<workflow> · run #N` (run #1 is the
workflow's oldest run, as the batch folders count; two runs that started at
the same instant are told apart by their id), between Recent and
Projects; the Artifacts of a folder are labelled by execution and model and are
left out of Recent and the project tree (selection mode lists them with the
others). The header has the batch-folder interaction of the Discussions
sidebar: the chevron opens it (it opens by itself while it holds the Artifact
shown, and while the library search holds a query, as the project groups do),
its « … » menu offers **Open in mosaic** and **Delete the folder**. Its
count is the rows it lists (search applied, archived Artifacts left out).
[src: file: frontend/src/lib/stepArtifacts.ts#visibleRunFolders]
[src: file: frontend/src/pages/PagesPage.tsx:1180-1206#runSections@use]

**Lifetime.** Deleting one Artifact drops its link (foreign key `ON DELETE
CASCADE`), and the run view offers the button again. Deleting a run, all the
runs of a workflow or the workflow deletes their Artifacts in the same
transaction as the runs; the confirmations count them apart from the run's
working files. `DELETE /api/workflows/{id}/runs/{run_id}` deletes only a run of
workflow `id`: a run of another workflow, or an unknown one, answers `Run not
found` and nothing is deleted.
[src: file: backend/src/api/workflows.rs#delete_run]
A link names its run in `run_retention::REFERENCING_COLUMNS`, so retention
never trims nor deletes such a run.
[src: file: backend/src/db/step_artifacts.rs#delete]
[src: file: backend/src/db/run_retention.rs:58#step_execution_artifacts]

## Domain model

```text
Page
├── immutable HTML revisions
├── named datasets
│   ├── snapshot     (replace)
│   ├── time_series  (append observations)
│   └── collection   (upsert by a stable key)
└── publication ledger (workflow/run provenance)
```

The HTML revision and data revision are independent. A cron run normally
changes data only. Editing the presentation creates an immutable HTML revision
and never rewrites the historical document used by a prior publication. The
Artifact editor exposes that revision list, an HTML-highlighted line-numbered
editor, and a code/preview comparison against any earlier revision. Preview
renders the selected revision and the current draft side by side on wide screens
using the same static isolated HTML policy as Project Code; it has no Artifact
action bridge. An explicit restore-to-draft action remains separate from the
comparison. Restoring does not mutate history: saving the restored draft creates
another immutable revision. `[src: file: frontend/src/components/HtmlCodeEditor.tsx#HtmlRevisionDiff]`

### Files of an Artifact

An Artifact is `index.html` alone, or `index.html` with files: styles, scripts,
data, pictures, fonts, sounds, videos, 3D models. A revision holds a list of
paths; the bytes live once in the store of the library, under their SHA-256, so
a revision that changes one style adds one file. A page keeps its own copy: a
picture deleted from the library stays in the pages that name it.
[src: file: backend/src/db/sql/357_page_files.sql:3-10]
[src: file: backend/src/db/page_files.rs#carry]

- **Write**: `PUT /api/pages/{id}/html` takes `files`: `content`, `replace`
  (exact text, once), `asset_id`, `base64` or `delete: true`, and `base_revision_id` so that two
  authors never overwrite each other. The agents' `page_update_html` is the
  same; the MCP bridge adds `from_path`, a file of the working folder.
- **Read**: `page_get({path})` gives one text file. A person sees the differing
  files of two revisions, and restoring one brings its files back.
- **Limits**: 1,000 files; the size of a file and of all of them are set in
  Settings › System › Disk.
- **Bundles**: format 3 carries each file as `{path, base64}`, checked and stored as a
  save would; so do the Artifacts kept in a repository. A page without files is still written in the older format.

The frame has no network, so the host reads each file and hands over its bytes:

- styles and classic scripts are placed where they are named, in order, `defer`
  at the end; `url()` and `@import` are relative to the style that holds them.
  What styles embed is limited to 8 MiB for a page;
- pictures arrive when they come near the screen;
- `kronn.files.get(path)` answers `{url, blob}`, or `not_found` or `unreadable`. The path starts at the root of the page; `kronn-asset:<id>` names
  a file of the library. `fetch('data/level.json')`, `new Image().src` and
  `createImageBitmap` work too; any other address stays refused.
[src: file: frontend/src/lib/live-page-files.ts#assemblePage]
[src: file: frontend/src/lib/live-page-files-runtime.ts#pageFilesRuntime]

Not covered: modules that import one another, a `<script src>` added while the
page runs, and `url(path)` in a style set by a script (use `kronn.files.get`). The
`load` event does not wait for the pictures.

A PDF or DOCX is refused while a declared file cannot be read, and names a file
the page never had.

**Video and sound** play only when the revision says so (`media: true`): the
frame's policy then adds `media-src data: blob:` and nothing else. The Artifact
header shows it. Asking to keep `media` out of a later revision closes it again.
[src: file: frontend/src/lib/live-page-sandbox.ts#livePageCsp]

**An old single-file Artifact** is split from its « … » menu, or by an agent with
`page_update_html({split})`: first a preview, then a new revision, refused if the
page changed in between (or its data, when it moves). Styles and
scripts of 4 KiB or more, and pictures in base64, become files; the same content
is one file. What a script carries in base64 stays there and is counted: only its
author can make it call `kronn.files.get`. The files its datasets hold as `data:` go to
the library only when asked, because data has no revision to come back to.
[src: file: backend/src/core/page_split.rs#split]
[src: file: backend/src/db/page_split.rs#split_page]

### One interface, in Kronn and outside (KT-2523)

`window.kronn` is the one interface of a page with Kronn. Its contract, with every
result and every code, is `core.d.ts`. An operation never throws: it resolves to
`{ok: true, value}` or `{ok: false, error: {code, message}}`.
[src: file: backend/src/core/page_runtime/core.d.ts:1-146]

| | |
|---|---|
| `available`, `version` | `false` outside Kronn; the version of the contract |
| `data.current`, `data.get(name)` | what the workflows publish |
| `data.refresh(name)` | runs the workflow that fills it |
| `runs.current`, `runs.list()` | the unfinished runs, for a page that declares `kronn-runs` |
| `gates.decide(runId, decision, comment)` | a person confirms it in Kronn, or did once for all |
| `prefs`, `links.open(url)`, `files.get(path)` | see the sections below |
| `save.get()`, `save.set(value, {ifVersion})`, `save.clear()` | the shared save |
| `on('data' \| 'runs' \| 'theme', fn)` | what is known now, then each change; returns the function that stops it |

The names of before (`KronnPageData`, `KronnRuns`, `KronnDecideGate`, `KronnPagePref`,
`kronn.file`, `kronn.state`, the `kronn:page-*` events) keep working as they did.
[src: file: frontend/src/lib/live-page-api-runtime.ts#pageApiRuntime]

**A gesture asks for one thing.** `data.refresh` and `gates.decide` need a click, a key
or a touch the browser vouches for, and use it up. The host checks the activation again
on its side, and the server checks the rights: a forged message changes nothing.

**`data.refresh(name)`** looks for the one enabled workflow whose steps publish this
dataset. None, or several, is a refusal, and so is a workflow that needs values nobody
gave. When the person already approved it, or a button of this page that runs this workflow, it
starts; otherwise Kronn's own card names the workflow and waits. What the card showed is checked
again when it is confirmed. Only a person's browser can ask.
[src: file: backend/src/api/page_refresh.rs#refresh]
[src: file: frontend/src/hooks/useLivePageRefresh.ts#useLivePageRefresh]

**Outside Kronn**, an export brings `page/js/kronn/core.js`, loaded before anything of the
page: the same object, where `available` is `false` and every operation answers
`kronn_unavailable`. It writes one console warning, disables the buttons of Kronn, and
reaches no address. The files of the library a page shows go to
`page/assets/shared/<hash>-<name>`, and its HTML, styles and scripts name them there.
The manifest keeps what was added, and the import takes it away: the page comes back as it
was, and its files join the library of the project, unless the same content is already
there. Kronn finds no name a script puts together, and changes no data: the README of
the export lists the files that only show in Kronn.
`js/kronn/` is never stored in a page, and Kronn always uses its own runtime. An import
says when the one it holds is different.
[src: file: backend/src/core/page_outside.rs#leave]
[src: file: backend/src/core/page_outside.rs#come_back]
[src: file: backend/src/db/shared_files.rs#arrive]

### HTML weight

Kronn sets no size limit on an Artifact's HTML: an Artifact that embeds its own assets as
data URIs may weigh what its author wants. Only a 24 MiB safety guard stops a
runaway writer; create, update and import share it. Every path an Artifact travels
holds an Artifact at the guard with its datasets: the 64 MiB body limit of
`POST /api/pages` and `PUT /api/pages/{id}/html`, the 64 MiB artifact bundle
(its import routes accept 160 MiB, the bundle being escaped twice), and the
64 MiB bridge buffer of Kronn-launched agents. Two paths stay lower on
purpose. The MCP bridge reads one JSON-RPC request of at most 8 MiB
(KT-1139), so an MCP agent writes an Artifact of up to about 8 MiB of HTML in one
`page_create` or `page_update_html` call (less once quotes and newlines are
escaped); a heavier Artifact comes through the UI, an import or the native tools
of HTTP agents. The rendered export (PDF, DOCX) reads at most 16 Mi
characters of rendered HTML. Above 4 MiB the HTML editor and the revision
diff show plain text, without syntax highlighting.
`[src: file: backend/src/api/live_pages.rs:18-27]`
The weight is graded instead. `LivePage.html_size_bytes` carries the current
revision's UTF-8 size. Above 1 MiB the Artifact is heavy (orange), above 4 MiB very
heavy (red). The Artifact header shows the size with that grade, the list badges
heavy Artifacts, and a write above 1 MiB still succeeds with an `ApiResponse.notice`
that the MCP and the native Artifact tools of HTTP agents relay as `kronn_notice`.
`[src: file: frontend/src/lib/live-page-weight.ts:1-13]`
Every revision keeps its full HTML and none is pruned, so a heavy Artifact saved
often grows the database by its size on each save. The revision list
(`GET /api/pages/{id}/revisions`) carries sizes, not HTML; the editor loads the
one revision it compares from `GET /api/pages/{id}/revisions/{revision_id}`.

The datasets an Artifact receives are graded the same way (KT-1525), whoever
publishes them (a workflow's PublishPageData step, an agent, the UI): the sum of
`LivePageDatasetView.data_size_bytes` is flagged in the Artifact header, and each
dataset in the sync panel, above 256 KiB (heavy) and 1 MiB (very heavy), with
the fix (select fields, limit or paginate in the publishing workflow). The
workflow side is graded per step: see « Heavy step outputs » in
`docs/operations/workflow-heavy-outputs.md`.
`[src: file: frontend/src/lib/live-page-weight.ts:15-26]`

A single dataset write is capped at 8 MiB of serialized JSON (#893), on every
path: `initial` values (`page_create`, `page_add_dataset`, artifact import),
each time-series point an artifact import brings (one point, one write),
and each PublishPageData write (a collection upsert is checked on its merged
result). Override with `KRONN_PAGE_DATASET_MAX_BYTES` (bytes). The refusal names
the dataset, the size and the limit. Every page load ships the whole dataset,
so heavy media (audio, images, base64) belongs in the library: store
`kronn-asset:<id>` and give it as the `src`. A write that carries more than 1 MiB of
files in base64 is accepted with a notice that says so. Values stored
before the limit are neither changed nor rejected on read, but a collection
already over it refuses every later upsert, even of one small item, since the
merged result is what is checked: its PublishPageData step fails until a Replace
or a Clear brings the dataset back under the limit.
`[src: file: backend/src/db/live_pages.rs#max_dataset_write_bytes]`

JSON is the dataset payload format. Snapshot and collection values are stored
as one JSON value. Time-series observations are stored as individual rows so a
new point does not rewrite the full history.

### Dataset lifecycle (KT-1104)

A dataset can be emptied, re-limited and deleted after creation:

- **Clear.** `clear` is a publish write valid for every kind and needs no
  `value`. It deletes every time-series point, sets a snapshot to `null` and a
  collection to `[]` so an Artifact iterating it keeps working. It is recorded in
  the publication ledger like any write, from the API or a `PublishPageData`
  step. Only `clear` may omit `value` (API) or `value_from` (step); the other
  operations still require them, an explicit `null` value included.
  `[src: file: backend/src/db/live_pages.rs:1142-1165#Clear]`
- **Limits.** `PATCH /api/pages/{id}/datasets/{name}` with `max_points` and/or
  `max_age_days` (`null` lifts the age limit) prunes the points beyond the new
  limits in the same transaction, then moves the Artifact to a new data revision
  when anything was removed. `[src: file: backend/src/db/live_page_datasets.rs#update_live_page_dataset_limits]`
- **Delete.** `DELETE /api/pages/{id}/datasets/{name}` removes the dataset and
  its points. It is refused (`conflict`) with the list of references while a
  saved workflow's `PublishPageData` step writes it (target matched by id, live
  slug or retired slug), the current HTML names it as a whole word, or an Artifact
  button binds to it (`<page.dataset.NAME...>`). `?force=true` deletes anyway
  and returns the references it went past. The check and the deletion share
  one transaction: a publication lands before (and is deleted) or after (and
  fails with "Unknown dataset"). A workflow page target written as a runtime
  template cannot be matched. `[src: file: backend/src/db/live_page_datasets.rs#targets_page]`
  `[src: file: backend/src/db/live_page_datasets.rs#delete_live_page_dataset]`
- **Usage.** `GET /api/pages/{id}/dataset-usage` returns, per dataset, its
  writers, whether the HTML names it, and its bound buttons; the data panel
  shows it next to each dataset's size and last write, with Empty, Delete and
  (time series) limit controls behind confirmations.
  `[src: file: backend/src/db/live_page_datasets.rs#list_live_page_dataset_usage]`
  `[src: file: frontend/src/components/LivePageDatasetControls.tsx#LivePageDatasetControls]`

Who may do what: a human may do all four. A bridge token (MCP
`page_delete_dataset`) may delete only a dataset nothing references, within its
Artifact write scope, and never with `force` (the handler refuses it). Limits,
usage and publishing (hence `clear`) are absent from `BRIDGE_ROUTES`, so a
token never reaches them; the limits and usage handlers also refuse a bridge
caller.
None of these touch what a trusted button's approval fingerprint covers (the
block and the workflow definition), so approvals stay valid; deleting a dataset
a button binds needs `force`, after which that button fails at launch.
`[src: file: backend/src/api/live_pages.rs#delete_dataset]`
`[src: file: backend/src/api/live_pages.rs#update_dataset]`
`[src: file: backend/scripts/disc-introspection-mcp.py#call_page_delete_dataset]`

CSV export normalizes that retained JSON into tabular rows: top-level arrays
become rows, a single array inside an object envelope is expanded while scalar
metadata is repeated, parallel nested arrays are zipped by index, and matrix
arrays receive stable `column_N` headers. Time-series exports apply the same
normalization per observation and retain `observed_at` plus
`workflow_run_id`. `[src: file: frontend/src/lib/live-page-csv.ts#ExportCell]` The
export uses a semicolon for French and Spanish UI locales so spreadsheet tools
configured with those regional separators open columns directly; other locales
keep the standard comma. `[src: file: frontend/src/pages/PagesPage.tsx#exportDatasetCsv]`

## Theme and refresh behavior

The sandbox receives Kronn's `data-theme` before the Artifact markup is parsed.
Subsequent theme changes arrive through `kronn:page-theme` messages, so they
do not reload the iframe. Artifacts can style explicit `light` and `dark` values
on their root element. A `prefers-color-scheme` fallback should exclude an
explicit light value, for example with `:root:not([data-theme="light"])`.
Custom theme names can use the Artifact's own fallback rules.
`[src: file: frontend/src/lib/live-page-sandbox.ts#postLivePageTheme]`

A publish that changes an Artifact (API `POST /api/pages/{id}/publish` or a
`PublishPageData` step) broadcasts the local WebSocket event
`live_page_data_changed { page_id, data_revision }`. The Artifacts view and the
standalone tab catch up at once and post `kronn:page-data` to the open frame
without rebuilding it; their 30 s poll stays as a fallback. A publication that
changes nothing broadcasts nothing.
`[src: file: backend/src/api/live_pages.rs#announce_page_data_changed]`
`[src: file: frontend/src/hooks/useLivePageDataPush.ts#useLivePageDataPush]`

### Live workflow runs

An Artifact that shows workflow activity (what runs, which step, which Gate
waits for someone) declares it in its markup:

```html
<meta name="kronn-runs">
```

The host then reads `GET /api/workflows/active-runs` once and keeps the
unfinished runs of the Artifact's project (every project for an Artifact that
has none). Each `workflow_run_updated` WebSocket frame updates that list at
once; a frame from a workflow not seen yet triggers one more read, coalesced
over 300 ms, to learn its name and project. A WebSocket reconnection reads the
list again, so a Gate reached while offline is not lost.

The frame receives `kronn:page-runs` with `runs` (the unfinished runs, at most
200) and `changed` (the run that just moved, still present when it has just
finished; `null` for a full read). The bridge exposes the list as
`window.KronnRuns` and dispatches a `kronn:page-runs` CustomEvent with
`{ runs, changed }`. A run carries `run_id`, `workflow_id`, `workflow_name`,
`status`, `started_at`, `step_index`, `total_steps`, `current_step`,
`awaits_decision` (status `WaitingApproval`) and `link`, the run's address in
Kronn: `window.open(run.link)` opens it.

An Artifact that also decides Gates says so with a second token:

```html
<meta name="kronn-runs" content="decide">
```

It then calls `window.KronnDecideGate(runId, decision, comment)`, with
`decision` one of `approve`, `request_changes` (comment required) or `reject`,
from a click handler: the bridge and the host both require a live user
activation, like links. The request goes through the private port as
`kronn:page-gate`; the host accepts it only for a run of the Artifact's list
that waits for a decision. `content="decide"` is written by the Artifact's
author, so the click only asks. Unless the person approved that very answer
before (see « Approvals given on a card »), Kronn draws its own confirmation card,
naming the workflow, the Gate's step, the decision and the comment, and only
that card's button decides; it ignores clicks for 500 ms after the card opens,
so the second click of a double-click on the Page never confirms. One Gate per gesture: a second request while a
card is open is refused, Cancel answers the Page with a refusal, and a run
that has left that Gate when the card is confirmed is refused too. On
confirmation the host calls
`POST /api/pages/{id}/gate-decisions` with `gate_step` set to the step
the Artifact showed, and what the card said (`confirmed`), so a decision never
lands on a later Gate, nor on a second pass of the same one. A waiting run
read from `active-runs` takes that step from the list's `waiting_step`, on a
first read as on a reconnection; a waiting run with no named step is refused
rather than decided unpinned. The returned
Promise resolves with `{ ok, run_id, status, error }` once the host answers
with `kronn:page-gate-result`. Without `content="decide"`, every request is
refused.

An Artifact without the tag costs no request and learns nothing about the
project's workflows. Datasets stay the place for history and aggregates; the
run list only says what is happening now.
`[src: file: frontend/src/hooks/useLivePageRuns.ts#useLivePageRuns]`

### What a read sends (KT-2073)

`GET /api/pages/{id}`, its `/data` and `/revisions/{revision_id}` go through
`page_reads`:

- **Nothing new, nothing sent.** The answer carries a weak `ETag`, a digest of
  the whole answer: a rename or a data point changes it without a new HTML
  revision. A matching `If-None-Match` gets a 304. `Cache-Control: private,
  no-cache` makes the browser ask before each use, so it never shows an old
  Artifact. `fetch` sends the validator by itself; the UI has no code for it.
  The access check comes before: a revoked reader is refused, even with a valid
  `ETag`. The copy the browser stored earlier stays on that reader's disk.
- **Compression starts at 1 KB** for remote readers that request it.
  Direct local reads skip compression. When the operator declares a TLS
  proxy, a loopback connection can carry a remote request, so the server
  also honors compression on that connection. Changing the declaration
  takes effect without restarting the server.
- **A refusal is neither kept (`no-store`) nor compressed.** Only routes whose successful
  answer never repeats the request may use `page_reads`: the compressed size of
  an answer that echoes its input can reveal a secret placed next to it.

The database read is the same: this saves the transfer, not the query. Reopening
a 16 MB Artifact in Chromium (25/12/2026) sends 0 bytes instead of 16 MB: 0.4 s
instead of 3.0 s at 50 Mb/s, and no real change on the same machine.
`[src: file: backend/src/api/page_transfer.rs#page_reads]`
`[src: file: backend/src/api/page_transfer.rs#plain_on_this_machine]`

### Incremental read (KT-1819)

An open view does not re-read the whole Artifact on each event or poll. It keeps
its last snapshot and asks
`GET /api/pages/{id}/data?since=<data_revision>&revision=<HTML revision id>`
for what it misses. The answer is a `LivePageDataDelta`: `page` (the Artifact row,
no HTML, no dataset), `datasets` (only the datasets changed since `since`,
each one whole: a time series comes with all its retained points) and `full`
(`null`, or the complete Artifact as `GET /api/pages/{id}` returns it).
`[src: file: backend/src/models/live_pages.rs#LivePageDataDelta]`
`[src: file: backend/src/api/live_pages.rs#data]`

The changed datasets are the union of `changed_datasets_json` over the
publication-ledger rows after `since`. With `since` equal to the current
revision the answer carries no dataset value: that is what the 30 s poll
costs. The route answers with the **full state** in `full`, and an empty
`datasets`, whenever the ledger cannot account for every revision in between:

- `since` is absent, is not a non-negative integer, or is ahead of the Artifact;
- a revision after `since` has no ledger row. Only a publication that changes
  data writes one, so this covers a dataset added, a dataset deleted, points
  pruned by new retention limits, and a ledger row that is gone;
- a ledger row names a dataset the Artifact no longer has;
- `revision` is given and is not the Artifact's current HTML revision (the HTML
  was updated). A caller that holds no HTML omits `revision`.

`[src: file: backend/src/db/live_pages.rs#read_live_page_data]`
`[src: file: backend/src/db/live_pages.rs#datasets_changed_since]`

Adding a dataset therefore moves the Artifact to a new data revision and tells
open views, like deleting one; declaring an existing dataset again changes
nothing and tells nobody. A repository re-import of a stored
Artifact always moves the revision, even when the file declares no dataset, so a reader that sends no `revision` still gets the full state.
`[src: file: backend/src/db/live_pages.rs#add_live_page_dataset]`
`[src: file: backend/src/api/live_pages.rs#add_dataset]`
`[src: file: backend/src/db/live_page_datasets.rs#declare_datasets]`

Two things can be up to one full read late in an open view, because neither
moves the data revision nor reaches the delta: the dataset limits (new limits
that prune no point change no Artifact data) and `slug_aliases` (a renamed Artifact
keeps its `slug` in `page`, the alias list is not part of it). Both are
correct again at the next full read: opening the Artifact, an explicit action in
the Artifacts view, or any fallback above.

The host merges the changed datasets into its snapshot, replaces the snapshot
when `full` is present, and reads the whole Artifact again when the delta cannot
be placed (another Artifact id, another HTML revision, a dataset it does not
hold). It then posts the same complete `kronn:page-data` snapshot as before,
so Artifact HTML needs no change. Opening an Artifact, and every explicit action in the
Artifacts view, still reads the whole Artifact.
`[src: file: frontend/src/lib/live-page-refresh.ts#mergeLivePageData]`
`[src: file: frontend/src/lib/live-page-refresh.ts#refreshLivePageDetail]`

Reads of one view can overlap (an event during the 30 s poll, a full read
while a delta is in flight, a burst of publications). Each read takes a ticket
when it starts, and its answer is applied unless the answer of a read started
after it was applied first. A read that fails applies nothing, so it never
costs the view the answer of an older read, and during a burst every answer
that arrives in order is shown. The error of the first read is shown only
while no later read has brought the Artifact.
`[src: file: frontend/src/lib/live-page-refresh.ts#createRequestSequence]`

Two reads can also be served out of order, so the ticket rule alone could put
older data over newer. The exact rule for an answer that may replace the Artifact
shown: it is for another Artifact, or for another HTML revision, or its data
revision is at least the one shown, or the server itself went back. The last
case is a full answer from the data route whose data revision is below the
`since` the read sent (a restored database): it is shown although it is
lower. Any other answer with a lower data revision for the same Artifact and the
same HTML is not shown; a whole-Page read (`GET /api/pages/{id}`) carries no
`since`, so a lower one is left to the next incremental read.
`[src: file: frontend/src/lib/live-page-refresh.ts#refreshLivePageDetail]`
`[src: file: frontend/src/lib/live-page-refresh.ts#replacesShown]`

A read of another Artifact drops every read in flight, and so does a view that no
longer shows any Artifact. In the Artifacts view a publication is followed only once
the Artifact is shown, and a reload asked for an Artifact the user has since left is
not made: the first load of the selected Artifact brings it with its panels.
Whenever the Artifact shown changes, the title and HTML editors close.
`[src: file: frontend/src/pages/PagesPage.tsx:473-498#loadDetail@use]`

The HTML draft is taken from the Artifact when the editor opens and only the user
changes it while the editor is open: a reload or a publication updates the
Artifact under it, never the draft.

What is guaranteed about a save: `PUT /api/pages/{id}/html` accepts an
optional `base_revision_id`. When it is given and is not the Artifact's current
HTML revision, the save is refused with HTTP 409 (`error_code: "conflict"`;
the answer carries the current revision in `current_revision_id`, `null` for
an Artifact left without one) and nothing is written; the check and
the write share one transaction, so two saves from the same base cannot both
succeed. The Artifacts editor always sends the revision its draft started from,
so it never overwrites HTML saved meanwhile by an agent, a workflow import or
another tab, whether or not this view heard of it (an HTML save announces
nothing). On a refusal the editor keeps the draft and reads the Artifact's detail
alone, so a panel that fails to load cannot hold it back. Its two choices,
taking the new HTML (the typed text is discarded) or saving over it, stay
disabled until that read has landed; when it fails the notice says so and
offers to read again. Saving over it sends the revision the server named as
base, so a further revision is refused again. A caller that sends no base (the `page_update_html` tool,
the HTTP-agent tools, a repository import) is never refused: the last save
wins, as before.
`[src: file: backend/src/db/live_pages.rs#update_live_page_html_from]`
`[src: file: backend/src/api/live_pages.rs#update_html_route]`
`[src: file: frontend/src/pages/PagesPage.tsx#toggleHtmlEditor]`
`[src: file: frontend/src/pages/PagesPage.tsx:750-778#persistHtml@use]`
`[src: file: frontend/src/pages/PagesPage.tsx#readConflictingHtml]`

## Dressing the action card (`kronn-action-skin`)

The card a click opens is drawn by the host, outside the sandbox, and its
Launch button is a trust boundary. A Page may therefore dress that card but
never write into it: it declares **tokens**, validated one by one, and Kronn
paints them. Discussion cards never read a skin.

```html
<script type="application/json" kronn-action-skin>
{ "surface": "#1a1330", "text": "#f3ecff", "accent": "#ffcc33", "accent-text": "#1a1330",
  "radius": 0, "border-width": 3, "font": "pixel",
  "light": { "surface": "#fff7e0", "text": "#1a1330" } }
</script>
```

- **Contract.** One block, `type="application/json"` plus the bare attribute
  `kronn-action-skin`, at most 4 KiB; the first one wins. The HTML is parsed,
  never executed. Top-level tokens apply to both themes; `light` / `dark`
  objects override them for that theme, picked from the host's `data-theme`
  and followed live (`dark`, `arcade`, `gotham`, `matrix` are dark).
  `[src: file: frontend/src/lib/live-page-action-skin.ts#extractActionSkin]`
  `[src: file: frontend/src/components/LivePageActionOverlay.tsx:44]`
- **Allow-list.** Colours `surface`, `surface-alt`, `text`, `text-muted`,
  `accent`, `accent-text`, `border`, `field-bg`, `field-text`; `radius`
  (0 to 16 px); `border-width` (0 to 4 px); `font` in `system`, `mono`,
  `pixel` (fixed local stacks, nothing is loaded). Colours are `#rgb`,
  `#rgba`, `#rrggbb`, `#rrggbbaa` or numeric `rgb()` / `rgba()`. Anything
  else (names, `var()`, `url()`, `;`, `}`, unknown keys) is ignored for that
  token only. Kronn re-emits normalised values, never the Page's string.
  `[src: file: frontend/src/lib/live-page-action-skin.ts#ACTION_SKIN_COLOR_TOKENS]`
  `[src: file: frontend/src/lib/live-page-action-skin.ts#parseSkinColor]`
- **Fallbacks (WCAG 4.5:1).** `surface`, `surface-alt` and `text` stand or
  fall together (text must read on both; `text` and `surface` are both
  required); `text-muted` is dropped alone and reuses `text`;
  `accent` / `accent-text` and `field-bg` / `field-text` are pairs. A failed
  group returns to Kronn's values. Surfaces, accent and field background must
  be opaque. Without `surface-alt`, the expandable details block takes
  `surface`, so the Page's text never lands on a Kronn background. The accent
  colours the card's icon and links only if it reads on both surfaces. Each theme
  is checked on its own.
  `[src: file: frontend/src/lib/live-page-action-skin.ts#resolveActionSkin]`
- **Never skinned.** Labels and every text (Kronn i18n), the project, state
  and values, the state chip and diagnostics (own opaque background), the run
  card, and the Launch button's presence and position. The stylesheet only
  reads `--kac-*` with fallbacks on the plain card, and every rule is scoped
  under the Page wrapper.
  `[src: file: frontend/src/components/LivePageActionSkin.css:11-18]`
  `[src: file: frontend/src/components/LivePageActionCard.tsx:50]`

## « Ma Todo », the default board (KT-1030)

Kronn installs one board Artifact and six workflows at boot, once
(`core::default_todo::install_on_boot`, from both the standalone and the
desktop mains). The install goes through the Artifact import machinery
(fresh copies, ids remapped) and is recorded in `default_contents`
(migration 240). Rules:

- **Once.** A `default_contents` row means "handled"; a restart, an upgrade or
  a deleted board never installs it again. `GET /api/defaults/todo` reports
  `installed`, `removed`, `kept_existing` or `not_installed`;
  `POST /api/defaults/todo/install` (human only, absent from the bridge-token
  list) installs a fresh copy, refused while Kronn's board page exists. The
  Artifacts sidebar offers it when the board is absent.
- **Upgraded only when untouched (KT-2344).** The row records the board
  revision Kronn last wrote (`page_revision_id`; a row from before it falls
  back to the page's first revision). When a newer Kronn ships a different
  board, boot writes it as the page's next revision if the page still stands
  at the recorded one, and records it in the same transaction. A board the
  person edited is left as it is: the status says `update_available` with
  `update_version`, a short hash of the shipped board. The sidebar then offers
  « Appliquer la nouvelle version » (confirmed; the install route writes it as
  a revision, the person's version stays in the page history) or « Garder la
  mienne », which hides the notice until a board with another `update_version`
  ships (a synced UI preference).
- **An own todo is never touched.** An Artifact titled « Ma Todo » / « My Todo » /
  « Mi Todo » / « 我的待办 » or slugged `ma-todo`, `my-todo`, `mi-todo`, `todo`
  makes boot record `kept_existing` and create nothing; the sidebar proposes
  to install Kronn's board next to it.
- **Portable.** Every workflow is `TaskBoard` + `PublishPageData`: no Exec, no
  HTTP, no URL or id in the shipped text. A task's discussion link is the
  instance-relative `#discussion-<id>`.
- **Enabled, not trusted.** The workflows arrive enabled (first-party,
  agentless, needed for the board to work without configuration); no trust is
  approved. The page asks the human to approve `todo-move` once in its details
  (KT-1029) to drop without a card; `todo-toggle` is eligible too, `todo-add`
  and `todo-edit` take typed values and keep their card.
- **No polling.** No workflow has a schedule: every action publishes the board
  it changed, which reaches open views through `live_page_data_changed`.
  `todo-refresh` is a manual button for changes made elsewhere.
- **Drag and drop.** The drop moves the card at once and clicks the move CTA
  inside the gesture. The Artifact watches that CTA's `data-kronn-action-state`:
  a failed launch puts the card back with the reason, a published board
  confirms it, a refused trusted launch leaves the card proposed with
  « Confirm / Cancel » while Kronn's card is open. States marked before the
  launch (an older identical move) are ignored by launch id.
- **First-view notice.** One dismissible notice says the page shows Kronn's
  Tasks tagged `todo` (tag one in Planning, or « + Add »), runs on Kronn's
  Workflows and can be edited (by hand or by an agent), with the trust hint
  (KT-2330). Planning's tag field says the same. Closing it is display-only and remembered by the host (see
  Artifact preferences below).
- **Editing never cuts.** Rows carry the whole description (the card derives
  its one-line preview), and `edit` writes only the fields that differ from
  the stored task, compared trimmed, so an untouched description keeps its
  exact bytes. A description over 20 000 characters is refused, never cut.
- **Cards.** Title, priority badge (not for `normal`), relative update date,
  linked-discussion link, first-line description preview, tag chips (the
  task's tags minus the board tag), actions. An empty column says so.
- **Search.** A display-only filter over title, description, reference and
  tags, case- and accent-insensitive; each column shows `matches of total`;
  `/` focuses it, × or Escape clears it, a tag chip fills it.
- **Details.** A chevron expands a card's description rendered as Markdown
  (headings, lists, emphasis, code, http(s) links only). The text is escaped
  before any tag is built; opening it launches nothing.

### Shared Artifact save (KT-2177)

Each Artifact has one save shared by everyone who opens it. A revision can read
the previous revision's save. Include a version in the value so the page can
recognise old data. When two browsers save, the last write wins, unless they name the
save they read (`ifVersion`). Keep secrets out
of this shared value.
[src: user: 2027-01-01: one shared save per Artifact]
[src: file: backend/src/db/sql/361_page_state.sql:1-6]

```js
const saved = await kronn.save.get()
if (!saved.ok) return showError(saved.error.message)
const progress = saved.value ?? { version: 1, step: 0 }
// After a change, wait for the host to commit before leaving.
const next = { ...progress, step: progress.step + 1 }
const done = await kronn.save.set(next, { ifVersion: saved.version })
if (!done.ok && done.error.code === 'conflict') { /* somebody saved meanwhile: read again */ }
// Only when the reader chooses to start over.
await kronn.save.clear()
```

A missing save has the value `null`. If reading is refused, offer a retry and leave the
saved value alone. `version` names the save that is there, and changes at each write
and each clear: a write with `ifVersion` is refused with `conflict` when another came
before it. Such a write goes alone, in its turn. A property worth `undefined` is left
out; elsewhere the refusal names its place (`tile.sites[0].who`).
[src: file: backend/src/db/page_state.rs:46-85] A save accepts 1 MB of UTF-8 JSON unless a person
set another limit (1 to 32 MB) in Settings › System › Disk. A lower limit refuses
the next save and keeps the one already there. Invalid values
and oversized saves are refused with `invalid_json` and `too_large`, read and storage
failures with `unreadable` or `unavailable`. In a burst, the host commits
the latest value and acknowledges the waiting saves together. Clearing cancels
pending writes with `cleared` and follows any write already sent to the server.
One request per Artifact runs at a time and at most two values wait behind it,
the second only after a read. The
server holds two requests in memory at once, and refuses a save that would leave less
than the free disk space set in Settings; reading and clearing stay possible.
[src: file: frontend/src/lib/live-page-state-runtime.ts#pageStateRuntime]
[src: file: frontend/src/lib/live-page-state.ts#enqueue]

The host binds the request to the frame, its document channel, the Artifact id
and the project it opened. Each reply travels on its own message port.
`POST /api/pages/{id}/state` validates the JSON on save and checks the current
project within the database transaction. A save leaves the HTML and datasets
unchanged. Deleting the Artifact also removes its save.
[src: file: frontend/src/lib/live-page-state.ts#servePageState]

### Revisions kept (KT-2772)

Every change makes a revision, and all are kept until a person chooses a limit:
`server.page_revisions_kept` for every Artifact (`0` keeps them all), or
`live_pages.revisions_kept` for one (`NULL` follows the setting). A limit applies
when it is set, after each save and in the daily maintenance. Older revisions can
also be removed once, without a limit: the request names the first revision kept.
Every request that removes carries `removable.seen`, which names the very
revisions the person was shown: when others would go, it is refused
(`revisions_changed`) and nothing is removed.
The current revision stays, and so does one an action or a launch refers to.
A file leaves the disk when neither a revision nor the library holds it.
An agent reads the count and the weight with `page_get`; only a person changes a limit or
removes revisions.
[src: file: backend/src/db/page_history.rs#remove_before]
[src: file: backend/src/api/page_history.rs#keep_on_page]
[src: file: backend/src/db/page_history.rs#set_limit]

### Artifact preferences

The opaque sandbox (`allow-scripts`, no `allow-same-origin`) has no storage.
The bridge exposes `window.KronnPagePref(key, value)`: after a live click it
posts `kronn:page-pref { page_id, key, value }` on the private port. The host
relay (`createLivePageOpenLinkRelay`, option `pageId`) accepts it only for an
allow-listed key (`LIVE_PAGE_PREF_KEYS`, today `notice-dismissed`), a boolean
value and the Artifact the frame shows; it stores it in the host's `localStorage`
(`kronn:page-pref:<page id>:<key>`, errors swallowed) and never acts on it.
`runtimeData` hands the stored flags back as `KronnPageData.prefs`.
`[src: file: frontend/src/lib/live-page-sandbox.ts:715-718#KronnPagePref]`
`[src: file: frontend/src/lib/live-page-sandbox.ts#LIVE_PAGE_PREF_KEYS]`

`TaskBoard` (zero tokens) reads or changes the planning tasks carrying the
board tag; it refuses any task without it. The order of open cards lives in
`task_board_orders` per tag, because the planning `rank` is renumbered across
a priority band. Its `data.rows` ends with one `__col_<column>__` marker per
column, which the Artifact binds to for "end of column" moves.

Where a board acts (KT-2210):
- **A workflow that declares a project** (a home project or a project scope)
  acts in its run's project, the one the bridge gives the run's agents: `add`
  creates the task there, `discuss` opens the task's room there (an Agent step
  joins it by `room_id`). The board reads and changes only the tasks whose
  every project is the run's project or one the workflow's « Accès » lets it
  plan in (`Reach::writes` over the run's validated grants, the rule its
  agents' tokens follow). A task also linked to a project outside that reach is
  not on the board.
- **A workflow that declares no project** (« Ma Todo ») is the personal list,
  wherever it is launched from: only project-less tasks, created and discussed
  without a project. A launch from a project's room, page or agent gives its
  run that project, never its board. A run without a project is personal too,
  even when its workflow has a home project since.
- **One stored order per tag** is shared by every scope: a scope's write keeps
  the stored order of the open cards it does not see.
- **The board tag stays.** A row's `tags` leave it out (the Page shows tags as
  chips). A tag replacement by an agent or the backend keeps the tag of each
  board the open task is a card of (the board's stored order lists it), so an
  update built from a row never takes a task off its board. Any other tag goes
  as asked. The answer names what it kept in `kept_board_tags`, and the
  `task_update` receipts (MCP and native) add a note saying so. The 50-tag cap
  counts the kept tags. The task leaves the board when it is done or archived,
  or when a human removes the tag.
- A stored order is per tag, shared by every board of that tag, so deleting a
  board's workflow does not delete it. Its open cards keep the tag until they
  are done or a human removes it.
- Migration `313_task_board_tasks_join_their_project` gave the tasks a
  project workflow's board had created without a project (before KT-2210) its
  home project, when no human changed them since and no linked room of
  another project holds them, and moved the project-less
  rooms that board's `discuss` had linked to them into that project too (the
  project only, no worktree). A room moved only when every task linked to it
  moved to that same project (a task's projects include its rooms', so
  another task would have gained the project); each moved task's journal
  event names the rooms that moved with it (`moved_rooms`, listed apart from
  `changed` in `task_get`). The creating run is not recorded on the task: a
  kept run of the workflow that was running then without that project keeps the
  task personal; with no kept run, the workflow's current home project is
  taken. A templated tag or a TaskBoard nested in another step is not
  recognised. A Page keeps the rows its board last published until the
  board's next run, so a moved task stays on the personal list's Page until
  then.

`[src: file: backend/src/workflows/task_board_step.rs#board_task]`
`[src: file: backend/src/workflows/task_board_step.rs#board_project]`
`[src: file: backend/src/workflows/task_board_step.rs#board_projects]`
`[src: file: backend/src/db/planning.rs#keep_board_tags]`
`[src: file: backend/src/db/sql/313_task_board_tasks_join_their_project.sql:21#kt2210_board_tasks]`
`[src: file: backend/src/db/sql/313_task_board_tasks_join_their_project.sql:65#kt2210_board_rooms]`
`[src: file: backend/src/db/task_boards.rs:115#task_board_orders]`
`[src: file: backend/src/workflows/task_board_step.rs#column_marker]`
`[src: file: backend/src/core/default_todo/board.html:297#marker]`

## View parameters

The standalone address accepts display hints in its query:
`/standalone/pages/<id>?tv=1&scene=standup` (a legacy `#page/<id>?…` link
redirects there with them). The id stays percent-encoded by
`standaloneLivePageUrl`, so a literal `?` can only start the parameters.
They reach the Artifact as `KronnPageData.page.params` (and in every
`kronn:page-data` event), for example to open a wall-screen layout. Only plain
tokens pass: keys `^[a-z][a-z0-9_]{0,31}$`, values `^[A-Za-z0-9_.-]{0,64}$`,
at most 8, first occurrence wins; anything else is dropped. The embedded viewer
and mosaic tiles have no URL of their own and send no `params` key. Parameters
are hints for the Artifact's own rendering, never an authorization input.
`[src: file: frontend/src/lib/live-page-navigation.ts#LIVE_PAGE_PARAM_KEY]`
`[src: file: frontend/src/lib/live-page-navigation.ts#livePageViewParams]`
`[src: file: frontend/src/lib/live-page-sandbox.ts#runtimeData]`

The embedded viewer, standalone Artifact and mosaic skip automatic data
publication when the Artifact id, slug, title, data revision and dataset count
are unchanged. This preserves local state during quiet polling cycles.
A newly loaded iframe always receives the current data. A publication that
changes data increments the data revision and still reaches the Artifact; preserving expanded
rows or scroll position across that render is the Artifact's responsibility.
`[src: file: frontend/src/hooks/useLivePageActions.ts#usePublishPageDataWhenChanged]`

## Publication contract

One `PublishPageData` execution contains one or more writes. The database
applies all writes and the publication-ledger insert in one SQLite transaction.
On the normal path the runner resolves every source before submitting the
request. A missing source prevents that step from writing anything.
[src: file: backend/src/workflows/publish_page_step.rs#execute_publish_page_data_step]
[src: file: backend/src/workflows/publish_page_step.rs#build_request]

### After an upstream failure (KT-718)

Kronn selects independent writes within each downstream publication. For
example, if shaping page counts succeeded but generating advice failed, the
page receives the new counts and keeps its previous advice. Requiring every
source in the step would keep both datasets stale. The run stays failed and
its compensation steps still see the original failure.
[src: file: backend/src/workflows/runner/tests/partial_publish_runs.rs#publish_only_available_sources_after_failure_and_keep_the_original_failure]

The runner executes no intervening steps. It stops before an approval gate
or a route whose decision is unknown. A cancellation, a safety stop or an
explicit control action does not trigger this pass. It never clears a
dataset. The page target, value, timestamp and deduplication key must be
available independently. A failed producer cannot supply an error message
or a fallback as fresh data.
[src: file: backend/src/workflows/runner.rs:4430-4456#partial_publish]
[src: file: backend/src/workflows/runner/partial_publish.rs#available]
[src: file: backend/src/workflows/runner/partial_publish.rs#after_failure]

Each eligible subset retains the normal project check and one transaction.
A database refusal rolls back that subset. An independent later publication
can still succeed. Append keys retain the original write positions so a
retry can add missing data without duplicating samples. The run detail lists
the datasets published, unavailable or refused for each attempted step.
[src: file: backend/src/workflows/runner/partial_publish.rs:145-178#report]
[src: file: backend/src/workflows/publish_page_step.rs#publish_request]
[src: file: backend/src/workflows/runner/tests/partial_publish_runs.rs#filtered_append_keeps_its_original_key_and_does_not_clear_other_data]
[src: file: frontend/src/components/workflows/PublicationNotice.tsx#PublicationNotice]

### Operations

Supported operations:

- `replace`: replace the complete snapshot value;
- `append`: add one value or every value of an input array as observations;
- `upsert`: insert or replace collection entries using a declared key field.

A write whose `value_from` reads an `Exec` stdout (`steps.<exec>.data.stdout`
or `previous_step.data.stdout`) gets the whole document, never a cut one. The
checks below follow what the run recorded: the type of the step that really
produced the value (for `previous_step`, the step that ran last, also after a
jump or a resume). When that type is unknown, a value with the Exec envelope
shape is checked anyway. Any other source is published as is, whatever its
field names. The 2 MiB raise is decided before the run from list order, so it
is a best effort: after a jump, a cut output is refused, never published.
`{{previous_step.data…}}` and `{{steps.<name>.data…}}` no longer read an older
step's data after a step that produced no envelope. To read an earlier
producer, name it with `steps.<producer>.data`, which works as long as that
producer has not been re-run without an envelope. An `Exec` step that a
`PublishPageData` write reads keeps up to 2 MiB of output (the size
`POST /api/pages/{id}/publish` accepts) instead of 100 KB. A stdout cut at that
limit (flagged `stdout_truncated` in the step envelope, or carrying the
truncation marker) fails the publish step with an explicit message and the Artifact
keeps its previous data. A stdout that starts with `{` or `[` is parsed and
stored as the JSON value; if it does not parse, the step fails the same way.
Other text is published as a string. The Exec output is scrubbed of the
project's GitHub token before it reaches the run record or an Artifact.
`[src: file: backend/src/workflows/exec_step.rs#MAX_PUBLISH_OUTPUT_BYTES]`
`[src: file: backend/src/workflows/exec_step.rs:1010-1015#secrets]`
`[src: file: backend/src/workflows/publish_page_step.rs#from_exec]`
`[src: file: backend/src/workflows/publish_page_step.rs#exec_value]`

Every publication that changes at least one dataset increments the Artifact data
revision once and writes one ledger row with its workflow run id when
available. A publication that changes nothing succeeds, returns the current
revision with `content_changed: false`, updates `last_published_at`, and
leaves the revision, the ledger and the datasets (their `updated_at`
included) untouched: a dataset's "last write" is the last write that changed
it.
`[src: file: backend/src/db/live_pages.rs:1213-1224#data_revision]`
Dedupe keys make replayed append writes
idempotent. Retention is enforced in the same transaction with `max_points`
and optional `max_age_days`; the initial implementation deletes the oldest raw
observations and deliberately does not aggregate them.

The same transaction compares each write against the stored dataset value.
The publication ledger stores only the names of changed and unchanged datasets,
not duplicate JSON snapshots. `replace` and `upsert` use structural JSON
equality; `append` is changed only when a point was inserted or retention
removed one. Pre-delta ledger rows are conservatively backfilled as changed
because their historical before-value cannot be reconstructed.

## Rendering and trust boundary

The frontend renders an Artifact in an iframe with `sandbox="allow-scripts"` and no
`allow-same-origin`. The generated document receives a restrictive CSP and no
credentials. It cannot fetch APIs: the authenticated parent loads datasets from
Kronn, then posts a versioned, validated snapshot into the frame.

For links in static or generated HTML, use
`<a href="https://example.org/report?lang=en#page=12" target="_blank" rel="noopener noreferrer">View report</a>`.
The relay requires `target="_blank"` for HTTP(S) anchors. It follows recognized
same-origin Kronn routes in the current tab and opens external links separately.
Preserve the query and fragment. For a section in this Artifact, use
`<a href="#details">Details</a>` and `id="details"` without a target. The frame
handles the jump locally because resolving a fragment against the host URL
would reload the app inside the frame. Missing sections leave the view intact.
[src: file: frontend/src/lib/live-page-sandbox.ts:682-707#scrollIntoView]
[src: file: frontend/src/lib/live-page-sandbox.ts:1098-1106#navigateInternal]

Images load only from `data:` and `blob:` URIs, or from the files of the Artifact
(see [Files of an Artifact](#files-of-an-artifact)). An image behind authentication,
such as a Jira attachment thumbnail, is fetched by an `ApiCall` with
`api_response: Binary` and published as a data URI; see
[binary responses](../operations/deagent-apicall.md#binary-responses-images-and-other-files).
[src: file: frontend/src/lib/live-page-sandbox.ts#LIVE_PAGE_CSP]

PDF and DOCX export starts from the materialized iframe DOM, not from the stored
HTML template. A request/response `postMessage` bridge keeps the opaque-origin
boundary intact while capturing the current dataset-driven document. The same
browser engine that displays the preview paginates that document into local PNG
images (canvas charts are rasterized first), so WebView-only CSS does not have
to be reinterpreted by WeasyPrint. Export scripts are removed from the captured
copy. The Docs sidecar wraps the browser-rendered pages in PDF or fixed-layout
DOCX; static Discussion documents without these images keep the original HTML
rendering path and selectable PDF text.

The browser's local storage is never a source of truth for Artifact content or
datasets. This keeps refresh, export/import and transfer to another Kronn
instance deterministic.

### Inline Kronn actions

An Artifact revision may pair a visible CTA with one inert action data island:

```html
<button data-kronn-action="frame-ticket"
        data-kronn-bindings='{"ticket":"KT-538"}'>Frame ticket</button>
<script type="application/kronn-action" data-action-id="frame-ticket">
{"kind":"quick_prompt","target_id":"<existing QP id>","values":[{"name":"ticket","provenance":"dynamic_binding","source_ref":"<page.dataset.tickets.find(key).id>"}]}
</script>
```

The action block is parsed and validated in the same transaction as its HTML
revision. The sandbox cannot launch it: a user-activated click sends only the
stable action reference, row selectors and anchor geometry through the private
parent bridge. The authenticated parent then opens the shared native action
card. A second explicit human click performs the server-side preflight and
atomic launch claim. Action references use at most 256 URL-safe unreserved
characters (`A-Z`, `a-z`, `0-9`, `.`, `_`, `~`, `-`); malformed script types,
prefixed lookalike attributes and stale proposals removed from the current
revision fail closed.

A CTA may add `data-kronn-binding-labels`, a JSON map from the same binding
names to display text (`{"ticket":"Frame the login bug"}`). The card shows it
in place of the selector, which stays in the tooltip and the resolved values.
A label is a string of at most 200 characters (UTF-16 code units); a longer,
blank or non-string label is rejected and the card shows the raw selector
instead. Labels are display only: the host keeps only those of bindings the
click carries, never sends them to the server, and they do not enter the trust
fingerprint.

Several buttons may share one workflow and each ask only for what it needs
(KT-2307). `"fields": "listed"` on the block (default `"all"`, every declared
variable) renders as fields only the variables named in `values`. A declared
variable left out is told in the card's folded « resolved values », with its
default or « left empty », and is refused if the launch supplies it. Leaving out
a **required** typed variable makes the block `preflight_failed`, naming it: a
button never hides an input the workflow needs. A required variable Kronn reads
from the project environment or its own context may be left out: nobody types it. Labels and controls still come
only from the declaration, and neither launch validation nor trust changes. A
discussion's `kronn-action` fence takes the same key.
`[src: file: backend/src/db/discussion_actions.rs#ActionFields]`

`dynamic_binding` references may resolve `page.id`, `page.slug`, `page.title`,
a snapshot field, or a collection row selected with `find(<field>)`. The click
supplies only the selector; Kronn rereads the current dataset value server-side.
Project environment and Kronn context references use the common execution
variable resolver and are never copied into Artifact HTML or the action row.

An action block is a template, not a single proposal: an Artifact instantiates it
once per dataset row, so one `action_ref` can draw forty buttons. The model
keeps the offer and the act apart. The declaration, identified by
`(page_id, action_ref)`, holds the target and the value contract, follows every
republished definition and never carries execution state; a launch is a row of
its own in `live_page_action_launches`, identified by the binding it was
clicked on (the sorted row selectors, empty for an unbound CTA). The
idempotency guard applies to that binding: clicking a row whose launch is still
running shows that run, clicking any other row launches it, and a finished
launch never disarms the button. A launch freezes the revision, target and
values it ran against, so it stays true history and becomes explicitly stale
when the Artifact moves on. The API keeps speaking one `LivePageAction`: the
declaration before a click, the declaration joined to its launch afterwards,
with `id` naming the launch so a card follows its own run.
`[src: file: backend/src/db/live_page_actions.rs:23-31#live_page_action_launches] [src: file: backend/src/db/live_page_actions.rs:966-1042#launch_id]`

A workflow launch answers once its run is admitted (KT-1516): the launch comes
back `running` with its run, or `preflight_failed` with the reason, a workflow
at its `concurrency_limit` included. That refusal is stored coded
(`concurrency_limit_reached`, with `active`, `max`, `key` and the blocking
`run`), so the card words it in the interface language. When the settled launch
cannot be read back, the answer is the `launch_outcome_unknown` error: its run
may exist, so nothing relaunches it and the card says to check the workflow's
runs first.
`[src: file: backend/src/api/live_page_actions.rs#workflow_launch_answer] [src: file: backend/src/workflows/concurrency.rs#coded_limit_refusal]`

Action launch history retains at most 1,000 terminal rows per
`(page_id, action_ref)`, shared across bindings and revisions. The launch involved
in the current write is retained, then the most recently finished rows; pending,
launching and running rows are exempt. A new launch, decline or completion
reconciles stored active states against their real runs/first agent turns and
prunes terminal overflow in the same write transaction. Existing excess history
is therefore cleaned on the next such write, not during a read or at startup.
Reconciliation reads lifecycle metadata rather than result/step-output/stderr
payloads. A cleanup failure rolls back the associated mutation.
[src: file: backend/src/db/live_page_actions.rs#MAX_RETAINED_TERMINAL_LAUNCHES]
[src: file: backend/src/db/live_page_action_retention_tests.rs#retention_and_completion_roll_back_together_and_compose_with_an_outer_transaction]

Pruning removes the Artifact launch snapshot only: shared results, result discussions,
Page-to-discussion links and declarations remain. A row whose last snapshot aged
out no longer displays that historical result in the Artifact; retained runs and
discussions remain accessible through their own history. An old pruned launch
handle returns not-found and never falls back to a new launch. Only an explicit
click on the still-current declaration can start another execution.
[src: file: backend/src/db/live_page_actions.rs#MAX_RETAINED_TERMINAL_LAUNCHES]
[src: file: backend/src/db/live_page_action_retention_tests.rs#retention_is_per_block_across_bindings_and_a_pruned_handle_never_relaunches]

The Artifact reads back how each row went. `GET /api/pages/{id}/action-launches`
returns the latest launch per row (declines excluded), polled every few seconds
while any row runs. The parent posts those states to the iframe as
`kronn:page-action-states`, and the bridge marks every matching
`[data-kronn-action]` with `data-kronn-action-state`, `aria-busy` and
`data-kronn-action-launch` (the launch id, so an Artifact tells a new attempt of a
row from the previous one even when both succeeded), including rows an Artifact
script renders later. A zero-specificity default indicator is injected; the
author's own CSS wins. Clicking a row that is still running reopens its run
instead of a blank offer, clicking the button of the open card closes it, and
the card also closes with its × or Escape. A row whose last launch is finished
opens a fresh offer, which launches a new attempt of that row, with the
previous launch one click away (a trusted action launches directly instead,
see "Trusted actions" below); a Discussion card never relaunches, since a
fence carries one intention.
[src: file: backend/src/db/live_page_actions.rs#latest_launches_for_live_page]
[src: file: frontend/src/lib/live-page-sandbox.ts#postLivePageActionStates]
[src: file: frontend/src/lib/live-page-sandbox.ts#markActions]
[src: file: frontend/src/lib/live-page-sandbox.ts#ACTION_STATE_STYLE]
[src: file: frontend/src/hooks/useLivePageActions.ts#handleIntent]
[src: file: frontend/src/hooks/useLivePageActions.ts#anyInFlight]
[src: file: frontend/src/components/LivePageActionOverlay.tsx:56#Escape]
[src: file: frontend/src/components/DiscussionActionCard.tsx#relaunch]

When authoring a local row move after an action succeeds, preserve the row's
detail fields and update any separate detail dataset and in-memory index before
rendering the destination. In particular, keep descriptions and repository
components when moving a ticket between queues; missing cached details must not
be treated as a confirmed absence of components. Action-state marking and
dataset delivery are separate bridge operations, so an action's `succeeded`
state alone does not refresh those details.
[src: file: frontend/src/lib/live-page-sandbox.ts#markActions]
[src: file: frontend/src/lib/live-page-sandbox.ts:746-749]

Authoring guidance for shared automation reports: the next action must be
understandable without the author's operational knowledge. A failed attempt
alone is not a sufficient reason to offer a retry: account for pending human
decisions, configuration blockers and unfinished planning, and label blocked
tasks explicitly. Keep attempt history distinct from the current work state.
[src: user: 2026-10-13: autoCode shared-artifact retry UX]

When a report shows planned workers, distinguish the requested capability tier
from the worker and model actually used. A plan is not a reservation of provider
capacity. The worker catalogue reports availability and per-tier refusals, and
includes already-recorded quota exhaustion; it does not promise remaining
tokens. Recheck the selected target with execution preflight before launching,
preserve an existing execution when reassignment is possible, and present a
resource wait separately from a failed plan. Do not send a generation request
merely to guess whether a quota is available.
[src: file: backend/src/models/orchestration.rs#TaskWorkerTier]
[src: file: backend/src/api/orchestration.rs#reassign_execution]
[src: file: backend/src/api/orchestration.rs#bounded_provider_quota_details]
[src: file: backend/src/api/orchestration.rs#task_worker_catalogue]
[src: file: backend/src/api/orchestration.rs#task_exec_prepare]

A `user_input` value may also carry a `<page.…>` `source_ref`: when the card
opens, `POST /api/live-page-actions/{id}/prefill` resolves it server-side for
the clicked row (the selector keyed by the field's name, or the click's only
selector) and the field starts from that value, still editable; a missing row
or a null field leaves it empty, and a value the reader already typed is never
overwritten. The launch runs what the reader sends. `GET /api/pages/{id}/actions`
lists only the blocks of the current revision: a block removed from the
published HTML keeps its row for the launches that reference it, but is no
longer offered, and its old id refuses a launch.
[src: file: backend/src/db/live_page_actions.rs#prefill_values]
[src: file: backend/src/db/live_page_actions.rs#list_for_live_page]

The visible Artifacts list checks for new and renamed pages every 10 seconds
and on return to the tab. It waits during HTML edits or an outstanding refresh.
The open page and its panels keep their separate 30-second fallback (KT-2574).
[src: file: frontend/src/pages/PagesPage.tsx:546-548#usePollWhileVisible]

The periodic refresh of an Artifact (every 30 s, in the Artifacts view and in its own
tab) keeps an open card, and what was typed in it, while the Artifact still offers
its action; switching Artifact closes it. When new data makes the Artifact redraw its
rows, the bridge reopens the collapse under the row that now carries the same
binding and the card follows it. A placeholder is shown as an example
(`e.g. …`), since an empty field sends nothing, unless its author already
phrased it as an example or an instruction.
[src: file: frontend/src/lib/live-page-sandbox.ts#openSlot]
[src: file: frontend/src/components/DiscussionActionCard.tsx#examplePlaceholder]

Once launched, a card tells what the run produced, the same way on an Artifact and
in a Discussion. A workflow's steps are listed (name, type, status, duration)
instead of its raw result, and `GET /api/runs/{id}/outcome` gathers the
discussions of the run's whole tree, because a `BatchQuickPrompt` step opens
its discussions under a child batch run. Each one carries its agent's state
and the head of its latest answer, where agents put their verdict. A launch
whose result is a discussion reads `GET /api/discussions/{id}/outcome`.
`[src: file: backend/src/db/run_outcome.rs#for_run]`
`[src: file: frontend/src/components/RunOutcomePanel.tsx#RunOutcomePanel]`

Agents learn this contract where they write Artifact HTML: the MCP manuals of
`page_create` and `page_update_html` share one text (one block per row,
`data-kronn-action-state`, what the card shows), `page_update_html` adds that a
block's reference must stay stable across revisions since it ties a button to
its past launches, and the `workflow-architect` skill carries the same rules.
`[src: file: backend/scripts/disc-introspection-mcp.py:11937-11988#_PAGE_HTML_CONTRACT]`
`[src: file: backend/scripts/disc-introspection-mcp.py:12599#page_update_html]`
`[src: file: backend/src/skills/workflow-architect.md:424-431#data-kronn-action-state]`
Active and terminal execution rendering delegates to the common
`RunStatusCard` contract used by Discussions. A Quick Prompt result records
both the action's result-discussion anchor and the existing Page-to-discussion
relationship in one transaction, so either side remains traceable after a
reload or backend restart.

The embedded Artifact viewer, the standalone tab and every mosaic tile share one
`useLivePageActions` hook and the same `LivePageActionCard` rendering, so the
load → validate → activate → mutate lifecycle is identical everywhere: each
surface loads its own action list, fails closed on an `action_ref` absent from
that list, keeps a launch on the card of the click that started it (never on
the shared offer, and never on a later click's card if the answer arrives
late), and (for mosaic) keeps one tile's action state fully isolated from
its siblings — a valid or fail-closed click in one tile never affects another,
even when two tiles share the same `action_ref` string for different Artifacts.
`[src: file: frontend/src/hooks/useLivePageActions.ts#useLivePageActions]`
`[src: file: frontend/src/hooks/useLivePageActions.ts#handleIntent]`
`[src: file: frontend/src/hooks/useLivePageActions.ts#handleChanged]`
`[src: file: frontend/src/components/LivePageActionOverlay.tsx:121-133#LivePageActionCard]`
The standalone tab and mosaic tiles have no Dashboard shell to navigate
within, so a terminal action's "open discussion" jump opens the
discussion's own address in a fresh same-origin tab (`noopener,noreferrer`)
instead of switching in place; the address carries the discussion, so nothing is
cloned across windows. `[src: file: frontend/src/lib/live-page-navigation.ts#openStandaloneDiscussion]`

Workflow export bundle v2 includes each statically referenced Artifact's current
HTML template and dataset contract, then remaps every `PublishPageData.page_id`
on import. Retained values and publication/run history are excluded to avoid
silently leaking production observations through a Workflow definition file;
the imported Artifact is populated by its next run.

A Workflow import commits its entire bundle in one SQLite transaction: Artifacts,
revisions, datasets, capability activation, Quick Prompts and their versions,
Quick APIs, Quick Execs, root and child workflows. A late validation or SQL
failure rolls everything back and preserves existing resources. The Artifact
creation helper accepts the caller's transaction; starting and committing a
separate Artifact transaction inside an import would break this guarantee.
[src: file: backend/src/api/workflows.rs:8716-8718#create_live_page_in_transaction]
[src: file: backend/src/db/live_pages.rs#create_live_page_in_transaction]

Kronn-bundled declarative charts are the default. Custom JavaScript and D3 are
an advanced escape hatch and remain subject to the same iframe, CSP, payload
and runtime limits.

#### Trusted actions (KT-1029)

A human may approve, from the Artifact's details, that one action runs on a click
without its card. The approval lives in `live_page_action_trusts`, never in the
HTML, and is human only: its routes (`GET /api/pages/{id}/action-trusts`,
`POST|DELETE /api/live-page-actions/{id}/trust`) are absent from the
bridge-token list and the handlers refuse a bridge caller.
[src: file: backend/src/api/live_page_actions.rs#trust]

- **Scope.** One declaration (`page + action_ref`), bound to a SHA-256 over the
  block (kind, target, project, values), the Artifact's project and the workflow's
  shared revision identity (`run_pins::revision_fingerprint`, KT-1096). The UI
  sends the fingerprint it showed; a different current one is refused. Each
  approval gets a new `approval_id`.
- **Eligibility.** Workflow targets only; every step must be of a type known
  to run no agent (ApiCall, Notify, Gate, Exec, BatchApiCall, JsonData,
  CollectApiData, TransformData, PublishPageData, TaskBoard): any other type, including
  a future one, is refused by default, as is any Quick Prompt reference; no skill, profile or directive; no
  CollectApiData Quick Exec source (a run does not pin it); no `user_input`,
  `project_env` or overridable value; target, block and Artifact in one project;
  workflow enabled.
  [src: file: backend/src/db/live_page_action_trusts.rs#AGENTLESS_STEP_TYPES]
- **Workflows it calls (KT-2308).** A `SubWorkflow` or `TriggerWorkflow` step is
  followed, and each workflow reached is held to the same rules, in the
  Artifact's project, with no variable read from the project environment. A loop,
  more than 5 levels or more than 32 calls is refused (`workflow_chain`), and so is a target
  that a value of the run chooses (`computed_target`). The
  details name them (`also_runs`), and an edit to any of them withdraws the
  approval. A sub-workflow is pinned with the run of the click. A triggered one
  is a run of its own: it is checked in the transaction that inserts it, against
  the approval that click was made under. Withdrawn or changed since, the step
  ends with `TRIGGER_REFUSED` and starts nothing. Each triggered run carries the
  launch it comes from, so a purged parent never frees its children. A run started from a card, a
  schedule or by hand is not concerned.
  [src: file: backend/src/db/live_page_action_trusts.rs#follow_call]
  [src: file: backend/src/db/live_page_action_trusts.rs#admit_triggered_run]
  [src: file: backend/src/workflows/trigger_workflow_step.rs#trusted_launch_behind]
- **Invalidation.** Any fingerprint difference or lost eligibility marks the
  approval invalidated with a reason, for good. SQLite triggers on `workflows`
  and `quick_apis` invalidate at write time through
  `live_page_action_trust_deps`: every column but `pinned` and `updated_at`
  is compared, so a pin change in the same write as a content change still
  counts, and a change undone before anything reads it still counts. A test
  keeps the compared columns equal to the tables' columns.
- **Launch.** The host relay forwards an action only with positive
  `navigator.userActivation.isActive`; the Kronn UI sends `trusted: true` with
  no typed value, and ignores an answer that arrives after the reader changed
  Artifact or opened another card. The claim records the approval id and
  fingerprint. `create_manual_run_coded` then runs `admit_run`, inserts the
  run and pins it (`run_pins::pin_within_with_profiles`) in one transaction, against the
  definition it read: a claim from an older approval, an edit or a revocation
  before that point is refused, and nothing after it changes what runs. A row
  in flight is never relaunched; one row waits 2 s between trusted launches
  and one action allows 30 per minute.
- **Revocation.** Deletes the row; the next click opens the card.
[src: file: backend/src/api/live_page_actions.rs:288-295]
[src: file: backend/src/api/workflows.rs#create_manual_run_coded]
[src: file: backend/src/workflows/run_pins.rs#pin_within_with_profiles]
[src: file: backend/src/db/live_page_action_trusts.rs#ROW_MIN_INTERVAL_SECS]

#### Approvals given on a card (KT-2774)

The three cards a page opens carry « Do not ask again ». For a button it gives the
approval above, for the offer as it was ticked, then launches under it: a change
in between is refused, never launched another way. A value the person changed is
never remembered. For a refresh and a Gate it writes a row of `live_page_approvals`,
in the transaction of what the card confirms. The same rules hold: a person only,
routes absent from the bridge table, nothing in an export.
[src: file: backend/src/db/live_page_approvals.rs#remember]
[src: file: backend/src/api/page_gate.rs#decide]

- **Refresh.** One page, one dataset, the workflow that fills it, under the
  eligibility of a button. It survives a new revision of the page: what runs is the
  same. The card names the other workflows it runs, and confirms those very
  definitions. The fingerprint, with fresh repository profiles, is compared in the
  transaction that inserts the run; 2 s at least separate two launches, the first
  included. A run that any of them triggers is checked against the same approval.
  Deleting the data, or a second workflow that fills it, withdraws it.
  [src: file: backend/src/db/live_page_approvals.rs#refresh_print]
- **Gate.** One page at its current revision, the project, the workflow at the
  revision the run executes, one step, one answer. A run of an older revision than
  the saved workflow asks each time, and so does the approval before a run starts.
  A decision that carries a comment, so every request for changes, shows its card
  each time: the text instructs what runs next, and a person reads it first.
  [src: file: backend/src/db/live_page_approvals.rs#gate_print]
  A page of no project decides in all of them: an approval covers the runs of one
  project, which the card and the list name.
- **Which page, which wait.** The request names the revision of the page that asks
  and the wait it saw (`wait_id` of `active-runs`). Another one is refused, and
  without a `wait_id` the card always opens. Every decision, by any route, is held
  to the wait it read: the number of step results and the start of the last one,
  read again in the transaction that claims the run.
  [src: file: backend/src/db/workflows.rs#gate_wait]
- **End.** What no longer matches is deleted, when it is used or listed, and the card
  is back. The details list what stands, with « Withdraw ».
  [src: file: backend/src/db/live_page_approvals.rs#list]

Embed permission (third-party embeds) is a separate mechanism and is not
affected by action trust.

### Third-party embeds

A player nested inside an Artifact (for example `https://suno.com/embed/<id>`)
inherits the Artifact's opaque-origin sandbox: it renders but never plays, and the
CSP has no `frame-src` anyway. Relaxing either is not an option, since
`allow-scripts` plus `allow-same-origin` on a `srcdoc` frame lets the Artifact
remove its own sandbox. Embeds therefore follow the action-card pattern: the
host draws the real content over the Artifact, and only for sites the destination
Kronn allows.

Authoring contract. The Artifact sizes a placeholder with CSS and gives the full
URL of what it wants to show:

```html
<div data-kronn-embed="https://suno.com/embed/08fca036-317a-4cd5-9860-166c62c0180f"
     style="height:152px;border-radius:12px"></div>
```

Any http(s) URL is accepted by the contract; whether it is drawn depends only
on its origin (scheme, host and port, compared exactly, so
`https://player.example.com` does not cover `https://cdn.player.example.com`
nor `:8443`). URLs with credentials or another scheme are ignored. Adding a new
service is a configuration change plus HTML, never an engine change.
[src: file: frontend/src/lib/live-page-embeds.ts#parseWebUrl]
A third-party site can still refuse to be framed (`X-Frame-Options` or a CSP
`frame-ancestors`); allowing it in Kronn does not override that, and the
player then shows the site's own error.

Allowed sites. One global list per Kronn, `embed_allowed_origins` in
`config.toml`, served by `GET /api/config/embed-origins` and changed by
`POST /api/config/embed-origins` with `{add, remove}`; each origin is
normalized (lowercase host, default port dropped, IDN as punycode) and a
malformed one rejects the whole change.
[src: file: backend/src/models/setup.rs:85-91#embed_allowed_origins]
[src: file: backend/src/core/embed_origins.rs#normalize_origin]
[src: file: backend/src/api/live_pages.rs#change_embed_origins]
The UI is Configuration → Artifacts → External content (Allowed sites): type an
origin, see the exact value that will be saved, add it, or remove a
permission. Every Artifact view, the import dialog and that section share one
in-tab store. Every change of the list (Configuration, an import that allowed
sites, a configuration reset) broadcasts `{type:'embed_origins_changed'}` on
the local WebSocket, with no origin in it (never relayed to a P2P peer); every
open tab, a visible wall screen included, re-reads the list at once and a
revoked site's players are unmounted. A tab also re-reads on WebSocket
reconnect (for an event sent while it was disconnected) and on focus.
[src: file: backend/src/api/live_pages.rs#announce_embed_origins_changed]
Changes are sent one after the
other, and a read that started before a change landed (or while one is in
flight) is discarded, so a slow read can never bring back a revoked site or
drop a confirmed one. An import that allowed sites invalidates the store the
same way and reads the list again at once.
[src: file: frontend/src/hooks/useEmbedAllowedOrigins.ts#changeEmbedAllowedOrigins]
[src: file: frontend/src/hooks/useEmbedAllowedOrigins.ts#invalidateEmbedAllowedOrigins]

Browser enforcement. The host, not only the overlay, limits what may be
framed: every app document carries `frame-src` (and `child-src`) set to
`'self'` plus exactly the allowed sites, built once by `frame_src_sources`
(each origin re-checked as a plain CSP host source: no `;`, quote, space,
wildcard, `_` or IPv6 literal; an `http://` site is listed only when its
`https://` upgrade is allowed too, since CSP lets the former match the latter;
bounded at 16 KiB, and an addition that would exceed it is refused). The
browser applies it to every navigation of a player frame, so an allowed site
that redirects, or navigates its frame, to another origin is blocked before
any request reaches that origin (`e2e/specs/live-page-embed-frame-policy.spec.ts`).
Each mode serves it on the real document response:
- Docker: the gateway asks `GET /api/embed-origins/frame-src` through
  `auth_request` on every document request (open like `/api/health`: it
  carries no credentials and returns only what the document's CSP shows
  anyway) and copies `X-Kronn-Frame-Src` into its single CSP header. If the
  backend does not answer, the document gets `frame-src 'self'`. Assets and
  `/api` keep `frame-src 'self'`.
- Desktop: the Tauri CSP is `null`, but the webview loads the app over HTTP
  from the embedded backend, which serves the built frontend through
  `serve_app_documents`; its middleware puts
  `frame-src S; child-src S; worker-src 'self' blob:` on each response, which
  the webview enforces. The desktop sends no `Cross-Origin-Embedder-Policy`
  or `Cross-Origin-Opener-Policy` (KT-1123): under `require-corp` the webview
  refuses any player that does not itself send COEP + CORP (YouTube, Vimeo,
  Suno do not), whatever the allow-list says, and `credentialless` is not
  supported by WebKit, the macOS webview. They were set only to expose
  `SharedArrayBuffer` to the TTS/STT workers; onnxruntime-web falls back to a
  single WASM thread without it, as in Docker, which never sent them.
  Proven in a native macOS WKWebView: a synthetic player without COEP/CORP is
  blocked under the old headers and loads without them; TTS produces audio
  without isolation. Open: the packaged app, a real player, Windows WebView2,
  and STT, which fails there with or without the headers (KT-1143).
- Native (`./kronn start-dev`, and the desktop dev URL): Vite serves the
  documents; the `kronn-frame-policy` plugin reads the same backend route per
  document request and sets the same policy, re-validating the sources and
  falling back to `'self'` when the backend is down or the value is malformed.
  It renders the app document itself (`transformIndexHtml` included) and
  writes the header and the marker in one response, before Vite's later
  layers. `vite preview` is not used by Kronn: the plugin does nothing there,
  so its documents carry no marker and draw no player.
Documents never answer with a 304 (validators dropped), so a reload carries
the current list. Each document also carries the exact sources its CSP was served
with, as `<meta name="kronn-served-frame-src" content="…">` right after
`<head>` (HTML-escaped; the desktop middleware and the Vite plugin write it
with the header, the Docker gateway with `sub_filter` from the same value).
The page compares every later list against that marker, never against a list
it read afterwards, so a site revoked between serving and the first read is
still seen as revoked. A missing or malformed marker means an unknown policy:
no player is drawn until a reload. A policy is fixed for the life of a
document: a site allowed after the page was opened is shown as a "reload to
show this content" notice, never as a frame the browser would refuse. An
allowed `http://` site whose `https://` address is not allowed is never in
`frame-src` (see above): it gets a notice to allow it over https, not a reload
notice. A revoked site stays in that policy until a reload, and an allowed player may have been redirected to it, or could be
again: so once any site the document's policy admits is revoked, every player
of the tab is unmounted and replaced by the reload notice, whatever its own
site; only a reload (a document with the new policy) brings players back, or
the site being allowed again. A change event also suspends every player until
the list is read again successfully, so a failed re-read never leaves players
running under a list that may have shrunk. Additions alone keep the players.
Not enforceable: a frame that an allowed site creates inside its own page is
governed by that site's document, not by Kronn's CSP, so an allowed site can
itself embed other origins; Kronn controls only what the Artifact frames directly,
redirects included.
[src: file: backend/src/core/embed_origins.rs#frame_src_sources]
[src: file: backend/src/api/live_pages.rs#embed_frame_src]
[src: file: backend/src/api/live_pages.rs#document_frame_policy]
[src: file: frontend/vite-frame-policy.ts#framePolicyMiddleware]
[src: file: frontend/src/lib/served-frame-policy.ts#parseServedFrameSources]
[src: file: .docker/nginx.conf:257-258#auth_request]

Bridge. The injected script finds every `[data-kronn-embed]` (including ones
page scripts render or change later, via a MutationObserver), and posts one
`{type:'kronn:page-embeds', version:1, channel_id, embeds:[{key, url, rect,
clip?, visible, radius}]}` message over the private link port. It re-sends on
scroll (capture, so a scrolling container inside the Artifact counts), resize, DOM
mutations and element resize, throttled to one animation frame and only when
the list changed. `key` is `e<hash of url>:<rank>` (rank among identical
placeholders in document order), so a redrawn placeholder keeps its player.
`rect` is in the Artifact iframe's viewport coordinates. `clip` is what the
placeholder's clipping ancestors (any `overflow` other than `visible`, up to a
`position: fixed` one) leave visible of it, absent when none clips it;
`visible` is false when that visible part is empty or outside the viewport.
The report is capped at 64 placeholders, a bound on work only: the players'
own cap (8) is applied by the host after its check, so refused placeholders
never crowd out allowed ones. A fresh port always receives the full list,
even empty. The message needs no user activation: it only positions
host-owned content.
[src: file: frontend/src/lib/live-page-sandbox.ts#sendEmbeds]
[src: file: frontend/src/lib/live-page-sandbox.ts:767-776#queueEmbeds@use]

Host. The relay checks the list structurally (bounded, finite rectangles, key
grammar, URL length; a malformed clip becomes an empty one, never none)
[src: file: frontend/src/lib/live-page-sandbox.ts#parseLivePageEmbeds], then
`planLivePageEmbeds` decides: nothing before the allowed sites are known; an
allowed origin gets a player (at most 8); a valid URL from another site gets a
warning drawn by Kronn (at most 8), naming the origin, with a "Configure
allowed domains" button that opens the settings with that origin typed in,
never added. Inside the app the current tab navigates to
`/config/artifacts?origin=…`, an arrival consumed into `/config` so a reload
or a Back never types it in again (the legacy `#settings/artifacts?origin=…`
redirects there); a standalone Artifact or mosaic keeps running and opens the
settings in a new tab.
[src: file: frontend/src/lib/live-page-embeds.ts#planLivePageEmbeds]
[src: file: frontend/src/lib/live-page-navigation.ts:146-164]
[src: file: frontend/src/routes/SettingsRoute.tsx:16-35]
[src: file: frontend/src/lib/legacyRoutes.ts:31-38]
`LivePageEmbedOverlay` renders a layer sized to the iframe's content box with
`overflow: hidden`, so content is clipped to the Artifact and can never cover host
UI; each item is also cut with `clip-path: inset(…)` to the reported `clip`,
which clips hit-testing too, so an Artifact control next to a clipped placeholder
still gets its clicks (`e2e/specs/live-page-embed-clipping.spec.ts`).
[src: file: frontend/src/lib/live-page-embeds.ts#embedPlacementStyle]
The layer sits at z-index 3, under the action card (4), and lets clicks
through except on its items. Players are keyed and kept in first-seen DOM
order, because moving an iframe reloads it: scrolling, re-clipping or
reordering only changes its style, and playback continues. Each player is
`<iframe loading="lazy" allow="autoplay; encrypted-media; fullscreen; picture-in-picture"
referrerpolicy="strict-origin-when-cross-origin"
sandbox="allow-scripts allow-same-origin allow-popups allow-presentation">`;
`allow-same-origin` keeps the site's own origin, cross-origin to Kronn.
[src: file: frontend/src/components/LivePageEmbedOverlay.css:1-9]
[src: file: frontend/src/components/LivePageEmbedOverlay.tsx#nextOrder]
[src: file: frontend/src/components/LivePageEmbedOverlay.tsx:105-118#sandbox]

Export and import. An exported Artifact carries `embed_origins` (omitted when
empty, so other Artifacts keep their exact bytes): the origins of the
`data-kronn-embed` attributes of its markup, read by html5ever's WHATWG
tokenizer exactly as a browser reads them (quoted or not, every character
reference decoded, comments and raw-text elements skipped, linear cost), plus
quoted ones spelled inside its scripts (decoded the same way), plus the origins
it was itself imported with. That last part is stored with the Artifact
(`live_pages.declared_embed_origins`), so content built by script keeps its
declaration through a chain of imports. It is information for the importer,
never an authorization, and the creator's allowed sites are not exported.
[src: file: backend/src/core/embed_origins.rs#declared_origins]
[src: file: backend/src/api/artifact_portability.rs:149#export_embed_origins@use]
The import preview lists one row per distinct origin (from the HTML and the
declaration): already allowed ("in the Artifact and already in your
configuration"), or Add / Refuse. Answers are not part of the reviewed digest
because they change no imported resource. Only declared origins can be sent
in `allow_embed_origins`, and they join the global list only after the import
commits; a cancelled or failed import changes no permission, and a refused (or
unanswered) site does not block the import: its content shows the warning.
Choices that would exceed the 256-site limit refuse the import before anything
is written; the configuration is not locked while the import is planned, only
for the final update. If that update fails once the import committed (the list
changed meanwhile, the configuration cannot be saved), the result lists those
sites in `not_allowed_embed_origins` with `embed_origins_error`, and the dialog
says so before opening the Artifact.
[src: file: frontend/src/components/ArtifactImportDialog.tsx:299#embed_origins]
[src: file: backend/src/api/artifact_portability/import.rs#origins_to_allow]
[src: file: backend/src/api/artifact_portability/import.rs:2243-2248#apply_changes]
[src: file: backend/src/core/embed_origins.rs:217-218#MAX_EMBED_ORIGINS@use]
[src: file: backend/src/api/artifact_portability/import.rs:2262-2266#not_allowed_embed_origins]

Security reasoning, in short: the destination Kronn alone decides which sites
may be framed, and checks every URL at render time, including ones added by
script or by a later revision; the content runs outside the Artifact sandbox in
its own origin; its box is clipped to the Artifact frame and to the Artifact's own
containers. The Artifact's CSP is unchanged: allowing a site lets Kronn frame it,
never lets the Artifact's own JavaScript reach that site or the network.

## Progressive disclosure

The Artifacts navigation entry is hidden until the capability has been activated
by the first successful Artifact creation or import. Activation is durable and is
not reversed when the last Artifact is deleted: users who already know the feature
must retain access to templates and creation affordances.

The natural first entry point is a Workflow step. A minimal source can publish
directly, while a multi-source report uses the deterministic pipeline:

```text
ApiCall -> Update a Page -> existing Page | create visualization

CollectApiData -> TransformData -> Update a Page
 Quick APIs / CLI   JSON recipe       durable datasets
```

Creating a visualization opens a draft studio with mock data, a reused API test
response, or an explicitly requested real API call. Agent-generated components
are local to the Artifact until the user deliberately promotes them.

## Deterministic data pipeline

`CollectApiData` fans out to 1–50 saved Quick APIs or saved shell-free Quick Execs
with a bounded concurrency of 1–20 (5 by default). Each source has a stable
alias, optional workflow variable overrides and a required/optional policy.
Quick APIs remain the preferred source when a REST spec exists. A reusable
`quick_exec_id` covers CLI-only integrations; an inline `quick_exec` is kept for
one-offs. The resolved bare binary must be present in the
workflow `exec_allowlist`, shell binaries are rejected, arguments remain
separate literals, timeout is bounded to 1–1800 seconds, and stdout is decoded
as `json`, `csv` (an array of objects keyed by the header row), `text`, or
`lines` with a 1 MiB per-stream ceiling. The complete, unmodified typed values are
returned under `sources.<alias>`; execution metadata and
per-source failures are returned under `meta`. An optional failure produces a
successful `PARTIAL` envelope only when another source produced data; a
required failure or a collection where every source failed makes the step
fail. Quick Exec failures prefer the process stderr in the visible summary,
including an actionable login command for an expired AWS SSO session.

Saved sources also expose their `source_id` beside the alias and kind in
`meta.sources`; failure summaries include that identity before the cause.
A deleted required Quick API reports that it does not exist, while HTTP and
JSON parsing failures retain their respective diagnostics. The workflow history
list deliberately omits outputs; expanding a run fetches its full detail and
reports a failed detail read with a retry action. A focused navigation keeps
the full run even when the compact list already contains its id.
[src: file: backend/src/workflows/collect_api_data_step.rs:683-704#source_id]
[src: file: backend/src/workflows/collect_api_data_step.rs#missing_required_api_keeps_its_alias_id_and_cause]
[src: file: frontend/src/components/workflows/LoadedRunDetail.tsx#needsDetail]
[src: file: frontend/src/pages/WorkflowsPage.tsx:1376-1386#focusedRun]

Rolling windows use the common run-anchored time grammar in source variables,
for example
`{{time.now|shift:-24h|tz:Europe/Paris|floor:hour|fmt:local_iso_ms}}`.
Every parallel source receives a clone of the same durable `started_at` anchor,
so one collection cannot straddle an hour boundary.

`TransformData` consumes one typed context value such as
`steps.collect.data`. Its recipe maps JSONPath sources to dotted output keys
with deterministic operations (`copy`, `count`, `sum`, `average`, `min`,
`max`, `first`, `last`) and optional scalar conversion. It executes no user
code and consumes no model tokens. The Workflow wizard previews the recipe on
mock or copied real JSON through the same backend function used at runtime.

The wizard provides a guided design loop for this pipeline. **Test all
sources** executes the collector once, displays the aggregate JSON and each
source's status, then keeps that result as an in-memory sample for every linked
`TransformData` step. The sample is deliberately not persisted with the
workflow because it may contain production data. In the transform editor, the
operator selects a previous step, clicks fields in the JSON tree to create
JSONPath mappings, and sees the deterministic output preview update. **Test
pipeline to here** refreshes the upstream collector and sample in one action.
Manual JSON remains available under an advanced disclosure for offline/mock
design.

Directly below a `CollectApiData` editor, the wizard also presents the two
normal continuations. **Add Transform** inserts a `TransformData` step directly
after the collector and binds `input_from` to its typed output. **Add Update a
Artifact** inserts a `PublishPageData` step with a replace write bound to that same
output. Inline help explains when the stable business contract of a transform
is preferable to publishing the lossless aggregate directly, and points users
to the Automation catalog for creating reusable Quick APIs and Quick Prompts.

The visual mapper exposes `sources` as business input and keeps collector
`meta` as diagnostic information in the collector preview. Its output panel is
not a mirror of all available data: it is the exact JSON produced by the active
mappings. The active mapping list makes that distinction explicit. **Use
complete sources** replaces the current recipe with one copy mapping per source,
which provides a clean reset when an operator wants the lossless aggregate.

This split keeps collection lossless and debuggable while allowing a compact,
stable Artifact contract. An Artifact can therefore change its presentation without
coupling the template to every upstream provider response.

## Agent and MCP authoring contract

The built-in Workflow Architect and the `kronn-internal` MCP expose the same
sixteen step types.
[src: file: backend/src/models/workflows.rs#StepType]
[src: file: backend/src/api/workflows.rs:2473]
HTTP agents reach the same five Artifact tools through their
native catalogue ([Native Artifact tools](../operations/native-page-tools.md)). For an Artifact pipeline, an agent must discover dependencies
before composing the workflow:

1. `qa_list` resolves every saved Quick API used by `CollectApiData`; `qe_list`
   resolves saved Quick Execs. For a missing CLI collector, the agent calls
   `qe_create_draft`, validates it with `qe_run`, references `quick_exec_id`,
   and adds its bare command to workflow `exec_allowlist`.
2. `page_list` resolves a shared Artifact destination. If none matches and the
   user authorized creation, `page_create` creates the HTML revision and named
   datasets first.
3. `workflow_step_schema` supplies the canonical `CollectApiData`,
   `TransformData`, and `PublishPageData` shapes.
4. `workflow_create_draft` persists the workflow disabled for human review.

`page_get` returns the current HTML, datasets, retained values, saved workflow
links and discussion links. `page_create` records the current Discussion as
`created_from` when the MCP session has one, accepts an explicit optional
Discussion id, and otherwise creates an unlinked Artifact from a host CLI. An empty
`datasets` array creates a standalone HTML Artifact and `initial` values create a
mock-backed design. `page_update_html`
replaces the complete document by creating an immutable revision; it never
changes dataset history. One call carries about 8 MiB of HTML at most (the
bridge's KT-1139 request limit, see HTML weight above); a write above 1 MiB
returns a `kronn_notice` asking the agent to optimize the Artifact. Artifacts are not a
`KRONN:BUNDLE_READY` category in this vertical, so an agent must never emit a
placeholder Artifact id or claim that a workflow bundle will create one.

A dataset's `initial` or `schema` that an agent sends as the JSON text of an
object or array is stored as that value, by `page_create` and `page_add_dataset`
in the native tools and the bridge alike; any other string stays a string. Stored
as text, a model's double-encoded rows would reach the Artifact as one string.
[src: file: backend/src/api/agent_page_tools.rs#unwrap_dataset_json_text]
[src: file: backend/scripts/disc-introspection-mcp.py#_unwrap_dataset_json_text]

## Scope sequence

1. Persistence, publication operations and provenance.
2. Sandboxed viewer and progressively revealed Artifacts navigation.
3. `PublishPageData` workflow step and Adobe end-to-end fixture.
4. Agent-assisted draft studio inside the Workflow wizard.
5. Reusable templates/components, email rendition and portable sharing.

Email reuses data contracts and logical components, not the same DOM: email
rendering is static and script-free, while the Artifact rendition may be interactive.
