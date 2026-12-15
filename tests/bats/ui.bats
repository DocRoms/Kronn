#!/usr/bin/env bats
# ─── Tests for lib/ui.sh output functions ────────────────────────────────────

load test_helper

setup() {
    _load_lib "ui.sh"
}

# Stubbed `kill` would stop bats from cancelling its BATS_TEST_TIMEOUT watchdog.
teardown() {
    unset -f kill sleep curl
}

@test "Bats assertions reject a failed command after UI helpers load" {
    run false
    run assert_success
    [[ "$status" -ne 0 ]]
}

@test "Bats assertions reject an unexpected success after UI helpers load" {
    run true
    run assert_failure
    [[ "$status" -ne 0 ]]
}

@test "Bats assertions reject mismatched output after UI helpers load" {
    run printf 'actual'
    run assert_output 'expected'
    [[ "$status" -ne 0 ]]
}

# ─── info ────────────────────────────────────────────────────────────────────

@test "info: outputs the message" {
    run info "Hello world"
    assert_success
    assert_output --partial "Hello world"
}

@test "info: handles multi-word message" {
    run info "This is a longer info message"
    assert_success
    assert_output --partial "This is a longer info message"
}

# ─── success ─────────────────────────────────────────────────────────────────

@test "success: outputs message with checkmark" {
    run success "Operation complete"
    assert_success
    assert_output --partial "Operation complete"
}

@test "success: contains checkmark symbol" {
    run success "done"
    assert_success
    # The raw output contains the checkmark character
    [[ "$output" == *"✓"* ]]
}

# ─── warn ────────────────────────────────────────────────────────────────────

@test "warn: outputs the warning message" {
    run warn "Something may be wrong"
    assert_success
    assert_output --partial "Something may be wrong"
}

@test "warn: contains exclamation symbol" {
    run warn "caution"
    assert_success
    [[ "$output" == *"!"* ]]
}

# ─── fail ────────────────────────────────────────────────────────────────────

@test "fail: outputs the error message" {
    run bash -c 'source "$1"; fail "$2"' _ "$PROJECT_ROOT/lib/ui.sh" "Something broke"
    assert_success
    assert_output --partial "Something broke"
}

@test "fail: contains cross symbol" {
    run bash -c 'source "$1"; fail "$2"' _ "$PROJECT_ROOT/lib/ui.sh" "error"
    assert_success
    [[ "$output" == *"✗"* ]]
}

# ─── step ────────────────────────────────────────────────────────────────────

@test "step: outputs the step title" {
    run step "Configuration"
    assert_success
    assert_output --partial "Configuration"
}

@test "step: wraps title with dashes" {
    run step "Setup"
    assert_success
    assert_output --partial "──"
}

# ─── banner ──────────────────────────────────────────────────────────────────

@test "banner: outputs Kronn name" {
    run banner
    assert_success
    assert_output --partial "Kronn"
}

@test "banner: outputs version" {
    local version_fixture="$BATS_TEST_TMPDIR/banner-version"
    mkdir -p "$version_fixture"
    printf '0.1.0\n' >"$version_fixture/VERSION"
    run env KRONN_DIR="$version_fixture" bash -c 'source "$1"; banner' _ "$PROJECT_ROOT/lib/ui.sh"
    assert_success
    assert_output --partial "v0.1.0"
}

# ─── Color variables ─────────────────────────────────────────────────────────

@test "color variables: RED is set" {
    [ -n "$RED" ]
}

@test "color variables: GREEN is set" {
    [ -n "$GREEN" ]
}

@test "color variables: YELLOW is set" {
    [ -n "$YELLOW" ]
}

@test "color variables: CYAN is set" {
    [ -n "$CYAN" ]
}

@test "color variables: BOLD is set" {
    [ -n "$BOLD" ]
}

@test "color variables: RESET is set" {
    [ -n "$RESET" ]
}

# ─── Output function return codes ────────────────────────────────────────────

@test "info: returns 0 on success" {
    run info "test"
    assert_success
}

@test "success: returns 0 on success" {
    run success "test"
    assert_success
}

@test "warn: returns 0 on success" {
    run warn "test"
    assert_success
}

@test "fail: returns 0 (output only, not exit)" {
    run bash -c 'source "$1"; fail "$2"' _ "$PROJECT_ROOT/lib/ui.sh" "test"
    assert_success
}

# ─── Empty message handling ──────────────────────────────────────────────────

@test "info: handles empty message" {
    run info ""
    assert_success
}

@test "success: handles empty message" {
    run success ""
    assert_success
}

@test "warn: handles empty message" {
    run warn ""
    assert_success
}

@test "step: handles empty title" {
    run step ""
    assert_success
}

# ─── Special characters ─────────────────────────────────────────────────────

@test "info: handles special characters" {
    run info 'Message with "quotes" and $vars'
    assert_success
    assert_output --partial "quotes"
}

@test "step: contains separator decoration" {
    run step "Test"
    assert_success
    assert_output --partial "──"
}

# ─── is_macos_host (macOS Docker guard-rail) ──────────────────────────────────

@test "is_macos_host: true for Darwin" {
    run is_macos_host "Darwin"
    assert_success
}

@test "is_macos_host: false for Linux (Docker is the right path there)" {
    run is_macos_host "Linux"
    assert_failure
}

