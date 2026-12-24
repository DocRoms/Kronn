#!/usr/bin/env bats
# KT-962 — the host's secrets are hidden from the backend container.

load test_helper

setup() {
    FAKE_HOME="$BATS_TEST_TMPDIR/home"
    mkdir -p "$FAKE_HOME"
    SCRIPT="$PROJECT_ROOT/scripts/docker-secret-masks.sh"
}

@test "an existing secrets directory or file is covered by an empty read-only mount" {
    mkdir -p "$FAKE_HOME/.config/kronn" "$FAKE_HOME/.aws" "$FAKE_HOME/.ssh"
    touch "$FAKE_HOME/.netrc" "$FAKE_HOME/.git-credentials"
    run "$SCRIPT" "$FAKE_HOME" /e/dir /e/file
    assert_success
    assert_line "      - /e/dir:/host-home/.config/kronn:ro"
    assert_line "      - /e/dir:/host-home/.aws:ro"
    assert_line "      - /e/dir:/host-home/.ssh:ro"
    assert_line "      - /e/file:/host-home/.netrc:ro"
    assert_line "      - /e/file:/host-home/.git-credentials:ro"
}

@test "an absent path is not masked, so no mount point is needed inside the read-only home" {
    run "$SCRIPT" "$FAKE_HOME" /e/dir /e/file
    assert_success
    assert_output ""
}

@test "a file where a directory is expected, or the reverse, is not mounted over" {
    touch "$FAKE_HOME/.aws"
    mkdir -p "$FAKE_HOME/.netrc"
    run "$SCRIPT" "$FAKE_HOME" /e/dir /e/file
    assert_success
    refute_output --partial ".aws"
    refute_output --partial ".netrc"
}

@test "the empty mount sources ship with the repository" {
    [ -d "$PROJECT_ROOT/.docker/empty" ]
    [ -f "$PROJECT_ROOT/.docker/empty-file" ]
    [ ! -s "$PROJECT_ROOT/.docker/empty-file" ]
}

@test "the Azure profile stays visible: the Microsoft 365 plugin reads it through /host-home" {
    mkdir -p "$FAKE_HOME/.azure"
    run "$SCRIPT" "$FAKE_HOME" /e/dir /e/file
    assert_success
    refute_output --partial ".azure"
    grep -q '/host-home/.azure' "$PROJECT_ROOT/backend/scripts/azure-docker-wrapper.sh"
}

# KT-2485: a repositories folder is mounted at its host path too, where the
# masks of /host-home hide nothing.
volumes() { run "$SCRIPT" "$FAKE_HOME" /e/dir /e/file "$@"; }

@test "the credentials below a mounted folder are masked at each place it is mounted" {
    mkdir -p "$FAKE_HOME/.config/gh" "$FAKE_HOME/.aws" "$FAKE_HOME/work"
    volumes "" "$FAKE_HOME/.config:$FAKE_HOME/work"
    assert_success
    assert_line "      - $FAKE_HOME/.config:$FAKE_HOME/.config:rw"
    assert_line "      - $FAKE_HOME/.config:/host-home/.config:rw"
    assert_line "      - /e/dir:$FAKE_HOME/.config/gh:ro"
    [ "$(grep -cxF "      - /e/dir:/host-home/.config/gh:ro" <<<"$output")" -eq 1 ]
    refute_output --partial ":$FAKE_HOME/.aws:"
}

@test "a folder named through a link, or the home reached through one, hides the same credentials" {
    mkdir -p "$FAKE_HOME/.config/gh"
    touch "$FAKE_HOME/.netrc"
    ln -s "$FAKE_HOME/.config" "$FAKE_HOME/alias"
    ln -s "$FAKE_HOME" "$BATS_TEST_TMPDIR/linked"
    volumes "" "$FAKE_HOME/alias:$BATS_TEST_TMPDIR/linked"
    assert_success
    assert_line "      - /e/dir:$FAKE_HOME/alias/gh:ro"
    assert_line "      - /e/dir:/host-home/alias/gh:ro"
    assert_line "      - /e/dir:$BATS_TEST_TMPDIR/linked/.config/gh:ro"
    assert_line "      - /e/file:$BATS_TEST_TMPDIR/linked/.netrc:ro"
}

@test "credentials kept elsewhere behind a link are masked where they really are" {
    mkdir -p "$BATS_TEST_TMPDIR/data/aws"
    touch "$BATS_TEST_TMPDIR/data/netrc"
    ln -s "$BATS_TEST_TMPDIR/data/aws" "$FAKE_HOME/.aws"
    ln -s ../data/netrc "$FAKE_HOME/.netrc"
    volumes "" "$BATS_TEST_TMPDIR/data"
    assert_success
    assert_line "      - /e/dir:$BATS_TEST_TMPDIR/data/aws:ro"
    assert_line "      - /e/file:$BATS_TEST_TMPDIR/data/netrc:ro"
}

@test "a primary folder outside the home is masked at its second place too" {
    mkdir -p "$BATS_TEST_TMPDIR/data/aws"
    ln -s "$BATS_TEST_TMPDIR/data/aws" "$FAKE_HOME/.aws"
    volumes "$BATS_TEST_TMPDIR/data" "" .kronn-external-repos
    assert_success
    assert_line "      - /e/dir:$BATS_TEST_TMPDIR/data/aws:ro"
    assert_line "      - /e/dir:/host-home/.kronn-external-repos/aws:ro"
}

@test "the primary folder gets its masks but no second mount" {
    mkdir -p "$FAKE_HOME/.config/gh"
    volumes "$FAKE_HOME/.config" ""
    assert_success
    assert_line "      - /e/dir:$FAKE_HOME/.config/gh:ro"
    refute_output --partial ":rw"
}

@test "a folder that is a credential path, or sits in one, is refused, even through a link" {
    mkdir -p "$FAKE_HOME/.ssh/repos"
    ln -s "$FAKE_HOME/.ssh/repos" "$FAKE_HOME/innocent"
    # Docker would create the last one inside the credential path.
    for folder in "$FAKE_HOME/.ssh" "$FAKE_HOME/.ssh/repos" "$FAKE_HOME/innocent" "$FAKE_HOME/innocent/new/one"; do
        volumes "" "$folder"
        assert_failure
        assert_output --partial "holds credentials"
        volumes "$folder" ""
        assert_failure
    done
}

@test "a relative path, a dot component, a file or a broken link is refused" {
    touch "$FAKE_HOME/file"
    ln -s "$FAKE_HOME/nowhere" "$FAKE_HOME/broken"
    for folder in work ./work "$FAKE_HOME/work/../.config" "$FAKE_HOME/file" "$FAKE_HOME/broken"; do
        volumes "" "$folder"
        assert_failure
        assert_output --partial "refused"
    done
}

@test "the whole disk is refused however it is written, even with nothing to hide" {
    ln -s / "$FAKE_HOME/disk"
    for folder in / // "$FAKE_HOME/disk" "$FAKE_HOME/disk/"; do
        volumes "" "$folder"
        assert_failure
        assert_output --partial "whole disk"
        volumes "$folder" ""
        assert_failure
        assert_output --partial "whole disk"
    done
}
