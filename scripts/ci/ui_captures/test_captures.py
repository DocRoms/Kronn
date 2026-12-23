"""Offline contracts for the two workflow contexts and the data between them."""

import io
import os
import struct
import unittest
import zipfile
import zlib
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError

import github_api
import plan
import png
import publish

UI = ["frontend/src/components/AuditTimeline.tsx"]
BODY = """```ui-captures
- route: /projects/demo#audit   state: docs-edited-outside-kronn   name: Step 4 banner
  mobile: true
```"""
RUN = {
    "event": "pull_request", "conclusion": "success", "path": ".github/workflows/ui-captures.yml",
    "head_repository": {"id": 78, "full_name": "contributor/demo"},
    "repository": {"full_name": "team/demo"}, "head_sha": "a" * 40,
    "head_branch": "a/branch", "pull_requests": [], "run_attempt": 2, "id": 77,
}


def sample(device="desktop"):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    w, h = png.DIMENSIONS[device]
    header = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    pixels = zlib.compress(bytes((3 * w + 1) * h))
    return (png.SIGNATURE + chunk(b"IHDR", header) + chunk(b"tEXt", b"optional")
            + chunk(b"IDAT", pixels) + chunk(b"IEND", b""))


def archive(items):
    raw = io.BytesIO()
    with zipfile.ZipFile(raw, "w") as bundle:
        for name, data in items:
            bundle.writestr(name, data)
    return raw.getvalue()


class PlanTest(unittest.TestCase):
    def test_scoped_pr_and_inference(self):
        for path in ["backend/src/main.rs", "frontend/e2e/a.ts", "frontend/src/types/generated.ts",
                     "frontend/src/components/Project.test.tsx"]:
            self.assertIsNone(plan.plan(BODY, [path]))
        empty = "<!--\n" + BODY + "\n-->"
        result = plan.plan(empty, UI + ["frontend/src/pages/SettingsPage.tsx"])
        self.assertTrue(result["inferred"])
        self.assertEqual({v["route"] for v in result["views"]}, {"/projects", "/config"})
        self.assertIsNone(plan.plan("N/A — no UI change", UI))
        self.assertIsNone(plan.plan("Manual captures", UI))
        self.assertIsNone(plan.plan("  **N/A — no UI change**\r\n", UI))
        self.assertTrue(plan.plan("<!--\nN/A — no UI change\n-->", UI)["inferred"])

    def test_body_and_mobile(self):
        result = plan.plan(BODY.replace("\n", "\r\n"), UI)
        self.assertFalse(result["inferred"])
        self.assertEqual(result["views"][0]["name"], "Step 4 banner")
        self.assertEqual([v["device"] for v in result["views"]], ["desktop", "mobile"])
        self.assertEqual(len(dict(plan.images(result))), 8)

    def test_invalid_declarations(self):
        for body in [BODY + "\n" + BODY, BODY[:-3], BODY.replace("/projects", "//example.com"),
                     BODY.replace("Step 4 banner", "[click](link)"), BODY.replace("true", "perhaps"),
                     "```ui-captures\n" + "- route: /projects\n" * 9 + "```"]:
            with self.subTest(body=body), self.assertRaises(ValueError):
                plan.plan(body, UI)


class DownloadTest(unittest.TestCase):
    @patch.dict(os.environ, GITHUB_REPOSITORY="team/demo", GH_TOKEN="test-only")
    @patch("github_api.urlopen")
    def test_artifact_redirect_uses_no_workflow_credentials(self, download):
        api = github_api.GitHub()
        url = "https://example.com/archive"
        redirect = HTTPError("https://api.github.com/", 302, "found", {"Location": url}, io.BytesIO())
        listing = {"artifacts": [{"id": 8, "name": "expected", "expired": False, "size_in_bytes": 4}]}
        download.return_value.__enter__.return_value = io.BytesIO(b"demo")
        with patch.object(api, "request", side_effect=[listing, redirect]) as request:
            self.assertEqual(api.artifact(77, "expected", 4), b"demo")
            request.assert_called_with("/actions/artifacts/8/zip")
        download.assert_called_once_with(url, timeout=45)

    def test_pr_template_keeps_its_example_in_a_comment(self):
        template = Path(__file__).resolve().parents[3] / ".github/pull_request_template.md"
        self.assertTrue(plan.plan(template.read_text(), UI)["inferred"])