@test "is_macos_host: false for WSL — must NOT regress (the via_wsl host-exec path works)" {
    run is_macos_host "Linux"   # WSL reports `uname -s` = Linux
    assert_failure
}

@test "is_macos_host: false for empty/unknown os" {
    run is_macos_host ""
    assert_failure
}

@test "is_macos_host: omitted argument detects the host" {
    run bash -c 'source "$1"; uname() { printf "Darwin\n"; }; is_macos_host' _ "$PROJECT_ROOT/lib/ui.sh"
    assert_success
}

# ─── dev_backend_watch_enabled (who gets a rebuild watcher) ───────────────────

@test "dev_backend_watch_enabled: on by default when nothing is set" {
    run dev_backend_watch_enabled ""
    assert_success
}

@test "dev_backend_watch_enabled: on for an explicit 1" {
    run dev_backend_watch_enabled 1
    assert_success
}

@test "dev_backend_watch_enabled: off for an explicit 0" {
    run dev_backend_watch_enabled 0
    assert_failure
}

@test "dev_backend_watch_enabled: only 0 disables it" {
    run dev_backend_watch_enabled "no"
    assert_success
}

# The supervisor must consult the helper rather than always spawning watchexec:
# an unconditional spawn is the bug this guards (a rebuild swap kills the
# agents a `kronn start` user is running).
@test "dev-backend-supervisor: watchexec is spawned only behind the helper" {
    local supervisor="${BATS_TEST_DIRNAME}/../../scripts/dev-backend-supervisor.sh"
    run grep -c "dev_backend_watch_enabled" "$supervisor"
    assert_success
    refute_output "0"
    # No watchexec invocation may sit outside that guard.
    run bash -c "grep -n 'exec watchexec' '$supervisor' | wc -l | tr -d ' '"
    assert_output "1"
}

# `kronn start` on macOS routes to the native backend; it must not arm the
# watcher. `kronn start-dev` must keep it.
@test "kronn: the start path disables the watcher, start-dev does not" {
    local cli="${BATS_TEST_DIRNAME}/../../kronn"
    run grep -c "KRONN_DEV_BACKEND_WATCH" "$cli"
    assert_success
    refute_output "0"
    # The export sits in the cmd_web branch, immediately before its cmd_start_dev.
    run bash -c "grep -A1 'KRONN_DEV_BACKEND_WATCH=' '$cli' | grep -c cmd_start_dev"
    assert_output "1"
}

# ─── dev_missing_tools (kronn start-dev preflight) ────────────────────────────

@test "dev_missing_tools: empty when cargo+node+pnpm+watchexec all present" {
    run dev_missing_tools 1 1 1 1
    assert_success
    assert_output ""
}

@test "dev_missing_tools: lists all four when none present" {
    run dev_missing_tools 0 0 0
    assert_success
    assert_output "cargo node pnpm watchexec"
}

@test "dev_missing_tools: reports only the missing one (pnpm)" {
    run dev_missing_tools 1 1 0 1
    assert_success
    assert_output "pnpm"
}

@test "dev_missing_tools: reports cargo when only Rust is missing" {
    run dev_missing_tools 0 1 1 1
    assert_success
    assert_output "cargo"
}

@test "dev_missing_tools: stable order (cargo before node before pnpm before watchexec)" {
    run dev_missing_tools 0 0 1 1
    assert_success
    assert_output "cargo node"
}

@test "dev_missing_tools: defaults to all-missing when called with no args" {
    run dev_missing_tools
    assert_success
    assert_output "cargo node pnpm watchexec"
}

# ─── dev_backend_binary_unchanged (hot-reload swap guard) ────────────────────

@test "dev_backend_binary_unchanged: identical fingerprints keep the backend" {
    run dev_backend_binary_unchanged "123 456" "123 456"
    assert_success
}

@test "dev_backend_binary_unchanged: a new binary is a change" {
    run dev_backend_binary_unchanged "123 456" "789 456"
    assert_failure
}

@test "dev_backend_binary_unchanged: an unknown fingerprint is never unchanged" {
    run dev_backend_binary_unchanged "" ""
    assert_failure
    run dev_backend_binary_unchanged "123 456" ""
    assert_failure
}

@test "dev-backend-supervisor: watchexec ignores build output directories" {
    run grep -c -- "--ignore '\*\*/target/\*\*'" "${BATS_TEST_DIRNAME}/../../scripts/dev-backend-supervisor.sh"
    assert_output "1"
}

# ─── path_append_missing (kronn start-dev PATH) ───────────────────────────────

@test "path_append_missing: keeps the user's order when the dir is already listed" {
    run path_append_missing "/Users/u/.local/bin:/opt/homebrew/bin:/usr/bin" "/opt/homebrew/bin"
    assert_success
    assert_output "/Users/u/.local/bin:/opt/homebrew/bin:/usr/bin"
}

@test "path_append_missing: appends a missing dir at the end" {
    run path_append_missing "/Users/u/.local/bin:/usr/bin" "/opt/homebrew/bin"
    assert_success
    assert_output "/Users/u/.local/bin:/usr/bin:/opt/homebrew/bin"
}

@test "path_append_missing: matches whole entries, not prefixes" {
    run path_append_missing "/opt/homebrew/bin-old:/usr/bin" "/opt/homebrew/bin"
    assert_success
    assert_output "/opt/homebrew/bin-old:/usr/bin:/opt/homebrew/bin"
}

