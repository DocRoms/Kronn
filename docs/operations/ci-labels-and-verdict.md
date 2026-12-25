# CI labels and verdict

A pull request runs its heavy CI only once a maintainer adds a label:
`ci-test` starts **CI Tests** (`ci-test.yml`), `ci-build` starts **CI Build**
(`ci-build.yml`). Each workflow ends in one aggregate, `ci-quality-gates` and
`ci-build-gates`, and the `main` ruleset requires those two aggregates plus the
real jobs (`test-backend`, `test-frontend`, `security-scan`…), never the
`require-ci-*-label` guards, which pass on the label alone.

## Why a label event shows a second verdict

A label change, or an edit, tests nothing new, so CI Tests and CI Build do not
run for it. **CI Verdict** (`ci-verdict.yml`) runs instead and republishes the
two aggregates from the run that tested the same pull request, head and base
(`scripts/ci/previous_gate_verdict.sh`). If that run predates the label, it is
re-run once and its new verdict is repeated.

- Runs of CI Verdict for one pull-request state share a concurrency group:
  a burst of label events keeps only the newest run.
- GitHub keeps every check run it ever received for a SHA and cannot delete
  one. So the run that finishes **supersedes** the earlier verdicts
  (`scripts/ci/supersede_verdicts.sh`, last step of each gate job).

## Which run answers a label event

`previous_gate_verdict.sh` looks at every CI Tests / CI Build run of the same
pull-request head and picks the newest one that carries the gate's identity
step (same PR number, head and base). It does **not** compare run ids: when
`ci-test` and `ci-build` are added at creation, CI Verdict can start about two
seconds before the CI run of the same push, and a re-run of the verdict keeps
its original id. When no run exists yet, it polls for up to
`PREVIOUS_VERDICT_DISCOVERY_SECONDS` (default 180) before reporting
"No ci-*.yml run tested pull request #N…". The wait for the run itself is
still bounded by `PREVIOUS_VERDICT_WAIT_SECONDS` (default 18000, 300 min: more
than the slowest upstream chain, CI Build's 150 min macOS job plus its gate; the
verdict jobs time out at 330 min). KT-1586: with 3000 s the verdict gave up red
while CI Build was still running.

### Reading the evidence (KT-2600)

The verdict retries transient GitHub reads after 2, 4 and 8 seconds, within
the discovery or polling deadline. Each request has at most 15 seconds and the
whole sequence at most 60 seconds. A refused or missing resource stops the
read immediately. Rerun and cancellation requests are sent only once.

The gate job must belong to the current attempt of the run. A read that
cannot be verified exits 2 with a CI infrastructure annotation. The room
receives that annotation through its [CI report](pull-request-ci-notices.md).
Re-run the verdict job to recover the upstream test result.

## A verdict that outlives its upstream run

A run that is still going has not failed, so the verdict never reports it as a
result: not red (`exit 1`), not green (`exit 0` would pass what nobody saw), and
it never cancels its own run (that kills the sibling gate job too, and a fork's
read-only token cannot). Past the wait it says so once and keeps polling every
60 s, so the check stays **pending**. If the upstream run is still going at the
job timeout, GitHub ends that job as **cancelled**: it blocks the merge, is not
red, and is healed automatically:

- `ci-verdict-rearm.yml` (trigger `workflow_run`, `CI Tests` / `CI Build`
  `completed`, pull-request runs only) calls `scripts/ci/rearm_verdict.sh`. It
  takes the newest CI Verdict run of that head, waits for it to complete (up to
  `REARM_WAIT_SECONDS`, 900), and re-runs the one gate job that was cut short
  (`POST /actions/jobs/<id>/rerun`). The re-run reads the real upstream result
  itself; the re-arm never decides a verdict. A gate that passed is left alone.
  Every outcome exits 0: a red check of this workflow would land on the default
  branch.
