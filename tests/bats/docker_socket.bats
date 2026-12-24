#!/usr/bin/env bats
# KT-979 — the host's Docker socket is never given to the container by default:
# any agent in it could use the socket to become root on the host.

load test_helper

# Fail when the command succeeds. A bare `! cmd` does not: bats ignores a
# negated command's status unless it is the test's last line.
forbid() {
    if "$@"; then
        echo "forbidden, but found: $*"
        return 1
    fi
}

@test "the base compose file mounts neither the Docker socket nor its group" {
    forbid grep -qF "/var/run/docker.sock" "$PROJECT_ROOT/docker-compose.yml"
    forbid grep -q "^    group_add:" "$PROJECT_ROOT/docker-compose.yml"
}

@test "only KRONN_DOCKER_SOCKET=1 brings the socket and its group back, with a warning" {
    grep -q "KRONN_DOCKER_SOCKET" "$PROJECT_ROOT/Makefile"
    grep -q '"$$docker_socket" = "1" \]; then echo "      - /var/run/docker.sock:/var/run/docker.sock"' "$PROJECT_ROOT/Makefile"
    grep -q "agents can control Docker, and so this machine" "$PROJECT_ROOT/Makefile"
}

# Exercise the same generators as start, without starting Docker or writing
# the developer's .env, override or home.
socket_fixture() {
    export HOME="$BATS_TEST_TMPDIR/home"
    export KRONN_REPOS_DIR="$HOME/repos"
    unset KRONN_DOCKER_SOCKET KRONN_EXTRA_REPOS
    mkdir -p "$KRONN_REPOS_DIR/kronn/scripts"
    cd "$KRONN_REPOS_DIR/kronn"
    cp "$PROJECT_ROOT/Makefile" .
    cp "$PROJECT_ROOT/scripts/docker-secret-masks.sh" scripts/
}

@test "regenerating .env keeps a saved Docker socket opt-in across starts" {
    socket_fixture
    echo KRONN_DOCKER_SOCKET=1 > .env
    for pass in 1 2; do
        run make .env _gen-override </dev/null
        assert_success
        assert_output --partial "agents can control Docker"
        grep -qx 'KRONN_DOCKER_SOCKET=1' .env
        grep -qF '/var/run/docker.sock:/var/run/docker.sock' docker-compose.override.yml
        grep -q '^    group_add:' docker-compose.override.yml
    done
}

@test "an explicit environment choice overrides the saved Docker socket setting both ways" {
    socket_fixture
    echo KRONN_DOCKER_SOCKET=0 > .env
    KRONN_DOCKER_SOCKET=1 make .env _gen-override </dev/null
    grep -qF '/var/run/docker.sock:/var/run/docker.sock' docker-compose.override.yml
    KRONN_DOCKER_SOCKET=0 make .env _gen-override </dev/null
    forbid grep -qx 'KRONN_DOCKER_SOCKET=1' .env
    [ ! -e docker-compose.override.yml ]
}

@test "the socket stays off by default and only an exact 1 opts in" {
    socket_fixture
    make .env _gen-override </dev/null
    [ ! -e docker-compose.override.yml ]
    printf '%s\n' KRONN_DOCKER_SOCKET=1 KRONN_DOCKER_SOCKET=true > .env
    make .env _gen-override </dev/null
    [ ! -e docker-compose.override.yml ]
    echo KRONN_DOCKER_SOCKET=1 > .env
    KRONN_DOCKER_SOCKET='' make .env _gen-override </dev/null
    [ ! -e docker-compose.override.yml ]
}

# The host's daemon resolves a bind source on the host: a step started in
# /host-home/work/app gives it a path that does not exist there (KT-2485).
@test "an extra repositories folder under the home is also mounted at its host path, once" {
    socket_fixture
    mkdir -p "$HOME/work" "$BATS_TEST_TMPDIR/outside"
    primary="$(cd "$KRONN_REPOS_DIR" && pwd -P)"
    KRONN_EXTRA_REPOS="$HOME/work:$BATS_TEST_TMPDIR/outside:$HOME/work/:$primary" make .env _gen-override </dev/null
    [ "$(grep -cxF "      - $HOME/work:/host-home/work:rw" docker-compose.override.yml)" -eq 1 ]
    [ "$(grep -cxF "      - $HOME/work:$HOME/work:rw" docker-compose.override.yml)" -eq 1 ]
    [ "$(grep -cxF "      - $BATS_TEST_TMPDIR/outside:$BATS_TEST_TMPDIR/outside:rw" docker-compose.override.yml)" -eq 1 ]
    # docker-compose.yml already mounts the primary folder at both paths.
    forbid grep -qF -- "- $primary:" docker-compose.override.yml
}

@test "the host's RTK version reaches the container, or says it is missing or unreadable" {
    socket_fixture
    mkdir bin
    for case in "rtk 0.42.4=0.42.4" "rtk v1.4.0 (oss)=1.4.0" "broken=unknown"; do
        printf '#!/bin/sh\necho "%s"\n' "${case%=*}" > bin/rtk
        chmod +x bin/rtk
        PATH="$PWD/bin:$PATH" make .env </dev/null
        grep -qx "KRONN_HOST_RTK=${case#*=}" .env
    done
    PATH=/usr/bin:/bin make .env </dev/null
    grep -qx "KRONN_HOST_RTK=missing" .env
    grep -qF 'KRONN_HOST_RTK=${KRONN_HOST_RTK:-unknown}' "$PROJECT_ROOT/docker-compose.yml"
}

@test "both places of the primary folder get its masks" {
    socket_fixture
    mkdir -p "$KRONN_REPOS_DIR/aws"
    ln -s "$KRONN_REPOS_DIR/aws" "$HOME/.aws"
    make .env _gen-override </dev/null
    primary="$(cd "$KRONN_REPOS_DIR" && pwd -P)"
    rel="$(sed -n 's/^KRONN_REPOS_REL=//p' .env)"
    grep -qxF "      - ./.docker/empty:$primary/aws:ro" docker-compose.override.yml
    grep -qxF "      - ./.docker/empty:/host-home/$rel/aws:ro" docker-compose.override.yml
}

@test "a refused repositories folder stops the start and writes no override" {
    socket_fixture
    mkdir -p "$HOME/.ssh/repos"
    export KRONN_EXTRA_REPOS="$HOME/.ssh/repos"
    run make .env _gen-override </dev/null
    assert_failure
    assert_output --partial "holds credentials"
    [ ! -e docker-compose.override.yml ]
}
