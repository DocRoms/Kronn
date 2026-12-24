#!/usr/bin/env bats
load test_helper
load ci_stubs

A=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
B=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
C=cccccccccccccccccccccccccccccccccccccccc

setup() {
    install_ci_stubs
    export GITHUB_REPOSITORY=o/r GITHUB_EVENT_NAME=workflow_run GITHUB_RUN_ATTEMPT=1
    export GITHUB_EVENT_PATH="$FIXTURES/event" GITHUB_OUTPUT="$FIXTURES/output"
    export PR_NUMBER=7 EVENT_NAME=pull_request
    event synchronize "$B"
    live "$B"
    workflows "$A" "$B"
}

teardown() {
    rm -rf "$TEST_TMPDIR"
}

event() {
    local kind=${3:-test} title="CI Tests" id=110
    if [ "$kind" = build ]; then title="CI Build"; id=210; fi
    jq -n --arg sha "$2" --arg path ".github/workflows/ci-$kind.yml" \
        --arg title "$title · PR #7 · $1" --argjson id "$id" '
        {action:"requested",workflow_run:{
          id:$id,event:"pull_request",path:$path,run_attempt:1,
          head_repository:{id:17},head_branch:"feature/shared",head_sha:$sha,
          display_title:$title,pull_requests:[]}}' > "$GITHUB_EVENT_PATH"
    jq '.workflow_run' "$GITHUB_EVENT_PATH" > "$FIXTURES/actions_runs_$id.json"
}

change_json() {
    jq "$2" "$1" > "$FIXTURES/changed"
    mv "$FIXTURES/changed" "$1"
}

live() {
    jq -n --arg sha "$1" '{state:"open",number:7,head:{sha:$sha,repo:{id:17},ref:"feature/shared"},
        labels:[{name:"ci-build"},{name:"ci-test"}]}' > "$FIXTURES/pulls_7.json"
}

# Both workflows share the two revisions. Simulate an empty PR association,
# a second fork with the same branch name, and a stacked PR in the same fork.
workflows() {
    local kind start title
    for kind in test build; do
        if [ "$kind" = test ]; then start=100; title="CI Tests"; else start=200; title="CI Build"; fi
        jq -n --arg a "$1" --arg b "$2" --arg title "$title · PR #7" --argjson n "$start" '
            def item($i; $sha): {id:($n+$i),run_attempt:1,event:"pull_request",status:"in_progress",
              head_repository:{id:17},head_branch:"feature/shared",head_sha:$sha,
              display_title:$title,pull_requests:[]};
            {workflow_runs:[
              item(0;$a),
              (item(1;$a) + {status:"queued",display_title:($title + " · opened"),pull_requests:[{number:7}]}),
              (item(2;$a) + {head_repository:{id:18}}),
              (item(3;$a) + {head_branch:"another"}),
              (item(4;$a) + {pull_requests:[{number:8}]}),
              (item(5;$a) + {display_title:"another PR"}),
              (item(6;$a) + {event:"push"}),
              (item(7;$a) + {event:"workflow_dispatch"}),
              (item(8;$a) + {status:"completed"}),
              (item(9;$b) + {run_attempt:2}),
              (item(10;$b) + {display_title:($title + " · synchronize")}),
              item(11;$a),
              (item(12;$b) + {display_title:($title + " · synchronize")}),
              (item(-1;$a) + {display_title:($title + "0 · synchronize")}),
              (item(-2;$a) + {pull_requests:[{number:7},{number:8}]}),
              (item(-3;$a) + {display_title:($title + " · arbitrary")})
            ]}' > "$FIXTURES/actions_workflows_ci-$kind.yml_runs.json"
    done
}

retire() {
    run "$PROJECT_ROOT/scripts/ci/supersede_pr_checks.sh"
    assert_success
}

