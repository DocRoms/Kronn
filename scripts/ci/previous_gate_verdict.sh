#!/usr/bin/env bash
# Exits with the verdict a CI Tests or CI Build run gave for this exact
# pull-request state. CI Verdict calls it on label and edit events, which those
# workflows never run for, so the aggregate repeats the real verdict instead of
# reporting a skip (a skipped required check counts as green).
#
# Evidence is the gate's verdict step, whose name records the identity it
# tested: "Gate verdict for pull_request #<n> head <sha> base <sha>". A
# dispatch, another pull request or another base never carries that step, so
# it is never accepted. Run ids are NOT compared: a label event can start this
# verdict a couple of seconds before the CI Tests / CI Build run of the same
# push, and a re-run of the verdict keeps its id. When no run exists yet, it is
# awaited (PREVIOUS_VERDICT_DISCOVERY_SECONDS) before giving up.
#
# A run that saw no label (its "Require the <label> label" step failed) is
# re-run once: the caller checked the label is present now, and the re-run
# reads labels live. Its new attempt's verdict is then repeated.
#
# A run still in progress is waited for longer than the slowest upstream chain
# can take (CI Build: a 150 min macOS job, then its 30 min gate). A run that is
# still going is NOT a failure and is never reported as one: past
# PREVIOUS_VERDICT_WAIT_SECONDS this script only says so and keeps polling, so
# the check stays pending. It never exits 1 or 0 for it (0 would pass a result
# nobody saw) and never cancels the run (that would also kill the sibling
# gate job, and a fork's read-only token could not). The job's own
# timeout-minutes ends it, as cancelled, which blocks the merge without being
# red; ci-verdict-rearm.yml then re-runs this job once the upstream run
# completes (scripts/ci/rearm_verdict.sh).
#
# A verdict that did decide red before the upstream run existed (no run found
# within the discovery wait) or against an earlier attempt of it is healed the
# same way: the re-arm re-runs a failed gate when CI Tests / CI Build completes
# for the head, and the re-run reads the real result (KT-1523).
#
# A verdict for a head the pull request has moved past is obsolete: it stops
# holding a runner (cancelling the run, whose two jobs are then both obsolete).
# It is never reported green. Without a write token it exits 1: red, on a
# commit that is no longer the head.
#
# Exit 2 means the API evidence could not be verified. No test result or
# cancellation can be inferred from that failure.
#
# Usage: previous_gate_verdict.sh <workflow file> <gate job name> <label>
# Environment: GH_TOKEN, GITHUB_REPOSITORY, GITHUB_RUN_ID, PR_NUMBER, HEAD_SHA,
# BASE_SHA; optional PREVIOUS_VERDICT_WAIT_SECONDS, PREVIOUS_VERDICT_DISCOVERY_SECONDS,
# PREVIOUS_VERDICT_CANCEL_GRACE_SECONDS.
set -euo pipefail

workflow="$1"
job="$2"
label="$3"
: "${GITHUB_REPOSITORY:?}" "${GITHUB_RUN_ID:?}" "${PR_NUMBER:?}" "${HEAD_SHA:?}" "${BASE_SHA:?}"
wait_seconds="${PREVIOUS_VERDICT_WAIT_SECONDS:-18000}"
deadline=$(( $(date +%s) + wait_seconds ))
identity="Gate verdict for pull_request #$PR_NUMBER head $HEAD_SHA base $BASE_SHA"
label_step="Require the $label label"
repo="repos/$GITHUB_REPOSITORY"

# Only GETs pass through this function. Do not print gh's response or error:
# either may contain credentials. The first failure annotation reaches the room.
infrastructure_error() {
  echo "::error::CI infrastructure could not verify $1. Upstream test result unknown. Re-run this job." >&2
  exit 2
}

