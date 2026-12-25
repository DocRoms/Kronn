#!/usr/bin/env bats
# scripts/ci/rearm_verdict.sh against a stubbed `gh` (tests/bats/ci_stubs.bash),
# and the security shape of the workflow that runs it.

load test_helper
load ci_stubs

SHA="0123456789abcdef0123456789abcdef01234567"
WORKFLOW="${BATS_TEST_DIRNAME}/../../.github/workflows/ci-verdict-rearm.yml"

setup() {
    install_ci_stubs
    unset UPSTREAM_STARTED_AT UPSTREAM_CONCLUSION
    export GITHUB_REPOSITORY=o/r UPSTREAM_PATH=.github/workflows/ci-build.yml HEAD_SHA="$SHA" REARM_WAIT_SECONDS=0
}

teardown() {
    rm -rf "$TEST_TMPDIR"
}

# verdict_runs <run id>...: the CI Verdict runs of the head.
verdict_runs() {
    local items="" id
    for id in "$@"; do
        items="${items:+$items,}{\"id\":$id,\"head_sha\":\"$HEAD_SHA\"}"
    done
    printf '{"workflow_runs":[%s]}' "$items" > "$FIXTURES/actions_workflows_ci-verdict.yml_runs.json"
}

# verdict_run <run id> <status>
verdict_run() {
    printf '{"status":"%s"}' "$2" > "$FIXTURES/actions_runs_$1.json"
}

# gate_job <run id> <job id> <gate> <status> <conclusion> [step conclusion]
gate_job() {
    printf '{"jobs":[{"id":%s,"name":"%s","status":"%s","conclusion":%s,"steps":[{"name":"Repeat","conclusion":"%s"}]},{"id":999,"name":"other","status":"completed","conclusion":"cancelled","steps":[]}]}' \
        "$2" "$3" "$4" "$5" "${6:-success}" > "$FIXTURES/actions_runs_$1_jobs.json"
}

rearm() {
    run "${PROJECT_ROOT}/scripts/ci/rearm_verdict.sh"
}

@test "rearm: a gate job that timed out is re-run once its upstream run completed" {
    verdict_runs 500
    verdict_run 500 completed
    gate_job 500 555 ci-build-gates completed '"cancelled"' cancelled
    rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
    assert_output --partial "Re-ran ci-build-gates of CI Verdict run 500"
}

@test "rearm: CI Tests re-runs the quality gate, not the build gate" {
    export UPSTREAM_PATH=.github/workflows/ci-test.yml
    verdict_runs 500
    verdict_run 500 completed
    printf '{"jobs":[{"id":11,"name":"ci-build-gates","status":"completed","conclusion":"cancelled","steps":[]},{"id":22,"name":"ci-quality-gates","status":"completed","conclusion":"cancelled","steps":[]}]}' \
        > "$FIXTURES/actions_runs_500_jobs.json"
    rearm
    assert_success
    posted "repos/o/r/actions/jobs/22/rerun"
    not_posted "repos/o/r/actions/jobs/11/rerun"
}

@test "rearm: a job cut off but reported failed (cancelled step) is re-run" {
    verdict_runs 500
    verdict_run 500 completed
    gate_job 500 555 ci-build-gates completed '"failure"' cancelled
    rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
}

@test "rearm: a gate that passed is left alone" {
    verdict_runs 500
    verdict_run 500 completed
    gate_job 500 555 ci-build-gates completed '"success"'
    rearm
    assert_success
    assert_output --partial "nothing to re-arm"
    no_post
}

@test "rearm: a gate that failed before the upstream run completed is re-run (KT-1523)" {
    # "No run tested this head" on the label event, red; CI Tests then passed.
    verdict_runs 500
    verdict_run 500 completed
    gate_job 500 555 ci-build-gates completed '"failure"' failure
    rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
    assert_output --partial "Re-ran ci-build-gates of CI Verdict run 500"
}

@test "rearm: a gate that failed on its label guard is re-run, the guard reads labels live (#507)" {
    # The guard judged a stale label list (reopen, or a replayed payload). The
    # re-run reads the labels as they are now, so it is not worth leaving red.
    verdict_runs 500
    verdict_run 500 completed
    cat > "$FIXTURES/actions_runs_500_jobs.json" <<'JSON'
{"jobs":[{"id":555,"name":"ci-build-gates","status":"completed","conclusion":"failure","run_attempt":1,
  "steps":[{"name":"Require the ci-build label","conclusion":"failure"},
           {"name":"Repeat the CI Build verdict for this pull request","conclusion":"skipped"}]}]}
JSON
    rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
}