@test "path_append_missing: an empty PATH becomes the dir alone" {
    run path_append_missing "" "/opt/homebrew/bin"
    assert_success
    assert_output "/opt/homebrew/bin"
}

@test "dev_missing_tools: a non-1 token (e.g. 'yes') counts as missing" {
    run dev_missing_tools yes 1 1 1
    assert_success
    assert_output "cargo"
}

@test "dev_missing_tools: reports watchexec independently" {
    run dev_missing_tools 1 1 1 0
    assert_success
    assert_output "watchexec"
}

@test "dev_backend_watcher_pattern: is specific to Kronn backend watchers" {
    run dev_backend_watcher_pattern
    assert_success
    assert_output "watchexec.*dev-backend-watch-command"
    refute_output "watchexec"
}

@test "wait_for_process_http_ready: succeeds when health answers" {
    curl() { return 0; }
    kill() { return 0; }
    sleep() { :; }

    run wait_for_process_http_ready "http://localhost:3140/api/health" 123 2 0
    assert_success
}

@test "wait_for_process_http_ready: retries while watcher lives" {
    local curl_calls=0
    curl() {
        curl_calls=$((curl_calls + 1))
        [[ "$curl_calls" -ge 2 ]]
    }
    kill() { return 0; }
    sleep() { :; }

    run wait_for_process_http_ready "http://localhost:3140/api/health" 123 3 0
    assert_success
}

@test "wait_for_process_http_ready: distinguishes an exited watcher" {
    curl() { return 1; }
    kill() { return 1; }
    sleep() { :; }

    run wait_for_process_http_ready "http://localhost:3140/api/health" 123 2 0
    assert_failure 2
}

@test "wait_for_process_http_ready: times out while watcher stays alive" {
    curl() { return 1; }
    kill() { return 0; }
    sleep() { :; }

    run wait_for_process_http_ready "http://localhost:3140/api/health" 123 2 0
    assert_failure 1
}

@test "dev_stack_process_state: reports running while both children live" {
    kill() { return 0; }

    run dev_stack_process_state 101 202
    assert_success
    assert_output "running"
}

@test "dev_stack_process_state: reports a dead backend before the frontend" {
    kill() {
        [[ "$2" == "101" ]] && return 1
        return 0
    }

    run dev_stack_process_state 101 202
    assert_failure 2
    assert_output "backend-exited"
}

@test "dev_stack_process_state: reports a dead frontend" {
    kill() {
        [[ "$2" == "202" ]] && return 1
        return 0
    }

    run dev_stack_process_state 101 202
    assert_failure 3
    assert_output "frontend-exited"
}

@test "dev_stack_process_state: rejects missing child identifiers" {
    run dev_stack_process_state "" 202
    assert_failure 2
    assert_output "invalid"
}

@test "dev_backend_exit_is_failure: compile and boot failures are unexpected" {
    run dev_backend_exit_is_failure 1
    assert_success

    run dev_backend_exit_is_failure 101
    assert_success
}

@test "dev_backend_exit_is_failure: clean and watcher signal exits are expected" {
    run dev_backend_exit_is_failure 0
    assert_failure

    run dev_backend_exit_is_failure 130
    assert_failure

    run dev_backend_exit_is_failure 143
    assert_failure
}

@test "dev_backend_exit_is_failure: malformed status fails closed" {
    run dev_backend_exit_is_failure nope
    assert_success
}

@test "dev backend watch command records a cargo failure for the supervisor" {
    local fake_bin="$BATS_TEST_TMPDIR/fake-bin"
    local marker="$BATS_TEST_TMPDIR/backend-failed"
    mkdir -p "$fake_bin"
    printf '#!/usr/bin/env bash\nexit 101\n' >"$fake_bin/cargo"
    chmod +x "$fake_bin/cargo"

    run env \
        PATH="$fake_bin:$PATH" \
        KRONN_DEV_BACKEND_FAILURE_FILE="$marker" \
        "$PROJECT_ROOT/scripts/dev-backend-watch-command.sh"

    assert_failure 101
    run test -f "$marker"
    assert_success
    run sed -n '1p' "$marker"
    assert_output "101"
}

@test "dev backend watch command refuses low disk before Cargo executes" {
    local fake_bin="$BATS_TEST_TMPDIR/guard-bin"
    local target="$BATS_TEST_TMPDIR/target with spaces"
    local cargo_marker="$BATS_TEST_TMPDIR/cargo-ran"
    mkdir -p "$fake_bin"
    cat >"$fake_bin/df" <<'EOF'
#!/usr/bin/env bash
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\n'
printf '/dev/test 100 99 4194304 99%% /tmp\n'
EOF
    cat >"$fake_bin/cargo" <<'EOF'
#!/usr/bin/env bash
touch "$KRONN_TEST_CARGO_MARKER"
EOF
    chmod +x "$fake_bin/df" "$fake_bin/cargo"

    run env \
        PATH="$fake_bin:$PATH" \
        KRONN_DEV_BACKEND_TARGET_DIR="$target" \
        KRONN_TEST_CARGO_MARKER="$cargo_marker" \
        "$PROJECT_ROOT/scripts/dev-backend-watch-command.sh"

    assert_failure 1
    assert_output --partial "Refusing native backend build: only 4 GiB free"
    run test -e "$cargo_marker"
    assert_failure
}

