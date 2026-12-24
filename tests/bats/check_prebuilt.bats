#!/usr/bin/env bats

load test_helper

setup() {
    export CARGO_LOG="$BATS_TEST_TMPDIR/log"
    export CARGO_BUILD_JOBS=3 CARGO_TARGET_DIR="$BATS_TEST_TMPDIR/same target"
    export PATH="$BATS_TEST_TMPDIR:$PATH"
    cat > "$BATS_TEST_TMPDIR/cargo" <<'STUB'
#!/usr/bin/env bash
set -eu
[ "$PWD" = "$BACKEND" ] || exit 20
[ "$CARGO_BUILD_JOBS" = 3 ] || exit 21
[ "$CARGO_TARGET_DIR" = "$EXPECTED_TARGET" ] || exit 22
echo "begin $1" >> "$CARGO_LOG"
case "$1" in
    nextest)
        [ "$#" -eq 9 ] && [ "$8" = -E ] && [ "$9" = 'test(one) | test(two)' ] || exit 23
        [ "$*" = "nextest run --locked --lib -p demo -j2 -E test(one) | test(two)" ] || exit 24
        echo "end nextest" >> "$CARGO_LOG"
        exit "$TEST_STATUS" ;;
    clippy)
        [ "$*" = "clippy --workspace --locked --all-targets -- -D warnings" ] || exit 25
        echo "end clippy" >> "$CARGO_LOG"
        exit "$LINT_STATUS" ;;
    *) exit 26 ;;
esac
STUB
    chmod +x "$BATS_TEST_TMPDIR/cargo"
    export BACKEND="$PROJECT_ROOT/backend" EXPECTED_TARGET="$CARGO_TARGET_DIR"
}

check_pair() {
    export TEST_STATUS="$1" LINT_STATUS="$2"
    run "$PROJECT_ROOT/scripts/check-prebuilt.sh" --locked --lib -p demo -j2 -E 'test(one) | test(two)'
    [ "$status" -eq "$3" ]
    run cat "$CARGO_LOG"
    assert_output "begin nextest
end nextest
begin clippy
end clippy"
}

@test "prebuilt: run the selected tests before full workspace lint with shared limits" {
    check_pair 0 0 0
}

@test "prebuilt: a failing test still runs Clippy and keeps its failure" {
    check_pair 100 0 100
}

@test "prebuilt: a failed Clippy check fails the pair" {
    check_pair 0 101 101
}

@test "prebuilt: when both fail the test status survives and both commands finish" {
    check_pair 100 101 100
}

@test "prebuilt: no arguments cannot silently select the default package" {
    run "$PROJECT_ROOT/scripts/check-prebuilt.sh"
    assert_failure 2
    assert_output --partial "cargo nextest run arguments"
    [ ! -e "$CARGO_LOG" ]
}