@test "rearm: a label that is really absent is re-run at most REARM_MAX_ATTEMPTS times" {
    verdict_runs 500
    verdict_run 500 completed
    cat > "$FIXTURES/actions_runs_500_jobs.json" <<'JSON'
{"jobs":[{"id":555,"name":"ci-build-gates","status":"completed","conclusion":"failure","run_attempt":3,
  "steps":[{"name":"Require the ci-build label","conclusion":"failure"}]}]}
JSON
    rearm
    assert_success
    assert_output --partial "nothing to re-arm"
    no_post
}

@test "rearm: a failed gate already re-run REARM_MAX_ATTEMPTS times is left alone" {
    verdict_runs 500
    verdict_run 500 completed
    cat > "$FIXTURES/actions_runs_500_jobs.json" <<'JSON'
{"jobs":[{"id":555,"name":"ci-build-gates","status":"completed","conclusion":"failure","run_attempt":3,
  "steps":[{"name":"Repeat","conclusion":"failure"}]}]}
JSON
    rearm
    assert_success
    no_post
    REARM_MAX_ATTEMPTS=4 rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
}

# The verdict and the upstream run count attempts independently. The final
# cleanup can finish well after the step that actually read the old result.
failed_comparison() {
    verdict_runs 500
    verdict_run 500 completed
    cat > "$FIXTURES/actions_runs_500_jobs.json" <<JSON
{"jobs":[{"id":555,"name":"ci-build-gates","status":"completed","conclusion":"failure",
 "run_attempt":$1,"completed_at":"2026-12-25T20:06:00Z","steps":[
  {"name":"Repeat the CI Build verdict for this pull request","conclusion":"failure","completed_at":"$2"},
  {"name":"Supersede this gate's earlier check runs on the same head","conclusion":"success"}]}]}
JSON
    export UPSTREAM_STARTED_AT=2026-12-25T19:44:43Z
}

@test "rearm: a later upstream attempt supersedes a red verdict even past the attempt cap" {
    failed_comparison 9 2026-12-25T19:41:00Z
    UPSTREAM_CONCLUSION=success rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
}

@test "rearm: a real failure already read from the latest attempt is left alone" {
    failed_comparison 1 2026-12-25T20:04:13Z
    UPSTREAM_CONCLUSION=failure rearm
    assert_success
    no_post
}

@test "rearm: a failure of a newer attempt still replaces the earlier result" {
    failed_comparison 3 2026-12-25T19:42:00Z
    UPSTREAM_CONCLUSION=failure rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
}

@test "rearm: missing or malformed timestamps cannot override the attempt cap" {
    failed_comparison 5 2026-12-25T19:42:00Z
    UPSTREAM_STARTED_AT=invalid UPSTREAM_CONCLUSION=success rearm
    assert_success
    no_post
    failed_comparison 5 ""
    UPSTREAM_CONCLUSION=success rearm
    assert_success
    no_post
}

@test "rearm: only the newest verdict run of the head is touched" {
    verdict_runs 400 500
    verdict_run 500 completed
    gate_job 500 555 ci-build-gates completed '"cancelled"' cancelled
    # Run 400 has no fixture: reading it would fail.
    rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
    no_call "actions/runs/400"
}

@test "rearm: a verdict run still going is awaited, then its cut-off job is re-run" {
    export REARM_WAIT_SECONDS=600
    verdict_runs 500
    verdict_run 500 in_progress
    gate_job 500 555 ci-build-gates completed '"cancelled"' cancelled
    on_sleep "printf '{\"status\":\"completed\"}' > \"$FIXTURES/actions_runs_500.json\""
    rearm
    assert_success
    [ "$(sleeps)" -eq 1 ]
    posted "repos/o/r/actions/jobs/555/rerun"
}

@test "rearm: a sibling gate that keeps polling does not make it re-run anything" {
    export REARM_WAIT_SECONDS=600
    verdict_runs 500
    verdict_run 500 in_progress
    gate_job 500 555 ci-build-gates in_progress null
    # The running job finishes on its own, passing, before the run completes.
    on_sleep "printf '{\"status\":\"completed\"}' > \"$FIXTURES/actions_runs_500.json\"; sed -i.bak 's/in_progress/completed/; s/null/\"success\"/' \"$FIXTURES/actions_runs_500_jobs.json\""
    rearm
    assert_success
    no_post
}

@test "rearm: a verdict run that never completes ends with a warning, not a failure" {
    verdict_runs 500
    verdict_run 500 in_progress
    rearm
    assert_success
    assert_output --partial "Gave up re-arming ci-build-gates of run 500"
    no_post
}