errors="$(mktemp)"
trap 'rm -f "$errors"' EXIT
api_read() {
  local what="$1" endpoint="$2" query="$3" delay=2 remaining rc
  local until_at=$(( $(date +%s) + 60 ))
  if [ "$until_at" -gt "$read_deadline" ]; then until_at="$read_deadline"; fi
  while :; do
    remaining=$(( until_at - $(date +%s) ))
    # A zero wait still allows one observation. During the pending hold after
    # the wait deadline, polling continues as before, without extra retries.
    if [ "$remaining" -le 0 ]; then
      if [ "$delay" -ne 2 ]; then break; fi
      remaining=15
    fi
    if [ "$remaining" -gt 15 ]; then remaining=15; fi
    if reply="$(timeout "$remaining" gh api "$endpoint" --jq "$query" 2>"$errors")"; then
      return 0
    else
      rc=$?
    fi
    if [ "$rc" -ne 124 ]; then
      if grep -Eq 'HTTP [0-9]{3}' "$errors"; then
        grep -Eq 'HTTP (408|429|5[0-9]{2})' "$errors" || break
      else
        grep -Eiq 'error connecting|connection (reset|refused)|timed? out|timeout|temporary failure|no such host|unexpected EOF|network is unreachable' "$errors" || break
      fi
    fi
    if [ "$delay" -gt 8 ] || [ $(( $(date +%s) + delay )) -ge "$until_at" ]; then break; fi
    echo "Temporary GitHub API error reading $what. Retrying in ${delay}s."
    sleep "$delay"
    delay=$(( delay * 2 ))
    if [ "$(date +%s)" -ge "$until_at" ]; then break; fi
    if [ "$endpoint" != "$repo/pulls/$PR_NUMBER" ]; then stop_if_obsolete "$until_at"; fi
  done
  infrastructure_error "$what"
}

# Both jobs of this verdict refer to the same head. An unreadable head is
# evidence for neither cancellation nor a pass.
stop_if_obsolete() {
  local read_deadline="${1:-$read_deadline}"
  api_read "pull request head" "$repo/pulls/$PR_NUMBER" '.head.sha // empty'
  [ -n "$reply" ] || infrastructure_error "pull request head"
  [ "$reply" != "$HEAD_SHA" ] || return 0
  echo "::warning::Pull request #$PR_NUMBER moved past head $HEAD_SHA: this verdict is obsolete, a newer head has its own."
  if gh api -X POST "$repo/actions/runs/$GITHUB_RUN_ID/cancel" >/dev/null 2>&1; then
    # The cancel is asynchronous: give it time to stop this step.
    sleep "${PREVIOUS_VERDICT_CANCEL_GRACE_SECONDS:-120}"
    echo "::error::Run $GITHUB_RUN_ID kept running after its cancel; head $HEAD_SHA is obsolete."
  else
    echo "::error::Could not cancel run $GITHUB_RUN_ID (a fork's token is read-only); head $HEAD_SHA is obsolete, a newer head has its own verdict."
  fi
  exit 1
}

discovery_seconds="${PREVIOUS_VERDICT_DISCOVERY_SECONDS:-180}"
discovery_deadline=$(( $(date +%s) + discovery_seconds ))
if [ "$discovery_deadline" -gt "$deadline" ]; then
  discovery_deadline="$deadline"
fi

read_deadline=$discovery_deadline
while :; do
  stop_if_obsolete
  api_read "workflow runs" "$repo/actions/workflows/$workflow/runs?event=pull_request&head_sha=$HEAD_SHA&per_page=100" \
    "[.workflow_runs[] | select(.event == \"pull_request\" and .head_sha == \"$HEAD_SHA\")] | sort_by(.id) | reverse | .[].id"
  candidates="$reply"
  if [ -n "$candidates" ] || [ "$(date +%s)" -ge "$discovery_deadline" ]; then
    break
  fi
  echo "No $workflow run for head $HEAD_SHA yet; waiting for it to start..."
  remaining=$(( discovery_deadline - $(date +%s) ))
  if [ "$remaining" -gt 10 ]; then remaining=10; fi
  if [ "$remaining" -gt 0 ]; then sleep "$remaining"; fi
done

