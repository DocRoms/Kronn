"""KT-2678 / KT-1772 — exercise the local workflow inventory and runner."""
from contextlib import contextmanager, redirect_stdout
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[3]
CI = ROOT / "scripts/ci"
sys.path.insert(0, str(CI))

from qualify import exit_code, main, select
from qualification.helpers import signoffs
from qualification.plan import Check, plan
from qualification.queue import Queue, capacity, describe, locked
from qualification.reuse import Results, clean, git
from qualification.runner import Runner, environment
from qualification.workflows import drift


@contextmanager
def checkout(root):
    previous = Path.cwd()
    os.chdir(root)
    try:
        # Keep tests independent of the contributor's signing and hooks.
        git("init", "--quiet")
        git("config", "user.name", "Local checks")
        git("config", "user.email", "checks@example.com")
        git("config", "commit.gpgsign", "false")
        git("config", "core.hooksPath", str(root / "no-hooks"))
        yield
    finally:
        os.chdir(previous)


def commit(path, body):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(body)
    git("add", "--", str(path))
    git("commit", "-qs", "-m", "fixture")
    return git("rev-parse", "HEAD")


class Qualification(unittest.TestCase):
    def test_qualification_reuses_only_a_live_validation_ticket(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(
                os.environ, {"KRONN_WORKER_MAX_CONCURRENT_BUILDS": "1"}):
            queue = Queue(Path(tmp))
            with queue.slot("lane", "integration validation"):
                name = next(Path(tmp).glob("*.ticket")).name
                with patch.dict(os.environ, {"KRONN_VALIDATION_TICKET": name}):
                    stop = Mock()
                    stop.is_set.return_value = False
                    stop.wait.return_value = True  # fail promptly on a second reservation
                    with queue.slot("lane", "inner", stop):
                        self.assertEqual(len(queue.status()), 1)
                        self.assertTrue(queue.validation_slot.locked())
            with patch.dict(os.environ, {"KRONN_VALIDATION_TICKET": name}):
                with queue.slot("lane", "fresh"):
                    self.assertEqual(queue.status()[0]["check"], "fresh")

    def test_status_uses_the_active_limit_and_fifo_position(self):
        rows = [dict(pid=1, branch="lane", check="validation", state=state,
                     since=1, limit=limit)
                for state, limit in [("running", 1), ("waiting", 3), ("waiting", 3)]]
        output = io.StringIO()
        with patch("qualify.Queue") as queue, patch.object(sys, "argv", ["qualify", "--status"]), \
                redirect_stdout(output):
            queue.return_value.status.return_value = rows
            self.assertEqual(main(), 0)
        self.assertIn("1/1 slots in use", output.getvalue())
        self.assertIn("0 waiting ahead", output.getvalue())
        self.assertIn("1 waiting ahead", output.getvalue())

    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="qualification-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.queue = Queue(self.root / "queue")
        self.checks = list(plan())
        self.names = [check.name for check in self.checks]

    def test_only_the_signoff_key_is_case_insensitive(self):
        # KT-2614. Exercise Git's trailer parser as the local PR check does.
        identity = "Local checks <checks@example.com>"
        cases = [
            ("Signed-off-by: " + identity, True),
            ("signed-off-by: " + identity, True),
            ("sIgNeD-oFf-BY: " + identity, True),
            ("", False),
            ("Signed-off-by: Other Person <other@example.com>", False),
            ("signed-off-by: Local Checks <checks@example.com>", False),
            ("Signed-off-by: Local checks <Checks@example.com>", False),
            ("signed-off-by: Local checks <other@example.com>", False),
        ]
        author = {"GIT_AUTHOR_NAME": "Local checks", "GIT_AUTHOR_EMAIL": "checks@example.com"}
        with patch.dict(os.environ, author), checkout(self.root):
            commit("base", "initial")
            for trailer, accepted in cases:
                with self.subTest(trailer=trailer):
                    base = git("rev-parse", "HEAD")
                    git("commit", "--allow-empty", "-q", "-m", "fixture", "-m", trailer)
                    if accepted:
                        signoffs(base)
                    else:
                        with self.assertRaisesRegex(SystemExit, "Missing author Signed-off-by"):
                            signoffs(base)

    def test_every_pr_step_is_classified_and_every_check_is_reachable(self):
        self.assertEqual(list(drift(ROOT / ".github/workflows", self.names)), [])
        self.assertEqual(len(set(self.names)), len(self.names))
        for index, check in enumerate(self.checks):
            self.assertTrue(set(check.needs).issubset(self.names[:index]), check)
            for cmd in check.commands:
                first = cmd.split()[0]
                if first.endswith((".py", ".sh")):
                    self.assertTrue((ROOT / check.cwd / first).is_file(), check)

    def test_added_step_changed_command_missing_check_and_new_workflow_fail(self):
        folder = self.root / "workflows"
        shutil.copytree(ROOT / ".github/workflows", folder)
        self.assertTrue(list(drift(folder, set(self.names) - {"clippy"})))
        path = folder / "ci-test.yml"
        before = path.read_text()
        path.write_text(before.replace("    steps:\n", "    steps:\n      - run: true\n", 1))
        self.assertTrue(any("steps" in message for message in drift(folder, self.names)))
        path.write_text(before.replace("pnpm lint:theme", "pnpm run something-else"))
        self.assertTrue(list(drift(folder, self.names)))
        path.write_text(before)
        (folder / "new.yaml").write_text("on: [push, pull_request]\njobs: {}\n")
        self.assertTrue(list(drift(folder, self.names)))

    def test_selection_runs_prerequisites_and_declares_native_limitations(self):
        selected = select(self.checks, ["publication"])
        self.assertEqual({c.name for c in selected}, {"debug", "install", "browser", "publication"})
        with self.assertRaises(ValueError):
            select(self.checks, ["typo"])
        checks = {c.name: c for c in plan("Darwin", which=lambda name: None)}
        self.assertIn("Windows", checks["boot"].skip)
        self.assertTrue(checks["coverage"].skip)
        self.assertIn("cargo nextest run", checks["rust-tests"].commands[0])

    def test_frontend_reuses_green_rust_only_with_the_original_commit(self):
        repo = self.root / "repo"
        repo.mkdir()
        path = self.root / "results.json"
        with checkout(repo):
            old = commit("backend/src/main.rs", 'include_str!("../../frontend/src/routes.ts");')
            cache = Results(path, old, "tools")
            checks = select(self.checks, ["clippy", "fmt", "oxlint"])
            cache.record(checks, dict(clippy="PASS", fmt="FAIL", install="PASS", oxlint="PASS"))
            new = commit("frontend/src/Panel.tsx", "export default 1")
            self.assertTrue(clean())
            self.assertEqual(Results(path, new, "tools").reusable(checks), {"clippy": old})
            self.assertFalse(Results(path, new, "changed").reusable(checks))
            Path("untracked").touch()
            self.assertFalse(clean())
            shared = commit("frontend/src/routes.ts", "export default 2")
            self.assertFalse(Results(path, shared, "tools").reusable(checks))
            commit("Makefile", "check:")
            self.assertFalse(Results(path, git("rev-parse", "HEAD"), "tools").reusable(checks))
            git("checkout", "-q", "--detach", old)
            cache.record(checks, dict(clippy="FAIL", fmt="FAIL", install="PASS", oxlint="PASS"))
            self.assertFalse(Results(path, new, "tools").reusable(checks))

    def test_an_interrupted_fresh_attempt_invalidates_the_previous_green(self):
        path = self.root / "results.json"
        checks = select(self.checks, ["clippy", "fmt"])
        sha = "a" * 40
        previous = Results(path, sha, "tools")
        previous.record(checks, dict(clippy="PASS", fmt="PASS"))
        run = Results(path, sha, "tools")
        run.begin(checks, {"fmt": sha})
        # Process stops before record() could run.
        self.assertEqual(Results(path, sha, "tools").entries, {"fmt": sha})

    def test_renaming_shared_input_to_frontend_still_runs_rust(self):
        with checkout(self.root):
            old = commit("common", "one")
            Path("frontend/src").mkdir(parents=True)
            git("mv", "common", "frontend/src/Panel.css")
            git("commit", "-qm", "move")
            cache = Results(self.root / "entry", git("rev-parse", "HEAD"), "tools")
            cache.entries["fmt"] = old
            self.assertFalse(cache.reusable(self.checks))

    def test_runner_reports_errors_and_allows_independent_work_to_finish(self):
        (self.root / "fail.py").write_text('raise SystemExit("fixture failed")')
        (self.root / "pass.py").write_text('print("OK")')
        output = io.StringIO()
        checks = [Check("bad", ("fail.py",)), Check("good", ("pass.py",), lane="ui"),
                  Check("dependent", ("pass.py",), needs=("bad",))]
        with redirect_stdout(output):
            result = Runner(self.root, self.root, self.queue, "work", "base").run(checks, {}, 2)
        self.assertEqual(result, {"bad": "FAIL", "good": "PASS", "dependent": "SKIP"})
        self.assertEqual(exit_code(result), 1)
        self.assertEqual(exit_code({"fmt": "PASS", "other": "SKIP", "test": "REUSED"}), 0)
        self.assertIn("fixture failed", output.getvalue())
        self.assertIn("requires bad", output.getvalue())

    def test_worktrees_have_distinct_build_and_test_paths(self):
        with checkout(self.root):
            commit("tracked", "a")
            other = self.root / "other"
            git("worktree", "add", "-q", "--detach", str(other))
            with locked(self.root / "active"), locked(other / "active"):
                with self.assertRaises(RuntimeError):
                    with locked(self.root / "active"):
                        self.fail("overlapping invocations on the same checkout")
                with patch.dict(os.environ, {"CARGO_TARGET_DIR": "shared", "KRONN_DATA_DIR": "live"}):
                    first = environment(self.root, self.root, "clippy")
                    second = environment(other, other, "clippy")
                for name in ("CARGO_TARGET_DIR", "KRONN_DATA_DIR", "KRONN_HOST_HOME", "TMPDIR"):
                    self.assertNotEqual(first[name], second[name])

    @patch.dict(os.environ, {"KRONN_WORKER_MAX_CONCURRENT_BUILDS": "1"})
    def test_other_process_queues_then_enters_and_a_crash_releases_the_slot(self):
        program = (
            "from qualification.queue import Queue\n"
            "from pathlib import Path\n"
            "import sys, time\n"
            "with Queue(Path(sys.argv[1])).slot('second', 'release'):\n"
            "    time.sleep(60)\n"
        )
        def wait_for(state):
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                if any(row["branch"] == "second" and row["state"] == state
                       for row in self.queue.status()):
                    return
                time.sleep(0.03)
            self.fail(f"second process never {state}")
        self.assertEqual(capacity(), 1)
        with self.queue.slot("first", "clippy"):
            child = subprocess.Popen([sys.executable, "-c", program, str(self.queue.directory)],
                                     cwd=CI)
            self.addCleanup(child.wait)
            self.addCleanup(child.kill)
            wait_for("waiting")
            holder = next(r for r in self.queue.status() if r["state"] == "running")
            self.assertIn(f"first clippy (PID {os.getpid()}, since ", describe(holder))
        wait_for("running")
        child.kill()
        child.wait(timeout=10)
        self.assertEqual(self.queue.status(), [])


if __name__ == "__main__":
    unittest.main()
