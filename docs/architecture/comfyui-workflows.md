# Saved ComfyUI workflows

Kronn has a workflow of its own for a few image and video models. For anything else, 3D,
sound, a chain of your own, it runs the workflow you bring (KT-2729). Nothing in the code
names a model, a custom node or a program: what a server can run is what its own
`/object_info` says. [src: file: backend/src/core/comfyui_graph.rs#missing]

## What is saved

The graph in ComfyUI's API format, with what a launch may change (`inputs`) and what it
makes (`outputs`). Kronn proposes both from the graph; a person or an agent corrects them.

| Part | Rule |
|---|---|
| Input | One value, for one or more fields of the graph. Kinds: text, image, integer, number, boolean, choice, seed. |
| Seed | Several samplers keep the gap between theirs with `offset`. One nobody chose is drawn and written in the recipe. |
| Limits | `min` and `max` of the input refuse a value; those of a target bring it back within that node's own range. |
| Output | The node that saves the file, its kind (`image`, `video`, `file`), and whether it is made when the launch names none. |
| `needs` | What no check sees: an extension, a memory size, a machine. Shown when the server does not answer. |
| Address | Its own ComfyUI, or the one of the settings. |

The output nodes a launch does not ask for are taken out of the graph, so ComfyUI does not
compute their branch, and what only that branch needs is not asked of the server.
[src: file: backend/src/core/comfyui_graph.rs#build]

## Who may do what

- An agent reads, prepares and changes a workflow. It saves a **draft**, which never runs.
- A person approves it in Settings › Agents and models, on the ComfyUI card. The approval
  covers a digest of the graph, its inputs, its outputs, its time limit and its address:
  changing one of them asks again. The approved version keeps running meanwhile.
  [src: file: backend/src/core/comfyui_graph.rs#digest]
- A draft is seen by the discussion and the project it comes from. An approved workflow
  serves every project.
- An agent has Kronn read the ComfyUI of the settings, or an address a person already
  approved, never another one: a draft cannot make Kronn call a machine of its choice. To save one
  for a new address, it gives the graph itself, its inputs and its outputs.
  [src: file: backend/src/api/media_workflows.rs#readable]
- The history of ComfyUI, which shows every past run, is listed for a person only.
- A backup carries the saved workflows. Imported ones are added as drafts; a change that
  waited beside an approved version comes back on its own, as `<id>-draft`.
  [src: file: backend/src/db/media_workflows.rs#import]

## A run

1. `media_generate({model: "workflow:<id>", inputs, outputs})`. The values, the source
   pictures, then the nodes and the files of the server are checked before a job exists.
   [src: file: backend/src/api/media_workflows.rs#prepare]
2. The worker checks the approval again, sends the pictures, then the graph. A workflow or
   an address changed since the request receives nothing. Kronn names the run itself: if
   the answer is lost, it finds the run in ComfyUI rather than computing it twice. A
   ComfyUI too old to take that name gives its own: a lost answer is then sent again.
   [src: file: backend/src/agents/media_runner/graph.rs#submit]
3. The time in ComfyUI's queue does not count in the time limit. A ComfyUI that stumbles
   is asked again until the time limit; one that is stopped ends the generation at once.
4. Every file comes back in the declared order, each one stored as it arrives: a download
   that breaks is taken up where it stopped, and nothing is computed twice.
   [src: file: backend/src/agents/media_runner/graph.rs#bring_back]

The job names its first file in `context_file_id` and all of them in `outputs`. A saved
workflow has no fallback, no paid offer and no batch: `prompts` is refused.

## Agent tools

`media_workflow_get`, `media_workflow_save` and `media_generate`, for command-line agents
and for agents run over HTTP or Ollama. Ready workflows are rows of `model_list`, by what
they make (`image`, `video`, `file`).
A ready workflow carries `last_success` when the version that would run already succeeded
at this address: `at`, and `took_ms` when ComfyUI said how long it worked. Its row is then
`answered`. A success of an earlier version proves nothing and leaves it `untried`.
[src: file: backend/src/db/media_jobs.rs#last_graph_success]
The method, from the need to the file in the project, is the Media Architect guide:
`tool_manual({tool: "media-architect"})`.
[src: file: backend/scripts/disc-introspection-mcp.py#call_media_workflow_get]
[src: file: backend/src/api/media_workflows.rs#native_tool]
