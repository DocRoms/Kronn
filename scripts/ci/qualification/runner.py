"""Bound independent lanes, isolate their data and keep one log per check."""
import concurrent.futures as futures
from contextlib import nullcontext
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time

from .plan import arguments
from .queue import capacity
from .helpers import ports


def environment(root, scratch, name):
    work = scratch / name
    work.mkdir()
    target = root / "target/qualify/build"
    binary = target / "debug" / ("kronn.exe" if os.name == "nt" else "kronn")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("KRONN_", "VITE_"))}
    jobs = str(max(1, (os.cpu_count() or 1) // (2 * capacity())))
    for key in ("CARGO_BUILD_JOBS", "NEXTEST_TEST_THREADS", "RUST_TEST_THREADS", "VITEST_MAX_WORKERS"):
        env.setdefault(key, jobs)
    port, dev = ports()
    env.pop("CARGO_BUILD_BUILD_DIR", None)
    env.pop("CARGO_LLVM_COV_TARGET_DIR", None)
    env.update(
        CI="true", ONNXRUNTIME_NODE_INSTALL="skip", CARGO_INCREMENTAL="0",
        CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0",
        __CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT="1",
        CARGO_TARGET_DIR=str(target),
        RUNNER_TEMP=str(work), TMPDIR=str(work), TMP=str(work), TEMP=str(work),
        KRONN_HOST_HOME=str(work / "home"), KRONN_USE_KEYCHAIN="0",
        KRONN_DATA_DIR=str(work / "data"), KRONN_RUN_ARTIFACTS_DIR=str(work / "artifacts"),
        KRONN_BACKUP_DIR=str(work / "backups"), KRONN_TEMPLATES_DIR=str(root / "templates"),
        KRONN_PORT=str(port), VITE_DEV_PORT=str(dev),
        KRONN_VITE_BACKEND_URL=f"http://127.0.0.1:{port}",
        KRONN_BIN=str(binary), KRONN_E2E_BINARY=str(binary),
        KRONN_FRONTEND_DIST=str(root / "frontend/dist"), KRONN_E2E_EXPECT_NO_AGENT="1",
    )
    if name == "rust-tests":
        env.update(
            TS_RS_EXPORT_DIR=str(work / "bindings"), NEXTEST_PROFILE="ci",
            LLVM_PROFILE_FILE_NAME="kronn-%8m.profraw",
            KRONN_DOCS_CITATIONS_CHANGED=str(scratch / "changed"),
            KRONN_DOCS_CITATIONS_REPORT_DIR=str(work / "citations"),
        )
        if sys.platform.startswith("linux"):
            env.update(RUSTC_WORKSPACE_WRAPPER=str(root / "scripts/ci/rustc_one_at_a_time.sh"),
                       KRONN_RUSTC_MEMORY_LOG=str(scratch / "memory"))
        if shutil.which("sandbox-exec" if sys.platform == "darwin" else "bwrap"):
            env["KRONN_TEST_REAL_SANDBOX"] = "1"
    return env


def excerpt(path):
    # A test run can generate hundreds of MB. Keep just the first errors
    # and final lines even when nextest prints thousands of successes.
    from collections import deque
    tail = deque(maxlen=6)
    errors = []
    with path.open(errors="replace") as log:
        for line in log:
            line = line.rstrip()[:300]
            tail.append(line)
            if len(errors) < 6 and re.search(r"\berror\b|\bFAIL(?:ED)?\b|panicked", line, re.I):
                errors.append(line)
    return "\n".join(dict.fromkeys(errors + list(tail)))


class Runner:
    def __init__(self, root, scratch, queue, branch, base):
        self.root, self.scratch, self.queue = root, scratch, queue
        self.branch, self.base = branch, base
        self.logs = root / "target/qualify/logs"
        self.logs.mkdir(parents=True, exist_ok=True)
        self.stop = threading.Event()

    def command(self, args, cwd, env, log):
        if self.stop.is_set():
            return 130
        with subprocess.Popen(args, cwd=cwd, env=env, stdout=log, stderr=subprocess.STDOUT,
                              start_new_session=os.name != "nt") as child:
            while child.poll() is None:
                if self.stop.wait(0.15):
                    if os.name == "nt":
                        child.terminate()
                    else:
                        os.killpg(child.pid, signal.SIGTERM)
                    try:
                        child.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        if os.name == "nt":
                            child.kill()
                        else:
                            os.killpg(child.pid, signal.SIGKILL)
                    return 130
            return child.returncode

    def execute(self, check):
        path = self.logs / (check.name + ".log")
        start = time.monotonic()
        status, detail = "PASS", ""
        slot = (self.queue.slot(self.branch, check.name, self.stop)
                if check.heavy else nullcontext())
        with path.open("w") as log:
            try:
                env = environment(self.root, self.scratch, check.name)
                values = dict(base=self.base, tmp=self.scratch, memory=self.scratch / "memory")
                if check.name in ("linux-clippy", "container"):
                    if not shutil.which("docker"):
                        status, detail = "SKIP", "Docker is not installed"
                    elif subprocess.run(["docker", "info"], stdout=subprocess.DEVNULL,
                                        stderr=log, timeout=15).returncode:
                        status, detail = "SKIP", "Docker daemon unavailable"
                if check.name == "bats" and not (self.root / "tests/bats/bats-core/bin/bats").is_file():
                    status, detail = "SKIP", "missing Bats submodules, run git submodule update --init"
                with slot if status == "PASS" else nullcontext():
                    for command in check.commands if status == "PASS" else ():
                        args = arguments(command, values)
                        if check.name == "install" and (self.root / "frontend/node_modules").is_symlink():
                            raise RuntimeError("Use a checkout with private frontend/node_modules")
                        if not shutil.which(args[0]):
                            status, detail = "SKIP", f"missing {args[0]}"
                            break
                        if args[:2] in (["cargo", "audit"], ["cargo", "nextest"]) and not shutil.which(
                                "cargo-" + args[1]):
                            status, detail = "SKIP", f"missing cargo-{args[1]}"
                            break
                        print("+", *args, file=log, flush=True)
                        if self.command(args, self.root / check.cwd, env, log):
                            status = "FAIL"
                            break
            except (OSError, RuntimeError, subprocess.SubprocessError) as error:
                print(error, file=log)
                status = "FAIL"
        if status == "FAIL":
            detail = f"{path}\n{excerpt(path)}"
        print(f"{status:6} {check.name} {time.monotonic()-start:.1f}s {detail}".rstrip(), flush=True)
        return status

    def run(self, checks, hits, jobs):
        results, active = {}, {}
        pending = list(checks)
        with futures.ThreadPoolExecutor(max_workers=jobs) as pool:
            try:
                while pending or active:
                    for check in pending.copy():
                        if not all(name in results for name in check.needs):
                            continue
                        blocked = [n for n in check.needs if results[n] in ("SKIP", "FAIL")]
                        reason = check.skip or ("requires " + ", ".join(blocked) if blocked else "")
                        if reason:
                            results[check.name] = "SKIP"
                            print(f"SKIP   {check.name} 0.0s {reason}", flush=True)
                        elif check.name in hits:
                            results[check.name] = "REUSED"
                            print(f"REUSED {check.name} 0.0s from {hits[check.name]}", flush=True)
                        elif len(active) < jobs and all(c.lane != check.lane for c in active.values()):
                            active[pool.submit(self.execute, check)] = check
                        else:
                            continue
                        pending.remove(check)
                    if active:
                        done, _ = futures.wait(active, return_when=futures.FIRST_COMPLETED)
                        for task in done:
                            results[active.pop(task).name] = task.result()
                    elif pending and not any(all(n in results for n in c.needs) for c in pending):
                        raise RuntimeError("missing or circular check prerequisites")
            except BaseException:
                self.stop.set()
                raise
        return results