@test "dev backend watch command keeps a healthy supervised backend on compile failure" {
    local fake_bin="$BATS_TEST_TMPDIR/fake-bin"
    local marker="$BATS_TEST_TMPDIR/backend-failed"
    mkdir -p "$fake_bin"
    printf '#!/usr/bin/env bash\nexit 101\n' >"$fake_bin/cargo"
    chmod +x "$fake_bin/cargo"

    run env \
        PATH="$fake_bin:$PATH" \
        KRONN_DEV_BACKEND_FAILURE_FILE="$marker" \
        KRONN_DEV_BACKEND_SUPERVISOR_PID="99999999" \
        "$PROJECT_ROOT/scripts/dev-backend-watch-command.sh"

    assert_failure 101
    assert_output --partial "keeping the current backend online"
    run test -f "$marker"
    assert_failure
}

@test "dev backend watch command ignores a normal watcher restart signal" {
    local fake_bin="$BATS_TEST_TMPDIR/fake-bin"
    local marker="$BATS_TEST_TMPDIR/backend-failed"
    mkdir -p "$fake_bin"
    printf '#!/usr/bin/env bash\nexit 143\n' >"$fake_bin/cargo"
    chmod +x "$fake_bin/cargo"

    run env \
        PATH="$fake_bin:$PATH" \
        KRONN_DEV_BACKEND_FAILURE_FILE="$marker" \
        "$PROJECT_ROOT/scripts/dev-backend-watch-command.sh"

    assert_failure 143
    run test -f "$marker"
    assert_failure
}

@test "dev backend supervisor keeps the old process until a successful-build signal" {
    local fake_bin="$BATS_TEST_TMPDIR/supervisor-bin"
    local fake_backend_dir="$BATS_TEST_TMPDIR/backend"
    local fake_backend="$BATS_TEST_TMPDIR/kronn"
    local starts="$BATS_TEST_TMPDIR/backend-starts"
    mkdir -p "$fake_bin" "$fake_backend_dir"

    printf '#!/usr/bin/env bash\nexit 0\n' >"$fake_bin/cargo"
    printf '#!/usr/bin/env bash\nexit 0\n' >"$fake_bin/curl"
    cat >"$fake_backend" <<'EOF'
#!/usr/bin/env bash
printf 'start\n' >>"$KRONN_TEST_BACKEND_STARTS"
trap 'exit 0' TERM INT
while true; do sleep 1; done
EOF
    # The signal follows a build that really replaced the binary.
    cat >"$fake_bin/watchexec" <<'EOF'
#!/usr/bin/env bash
sleep 0.2
printf '# rebuilt\n' >>"$KRONN_DEV_BACKEND_BINARY"
kill -USR1 "$KRONN_DEV_BACKEND_SUPERVISOR_PID"
trap 'exit 0' TERM INT
while true; do sleep 1; done
EOF
    chmod +x "$fake_bin/cargo" "$fake_bin/curl" "$fake_bin/watchexec" "$fake_backend"

    run env \
        PATH="$fake_bin:$PATH" \
        KRONN_DEV_BACKEND_DIR="$fake_backend_dir" \
        KRONN_DEV_BACKEND_BINARY="$fake_backend" \
        KRONN_DEV_BACKEND_HEALTH_URL="http://test.invalid/health" \
        KRONN_TEST_BACKEND_STARTS="$starts" \
        bash -c '
            "$1" >/dev/null 2>&1 3>&- &
            supervisor=$!
            for _ in $(seq 1 100); do
                [[ "$(wc -l <"$2" 2>/dev/null || echo 0)" -ge 2 ]] && break
                sleep 0.05
            done
            count="$(wc -l <"$2" 2>/dev/null || echo 0)"
            fixture_stop "$supervisor" supervisor || exit 1
            [[ "$count" -eq 2 ]]
        ' _ "$PROJECT_ROOT/scripts/dev-backend-supervisor.sh" "$starts"

    assert_success
}

