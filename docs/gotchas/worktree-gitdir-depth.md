# Worktree gitdir: relative depth and back-reference (KT-331, KT-2449)

`fix_worktree_paths` (`backend/src/core/worktree.rs`) rewrites the cross-references of
a git worktree to **relative** paths, the only form portable between the container view
(`/host-home/...`) and the host view. A Kronn worktree lives at
`<repo>/.kronn/worktrees/<name>` (3 levels below the repository).

## Git before 2.48 reads only the forward reference relative (KT-2449)

Git reads a relative back-reference (`<repo>/.git/worktrees/<name>/gitdir`) from 2.48
on. An older git (Debian 13's own: 2.47; Ubuntu 24.04: 2.43) takes it for a missing
checkout: `git worktree list` shows a garbage path (`prunable` once unlocked), and
`git worktree lock`, `unlock` and `remove` find no worktree at its path. The relative
forward `.git` file is read by every git.

So the back-reference is written relative only when the git Kronn runs is 2.48 or later
(`crate::core::cmd::reads_relative_worktree_links`); otherwise, or when `git --version`
gives no release, git's own absolute path stays. The forward reference is always
relative. Kronn does not use `git worktree add --relative-paths`: it sets
`extensions.relativeWorktrees` in the user's repository, and every git before 2.48 then
refuses the whole repository.

The boot sweep (`sweep_kronn_registrations`) makes the relative back-reference an
earlier Kronn wrote absolute again for a git known to be older, through
`lane_git::make_back_reference_absolute`, before it locks or unlocks anything; a
registration it cannot rewrite is reported and left alone. The rewrite only spells the
same path absolute: the relative text must name the checkout it is given, that checkout
is reached through no link, the file is read and written below the repository's git
directory through no link, and only if it still holds what was read: a file changed or
removed before Kronn's last check is left as it is. That check is not an atomic
compare-and-swap (`fs_guard::guarded_replace_if_unchanged_keeping_mode`): a host write
landing between that check and Kronn's rename is lost. The window is microseconds, at
boot only, and `git worktree move` refuses a locked worktree. `git worktree repair` is
not used: it would also rewrite the `.git` file of every other worktree, a file an agent
may have turned into a link.

### Which git gets which form

- **Docker image**: git comes from trixie-backports (2.53; trixie itself ships 2.47), so
  the container keeps the relative back-reference. Only `git` and `git-man` are pinned
  there (`backend/Dockerfile`): apt also takes from backports what git needs and trixie
  cannot give, namely its GnuTLS libcurl (`libcurl3t64-gnutls`, `libcurl4-gnutls`),
  ngtcp2, and nghttp3, which curl loads too. `curl` and its OpenSSL
  `libcurl4t64` stay on trixie and keep its security updates. A worktree made in the
  container is listed, unlocked and removed by the host's git at its host path, and the
  container's git reads one the host made.
- **Native install with git 2.48 or later**: relative, as in Docker.
- **Native install with an older git** (Ubuntu 24.04: 2.43): git's absolute path. It
  works for that machine; the boot sweep turns any relative one an earlier Kronn wrote
  absolute.

Limits:

- A host git older than 2.48 next to the Docker backend cannot read the relative
  back-reference the container writes: its `git worktree list` shows the worktree
  `prunable`, and only Kronn's lock keeps its own `git worktree prune` from dropping it.
  Upgrade the host's git, or let Kronn remove its worktrees.
- An absolute back-reference stays absolute after a git upgrade: it still works in the
  view that wrote it. One a native Kronn with an old git wrote is not read from a
  container that sees the repository at another path.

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
