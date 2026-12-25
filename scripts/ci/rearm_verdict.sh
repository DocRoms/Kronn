#!/usr/bin/env bash
# Re-runs the CI Verdict gate job that gave up waiting for a CI Tests / CI Build
# run, once that run has completed.
#
# previous_gate_verdict.sh keeps a still-running upstream run pending; past its
# job timeout GitHub ends the job as cancelled, which blocks the merge but is
# not a result. Nothing else would clear it, so ci-verdict-rearm.yml calls this
# when CI Tests or CI Build completes for a pull-request head.
#
# Only the newest CI Verdict run of that head is looked at, and only its gate
# job for the completed workflow. That job is re-run when
#   - it was cut short (a cancelled or timed-out conclusion, or a cancelled
#     step), or
#   - it failed: a verdict that ran on the label event before the upstream run
#     existed, or against an earlier attempt of it, is red for a result that has
#     since changed (KT-1523). So is one whose label guard failed on a label
#     list that has since changed: the guard reads the labels live
#     (require_label.sh), so the re-run judges the pull request as it is now
#     (the #507 reopen case).
# A successful verdict and a failure already read from the current failed
# attempt stand. A later attempt supersedes an earlier comparison regardless
# of the verdict's own attempt count. Other failures, including the label
# guard, retain the REARM_MAX_ATTEMPTS bound to avoid loops.
# The re-run job reads the upstream result itself: this script never decides a
# verdict, so an unknown result can never turn green here.
#
# The run must be completed before one of its jobs can be re-run, and its
# sibling gate may still be polling: the script waits for that (REARM_WAIT_SECONDS).
# Every outcome exits 0: a red check of this workflow would land on the default
# branch, not on the pull request.
#
# API only. It reads no pull-request file and runs no pull-request code; the
# head SHA is data, validated before use.
#
# Environment: GH_TOKEN, GITHUB_REPOSITORY, UPSTREAM_PATH (workflow file),
# HEAD_SHA, UPSTREAM_STARTED_AT, UPSTREAM_CONCLUSION. Optional REARM_WAIT_SECONDS (default 900),
# REARM_POLL_SECONDS (default 15), REARM_MAX_ATTEMPTS (default 3),
# VERDICT_WORKFLOW (default ci-verdict.yml).
set -uo pipefail

: "${GITHUB_REPOSITORY:?}" "${UPSTREAM_PATH:?}" "${HEAD_SHA:?}"
repo="repos/$GITHUB_REPOSITORY"
workflow="${VERDICT_WORKFLOW:-ci-verdict.yml}"

# GitHub can append the ref (for example ci-test.yml@main).
upstream="${UPSTREAM_PATH%%@*}"
case "$upstream" in
  .github/workflows/ci-test.yml) gate=ci-quality-gates ;;
  .github/workflows/ci-build.yml) gate=ci-build-gates ;;
  *)
    echo "This workflow has no gate in $workflow: nothing to re-arm."
    exit 0
    ;;
esac
if ! [[ "$HEAD_SHA" =~ ^[0-9a-f]{40}$ ]]; then
  echo "::warning::Not a commit SHA, nothing re-armed."
  exit 0
fi

deadline=$(( $(date +%s) + ${REARM_WAIT_SECONDS:-900} ))
poll="${REARM_POLL_SECONDS:-15}"
max_attempts="${REARM_MAX_ATTEMPTS:-3}"
if ! [[ "$max_attempts" =~ ^[0-9]+$ ]]; then
  max_attempts=3
fi

if ! run="$(gh api "$repo/actions/workflows/$workflow/runs?event=pull_request&head_sha=$HEAD_SHA&per_page=100" \
  --jq "[.workflow_runs[] | select(.head_sha == \"$HEAD_SHA\")] | sort_by(.id) | last | .id // empty")"; then
  echo "::warning::Could not list the $workflow runs of $HEAD_SHA; $gate is left as it is."
  exit 0
fi
if [ -z "$run" ]; then
  echo "No $workflow run for head $HEAD_SHA: nothing to re-arm."
  exit 0
fi

while :; do
  status="$(gh api "$repo/actions/runs/$run" --jq .status 2>/dev/null)" || status=""
  if [ "$status" = "completed" ]; then
    # Keep the comparison's completion time separate. Cleanup and the sibling
    # gate can outlive it. A cut-off job still follows the cancellation rule.
    job="$(gh api "$repo/actions/runs/$run/jobs?per_page=100" \
      --jq "[.jobs[] | select(.name == \"$gate\")] | last
        | if . == null then \"\"
          else (.status == \"completed\") as \$done
            | ([.steps[]? | select(.conclusion == \"cancelled\")] | length > 0) as \$cut
            | (\$done and (.conclusion == \"cancelled\" or .conclusion == \"timed_out\" or (.conclusion == \"failure\" and \$cut))
                or (\$done and .conclusion == \"failure\" and (.run_attempt // 1) < $max_attempts)) as \$rearm
            | (if \$done and .conclusion == \"failure\" and (\$cut | not) then
                 [.steps[]? | select(.conclusion == \"failure\" and
                   ((.name // \"\") | startswith(\"Repeat the CI \"))) | .completed_at]
                 | last // \"\"
               else \"\" end) as \$decided
            | \"\(.id) \(\$rearm) \(\$decided)\"
          end" 2>/dev/null)" || job=""
    read -r job_id rearm decided <<< "$job"
    # KT-2683. Both workflows count attempts independently. GitHub's UTC
    # timestamps sort chronologically in this format. Missing metadata keeps
    # the bounded fallback, and no event data enters the jq expression.
    utc='^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$'
    if [[ "$decided" =~ $utc && "${UPSTREAM_STARTED_AT:-}" =~ $utc ]]; then
      if [[ "$decided" < "$UPSTREAM_STARTED_AT" ]]; then
        echo "$gate decided at $decided before the new attempt at $UPSTREAM_STARTED_AT."
        rearm=true
      elif [[ "${UPSTREAM_CONCLUSION:-}" == failure ]]; then
        echo "$gate already repeated the current failure at $decided."
        rearm=false
      fi
    fi
    if [[ "$rearm" != true || ! "$job_id" =~ ^[0-9]+$ ]]; then
      echo "Run $run did not give up on $gate: nothing to re-arm."
      exit 0
    fi
    if gh api -X POST "$repo/actions/jobs/$job_id/rerun" >/dev/null 2>&1; then
      echo "Re-ran $gate of CI Verdict run $run: $upstream completed for head $HEAD_SHA."
      exit 0
    fi
    echo "Could not re-run $gate of run $run yet."
  fi
  if [ "$(date +%s)" -ge "$deadline" ]; then
    echo "::warning::Gave up re-arming $gate of run $run (status: ${status:-unknown}). Re-run CI Verdict by hand: https://github.com/$GITHUB_REPOSITORY/actions/runs/$run"
    exit 0
  fi
  sleep "$poll"
done