@test "dev backend supervisor reaps children interrupted before PID bookkeeping" {
    local fixture="$BATS_TEST_TMPDIR/supervisor-interrupted"
    mkdir -p "$fixture"
    printf '#!/usr/bin/env bash\nexit 0\n' >"$fixture/cargo"
    printf '#!/usr/bin/env bash\nexit 0\n' >"$fixture/curl"
    cat >"$fixture/df" <<'EOF'
#!/usr/bin/env bash
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/test 100 0 104857600 0%% /tmp\n'
EOF
    cat >"$fixture/kronn" <<'EOF'
#!/usr/bin/env bash
echo $$ >"$KRONN_TEST_FIXTURE/backend_pid"
trap 'exit 0' TERM INT
while true; do sleep 0.1; done
EOF
    cat >"$fixture/watchexec" <<'EOF'
#!/usr/bin/env bash
echo $$ >"$KRONN_TEST_FIXTURE/watcher_pid"
trap 'exit 0' TERM INT
while true; do sleep 0.1; done
EOF
    cat >"$fixture/interrupt" <<'EOF'
#!/usr/bin/env bash
set -T
# Deliver TERM after fork, before the supervisor records the child's PID.
trap 'if [[ "$BASH_COMMAND" == "${KRONN_TEST_INTERRUPT_ASSIGNMENT}=\$!" ]]; then
    trap - DEBUG
    for ((attempt=0; attempt<100; attempt++)); do
        [[ -s "$KRONN_TEST_FIXTURE/$KRONN_TEST_INTERRUPT_ASSIGNMENT" ]] && break
        sleep 0.01
    done
    [[ -s "$KRONN_TEST_FIXTURE/$KRONN_TEST_INTERRUPT_ASSIGNMENT" ]] || exit 99
    kill -TERM "$$"
fi' DEBUG
source "$1"
EOF
    cat >"$fixture/check" <<'EOF'
#!/usr/bin/env bash
supervisor=""
cleanup_fixture() {
    local file pid
    for file in "$KRONN_TEST_FIXTURE/backend_pid" "$KRONN_TEST_FIXTURE/watcher_pid"; do
        if [[ -s "$file" ]]; then
            pid="$(cat "$file")"
            kill -KILL "$pid" 2>/dev/null || true
        fi
    done
    if [[ -n "$supervisor" ]]; then
        kill -KILL "$supervisor" 2>/dev/null || true
        wait "$supervisor" 2>/dev/null || true
    fi
}
trap cleanup_fixture EXIT
bash "$KRONN_TEST_FIXTURE/interrupt" "$1" >/dev/null 2>&1 3>&- &
supervisor=$!
for ((attempt=0; attempt<200; attempt++)); do
    kill -0 "$supervisor" 2>/dev/null || break
    sleep 0.025
done
if kill -0 "$supervisor" 2>/dev/null; then
    echo 'supervisor did not stop after TERM'
    exit 1
fi
wait "$supervisor"
[[ $? -eq 143 ]] || exit 1
child="$(cat "$KRONN_TEST_FIXTURE/$KRONN_TEST_INTERRUPT_ASSIGNMENT")"
if kill -0 "$child" 2>/dev/null; then
    echo "unreaped child: $KRONN_TEST_INTERRUPT_ASSIGNMENT"
    exit 1
fi
EOF
    chmod +x "$fixture/cargo" "$fixture/curl" "$fixture/df" "$fixture/kronn" "$fixture/watchexec"
    local assignment
    for assignment in backend_pid watcher_pid; do
        run env \
            PATH="$fixture:$PATH" \
            KRONN_DEV_BACKEND_DIR="$fixture" \
            KRONN_DEV_BACKEND_BINARY="$fixture/kronn" \
            KRONN_DEV_BACKEND_TARGET_DIR="$fixture/target" \
            KRONN_TEST_FIXTURE="$fixture" \
            KRONN_TEST_INTERRUPT_ASSIGNMENT="$assignment" \
            bash "$fixture/check" "$PROJECT_ROOT/scripts/dev-backend-supervisor.sh"
        assert_success
    done
}

# Bash 5.2 drops a trap that fires while it parses a command or process
# substitution. Only the setup lines that run before the traps may use one.
@test "dev backend supervisor uses no command substitution once its traps are set" {
    local supervisor="$PROJECT_ROOT/scripts/dev-backend-supervisor.sh"
    local first_trap allowed offending
    first_trap="$(grep -n '^trap ' "$supervisor" | head -1 | cut -d: -f1)"
    [[ -n "$first_trap" ]] || { echo "no trap found"; return 1; }
    offending="$(grep -nE '\$\([^(]|\$\($|[<>]\(|`' "$supervisor" \
        | grep -vE '^[0-9]+:[[:space:]]*#' \
        | grep -vE '^[0-9]+:(SCRIPT_DIR|PROJECT_ROOT|state_dir)=' || true)"
    if [[ -n "$offending" ]]; then
        echo "substitution in code that runs after the traps:"
        echo "$offending"
        return 1
    fi
    allowed="$(grep -nE '^(SCRIPT_DIR|PROJECT_ROOT|state_dir)=' "$supervisor" | cut -d: -f1)"
    local line
    for line in $allowed; do
        if (( line > first_trap )); then
            echo "setup substitution on line $line runs after the first trap (line $first_trap)"
            return 1
        fi
    done
}