@test "supersede: a requested event without a calculated title still retires obsolete tests and builds" {
    local kind
    for kind in test build; do
        event synchronize "$B" "$kind"
        change_json "$GITHUB_EVENT_PATH" 'del(.workflow_run.display_title, .workflow_run.run_attempt)'
        retire
        assert_output --partial 'requested event: attempt=missing, title suffix=missing'
        assert_output --partial 'verified run action: synchronize'
    done
    for id in 110 210; do
        grep -qx "GET repos/o/r/actions/runs/$id" "$FIXTURES/calls.log"
    done
    for id in 100 101 200 201; do
        posted "repos/o/r/actions/runs/$id/cancel"
    done
    [ "$(grep -c '^POST ' "$FIXTURES/calls.log")" -eq 4 ]
}

@test "supersede: wait for the requested run's title when the REST API lags too" {
    change_json "$GITHUB_EVENT_PATH" '.workflow_run.display_title = "PR title"'
    mv "$FIXTURES/actions_runs_110.json" "$FIXTURES/ready"
    jq '.display_title = null' "$FIXTURES/ready" > "$FIXTURES/actions_runs_110.json"
    on_sleep 'cp "$FIXTURES/ready" "$FIXTURES/actions_runs_110.json"'
    retire
    assert_output --partial 'requested event: attempt=1, title suffix=other'
    refute_output --partial 'PR title'
    assert_output --partial 'verified run action: synchronize'
    [ "$(sleeps)" -eq 1 ]
    posted "repos/o/r/actions/runs/100/cancel"
}

@test "supersede: the API run must match the request and authorize synchronization" {
    local edit
    for edit in '.id=111' '.run_attempt=2' '.event="push"' '.head_branch="other"' '.head_repository.id=18' \
        '.head_sha="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"' '.path=".github/workflows/ci-build.yml"' \
        '.pull_requests=[{number:8}]' '.display_title="CI Build · PR #7 · synchronize"' \
        '.display_title="CI Tests · PR #7 · synchronize extra"' '.display_title="CI Tests · PR #7 · opened"' \
        'del(.display_title)'; do
        event synchronize "$B"
        change_json "$FIXTURES/actions_runs_110.json" "$edit"
        retire
        refute_output --partial 'verified run action: synchronize'
    done
    rm "$FIXTURES/actions_runs_110.json"
    retire
    no_post
    no_call "/actions/workflows/"
}

@test "supersede: only older PR runs of the matching repo, branch, PR and workflow are cancelled" {
    retire
    assert_output --partial 'requested event: attempt=1, title suffix=synchronize'
    assert_output --partial 'verified run action: synchronize'
    refute_output --partial 'CI Tests · PR'
    no_call "/ci-build.yml/runs"
    grep -q 'branch=feature%2Fshared&' "$FIXTURES/calls.log"
    event synchronize "$B" build
    change_json "$GITHUB_EVENT_PATH" '.workflow_run.pull_requests=[{number:7}]'
    retire
    for id in 100 101 200 201; do
        posted "repos/o/r/actions/runs/$id/cancel"
    done
    [ "$(grep -c '^POST ' "$FIXTURES/calls.log")" -eq 4 ]
    for label in ci-test ci-build; do
        EXPECTED_HEAD="$B" run "$PROJECT_ROOT/scripts/ci/require_label.sh" "$label" missing
        assert_success
        assert_output --partial "carries the $label label"
    done
}

@test "supersede: fork runs with the new action marker and no association can retire" {
    change_json "$FIXTURES/actions_workflows_ci-test.yml_runs.json" '
        .workflow_runs[0].display_title = "CI Tests · PR #7 · reopened"
        | .workflow_runs[1].pull_requests = []'
    retire
    posted "repos/o/r/actions/runs/100/cancel"
    posted "repos/o/r/actions/runs/101/cancel"
    [ "$(grep -c '^POST ' "$FIXTURES/calls.log")" -eq 2 ]
}

@test "supersede: a workflow path with a ref still selects only the requesting workflow" {
    change_json "$GITHUB_EVENT_PATH" '.workflow.path = (.workflow_run.path + "@refs/pull/7/merge") | del(.workflow_run.path)'
    change_json "$FIXTURES/actions_runs_110.json" '.path += "@refs/pull/7/merge"'
    echo "HTTP 404" > "$FIXTURES/actions_runs_110.errors"
    retire
    [ "$(sleeps)" -eq 1 ]
    posted "repos/o/r/actions/runs/100/cancel"
    no_call "/ci-build.yml/runs"
}

