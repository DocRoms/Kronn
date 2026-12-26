#!/usr/bin/env bats
# Security policy for the Docker deployment (KT-961 family). Every agent Kronn
# starts runs inside this container, with the user's UID, and may follow a
# prompt injection: nothing mounted here may hand it the host.
#
# A failure here means a change re-opened one of these doors. Do not relax the
# test: move the capability behind an explicit opt-in (see KT-979) instead.

load test_helper

# Fail when the command succeeds. A bare `! cmd` does not: bats ignores a
# negated command's status unless it is the test's last line.
forbid() {
    if "$@"; then
        echo "forbidden, but found: $*"
        return 1
    fi
}

setup() {
    COMPOSE="$PROJECT_ROOT/docker-compose.yml"
}

# The `- source:target[:mode]` volume lines of the backend service.
volumes() {
    sed -n 's/^[[:space:]]*-[[:space:]]*\([^#]*\)/\1/p' "$COMPOSE" | grep ':' | sed 's/[[:space:]]*$//'
}

@test "no Docker socket: it lets an agent become root on the host (KT-979)" {
    forbid grep -qF "docker.sock" "$COMPOSE"
    forbid grep -qE "^[[:space:]]+group_add:" "$COMPOSE"
}

@test "no privileged mode, added capability or host namespace" {
    forbid grep -qE "^[[:space:]]+privileged:[[:space:]]*true" "$COMPOSE"
    forbid grep -qE "^[[:space:]]+cap_add:" "$COMPOSE"
    forbid grep -qE "^[[:space:]]+(pid|network|ipc):[[:space:]]*\"?host" "$COMPOSE"
    forbid grep -qE "^[[:space:]]+security_opt:" "$COMPOSE"
}

@test "the runtime image installs and checks its own sandbox and bridge tools" {
    runtime="$(sed -n '/^FROM debian:/,$p' "$PROJECT_ROOT/backend/Dockerfile")"
    packages="$(printf '%s\n' "$runtime" | sed -n '/apt-get install -y --no-install-recommends/,/&& rm -rf/p')"
    for package in bubblewrap socat; do
        grep -Eq "^[[:space:]]+([^#]*[[:space:]])?$package[[:space:]]" <<< "$packages"
    done
    grep -Fq 'bwrap --version' <<< "$runtime"
    grep -Fq 'socat -V' <<< "$runtime"
}

@test "the home is mounted read-only only, never writable as a whole" {
    run bash -c "sed -n 's/^[[:space:]]*-[[:space:]]*\(\\\${HOME}:[^[:space:]#]*\).*/\1/p' '$COMPOSE'"
    assert_success
    for line in $output; do
        [[ "$line" == *":ro" ]] || { echo "writable home mount: $line"; return 1; }
    done
}

@test "no host system directory is mounted" {
    for sensitive in "/:/" "/etc:" "/root" "/var/run:" "/proc" "/sys:" "/dev:"; do
        ! volumes | grep -qE "^${sensitive}" || { echo "mounts $sensitive"; return 1; }
    done
}

@test "the generated override masks Kronn's own secrets directory" {
    grep -q "docker-secret-masks.sh" "$PROJECT_ROOT/Makefile"
    grep -q "^    .config/kronn$" "$PROJECT_ROOT/scripts/docker-secret-masks.sh"
}

@test "Claude Code can save its sessions: every resumed turn needs them" {
    dockerfile="$PROJECT_ROOT/backend/Dockerfile"
    grep -q "/home/kronn/.claude/projects /home/kronn/.claude/sessions" "$dockerfile"
    grep -qE "^[[:space:]]+/home/kronn/\.claude$" "$dockerfile"
    for target in start start-prod; do
        sed -n "/^$target:/,/^\$/p" "$PROJECT_ROOT/Makefile" | grep -q "_own-claude-volumes"
    done
    grep -q "exec -T -u 0 backend chown kronn:kronn /home/kronn/.claude/projects /home/kronn/.claude/sessions" "$PROJECT_ROOT/Makefile"
}

# KT-2488: off by default, and nothing but what bubblewrap needs.
@test "the agent sandbox profile is Docker's own plus five calls" {
    run python3 - "$PROJECT_ROOT/.docker/seccomp-agent-sandbox.json" <<'PY'
import json, sys
rules = json.load(open(sys.argv[1]))
assert rules["defaultAction"] == "SCMP_ACT_ERRNO"
free = [r for r in rules["syscalls"] if r["action"] == "SCMP_ACT_ALLOW" and "bubblewrap" in r.get("comment", "")]
assert [r["names"] for r in free] == [["clone", "mount", "pivot_root", "umount2", "unshare"]], free
for call in ("bpf", "setns", "init_module", "reboot"):
    allowed = [r for r in rules["syscalls"] if call in r["names"] and r["action"] == "SCMP_ACT_ALLOW"]
    assert all(r.get("includes", {}).get("caps") for r in allowed), call
PY
    assert_success
}

@test "only KRONN_AGENT_SANDBOX=1 relaxes the container, and the choice is kept" {
    export HOME="$BATS_TEST_TMPDIR/home" KRONN_REPOS_DIR="$BATS_TEST_TMPDIR/home/repos"
    unset KRONN_DOCKER_SOCKET KRONN_EXTRA_REPOS KRONN_AGENT_SANDBOX
    mkdir -p "$KRONN_REPOS_DIR/kronn/scripts"
    cd "$KRONN_REPOS_DIR/kronn"
    cp "$PROJECT_ROOT/Makefile" .
    cp "$PROJECT_ROOT/scripts/docker-secret-masks.sh" scripts/
    make .env _gen-override </dev/null
    [ ! -e docker-compose.override.yml ]
    KRONN_AGENT_SANDBOX=true make .env _gen-override </dev/null
    [ ! -e docker-compose.override.yml ]
    KRONN_AGENT_SANDBOX=1 make .env _gen-override </dev/null
    make .env _gen-override </dev/null
    grep -qx 'KRONN_AGENT_SANDBOX=1' .env
    grep -qF 'seccomp=./.docker/seccomp-agent-sandbox.json' docker-compose.override.yml
    grep -qF 'systempaths=unconfined' docker-compose.override.yml
    forbid grep -q 'volumes:' docker-compose.override.yml
    # In parallel too: the override reads the .env being rewritten.
    KRONN_AGENT_SANDBOX='' make -j4 _gen-override .env </dev/null
    [ ! -e docker-compose.override.yml ]
}