@test "dev backend supervisor stops on TERM while the initial Cargo build is still running" {
    local fixture="$BATS_TEST_TMPDIR/supervisor-blocked-build"
    mkdir -p "$fixture/bin" "$fixture/backend"
    cat >"$fixture/bin/cargo" <<'EOF2'
#!/usr/bin/env bash
echo $$ >"$KRONN_TEST_FIXTURE/cargo_pid"
exec sleep 1000
EOF2
    printf '#!/usr/bin/env bash\nexit 0\n' >"$fixture/bin/curl"
    cat >"$fixture/bin/df" <<'EOF2'
#!/usr/bin/env bash
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/test 100 0 104857600 0%% /tmp\n'
EOF2
    cat >"$fixture/kronn" <<'EOF2'
#!/usr/bin/env bash
echo $$ >"$KRONN_TEST_FIXTURE/backend_pid"
exec sleep 1000
EOF2
    cat >"$fixture/check" <<'EOF2'
#!/usr/bin/env bash
supervisor=""
cleanup_fixture() {
    local file
    for file in "$KRONN_TEST_FIXTURE/cargo_pid" "$KRONN_TEST_FIXTURE/backend_pid"; do
        [[ -s "$file" ]] && kill -KILL "$(cat "$file")" 2>/dev/null
    done
    if [[ -n "$supervisor" ]]; then
        kill -KILL "$supervisor" 2>/dev/null || true
        wait "$supervisor" 2>/dev/null || true
    fi
}
trap cleanup_fixture EXIT
"$1" >/dev/null 2>&1 3>&- &
supervisor=$!
for ((attempt = 0; attempt < 200; attempt++)); do
    [[ -s "$KRONN_TEST_FIXTURE/cargo_pid" && -s "$KRONN_TEST_FIXTURE/backend_pid" ]] && break
    sleep 0.025
done
if [[ ! -s "$KRONN_TEST_FIXTURE/cargo_pid" ]]; then
    echo 'the fake Cargo build never started'
    exit 1
fi
kill -TERM "$supervisor"
for ((attempt = 0; attempt < 200; attempt++)); do
    kill -0 "$supervisor" 2>/dev/null || break
    sleep 0.025
done
if kill -0 "$supervisor" 2>/dev/null; then
    echo 'supervisor still running 5s after TERM during the build'
    exit 1
fi
wait "$supervisor"
status=$?
supervisor=""
if [[ "$status" -ne 143 ]]; then
    echo "supervisor exit status $status, expected 143"
    exit 1
fi
for name in cargo_pid backend_pid; do
    if kill -0 "$(cat "$KRONN_TEST_FIXTURE/$name")" 2>/dev/null; then
        echo "unreaped child: $name"
        exit 1
    fi
done
if [[ -n "$(ls "$KRONN_TEST_FIXTURE/tmp")" ]]; then
    echo 'supervisor left its state directory behind'
    exit 1
fi
EOF2
    chmod +x "$fixture/bin/cargo" "$fixture/bin/curl" "$fixture/bin/df" "$fixture/kronn"
    mkdir -p "$fixture/tmp"
    run env \
        PATH="$fixture/bin:$PATH" \
        TMPDIR="$fixture/tmp" \
        KRONN_DEV_BACKEND_DIR="$fixture/backend" \
        KRONN_DEV_BACKEND_BINARY="$fixture/kronn" \
        KRONN_DEV_BACKEND_TARGET_DIR="$fixture/target" \
        KRONN_DEV_BACKEND_HEALTH_URL="http://test.invalid/health" \
        KRONN_TEST_FIXTURE="$fixture" \
        bash "$fixture/check" "$PROJECT_ROOT/scripts/dev-backend-supervisor.sh"
    assert_success
}

@test "dev backend supervisor serves the last successful binary while Cargo is blocked" {
    local fake_bin="$BATS_TEST_TMPDIR/supervisor-warm-bin"
    local fake_backend_dir="$BATS_TEST_TMPDIR/backend-warm"
    local fake_backend="$BATS_TEST_TMPDIR/kronn-warm"
    local starts="$BATS_TEST_TMPDIR/backend-warm-starts"
    local cargo_done="$BATS_TEST_TMPDIR/cargo-done"
    local cargo_release="$BATS_TEST_TMPDIR/cargo-release"
    mkdir -p "$fake_bin" "$fake_backend_dir"
    mkfifo "$cargo_release"

    cat >"$fake_bin/cargo" <<'EOF'
#!/usr/bin/env bash
IFS= read -r _ <"$KRONN_TEST_CARGO_RELEASE"
touch "$KRONN_TEST_CARGO_DONE"
EOF
    printf '#!/usr/bin/env bash\nexit 0\n' >"$fake_bin/curl"
    cat >"$fake_backend" <<'EOF'
#!/usr/bin/env bash
printf 'start\n' >>"$KRONN_TEST_BACKEND_STARTS"
trap 'exit 0' TERM INT
while true; do sleep 1; done
EOF
    cat >"$fake_bin/watchexec" <<'EOF'
#!/usr/bin/env bash
trap 'exit 0' TERM INT
while true; do sleep 1; done
EOF
    chmod +x "$fake_bin/cargo" "$fake_bin/curl" "$fake_bin/watchexec" "$fake_backend"

    run env \
        PATH="$fake_bin:$PATH" \
        KRONN_DEV_BACKEND_FAILURE_FILE="$BATS_TEST_TMPDIR/startup" \
        KRONN_DEV_BACKEND_DIR="$fake_backend_dir" \
        KRONN_DEV_BACKEND_BINARY="$fake_backend" \
        KRONN_DEV_BACKEND_HEALTH_URL="http://test.invalid/health" \
        KRONN_TEST_BACKEND_STARTS="$starts" \
        KRONN_TEST_CARGO_DONE="$cargo_done" \
        KRONN_TEST_CARGO_RELEASE="$cargo_release" \
        bash -c '
            set -e
            exec 4<>"$4"
            "$1" >/dev/null 2>&1 3>&- 4>&- &
            supervisor=$!
            cleanup_fixture() {
                status=$?
                trap - EXIT
                # Release the owned fake Cargo even if an early assertion
                # failed: the supervisor must not wait forever for its child.
                printf "stop\n" >&4 || true
                fixture_stop "$supervisor" supervisor || status=1
                exit "$status"
            }
            trap cleanup_fixture EXIT
            for _ in $(seq 1 400); do
                [[ -s "$2" && -s "$KRONN_DEV_BACKEND_FAILURE_FILE.build" ]] && break
                sleep 0.025
            done
            [[ -s "$2" ]]
            [[ ! -e "$3" ]]
            grep -qx building "$KRONN_DEV_BACKEND_FAILURE_FILE.build"
            kill -0 "$supervisor"
            printf "continue\n" >&4
            for _ in $(seq 1 400); do
                [[ -e "$3" ]] && break
                sleep 0.025
            done
            [[ -e "$3" ]]
            for _ in $(seq 1 80); do
                [[ ! -e "$KRONN_DEV_BACKEND_FAILURE_FILE.build" ]] && break
                sleep 0.025
            done
            [[ ! -e "$KRONN_DEV_BACKEND_FAILURE_FILE.build" ]]
        ' _ "$PROJECT_ROOT/scripts/dev-backend-supervisor.sh" "$starts" "$cargo_done" "$cargo_release"

    assert_success
}