@test "supersede: a middle push delayed while listing runs cannot act after a third push" {
    jq --arg c "$C" '.head.sha=$c' "$FIXTURES/pulls_7.json" > "$FIXTURES/new"
    echo 'cp "$FIXTURES/new" "$FIXTURES/pulls_7.json"' > "$FIXTURES/actions_workflows_ci-test.yml_runs.hook"
    retire
    no_post
    grep -q '^GET .*ci-test.yml/runs' "$FIXTURES/calls.log"
    event synchronize "$C"
    workflows "$B" "$C"
    retire
    event synchronize "$C" build
    retire
    [ "$(grep -c '^POST ' "$FIXTURES/calls.log")" -eq 4 ]
    for id in 109 110 209 210; do not_posted "repos/o/r/actions/runs/$id/cancel"; done
}

@test "supersede: no change by a manual, label, reopen, rerun or stale event" {
    GITHUB_EVENT_NAME=workflow_dispatch retire
    GITHUB_EVENT_NAME=push retire
    GITHUB_RUN_ATTEMPT=2 retire
    for action in labeled unlabeled opened reopened edited; do
        event "$action" "$B"
        retire
    done
    event synchronize "$A"
    retire
    no_post
    no_call "/actions/workflows/"
}

@test "supersede: reject unrelated requests, upstream reruns and conflicting PR numbers" {
    local edit
    for edit in '.action="completed"' '.workflow_run.event="push"' '.workflow_run.run_attempt=2' \
        '.workflow_run.path=".github/workflows/ci-verdict.yml"' \
        '.workflow_run.pull_requests=[{number:8}]' '.workflow_run.pull_requests=[{number:7},{number:8}]' \
        '.workflow_run.id="110/rerun"' '.workflow_run.id=null'; do
        event synchronize "$B"
        change_json "$GITHUB_EVENT_PATH" "$edit"
        retire
    done
    no_post
    no_call "/actions/workflows/"
}

@test "supersede: a fork title cannot authorize a different source, branch or closed PR" {
    local edit
    for edit in '.head.repo.id=18' '.head.ref="other"' '.state="closed"'; do
        live "$B"
        change_json "$FIXTURES/pulls_7.json" "$edit"
        retire
    done
    no_post
    no_call "/actions/workflows/"
}

@test "supersede: only the requesting run supplies the cutoff, even with a later run on the same SHA" {
    local edit
    for edit in '.id=1111' '.run_attempt=2' '.display_title="CI Tests · PR #7 · opened"' \
        '.pull_requests=[{number:8}]' '.head_repository.id=18'; do
        workflows "$A" "$B"
        change_json "$FIXTURES/actions_workflows_ci-test.yml_runs.json" "(.workflow_runs[] | select(.id==110)) |= ($edit)"
        retire
    done
    no_post
}

@test "supersede: unreadable head or missing replacement never authorizes cancellation" {
    rm "$FIXTURES/pulls_7.json"
    retire
    no_post
    live "$B"
    workflows "$A" "$C"
    retire
    no_post
}

@test "supersede: stale test and build reruns exit before the label or any work" {
    for label in ci-test ci-build; do
        EXPECTED_HEAD="$A" run "$PROJECT_ROOT/scripts/ci/require_label.sh" "$label" missing
        assert_success
        grep -qx 'obsolete=true' "$GITHUB_OUTPUT"
        refute_output --partial "::error::"
        refute_output --partial "carries the"
        no_post
    done
}

