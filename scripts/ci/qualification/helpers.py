"""Compound CI checks with local paths, occupied ports and checkout ownership."""
import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import sys
import tarfile
import urllib.request


def signoffs(base):
    failures = []
    for sha in subprocess.check_output(
        ["git", "rev-list", "--no-merges", base + "..HEAD"], text=True
    ).splitlines():
        details = subprocess.check_output(
            ["git", "show", "-s", "--format=%an <%ae>%n%(trailers:key=Signed-off-by,valueonly)", sha],
            text=True,
        ).splitlines()
        # Git matches the trailer key case-insensitively. dco-check 0.6.0
        # compares the author's name and email with their original case.
        if details[0] not in details[1:]:
            failures.append(sha[:12])
    if failures:
        raise SystemExit("Missing author Signed-off-by trailer on " + ", ".join(failures))


def ci_tests():
    failed = []
    for test in sorted(Path("backend/scripts/ci").glob("test_*.py")):
        print(test.name, flush=True)
        if subprocess.run([sys.executable, str(test.resolve())], cwd="backend").returncode:
            failed.append(test.name)
    if failed:
        raise SystemExit("Failed CI scripts " + ", ".join(failed))


def toml():
    for path in Path("backend/src").rglob("*.rs"):
        lines = path.read_text(encoding="utf-8").splitlines()
        for index, line in enumerate(lines):
            if re.search(r"parse.*toml.*Value", line) and any(
                "unwrap_or_default" in row for row in lines[index:index+4]
            ):
                raise SystemExit(f"{path}:{index+1} silently discards a TOML error")


def features():
    for flags, pattern in [
        (["-p", "kronn"], r"kronn-[a-z0-9-]+ .*(test-support|full-tests)"),
        ([], r"kronn(-[a-z0-9-]+)? .*test-support"),
    ]:
        tree = subprocess.check_output(
            ["cargo", "tree", *flags, "-e", "normal,build", "-f", "{p} {f}", "--locked"],
            cwd="backend", text=True)
        for line in tree.splitlines():
            if re.search(pattern, line):
                raise SystemExit(f"Test feature in production build: {line}")


def linux_clippy():
    # The runtime image's build context omits the integration tests, examples
    # and frontend files read by include_str!. Supply the tracked checkout
    # without mounting the host home, Git credentials or the host target.
    image = next(line.split()[1] for line in Path("backend/Dockerfile").read_text().splitlines()
                 if line.startswith("FROM rust:") and line.endswith(" AS builder"))
    if not re.fullmatch(r"rust:[\w.-]+@sha256:[a-f0-9]{64}", image):
        raise SystemExit("Expected the pinned Rust builder")
    archive = Path(os.environ["RUNNER_TEMP"]) / "sources.tar"
    paths = subprocess.check_output(["git", "ls-files", "-z"]).split(b"\0")
    with tarfile.open(archive, "w") as tar:
        for raw in paths:
            if raw:
                path = Path(os.fsdecode(raw))
                if path.is_file() or path.is_symlink():
                    tar.add(path, recursive=False)
    with archive.open("rb") as source:
        subprocess.run(["docker", "run", "--rm", "-i", "--init", "-w", "/repo",
                        "-e", "CARGO_BUILD_JOBS", "-e", "CARGO_PROFILE_DEV_DEBUG",
                        "-e", "CARGO_INCREMENTAL", image, "sh", "-ec",
                        "tar xf - && rustup component add clippy && cd backend && "
                        "cargo clippy --workspace --locked --all-targets -- -D warnings"],
                       stdin=source, check=True)


def sandbox():
    command = (["sandbox-exec", "-p", "(version 1) (allow default)", "/usr/bin/true"]
               if sys.platform == "darwin" else
               ["bwrap", "--ro-bind", "/", "/", "--unshare-net", "/bin/true"])
    subprocess.run(command, check=True)


def ports():
    with socket.socket() as backend, socket.socket() as vite:
        for sock in (backend, vite):
            sock.bind(("127.0.0.1", 0))
        return backend.getsockname()[1], vite.getsockname()[1]


def e2e(publication):
    root = Path(os.environ["RUNNER_TEMP"])
    data = root / ("publication" if publication else "browser")
    port, dev = ports()
    url = f"http://127.0.0.1:{port}"
    env = dict(os.environ, KRONN_E2E_DEV_UI_PORT=str(dev), VITE_DEV_PORT=str(dev),
               KRONN_VITE_BACKEND_URL=url, KRONN_BACKEND_URL=url)
    env.pop("KRONN_SANDBOX_DIR", None)
    if publication:
        env["KRONN_SANDBOX_DIR"] = str(data)
    # This script verifies that the responding listener is the one it started.
    pid = int(subprocess.check_output(
        ["bash", "scripts/e2e-sandbox-backend.sh", str(data), str(port)], env=env))
    try:
        if publication:
            command = ["pnpm", "exec", "playwright", "test", "important-publication-authority"]
        else:
            repos = data / "repos"
            repos.mkdir()
            env["KRONN_REPOS_DIR"] = str(repos)
            local = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            for action, payload in [("scan-paths", {"paths": [str(repos)]}), ("complete", {})]:
                request = urllib.request.Request(
                    url + "/api/setup/" + action, data=json.dumps(payload).encode(),
                    headers={"Content-Type": "application/json"})
                with local.open(request, timeout=30) as response:
                    response.read()
            with local.open(url + "/api/setup/status", timeout=10) as response:
                status = json.load(response)
                if status.get("data", status).get("is_first_run") is not False:
                    raise SystemExit("Sandbox setup is incomplete")
            subprocess.run(["node", "--test", "e2e/fixtures/backend-url.test.mjs"],
                           cwd="frontend", env=env, check=True)
            command = ["pnpm", "test:e2e"]
        subprocess.run(command, cwd="frontend", env=env, check=True)
    finally:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass


if __name__ == "__main__":
    checks = {"linux-clippy": linux_clippy, "toml": toml, "features": features, "ci-tests": ci_tests,
              "sandbox": sandbox, "signoffs": signoffs,
              "e2e": lambda: e2e(False), "publication": lambda: e2e(True)}
    checks[sys.argv[1]](*sys.argv[2:])
