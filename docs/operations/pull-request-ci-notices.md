# CI result of a linked pull request (KT-2569)

A room that follows a pull request is told by Kronn when its CI turns green or
red. No agent polls GitHub for it.

## Which pull requests

A `https://github.com/<owner>/<repo>/pull/<n>` link on an open task of the room's
plan, when `<owner>/<repo>` is the repository of the room's project. A room of no
project, an archived room, and a link to another repository are left out. The
project must be connected to GitHub: its own token is used, never the machine's
for a project that is not connected.
[src: file: backend/src/core/pull_request_ci.rs:482-482#linked_pulls]

## What the room reads

- **Green**: every check and commit status is over and passed, the last one at least
  a minute ago, and no workflow of the commit still runs, an earlier one run again
  included. The human is mentioned only when GitHub says
  the pull request can be merged.
- **Red**: as soon as one check fails, with the job, its failing step, the first
  failure GitHub reports as an annotation, and a link. The job's log is never read,
  so a job that reports nothing is named without its test.
- **Cancelled**: the check still blocks the merge. The room names the cancelled
  job and suggests rerunning the workflow. It says that no runner was assigned
  only when GitHub reports runner ID zero, an empty runner name and no steps.
  A start timestamp alone does not establish that a runner started the job.
  [src: file: backend/src/core/pull_request_ci.rs:689-689#no_runner]
- **Obsolete revision**: a required gate blocks the previous SHA when the PR
  has moved on. The message directs the reader to the latest commit.
- **Waiting**: GitHub asks a human to approve the workflows (a first-time
  contributor's pull request).

Checks in progress say nothing. A failed test takes priority over an earlier
cancellation. If the room already knows about the cancellation, the first
test failure on the same commit is announced once. A rerun that ends
differently or a new commit is also news. The
message starts no agent and nobody owes it an answer. The same event reaches the
bell. [src: file: backend/src/core/pull_request_ci.rs:608-608#record]

An unreachable GitHub or a list cut short gives no verdict, and neither does a token
that may not read all three of the checks, the workflow runs and the commit statuses. A check replaces an earlier one only when it ran again under the same name
in the same workflow; a skipped one replaces nothing.
[src: file: backend/src/core/pull_request_ci.rs:112-112#read_checks]

## The period

`WorkersConfig.pull_request_ci_poll_min` (Settings > Workers, 3 minutes by
default, 60 at most). `0` turns it off and forgets what was seen. The first sight
of a pull request is only recorded, so upgrading, turning it on again or adding a
link posts nothing by itself. A pass asks about 30 pull requests at most, the least
recently asked first, answered or not; a closed one is looked at again every six hours.
[src: file: backend/src/core/pull_request_ci.rs:571-571#due]
