#!/usr/bin/env bats

load test_helper

setup() {
    TEST_TMPDIR="$(mktemp -d /tmp/kronn-version-sync-XXXXXX)"
    mkdir -p \
        "$TEST_TMPDIR/backend" \
        "$TEST_TMPDIR/desktop/src-tauri" \
        "$TEST_TMPDIR/docs" \
        "$TEST_TMPDIR/frontend" \
        "$TEST_TMPDIR/site"

    printf '1.2.3\n' > "$TEST_TMPDIR/VERSION"
    printf '[package]\nname = "kronn"\nversion = "1.2.3"\n' \
        > "$TEST_TMPDIR/backend/Cargo.toml"
    printf '[[package]]\nname = "kronn"\nversion = "1.2.3"\n' \
        > "$TEST_TMPDIR/backend/Cargo.lock"
    printf '[package]\nname = "kronn-desktop"\nversion = "1.2.3"\n' \
        > "$TEST_TMPDIR/desktop/src-tauri/Cargo.toml"
    printf '[[package]]\nname = "kronn"\nversion = "1.2.3"\n\n[[package]]\nname = "kronn-desktop"\nversion = "1.2.3"\n' \
        > "$TEST_TMPDIR/desktop/src-tauri/Cargo.lock"
    printf '{\n  "version": "1.2.3"\n}\n' > "$TEST_TMPDIR/frontend/package.json"
    printf '{\n  "version": "1.2.3"\n}\n' > "$TEST_TMPDIR/desktop/package.json"
    printf '{\n  "version": "1.2.3"\n}\n' > "$TEST_TMPDIR/desktop/src-tauri/tauri.conf.json"
    printf '## [1.2.3]\n' > "$TEST_TMPDIR/CHANGELOG.md"
    printf '> **Status: 1.2.3 (current release).**\n- [What\x27s new in 1.2.3](#whats-new-in-123)\n## What\x27s new in 1.2.3\n**First time with Kronn**\n\n> Hello\n\n**Updating to 1.2.3**\n\n> Read docs/releases/1.2.3-notes.md\n\ngit clone --branch 1.2.3 repo\n' \
        > "$TEST_TMPDIR/README.md"
    printf '> **Statut : 1.2.3 (version actuelle).**\n- [Nouveautés de la 1.2.3](#nouveautés-de-la-123)\n## Nouveautés de la 1.2.3\n**Première fois avec Kronn**\n\n> Bonjour\n\n**Mise à jour vers la 1.2.3**\n\n> Lis docs/releases/1.2.3-notes.md\n\ngit clone --branch 1.2.3 repo\n' \
        > "$TEST_TMPDIR/README.fr.md"
    printf '## Current release: 1.2.3\n' > "$TEST_TMPDIR/docs/index.md"
    printf 'git clone --branch 1.2.3 repo\n' > "$TEST_TMPDIR/docs/install.md"
    printf 'services:\n  backend:\n    image: ghcr.io/docroms/kronn-backend:${KRONN_IMAGE_TAG:-1.2.3}\n  frontend:\n    image: ghcr.io/docroms/kronn-frontend:${KRONN_IMAGE_TAG:-1.2.3}\n' \
        > "$TEST_TMPDIR/docker-compose.yml"
    printf '<a href="https://github.com/DocRoms/Kronn/releases/tag/1.2.3">v1.2.3</a>\n<div aria-label="Nouveautés de Kronn 1.2.3"><strong>1.2.3</strong></div>\n' > "$TEST_TMPDIR/site/index.html"
    printf '<a href="https://github.com/DocRoms/Kronn/releases/tag/1.2.3">v1.2.3</a>\n<div aria-label="What is new in Kronn 1.2.3"><strong>1.2.3</strong></div>\n' > "$TEST_TMPDIR/site/en.html"
    printf '<a href="https://github.com/DocRoms/Kronn/releases/tag/1.2.3">v1.2.3</a>\n<div aria-label="Novedades de Kronn 1.2.3"><strong>1.2.3</strong></div>\n' > "$TEST_TMPDIR/site/es.html"
    printf '<a href="https://github.com/DocRoms/Kronn/releases/tag/1.2.3">v1.2.3</a>\n<div aria-label="更新日志 Kronn 1.2.3"><strong>1.2.3</strong></div>\n' > "$TEST_TMPDIR/site/zh.html"
}

teardown() {
    rm -rf "$TEST_TMPDIR"
}

@test "version sync accepts a fully aligned release" {
    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_success
    assert_output --partial "Release version 1.2.3 is synchronized everywhere"
}

@test "version sync accepts a release tag equal to VERSION, with or without v" {
    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh" 1.2.3
    assert_success

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh" v1.2.3
    assert_success
}