read_deadline=$deadline
cancelled_run=""
for run in $candidates; do
  # Attempt the re-run replaces; 0 while none was requested.
  rerun_from=0
  while :; do
    api_read "jobs for run $run" "$repo/actions/runs/$run/jobs?per_page=100" \
      "[.jobs[] | select(.name == \"$job\")] | last
        | if . == null then \"missing\"
          elif .status != \"completed\" or (.run_attempt != null and .run_attempt <= $rerun_from) then \"running\"
          elif .run_attempt == null then \"inconsistent\"
          else ([.steps[]? | select(.name == \"$identity\") | .conclusion] | last // \"absent\") as \$verdict
            | if (\$verdict == \"absent\" or \$verdict == \"skipped\")
                and ([.steps[]? | select(.name == \"$label_step\") | .conclusion] | last) == \"failure\"
              then \"unlabelled\"
              elif \$verdict == \"success\" and .conclusion != \"success\" then \"inconsistent\"
              else \$verdict end + \" \" + (.run_attempt | tostring)
          end"
    read -r state attempt <<< "$reply"
    if [ "$state" != running ]; then
      # The jobs endpoint can still show the previous attempt after a rerun.
      api_read "attempt for run $run" "$repo/actions/runs/$run" '[.status, .run_attempt] | @tsv'
      read -r status latest <<< "$reply"
      if [ -z "$status" ] || ! [[ "$latest" =~ ^[1-9][0-9]*$ ]]; then
        infrastructure_error "attempt for run $run"
      # An observer may outlive the gate. Only wait for an undecided gate
      # or for the jobs list to catch up with a newer attempt.
      elif [ "$status" != completed ] && { [ "$state" = missing ] || [ "$attempt" != "$latest" ]; }; then
        state=running
      elif [ "$state" = missing ]; then
        state=absent
      elif [ "$attempt" != "$latest" ] || [ "$state" = inconsistent ]; then
        infrastructure_error "gate for attempt $latest of run $run"
      fi
    fi
    case "$state" in
      success)
        stop_if_obsolete
        echo "Run $run passed $job for pull request #$PR_NUMBER at head $HEAD_SHA, base $BASE_SHA."
        exit 0
        ;;
      cancelled)
        # The gate itself never decided: an earlier run may have.
        echo "Run $run cancelled $job before its verdict; checking earlier runs."
        cancelled_run="$run"
        break
        ;;
      failure|timed_out)
        api_read "cancelled jobs for run $run" "$repo/actions/runs/$run/jobs?per_page=100" \
          '[.jobs[] | select(.conclusion == "cancelled") |
            if .runner_id == 0 and .runner_name == "" and .steps == []
            then .name + " (no runner assigned)" else .name end] | join(", ")'
        cancelled_jobs="$reply"
        if [ -n "$cancelled_jobs" ]; then
          echo "::error::Run $run did not pass $job because these jobs were cancelled, not failed: $cancelled_jobs. Re-run them: https://github.com/$GITHUB_REPOSITORY/actions/runs/$run"
        else
          echo "::error::Run $run did not pass $job for this pull request state ($state): https://github.com/$GITHUB_REPOSITORY/actions/runs/$run"
        fi
        exit 1
        ;;
      unlabelled)
        if [ "$rerun_from" -ne 0 ]; then
          echo "::error::Run $run still saw no $label label after its re-run: https://github.com/$GITHUB_REPOSITORY/actions/runs/$run"
          exit 1
        fi
        # The attempt that saw no label: a later one replaces it.
        stop_if_obsolete
        rerun_from="$attempt"
        if gh api -X POST "$repo/actions/runs/$run/rerun" >/dev/null 2>&1; then
          echo "Run $run predates the $label label: re-running it."
          continue
        fi
        api_read "attempt for run $run" "$repo/actions/runs/$run" '.run_attempt // 0'
        if [ "$reply" -gt "$rerun_from" ]; then
          echo "Run $run is already being re-run."
        else
          echo "::error::Could not re-run $workflow run $run (a fork's token is read-only). A maintainer can use \"Re-run all jobs\" on https://github.com/$GITHUB_REPOSITORY/actions/runs/$run: it reads the labels live."
          exit 1
        fi
        ;;
      running|missing)
        stop_if_obsolete
        poll=30
        if [ "$(date +%s)" -ge "$deadline" ]; then
          # The upstream run has not failed: stay pending, do not report red.
          if [ -z "${holding:-}" ]; then
            holding=1
            echo "::warning::Run $run is still running $job after ${wait_seconds}s. This check stays pending; GitHub ends it as cancelled at the job timeout and CI Verdict Re-arm re-runs it when that run completes: https://github.com/$GITHUB_REPOSITORY/actions/runs/$run"
          fi
          poll=60
        fi
        echo "Waiting for run $run..."
        sleep "$poll"
        ;;
      *)
        # Skipped or absent: that run tested another state.
        break
        ;;
    esac
  done
done

if [ -n "${cancelled_run:-}" ]; then
  echo "::error::Run $cancelled_run was cancelled before $job decided, and no earlier run tested this state. Re-run it: https://github.com/$GITHUB_REPOSITORY/actions/runs/$cancelled_run"
  exit 1
fi
echo "::error::No $workflow run tested pull request #$PR_NUMBER at head $HEAD_SHA, base $BASE_SHA. If one is still starting, CI Verdict Re-arm re-runs this check when it completes; otherwise push a commit, or close and reopen the pull request, to run it."
exit 1
