#!/usr/bin/env python3
"""Run the locally applicable PR checks before pushing a Kronn branch."""
import argparse
from collections import Counter
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile

from qualification.plan import plan
from qualification.queue import Queue, capacity, describe, locked
from qualification.reuse import Results, clean, fingerprint, git
from qualification.runner import Runner
from qualification.workflows import REMOTE, drift

ROOT = Path(__file__).resolve().parents[2]


def select(checks, names):
    if not names:
        return checks
    needed = set(names)
    missing = needed - {c.name for c in checks}
    if missing:
        raise ValueError(f"Unknown checks {sorted(missing)}. List the names with QUALIFY_ARGS=--plan")
    for check in reversed(checks):
        if check.name in needed:
            needed.update(check.needs)
    return [c for c in checks if c.name in needed]


def exit_code(results):
    return int("FAIL" in results.values())


def qualify(args, queue):
    checks = list(plan())
    errors = list(drift(ROOT / ".github/workflows", [c.name for c in checks]))
    if errors:
        raise RuntimeError("CI inventory drift\n" + "\n".join(errors))
    selected = select(checks, args.only)
    if not args.only:
        for name, why in REMOTE.items():
            print(f"SKIP   actions{name} 0.0s {why}")
        for platform in ("Linux", "Darwin", "Windows"):
            if not sys.platform.startswith(platform.lower()[:3]):
                print(f"SKIP   {platform} 0.0s native runner required for that platform")
    if args.plan:
        for check in selected:
            action = "SKIP " + check.skip if check.skip else " && ".join(check.commands)
            print(f"{check.name:22} {check.cwd:22} {action}")
        return 0

    head = git("rev-parse", "HEAD")
    branch = git("branch", "--show-current") or head[:12]
    base = git("merge-base", head, args.base)
    state = ROOT / "target/qualify"
    if any(p.is_symlink() for p in (state.parent, state, state / "build", state / "logs")):
        raise RuntimeError("target/qualify must be private to this checkout")
    with locked(state / "active"), tempfile.TemporaryDirectory(prefix="kr-q-") as directory:
        scratch = Path(directory)
        with (scratch / "changed").open("wb") as file:
            subprocess.run(["git", "-c", "core.quotePath=false", "diff", "--name-only",
                            "--diff-filter=d", base, head], stdout=file, check=True)
        signature = fingerprint(base, checks) if clean() else None
        cache = Results(state / "results.json", head, signature)
        hits = {} if args.fresh else cache.reusable(selected)
        executable = "kronn.exe" if os.name == "nt" else "kronn"
        if not (state / "build/debug" / executable).is_file():
            hits.pop("debug", None)
        print(f"{branch} {head} against {base}, {args.jobs} local lanes, "
              f"{capacity()} host build slots. Logs in {state / 'logs'}", flush=True)
        if not signature:
            print("Uncommitted changes or uncertain tool versions. No reuse or saved results.", flush=True)
        cache.begin(selected, hits)
        runner = Runner(ROOT, scratch, queue, branch, base)
        results = runner.run(selected, hits, args.jobs)
        if head != git("rev-parse", "HEAD") or (signature and not clean()):
            raise RuntimeError("checkout changed during qualification, rerun on the new revision")
        cache.record(selected, results)
        print("  ".join(f"{key} {count}" for key, count in sorted(Counter(results.values()).items())))
        return exit_code(results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default=os.environ.get("BASE") or "origin/main")
    parser.add_argument("--fresh", action="store_true", help="ignore previous green checks")
    parser.add_argument("--jobs", type=int, choices=(1, 2, 3), default=2)
    parser.add_argument("--only", nargs="+", help="check names, including their prerequisites")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--plan", action="store_true", help="print the plan without running it")
    modes.add_argument("--status", action="store_true", help="show active and waiting builds")
    modes.add_argument("--build", nargs=argparse.REMAINDER, help="queue one external build command")
    args = parser.parse_args()
    queue = None if args.plan else Queue()
    if args.status:
        rows = queue.status()
        limit = min((row["limit"] for row in rows), default=capacity())
        running = sum(row["state"] == "running" for row in rows)
        print(f"{len(rows)} builds, {running}/{limit} slots in use")
        ahead = 0
        for row in rows:
            reason = ""
            if row["state"] == "waiting":
                reason = f" (waiting for build slot, {ahead} waiting ahead)"
                ahead += 1
            print(f"{row['state']} {describe(row)}{reason}")
        return 0
    if args.build is not None:
        if not args.build:
            parser.error("--build needs a command")
        with queue.slot(git("branch", "--show-current") or git("rev-parse", "--short", "HEAD"),
                        Path(args.build[0]).name):
            return subprocess.call(args.build)
    os.chdir(ROOT)
    return qualify(args, queue)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f"Qualification failed: {error}")
