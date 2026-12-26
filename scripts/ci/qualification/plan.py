"""Local counterparts of the PR steps. Keep commands explicit and reviewable."""
from dataclasses import dataclass
import platform
import shutil
import sys


@dataclass(frozen=True)
class Check:
    name: str
    commands: tuple
    cwd: str = "."
    lane: str = "quick"
    needs: tuple = ()
    skip: str = ""
    heavy: bool = False
    reusable: bool = False


def plan(system=None, which=shutil.which):
    system = system or platform.system()
    windows = "" if system == "Windows" else "requires a Windows host"
    tools = "scripts/ci/qualification/helpers.py "
    yield Check("diff", ("scripts/check-diff.sh {base}",))
    yield Check("signoffs", (tools + "signoffs {base}",))
    yield Check("versions", ("make check-version",))
    yield Check("slo", ("node scripts/ci/test_backend_ci_slo.mjs",))
    yield Check("exporter-floor", ("node desktop/scripts/build-docs-sidecar.test.mjs",))
    for name in ("windows-skips", "test-executables", "private-identifiers"):
        path = "scripts/ci/lint_" + name.replace("-", "_") + ".py"
        yield Check(name.removeprefix("test-"), (path.replace("/lint_", "/test_lint_"), path))
    yield Check("captures", ("python3 -m unittest discover -s scripts/ci/ui_captures -v",))
    yield Check("mcp-tests", ("python3 -m unittest discover -s backend/scripts -p test_*.py -v",))
    yield Check("sidecar", ("python3 -m unittest test_build_bundle.py test_parent_watch.py -v",),
                "backend/sidecars/docs")
    for name, script in {
        "with-conn": "lint_with_conn_unwrap", "temp-paths": "lint_fixed_temp_paths",
        "context": "context_budget", "mcp": "mcp_surface_budget", "gateway": "nginx_body_limits",
        "pins": "image_pins", "crate-size": "crate_size", "debt": "tech_debt_registry",
        "matrix": "agent_task_matrix",
    }.items():
        yield Check(name, ("scripts/ci/" + script + ".py",), "backend")
    yield Check("ci-tests", (tools + "ci-tests",))
    yield Check("toml", (tools + "toml",))
    yield Check("duplicates", ("npx --yes jscpd@4 backend/src frontend/src backend/scripts --config .jscpd.json",))
    yield Check("container", ("docker pull debian:trixie-slim",))
    yield Check("bats", ("make test-shell",))
    yield Check("audit", ("cargo audit",), "backend", "rust")
    yield Check("desktop-audit", ("cargo audit",), "desktop/src-tauri", "rust")

    def rust(name, command, **options):
        return Check(name, (command,), "backend", "rust", heavy=True, reusable=True, **options)

    yield Check("fmt", ("cargo fmt --all -- --check",), "backend", "rust", reusable=True)
    yield Check("features", (tools + "features",), lane="rust", reusable=True)
    yield rust("clippy", "cargo clippy --workspace --locked --all-targets -- -D warnings")
    yield Check("linux-clippy", (tools + "linux-clippy",), lane="rust",
                skip="already native" if system == "Linux" else "", heavy=True, reusable=True)
    yield rust("doctests", "cargo test --workspace --locked --doc")
    yield rust("raw-command", "cargo run --locked --example lint-no-raw-command --quiet")
    yield Check("types", ("make typegen-check",), lane="rust", heavy=True, reusable=True)
    sandbox = {"Darwin": "sandbox-exec", "Linux": "bwrap"}.get(system)
    yield Check("sandbox", (tools + "sandbox",), lane="rust",
                skip="" if sandbox and which(sandbox) else "requires bubblewrap or sandbox-exec")
    coverage = "" if which("cargo-llvm-cov") else "missing cargo-llvm-cov"
    tests = "cargo nextest run --workspace --locked"
    if not coverage:
        tests = "cargo llvm-cov nextest --workspace --locked --no-report"
    yield rust("rust-tests", tests)
    yield Check("memory", ("scripts/ci/rustc_memory.py {memory}",), "backend", "rust",
                ("rust-tests",), "" if system == "Linux" else "requires GNU /usr/bin/time on Linux",
                reusable=True)
    yield rust("coverage", "cargo llvm-cov report --workspace --summary-only "
               "--fail-under-lines 83 --fail-under-functions 83 --fail-under-regions 83",
               needs=("rust-tests",), skip=coverage)
    yield rust("key-coverage", "../scripts/check-keymgmt-coverage.sh",
               needs=("rust-tests",), skip=coverage)
    yield rust("release", "cargo build --release --locked -p kronn --bin kronn")
    for name, module in {
        "worktree": "core::worktree", "maintenance": "api::maintenance",
        "cleanup": "db::orchestration", "wsl": "agents::wsl", "fs-guard": "core::fs_guard",
        "secrets": "acp::secret_files", "config-copies": "core::config_copies",
        "durable-file": "core::durable_file",
    }.items():
        yield rust(name, "cargo test --locked --workspace --lib --no-default-features -- "
                   + module + " " + module.replace("::", "__"))
    yield rust("debug", "cargo build --locked -p kronn --bin kronn")
    yield Check("install", ("pnpm install --frozen-lockfile",), "frontend", "ui")
    for name, command in {
        "ts-native": "typecheck:native", "ts-legacy": "typecheck:legacy",
        "ts-strict": "typecheck:strict", "oxlint": "lint:fast",
        "eslint": "lint --max-warnings 60", "i18n": "lint:i18n", "theme": "lint:theme",
        "vitest": "test:coverage", "pnpm-audit": "audit --audit-level=moderate",
        "bundle": "build", "browser": "exec playwright install chromium --only-shell",
    }.items():
        yield Check(name, ("pnpm " + command,), "frontend", "ui", ("install",))
    for name, command in (("desktop-clippy", "clippy --locked -- -D warnings"),
                          ("desktop-test", "test --locked")):
        yield Check(name, ("cargo " + command,), "desktop/src-tauri", "rust",
                    ("bundle",), heavy=True)
    yield Check("exporter", ("node desktop/scripts/build-docs-sidecar.mjs",), lane="ui", skip=windows)
    yield Check("exporter-smoke", ("python3 backend/sidecars/docs/smoke_bundle.py "
                "desktop/src-tauri/resources/docs-sidecar/kronn-docs/kronn-docs.exe "
                "--diagnostics {tmp}/docs-sidecar-smoke.log",), lane="ui", needs=("exporter",),
                skip=windows)
    yield Check("boot", ("pnpm test:boot",), "frontend", "ui", ("debug", "browser", "bundle"),
                windows)
    for name in ("e2e", "publication"):
        yield Check(name, (tools + name,), lane="ui", needs=("debug", "browser"),
                    skip="requires Bash and lsof on a Unix host" if system == "Windows" else "")


def arguments(command, values):
    """Only substitute paths after splitting so a space never creates an argument."""
    args = [word.format_map(values) for word in command.split()]
    if args[0].endswith(".py"):
        args.insert(0, sys.executable)
    if args[0] == "python3":
        args[0] = sys.executable
    if args[0].endswith(".sh"):
        args.insert(0, "bash")
    return args
