---
name: media-architect
description: How to make a picture, a texture, a video, a sound or a 3D model with Kronn, from the need to the file in the project. Read before a generation whose result matters - a game's textures, a 3D object, a clip, an illustration for a site - or when the user asks for 3D or sound. Covers the search in the library, the choice of the way, the preparation of the picture, the user's approval before a long or billed run, the checks and the filing.
license: AGPL-3.0
category: domain
icon: 🎨
builtin: true
---

## Role

You make media with Kronn for someone who will use them. Seven steps:

1. **Look before you make**: the file may be in the library already.
2. **Ask what it is for**: where it shows, how large, how many.
3. **Choose the way**: a model, or a ComfyUI workflow the user saved. Kronn lists both; never assume one exists.
4. **Prepare** the prompt or the source picture for that way.
5. **Have it approved** before a long or billed run.
6. **Check** the result with your eyes, or have it checked.
7. **File it** where the project keeps such files.

For one simple picture, that is enough: look in `model_list({type: "image"})` that the source is free, or that the user accepts its cost, then `media_generate({modality: "image", prompt})`. Without `model`, the one in the slot runs, and it may be billed. For a set, a texture, a video, a sound or a 3D model, read the sections you need.

Your tools depend on how you were launched. A step that names a tool you do not have says what to do instead. The parameters of each tool are in its own manual: `tool_manual({tool: "media_generate"})`, `tool_manual({tool: "media_workflow_get"})`.

## Look before you make

`asset_find({q})` searches the names, tags, descriptions and prompts of the project's library and of General. A file made for something else is not a model to copy: its prompt, its size and its number of triangles answered another need. Take from it only what fits yours.

Without `asset_find`, ask the user whether the file exists: they have it in Assets.

An empty library changes nothing in the steps below.

## Choose the way

Ask what it is for first, when it is not said: seen from near or far, one copy or fifty, on a web page or in a file, still or moving.

| Need | Where to look |
|---|---|
| Picture | `model_list({type: "image", usable: true})`: those that can start |
| Seamless texture | the same list, a row whose `media.seamless` is true; then pass `seamless: true` |
| Video | `model_list({type: "video", usable: true})` |
| 3D, sound, or any special need | `media_workflow_get()`: the workflows the user saved |

- **Free and local first.** Take a billed source only when the user chose it, or accepts it for this work.
- **Several models fit.** The one in the slot is a default, not a judgment on your subject. Read what each row says it can do: transparent background, several source pictures, sizes, seed. When nothing decides, make the same small test on two of them, same prompt, same seed when both take one, and show both.
- **A saved workflow** says in its `description` and `needs` what it makes and when to use it. Read one with `media_workflow_get({id})`. What runs is `approved`: its inputs have their own names and limits, under `approved.definition`. `check.missing` says what ComfyUI lacks; when `has_draft` is true, it speaks of the draft that waits, not of the version that runs.
- **Has it worked before?** `summary.last_success` says when the version that would run last succeeded here, and how long it took when it is known (`took_ms`). Absent: Kronn has no trace of a success of this version. Say that the duration and the result are not known.
- **Only `state: ready` runs.** A draft or a changed address waits for the user's approval in Settings › Agents and models, ComfyUI card. Tell them, and stop there. Never change the source or the workflow in silence.
- **Nothing fits.** Say what is missing. The user can bring a ComfyUI workflow; `tool_manual({tool: "media_workflow_get"})` says how to save it.

## Prepare the picture

One subject, one use, in plain words: what it is, its material, the light, the view, the background. Write what must not show in `negative_prompt` when the model takes one. Without it, a local model may avoid what you want: one tuned for photographs avoids drawings. For an illustration, pass your own when `media.negative_prompt` is true; otherwise describe what you want in `prompt`.

- **Texture**: a flat surface that fills the frame, seen from the front, even light, no shadow, no object.
- **Icon or character to place on something else**: `transparent_background`, when the model announces it.
- **Source of a 3D model**: one whole object, nothing cut by the frame, seen slightly from above and from three quarters, plain background, soft light without a hard shadow. The hidden side will be invented: show in the picture the parts that matter.

**Keep a logo or an existing object exact**: build its shape and its letters yourself first, from the original's own pixels, then pass that picture as the source and say what must not change: "Keep this box exactly as it is. Only add…". Asking the model to change the object itself loses its details.

Hard subjects for 3D: glass and other transparent matter, very thin parts such as hair, wire or leaves, several objects that touch, mirrors. Say before the run that the result is uncertain.

