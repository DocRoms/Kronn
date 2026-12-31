# Media generation (image / video)

Kronn can send an image or video request to [local ComfyUI](#local-comfyui-kt-1381)
or to a configured HTTP connection such as LiteLLM, NVIDIA or OpenRouter.
The text agent and the media model can run in different places. For a local
request from an agent, [select the connection explicitly](../operations/mcp-servers/kronn-internal.md#request-an-image-or-video-on-the-local-machine).
[src: file: backend/scripts/disc-introspection-mcp.py:11501-11521]

A workflow of your own, for 3D, sound or another model, is described in
[saved ComfyUI workflows](comfyui-workflows.md).

## Modalities, not tiers

A connection carries `economy_model` / `default_model` / `reasoning_model` for
text, and separately `image_model` / `video_model` for media. Media are a
different **axis**, not extra `ModelTier` variants: adding `Image` to the tier
enum would let a text step select "tier Image", and every tier match site would
have to grow a branch that means nothing.

`media_endpoint` overrides the host media is served from. NVIDIA needs it: its
connection stores `integrate.api.nvidia.com` while visual models answer on
`ai.api.nvidia.com`.

The slot gives the model, unless the caller names another one (`model`, KT-2755).
On ComfyUI, any installed file Kronn has a workflow for may be named. On a billed
source, only a model a person added to the connection's card may
(`media_allowed_models`, set by `PUT /api/media/usable-models`, refused to an agent):
nothing is billed on a model nobody chose. A model that may not run is refused with
those that may, never replaced, and `GET /api/media/usable-models` lists them. The
settings tuned for the slot stay with the slot's model; another one runs with the
defaults of its workflow. [src: file: backend/src/api/media_models.rs#choose]

The slots themselves are selected from the shared capability-bearing model
catalog after a successful connection test. OpenRouter is queried through its
three real catalog routes: chat (`/v1/models`), image
(`/v1/images/models`) and video (`/v1/videos/models`), and its `/v1/models`
entries carry `architecture.output_modalities` — real per-model evidence. The
Image picker only shows records confirmed with `image`; Video only records
confirmed with `video`. A formerly saved id that is no longer detected stays
visible as unavailable, but is neither presented nor persisted as a detected
capability.

NVIDIA's `/v1/models` carries none of that: every entry — image and video
models included — comes back shaped exactly like a chat model. Treating an
undeclared modality as "not media-capable" hid every real NVIDIA image/video
model behind a filter that was always empty (KT-531). The picker instead
reads catalog evidence per connection — `image_capability_known` /
`video_capability_known` on the test response, true only when
`output_modalities` was actually seen or a dedicated capability endpoint
answered — and renders one of three states, never a name/vendor/id-prefix
guess:

* **known** — filter strictly to the declared capability (OpenRouter, and any
  future provider whose catalog does the same);
* **unknown** — no modality evidence at all: show the full catalog behind an
  explicit warning, keep search and free-text entry, never touch a saved
  value;
* **unsupported** — the catalog does declare capabilities and none match: the
  slot has no compatible model, stated plainly instead of an empty dropdown.

## Not OpenAI-compatible

`MediaCodec` (`backend/src/agents/media_codec.rs`) is a separate trait from
`ChatCodec`, and its methods return **complete URLs** rather than a path
appended to one base, because the media host can differ from the chat host.

* OpenRouter images: `POST /api/v1/images`, synchronous, base64 in
  `data[].b64_json`.
* OpenRouter videos: `POST /api/v1/videos` answers `202` with a handle, then
  polling until `completed`, then a content URL.
* NVIDIA: its own visual routes, results under `data[]`.
* LiteLLM (KT-1214): images on the OpenAI route `/v1/images/generations`
  (`/v1/images` answers 404 on a LiteLLM proxy), OpenAI body only, answer
  `data[].b64_json` (or a `data:` URI in `url`). Measured on 2026-10-20 with
  `vertex_ai/gemini-3-pro-image`: `usage` carries tokens and no cost, so no
  cost is recorded — a `usage` without `cost` is never stored as 0. Source
  images and LiteLLM video are not measured yet; the former is refused.

Codec tests replay captured real payloads. Provider error text is kept but
bounded to 300 characters so a raw payload never reaches storage or the UI.

## Invariants that cost money

**A billable POST is never sent twice.** `submit_attempted_at` is stamped and
committed *before* the request leaves. If the process dies in flight, recovery
finds that mark with no handle and refuses to resubmit
(`MediaAction::RefuseUnsafeResume`): the provider may already be generating and
charging, and nothing afterwards can tell us whether the request arrived. An
explicit failure the human can retry beats a silent double charge.

**A claimed job is claimed once.** `media_jobs` reuses the `agent_resume_jobs`
pattern — due-selection, atomic claim, orphan reclaim — deliberately not the
delegated-task lifecycle, which assumes a worktree, a review and a commit.

**The deadline outranks everything.** `next_action` checks it first; an expired
job is settled and published explicitly, because an expired row stays `pending`
and `due()` would never surface it again.

**Cost is persisted verbatim.** `usage.cost` and `is_byok` from the provider,
for both modalities, never recomputed from a published rate — measured drift on
one clip: 0.0708932 USD billed against 0.0678 implied. BYOK bills zero here
while the real spend sits upstream, so the flag travels with the figure and
BYOK rows are excluded from estimates.

**Geometry is read from the produced file.** A "480p 16:9" request came back as
864×496, so the requested parameters describe nothing (`core/media_probe.rs`).

## Provider URLs are untrusted input

A completed generation answers with URLs we did not write. Every one goes
through `validate_asset_url` (`backend/src/agents/media_asset_url.rs`) before
being fetched:

* the configured endpoint's **origin** (scheme + host + port) is trusted as the
  operator's own choice, so a self-hosted `http://127.0.0.1:4000` keeps working
  — but only that port, not its neighbours;
* any other host must be `https`, on the standard port, not a raw IP, without
  userinfo, and vouched for by the codec's `asset_host_policy`;
* the policy separates `credentialed` hosts from `anonymous` ones: on
  pre-signed storage the URL *is* the authorisation and the Bearer is not
  attached.

An unknown asset host fails the job naming that host rather than fetching from
it silently.

## Where the asset lands

The asset is downloaded server-side and stored as a context file, so no signed
provider URL is ever handed to a browser. Each launch in an existing discussion
creates its own durable media anchor message. A caller-provided `message_id` is
a causal source (`reply_to_message_id`), not an anchor to reuse: concurrent
generations started from one prompt therefore keep distinct transcript
positions and run identities.

The file is stored like an upload. The copy the UI serves (`disk_path`) stays
in the project's main checkout under `.kronn/context-files/`, or in Kronn's data
dir without a project, so removing a worktree never deletes it. When the agent
runs elsewhere (a worktree, a project-less discussion's folder) it receives a
git-excluded copy under its own `.kronn/context-files/`, made at save time and
again when its prompt is built; a failed copy is logged and the original path
given instead. Assets stored before keep working.
[src: file: backend/src/core/context_files.rs#attachment_dirs_for]
[src: file: backend/src/core/context_files.rs#agent_readable_path]

The anchor is rendered as one media bubble whose state changes in place from
pending/running to success or failure. On success it shows the media itself,
fetched through the authenticated context-file endpoint as an object URL, and
offers a single action — opening that exact persisted asset in the canonical
Assets viewer. The shared run card's generic "open the run" link is suppressed
here: the card rebuilds its own model on every rehydration, so the suppression
is a prop of the card (`hideRunLink`), never an `href: null` the next
rehydration would overwrite. The Assets entry remains available when a
discussion has no file yet, because it is also the entry point for the first
generation.

The bubble shows what a reader asked for and nothing else: the raw job JSON is
folded behind a "Details" toggle, the price sits at the bottom right once
billed, and the only duration on screen is the length of a produced clip — a
picture has none, and an elapsed run time there read as "this media lasts 8s".
Every one of these rules is scoped to `kind === 'media'`; workflow and
quick-prompt cards keep their existing rendering.

Completion emits `ContextFilesChanged`, so an open discussion shows the asset
without a reload.

## Entry points

* `POST /api/media/generate`, `GET /api/media/jobs/{id}`,
  `POST /api/media/jobs/{id}/cancel`, `GET /api/media/costs`,
  `GET /api/media/estimate`.
* UI: the discussion's **Assets** panel has three tabs. **Tout** is the
  inventory (search, filters, viewer). **Creator** is the launcher (modality,
  connection, prompt, duration / resolution / ratio, soundtrack, estimated
  price); it is always offered, and with no media slot configured the form
  itself says so. **Editor** appears from the second clip on: it orders the
  clips and plays them as one film (see below).
* Agents: `media_generate` and `media_job_status`, by two independent routes —
  CLI agents through the `kronn-internal` MCP bridge, HTTP agents through the
  native orchestration catalogue
  [src: file: backend/src/api/agent_tools.rs:1455-1496#media_generate]. The bridge route came
  first; the native one closed the half of the fleet that could not reach it.
* A workflow Agent step on an HTTP or local agent has the same two tools since 0.15.3, through
  the same handler. Its asset lands in a room opened for the run (linked to it) and, when the
  job completes, as a file in the run artifacts directory; the step waits with
  `media_job_status` and `wait_secs`. Its references come from the run's scope only: an image of
  the step's room, a picture of the run's rooms or the project's discussions (a brand image a
  launch variable names), an earlier step's generation by job id or `artifact_path`, or a
  picture file inside the project (read through directory fds, never through a link, and judged
  a picture by its first bytes). Any discussion of the same project is a source, shared rooms
  included — to be revisited with KT-1235 (multi-account). Beside the limits of one request
  (6 billed, 24 local by default), a run is capped at 12 (`KRONN_WORKFLOW_MEDIA_JOBS_PER_RUN`, at most 100), and a
  dry-run Test generates nothing. See
  [HTTP agent capabilities](http-agent-capabilities.md).
* **The connection is optional (KT-686).** A generation names one, or names
  none and Kronn uses the only connection configured for that modality. When
  several can serve it, the request is refused with their names: choosing
  between two connections is choosing whose budget is spent, and Kronn never
  does that for a human. The answer says which connection was billed.
  Measured on six local models before and after: `gemma4:e2b` and `gemma4:e4b`
  called no tool at all and asked the human for an id they could not know —
  with the whole catalogue declared, `agent_list` among it. `connection_id`
  was the only parameter of `media_generate` with no description, and it was
  required; a model reads the schema and treats such a field as caller input.
  The same reasoning as `api_call`, whose config id became optional after a 4B
  model paired a plugin with another one's credentials. Omitting the id and
  naming it are the same intention, so they produce the same job: the v2
  idempotency digest excludes the connection on purpose.
* Discovery: an agent reads which modalities are available from the worker
  catalogue `agent_list` returns — one entry per configured model, absent when
  nothing is configured, so availability is never asserted on faith. With `detail`, each entry
  carries the same envelope the launcher reads (`capabilities`: durations,
  resolutions, ratios, frame positions), so an agent picks a duration the model
  named instead of discovering the list from a refusal.
* Publication goes through the single point
  `api::shared_runs::publish_media_job` — persisting the run and broadcasting
  it are inseparable, so a 100 s generation is visible while it runs.

### New discussion entry

New discussion exposes its media entry only when an external connection has a
configured image or video slot. Selecting the entry only mounts the existing
media form; it neither creates a room nor dispatches an agent. The form creates
a normal `no_agent` discussion at an explicit Generate click, then passes that
room to the existing generation endpoint. A successfully created room is kept
across a generation error, and the same idempotency key is retained for an
explicit identical retry; the UI never automatically repeats an ambiguous
billable request. `[src: file: frontend/src/components/NewDiscussionForm.tsx#createMediaDiscussion]`
`[src: file: frontend/src/components/MediaGenerateForm.tsx#submit]`
`[src: file: frontend/src/pages/DiscussionsPage.tsx#handleCreateMediaDiscussion]`

## What a model accepts, read rather than assumed

`GET /api/media/models?connection_id&modality` reads the provider's own
catalogue for the model configured on that connection, and the launcher offers
exactly what it names. The launcher used to offer 3 s and 1080p against
`bytedance/seedance-2.0-mini`, which accepts 4..15 s and 480p/720p only — two
billable clicks that could only come back rejected — while hiding three of the
seven ratios it does accept.

The two OpenRouter catalogues have different shapes: the video route is flat
(`supported_durations`, `supported_resolutions`, `supported_aspect_ratios`,
`supported_frame_images`, `generate_audio`), the image route nests typed
entries under `supported_parameters` (`aspect_ratio` as an enum,
`input_references` as a range). An unadvertised field stays empty and an empty
field means "do not offer it". A provider with no media catalogue at all
(NVIDIA serves none) leaves the launcher on its configured fallbacks rather
than emptying it. Answers are cached in memory for ten minutes.

A value the envelope explicitly excludes is refused at `/api/media/generate`,
with the list, before the provider is called — the same rule the reference-mode
preflight already applied, extended to duration, resolution and ratio. Silence
is never a refusal: an unreadable catalogue or a field the provider never
advertises leaves the submission to decide. Resolutions and ratios are compared
trimmed and case-insensitively, so a caller is never refused over `720P`.

The same read serves both surfaces. `agent_list` (shown with `detail`) sweeps every configured media
slot concurrently, each under its own 8 s window, and attaches what came back
[src: file: backend/src/api/orchestration.rs#bounded_media_capabilities]; the catalogue builder
itself stays pure and is handed the result, like the reachability and quota
preflights beside it. An envelope is attached only when the model it was read
for is still the configured one — a connection whose model changed between the
sweep and the build gets silence, never the previous model's durations. A
timeout or an unreadable catalogue leaves `capabilities` null rather than an
empty envelope, whose empty lists would read as "this model supports nothing".

Deliberately NOT stored in `model_catalog_entries` (KT-531): that table is a
catalogue of AGENT models, with provenance and tier assignment. These envelopes
are per provider model and volatile — a max duration changes without notice —
and persisting them would make a stale row authoritative over the provider.

## The recipe: what a generation ran with

`MediaRecipe` (model, seed, steps, guidance, sampler, size) is resolved once, when
the generation is accepted, and stored with the job in the same transaction. The
worker runs that recipe, so a setting changed while the job waits does not change
it; only a refused job that moves to a fallback gets a new one. The job view, the
run result and the library file all carry it.
[src: file: backend/src/api/media_recipe.rs#resolve]

`requested.seed` is what the caller chose; `recipe.seed` is what ran. On ComfyUI the
second always exists, so a good picture can be made again. A provider that draws its
own seed leaves it absent: Kronn never invents one.

A seed is refused before billing unless the source is known to take it
(`capabilities.seed`). Unlike a duration, silence is not left to the provider: a seed
it ignores returns a billed picture that cannot be made again.
[src: file: backend/src/api/media.rs#refuse_unusable_seed]

`negative_prompt` follows the same rule: refused where it would change nothing. No HTTP
adapter sends one, and a local workflow uses it only with guidance above 1, so the two
FLUX workflows refuse it. Absent, the workflow keeps its own text; empty, it avoids
nothing. [src: file: backend/src/core/comfyui.rs#takes_negative]

`seamless` asks for a texture whose edges continue into each other, on both axes. A
source says in its capabilities whether it can; the others refuse it and name the
models that can. In ComfyUI it takes two of its own nodes, which only some models read:
the two FLUX workflows are wrapped by them, while SDXL ignores one and only blurs the
seam with the other, so it refuses. A ComfyUI without these nodes is told so, and
nothing is installed. [src: file: backend/src/core/comfyui.rs#make_seamless]

## Several at once: one batch

`prompts`, in place of `prompt`, asks for one result per text with the same options.
The batch is written in one transaction: the limit is checked, then its message, its
row in `media_batches` and all its jobs, or nothing. Each job is an ordinary one, with
the next seed. [src: file: backend/src/api/media_batch.rs#launch]

* **Same call, same batch.** The id comes from the discussion and the key. A call sent
  again after a lost answer is answered before any check, even if a job failed since.
  Two identical texts are two results.
* **A few at a time.** Two jobs of a batch are with the source at once, in order, so
  Stop and a failure leave the rest unsent and free.
  [src: file: backend/src/db/media_jobs.rs#due]
* **A broken source is not fed.** When ComfyUI stops answering, or two results in a row
  fail, the rest is marked `not sent`. One bad picture alone stops nothing.
  [src: file: backend/src/db/media_batches.rs#hold_back]
* **One end.** The worker's loop closes a batch: contact sheet, then notice, then the
  mark. Neither two results landing together nor a restart gives a second notice.
  [src: file: backend/src/api/media_batch.rs#close_finished]
* **A command-line agent is told too.** Its request is written under its own session, so
  no joined agent takes it for a turn of the user. The end, of a batch or of a single
  generation, is one message addressed to that session, which its wait returns. Stop does
  not drop it. A session that left the discussion is not told: the results are there.
  [src: file: backend/src/api/shared_runs.rs#tell_cli_session]
* **Resume.** `resume_batch` asks again what is missing, never inside the request that
  started it. On a billed source, a job it accepted without ever saying it failed keeps
  its id there and is followed again, not sent: `source_failed` tells the two apart. A
  job sent without an answer is left out. A result cancelled alone stays cancelled.
  [src: file: backend/src/api/media_batch.rs#resume]

An agent's limits are reserved in the transaction that writes the jobs. A native agent
is counted by human request. A command-line agent's requests cannot be told apart, so
what it has unfinished in the discussion is counted instead.
[src: file: backend/src/api/media_request_guard.rs#reserve]

## When the source cannot answer: fallback, then a person

Only a refusal that came before the source accepted the job is handed over: a
generation it may be producing is never sent twice. An error while asking how it goes
(a rate limit, a refused key) is noted and asked again: only a status saying the
generation failed ends it.
[src: file: backend/src/agents/media_runner.rs#hand_over]

* **A configured fallback** is followed, billed or not, when it takes everything that
  was asked: seed, text to avoid, seamless, source pictures, and the model when the
  caller named one. The checks are those of a new request on that source. What it lacks
  is written in the job's error. A transparent background always stays.
  [src: file: backend/src/api/media_offer.rs#taken_over]
* **The billed limit applies again** when a job moves: a list of 24 free pictures does
  not become a bill of 24. Without a request to count against, as from a command line,
  everything asked in the room within the same hour counts, finished or not.
  [src: file: backend/src/api/media_request_guard.rs#within_limits]
* **Otherwise a person is asked**, once per job or per batch, with each source that
  could do it, its model and a price taken from past generations, or none. The answer
  route refuses agents, and declining changes nothing. It names that very question: an
  old screen cannot accept a newer one.
  [src: file: backend/src/api/media_offer.rs#answer]

`moved_from` lists the sources that could not serve it, next to the one that did.

## Chaining a clip into the next one

A reference is always a picture, so continuing a clip means passing that clip's
last image. Kronn cannot produce it: the clips these providers return are H.264
High profile, and the pure-Rust decoder available server-side reads nine frames
out of ninety-seven before failing — an extractor written without that check
would return the ninth frame as "the last image", sharp and wrong (KT-550,
spike kept in `.kronn/research/kt550-frame-spike/`). ffmpeg is on neither the
machine nor the repo.

The browser decodes them without trouble, so KT-556 puts the extraction in the
viewer: the reader keeps the last image from the Assets carousel and it lands in
the room as an ordinary context file. An agent cannot do this on its own, so
every surface that could mislead it now says who to ask — the `media_generate`
declarations on both routes, the `tool_manual({tool: "media_generate"})` page,
and the refusal returned when a clip id is passed as a reference.

Not to be confused with `reference_mode: "last_frame"`, which is a generation
constraint — the new clip must END on the picture supplied — and not an
extraction.

## Generating from images already in the room

The Assets carousel may hand its currently viewed image to the existing media
form for a compatible configured slot. This is an explicit handoff: it closes
the viewer and switches to the Creator tab with the source attached, but never
starts a generation on its own. Until the selected model's input capability resolves,
the preserved source blocks submission rather than being silently downgraded
to a text-only paid request.

A video may start from — or end on — a picture the discussion already holds,
and an image may be drawn from several of them. The request names them by
context-file id (`reference_asset_ids`) plus a mode (`first_frame`,
`last_frame`, `reference`); it never carries a path or a URL, so neither a
browser nor an agent learns where a file lives or can point a generation
outside the room. The single-id form is still accepted and still read on jobs
recorded before several pictures were possible; it is never written again.

Everything is checked before anything durable is written and long before the
provider is paid: the asset exists, belongs to THIS discussion, is an image
with stored bytes whose first bytes are a PNG, JPEG, WebP or GIF, is under the
12 MB per-file ceiling (64 MB for all the sources of one request), and its mode
is one the model advertises. A refused request leaves no anchor message and no
job. An unknown visual-reference limit requires an explicit model-scoped declaration
in Config before source images can be queued; an explicit zero refuses them.
An unreadable catalogue is "unknown", never "no": it is not cached, a frame
request goes to the provider as before, and a visual-reference request is
refused naming the unreadable catalogue.
[src: file: backend/src/api/media.rs#resolve_references]

Only the id is persisted, in `media_jobs.params_json`. The worker re-reads the
file on each attempt, so a job resumed after a restart uses the same picture
and one that left the discussion in between fails the job instead of reaching
the provider stripped of what made it the requested generation.

The images travel to the provider as `data:` payloads. Kronn listens on
127.0.0.1: there is no URL a provider could fetch, and publishing one would
hand a private file to the internet. The documented shapes are
`frame_images: [{type, image_url: {url}, frame_type}]` on the video route and
`input_references: [{type, image_url: {url}}]` on the image one — the same
object without the frame. Order is preserved: providers weigh references by
position.

How many references an image model takes is its own: the catalogue states it
as a range and it runs from 1 to 16 across the models, so the form offers what
each one advertises and the request is refused above a stated maximum. An unknown count is shown as unknown. A configured count can supply that
missing declaration, but cannot exceed a known provider/workflow ceiling or
enable a transport the adapter does not implement.
[src: file: backend/src/api/media_reference_settings.rs#resolve]

The finished result states what it was built on: the run projection echoes the
source ids and the mode, and the bubble shows a line — "starts on an image of
this discussion" — whose links open those pictures in the viewer. Ids, resolved
through the discussion's own files; a mode the reader cannot name is dropped
rather than labelled with an invented word.

## Taking the last frame of a clip

A clip's last picture is extracted in the BROWSER, from the viewer's own
player, and uploaded as a context file of the discussion — from there it is a
starting picture like any other. The backend cannot do this: the clips these
providers return are H.264 profile 100, which the pure-Rust decoder reads for 9
frames out of 97, and ffmpeg is on neither the machine nor the repo. The
browser decodes them, and the action only ever runs from a click in the viewer,
so the element that already succeeds does the work — with no dependency and no
divergence between Docker, Tauri, macOS, Linux, Windows and WSL.

The extraction proves it decoded something — non-zero dimensions and a
non-uniform canvas — and fails with a sentence otherwise. A clip that genuinely
ends on a fade to black is refused too: a visible refusal costs a retry, while
a black rectangle passed off as the last frame is paid for as the starting
picture of the next generation.

The HTTP video adapters currently refuse visual references: their implemented
contract carries input frames. ComfyUI Wan VACE has a separate workflow that
accepts multiple visual references. A count declaration alone does not add
that transport to an HTTP adapter.
[src: file: backend/src/api/media_reference_settings.rs#resolve]

A frame on
the image route is refused symmetrically: an illustration has no first or last
one, and demoting the request to a plain reference would bill a generation
nobody asked for. Several images for one frame are refused whether or not a
catalogue answered, since keeping one of them silently is the same charge for
something else. NVIDIA refuses source images naming what is missing, because
neither its image-to-video nor its reference contract has been measured here
and an invented payload would be billed on a supposition.

## The soundtrack is a decision, never a default

Providers add audio to a video unless told otherwise. `generate_audio` reaches
them through `MediaParams`, but an absent field left that decision to the
provider — which is how a clip came back refused for audio copyright with
nothing in the request to explain it. Both callers now state the value they
mean: the form sends it for every video, and `media_generate` fills in `true`
when the agent says nothing, with the default written in the tool description
so an agent knows it can ask for silence. An image is never asked the question.

Media spend is its own counter: a generation is billed per image or per second
and its usage payload carries no token count at all, so folding it into the
token counters would report zero tokens against real spend.

## Playing the clips as one film

A video model produces clips of a few seconds, so a longer film is several
clips played back to back. The Editor tab of the Assets panel says which clips
make the film, in what order, and plays them through.

* **The order belongs to the discussion.** `discussion_video_sequences` keeps,
  per discussion, the ordered list of context-file ids that make the film
  (migration 182) and the list of clips set aside from it (migration 183),
  read and replaced together through
  `GET` / `PUT /api/discussions/{id}/video-sequence`. A write is refused when
  it names a file of another discussion, or the same clip twice, in either
  list. A deleted clip drops out when the order is read, not when it is
  deleted, so a deletion never needs to know about the sequence.
  [src: file: backend/src/db/discussion_video_sequences.rs#get] [src: file: backend/src/db/discussion_video_sequences.rs#set]
* **A new clip joins the film, at the end.** Clips nobody has placed yet
  follow the arranged ones, oldest first: clips are generated one after the
  other, so the order they were made in is the film's default. A clip that
  has nothing to do with the film is dragged to "Hors version finale", or
  taken out with its button: it stays in the discussion and is not played,
  until it is put back.
  [src: file: frontend/src/lib/videoSequence.ts#orderVideos]
* **Every move is saved at once.** Drag-and-drop or the buttons send both
  lists; a refusal is shown in place, and the list keeps the order on screen.
  While a clip is dragged, a line between two rows shows where it will land
  (the upper half of a row points above it, the lower half below), and none
  is drawn where the clip would not move.
  [src: file: frontend/src/components/VideoSequenceEditor.tsx#move] [src: file: frontend/src/lib/videoSequence.ts#slotForGap]
* **Each clip shows its first frame.** The thumbnail is the clip itself,
  paused near its start, fetched once its row is on screen. The bytes are
  fetched once per clip and shared with the player.
* **Each clip shows its length and price, and the film its totals.** A
  generated clip's provenance (`ContextFile.ai_generation`) carries the length
  read from the file's header (`media_jobs.rendered_duration_ms`) and the price
  the provider declared (`media_jobs.cost_usd`, with `is_byok`). An uploaded
  clip's length is read by the browser from the clip itself. The totals count
  only the clips of the film. A clip with no declared price, an upload, or one
  billed on the user's own key is not added: the total says how many were left
  out rather than counting them as free.
  [src: file: frontend/src/lib/videoSequence.ts#clipDurationMs]
* **"Lire la version finale" plays, it does not render.** A full-screen player
  shows each clip of the film in order and starts the next one when the
  current one ends,
  fetching the following clip while the current one plays. A clip that cannot
  be loaded is announced with a button to skip it. No file is produced:
  cutting and exporting a single video are separate work.
  [src: file: frontend/src/components/VideoSequenceEditor.tsx#SequencePlayer] [src: file: frontend/src/components/VideoSequenceEditor.tsx:523-527#clipUnavailable]

## Local ComfyUI (KT-1381)

A local ComfyUI is a media source like a connection, but never a row of
`external_api_connections`: a row would make it a chat agent and a mention
target. Config › Agents › Local holds a ComfyUI card next to Ollama (server
state, installed models, an Image and a Video picker) that saves `[comfyui]`
in config.toml. While a slot is set, `local_connection` builds an in-memory
connection with the reserved id `local:comfyui` (alias `comfyui`, no
credential, no text tier), and every media path resolves it: generation and
its preflights, `/api/media/models`, the estimate, the worker, the bridge
guard and the `agent_list` catalogue.
[src: file: backend/src/api/comfyui.rs#local_connection]
[src: file: backend/src/api/orchestration.rs#with_local_media_source]

ComfyUI runs a node graph, so a model is usable only when Kronn has a
compatible integrated workflow for its family (FLUX.1 schnell, SDXL such as
RealVisXL, FLUX.2 Klein 4B distilled, Wan 2.1 text-to-video, or Wan VACE). The family comes from the architecture a checkpoint's
header declares (FLUX.1 schnell, any SDXL base), else from its exact file
name in the measured list — never from what a name suggests. Anything else is
listed on the card, disabled, until the user picks the workflow it runs with:
that choice is saved per file under `model_families` and wins over detection.
The family validated when the image slot is chosen is saved with it
(`image_family`), so a job never depends on reading the header again.
A Wan job also needs its text encoder and VAE; one missing is refused before
submission.
[src: file: backend/src/core/comfyui.rs#family_of]

Nothing on the card assumes one machine. The server address (default
`http://127.0.0.1:8188`, `host.docker.internal` from Docker) and the install
folder checked when the server is down (default `~/ComfyUI-Installs`, Comfy
Desktop's) are settings. Each slot keeps optional steps, guidance, sampler and
scheduler overrides; an empty field uses the family's measured default, and
the sampler lists come from the running ComfyUI's `/object_info/KSampler`.
[src: file: backend/src/api/comfyui.rs#install_dir]
[src: file: backend/src/api/comfyui.rs#set_settings]
[src: file: backend/src/core/comfyui.rs#settings]

Images are queued like videos: `POST /prompt` records ComfyUI's prompt id as
the provider handle, `/history/<id>` is polled, and the file is fetched from
`/view` on the configured origin. A local job stores no cost, so it never
enters an estimate or the spend; the Creator form says it costs nothing.
Source images use the integrated workflows described below. A job queued
with sources is refused, not uploaded, when the configured ComfyUI address
changed before its submission.

A local job fails with a sentence instead of waiting for its deadline:
ComfyUI not answering before a submission, a prompt it no longer holds in its
history or queue (restarted, queue cleared), or a job finished without an
output file. Since nothing is billed, a submission whose handle was lost is
simply sent again. Its deadline is 90 min (video is slow on a laptop GPU), and
a job that times out or is cancelled is cancelled on ComfyUI by its id
(`POST /api/jobs/<id>/cancel`, atomic). A ComfyUI without that route only
gets a queued prompt deleted by id; a rendering one is left to finish, never
interrupted globally (`/interrupt` without an id stops whatever runs), and the
job says so. Measurements: `docs/research/comfyui-local-media-2026-10-19.md`.

The card also offers measured models to download (RealVisXL V5, FLUX.1
schnell, the Wan 2.1 1.3B pack), like the Ollama suggestions. Files go to the
first model folder ComfyUI reports (`/internal/folder_paths`) that lies
inside the install folder, symlinks resolved, and only when the address is
this machine (loopback): a remote ComfyUI never chooses where Kronn writes.
The folder is then opened from the install folder's handle, one directory
at a time with `O_NOFOLLOW` (a link anywhere below the install folder, or
`..`, is refused), held to the end of the download, and every file operation
is relative to it (`core::model_dir`): a `.part` that is a symbolic or hard link is
removed, never written through; an opened file is checked (regular, one link)
before any byte is written; the hashed file is the one renamed. Each file
comes from a pinned Hugging Face revision, resumes only from a
`Content-Range` that continues the `.part` exactly, never grows past its
size, and is installed only once its size and SHA-256 match; one pull holds a
file at a time, and disk space is checked first. From Docker those folders
are the host's, and Windows has no such handle here, so there the card only
links to Hugging Face.
[src: file: backend/src/agents/media_codec.rs#ComfyUiMediaCodec]
[src: file: backend/src/agents/media_runner.rs#advance_local_comfyui]


## Configurable source-image limits (KT-1403)

Config exposes a reference limit beside each saved image/video model, including
ComfyUI. Empty restores automatic detection; zero disables visual references;
a positive number declares an unknown limit or lowers an advertised maximum.
The declaration is persisted for the connection, normalized media endpoint,
model, modality and integrated workflow. Changing any of those identities does
not transfer the declaration. The effective capability includes its provenance,
advertised/configured maxima and a dependency or transport blocker when needed.
The Creator, `agent_list` and generation preflight use that same envelope.
[src: file: backend/src/api/media_reference_settings.rs#resolve]
[src: file: backend/src/api/media_reference_settings.rs#set_limit]

`PUT /api/media/models` takes `connection_id`, the current `model`, `modality`
and `max_input_references` (null for automatic, integer 0–64 otherwise). It
rejects a stale model and a limit above the provider/workflow ceiling. The
Creator retains references when switching to a narrower model and requires
explicit removal of excess sources; it supports ordering and removal for both
output modalities. First/last-frame modes retain their single-image meaning.
[src: file: backend/src/api/media_reference_settings.rs#set_limit]
[src: file: frontend/src/components/MediaGenerateForm.tsx:660]

ComfyUI reference paths:

| Workflow | Integrated limit | Additional files / nodes |
| --- | --- | --- |
| SDXL img2img | 1 | `LoadImage` → `VAEEncode` → sampler latent; configurable denoise below 1 (default 0.55) |
| FLUX schnell + Redux | 3 | `style_models/flux1-redux-dev.safetensors`, `clip_vision/sigclip_vision_patch14_384.safetensors`; one vision encode and style conditioning application per source |
| FLUX.2 Klein 4B distilled | 4 | `diffusion_models/flux-2-klein-4b.safetensors`, `text_encoders/qwen_3_4b.safetensors`, `vae/flux2-vae.safetensors`; one `LoadImage` → resize → `VAEEncode` per source, with chained `ReferenceLatent` conditioning |
| Wan 2.1 VACE | 3 | VACE diffusion weights, Wan text encoder and VAE; one `WanVaceToVideo` per source, chained conditioning, then `TrimVideoLatent` |

These are limits of Kronn's integrated graphs, not universal limits of the model
families. The preflight probes the required nodes and model files. A missing
dependency makes the effective count zero with an actionable reason; increasing
the configured count cannot remove that blocker.
[src: file: backend/src/api/comfyui.rs#reference_capabilities]

Klein uses separate diffusion weights rather than an all-in-one checkpoint;
model selection follows the family/modality, not the folder's historical image
or video label. Its default graph uses four Euler steps, CFG 1 and
`Flux2Scheduler`; choosing another scheduler uses `BasicScheduler`. Source
order is preserved on both conditioning branches. Its integration tests use a
mock ComfyUI and a node-input contract captured from ComfyUI 0.42.1.
`ImageScaleToTotalPixels` requires `resolution_steps`: workflow-template widget
positions do not supply API field names. Check `/object_info/<node>` when
constructing a graph. Successful local discussion generation and visual
assessment remain pending; the initial user attempt uploaded all three sources
but was rejected because this input was misnamed, before the correction.
[src: file: backend/src/core/comfyui_klein.rs#workflow]
[src: file: backend/tests/fixtures/comfyui-klein-nodes-0.42.1.json:65]
[src: file: backend/tests/support/api_media_references.rs#comfyui_three_sources_survive_a_slot_change_between_the_api_and_worker]
[src: url: https://docs.comfy.org/tutorials/flux/flux-2-klein]
[src: user: 2026-10-26: install-and-configure-only-before-user-discussion-test]

Kronn uploads every source via `/upload/image` under stable job-specific names,
then builds the graph itself. Adding a node to a different workflow open in the
ComfyUI browser does not alter Kronn's submitted graph. New reference jobs keep
the accepted endpoint, family and generation settings across queueing and
retries. The original source ids and mode remain the result provenance.
[src: file: backend/src/models/media.rs#ComfyReferenceContext]
[src: file: backend/src/agents/media_runner.rs#advance_local_comfyui]
[src: file: backend/src/agents/media_runner.rs#upload_comfyui_references]

The official [Redux examples](https://comfyanonymous.github.io/ComfyUI_examples/flux/#redux)
show the model files and conditioning nodes; the [Wan VACE examples](https://comfyanonymous.github.io/ComfyUI_examples/wan/#vace-reference-image-to-video)
show reference video conditioning. Redux's official weight repository requires
its own Hugging Face access; Kronn does not accept license conditions or bypass
that access requirement.
[src: url: https://comfyanonymous.github.io/ComfyUI_examples/flux/#redux]
[src: url: https://comfyanonymous.github.io/ComfyUI_examples/wan/#vace-reference-image-to-video]

An opt-in integration recipe exercises Kronn's generation API and real worker,
saves the result, job receipt and ComfyUI history, and checks that three source
nodes survive into the executed graph. It is ignored during normal CI because
it needs the corresponding installed weights and real GPU time. Set
`KRONN_REFERENCE_RECIPE_DIR` to a folder containing `a.png`, `b.png`, `c.png`,
`KRONN_REFERENCE_RECIPE_MODALITY` to `image` or `video`, and optionally
`KRONN_REFERENCE_RECIPE_ENDPOINT` (default `http://127.0.0.1:8188`). Then run:

```sh
cargo test --manifest-path backend/Cargo.toml --test it live_comfyui_three_reference_recipe -- --ignored --nocapture
```

The recipe uses a separate test database and does not change the live Kronn
configuration. Its image and video results must be assessed separately; passing
a graph/transport unit test is not evidence of a successful model generation.
[src: file: backend/tests/support/api_media_references.rs#live_comfyui_three_reference_recipe]