@test "version sync rejects a release tag that differs from VERSION" {
    for tag in 1.2.4 1.2.3-rc1 1.2.30; do
        run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
            "$PROJECT_ROOT/scripts/check-version-sync.sh" "$tag"
        assert_failure
        assert_output --partial "release tag '$tag' does not match VERSION '1.2.3'"
    done
}

@test "version sync accepts a dated changelog release heading" {
    printf '## [1.2.3] - 2026-07-27\n' > "$TEST_TMPDIR/CHANGELOG.md"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_success
    assert_output --partial "Release version 1.2.3 is synchronized everywhere"
}

@test "version sync rejects stale README clone instructions" {
    printf '> **Status: 1.2.3 (current release).**\ngit clone --branch 1.2.2 repo\n' \
        > "$TEST_TMPDIR/README.md"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_failure
    assert_output --partial "README.md clone instructions do not use 1.2.3"
    assert_output --partial "README.md still contains stale clone version(s): 1.2.2"
}

@test "version sync rejects a README contents link to the previous release" {
    for link in "[What's new in 1.2.2](#whats-new-in-122)" "[What's new in 1.2.3](#whats-new-in-122)"; do
        sed -i.bak "s/^- \\[What.*/- $link/" "$TEST_TMPDIR/README.md"

        run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
            "$PROJECT_ROOT/scripts/check-version-sync.sh"

        assert_failure
        assert_output --partial "README.md contents do not link to what is new in 1.2.3"
        refute_output --partial "README.fr.md contents"
    done
}

@test "version sync requires a first-time prompt and an update prompt" {
    sed -i.bak -e 's/^> Hello$/Hello/' -e 's/^\*\*Updating to 1.2.3/**Updating to 1.2.2/' \
        "$TEST_TMPDIR/README.md"
    sed -i.bak 's/1.2.3-notes/1.2.2-notes/' "$TEST_TMPDIR/README.fr.md"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_failure
    assert_output --partial "README.md has no prompt under « First time with Kronn »"
    assert_output --partial "README.md has no prompt under « Updating to 1.2.3 »"
    assert_output --partial "still link to earlier release notes: docs/releases/1.2.2-notes.md"
    refute_output --partial "README.fr.md has no prompt"
}

@test "version sync rejects a stale public-site marker" {
    printf 'current v1.2.2\n' > "$TEST_TMPDIR/site/en.html"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_failure
    assert_output --partial "site/en.html does not link to the 1.2.3 release"
    assert_output --partial "site/en.html still contains stale current-version marker(s): v1.2.2"
}

@test "version sync rejects a stale manifest" {
    printf '{\n  "version": "1.2.2"\n}\n' > "$TEST_TMPDIR/frontend/package.json"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_failure
    assert_output --partial "frontend/package.json is '1.2.2' (expected '1.2.3')"
}

@test "version sync rejects stale documentation clone instructions" {
    printf 'git clone --branch 1.2.2 repo\n' > "$TEST_TMPDIR/docs/install.md"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_failure
    assert_output --partial "docs/install.md clone instructions do not use 1.2.3"
    assert_output --partial "docs/install.md still contains stale clone version(s): 1.2.2"
}

@test "version sync rejects a stale public release-note badge" {
    printf 'current v1.2.3\n<div aria-label="What is new in Kronn 1.2.2"><strong>1.2.2</strong></div>\n' \
        > "$TEST_TMPDIR/site/en.html"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_failure
    assert_output --partial "site/en.html release-note label is not 1.2.3"
    assert_output --partial "site/en.html release-note badge is not 1.2.3"
}

@test "version sync rejects a compose image tag that is not VERSION" {
    sed -i.bak 's/kronn-backend:${KRONN_IMAGE_TAG:-1.2.3}/kronn-backend:${KRONN_IMAGE_TAG:-1.2.2}/' \
        "$TEST_TMPDIR/docker-compose.yml"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_failure
    assert_output --partial "docker-compose.yml kronn-backend image tag is '1.2.2' (expected '1.2.3')"
}

@test "version sync rejects a compose file that lost a published image" {
    printf 'services:\n  backend:\n    build: ./backend\n' > "$TEST_TMPDIR/docker-compose.yml"

    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" \
        "$PROJECT_ROOT/scripts/check-version-sync.sh"

    assert_failure
    assert_output --partial "docker-compose.yml must default both kronn-backend and kronn-frontend images"
}

@test "version check catches a stale release on the Chinese site" {
    printf 'current v1.2.2\n' > "$TEST_TMPDIR/site/zh.html"
    run env KRONN_VERSION_ROOT="$TEST_TMPDIR" "$PROJECT_ROOT/scripts/check-version-sync.sh"
    assert_failure
    assert_output --partial "site/zh.html does not link to the 1.2.3 release"
}