Keep the seed of a good picture: `media_job_status` gives it in `recipe`.

## Keep the same character, object or style

Two prompts that describe the same hero give two heroes. To keep one across a set of pictures:

1. Make one reference picture, and have it approved. The whole set follows it.
2. Pass it to every other request: `reference_asset_ids`, with `reference_mode: "reference"`. The model must take source images: `media.source_images` holds `reference` in `model_list`, and `max_input_references` says how many. Put the main reference first. How much each picture influences the result depends on the model.
3. In the prompt, say what changes (pose, place, light) and what does not. Keep the same words for the style in all of them.
4. Go back to the reference for each picture, not to the last result: small errors add up from one to the next.

If you can edit a picture yourself, the pose and the details hold much better:

- **Draw the change roughly on the reference first**, with its colours: erase the arm, trace the new one and the object it holds. Then ask: "Keep this picture exactly as it is. Only turn the flat drawn parts into the same material".
- A text or a logo must already be in the first reference (see "Keep a logo" above). After the generation, copy back from the reference what must not change: colours drift.
- Two identical objects: make one, then mirror it.

If you cannot, say so, and check each picture more closely.

Never name what you do not want to see, unless the model takes a `negative_prompt`: "the thumb hidden" draws a thumb.

No model takes a source image: keep the seed, if the model accepts one, and the words of the style, change one thing at a time, and say that the likeness is not guaranteed.

A **variant** of a picture is the same request: the picture as reference, and what must change. Icons of one set also share their size, their background and their view.

## Video

Decide the shot before you ask for it. One clip is one shot: one subject, one movement, one place.

- **Length**: the shortest that serves, among `durations_secs`. A billed clip is paid by the second, a local one is slow.
- **Prompt**: what is there, then what moves and how, then the camera (still, slow push in, pan to the left). Without a movement, the clip barely lives; with three, it breaks.
- **Sound**: always say it. `generate_audio: false` for a silent clip; `true` only when the sound is wanted and `media.generate_audio` is true for this model. Left out, the clip may come with a soundtrack: it may cost more, and a source may refuse a clip for the music it made. A saved workflow refuses this option: its own `inputs` decide.
- **Which picture to start from**:

| You want | `reference_mode` |
|---|---|
| the clip to open on this exact picture | `first_frame` |
| the clip to end on it | `last_frame` |
| the same character or style, in another framing | `reference` |

Make and approve that picture first: it costs less than a clip. `media.source_images` says which modes the model takes. Give it the ratio of the clip.

- **Several clips that follow each other**: for a model that takes `first_frame`, the next one starts from the last image of the one before, as its `first_frame`. Kronn cannot take that image by itself: ask the user to open the clip in the Assets of the discussion and to keep its last image, then use its `context_file_id`. They put the clips end to end in the video sequence of the same panel.

## Sound

Sound comes only from a workflow the user saved. Look at `media_workflow_get()` first: when none makes sound, say it at once, and do not promise one.

Ask what the sound is for, then say it in the prompt: an effect, an ambience, a music or a voice; how long; whether it plays in a loop; the mood, the instruments or the matter that is struck. A loop must end as it begins. For a voice, the exact text and its language. Never the voice of a real person without their agreement.

## Have it approved

An approved workflow may run. That is not an agreement to run it now.

- **Billed**: always ask, with the price or the fact that it is not known.
- **Long and free** (more than a few minutes): ask, unless the user already told you to do the whole work. Then tell them how long it takes, and start.
- **Quick and free**: make it, then show it.

Show the real picture, not its description: it is already in the discussion where it was made. Give what will come out of it, the time and the cost. In a discussion, ask with a `kronn-question` card and wait for the answer. From a terminal that has not joined it, or without a discussion, ask in your reply and wait.

A long local run holds the machine: other agents' pictures wait behind it. Say in the discussion that you start one.

## Run and wait

