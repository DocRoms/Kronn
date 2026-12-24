#!/usr/bin/env bats
load test_helper
load ci_stubs

A=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
B=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
C=cccccccccccccccccccccccccccccccccccccccc

setup() {
    install_ci_stubs
    export GITHUB_REPOSITORY=o/r GITHUB_EVENT_NAME=pull_request_target GITHUB_RUN_ATTEMPT=1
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
    printf '{"action":"%s","number":7,"pull_request":{"head":{"sha":"%s","repo":{"id":17},"ref":"feature/shared"}}}' "$1" "$2" > "$GITHUB_EVENT_PATH"
}

live() {
    printf '{"state":"open","head":{"sha":"%s"},"labels":[{"name":"ci-build"},{"name":"ci-test"}]}' "$1" > "$FIXTURES/pulls_7.json"
}

# Both workflows share the two revisions. Simulate an empty PR association,
# a second fork with the same branch name, and a stacked PR in the same fork.
workflows() {
    local kind start title
    for kind in test build; do
        if [ "$kind" = test ]; then start=100; title="CI Tests"; else start=200; title="CI Build"; fi
        jq -n --arg a "$1" --arg b "$2" --arg title "$title · PR #7" --argjson n "$start" '
            def item($i; $sha): {id:($n+$i),event:"pull_request",status:"in_progress",
              head_repository:{id:17},head_branch:"feature/shared",head_sha:$sha,
              display_title:$title,pull_requests:[]};
            {workflow_runs:[
              item(0;$a),
              (item(1;$a) + {status:"queued",pull_requests:[{number:7}]}),
              (item(2;$a) + {head_repository:{id:18}}),
              (item(3;$a) + {head_branch:"another"}),
              (item(4;$a) + {pull_requests:[{number:8}]}),
              (item(5;$a) + {display_title:"another PR"}),
              (item(6;$a) + {event:"push"}),
              (item(7;$a) + {event:"workflow_dispatch"}),
              (item(8;$a) + {status:"completed"}),
              (item(9;$b) + {run_attempt:2}),
              item(10;$b),
              item(11;$a)
            ]}' > "$FIXTURES/actions_workflows_ci-$kind.yml_runs.json"
    done
}

retire() {
    run "$PROJECT_ROOT/scripts/ci/supersede_pr_checks.sh"
    assert_success
}

@test "supersede: only older PR runs of the matching repo, branch, PR and workflow are cancelled" {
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

@test "supersede: a middle push delayed while listing runs cannot act after a third push" {
    printf '{"state":"open","head":{"sha":"%s"}}' "$C" > "$FIXTURES/new"
    echo 'cp "$FIXTURES/new" "$FIXTURES/pulls_7.json"' > "$FIXTURES/actions_workflows_ci-test.yml_runs.hook"
    retire
    no_post
    grep -q '^GET .*ci-test.yml/runs' "$FIXTURES/calls.log"
    event synchronize "$C"
    workflows "$B" "$C"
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

@test "supersede: the write token only runs default branch code on synchronize" {
    local file="$PROJECT_ROOT/.github/workflows/ci-supersede.yml"
    grep -qx '  pull_request_target:' "$file"
    grep -qx '    types: \[synchronize\]' "$file"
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
    done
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