@test "dev backend supervisor keeps the last successful binary online when the disk guard refuses" {
    local fake_bin="$BATS_TEST_TMPDIR/supervisor-low-disk-bin"
    local fake_backend_dir="$BATS_TEST_TMPDIR/backend-low-disk"
    local fake_backend="$BATS_TEST_TMPDIR/kronn-low-disk"
    local starts="$BATS_TEST_TMPDIR/backend-low-disk-starts"
    local cargo_marker="$BATS_TEST_TMPDIR/cargo-ran"
    mkdir -p "$fake_bin" "$fake_backend_dir"

    cat >"$fake_bin/df" <<'EOF'
#!/usr/bin/env bash
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\n'
printf '/dev/test 100 99 4194304 99%% /tmp\n'
EOF
    cat >"$fake_bin/cargo" <<'EOF'
#!/usr/bin/env bash
touch "$KRONN_TEST_CARGO_MARKER"
EOF
    printf '#!/usr/bin/env bash\nexit 0\n' >"$fake_bin/curl"
    cat >"$fake_backend" <<'EOF'
#!/usr/bin/env bash
printf 'start\n' >>"$KRONN_TEST_BACKEND_STARTS"
trap 'exit 0' TERM INT
while true; do sleep 1; done
EOF
    cat >"$fake_bin/watchexec" <<'EOF'
#!/usr/bin/env bash
trap 'exit 0' TERM INT
while true; do sleep 1; done
EOF
    chmod +x "$fake_bin/df" "$fake_bin/cargo" "$fake_bin/curl" "$fake_bin/watchexec" "$fake_backend"

    run env \
        PATH="$fake_bin:$PATH" \
        KRONN_DEV_BACKEND_FAILURE_FILE="$BATS_TEST_TMPDIR/startup" \
        KRONN_DEV_BACKEND_DIR="$fake_backend_dir" \
        KRONN_DEV_BACKEND_BINARY="$fake_backend" \
        KRONN_DEV_BACKEND_TARGET_DIR="$BATS_TEST_TMPDIR/target with spaces" \
        KRONN_TEST_BACKEND_STARTS="$starts" \
        KRONN_TEST_CARGO_MARKER="$cargo_marker" \
        bash -c '
            set -e
            "$1" >"$2" 2>&1 3>&- &
            supervisor=$!
            cleanup_fixture() {
                status=$?
                trap - EXIT
                fixture_stop "$supervisor" supervisor || status=1
                exit "$status"
            }
            trap cleanup_fixture EXIT
            for _ in $(seq 1 80); do
                grep -q "keeping the last successful backend online" "$2" 2>/dev/null && break
                sleep 0.025
            done
            grep -q "keeping the last successful backend online" "$2"
            [[ -s "$3" ]]
            [[ ! -e "$4" ]]
            [[ ! -e "$KRONN_DEV_BACKEND_FAILURE_FILE" ]]
            grep -qx blocked "$KRONN_DEV_BACKEND_FAILURE_FILE.build"
            kill -0 "$supervisor"
        ' _ "$PROJECT_ROOT/scripts/dev-backend-supervisor.sh" "$BATS_TEST_TMPDIR/supervisor.log" "$starts" "$cargo_marker"

    assert_success
}

@test "dev backend supervisor refuses before Cargo when no prior backend is available" {
    local fake_bin="$BATS_TEST_TMPDIR/supervisor-initial-low-disk-bin"
    local fake_backend_dir="$BATS_TEST_TMPDIR/backend-initial-low-disk"
    local cargo_marker="$BATS_TEST_TMPDIR/initial-cargo-ran"
    local failure_file="$BATS_TEST_TMPDIR/initial-failure"
    mkdir -p "$fake_bin" "$fake_backend_dir"

    cat >"$fake_bin/df" <<'EOF'
#!/usr/bin/env bash
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\n'
printf '/dev/test 100 99 4194304 99%% /tmp\n'
EOF
    cat >"$fake_bin/cargo" <<'EOF'
#!/usr/bin/env bash
touch "$KRONN_TEST_CARGO_MARKER"
EOF
    chmod +x "$fake_bin/df" "$fake_bin/cargo"

    run env \
        PATH="$fake_bin:$PATH" \
        KRONN_DEV_BACKEND_DIR="$fake_backend_dir" \
        KRONN_DEV_BACKEND_BINARY="$BATS_TEST_TMPDIR/no-prior-backend" \
        KRONN_DEV_BACKEND_TARGET_DIR="$BATS_TEST_TMPDIR/initial target" \
        KRONN_DEV_BACKEND_FAILURE_FILE="$failure_file" \
        KRONN_TEST_CARGO_MARKER="$cargo_marker" \
        "$PROJECT_ROOT/scripts/dev-backend-supervisor.sh"

    assert_failure 102
    [[ ! -e "$cargo_marker" ]]
    [[ "$(<"$failure_file")" == "102" ]]
}