class ArchiveTest(unittest.TestCase):
    def setUp(self):
        self.plan = plan.plan("", UI)
        self.image = sample()
        self.files = [(key, self.image) for key, _ in plan.images(self.plan)]

    def test_repack_only_screenshot_chunks(self):
        clean = png.screenshots(archive(self.files), self.plan)
        self.assertEqual(len(clean), 4)
        self.assertNotIn(b"optional", next(iter(clean.values())))

    def test_reject_unexpected_members_and_images(self):
        first, rest = self.files[0][0], self.files[1:]
        for items in [rest, self.files + [("extra.png", b"")], [("../" + first, self.image)] + rest,
                      [(first, self.image + b"x")] + rest, [(first, sample("mobile"))] + rest,
                      [(first, b"wrong")] + rest, [(first, self.image[:-12])] + rest,
                      [(first, bytes(png.MAX_IMAGE + 1))] + rest]:
            with self.assertRaises(ValueError):
                png.screenshots(archive(items), self.plan)


class Repo:
    repo = "team/demo"

    def __init__(self):
        self.pr = {
            "number": 43, "body": "", "state": "open", "base": {"sha": "b" * 40},
            "head": {"repo": {"id": 78}, "sha": RUN["head_sha"], "ref": RUN["head_branch"]},
        }
        self.before = "d" * 40
        self.pulls = [self.pr]
        self.comments = []
        self.tree = None
        self.writes = []
        self.raced = False

    def pages(self, path):
        return self.pulls if path.startswith("/pulls?") else self.comments

    def paths(self, number):
        return UI

    def artifact(self, run_id, name, limit):
        assert run_id == RUN["id"]
        assert name == plan.artifact_name(self.pr, plan.for_pr(self, self.pr), 2)
        return b"mock"

    def request(self, path, method="GET", data=None):
        if method == "GET":
            if path == f"/compare/{self.pr['base']['sha']}...{self.pr['head']['sha']}?per_page=1":
                return {"merge_base_commit": {"sha": self.before}}
            return {
                "/pulls/43": self.pr,
                "/git/ref/heads/pr-screenshots": {"object": {"sha": "parent"}},
                "/git/commits/parent": {"tree": {"sha": "root"}},
                "/git/trees/root": {"tree": [{"path": "43", "type": "tree", "sha": "pr"}], "truncated": False},
                "/git/trees/pr": {"tree": [{"path": "ci", "type": "tree", "sha": self.tree}], "truncated": False},
            }[path]
        self.writes.append((path, data))
        if path == "/git/trees":
            if "base_tree" in data:
                assert data["tree"][0]["path"] == "43/ci"
                self.next_tree = data["tree"][0]["sha"]
                return {"sha": "root-next"}
            return {"sha": "images"}
        if path == "/git/refs/heads/pr-screenshots":
            assert not data["force"]
            if self.raced:
                self.raced = False
                raise HTTPError(path, 422, "another PR advanced", {}, io.BytesIO())
            self.tree = self.next_tree
        elif path == "/issues/43/comments":
            self.comments.append({**data, "id": 5, "user": {"login": "github-actions[bot]"}})
        elif path == "/issues/comments/5":
            if method == "DELETE":
                self.comments.pop()
            else:
                self.comments[-1].update(data)
        elif path not in ["/git/blobs", "/git/commits"]:
            raise AssertionError(path)
        return {"sha": "new-commit"}


