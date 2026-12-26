"""Reviewed mapping of pull-request workflow steps to local checks (KT-2678).

One word per step, in order. A colon marks infrastructure, never a successful
local check. Pin the reviewed contents too: replacing one command with another
does not change the step count. Never execute shell text extracted from YAML.
"""
import hashlib
import re

REMOTE = {
    ":setup": "runner provisioning or checkout, uses local tools instead",
    ":cache": "GitHub Actions cache or archive transfer",
    ":gate": "requires GitHub event, labels and check runs",
    ":artifact": "runner diagnostics or artifact publication",
    ":screens": "requires the PR body, base checkout and capture plan",
    ":scope": "runner selection, local plan includes all applicable suites",
}

WORKFLOWS = {
    "ci-build": ("3191f960531ebfad", {
        "require-ci-build-label": ":setup :gate",
        "test-desktop-compile": ":setup :setup :setup :setup :setup :setup install bundle desktop-clippy desktop-test",
        "test-docs-sidecar-windows": ":setup :setup :setup :setup exporter exporter-smoke :artifact",
        "portability-scope": ":setup :scope",
        "test-backend-portability": (
            ":setup :cache :setup :scope worktree maintenance cleanup wsl "
            "fs-guard secrets config-copies durable-file :cache"
        ),
        "build-release": ":setup :setup :cache release :cache",
        "ci-build-gates": ":gate :gate :gate :gate :gate",
        "lint-windows-skips": ":setup :setup windows-skips executables",
        "boot-scope": ":setup :scope",
        "test-boot-windows": ":setup :setup :setup install bundle :cache debug browser boot :artifact :cache",
    }),
    "ci-test": ("5ad31e6762fd073b", {
        "require-ci-label": ":setup :gate",
        "test-backend-build": (
            ":setup :cache :cache :cache :setup :setup :cache :cache :cache :cache :cache "
            ":cache fmt :setup rust-tests memory raw-command :cache :cache :cache"
        ),
        "test-backend-shard": ":setup :setup :cache sandbox rust-tests rust-tests :artifact :artifact :artifact",
        "test-backend": ":setup :setup :setup :cache :cache :cache coverage key-coverage :setup types",
        "test-backend-quality": (
            ":setup :setup :cache clippy doctests :cache toml with-conn temp-paths context "
            "mcp gateway pins crate-size features debt ci-tests matrix"
        ),
        "duplication-check": ":setup :setup duplicates",
        "diff-hygiene": ":setup diff",
        "test-python": ":setup :setup :setup slo exporter-floor private-identifiers captures mcp-tests sidecar",
        "test-frontend": ":setup :setup :setup install ts-native ts-legacy ts-strict oxlint eslint i18n theme vitest",
        "test-e2e": (
            ":setup :setup :setup :setup install :cache debug :cache "
            "e2e e2e e2e publication e2e :artifact :artifact :artifact"
        ),
        "test-shell": ":setup versions container bats",
        "security-scan": ":setup :setup :cache :setup audit desktop-audit :setup :setup install pnpm-audit",
        "ci-quality-gates": ":gate :gate :gate :gate :gate",
        "backend-ci-performance": ":setup :artifact",
    }),
    "ci-verdict": ("c15a7385b130717b", {
        "ci-quality-gates": ":setup :gate :gate :gate",
        "ci-build-gates": ":setup :gate :gate :gate",
    }),
    "dco": ("13a3e8d1a42bb9c8", {"dco": "signoffs"}),
    "ui-captures": ("862edf199499e81f", {
        "plan": ":setup :screens",
        "capture": ":setup :setup :screens :screens :screens :artifact",
    }),
}


def drift(directory, checks):
    """Count the repository's block-style steps. Unknown syntax fails closed.

    The digest covers even matrix, conditions, env, and inline YAML. The count
    gives a useful error when a job changed, without a YAML dependency in CI.
    """
    required = set(WORKFLOWS)
    covered = set()
    for path in sorted(directory.glob("*.y*ml")):
        text = path.read_text(encoding="utf-8")
        if path.stem not in WORKFLOWS:
            text = re.sub(r"(?m)^[ \t]*#.*$", "", text)
            trigger = re.search(r"""(?ms)^['"]?on['"]?\s*:(.*?)(?=^\S[^#\n]*:|\Z)""", text)
            if not trigger or re.search(r"\bpull_request(?:_target)?\b", trigger[1]):
                yield f"{path.name}: unclassified PR workflow"
            continue
        if path.stem not in required:
            yield f"{path.name}: duplicate workflow name"
        required.discard(path.stem)
        pin, mapping = WORKFLOWS[path.stem]
        digest = hashlib.sha256(text.encode()).hexdigest()[:16]
        if pin != digest:
            yield f"{path.name}: review local checks before updating {pin} to {digest}"
        jobs = re.split(r"^  ([\w-]+):.*$", text.partition("\njobs:")[2], flags=re.M)
        counts = {}
        for name, body in zip(jobs[1::2], jobs[2::2]):
            steps = body.partition("\n    steps:")[2]
            counts[name] = len(re.findall(r"^      - ", steps, flags=re.M))
        for name in sorted(set(mapping) | set(counts)):
            words = mapping.get(name, "").split()
            if not words or counts.get(name) != len(words):
                yield f"{path.name}/{name}: {counts.get(name)} steps, {len(words)} classified"
            covered.update(words)
    for name in sorted(required):
        yield f"{name}: missing workflow"
    # The Linux Clippy step also has a container path on non-Linux hosts.
    if "clippy" in covered:
        covered.add("linux-clippy")
    for name in sorted(covered - set(checks) - set(REMOTE)):
        yield f"{name}: no local implementation or exclusion reason"
    for name in sorted(set(checks) - covered):
        yield f"{name}: local check has no CI step"