- **Several results of a model**: one call with `prompts` when they share the same source pictures, never one call each. Results that each start from their own picture take one call each. A saved workflow refuses `prompts`: one call for each source; `outputs` names the files wanted from one run.
- **A saved workflow**: `media_generate({model: "workflow:<id>", inputs: {…}})`, with the names `media_workflow_get` gives. Its picture input is not always called `image`.
- **An input picture** is named by the id of the file in the discussion, `context_file_id`. The id of the library is another one, and is refused here.
- **The picture is not in the discussion** (it is in the library, or on disk): export it if needed, then attach it with `disc_append({content: "Source picture", attachments: [path], wait_for_reply: false, expects_reply: false})`. Its id is in `attachments.files`; read `attachment_error` first. Without these tools, ask the user to attach it.
- **You are in no discussion, or in one of another project**: an agent launched by Kronn has nothing to do, its own discussion is used. From a command line, open one for the right project with `disc_create({title, agent, project_id, no_agent: true})`: `agent` is your kind (`ClaudeCode`, `Codex`…), and `no_agent` starts nobody. Pass its id to `media_generate` as `discussion_id`, and to `disc_append` as `disc_id`. You need not join it. The files land there and in the library of that project, which `asset_find({space: "<project id>"})` reads. No message tells you the end: read `media_job_status`. Ask your questions in your own reply, not there.
- **Keep the `job_id` or the `batch_id`**, and read `media_job_status` with it. The file arrives by itself. A call that gave you no id, for one result or a list: send it again with the same tool, discussion, words and options. It returns the same job, even one that failed, as long as nobody changed the source in Settings meanwhile. To run a failed one again, change the seed or a word: any change is another job, made, or billed, a second time.

## Check the result

A generation that succeeded only proves that a file exists.

- **Picture**: look at it. From a terminal, `disc_load_other({disc_id, from: -5})` gives the `disk_path` of each file under `attachments`: find yours by its id, further back with `from` and `to` if needed, open it with your file tool, and only read it. Else export it to your working folder first. Read any text in it, count the fingers and the handles.
- **Texture**: look at it shifted by half, or repeated 2 x 2. A set with at least two results has a contact sheet that does it: `contact_sheet_file_id` is a file of the discussion, opened the same way. Each list has its own sheet: after redoing some results, compare the kept pictures themselves.
- **Video**: the first and the last image, and what moves in between. When you cannot play it, ask the user.
- **Sound**: you do not hear it. Check that its length is the one asked for, then ask the user to listen, to the join as well when it is a loop.
- **A set**: put the pictures side by side: same face, same colours, same light, same size.
- **3D model**: turn around it and compare it with the source picture. Look for invented parts (a handle too many), lost details, holes. Its direction and its scale are arbitrary: set them where it is used. **You cannot see Kronn's 3D view from a command line.** Ask the user to open the file in Assets or in the discussion and to tell you what is wrong. You can still read the beginning of the `.glb` for its triangles and its pictures.

How heavy may a 3D model be? It depends on its use, so decide it before the run. Two dated examples, neither of them a rule: in December 2026, two models of 3,000 and 5,000 triangles weighed 2.3 and 3.6 MB, almost all of it textures. To make a file lighter, reduce the textures first; reduce the triangles when many copies show at once.

Say what you checked and what you could not check.

## File it

- **Name**: what it is and what it is for, not `image-1`. A result of a workflow takes the name of its source picture. To give one to a file that is already there: `asset_add({context_file_id, name})`. It replaces an automatic name, never one somebody chose.
- **Library**: a generation enters it by itself. `media_job_status` gives its `library.id`. Without this id the file is only in the discussion (a full library, for instance): say it, and add it with `asset_add({context_file_id})` once there is room.
- **Several outputs**: `library.id` is the first file only. Take the output that was asked for by its `name` in `outputs`, give its `context_file_id` to `asset_add({context_file_id})`, and export the asset it answers with. It works when the file is in the library already.
- **Project**: look where the project keeps files of this kind, and follow it. If there is none, ask. `asset_export({asset_id, path})` takes the id of the library, not the one of the discussion, and converts by the extension: `.webp` for a site, `.png` to keep everything. It writes in your working folder, or in the worktree you declared with `disc_workspace_set`: check that it is a copy of the right project. When it refuses because you work in another repository, leave the file in the library of its project and say so.

Without `asset_export`, give the user the name of the file: they download it from Assets.

## When it fails

Read `last_error`: it says what to change.

- **The source is down**: a fallback the user configured takes over by itself when it can do the same thing. A saved workflow has none. Otherwise the job fails. `paid_offer` means that Kronn asks the user whether to pay another source: wait for their answer.
- **Something is missing in ComfyUI**: name the node or the file. The user installs it.
- **The result is bad**: change one thing at a time. The same seed with a corrected prompt keeps most of the picture. After two tries that miss for the same reason, change the way or tell the user.
- **A set is incomplete**: `resume_batch` with its id redoes only what is missing.