@test "supersede: the write token only runs default branch code and the job needs no computed title" {
    local file="$PROJECT_ROOT/.github/workflows/ci-supersede.yml"
    grep -qx '  workflow_run:' "$file"
    grep -qxF '    workflows: ["CI Tests", "CI Build"]' "$file"
    grep -qxF '    types: [requested]' "$file"
    grep -qF "github.event.workflow_run.event == 'pull_request'" "$file"
    grep -qF 'github.run_attempt == 1' "$file"
    run grep -E 'workflow_run\.(display_title|run_attempt)' "$file"
    assert_failure 1
    grep -qx 'permissions: {}' "$file"
    grep -qx '      actions: write' "$file"
    grep -qx '      pull-requests: read' "$file"
    grep -qx '      contents: read' "$file"
    grep -qF 'ref: ${{ github.event.repository.default_branch }}' "$file"
    grep -q 'persist-credentials: false' "$file"
    [ "$(grep -c 'uses:' "$file")" -eq 1 ]
    [ "$(grep -c ': write' "$file")" -eq 1 ]
    run grep -E 'run:.*\$\{|secrets\.|pull_request\.head|refs/pull/' "$file"
    assert_failure 1
    for file in "$PROJECT_ROOT"/.github/workflows/ci-{test,build}.yml; do
        grep -q "EXPECTED_HEAD:" "$file"
        grep -q 'run-name:' "$file"
        grep -qF "PR #{0} · {1}', github.event.number, github.event.action)" "$file"
    done
}

@test "supersede: no workflow requires the restricted pull_request_target trigger" {
    run grep -Er --include='*.yml' --include='*.yaml' '^[^#]*pull_request_target' "$PROJECT_ROOT/.github/workflows"
    assert_failure 1
}

@test "supersede: neither required gate can be skipped or pass an obsolete revision" {
    local file gate guard
    for file in "$PROJECT_ROOT"/.github/workflows/ci-{test,build}.yml; do
        gate="$(awk '/^  ci-(build|quality)-gates:/ { found=1; next }
          found && /^  [^ ]/ { exit } found {print}' "$file")"
        [ "$(grep '^    if:' <<< "$gate")" = '    if: always()' ]
        grep -q "if: needs.*outputs.obsolete == 'true'" <<< "$gate"
        guard="$(awk '/- name: Block obsolete revision/ { found=1 }
            found && /^        run: \|/ { body=1; next }
            body && /^          / { print substr($0,11); next }
            body { exit }
        ' <<< "$gate")"
        run bash -e -c "$guard"
        assert_failure 1
        assert_output --partial "Obsolete revision"
        refute_output --partial "failed"
    done
}

@test "supersede: recheck the head between two cancellations" {
    # Change the PR on the third live read (after the first POST).
    cat > "$FIXTURES/pulls_7.hook" <<'HOOK'
if grep -q '^POST ' "$FIXTURES/calls.log"; then
    echo '{"state":"open","head":{"sha":"cccccccccccccccccccccccccccccccccccccccc"}}' > "$FIXTURES/pulls_7.json"
fi
HOOK
    retire
    posted "repos/o/r/actions/runs/100/cancel"
    [ "$(grep -c '^POST ' "$FIXTURES/calls.log")" -eq 1 ]
}

@test "supersede: a failed head check cannot be mistaken for an absent label" {
    echo '{"labels":[]}' > "$FIXTURES/pulls_7.json"
    EXPECTED_HEAD="$B" run "$PROJECT_ROOT/scripts/ci/require_label.sh" ci-test missing
    assert_failure 2
    assert_output --partial "CI infrastructure"
    [ ! -s "$GITHUB_OUTPUT" ]
    live "$B"
    EXPECTED_HEAD="$B" run "$PROJECT_ROOT/scripts/ci/require_label.sh" other missing
    assert_failure 1
    grep -qx 'missing=true' "$GITHUB_OUTPUT"
    no_post
}

@test "supersede: both real gate commands accept the replacement and reject a cancelled job" {
    local file gate result jobs
    for file in "$PROJECT_ROOT"/.github/workflows/ci-{test,build}.yml; do
        gate="$(awk '
            /^      - name: "Gate verdict for / { found=1 }
            found && /^        run: \|/ { body=1; next }
            body && /^          / { print substr($0,11); next }
            body { exit }
        ' "$file")"
        [[ "$gate" == *"jq -e"* ]]
        for result in success cancelled failure; do
            case "$file" in
                *ci-test.yml) jobs="[\"success\",\"$result\"]" ;;
                *ci-build.yml) jobs="{\"require-ci-build-label\":{\"result\":\"success\"},\"test-backend-portability\":{\"result\":\"$result\"}}" ;;
            esac
            RESULTS="$jobs" run bash -e -o pipefail -c "$gate"
            if [ "$result" = success ]; then assert_success; else assert_failure; fi
        done
    done
}