class PublishTest(unittest.TestCase):
    def test_association_comes_from_github(self):
        api = Repo()
        self.assertEqual(publish.associated_pr(api, RUN)["number"], 43)
        for override in [{"head_sha": "bad"}, {"head_repository": None},
                         {"head_repository": {"id": 9, "full_name": "other/demo"}},
                         {"event": "push"}, {"conclusion": "failure"}, {"path": "another.yml"},
                         {"pull_requests": [{"number": 777}]}]:
            self.assertIsNone(publish.associated_pr(api, {**RUN, **override}))
        api.pulls *= 2
        self.assertIsNone(publish.associated_pr(api, RUN))

    @patch("publish.screenshots", return_value={"0-light-before.png": b"data"})
    def test_one_comment_even_after_a_push_and_a_branch_race(self, _):
        api = Repo()
        api.raced = True
        api.comments = [{"id": 3, "user": {"login": "other"}, "body": publish.MARKER}]
        publish.publish(api, RUN)
        self.assertEqual(api.tree, "images")
        self.assertIn("Inferred", api.comments[-1]["body"])
        self.assertIn("0-dark-after.png", api.comments[-1]["body"])
        api.pr["head"]["sha"] = "c" * 40
        publish.publish(api, {**RUN, "head_sha": "c" * 40})
        self.assertEqual(len(api.comments), 2)
        self.assertIn("cccccccccc", api.comments[-1]["body"])
        self.assertEqual(api.comments[0]["body"], publish.MARKER)
        publish.cleanup(api, 43)
        self.assertEqual(api.tree, "images")
        api.pr["state"] = "closed"
        publish.cleanup(api, 43)
        self.assertIsNone(api.tree)
        count = len(api.writes)
        publish.cleanup(api, 43)
        self.assertEqual(len(api.writes), count)

    @patch("publish.screenshots", return_value={"0-light-before.png": b"data"})
    def test_opt_out_removes_only_the_managed_comment_and_images(self, _):
        api = Repo()
        api.comments = [{"id": 3, "user": {"login": "other"}, "body": publish.MARKER}]
        publish.publish(api, RUN)
        api.pr["body"] = "**N/A — no UI change**"
        publish.publish(api, RUN)
        self.assertEqual([item["id"] for item in api.comments], [3])
        self.assertIsNone(api.tree)
        count = len(api.writes)
        publish.publish(api, RUN)
        self.assertEqual(len(api.writes), count)

    def test_sweep_visits_only_folders_of_managed_images(self):
        trees = {
            "root": [("12", "tree", "both"), ("13", "tree", "manual"), ("14", "blob", "file"),
                     ("site", "tree", "both"), ("43", "tree", "both")],
            "both": [("ci", "tree", "images"), ("own.png", "blob", "x")],
            "manual": [("own.png", "blob", "x")],
        }

        class Trees:
            def request(self, path):
                items = trees[path.removeprefix("/git/trees/")]
                return {"truncated": False,
                        "tree": [{"path": p, "type": k, "sha": s} for p, k, s in items]}

        for tree, visited in [("root", [12, 43]), (None, [])]:
            with patch("publish.snapshot", return_value=("tip", tree)), \
                    patch("publish.cleanup") as cleanup:
                publish.sweep(Trees())
            self.assertEqual([call.args[1] for call in cleanup.call_args_list], visited)

    def test_main_advancing_without_a_rebase_does_not_change_the_comparison(self):
        api = Repo()
        def advance(*_):
            api.pr["base"]["sha"] = "e" * 40
            return {"0-light-before.png": b"data"}
        with patch("publish.screenshots", side_effect=advance):
            publish.publish(api, RUN)
        self.assertIn("Before (`dddddddddd`)", api.comments[0]["body"])

    def test_changed_merge_base_or_missing_artifact_cannot_publish(self):
        api = Repo()
        with patch.object(api, "artifact", return_value=None):
            publish.publish(api, RUN)
        self.assertFalse(api.writes)
        def rebase(*_):
            api.before = "f" * 40
            return {"0-light-before.png": b"data"}
        with patch("publish.screenshots", side_effect=rebase):
            publish.publish(api, RUN)
        self.assertIsNone(api.tree)
        self.assertFalse(api.comments)

    @patch("publish.screenshots", return_value={"0-light-before.png": b"data"})
    def test_removing_last_ui_file_cleans_the_earlier_comparison(self, _):
        api = Repo()
        publish.publish(api, RUN)
        api.pr["head"]["sha"] = "e" * 40
        with patch.object(api, "paths", return_value=["backend/src/main.rs"]):
            publish.publish(api, {**RUN, "head_sha": "e" * 40})
        self.assertIsNone(api.tree)
        self.assertFalse(api.comments)

    def test_stale_plan_cannot_publish(self):
        for key, value in [("state", "closed"), ("body", BODY), ("body", "N/A — no UI change")]:
            api = Repo()
            def moved(*_):
                api.pr[key] = value
                return {"0-light-before.png": b"data"}
            with patch("publish.screenshots", side_effect=moved):
                publish.publish(api, RUN)
            self.assertIsNone(api.tree)
            self.assertFalse(api.comments)

    def test_workflow_boundaries(self):
        workflows = Path(__file__).resolve().parents[3] / ".github/workflows"
        capture = (workflows / "ui-captures.yml").read_text()
        writer = (workflows / "ui-captures-publish.yml").read_text()
        self.assertNotIn(": write", capture)
        # GitHub refuses to start such a run on a public repository.
        for text in (capture, writer):
            self.assertNotIn("  pull_request_target:", text)
        self.assertNotIn("secrets.", capture + writer)
        self.assertEqual(capture.count("persist-credentials: false"), 3)
        self.assertNotIn("paths:", capture)
        self.assertIn("ref: ${{ needs.plan.outputs.before }}", capture)
        self.assertIn("if: needs.plan.outputs.artifact", capture)
        self.assertIn("ref: ${{ github.event.repository.default_branch }}", writer)
        self.assertNotIn("pull_request.head.sha", writer)
        self.assertNotIn("download-artifact@", writer)


if __name__ == "__main__":
    unittest.main()
