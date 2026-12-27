# CI result of a linked pull request (KT-2569)

A room that follows a pull request is told by Kronn when its CI turns green or
red. No agent polls GitHub for it.

## Which pull requests

A `https://github.com/<owner>/<repo>/pull/<n>` link on an open task of the room's
plan, when `<owner>/<repo>` is the repository of the room's project. A room of no
project, an archived room, and a link to another repository are left out. The
project must be connected to GitHub: its own token is used, never the machine's
for a project that is not connected.
[src: file: backend/src/core/pull_request_ci.rs:515#linked_pulls]

## What the room reads

- **Green**: every check and commit status is over and passed, the last one at least
  a minute ago, and no workflow of the commit still runs, an earlier one run again
  included. The human is mentioned only when GitHub says
  the pull request can be merged and no review is outstanding.
- **Red**: as soon as one check fails, with the job, its failing step, the first
  failure GitHub reports as an annotation, and a link. The job's log is never read,
  so a job that reports nothing is named without its test.
- **Cancelled**: the check still blocks the merge. The room names the cancelled
  job and suggests rerunning the workflow. It says that no runner was assigned
  only when GitHub reports runner ID zero, an empty runner name and no steps.
  A start timestamp alone does not establish that a runner started the job.
  [src: file: backend/src/core/pull_request_ci.rs:738#no_runner]
- **Obsolete revision**: a required gate blocks the previous SHA when the PR
  has moved on. The message directs the reader to the latest commit.
- **Waiting**: GitHub asks a human to approve the workflows (a first-time
  contributor's pull request).

Checks in progress say nothing. A failed test takes priority over an earlier
cancellation. If the room already knows about the cancellation, the first
test failure on the same commit is announced once. A rerun that ends
differently or a new commit is also news. The
message starts no agent and nobody owes it an answer. The same event reaches the
bell. [src: file: backend/src/core/pull_request_ci.rs:653#record]

An unreachable GitHub or a list cut short gives no verdict, and neither does a token
that may not read all three of the checks, the workflow runs and the commit statuses. A check replaces an earlier one only when it ran again under the same name
in the same workflow; a skipped one replaces nothing.
[src: file: backend/src/core/pull_request_ci.rs:118#read_checks]

## Reviews alongside CI (KT-2595)

Put one tag per planned scope on an open task that links the pull request.
For example, add `pr-review:masking` and `pr-review:sandboxing` to ask for
both. Use a short public scope name of up to 48 lowercase ASCII letters,
digits and hyphens, starting with a letter. Tags apply to every pull request
that task links. Use separate tasks for different plans.
[src: file: backend/src/core/pull_request_ci/reviews.rs:75#plan]

A green result still arrives while reviews are pending. The room and the
owner's bell get the same list. Each new review result or change of scope
can update the list on the same commit. A duplicate observation stays quiet
across a restart. Kronn withholds the merge suggestion while a required
review, an unaddressed suggestion or an open finding remains. Only a human
decides whether to merge. The CI loop never requests a review.
[src: file: backend/src/core/pull_request_ci.rs:927#tell_rooms]

### Recording a review

When someone explicitly requests a review through `review_request`, use
the PR head and base, with `angle` set to `pr-12:masking` for the
`masking` scope on PR 12. Use a separate request for each scope. The room
shows the reviewed SHA and the review ID followed by the reviewer's
zero-based position. Read that ID in the same discussion to see the actual
reviewer, including a replacement, and their report. No response text,
finding details or provider configuration go to the bell.

Only a finished, independent answer from the same project and room counts.
The review must cover the PR from its fork point, with no changed file
omitted. A changed head can reuse the review when its Git tree is identical
and the fork point still matches. A new complete independent check for
the same scope supersedes the earlier one. Failed calls leave earlier
findings open. The PR ledger's open and unproven findings also remain
visible until they are resolved there.
[src: file: backend/src/core/pull_request_ci/reviews.rs:125#evidence]

### Project rules and exceptions

Commit `.github/kronn-reviews.json` on the base branch. The file is a JSON
array of up to 32 rules, 32 KiB in total. For example,

```json
[
  { "scope": "masking", "files": ["src/log.rs"], "symbols": ["redact"] }
]
```

A rule suggests its scope if an exact repository path changed or if a
listed identifier occurs on an added or removed line. Symbols are literal
ASCII letters, digits and underscores, up to 100 characters. Kronn uses
the base revision's rules and local Git objects. The watcher never fetches
the proposed branch. If the clone is behind or Git times out, a project
without rules or review tags keeps its usual CI notice. A rules file on
the local default branch signals that reviews need checking. Its contents
never substitute for the PR base.

A temporary read failure reuses the last successful comparison only for
the same project, room, PR, base and head. New task tags, findings and
review results still take effect. An unchanged summary stays quiet.
[src: file: backend/src/core/pull_request_ci.rs:875#record_with_reviews]
[src: file: backend/src/core/pull_request_ci/review_rules.rs:50#matches]

Record an exception to a suggestion with a tag such as
`pr-except:masking:generated`. The available reasons are `generated`,
`duplicate` and `out-of-scope`. The notice shows the reason and the author
who added the tag. Removing the tag withdraws the exception. An exception
is separate from a successful review. It cannot waive a planned review
or close a finding.
[src: file: backend/src/core/pull_request_ci/reviews.rs:192#summary]

## Explicit watches from a CLI (KT-2696)

A joined CLI can [follow a PR or a run](mcp-servers/kronn-internal.md#following-a-pull-request-or-a-ci-run-kt-2696)
without a task link. Kronn checks the project repository on GitHub.com with
the project's GitHub connection or on GitLab.com and self-managed GitLab
with `glab`. Kronn checks the login for the exact project host before
registering a GitLab watch. If that check fails, run
`glab auth status --hostname <host>` in the backend environment. Process-wide
token overrides are ignored. Use the merge request number within the project
or the pipeline ID on GitLab. For a merge request Kronn checks a head pipeline only when both
the project and the commit match.
[src: file: backend/src/core/pull_request_ci/follow/forge.rs#gitlab]
[src: file: backend/src/core/pull_request_ci/follow/forge.rs#observe]

The first observation establishes the commit and review baseline and
reports an available CI result. Subsequent observations combine a new
commit, new submitted GitHub review or non-system GitLab note, and a
changed CI result in one turn per room. Several changes between polls
can appear together. The turn addresses the requesting CLI sessions and
requires no reply. A pending rerun after a label change does not reset a
reported failure on the same commit. A failure includes up to twelve
job names and links when available. Kronn stores the cursor and the turn
in the same transaction. An unavailable read leaves the last result intact.
[src: file: backend/src/core/pull_request_ci/follow.rs#record]
[src: file: backend/src/core/pull_request_ci.rs#tell_rooms]

The worker uses the period below. A zero period pauses existing watches and
refuses new ones. Restarting Kronn preserves active watches. Each room can
have 64 watches. Each pass checks at most 30 distinct explicit targets,
oldest checks first, in addition to the linked PR budget. Subscribers share
one read per target and reuse a linked PR check in the same pass. Paginated
job and review reads are bounded to ten pages of 100 items. For GitLab notes
Kronn reads only the latest 100. A closed or merged PR, completed run,
departed CLI or archived discussion ends the watch. **Stop** in the
participants header removes a watch even during a read.
[src: file: backend/src/core/pull_request_ci/follow.rs#due]
[src: file: backend/src/core/pull_request_ci/follow.rs#stop]
[src: file: backend/src/core/pull_request_ci.rs#check_once]

## The period

`WorkersConfig.pull_request_ci_poll_min` (Settings > Workers, 3 minutes by
default, 60 at most). `0` turns it off and forgets what was seen. An initial observation stays quiet
unless CI is already green and the pull request has a review summary. A pass asks about 30 pull requests at most, the least
recently asked first, answered or not; a closed one is looked at again every six hours.
[src: file: backend/src/core/pull_request_ci.rs:611#due]
