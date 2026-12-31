"""The library tools of the bridge, against a real HTTP server (KT-2078, KT-2728)."""

import contextlib
import http.server
import importlib.util
import json
import os
import pathlib
import sys
import tempfile
import threading
import unittest
from unittest import mock

BRIDGE = pathlib.Path(__file__).with_name("disc-introspection-mcp.py")
PICTURE = b"\x89PNG\r\n\x1a\n" + bytes(range(256)) * 9000


def _load(url):
    environment = {k: v for k, v in os.environ.items() if not k.startswith("KRONN_")}
    environment["KRONN_BACKEND_URL"] = url
    spec = importlib.util.spec_from_file_location("bridge_assets", BRIDGE)
    module = importlib.util.module_from_spec(spec)
    with mock.patch.dict(os.environ, environment, clear=True):
        spec.loader.exec_module(module)
    module._backend_url = lambda: url
    return module


class _Kronn(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def _answer(self, status, body, kind="application/json", extra=()):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        for name, value in extra:
            self.send_header(name, value)
        self.end_headers()
        with contextlib.suppress(ConnectionError):  # A refused export hangs up.
            self.wfile.write(body)

    def do_GET(self):
        self.server.rooms.append(self.headers.get("X-Kronn-Discussion"))
        self.server.seen.append(("GET", self.path, None))
        asset = {"id": "a1", "name": self.server.name, "media_type": self.server.media_type}
        self._answer(200, json.dumps({"success": True, "data": asset}).encode())

    def do_POST(self):
        self.server.rooms.append(self.headers.get("X-Kronn-Discussion"))
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.server.seen.append(("POST", self.path, body))
        if self.server.refuses and self.path.endswith("/export"):
            answer = {"success": False, "error": "this launch may not write files in the project"}
            return self._answer(403, json.dumps(answer).encode())
        if self.path.endswith("/export"):
            sides = (("x-kronn-width", "512"), ("x-kronn-height", "256"), ("x-kronn-quality", "80"))
            return self._answer(200, PICTURE, "image/webp", sides)
        return self._answer(200, json.dumps({"success": True, "data": {"already_there": False}}).encode())


class AssetToolsTest(unittest.TestCase):
    def setUp(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _Kronn)
        self.server.seen, self.server.rooms, self.server.refuses = [], [], False
        self.server.name, self.server.media_type = "Mur de pierre.png", "image/png"
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.mod = _load(f"http://127.0.0.1:{self.server.server_address[1]}")
        # A client that joined no discussion, unless a test says otherwise.
        self.mod._attempt_resume = self.mod._read_binding = lambda: None
        self.mod._workspace_identity = mock.Mock(side_effect=RuntimeError("no identity"))
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.outside = pathlib.Path(folder.name).resolve()
        self.project = self.outside / "project"
        self.project.mkdir()
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.project)

    def export(self, path, **more):
        return self.mod.call_asset_export({"asset_id": "a1", "path": path, **more})

    def files(self):
        return sorted(
            str(p.relative_to(self.outside)) for p in self.outside.rglob("*") if not p.is_dir()
        )

    def test_a_file_is_written_converted_where_asked(self):
        done = self.export("public/textures/wall.webp", width=512, quality=80)
        written = self.project / "public/textures/wall.webp"
        self.assertEqual((done["path"], done["folder"]), ("public/textures/wall.webp", str(self.project)))
        self.assertEqual((done["width"], done["height"], done["quality"]), (512, 256, 80))
        self.assertEqual(done["size"], len(PICTURE))
        self.assertEqual(written.read_bytes(), PICTURE)
        self.assertFalse(os.access(written, os.X_OK))
        asked, told = (json.loads(body) for _, _, body in self.server.seen[-2:])
        self.assertEqual(told, done)
        self.assertEqual(asked, {"width": 512, "quality": 80, "format": "webp"})
        self.assertEqual(self.files(), ["project/public/textures/wall.webp"])

    def test_a_folder_gets_the_asset_s_own_name_and_type(self):
        done = self.export("textures/")
        self.assertEqual(pathlib.Path(done["path"]).name, "Mur-de-pierre.png")
        self.assertEqual(json.loads(self.server.seen[-2][2]), {})

    def test_a_written_file_is_never_reported_as_failed(self):
        real = self.mod._http

        def deaf(method, path, *rest, **more):
            if path.endswith("/exported"):
                raise RuntimeError("Kronn is restarting")
            return real(method, path, *rest, **more)

        with mock.patch.object(self.mod, "_http", deaf):
            done = self.export("wall.png")
        self.assertIn("the file is written", done["history"])
        self.assertEqual((self.project / "wall.png").read_bytes(), PICTURE)

    def test_an_existing_file_is_kept_unless_its_replacement_is_asked(self):
        kept = self.project / "wall.png"
        kept.write_bytes(b"mine")
        with self.assertRaisesRegex(RuntimeError, "exists and was kept.*overwrite"):
            self.export("wall.png")
        self.assertEqual(kept.read_bytes(), b"mine")
        self.assertFalse(any(path.endswith("/export") for _, path, _ in self.server.seen))
        self.export("wall.png", overwrite=True)
        self.assertEqual(kept.read_bytes(), PICTURE)

    def test_a_file_that_appears_meanwhile_is_kept_too(self):
        real = self.mod._open_folder

        def late(*args, **kwargs):
            (self.project / "wall.png").write_bytes(b"late")
            return real(*args, **kwargs)

        with mock.patch.object(self.mod, "_open_folder", late):
            with self.assertRaisesRegex(RuntimeError, "exists and was kept"):
                self.export("wall.png")
        self.assertEqual((self.project / "wall.png").read_bytes(), b"late")
        self.assertEqual(self.files(), ["project/wall.png"])

    def test_nothing_is_written_outside_nor_in_hidden_places(self):
        for path in ("../out.png", str(self.outside / "out.png"), "a/../../out.png", "", "/etc/x.png"):
            with self.assertRaises(RuntimeError, msg=path):
                self.export(path)
        for path in (".git/hooks/x.png", ".x.png", "a/.b/x.png"):
            with self.assertRaisesRegex(RuntimeError, "hidden"):
                self.export(path)
        self.assertEqual(self.files(), [])
        self.assertEqual(self.server.seen, [])

    @unittest.skipIf(sys.platform == "win32", "links need a privilege there")
    def test_a_link_is_not_followed(self):
        elsewhere = self.outside / "elsewhere"
        elsewhere.mkdir()
        (self.project / "linked").symlink_to(elsewhere)
        with self.assertRaisesRegex(RuntimeError, "is a link"):
            self.export("linked/wall.png")
        target = self.outside / "secret.txt"
        target.write_text("words")
        (self.project / "wall.png").symlink_to(target)
        with self.assertRaisesRegex(RuntimeError, "exists"):
            self.export("wall.png")
        self.export("wall.png", overwrite=True)
        self.assertEqual(target.read_text(), "words")
        self.assertFalse((self.project / "wall.png").is_symlink())
        (self.project / "note.txt").symlink_to(target)
        with self.assertRaises(RuntimeError):
            self.mod.call_asset_add({"path": "note.txt"})

    def test_the_extension_always_says_what_the_file_is(self):
        for path in ("wall.sh", "Makefile", "wall.glb"):
            with self.assertRaisesRegex(RuntimeError, "end `path` with .png"):
                self.export(path)
        self.server.media_type = "video/mp4"
        with self.assertRaisesRegex(RuntimeError, "end `path` with .mp4"):
            self.export("clip.webp")
        self.assertEqual(self.files(), [])

    def test_a_refusal_or_a_cut_answer_leaves_nothing(self):
        self.server.refuses = True
        with self.assertRaisesRegex(RuntimeError, "may not write files"):
            self.export("a/wall.png")
        self.assertFalse((self.project / "a").exists())
        self.server.refuses = False
        real = self.mod._write_new_file

        def cut(folder, name, source, overwrite, target):
            source.headers.replace_header("Content-Length", str(len(PICTURE) + 1))
            return real(folder, name, source, overwrite, target)

        with mock.patch.object(self.mod, "_write_new_file", cut):
            with self.assertRaisesRegex(RuntimeError, "incomplete"):
                self.export("wall.png")
        self.assertEqual(self.files(), [])

    def declares(self, answer):
        self.mod._workspace_identity = lambda *_: ("ClaudeCode", "session")
        real = self.mod._http

        def http(method, path, *rest, **more):
            if path.startswith("/api/disc/workspace?"):
                return answer
            return real(method, path, *rest, **more)

        self.mod._http = http

    def test_the_declared_worktree_is_the_only_working_folder(self):
        lane = self.outside / "lane"
        lane.mkdir()
        current = {"workspace_path": str(lane)}
        self.declares({"success": True, "data": {"current": current, "workspaces": []}})
        self.assertEqual(self.export("img/wall.png")["folder"], str(lane))
        self.export(str(lane / "img/two.png"))
        with self.assertRaisesRegex(RuntimeError, "outside your working folder"):
            self.export(str(self.project / "wall.png"))
        self.assertEqual(self.files(), ["lane/img/two.png", "lane/img/wall.png"])

    def test_a_declared_worktree_that_is_gone_is_never_replaced_by_another_folder(self):
        current = {"workspace_path": str(self.outside / "gone")}
        self.declares({"success": True, "data": {"current": current}})
        with self.assertRaisesRegex(RuntimeError, "is gone"):
            self.export("wall.png")
        self.declares({"success": False, "error": "database busy", "error_code": "internal"})
        with self.assertRaisesRegex(RuntimeError, "database busy"):
            self.export("wall.png")
        self.assertEqual(self.files(), [])
        # Another session's worktree in the same room is not this one's.
        others = [{"workspace_path": str(self.outside)}]
        self.declares({"success": True, "data": {"current": None, "workspaces": others}})
        self.assertEqual(self.export("wall.png")["folder"], str(self.project))
        # Joined to a discussion of another project: the same path may exist in both.
        self.declares({"success": True, "data": {"current": None, "folder_in_project": False}})
        with self.assertRaisesRegex(RuntimeError, "another repository.*discussion of its project.*disc_workspace_set"):
            self.export("three.png")
        # A guest names a graph of its own folder, and nothing else leaves it.
        node = {"1": {"class_type": "SaveGLB", "inputs": {}}}
        (self.project / "mesh.json").write_text(json.dumps(node), encoding="utf-8")
        (self.project / "package.json").write_text('{"name": "site"}', encoding="utf-8")
        self.mod.call_media_workflow_save({"name": "Mesh", "graph": "mesh.json"})
        self.assertEqual(json.loads(self.server.seen[-1][2]), {"name": "Mesh", "graph": node})
        sent = len(self.server.seen)
        for path in ("package.json", str(self.outside / "mesh.json"), ".env"):
            with self.assertRaises(RuntimeError, msg=path):
                self.mod.call_media_workflow_save({"name": "Mesh", "graph": path})
        self.assertEqual(len(self.server.seen), sent)
        for name in ("mesh.json", "package.json"):
            (self.project / name).unlink()
        self.declares({"success": False, "error": "no session", "error_code": "not_found"})
        self.assertEqual(self.export("two.png")["folder"], str(self.project))

    def test_of_two_exports_of_one_name_one_wins_and_the_file_is_whole(self):
        results = []

        def one():
            try:
                results.append(self.export("wall.png")["size"])
            except RuntimeError as error:
                results.append(str(error))

        for round_ in range(5):
            results.clear()
            threads = [threading.Thread(target=one) for _ in range(2)]
            [thread.start() for thread in threads]
            [thread.join() for thread in threads]
            self.assertEqual(results.count(len(PICTURE)), 1, results)
            self.assertEqual(sum("exists and was kept" in str(r) for r in results), 1, results)
            self.assertEqual((self.project / "wall.png").read_bytes(), PICTURE)
            self.assertEqual(self.files(), ["project/wall.png"], round_)
            (self.project / "wall.png").unlink()

    def test_a_client_started_from_home_has_no_working_folder(self):
        with mock.patch.dict(os.environ, {"HOME": str(self.project), "USERPROFILE": str(self.project)}):
            with self.assertRaisesRegex(RuntimeError, "outside your working folder"):
                self.export("wall.png")

    def test_a_file_is_sent_whole_with_its_name_and_tags(self):
        (self.project / "tile.png").write_bytes(PICTURE)
        self.mod.call_asset_add({"path": "tile.png", "name": 'a "wall".png', "tags": ["stone", "wet"]})
        method, path, body = self.server.seen[-1]
        self.assertEqual((method, path), ("POST", "/api/assets"))
        self.assertIn(PICTURE, body)
        self.assertIn(b'filename="a wall.png"', body)
        self.assertIn(b"stone,wet", body)
        self.mod.call_asset_add({"context_file_id": "f1"})
        self.assertEqual(self.server.seen[-1][1], "/api/assets/from-file")
        # The name the server reads it under.
        self.assertEqual(json.loads(self.server.seen[-1][2]), {"context_file_id": "f1", "tags": []})
        for wrong in ({}, {"path": "a", "context_file_id": "b"}, {"path": "../x.png"}, {"path": ".env"}, {"path": "."}):
            with self.assertRaises(RuntimeError, msg=wrong):
                self.mod.call_asset_add(wrong)

    def test_after_a_reload_the_first_call_already_knows_its_discussion(self):
        (self.project / "tile.png").write_bytes(PICTURE)
        calls = {
            "find": lambda: self.mod.call_asset_find({}),
            "add": lambda: self.mod.call_asset_add({"path": "tile.png"}),
            "export": lambda: self.export("wall.png"),
        }

        def resumed():
            self.mod._CURRENT_DISC_ID = "room-1"
            return "room-1"

        for name, call in calls.items():
            self.mod._CURRENT_DISC_ID = None
            self.server.rooms.clear()
            with mock.patch.object(self.mod, "_attempt_resume", side_effect=resumed):
                call()
            self.assertEqual(set(self.server.rooms), {"room-1"}, name)

    def test_a_discussion_that_does_not_come_back_stops_the_addition(self):
        (self.project / "tile.png").write_bytes(PICTURE)
        self.mod._CURRENT_DISC_ID = None
        for asked in ({"path": "tile.png"}, {"context_file_id": "f1"}):
            with mock.patch.object(self.mod, "_read_binding", return_value={"disc_id": "room-1"}):
                with self.assertRaisesRegex(RuntimeError, "nothing was written.*disc_join"):
                    self.mod.call_asset_add(asked)
            self.assertEqual(self.server.seen, [])
        # One that never joined any adds to its own space.
        with mock.patch.object(self.mod, "_read_binding", return_value=None):
            self.mod.call_asset_add({"path": "tile.png"})
        self.assertEqual(len(self.server.seen), 1)

    def test_a_search_sends_only_what_was_asked(self):
        self.mod.call_asset_find({"q": "mur humide", "type": "image"})
        self.assertEqual(self.server.seen[-1][1], "/api/assets?q=mur+humide&type=image&limit=20")
        self.mod.call_asset_find({"asset_id": "a/1"})
        self.assertEqual(self.server.seen[-1][1], "/api/assets/a%2F1")


if __name__ == "__main__":
    unittest.main()
