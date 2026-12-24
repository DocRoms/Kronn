"""KT-2587. The fast typegen reminder covers all three diffs without Cargo."""
from pathlib import Path
import subprocess
import tempfile
import unittest


CHECK = Path(__file__).resolve().parents[2] / "scripts/check-diff.sh"
SOURCE = """// Outside
/// Why this shadow was omitted.
#[derive(ts_rs::TS)]
#[ts(export)]
pub struct MissingShadow {
    /// Displayed to the reviewer.
    pub reason: String,
}

pub struct Internal {
    pub hidden: String,
}
"""


class CheckDiffTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.file = self.root / "source file.rs"
        self.git("init", "-q")
        self.save(SOURCE)
        self.commit()

    def git(self, *args):
        subprocess.run(["git", "-c", "user.name=Tester", "-c", "user.email=t@example.org",
                        "-c", "commit.gpgsign=false", "-c", "core.hooksPath=empty-hooks",
                        *args], cwd=self.root, check=True, capture_output=True)

    def save(self, text):
        self.file.write_text(text, encoding="utf-8")

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "fixture")

    def check(self, base="HEAD", status=0, script=CHECK):
        result = subprocess.run(["bash", str(script), base], cwd=self.root,
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, status, result.stderr)
        return result.stderr

    def test_committed_field_doc(self):
        self.save(SOURCE.replace("reviewer", "author"))
        self.commit()
        message = self.check("HEAD~1")
        self.assertIn("make typegen", message)
        self.assertIn("MissingShadow", message)

    def test_index_even_when_worktree_reverts_the_field(self):
        self.save(SOURCE.replace("reason: String", "reason: u32"))
        self.git("add", ".")
        self.assertIn("make typegen", self.check())
        self.save(SOURCE)
        self.assertEqual(self.check().count("make typegen"), 1)

    def test_unstaged_rename_outer_doc_and_removals(self):
        for edit in [SOURCE.replace("MissingShadow", "Omitted"),
                     SOURCE.replace("Why", "How"),
                     SOURCE.replace("#[ts(export)]", ""), ""]:
            with self.subTest(edit=edit):
                self.save(edit)
                self.assertIn("make typegen", self.check())
        self.file.unlink()
        self.assertIn("make typegen", self.check())

    def test_unrelated_edits_do_not_warn(self):
        self.save(SOURCE.replace("Outside", "Elsewhere").replace("hidden", "private"))
        self.assertNotIn("make typegen", self.check())

    def test_whitespace_error_still_fails(self):
        self.save(SOURCE.replace("reviewer.", "author. "))
        self.assertIn("make typegen", self.check(status=1))

    def test_unavailable_advisory_preserves_both_diff_exit_codes(self):
        # A standalone script with no Python helper next to it.
        script = self.root / "check-diff.sh"
        script.write_bytes(CHECK.read_bytes())
        self.assertIn("export check skipped", self.check(script=script))
        self.save(SOURCE.replace("reviewer.", "author. "))
        self.assertIn("export check skipped", self.check(status=1, script=script))
