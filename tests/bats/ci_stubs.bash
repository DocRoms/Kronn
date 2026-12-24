# Stubs for the CI scripts that talk to GitHub through `gh` and wait with `sleep`.
#
# `gh api [-X <method>] <url> [--jq <filter>]` serves $FIXTURES/<url path with
# "/" as "_">.json through the caller's own --jq filter, and logs every call in
# $FIXTURES/calls.log. A POST answers 0, or 1 when its URL contains one of the
# space-separated words of $POST_REFUSED (a fork's read-only token).
#
# `sleep` returns at once, logs "sleep <n>", and runs $FIXTURES/on_sleep when it
# exists: a test sets it with `on_sleep <shell command>` to change the world
# while the script waits. $FIXTURES/sleeps counts the calls.

install_ci_stubs() {
    TEST_TMPDIR="$(mktemp -d "${TMPDIR:-/tmp}/kronn-ci-XXXXXX")"
    mkdir -p "$TEST_TMPDIR/bin" "$TEST_TMPDIR/fx"
    cat > "$TEST_TMPDIR/bin/gh" <<'GH'
#!/usr/bin/env bash
shift
method=GET url="" filter="."
while [ $# -gt 0 ]; do
    case "$1" in
        -X) method="$2"; shift 2 ;;
        --jq) filter="$2"; shift 2 ;;
        *) url="$1"; shift ;;
    esac
done
echo "$method $url" >> "$FIXTURES/calls.log"
key="$(printf '%s' "$url" | sed -E 's#^repos/[^/]+/[^/]+/##; s#\?.*##; s#/#_#g')"
if [ -s "$FIXTURES/$key.errors" ]; then
    head -1 "$FIXTURES/$key.errors" >&2
    sed '1d' "$FIXTURES/$key.errors" > "$FIXTURES/remaining"
    mv "$FIXTURES/remaining" "$FIXTURES/$key.errors"
    exit 1
fi
if [ "$method" = POST ]; then
    for refused in $POST_REFUSED; do
        case "$url" in *"$refused"*) exit 1 ;; esac
    done
    exit 0
fi
if [ -f "$FIXTURES/$key.hook" ]; then . "$FIXTURES/$key.hook"; fi
jq -r "$filter" "$FIXTURES/$key.json"
GH
    cat > "$TEST_TMPDIR/bin/date" <<'DATE'
#!/usr/bin/env bash
if [ "$1" = +%s ]; then
    cat "$FIXTURES/time"
else
    exec /bin/date "$@"
fi
DATE
    cat > "$TEST_TMPDIR/bin/sleep" <<'SLEEP'
#!/usr/bin/env bash
echo "sleep $1" >> "$FIXTURES/calls.log"
echo >> "$FIXTURES/sleeps"
echo "$(( $(cat "$FIXTURES/time") + $1 ))" > "$FIXTURES/time"
[ ! -f "$FIXTURES/on_sleep" ] || . "$FIXTURES/on_sleep"
SLEEP
    chmod +x "$TEST_TMPDIR/bin/gh" "$TEST_TMPDIR/bin/sleep" "$TEST_TMPDIR/bin/date"
    export PATH="$TEST_TMPDIR/bin:$PATH" FIXTURES="$TEST_TMPDIR/fx"
    echo 1000 > "$FIXTURES/time"
    export POST_REFUSED=""
}

# on_sleep <shell command>: run it on every `sleep`. $PPID is the script waiting.
on_sleep() {
    printf '%s\n' "$1" > "$FIXTURES/on_sleep"
}

# Number of sleeps so far.
sleeps() {
    if [ -f "$FIXTURES/sleeps" ]; then wc -l < "$FIXTURES/sleeps" | tr -d ' '; else echo 0; fi
}

# True when the stubbed `gh` was asked to POST <url> (e.g. repos/o/r/actions/runs/1/cancel).
posted() {
    grep -qxF "POST $1" "$FIXTURES/calls.log" 2>/dev/null
}

# The negative checks below fail by an explicit `return 1`. Never write `! cmd`
# in the middle of a test: bats does not fail on a negated command that
# succeeds, so the check would pass whatever the script did.

# Fails when the stubbed `gh` was asked to POST <url>.
not_posted() {
    if posted "$1"; then
        echo "unexpected POST $1" >&2
        return 1
    fi
}

# Fails when the stubbed `gh` POSTed anything.
no_post() {
    if grep -q '^POST' "$FIXTURES/calls.log" 2>/dev/null; then
        echo "unexpected POST:" >&2
        grep '^POST' "$FIXTURES/calls.log" >&2
        return 1
    fi
}

# Fails when a call of the stubbed `gh` or `sleep` matches the fixed string <text>.
no_call() {
    if grep -qF -- "$1" "$FIXTURES/calls.log" 2>/dev/null; then
        echo "unexpected call matching '$1':" >&2
        grep -F -- "$1" "$FIXTURES/calls.log" >&2
        return 1
    fi
}
