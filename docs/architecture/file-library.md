# File library

The library keeps the files Kronn makes or receives: pictures, videos, sounds, 3D models,
documents. A file stays there when the discussion that made it is deleted.

## Spaces

A file belongs to one project, or to **General**, the space of work outside any project.

| Who | Reads | Adds to | Deletes, renames, copies | Sets the limits |
| --- | --- | --- | --- | --- |
| A person | everything | any space | yes | yes |
| An agent of a project | its project and General | its project | no | no |
| An agent without a project | General | General | no | no |

A file of another project answers like a file that does not exist. A General file does not
tell an agent which discussion made it, nor its prompt, unless the agent reads that
discussion. `Caller` in `api/assets.rs` takes every one of these decisions.

## What enters

- Every picture or video Kronn generates, with its prompt and its recipe. If the library
  refuses it (a limit is reached), the discussion still has the result: nothing is
  generated or billed again. Add it later with `asset_add`.
- An upload, or a file of a discussion added on demand.
- A file an agent adds with `asset_add`.

The same content is kept once per space, with all its origins. On disk it is one file for
every space: `<data>/assets/<first two characters>/<sha256>`. It goes away with the last
space that names it.

## Limits

Settings › System › Disk: size of one file (250 MB at first), size of one space (5 GB), free space
to leave on the disk (2 GB). Only a person changes them, and they apply at once. At its
limit the library refuses a new file; it never removes one to make room.

## How a file is served

The type is read from the bytes, not from the name. Pictures, sounds and videos are shown
in place, and videos can be read from any point (`Range`). Everything else is downloaded:
HTML and SVG never run in Kronn's page.

## From the library to a project

`asset_export` writes a file where the agent works. The server converts, and the bridge
writes, so the file lands in the copy of the project the agent really edits:

- in the worktree a joined session declared with `disc_workspace_set`, else in the
  client's working folder. A declared worktree that is gone is an error, never replaced by
  another folder. Without a declaration, a folder of another repository than the
  discussion's project is refused. So is a path elsewhere, a link or a hidden name;
- an existing file is kept unless `overwrite` is asked, even one that appears meanwhile;
- the extension always says what the content is; `.webp`, `.png` and `.jpg` convert a picture;
- `width` and `height` are a box: proportions are kept, nothing is cropped. A picture
  generated with `seamless` still tiles after the resize;
- the answer gives the path in that folder, the size and what the conversion applied;
- a launch that may not edit files is refused by the server (`BridgeScope.writes_files`),
  before a folder is created.

These tools belong to the bridge, so to command-line agents. Agents that Kronn runs over
HTTP or Ollama do not have them yet (KT-1356); what they generate enters the library too.

No format or folder is built in. A project that wants all its textures in WebP, 512 pixels
wide, in one folder writes it in its own instructions.

## Backup

`GET /api/config/export` holds the library: `library.json` and one entry per content. It is
written to a temporary file, then sent, so its size does not depend on the memory. An
import checks every size and hash, and the free space, before it changes anything. The
files it brings replace copies damaged on this disk. It adds
the files of the backup to those already there. A file missing or damaged on the disk is left out,
and the export says so. Older archives, without a library, are still read.

Resetting Kronn deletes the projects, not the files: they go to General.

## Code

| Part | File |
| --- | --- |
| Rows, origins, search, limits | `backend/src/db/assets.rs` |
| Bytes on disk | `backend/src/core/asset_store.rs` |
| Routes and access | `backend/src/api/assets.rs` |
| Conversion, export | `backend/src/core/picture_export.rs`, `backend/src/api/asset_export.rs` |
| Backup | `backend/src/api/library_archive.rs` |
| Agent tools | `backend/scripts/disc-introspection-mcp.py` (`asset_find`, `asset_add`, `asset_export`) |