# ─── ask_yn EOF safety (must not loop forever on closed stdin) ─────────────────

@test "ask_yn: returns 1 (no) on EOF instead of looping forever" {
    # </dev/null → not a tty → fallback path → read hits EOF immediately.
    # Before the fix this spun forever; now it must terminate with 'no'.
    run ask_yn "Continue?" </dev/null
    assert_failure
}

@test "menu_choice: on EOF takes the caller's default instead of looping forever" {
    _INTERACTIVE_MENU=false
    pick() { KRONN_MENU_DEFAULT=1 menu_choice "How?" "Web" "CLI" < /dev/null; echo "picked=$REPLY"; }
    run pick
    assert_success
    assert_output --partial "picked=1"
}

@test "menu_choice: on EOF with no default stops with an error" {
    _INTERACTIVE_MENU=false
    pick() { menu_choice "Action:" "Install" "Remove" < /dev/null; echo "picked=$REPLY"; }
    run pick
    assert_failure
    assert_output --partial "No terminal"
    refute_output --partial "picked="
}

@test "menu_choice: a number on stdin is taken, default or not" {
    _INTERACTIVE_MENU=false
    pick() { KRONN_MENU_DEFAULT=1 menu_choice "How?" "Web" "CLI" <<< "2"; echo "picked=$REPLY"; }
    run pick
    assert_success
    assert_output --partial "picked=2"
}

@test "kronn: the start menus name a default for a run without a terminal" {
    run grep -c 'KRONN_MENU_DEFAULT=1 menu_choice' "${BATS_TEST_DIRNAME}/../../kronn"
    assert_output "2"
}

@test "ask_yn: 'y' on stdin returns 0 (yes)" {
    run bash -c "source '${PROJECT_ROOT}/lib/ui.sh'; printf 'y\n' | ask_yn 'Continue?'"
    assert_success
}

# ─── hyperlink (OSC 8, cross-platform, TTY-gated) ─────────────────────────────

@test "hyperlink: falls back to the plain URL when stdout is not a TTY" {
    # `run` captures stdout via a pipe → not a TTY → plain URL, no escape bytes.
    run hyperlink "http://localhost:5173"
    assert_success
    assert_output "http://localhost:5173"
}

@test "hyperlink: uses the provided label in the non-TTY fallback" {
    run hyperlink "http://localhost:5173" "open the UI"
    assert_success
    assert_output "open the UI"
}

@test "hyperlink: non-TTY output carries no OSC 8 escape bytes" {
    run hyperlink "http://localhost:5173"
    assert_success
    [[ "$output" != *$'\033]8'* ]]
}

# ─── path_link_action (ensure_in_path: don't re-nag for the symlink) ──────────

@test "path_link_action: already on PATH → ok (no prompt)" {
    run path_link_action 1 0
    assert_success
    assert_output "ok"
}

@test "path_link_action: symlink exists but not on PATH → adopt (no nag)" {
    # The recurring 'Create a symlink?' bug: link is already ours, just adopt it.
    run path_link_action 0 1
    assert_success
    assert_output "adopt"
}

@test "path_link_action: nothing yet → create (offer the symlink)" {
    run path_link_action 0 0
    assert_success
    assert_output "create"
}

@test "path_link_action: on PATH takes precedence over a stray link" {
    run path_link_action 1 1
    assert_success
    assert_output "ok"
}

# ─── pick_opener (cross-platform browser open for start-dev) ──────────────────

@test "pick_opener: prefers wslview (WSL) when present" {
    run pick_opener 1 1 1
    assert_success
    assert_output "wslview"
}

@test "pick_opener: xdg-open on Linux when no wslview" {
    run pick_opener 0 1 1
    assert_success
    assert_output "xdg-open"
}

@test "pick_opener: open on macOS (only opener present)" {
    run pick_opener 0 0 1
    assert_success
    assert_output "open"
}

@test "pick_opener: empty when no opener is available" {
    run pick_opener 0 0 0
    assert_success
    assert_output ""
}

@test "wait_for_process_http_ready: a rebuilt backend gets its own startup window" {
    local phase_file="$BATS_TEST_TMPDIR/startup.build"
    printf 'building\n' >"$phase_file"
    calls=0
    curl() {
        calls=$((calls + 1))
        if (( calls == 2 )); then printf 'restarting\n' >"$phase_file"; fi
        (( calls == 5 ))
    }
    kill() { return 0; }
    sleep() { :; }
    run wait_for_process_http_ready "http://localhost:3140/api/health" 123 3 0 "$phase_file"
    assert_success
}

@test "wait_for_process_http_ready: restarting cannot keep a stuck backend alive forever" {
    local phase_file="$BATS_TEST_TMPDIR/startup.build"
    printf 'restarting\n' >"$phase_file"
    curl() { echo probe; return 7; }
    kill() { return 0; }
    sleep() { :; }
    run wait_for_process_http_ready "http://localhost:3140/api/health" 123 3 0 "$phase_file"
    assert_failure 1
    [[ "$output" == $'probe\nprobe\nprobe\nprobe' ]]
}
