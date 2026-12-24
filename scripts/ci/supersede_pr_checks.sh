#!/usr/bin/env bash
# KT-2592. A late rerun must never gain the right to cancel a newer revision.
# Take a snapshot before cancelling anything and recheck the live head before
# each POST. The only possible targets are older immutable run IDs.
set -euo pipefail

[ "$GITHUB_EVENT_NAME" = workflow_run ] && [ "$GITHUB_RUN_ATTEMPT" = 1 ] || exit 0
# As in rearm_verdict.sh, GitHub can append @ref to the path.
upstream="$(jq -r '.workflow_run.path // .workflow.path' "$GITHUB_EVENT_PATH")"
case "${upstream%%@*}" in
  .github/workflows/ci-test.yml) workflow=ci-test.yml; title="CI Tests" ;;
  .github/workflows/ci-build.yml) workflow=ci-build.yml; title="CI Build" ;;
  *) exit 0 ;;
esac

repo="repos/$GITHUB_REPOSITORY"
request="$(jq -er '
  select(.action == "requested") | .workflow_run
  | select(.event == "pull_request" and (.run_attempt == null or .run_attempt == 1)
      and (.id | type == "number" and . > 0)
      and (.head_repository.id | type == "number" and . > 0)
      and (.head_branch | strings | length > 0)
      and (.head_sha | strings | test("^[0-9a-f]{40}$")))
  | .id' "$GITHUB_EVENT_PATH")" || exit 0
[[ "$request" =~ ^[1-9][0-9]*$ ]] || exit 0

# The requested event can predate the computed run title. Never print its text.
jq -r '.workflow_run
  | (.display_title | if type != "string" or . == "" then "missing"
      elif endswith(" · synchronize") then "synchronize" else "other" end) as $suffix
  | "Run \(.id) requested event: attempt=\(.run_attempt // "missing"), title suffix=\($suffix)"' "$GITHUB_EVENT_PATH"

# Do not rely on the computed run name being ready at request time.
# Read the action from the exact run. Forks can lack PR associations,
# but any associations we do have must agree.
request_pr() {
  gh api "$repo/actions/runs/$request" | jq -er --slurpfile event "$GITHUB_EVENT_PATH" \
    --arg title "$title" --arg path ".github/workflows/$workflow" '
    $event[0].workflow_run as $source
    | select(.id == $source.id and .event == "pull_request" and .run_attempt == 1
        and (.path | split("@")[0]) == $path
        and .head_repository.id == $source.head_repository.id
        and .head_branch == $source.head_branch and .head_sha == $source.head_sha)
    | (.display_title | strings
        | capture("^" + $title + " · PR #(?<pr>[1-9][0-9]*) · (?<action>opened|reopened|synchronize)$")) as $name
    | select(all(., $source; (.pull_requests | length) == 0
        or (.pull_requests | map(.number)) == [($name.pr | tonumber)]))
    | if $name.action == "synchronize" then $name.pr else "skip" end'
}

for attempt in 1 2 3; do
  if pr="$(request_pr)"; then break; fi
  if [ "$attempt" -eq 3 ]; then
    echo "::warning::Could not verify $workflow run $request. Keeping existing runs."
    exit 0
  fi
  sleep 5
done
[[ "$pr" =~ ^[1-9][0-9]*$ ]] || exit 0
echo "Run $request verified run action: synchronize (PR #$pr)."
branch="$(jq -er '.workflow_run.head_branch | @uri' "$GITHUB_EVENT_PATH")"

still_current() {
  gh api "$repo/pulls/$pr" | jq -e --slurpfile event "$GITHUB_EVENT_PATH" --arg pr "$pr" '
    $event[0].workflow_run as $source
    | .state == "open" and (.number | tostring) == $pr
      and .head.repo.id == $source.head_repository.id
      and .head.ref == $source.head_branch and .head.sha == $source.head_sha' >/dev/null
}

retire() {
  local snapshot ids run attempt
  # The runs list can lag behind the requested event.
  for attempt in 1 2 3; do
    still_current || return 0
    snapshot="$(gh api "$repo/actions/workflows/$workflow/runs?event=pull_request&branch=$branch&per_page=100" --jq '.workflow_runs')"
    ids="$(jq -r --slurpfile event "$GITHUB_EVENT_PATH" --arg title "$title · PR #$pr" --arg pr "$pr" '
      $event[0].workflow_run as $source
      | map(select(.event == "pull_request" and .head_repository.id == $source.head_repository.id
          and .head_branch == $source.head_branch and (.id | type == "number")
          and (if (.pull_requests | length) == 0 then
                 .display_title == $title or .display_title == ($title + " · opened")
                 or .display_title == ($title + " · reopened") or .display_title == ($title + " · synchronize")
               else (.pull_requests | map(.number)) == [($pr | tonumber)] end)))
      | if any(.[]; .id == $source.id and .head_sha == $source.head_sha
               and .run_attempt == 1 and .display_title == ($title + " · synchronize"))
        then
          map(select(.id < $source.id and .head_sha != $source.head_sha
            and (.head_sha | strings | test("^[0-9a-f]{40}$"))
            and (.status == "in_progress" or .status == "queued" or .status == "waiting"
                 or .status == "pending" or .status == "requested")).id)
          | unique[]
        else "waiting" end' <<< "$snapshot")"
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

retire