- A gate that **failed** is re-run too (KT-1523): the verdict may have run on
  the label event before CI Tests / CI Build existed for the head ("No ci-*.yml
  run tested pull request #N…"), or repeated an earlier attempt that a re-run
  has since fixed. The re-run reads the real result, so it turns green once the
  upstream run succeeded, with no close/reopen and no empty commit.
- The two workflows count attempts independently (KT-2683). When a failed
  comparison step finished before the latest upstream attempt started, the
  re-arm requests a new comparison even past the verdict's usual retry limit.
  It uses the step's completion time because cleanup and the sibling job can
  finish later. A comparison that already repeated the current failed attempt
  stands. Other failures, including a failed label guard or missing timestamps,
  keep the `REARM_MAX_ATTEMPTS` limit (default 3). The guard reads labels live.
- The re-arm only takes effect once the workflow is on the default branch.
- If the job's cut-off is reported as `failure` with a cancelled step, it is
  re-run too. A cancel made by hand is re-run the same way when the upstream run
  completes.

Security of the re-arm (it has a write token, as every `workflow_run`): it
checks out the **default branch** only (`scripts/ci`, no credentials kept),
never a pull-request ref; the pull-request job of `ci-verdict.yml` stays the only
one touching PR code. Permissions are `actions: write` (re-run) and
`contents: read` (that checkout). The workflow passes the upstream path, head
SHA, start time and conclusion through `env`. The script requires a 40-digit
hex SHA and compares only UTC timestamps of the same format.
`tests/bats/rearm_verdict.bats` pins this shape.

## Labels are read live, never from the event payload

A re-run of a job replays the payload of the **original** event, so the
`labels` list in `github.event.pull_request` can be stale, and a guard that
read it would turn a labelled pull request red. The #507 case of 2026-11-09
(`ci-test` and `ci-build` present, a re-run, then a close/reopen, and
`ci-quality-gates` / `ci-build-gates` failing with "missing label") is the
reported symptom; the two causes below fit it, but its runs were not inspected.
Every label guard now calls
`scripts/ci/require_label.sh <label> <message>`, which reads `GET /pulls/<n>`:

- the guard of both CI Verdict jobs (it no longer carries an `if`, and the jobs
  have `pull-requests: read`), and the `require-ci-label` /
  `require-ci-build-label` jobs of CI Tests and CI Build (sparse checkout of
  `scripts/ci`);
- an unreadable list is retried (`REQUIRE_LABEL_ATTEMPTS`, default 3) and then
  fails with exit 2 and "not a missing label": a GitHub API error never tells
  anyone to add a label that is there. Exit 1 is a label really absent;
- a push or a dispatch has no label to require.

In the two gates (`ci-quality-gates`, `ci-build-gates`) only a label check that
failed with the explicit `missing=true` output means "label missing". A
check that was skipped or cancelled (a reopened pull request replacing the run)
used to read as an empty `outputs.run`, so as a missing label; it now fails the
gate with its own step, "Fail when the label check did not run", and a message
that does not blame the label. It still fails: a gate must never pass because
nothing ran. `tests/bats/require_label.bats` pins the script and this wiring.

## Retiring obsolete checks (KT-2592)

CI Tests and CI Build compare the event head with the live head in the first
job. On an obsolete rerun only the required gate follows the guard. It
blocks the SHA with a dedicated step so branch protection cannot count a
skipped gate as a pass if that SHA returns. A missing head
blocks the gate. Reruns of the current revision still read the live labels.

A new CI Tests or CI Build request triggers `ci-supersede.yml` through
`workflow_run` (`requested`). GitHub does not send this event for reruns.
The cancellation job checks out only `scripts/ci` from the default branch
without persisting credentials. It runs no PR code and reads no artifacts.
[src: url: https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_run]

The upstream `run-name` carries the PR number and original action because
the request can omit the PR on forks and does not report the PR action.
The job starts on the first cleanup attempt for a PR request, even if
the event lacks the upstream title or attempt number. The script logs
whether those fields matched the old job condition, without printing
the title. It reads the requested run by ID, up to three times at
five-second intervals, and checks its workflow path, repository, branch
and SHA against the request. Only the `synchronize` marker on a confirmed
first attempt is eligible. A PR can change its own workflow, so the
name alone cannot authorize cancellation.
[src: url: https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#run-name]
[src: url: https://docs.github.com/en/rest/actions/workflow-runs#get-a-workflow-run]

`supersede_pr_checks.sh` verifies the open PR's source repository ID,
branch and SHA before listing the last 100 PR runs of the same workflow
on that branch. The exact requesting run must appear. A later run on
the same SHA cannot extend the cutoff. The PR association must agree
where present. When absent, the exact PR run name is required.

Only active runs of a different SHA with IDs below the requesting run
can be cancelled. The script rechecks the live PR before each POST.
An unreadable head or missing replacement leaves the other runs alone.
Main pushes and manual dispatches are outside this list.
`tests/bats/supersede_pr_checks.bats` simulates the requests and races.

## A newer head supersedes an older verdict

A push starts no CI Verdict run (only label and edit events do), so the
concurrency group cannot retire the verdict of the old head. Instead
`previous_gate_verdict.sh` reads the pull request's head (`GET /pulls/<n>`)
before it starts and at every poll. If it is not the head the verdict was
started for, the verdict is obsolete: it cancels its own run (both jobs are
about that head) and exits 1 after the grace period if it is still alive. It is
never reported green: the same SHA can become the head again. With a read-only
token (a fork) the cancel is refused and it exits 1 at once: red, on a commit
that is no longer the head. The verdict checks again after a read backoff,
before a rerun and before reporting success. An unreadable head blocks the
verdict without cancelling the run.

## Superseded check runs

When a CI Verdict run has reported `ci-quality-gates` or `ci-build-gates`, it
updates the earlier check runs of the **same head SHA and the same gate name**
to conclusion `neutral`, titled `Superseded by run <id>`, with a summary that
links the latest run. The history stays visible; the latest verdict is the only
success or failure of that gate on the head.

A check run is superseded only if all of these hold:

- it has the gate's name, belongs to the same head SHA, and is completed and
  not yet `neutral` (so a second pass is a no-op). `cancelled` and `failure`
  both count;
- it is **older than this run's own gate job** (a job id is its check run id,
  and ids grow with time). The workflow that published it does not matter:
  cancelled verdicts replaced by a newer label event, and the red
  "no `ci-test` label" gate of the CI Tests / CI Build run started at PR
  creation, are superseded alike. Checks newer than this job are never
  touched: the verdict repeats the CI result, so they agree with it;
- the current run is not cancelled (the step runs on success or failure only):
  a run replaced by a newer label event supersedes nothing, its successor does.

An earlier verdict run that is still winding down after its cancel has no
completed check yet, so the script waits for it (`SUPERSEDE_WAIT_SECONDS`,
default 60) before listing.

Superseding is cosmetic and never turns a verdict red: a read-only token (a
fork) or an API error prints a warning and exits 0, and the old check stays
listed. The job needs `checks: write`.

Tests, against a stub `gh`:

```bash
python3 -m unittest backend/scripts/test_ci_supersede_verdicts.py backend/scripts/test_ci_gate_verdict.py
tests/bats/bats-core/bin/bats tests/bats/previous_gate_verdict.bats tests/bats/rearm_verdict.bats
```

## Which checks must be required

Branch protection must require the aggregates `ci-quality-gates` and
`ci-build-gates`, not the `require-ci-label` / `require-ci-build-label` guards:
a guard succeeds on the label alone, whatever the tests did. Read the live
ruleset (needs repository admin read access):

```bash
gh api repos/DocRoms/Kronn/rulesets/13870406 \
  --jq '.rules[] | select(.type == "required_status_checks")
        | .parameters.required_status_checks[] | .context'
```

The list must contain both aggregates and neither guard. If an aggregate is
missing, append it as described in `CONTRIBUTING.md`. A `neutral` superseded
check never blocks a merge, so the ruleset needs no change for it.

## Cancelled jobs

A cancelled job is not a failure of the code, but nothing passed either:

- If a gate job was cancelled before deciding, CI Verdict looks at earlier runs
  for the same state, and asks for a re-run of the cancelled one if none decided.
- If a gate failed because one of its jobs was cancelled (a runner shutdown, a
  cancelled macOS portability job), the error names those jobs. A job with
  runner ID zero, empty runner name and no steps is identified as waiting
  for a runner, even when GitHub set its start time. Use
  "Re-run failed jobs" on that run; CI Verdict then repeats the new attempt.

`tests/bats/previous_gate_verdict.bats` runs the verdict script against a stub
`gh` for these cases.
