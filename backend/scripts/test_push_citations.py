"""Exercise the installed hook with Git's actual ref-update input (KT-2590)."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
DOC = "docs/architecture/live-pages.md"
SOURCE = "frontend/src/lib/i18n/locales/en.ts"


class PushCitations(unittest.TestCase):
    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, text=True).strip()

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def commit(self):
        self.git("add", ".")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.com",
                 "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", "commit", "-qm", "test")
        return self.git("rev-parse", "HEAD")

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.git("init", "-q", "-b", "main")
        for name in ("scripts/git-hooks/pre-push", "scripts/ci/lint_private_identifiers.py",
                     "scripts/ci/push_citations.py"):
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / name, self.root / name)
        self.write(SOURCE, "'nav.pages': 'Pages',\n")
        self.write(DOC, f"[src: file: {SOURCE}:1#nav.pages]\n")
        self.base = self.commit()
        self.git("checkout", "-qb", "topic")
        self.write("README.md", "unrelated\n")
        self.good = self.commit()

    def push(self, *tips):
        lines = "".join(f"refs/heads/topic {tip} refs/heads/x{i} {self.base}\n"
                        for i, tip in enumerate(tips))
        return subprocess.run(["scripts/git-hooks/pre-push"], cwd=self.root,
                              input=lines, text=True, capture_output=True)

    def test_late_edit_repair_and_other_checkout(self):
        self.assertEqual(self.push(self.good).returncode, 0)
        self.write(SOURCE, "'new': 'New',\n'nav.pages': 'Pages',\n")
        stale = self.commit()
        self.write(DOC, f"[src: file: {SOURCE}:2#nav.pages]\n")
        fixed = self.commit()
        self.assertEqual(self.push(fixed).returncode, 0)
        self.git("checkout", "-q", "main")
        self.write(SOURCE, "uncommitted\n")
        result = self.push(self.good, stale)
        self.assertNotEqual(result.returncode, 0)
        for clue in (DOC, SOURCE, "nav.pages", "make docs-reanchor", stale[:10]):
            self.assertIn(clue, result.stderr)
        self.assertEqual(self.push(fixed).returncode, 0)
        self.assertEqual(self.git("status", "--porcelain"), "M " + SOURCE)

    def test_only_affected_anchors_and_no_deletion(self):
        self.write(DOC, f"[src: file: {SOURCE}:9#nav.pages]\n")
        self.base = self.commit()
        self.write("README.md", "other change\n")
        unrelated = self.commit()
        self.assertEqual(self.push(unrelated, "0" * 40).returncode, 0)
        self.write(DOC, f"[src: file: {SOURCE}:8#nav.pages]\n")
        self.assertNotEqual(self.push(self.commit()).returncode, 0)

    def test_preserves_private_host_refusal(self):
        self.write("server.txt", "http://db" + ".corp:8888\n")
        result = self.push(self.commit())
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("server.txt", result.stdout)

    def test_removed_source_and_example_fence(self):
        (self.root / SOURCE).unlink()
        self.assertNotEqual(self.push(self.commit()).returncode, 0)
        self.write(DOC, f"```md\n[src: file: {SOURCE}:1#nav.pages]\n```\n")
        self.assertEqual(self.push(self.commit()).returncode, 0)


if __name__ == "__main__":
    unittest.main()
