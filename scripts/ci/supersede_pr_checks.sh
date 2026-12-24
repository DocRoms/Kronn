#!/usr/bin/env bash
# KT-2592. A late rerun must never gain the right to cancel a newer revision.
# Take a snapshot before cancelling anything and recheck the live head before
# each POST. The only possible targets are older immutable run IDs.
set -euo pipefail

[ "$GITHUB_EVENT_NAME" = pull_request_target ] && [ "$GITHUB_RUN_ATTEMPT" = 1 ] || exit 0
[ "$(jq -r '.action' "$GITHUB_EVENT_PATH")" = synchronize ] || exit 0
pr="$(jq -er '.number' "$GITHUB_EVENT_PATH")"
head="$(jq -er '.pull_request.head.sha' "$GITHUB_EVENT_PATH")"
source_id="$(jq -er '.pull_request.head.repo.id' "$GITHUB_EVENT_PATH")"
branch="$(jq -er '.pull_request.head.ref | @uri' "$GITHUB_EVENT_PATH")"
[[ "$pr" =~ ^[1-9][0-9]*$ && "$head" =~ ^[0-9a-f]{40}$ && "$source_id" =~ ^[1-9][0-9]*$ ]] || exit 1
repo="repos/$GITHUB_REPOSITORY"

still_current() {
  local live
  live="$(gh api "$repo/pulls/$pr" --jq 'select(.state == "open") | .head.sha')" || return 1
  [ "$live" = "$head" ]
}

retire() {
  local workflow="$1" title="$2" snapshot ids run attempt
  # The pull_request_target event may arrive before the test or build run
  # exists. Without a replacement we have no cutoff and cancel nothing.
  for attempt in 1 2 3; do
    still_current || return 0
    snapshot="$(gh api "$repo/actions/workflows/$workflow/runs?event=pull_request&branch=$branch&per_page=100" --jq '.workflow_runs')"
    # GitHub can omit the PR association on an older SHA. In that case also
    # require the explicit PR run-name. Never infer identity from a branch alone.
    ids="$(jq -r --slurpfile event "$GITHUB_EVENT_PATH" --arg title "$title · PR #$pr" '
      $event[0].pull_request.head as $source
      | map(select(.event == "pull_request" and .head_repository.id == $source.repo.id
          and .head_branch == $source.ref and (.id | type == "number")
          and (if (.pull_requests | length) == 0 then .display_title == $title
               else (.pull_requests | map(.number)) == [$event[0].number] end)))
      | (map(select(.head_sha == $source.sha).id) | max) as $cutoff
      | if $cutoff == null then "waiting" else
          map(select(.id < $cutoff and .head_sha != $source.sha
            and (.head_sha | strings | test("^[0-9a-f]{40}$"))
            and (.status == "in_progress" or .status == "queued" or .status == "waiting"
                 or .status == "pending" or .status == "requested")).id)
          | unique[] end' <<< "$snapshot")"
    [ "$ids" = waiting ] || break
    if [ "$attempt" -eq 3 ]; then
      echo "::warning::No replacement $workflow run visible for PR #$pr. Keeping existing runs."
      return 0
    fi
    sleep 5
  done
  for run in $ids; do
    [[ "$run" =~ ^[1-9][0-9]*$ ]] || exit 1
    still_current || return 0
    if gh api -X POST "$repo/actions/runs/$run/cancel" >/dev/null 2>&1; then
      echo "Requested cancellation of obsolete $workflow run $run for PR #$pr."
    else
      echo "::warning::Could not cancel obsolete $workflow run $run. It may have finished."
    fi
  done
}

retire ci-test.yml "CI Tests"
retire ci-build.yml "CI Build"
