"""The saved ComfyUI workflows, through the bridge's tools (KT-2729)."""

import importlib.util
import json
import os
import pathlib
import tempfile
import unittest
from unittest import mock

BRIDGE = pathlib.Path(__file__).with_name("disc-introspection-mcp.py")
GRAPH = {"1": {"class_type": "SaveGLB", "inputs": {}}, "2": {"class_type": "Mesh", "inputs": {}}}


def _load():
    environment = {k: v for k, v in os.environ.items() if not k.startswith("KRONN_")}
    spec = importlib.util.spec_from_file_location("bridge_media_workflows", BRIDGE)
    module = importlib.util.module_from_spec(spec)
    with mock.patch.dict(os.environ, environment, clear=True):
        spec.loader.exec_module(module)
    return module


class MediaWorkflowToolsTest(unittest.TestCase):
    def setUp(self):
        self.mod = _load()
        self.sent, self.answers = [], {}

        def http(method, path, body=None, **_):
            self.sent.append((method, path, body))
            return {"success": True, "data": self.answers.get(path, {"job_id": "j1"})}

        self.mod._http = http
        self.mod._disc_id = lambda: "room-1"
        self.mod._attribute_launch = lambda body: None

    def test_a_saved_workflow_needs_neither_modality_nor_prompt(self):
        asked = {"model": "workflow:mesh", "inputs": {"picture": "f1"}, "outputs": ["light"]}
        self.mod.call_media_generate(asked)
        method, path, body = self.sent[-1]
        self.assertEqual((method, path), ("POST", "/api/media/generate"))
        key = body.pop("idempotency_key")
        self.assertEqual(body, {**asked, "discussion_id": "room-1"})
        self.mod.call_media_generate({**asked, "outputs": ["full"]})
        self.assertNotEqual(self.sent[-1][2]["idempotency_key"], key, "another request")
        self.mod.call_media_generate(asked)
        self.assertEqual(self.sent[-1][2]["idempotency_key"], key, "the same one, never twice")

    def test_a_model_still_needs_them(self):
        with self.assertRaisesRegex(RuntimeError, "modality"):
            self.mod.call_media_generate({"prompt": "a wall"})

    def test_one_workflow_comes_with_what_is_missing_and_without_its_graph(self):
        self.answers["/api/media/workflows/mesh"] = {
            "summary": {"id": "mesh"}, "approved": {"definition": {"graph": GRAPH}},
        }
        self.answers["/api/media/workflows/inspect"] = {
            "missing": [{"node": "1", "class_type": "SaveGLB"}], "graph": GRAPH,
        }
        read = self.mod.call_media_workflow_get({"id": "mesh"})
        self.assertEqual(read["approved"]["definition"]["graph"], "2 nodes; `full: true` shows them")
        self.assertEqual(read["check"]["missing"][0]["class_type"], "SaveGLB")
        whole = self.mod.call_media_workflow_get({"id": "mesh", "full": True})
        self.assertEqual(whole["approved"]["definition"]["graph"], GRAPH)

    def test_inputs_are_said_once_and_a_save_answers_with_what_it_wrote(self):
        version = {"definition": {"graph": GRAPH, "inputs": [{"name": "text"}]}}
        whole = {"summary": {"id": "mesh", "inputs": [{"name": "text"}], "outputs": []},
                 "approved": version, "draft": version, "digest": "d"}
        self.answers["/api/media/workflows/mesh"] = self.answers["/api/media/workflows"] = whole
        read = self.mod.call_media_workflow_get({"id": "mesh"})
        self.assertEqual(read["summary"], {"id": "mesh"})
        self.assertEqual(read["approved"]["definition"]["inputs"], [{"name": "text"}])
        written = self.mod.call_media_workflow_save({"id": "mesh", "needs": "16 GB"})
        self.assertEqual(sorted(written), ["digest", "draft", "summary"])
        # Only its notes changed: the approved version is all there is to show.
        self.answers["/api/media/workflows"] = {**whole, "draft": None}
        written = self.mod.call_media_workflow_save({"id": "mesh", "needs": "16 GB"})
        self.assertEqual(written["approved"]["definition"]["inputs"], [{"name": "text"}])

    def test_a_graph_is_read_from_its_file_and_from_nowhere_else(self):
        with tempfile.TemporaryDirectory() as folder, tempfile.TemporaryDirectory() as outside:
            root = pathlib.Path(folder).resolve()
            (root / "mesh.json").write_text(json.dumps(GRAPH), encoding="utf-8")
            (root / "broken.json").write_text("{", encoding="utf-8")
            (root / "other.json").write_text('{"token": {"value": "x"}}', encoding="utf-8")
            (root / "list.json").write_text("[]", encoding="utf-8")
            away = pathlib.Path(outside).resolve() / "away.json"
            away.write_text(json.dumps(GRAPH), encoding="utf-8")
            with mock.patch.object(self.mod, "_working_folder", return_value=str(root)) as asked:
                self.mod.call_media_workflow_save({"name": "Mesh", "graph": "mesh.json"})
                self.assertEqual(self.sent[-1][2], {"name": "Mesh", "graph": GRAPH})
                asked.assert_called_with("media_workflow_save", True)
                self.mod.call_media_workflow_get({"graph": "mesh.json"})
                self.assertEqual(self.sent[-1][2], {"graph": GRAPH})
                self.mod.call_media_workflow_get({"graph": json.dumps(GRAPH)})
                self.assertEqual(self.sent[-1][2], {"graph": GRAPH})
                sent = len(self.sent)
                for path, why in (("broken.json", "not JSON"), ("list.json", "API format"), ("other.json", "API format"),
                                  (str(away), "outside"), ("gone.json", "gone.json")):
                    with self.assertRaisesRegex(RuntimeError, why):
                        self.mod.call_media_workflow_save({"graph": path})
                self.assertEqual(len(self.sent), sent)

    def test_the_discussion_is_known_before_the_first_request(self):
        for call in (self.mod.call_media_workflow_get, self.mod.call_media_workflow_save):
            order = []
            sent = self.mod._http
            with mock.patch.object(self.mod, "_disc_id", side_effect=lambda: order.append("room")), \
                    mock.patch.object(self.mod, "_http",
                                      side_effect=lambda *a, **k: order.append("sent") or sent(*a, **k)):
                call({"id": "mesh"})
            self.assertEqual(order[0], "room")

    def test_a_discussion_that_does_not_come_back_saves_nothing(self):
        lost = mock.Mock(side_effect=RuntimeError("no disc bound"))
        with mock.patch.object(self.mod, "_disc_id", lost), \
                mock.patch.object(self.mod, "_read_binding", return_value={"disc_id": "room-1"}):
            with self.assertRaisesRegex(RuntimeError, "nothing was written"):
                self.mod.call_media_workflow_save({"name": "Mesh", "graph": GRAPH})
        self.assertEqual(self.sent, [])

    def test_the_list_and_a_graph_to_read_use_their_routes(self):
        self.answers["/api/media/workflows"] = [{"id": "mesh"}]
        self.assertEqual(self.mod.call_media_workflow_get({}), [{"id": "mesh"}])
        self.mod.call_media_workflow_get({"prompt_id": "p-1"})
        self.assertEqual(
            self.sent[-1], ("POST", "/api/media/workflows/inspect", {"prompt_id": "p-1"})
        )

    def test_a_save_sends_what_is_given_and_refuses_an_unknown_word(self):
        self.mod.call_media_workflow_save({"id": "mesh", "needs": "16 GB"})
        self.assertEqual(
            self.sent[-1], ("POST", "/api/media/workflows", {"id": "mesh", "needs": "16 GB"})
        )
        with self.assertRaises(RuntimeError):
            self.mod.call_media_workflow_save({"id": "mesh", "approve": True})


if __name__ == "__main__":
    unittest.main()
