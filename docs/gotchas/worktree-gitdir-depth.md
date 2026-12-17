# Worktree gitdir: relative depth and back-reference (KT-331, KT-2449)

`fix_worktree_paths` (`backend/src/core/worktree.rs`) rewrites the cross-references of
a git worktree to **relative** paths, the only form portable between the container view
(`/host-home/...`) and the host view. A Kronn worktree lives at
`<repo>/.kronn/worktrees/<name>` (3 levels below the repository).

## Git before 2.48 reads only the forward reference relative (KT-2449)

Git reads a relative back-reference (`<repo>/.git/worktrees/<name>/gitdir`) from 2.48
on. An older git (Debian 13 and Kronn's Docker image: 2.47; Ubuntu 24.04: 2.43) takes it
for a missing checkout: `git worktree list` shows a garbage path (`prunable` once
unlocked), and `git worktree lock`, `unlock` and `remove` find no worktree at its path.
The relative forward `.git` file is read by every git.

So the back-reference is written relative only when the git Kronn runs is 2.48 or later
(`crate::core::cmd::reads_relative_worktree_links`, asked once per process); otherwise
git's own absolute path stays. The forward reference is always relative. Kronn does not
use `git worktree add --relative-paths`: it sets `extensions.relativeWorktrees` in the
user's repository, and every git before 2.48 then refuses the whole repository.

The boot sweep (`sweep_kronn_registrations`) makes the relative back-reference an
earlier Kronn wrote absolute again for such a git, through
`lane_git::make_back_reference_absolute`, before it locks or unlocks anything. It writes
the file itself, rooted and never through a link: `git worktree repair` would also
rewrite the `.git` file of every other worktree, a file an agent may have turned into a
link.

Limits:

- In Docker with git 2.47 the back-reference names the container path, so the host's
  `git worktree list` shows that path (Kronn's lock keeps it from being pruned) and the
  host cannot `git worktree remove` it by its own path. Git inside the worktree works
  from both views.
- A back-reference written absolute by an older git stays absolute after a git upgrade:
  it still works in the view that wrote it.

## The two defects KT-331 fixed

1. **Forward `<worktree>/.git`**: it was `gitdir: ../../.git/worktrees/<name>` (2
   levels). `../../` climbs to `<repo>/.kronn`, not `<repo>`, so **every** git command
   run inside the worktree failed (`not a git repository`). Correct:
   `../../../.git/worktrees/<name>` (3 levels, derived from the real path).
2. **Back-reference `<repo>/.git/worktrees/<name>/gitdir`**: it was
   `.kronn/worktrees/<name>/.git`. Git resolves this file **relative to its own folder**
   (`<repo>/.git/worktrees/<name>/`), so it named
   `<repo>/.git/worktrees/<name>/.kronn/worktrees/<name>`, which does not exist: the
   worktree was `prunable` and `git worktree prune` could drop its registration.
   Correct: `../../../.kronn/worktrees/<name>/.git`.

Worktrees made before KT-331 keep the 2-level forms: repairing them was left out of
KT-331 (owner's decision); recreate them.

## Why it stayed latent

No test ran a real git command *inside* the worktree: they checked that `.git` existed,
or a **substring** of its content, and `../../../.git/worktrees/` contains
`../../.git/worktrees/`. The backend runs git with `current_dir(repo_path)`, never from
inside the worktree, so the bug only bit when a worker ran git in the checkout (KT-328).
Likewise the relative back-reference only fails under a git older than 2.48, which CI
does not run (KT-2449).

## Task worktrees (KT-318)

`create_task_worktree` kept git's **native absolute** gitdir while `fix_worktree_paths`
was broken: right for a worker sharing the creator's file system view, unusable by a
host CLI worker when the backend runs in Docker. Since KT-331 it calls
`fix_worktree_paths` too (a prerequisite of the CLI handshake, KT-328).