@test "rearm: a refused re-run warns by hand and still exits 0" {
    verdict_runs 500
    verdict_run 500 completed
    gate_job 500 555 ci-build-gates completed '"cancelled"' cancelled
    POST_REFUSED=rerun rearm
    assert_success
    assert_output --partial "Could not re-run ci-build-gates of run 500"
    assert_output --partial "Re-run CI Verdict by hand"
}

@test "rearm: a head without a verdict run has nothing to re-arm" {
    verdict_runs
    rearm
    assert_success
    assert_output --partial "nothing to re-arm"
    no_post
}

@test "rearm: a workflow without a gate asks nothing of GitHub" {
    UPSTREAM_PATH=.github/workflows/docker.yml rearm
    assert_success
    [ ! -e "$FIXTURES/calls.log" ]
}

@test "rearm: a head that is not a commit SHA asks nothing of GitHub" {
    HEAD_SHA='x"; touch pwned; "' rearm
    assert_success
    [ ! -e "$FIXTURES/calls.log" ]
}

# The workflow gets a write token whatever the pull request is: its shape is
# part of the contract.

@test "rearm workflow: starts on workflow_run only, never on pull_request events" {
    run grep -nE '^on:|^  [a-z_]+:$' "$WORKFLOW"
    assert_output --partial "workflow_run:"
    refute_output --partial "pull_request"
    refute_output --partial "push:"
}

@test "rearm workflow: minimal permissions, nothing at the top level" {
    grep -qx 'permissions: {}' "$WORKFLOW"
    run awk '/^    permissions:/{f=1; next} f && /^      /{print; next} f{exit}' "$WORKFLOW"
    assert_output "      actions: write
      contents: read"
}

@test "rearm workflow: checks out the default branch only, without credentials" {
    grep -q 'ref: ${{ github.event.repository.default_branch }}' "$WORKFLOW"
    grep -q 'persist-credentials: false' "$WORKFLOW"
    # No other ref is ever named.
    [ "$(grep -c '^ *ref:' "$WORKFLOW")" -eq 1 ]
}

@test "rearm workflow: pull-request controlled values reach the shell through env only" {
    # Every use of the event payload is a job guard or an env assignment.
    run grep -n 'github\.event\.workflow_run' "$WORKFLOW"
    local line
    while IFS= read -r line; do
        [[ "$line" =~ :\ +(if:|UPSTREAM_PATH:|UPSTREAM_STARTED_AT:|UPSTREAM_CONCLUSION:|HEAD_SHA:) ]] || { echo "unexpected use: $line"; return 1; }
    done <<<"$output"
    # And the single script it runs is ours, with no inline expression.
    [ "$(grep -c '^ *run:' "$WORKFLOW")" -eq 1 ]
    grep -qx '        run: scripts/ci/rearm_verdict.sh' "$WORKFLOW"
    grep -qF 'UPSTREAM_STARTED_AT: ${{ github.event.workflow_run.run_started_at }}' "$WORKFLOW"
    grep -qF 'UPSTREAM_CONCLUSION: ${{ github.event.workflow_run.conclusion }}' "$WORKFLOW"
}

@test "rearm: a cancelled earlier revision cannot trigger a rerun of the live gate" {
    local previous="1111111111111111111111111111111111111111"
    verdict_runs 500
    verdict_run 500 completed
    gate_job 500 555 ci-build-gates completed '"failure"' failure
    HEAD_SHA="$previous" rearm
    assert_success
    no_post
    rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
    [ "$(grep -c '^POST ' "$FIXTURES/calls.log")" -eq 1 ]
}
@test "rearm: the workflow file selects the gate even when a PR run has a custom name" {
    grep -qF 'UPSTREAM_PATH: ${{ github.event.workflow_run.path }}' "$WORKFLOW"
    export UPSTREAM_NAME="CI Build · PR #12" UPSTREAM_PATH=.github/workflows/ci-build.yml
    verdict_runs 500
    verdict_run 500 completed
    gate_job 500 555 ci-build-gates completed '"failure"' failure
    rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
}

@test "rearm: a ref suffix in the workflow path still selects the correct gate" {
    verdict_runs 500
    verdict_run 500 completed
    gate_job 500 555 ci-quality-gates completed '"failure"' failure
    UPSTREAM_PATH=.github/workflows/ci-test.yml@refs/heads/main rearm
    assert_success
    posted "repos/o/r/actions/jobs/555/rerun"
    refute_output --partial "@refs/heads/main"
}
