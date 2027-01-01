"""Unit tests for the kronn-internal MCP bridge helpers.

Run from the repo root:
    python3 -m unittest backend.scripts.test_disc_introspection_mcp
or via the Makefile:
    make test-python

These tests exercise the three pieces of the 0.8.5 auto-inheritance
plumbing whose only validation before this file was live-by-eyeball:

  * `_current_disc_meta()` — cache behaviour, env-var handling, error
    paths (backend unreachable / missing KRONN_DISCUSSION_ID).
  * `_current_project_id()` — derives from the meta cache, no separate
    HTTP call.
  * `call_disc_create()` — auto-fills `project_id` + `source_agent`
    from the parent disc, does NOT touch `source_session_id` (the
    idempotency-collision guard documented at
    `disc-introspection-mcp.py:527`).

We mock at two boundaries:
  - `urllib.request.urlopen`  for `_current_disc_meta()`'s direct HTTP.
  - the module-level `_http`  for `call_disc_create()` — easier than
    threading a urlopen mock through both the meta lookup and the
    create POST, and `_http` already has its own integration coverage
    via the live-run smoke test the user runs by hand.

Stdlib `unittest` + `unittest.mock` only — zero extra dev deps,
matches the script's own "no third-party packages" discipline.
"""

import ast
import contextlib
import hashlib
import io
import importlib.util
import json
import os
import re
import select
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.parse
import urllib.request
from pathlib import Path
from unittest import mock

_SCRIPT = Path(__file__).resolve().parent / "disc-introspection-mcp.py"


# Every loaded module points here instead of `~/.config/kronn`, for the whole
# test process. Kept alive at module scope so it outlives each `_load_module()`.
_ISOLATED_BINDING_DIR = tempfile.TemporaryDirectory(prefix="kronn-test-bindings-")
_AMBIENT_URLOPEN = mock.Mock(
    side_effect=AssertionError("un-mocked urlopen — patch the transport in this test")
)


_REAL_OPENER_OPEN = urllib.request.OpenerDirector.open


def setUpModule():
    # The bridge has direct urlopen paths as well as its _http wrapper. Record
    # even swallowed errors so a passing suite cannot hide an ambient request.
    _AMBIENT_URLOPEN.reset_mock()
    guard = mock.patch("urllib.request.urlopen", _AMBIENT_URLOPEN)
    guard.start()
    unittest.addModuleCleanup(guard.stop)
    # A shell owned by a Kronn room agent exports KRONN_* (backend URL, bridge
    # token, discussion id, room-agent context). The bridge reads them when a
    # test loads it, so the suite would inherit that session's identity: start
    # every module load from an environment without them.
    # The append-specific opener bypasses urlopen. Guard that path too.
    append_guard = mock.patch("urllib.request.OpenerDirector.open", _AMBIENT_URLOPEN)
    append_guard.start()
    unittest.addModuleCleanup(append_guard.stop)
    ambient = {k: v for k, v in os.environ.items() if not k.startswith("KRONN_")}
    environment = mock.patch.dict(os.environ, ambient, clear=True)
    environment.start()
    unittest.addModuleCleanup(environment.stop)


def tearDownModule():
    unittest.TestCase().assertIs(urllib.request.urlopen, _AMBIENT_URLOPEN)
    _AMBIENT_URLOPEN.assert_not_called()


def _refuse_ambient_http(*args, **kwargs):
    """Stand-in for `_http` in a module nobody mocked.

    A test that reaches a real backend passes or fails on whatever happens to be
    running, which is not a test. Failing loudly here says which one forgot to
    mock, instead of leaving the suite quietly dependent on the machine.
    """
    raise AssertionError(
        f"un-mocked _http{args[:2]} — patch `_http` in this test, "
        "or the suite depends on an ambient backend"
    )


def _load_module(isolate=True, isolate_http=None, isolate_telemetry=True):
    """Load disc-introspection-mcp.py despite the kebab-case filename.

    Standard `import` can't handle the hyphens, so we use importlib's
    file-loader API. Re-loaded fresh in `setUp` so per-process caches
    (`_CURRENT_DISC_META_CACHE`) don't leak between tests.

    `isolate` (the default) redirects the binding directory into a temporary
    one and disarms un-mocked HTTP, so a test cannot touch the developer's real
    `~/.config/kronn` or a backend that happens to be up. Tests that exercise
    binding persistence for real override `_BINDING_DIR` themselves with their
    own directory — this default is a floor, not a ceiling.

    `isolate_http=False` keeps the real `_http`, for the handful of tests whose
    subject IS `_http` (they mock the transport underneath it instead). Kept a
    separate switch so keeping real HTTP never silently un-isolates the binding
    directory too.

    Wait tests do not collect real provider transcripts. Telemetry tests opt in
    to the real trigger and mock its thread/collector boundaries explicitly.
    """
    spec = importlib.util.spec_from_file_location("kronn_mcp", _SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    if isolate:
        module._BINDING_DIR = _ISOLATED_BINDING_DIR.name
    if isolate_http if isolate_http is not None else isolate:
        module._http = _refuse_ambient_http
    if isolate_telemetry:
        module._maybe_report_telemetry = mock.Mock()
    return module


class WriteNoticeTests(unittest.TestCase):
    """KT-1017: a write that leaves Exec lines to a human says so."""

    def setUp(self):
        self.mod = _load_module()

    def test_a_notice_reaches_the_agent_with_the_data(self):
        envelope = {"success": True, "data": {"id": "w"}, "notice": "approve plan"}
        self.assertEqual(
            self.mod._unwrap(envelope), {"id": "w", "kronn_notice": "approve plan"}
        )
        self.assertEqual(self.mod._unwrap({"success": True, "data": {"id": "w"}}), {"id": "w"})


class WorkflowReadinessTests(unittest.TestCase):
    """KT-1138: the backend's ready/blockers verdict reaches the agent intact."""

    READINESS = {
        "workflow_id": "wf1", "workflow_name": "WF1", "enabled": True, "ready": False,
        "blockers": [
            {"workflow_id": "wf2", "workflow_name": "WF2", "step": "release",
             "on_failure": True, "kind": "human_approval", "phase": "stdin",
             "reason": "unmodelled_program", "message": "m", "action": "a",
             "human_only": True},
        ],
        "human_approval_count": 1, "checked_workflow_ids": ["wf1", "wf2"],
        "summary": "NOT READY: 1 blocker(s)",
    }

    def setUp(self):
        self.mod = _load_module()
        self.mod._current_project_id = lambda: None

    def _envelope(self, data, **extra):
        return {"success": True, "data": data, **extra}

    def test_the_verdict_comes_first_and_the_notice_is_kept(self):
        out = self.mod._unwrap(self._envelope(
            {"id": "wf1"}, notice="approve release", readiness=self.READINESS))
        self.assertEqual(next(iter(out)), "kronn_readiness")
        self.assertEqual(out["kronn_readiness"], self.READINESS)
        self.assertEqual(out["kronn_notice"], "approve release")
        self.assertEqual(out["id"], "wf1")

    def test_create_update_and_get_surface_the_verdict(self):
        envelope = self._envelope({"id": "wf1", "enabled": False}, readiness=self.READINESS)
        self.mod._http = mock.Mock(return_value=envelope)
        drafted = self.mod.call_workflow_create_draft(
            {"name": "WF1", "trigger": {"type": "Manual"}, "steps": [{"name": "s"}]})
        updated = self.mod.call_workflow_update({"workflow_id": "wf1", "name": "WF1"})
        fetched = self.mod.call_workflow_get({"workflow_id": "wf1"})
        for out in (drafted, updated, fetched):
            self.assertFalse(out["kronn_readiness"]["ready"])
            self.assertTrue(out["kronn_readiness"]["blockers"][0]["human_only"])

    def test_workflow_validate_reads_the_backend_verdict_without_writing(self):
        self.mod._http = mock.Mock(return_value=self._envelope(self.READINESS))
        out = self.mod.call_workflow_validate({"workflow_id": "wf1"})
        self.mod._http.assert_called_once_with("GET", "/api/workflows/wf1/readiness")
        self.assertEqual(out, self.READINESS)
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_validate({})

    def test_workflow_list_keeps_every_counter_including_zero(self):
        summary = {
            "id": "wf1", "name": "WF1", "enabled": True, "step_count": 3,
            "misconfigured_step_count": 0, "unsafe_step_count": 4,
            "blocker_count": 30, "human_approval_count": 30, "last_run": None,
        }
        self.mod._http = mock.Mock(return_value=self._envelope([summary]))
        out = self.mod.call_workflow_list({})["workflows"][0]
        self.assertEqual(out["misconfigured_step_count"], 0)
        self.assertEqual(out["unsafe_step_count"], 4)
        self.assertEqual(out["blocker_count"], 30)
        self.assertEqual(out["human_approval_count"], 30)

    def test_workflow_list_reads_an_older_backend_without_inventing_zeros(self):
        legacy = {"id": "wf1", "name": "WF1", "enabled": True, "step_count": 3,
                  "misconfigured_step_count": 1}
        self.mod._http = mock.Mock(return_value=self._envelope([legacy]))
        out = self.mod.call_workflow_list({})["workflows"][0]
        self.assertEqual(out["misconfigured_step_count"], 1)
        for absent in ("unsafe_step_count", "blocker_count", "human_approval_count"):
            self.assertNotIn(absent, out)

    def test_workflow_list_is_paged_and_searched_without_hiding_what_is_left(self):
        rows = [{"id": f"wf{i}", "name": f"Report {i}", "project_name": "Site"} for i in range(40)]
        rows.append({"id": "zz", "name": "Deploy", "project_name": None})
        self.mod._http = mock.Mock(return_value=self._envelope(rows))
        first = self.mod.call_workflow_list({})
        self.assertEqual((first["total"], first["shown"], first["next_offset"]), (41, 30, 30))
        last = self.mod.call_workflow_list({"offset": 30})
        self.assertEqual(last["shown"], 11)
        self.assertNotIn("next_offset", last)
        for query in ("deploy", "ZZ"):
            found = self.mod.call_workflow_list({"query": query})
            self.assertEqual([w["id"] for w in found["workflows"]], ["zz"])
        self.assertEqual(self.mod.call_workflow_list({"query": "site"})["total"], 40)
        # A workflow without a project is not one of a project named "None".
        self.assertEqual(self.mod.call_workflow_list({"query": "none"})["total"], 0)
        for bad in ({"limit": "many"}, {"limit": 0}, {"limit": 1.9}, {"limit": 101}, {"offset": -1}):
            with self.assertRaisesRegex(RuntimeError, "1 to 100"):
                self.mod.call_workflow_list(bad)

    def test_no_tool_offers_an_approval(self):
        names = {tool["name"] for tool in self.mod.TOOLS}
        self.assertIn("workflow_validate", names)
        self.assertFalse([n for n in names if "approv" in n])
        validate = next(t for t in self.mod.TOOLS if t["name"] == "workflow_validate")
        self.assertIn("cannot approve", validate["description"])

    def test_the_manual_separates_save_enable_preflight_and_run(self):
        manual = self.mod.TOOL_MANUALS["workflow_create_draft"]
        for phrase in ("saved", "enabled", "kronn_readiness", "workflow_run_get",
                       "never approve", "human_only"):
            self.assertIn(phrase, manual)
        self.assertIn("authorization to run", manual)
        self.assertIn("configuration diagnosis", manual)
        self.assertNotIn("schedules only", manual)


class BridgeArgumentTests(unittest.TestCase):
    """KT-2008: refuse a typo before even joining a workflow room."""

    def setUp(self):
        self.mod = _load_module()
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        def patch(name, value=None):
            return stack.enter_context(mock.patch.object(self.mod, name, return_value=value))

        self.worker = patch("_spawned_task_worker_mode", False)
        patch("_declared_step_tools")
        patch("_require_fresh_bridge")
        patch("_stale_notice")
        patch("_room_peek_for_tool_result")
        self.join = patch("_ensure_workflow_step_membership")
        self.ack = patch("_ack_pending_read_cursors")
        self.http = patch("_http")
        patch("_agent_type_for_session", "Codex")

    def call(self, name, args):
        result = self.mod._handle({
            "jsonrpc": "2.0", "id": 73, "method": "tools/call",
            "params": {"name": name, "arguments": args},
        })
        return result["result"]

    def test_entire_visible_catalogue_rejects_unknown_keys_before_dispatch(self):
        for worker in [False, True]:
            self.worker.return_value = worker
            for tool in self.mod._visible_tools():
                name = tool["name"]
                with self.subTest(worker=worker, name=name):
                    handler = mock.Mock(return_value={})
                    with mock.patch.dict(self.mod.DISPATCH, {name: handler}):
                        result = self.call(name, {"_undeclared": True})
                    self.assertTrue(result.get("isError"), result)
                    self.assertIn("unknown argument(s) _undeclared", result["content"][0]["text"])
                    handler.assert_not_called()
        self.join.assert_not_called()
        self.ack.assert_not_called()
        self.http.assert_not_called()

    def test_discussion_typo_never_posts_and_hints_are_preserved(self):
        for name, args, hint in [
            ("disc_wait_for_peer", {"expects_reply": False}, "timeout_secs"),
            ("task_list", {"query": "needle"}, "search"),
            ("disc_meta", {"id": "elsewhere"}, "disc_load_other({disc_id})"),
            ("workflow_trigger", {"vars": {}}, "Manual-launch variables"),
            ("task_exec_launch", {"target_ref": "x"}, "tool_manual"),
        ]:
            with self.subTest(name=name):
                # Never actually enter a wait or talk to any server on failure.
                with mock.patch.dict(self.mod.DISPATCH, {name: mock.Mock(return_value={})}):
                    result = self.call(name, args)
                self.assertTrue(result.get("isError"), result)
                self.assertIn(hint, result["content"][0]["text"])
        with mock.patch.object(self.mod, "_post_room_message") as post:
            result = self.call("disc_append", {
                "discussion_id": "elsewhere", "content": "hello", "wait_for_reply": False,
            })
            self.assertTrue(result.get("isError"), result)
            self.assertIn("unknown argument(s) discussion_id", result["content"][0]["text"])
            self.assertIn("disc_id", result["content"][0]["text"])
            post.assert_not_called()
        self.join.assert_not_called()
        self.http.assert_not_called()

    def test_free_keys_below_a_declared_argument_reach_the_handler(self):
        args = {"workflow_id": "w", "variables": {"query": "free", "other": 5}}
        handler = mock.Mock(return_value={})
        with mock.patch.dict(self.mod.DISPATCH, {"workflow_trigger": handler}):
            self.assertFalse(self.call("workflow_trigger", args).get("isError"))
        handler.assert_called_once_with(args)

    def test_explicit_aliases_and_dedicated_refusals_still_work(self):
        for name, args in [
            ("bridge_info", None),
            ("disc_search", {"query": "text"}),
            ("media_generate", {"idempotency_key": "existing-job"}),
            ("workflow_get", {"id": "w"}),
            ("disk_usage", {"purge_orphans": True}),
            ("disc_workspace_history_lease", {"source_agent": "Codex"}),
        ]:
            with self.subTest(name=name):
                handler = mock.Mock(return_value={})
                with mock.patch.dict(self.mod.DISPATCH, {name: handler}):
                    self.assertFalse(self.call(name, args).get("isError"))
                handler.assert_called_once_with(args or {})
        refusal = self.call("workflow_resume_run", {"run_id": "r", "retry_uncertain_effect": True})
        self.assertIn("run_resume_human_confirmation_required", refusal["content"][0]["text"])
        conflict = self.call("workflow_cancel_run", {"id": "one", "workflow_id": "two", "run_id": "r"})
        self.assertIn("conflict", conflict["content"][0]["text"])
        self.http.assert_not_called()

    def test_null_is_not_a_conflicting_alias(self):
        for args in ({"page_id": None, "id": "page-123"}, {"page_id": "page-123", "id": None}):
            with self.subTest(args=args):
                self.mod._reject_unknown_args("page_get", args)
                self.assertEqual(self.mod._page_selector(args, "page_get"), "page-123")

    def test_no_argument_tool_explains_the_empty_schema(self):
        with self.assertRaisesRegex(RuntimeError, "takes no argument"):
            self.mod._reject_unknown_args("bridge_info", {"oops": True})

    def test_literal_handler_arguments_match_the_catalogue_or_explicit_compatibility_keys(self):
        # Follow the top-level dict into helpers (e.g. _workspace_identity).
        # Nested objects and dynamically constructed keys are outside this check.
        tree = ast.parse(_SCRIPT.read_text(encoding="utf-8"))
        functions = {n.name: n for n in tree.body if isinstance(n, ast.FunctionDef)}

        def keys(fn, param, seen):
            def same(node):
                return isinstance(node, ast.Name) and node.id == param

            if (fn.name, param) in seen:
                return
            seen.add((fn.name, param))
            for node in ast.walk(fn):
                if isinstance(node, ast.Call):
                    func = node.func
                    if (isinstance(func, ast.Attribute) and same(func.value)
                            and func.attr in {"get", "pop"} and node.args
                            and isinstance(node.args[0], ast.Constant)):
                        yield node.args[0].value
                    if isinstance(func, ast.Name) and func.id in functions:
                        helper = functions[func.id]
                        for arg, target in zip(node.args, helper.args.args):
                            if same(arg):
                                yield from keys(helper, target.arg, seen)
                elif isinstance(node, ast.Subscript) and same(node.value) and isinstance(node.slice, ast.Constant):
                    yield node.slice.value
                elif (isinstance(node, ast.Compare) and isinstance(node.left, ast.Constant)
                      and any(same(other) for other in node.comparators)):
                    yield node.left.value

        for tool in self.mod.TOOLS:
            name = tool["name"]
            handler = functions[self.mod.DISPATCH[name].__name__]
            actual = set(keys(handler, handler.args.args[0].arg, set()))
            schema = tool["inputSchema"].get("properties", {})
            self.assertEqual(actual - schema.keys(), self.mod._HANDLED_ARGUMENTS.get(name, set()), name)

    def test_receipt_names_the_room_that_received_the_append(self):
        for supplied in [{}, {"disc_id": "chosen"}]:
            with mock.patch.object(self.mod, "_disc_id", return_value="bound"), \
                 mock.patch.object(self.mod, "_post_room_message", return_value={"appended": 1}) as post:
                receipt = self.call("disc_append", {
                    **supplied, "messages": [{"source_msg_id": "s", "role": "User", "content": "ok"}],
                })
                expected = supplied.get("disc_id", "bound")
                self.assertEqual(post.call_args.args[0]["disc_id"], expected)
                self.assertEqual(json.loads(receipt["content"][0]["text"])["disc_id"], expected)


class DeclaredStepToolsTests(unittest.TestCase):
    """KT-908: a workflow step's `--step-tools=` list is the whole surface."""

    def setUp(self):
        self.mod = _load_module()

    def _handle(self, request, argv):
        with mock.patch.object(self.mod.sys, "argv", argv), \
             mock.patch.object(self.mod, "_spawned_task_worker_mode", return_value=False):
            return self.mod._handle(request)

    def test_declared_tools_are_listed_alone_and_others_refused(self):
        argv = ["bridge", "--step-tools=task_get,plan_get"]
        listed = self._handle({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, argv)
        names = sorted(tool["name"] for tool in listed["result"]["tools"])
        self.assertEqual(names, ["plan_get", "task_get"])
        for tool in listed["result"]["tools"]:
            self.assertIn("inputSchema", tool)
        with mock.patch.object(self.mod, "_http") as http:
            refused = self._handle({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "disc_append", "arguments": {}},
            }, argv)
        http.assert_not_called()
        self.assertEqual(refused["error"]["code"], -32601)
        self.assertIn("not declared", refused["error"]["message"])

    def test_declared_tools_drop_the_catalogue_instructions(self):
        initialize = {"jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {}}
        declared = self._handle(initialize, ["bridge", "--step-tools=task_get"])
        self.assertNotIn("instructions", declared["result"])
        empty = self._handle(initialize, ["bridge", "--step-tools="])
        self.assertNotIn("instructions", empty["result"])
        listed = self._handle(
            {"jsonrpc": "2.0", "id": 4, "method": "tools/list"}, ["bridge", "--step-tools="]
        )
        self.assertEqual(listed["result"]["tools"], [])

    def test_an_undeclared_bridge_keeps_its_full_surface(self):
        listed = self._handle({"jsonrpc": "2.0", "id": 5, "method": "tools/list"}, ["bridge"])
        self.assertEqual(len(listed["result"]["tools"]), len(self.mod.TOOLS))
        with mock.patch.object(self.mod, "_onboarding_done_for", return_value=True):
            initialize = self._handle(
                {"jsonrpc": "2.0", "id": 6, "method": "initialize", "params": {}}, ["bridge"]
            )
        self.assertIn("instructions", initialize["result"])


class BridgeHarnessIsolationTests(unittest.TestCase):
    def test_default_loader_isolates_bindings_http_and_telemetry(self):
        module = _load_module()
        self.assertEqual(module._BINDING_DIR, _ISOLATED_BINDING_DIR.name)
        with self.assertRaisesRegex(AssertionError, "un-mocked _http"):
            module._http("GET", "/api/disc/workspace")
        with mock.patch.object(module.threading, "Thread") as thread:
            module._maybe_report_telemetry()
        thread.assert_not_called()
        self.assertIsInstance(module._maybe_report_telemetry, mock.Mock)

    def test_subject_opt_ins_keep_binding_isolation(self):
        module = _load_module(isolate_http=False, isolate_telemetry=False)
        self.assertEqual(module._BINDING_DIR, _ISOLATED_BINDING_DIR.name)
        self.assertIsNot(module._http, _refuse_ambient_http)
        self.assertNotIsInstance(module._maybe_report_telemetry, mock.Mock)


class DiscussionQuestionReadTests(unittest.TestCase):
    def setUp(self):
        self.mod = _load_module()

    def test_manual_has_a_valid_numeric_version_example_and_readback_contract(self):
        reader = next(tool for tool in self.mod.TOOLS if tool["name"] == "disc_question_list")
        self.assertIn('numeric version 1, not string "1"', reader["description"])
        self.assertIn("read back its exact key", reader["description"])
        manual = self.mod.TOOL_MANUALS["disc_question_list"]
        example = json.loads(manual.split("Example: `", 1)[1].split("`", 1)[0])
        self.assertIs(type(example["version"]), int)
        self.assertEqual(example["version"], 1)
        self.assertTrue(example["key"])
        self.assertTrue(example["question"])
        for contract in [
            "JSON number 1", 'the string "1" is INVALID', "After disc_append",
            "read back this exact key", "NOT a pending or answered decision",
            "republish with the same key", "neither a recorded card nor human consent",
        ]:
            self.assertIn(contract, manual)

    def test_pending_is_bounded_and_key_recovers_an_answer_without_writing(self):
        rows = [{"key": f"q-{i}", "state": "pending"} for i in range(55)]
        rows.append({"key": "resolved", "state": "answered", "answer": {"text": "Human choice"}})
        with mock.patch.object(self.mod, "_disc_id", return_value="room"), mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": {"questions": rows, "pending_count": 55}}
        ) as http:
            pending = self.mod.call_disc_question_list({})
            self.assertEqual(len(pending["questions"]), 50)
            self.assertEqual(pending["matching_count"], 55)
            self.assertTrue(pending["truncated"])
            answered = self.mod.call_disc_question_list({"key": "resolved"})
            self.assertEqual(answered["questions"], [{**rows[-1], "link": "/discussions/room?question=resolved"}])
            self.assertFalse(answered["truncated"])
            self.assertEqual(self.mod.call_disc_question_list({"key": "absent"})["questions"], [])
            self.assertTrue(all(call == mock.call("GET", "/api/discussions/room/questions") for call in http.call_args_list))

    def test_a_key_read_returns_its_latest_round_with_the_earlier_ones_as_history(self):
        # KT-2085 — rows come oldest first; each round of a key is its own card.
        rows = [
            {"id": "q1", "key": "scope", "state": "answered", "answer": {"text": "Which cost?"}},
            {"id": "other", "key": "other", "state": "pending"},
            {"id": "q2", "key": "scope", "state": "declined"},
            {"id": "q3", "key": "scope", "state": "pending"},
        ]
        with mock.patch.object(self.mod, "_disc_id", return_value="room"), mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": {"questions": rows, "pending_count": 2}}
        ):
            read = self.mod.call_disc_question_list({"key": "scope"})
            # KT-2151 — the address leads to the live card, so an earlier round has none.
            self.assertEqual(read["questions"], [{**rows[3], "link": "/discussions/room?question=scope"}])
            self.assertEqual(read["previous_rounds"], [rows[0], rows[2]])
            self.assertEqual(read["matching_count"], 1)
            self.assertFalse(read["truncated"])
            pending = self.mod.call_disc_question_list({})
            self.assertEqual([q["link"] for q in pending["questions"]],
                             ["/discussions/room?question=other", "/discussions/room?question=scope"])
            self.assertNotIn("previous_rounds", pending)
        manual = self.mod.TOOL_MANUALS["disc_question_list"]
        for contract in ["opens a new round", "previous_rounds", "still waiting for an answer is refused",
                         "answers, declines or cancels it", "never re-post a card already recorded",
                         "Kronn's ceiling, dispute, briefing and elevation cards are never posted again by "
                         "an agent, under any key, and `kronn-elevation-docker` keys are Kronn's only."]:
            self.assertIn(contract, manual)

    def test_a_refused_card_is_fixed_before_it_is_reposted(self):
        # KT-2085 — a refusal names its cause (a key still pending, a card Kronn owns).
        append = next(tool for tool in self.mod.TOOLS if tool["name"] == "disc_append")
        self.assertIn("fix what `invalid_cards` says, then repost", append["description"])

    def test_invalid_key_is_rejected_before_http(self):
        with mock.patch.object(self.mod, "_http") as http:
            for key in [False, 5, "", "x" * 101]:
                with self.assertRaises(RuntimeError):
                    self.mod.call_disc_question_list({"key": key})
            http.assert_not_called()

    def test_catalogue_manual_and_dispatch_expose_only_the_reader(self):
        names = {tool["name"] for tool in self.mod.TOOLS}
        self.assertIn("disc_question_list", names)
        self.assertIn("disc_question_list", self.mod.TOOL_MANUALS)
        self.assertNotIn("disc_question_answer", names)
        self.assertIn("kronn-question", self.mod.TOOL_MANUALS["disc_question_list"])
        self.assertIn("state=answered", self.mod.TOOL_MANUALS["disc_question_list"])
        self.assertIn("workflow Agent step", self.mod.TOOL_MANUALS["disc_question_list"])
        self.assertIn('resume `{"workflow_id"', self.mod.TOOL_MANUALS["disc_question_list"])

    def test_question_cancel_reads_back_cancelled_with_no_answer_and_no_cancel_tool(self):
        """KT-1955 — a key read relays a card refused without a message as the
        API returns it (cancelled, no answer), and no agent tool can close one."""
        cancelled = {"key": "settled", "state": "cancelled", "answer": None,
                     "cancellation": {"author_pseudo": "Romu", "cancelled_at": "2026-11-23T10:00:00Z"}}
        with mock.patch.object(self.mod, "_disc_id", return_value="room"), mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": {"questions": [cancelled], "pending_count": 0}}
        ):
            self.assertEqual(self.mod.call_disc_question_list({})["questions"], [])
            read = self.mod.call_disc_question_list({"key": "settled"})
        self.assertEqual(read["questions"], [{**cancelled, "link": "/discussions/room?question=settled"}])
        self.assertIsNone(read["questions"][0]["answer"])
        self.assertEqual(read["pending_count"], 0)
        manual = self.mod.TOOL_MANUALS["disc_question_list"]
        self.assertIn("state=cancelled means the human refused without a message", manual)
        self.assertIn("ask again only if the decision is still needed", manual)
        self.assertFalse(any("cancel" in tool["name"] and "question" in tool["name"]
                             for tool in self.mod.TOOLS))


class CurrentDiscMetaCacheTests(unittest.TestCase):
    """Behaviour of `_current_disc_meta()` and its cache."""

    def setUp(self):
        self.mod = _load_module()
        # Each test starts with the env we control and a fresh cache.
        self.env_patch = mock.patch.dict(
            os.environ,
            {
                "KRONN_DISCUSSION_ID": "disc-abc",
                "KRONN_BACKEND_URL": "http://127.0.0.1:3140",
            },
            clear=False,
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)

    def _fake_response(self, payload):
        """Build a context-manager that mimics `urlopen()`'s usage."""
        body = (b'{"success": true, "data": ' + payload.encode() + b'}')
        cm = mock.MagicMock()
        cm.__enter__.return_value.read.return_value = body
        cm.__exit__.return_value = False
        return cm

    def test_cache_miss_fetches_from_backend_and_returns_struct(self):
        """First call to `_current_disc_meta` hits HTTP and returns the
        triple `{id, project_id, agent}`."""
        payload = (
            '{"project_id": "proj-front-eu", "agent": "ClaudeCode", '
            '"message_count": 12}'
        )
        with mock.patch("urllib.request.urlopen", return_value=self._fake_response(payload)) as urlopen:
            meta = self.mod._current_disc_meta()
        self.assertIsNotNone(meta)
        self.assertEqual(meta["id"], "disc-abc")
        self.assertEqual(meta["project_id"], "proj-front-eu")
        self.assertEqual(meta["agent"], "ClaudeCode")
        urlopen.assert_called_once()

    def test_cache_hit_does_not_refetch(self):
        """Second call returns the cached value with zero HTTP traffic
        — guarantees the auto-inherit helpers don't multiply backend
        load per MCP tool invocation."""
        payload = '{"project_id": "proj-a", "agent": "ClaudeCode"}'
        with mock.patch("urllib.request.urlopen", return_value=self._fake_response(payload)) as urlopen:
            self.mod._current_disc_meta()
            self.mod._current_disc_meta()
            self.mod._current_disc_meta()
        self.assertEqual(urlopen.call_count, 1, "cache must short-circuit follow-up calls")

    def test_missing_kronn_discussion_id_returns_none_silently(self):
        """If the launcher didn't set `KRONN_DISCUSSION_ID`, the helper
        must NOT raise — it has to return `None` so callers fall back
        to pre-0.8.5 behaviour (no inheritance). The cache still gets
        marked `checked` to avoid repeat env probes."""
        with mock.patch.dict(os.environ, {}, clear=True), \
             mock.patch("urllib.request.urlopen") as urlopen:
            meta = self.mod._current_disc_meta()
        self.assertIsNone(meta)
        urlopen.assert_not_called()
        # Calling again should also be a no-op (cache marked checked).
        with mock.patch("urllib.request.urlopen") as urlopen2:
            self.mod._current_disc_meta()
        urlopen2.assert_not_called()

    def test_backend_unreachable_returns_none_and_logs_to_stderr(self):
        """If the backend is down (urlopen raises), the helper must
        swallow the error, return `None`, and surface a stderr line so
        the user can investigate. It must NOT crash the MCP server —
        every tool call would then 500 and the agent loop dies."""
        import urllib.error
        err = urllib.error.URLError("Connection refused")
        with mock.patch("urllib.request.urlopen", side_effect=err), \
             mock.patch("sys.stderr", new_callable=io.StringIO) as stderr:
            meta = self.mod._current_disc_meta()
        self.assertIsNone(meta)
        self.assertIn("failed to resolve current disc's meta", stderr.getvalue())

    def test_current_project_id_derives_from_meta(self):
        """`_current_project_id` is a thin accessor over the same
        cache — no separate HTTP."""
        payload = '{"project_id": "proj-xyz", "agent": "Codex"}'
        with mock.patch("urllib.request.urlopen", return_value=self._fake_response(payload)) as urlopen:
            pid = self.mod._current_project_id()
            # Second call must hit the cache, not the network.
            self.mod._current_project_id()
        self.assertEqual(pid, "proj-xyz")
        self.assertEqual(urlopen.call_count, 1)


class AgentMarkerTests(unittest.TestCase):
    """KT-1490 — every request the bridge sends says an agent wrote it, whatever
    bearer it carries. A host-launched CLI has no scoped token, so without the
    marker its Quick Exec reached the server as a human's."""

    def setUp(self):
        self.mod = _load_module(isolate_http=False)

    @staticmethod
    def _response():
        cm = mock.MagicMock()
        cm.__enter__.return_value.read.return_value = b'{"success": true, "data": {}}'
        cm.__enter__.return_value.__iter__.return_value = iter([b'{"success": true, "data": {}}'])
        cm.__exit__.return_value = False
        return cm

    def _sent(self, call, env):
        """The Request `call` hands to urlopen, under the environment `env`."""
        with mock.patch.dict(os.environ, env, clear=False), \
             mock.patch("urllib.request.urlopen", return_value=self._response()) as urlopen:
            try:
                call()
            except Exception:  # the fake body is not what every caller parses
                pass
        urlopen.assert_called()
        return urlopen.call_args[0][0]

    @staticmethod
    def _header(req, name):
        return {key.lower(): value for key, value in req.header_items()}.get(name.lower())

    def _environments(self):
        none = {"KRONN_BRIDGE_TOKEN": "", "KRONN_AUTH_TOKEN": ""}
        return {
            "host session, no credential": none,
            "host session, operator token": {**none, "KRONN_AUTH_TOKEN": "operator-secret"},
            "kronn-launched, bridge token": {**none, "KRONN_BRIDGE_TOKEN": "kbt_scoped"},
        }

    def test_every_write_call_carries_the_marker_whatever_the_bearer(self):
        for label, env in self._environments().items():
            for method in ("POST", "PUT", "PATCH", "DELETE"):
                with self.subTest(env=label, method=method):
                    req = self._sent(
                        lambda: self.mod._http(method, "/api/quick-execs", {"name": "x"}), env
                    )
                    self.assertEqual(req.get_method(), method)
                    self.assertEqual(self._header(req, "X-Kronn-Agent"), "1")

    def test_only_a_call_with_a_body_is_labelled_json(self):
        env = self._environments()["kronn-launched, bridge token"]
        for call, label in (
            (lambda: self.mod._http("DELETE", "/api/quick-prompts/qp-1"), None),
            (lambda: self.mod.call_page_delete_dataset({"page_id": "p", "name": "d"}), None),
            (lambda: self.mod._http("POST", "/api/quick-execs", {}), "application/json"),
        ):
            req = self._sent(call, env)
            self.assertEqual(self._header(req, "Content-Type"), label)
            self.assertEqual(req.data is None, label is None)

    def test_reads_raw_text_and_streams_carry_the_marker_too(self):
        env = self._environments()["host session, operator token"]
        for label, call in {
            "GET": lambda: self.mod._http("GET", "/api/quick-execs"),
            "text": lambda: self.mod._http_text("GET", "/api/conventions/agents-md-format-v1"),
            "sse": lambda: self.mod._audit_open_sse("/api/projects/p/full-audit", {}),
        }.items():
            with self.subTest(call=label):
                self.assertEqual(self._header(self._sent(call, env), "X-Kronn-Agent"), "1")

    def test_the_marker_does_not_change_the_bearer(self):
        envs = self._environments()
        anonymous = self._sent(
            lambda: self.mod._http("POST", "/api/quick-execs", {}), envs["host session, no credential"]
        )
        self.assertIsNone(self._header(anonymous, "Authorization"))
        operator = self._sent(
            lambda: self.mod._http("POST", "/api/quick-execs", {}),
            envs["host session, operator token"],
        )
        self.assertEqual(self._header(operator, "Authorization"), "Bearer operator-secret")
        scoped = self._sent(
            lambda: self.mod._http("POST", "/api/quick-execs", {}),
            envs["kronn-launched, bridge token"],
        )
        self.assertEqual(self._header(scoped, "Authorization"), "Bearer kbt_scoped")

    def test_qe_create_draft_from_a_host_session_is_marked_and_names_its_room(self):
        """The reported case: `fastly purge --key {{surrogate_key}}` saved from a
        CLI the user launched, joined to a room, holding an operator token only."""
        env = {
            "KRONN_BRIDGE_TOKEN": "",
            "KRONN_AUTH_TOKEN": "operator-secret",
            "KRONN_DISCUSSION_ID": "room-host",
        }
        sent = []

        def urlopen(req, timeout=None):
            sent.append(req)
            return self._response()

        with mock.patch.dict(os.environ, env, clear=False), \
             mock.patch("urllib.request.urlopen", side_effect=urlopen):
            self.mod._CURRENT_DISC_ID = "room-host"
            self.mod.call_qe_create_draft({
                "name": "Purge Fastly",
                "command": "fastly",
                "args": ["purge", "--key", "{{surrogate_key}}"],
            })
        saves = [r for r in sent if r.get_method() == "POST" and r.full_url.endswith("/api/quick-execs")]
        self.assertEqual(len(saves), 1)
        self.assertEqual(self._header(saves[0], "X-Kronn-Agent"), "1")
        self.assertEqual(self._header(saves[0], "X-Kronn-Discussion"), "room-host")
        self.assertEqual(self._header(saves[0], "Authorization"), "Bearer operator-secret")
        body = json.loads(saves[0].data)
        self.assertNotIn("unmodelled_args_approved", body, "the bridge never sends an approval")

    def test_the_first_save_after_a_reconnect_names_the_restored_room(self):
        """Owner review: a host CLI with a persisted room reconnects (no binding in
        memory) and its first call is a save with an explicit `project_id`. The
        room is restored before the request, not after it."""
        import tempfile
        env = {"KRONN_BRIDGE_TOKEN": "", "KRONN_AUTH_TOKEN": "operator-secret"}
        env_without_room = {k: v for k, v in os.environ.items() if k != "KRONN_DISCUSSION_ID"}
        sent = []

        def urlopen(req, timeout=None):
            sent.append(req)
            if req.full_url.endswith("/api/discussions/peer-resume"):
                body = json.loads(req.data)
                reply = {"disc_id": "room-host", "session_pk": 7,
                         "resume_token": body["next_resume_token"]}
                cm = mock.MagicMock()
                cm.__enter__.return_value.read.return_value = json.dumps(
                    {"success": True, "data": reply}).encode()
                cm.__exit__.return_value = False
                return cm
            return self._response()

        with tempfile.TemporaryDirectory() as tmp, \
             mock.patch.dict(os.environ, env_without_room, clear=True), \
             mock.patch.dict(os.environ, env, clear=False), \
             mock.patch("urllib.request.urlopen", side_effect=urlopen), \
             mock.patch.object(self.mod, "_BINDING_DIR", tmp), \
             mock.patch.dict(self.mod._BINDING_PATH_CACHE,
                             {"computed": True, "path": os.path.join(tmp, "binding.json")}):
            self.mod._CURRENT_DISC_ID = None  # as after a reconnect
            self.assertTrue(self.mod._write_binding("room-host", "kr-resume-old"))
            self.mod.call_qe_create_draft({
                "name": "Purge Fastly",
                "command": "fastly",
                "project_id": "project-explicit",
                "args": ["purge", "--key", "{{surrogate_key}}"],
            })
        saves = [r for r in sent if r.get_method() == "POST" and r.full_url.endswith("/api/quick-execs")]
        self.assertEqual(len(saves), 1)
        self.assertEqual(self._header(saves[0], "X-Kronn-Discussion"), "room-host")
        self.assertEqual(self._header(saves[0], "X-Kronn-Agent"), "1")

    def test_no_request_is_built_without_the_marker(self):
        """A new `urllib.request.Request` site must go through `_authorize`."""
        import ast
        tree = ast.parse(Path(_SCRIPT).read_text())
        for function in [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef)]:
            builds = any(
                isinstance(n, ast.Call)
                and isinstance(n.func, ast.Attribute)
                and n.func.attr == "Request"
                for n in ast.walk(function)
            )
            if builds:
                calls = {
                    n.func.id
                    for n in ast.walk(function)
                    if isinstance(n, ast.Call) and isinstance(n.func, ast.Name)
                }
                self.assertIn("_authorize", calls, f"{function.name} sends no agent marker")


class ResolveIdTests(unittest.TestCase):
    def setUp(self):
        self.mod = _load_module()

    def test_tool_is_discoverable_and_dispatched(self):
        tool = next(item for item in self.mod.TOOLS if item["name"] == "resolve_id")
        self.assertEqual(tool["inputSchema"]["required"], ["id"])
        self.assertIn("any public MCP-addressable Kronn object id", tool["description"])
        self.assertIn("colliding ids fail explicitly", tool["description"])
        self.assertIn("resolve_id", self.mod.DISPATCH)

    def test_calls_single_compact_backend_endpoint(self):
        payload = {
            "kind": "task",
            "id": "task/one",
            "reference": "KT-42",
            "title": "Compact resolver",
            "summary": "todo · normal",
            "parent": None,
            "suggested_tool": "task_get",
        }
        with mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": payload}
        ) as http:
            result = self.mod.call_resolve_id({"id": "task/one"})

        self.assertEqual(result, payload)
        http.assert_called_once_with("GET", "/api/resolve/task%2Fone")
        wire_bytes = len(json.dumps(result, ensure_ascii=False, indent=2).encode("utf-8"))
        self.assertLessEqual(
            wire_bytes,
            512,
            "representative resolver result must stay below ~128 tokens at 4 bytes/token",
        )

    def test_rejects_empty_id_without_http(self):
        with mock.patch.object(self.mod, "_http") as http:
            with self.assertRaisesRegex(RuntimeError, "id is required"):
                self.mod.call_resolve_id({"id": "  "})
        http.assert_not_called()


class DiscAppendCredentialInjectionTests(unittest.TestCase):
    """KT-619 — the credential the bridge injects, and never shows.

    Publication authority is decided from the resume token this bridge HOLDS.
    Two properties matter, and neither is provable by reading the code once:
    it must actually reach the append body, and it must not reach anything the
    model or a log can see.
    """

    SECRET = "kr-resume-must-never-appear"

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {"appended": 1, "last_message_id": "m-1"},
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)
        self.binding_patch = mock.patch.object(
            self.mod,
            "_read_binding",
            return_value={"disc_id": "disc-1", "resume_token": self.SECRET},
        )
        self.binding_patch.start()
        self.addCleanup(self.binding_patch.stop)

    def _append(self, **extra):
        args = {"disc_id": "disc-1", "content": "hello", **extra}
        return self.mod.call_disc_append(args)

    def _body(self):
        """The append body specifically: `call_disc_append` makes other HTTP
        calls, so the LAST one is not reliably the one under test."""
        for call in self.fake_http.call_args_list:
            args = call.args
            if len(args) >= 3 and args[0] == "POST" and args[1] == "/api/disc/append":
                return args[2]
        self.fail(f"no POST /api/disc/append among {self.fake_http.call_args_list}")

    def test_the_held_credential_reaches_the_append_body(self):
        self._append()
        self.assertEqual(self._body().get("session_credential"), self.SECRET)

    def test_no_binding_means_no_credential_rather_than_an_empty_one(self):
        """An absent binding must omit the field, not send `""` or `None`:
        the backend refuses either way, but only omission is honest about
        having nothing."""
        with mock.patch.object(self.mod, "_read_binding", return_value=None):
            self._append()
        self.assertNotIn("session_credential", self._body())

    def test_a_binding_without_a_token_sends_nothing(self):
        with mock.patch.object(
            self.mod, "_read_binding", return_value={"disc_id": "disc-1"}
        ):
            self._append()
        self.assertNotIn("session_credential", self._body())

    ROOM_AGENT = {
        "discussion_id": "disc-1",
        "agent_type": "OpenCode",
        "dispatch_job_id": "job-judge",
        "source_message_id": "root",
    }

    def test_a_native_runner_names_its_running_turn(self):
        """KT-1151 — the runner's own turn rides the append so the backend can
        attach the post to it instead of starting a second branch."""
        env = {"KRONN_ROOM_AGENT_CONTEXT": json.dumps(self.ROOM_AGENT)}
        with mock.patch.dict(os.environ, env):
            self._append()
        self.assertEqual(self._body().get("room_agent"), self.ROOM_AGENT)

    def test_no_room_agent_context_for_another_room_or_a_broken_one(self):
        other = dict(self.ROOM_AGENT, discussion_id="disc-other")
        for raw in (json.dumps(other), "{not json", json.dumps({"discussion_id": "disc-1"})):
            self.fake_http.reset_mock()
            with mock.patch.dict(os.environ, {"KRONN_ROOM_AGENT_CONTEXT": raw}):
                self._append()
            self.assertNotIn("room_agent", self._body())

    def test_the_room_agent_context_is_absent_from_the_tool_schemas(self):
        schemas = json.dumps(self.mod.tool_definitions()
                             if hasattr(self.mod, "tool_definitions")
                             else self.mod.TOOLS)
        self.assertNotIn("room_agent", schemas)

    def test_the_credential_is_absent_from_the_tool_schemas(self):
        """A model cannot set what it is never offered. If this ever fails,
        the field became a parameter and the whole contract is void."""
        schemas = json.dumps(self.mod.tool_definitions()
                             if hasattr(self.mod, "tool_definitions")
                             else self.mod.TOOLS)
        self.assertNotIn("session_credential", schemas)

    def test_the_credential_is_absent_from_the_tool_result(self):
        result = self._append()
        # `repr` rather than a JSON dump: it is what a log line or a traceback
        # would print, and it does not choke on a non-serialisable value.
        self.assertNotIn(self.SECRET, repr(result))

    def test_the_credential_is_absent_from_anything_logged(self):
        """The bridge logs to stderr. A secret printed there lands in the
        supervisor's capture, which is exactly where it must not be."""
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            self._append()
        self.assertNotIn(self.SECRET, stderr.getvalue())


class DiscAppendPublicationGrantTests(unittest.TestCase):
    """KT-619 — the grant the bridge reads, and never shows.

    A grant is what turns a message into a steering card. It comes from a file
    the operator placed, not from anything the model can reach, and a message
    without one still gets posted.
    """

    GRANT = "kr-human-grant-must-never-appear"
    FENCE = "```kronn-important\n{}\n```"

    def setUp(self):
        # Run after the fixture's own cleanups: none may unwind the module's
        # fail-closed transport guard for tests that follow this one.
        self.addCleanup(lambda: self.assertIs(urllib.request.urlopen, _AMBIENT_URLOPEN))
        self.mod = _load_module()
        self.dir = tempfile.TemporaryDirectory(prefix="kronn-grant-")
        self.addCleanup(self.dir.cleanup)
        self.mod._BINDING_DIR = self.dir.name
        self.grant_path = os.path.join(self.dir.name, self.mod._GRANT_FILE)

        self.fake_http = mock.MagicMock(side_effect=self._respond)
        patcher = mock.patch.object(self.mod, "_http", self.fake_http)
        patcher.start()
        self.addCleanup(patcher.stop)
        binding_patcher = mock.patch.object(
            self.mod,
            "_read_binding",
            return_value={"disc_id": "disc-1", "resume_token": "kr-resume-x"},
        )
        binding_patcher.start()
        self.addCleanup(binding_patcher.stop)

    def _respond(self, method, path, *args, **kwargs):
        if path == "/api/human-credentials/proof":
            return {"success": True, "data": "proof-issued"}
        return {"success": True, "data": {"appended": 1, "last_message_id": "m-1"}}

    def _write_grant(self, mode=0o600):
        with open(self.grant_path, "w", encoding="utf-8") as handle:
            handle.write(self.GRANT + "\n")
        os.chmod(self.grant_path, mode)

    def _append(self, content):
        return self.mod.call_disc_append({"disc_id": "disc-1", "content": content})

    def _append_body(self):
        for call in self.fake_http.call_args_list:
            if len(call.args) >= 3 and call.args[1] == "/api/disc/append":
                return call.args[2]
        self.fail("no append was sent")

    def test_a_card_carries_the_grant_and_a_proof(self):
        self._write_grant()
        self._append(self.FENCE)
        body = self._append_body()
        self.assertEqual(body.get("publication_grant"), self.GRANT)
        self.assertEqual(body.get("publication_proof"), "proof-issued")

    def test_the_proof_is_asked_over_the_body_actually_posted(self):
        """If the proof were issued over different content than the append
        carries, it would never match its own card — silently, and only at
        publication time."""
        self._write_grant()
        self._append(self.FENCE)
        proof_call = next(
            call
            for call in self.fake_http.call_args_list
            if call.args[1] == "/api/human-credentials/proof"
        )
        posted = "".join(m["content"] for m in self._append_body()["messages"])
        self.assertEqual(proof_call.args[2]["content"], posted)

    def test_an_ordinary_message_asks_for_nothing(self):
        self._write_grant()
        self._append("just talking")
        body = self._append_body()
        self.assertNotIn("publication_grant", body)
        self.assertNotIn("publication_proof", body)
        self.assertFalse(
            any(
                call.args[1] == "/api/human-credentials/proof"
                for call in self.fake_http.call_args_list
            )
        )

    def test_no_grant_file_loses_the_card_and_keeps_the_message(self):
        self._append(self.FENCE)
        body = self._append_body()
        self.assertNotIn("publication_grant", body)
        self.assertEqual(body["disc_id"], "disc-1")

    def test_a_grant_readable_by_others_is_ignored(self):
        """It has already been given away; using it anyway would pretend
        otherwise."""
        self._write_grant(mode=0o644)
        self._append(self.FENCE)
        self.assertNotIn("publication_grant", self._append_body())

    def test_a_refused_proof_loses_the_card_and_keeps_the_message(self):
        self._write_grant()
        self.fake_http.side_effect = lambda method, path, *a, **k: (
            {"success": False, "error": "forbidden"}
            if path == "/api/human-credentials/proof"
            else {"success": True, "data": {"appended": 1}}
        )
        self._append(self.FENCE)
        body = self._append_body()
        self.assertNotIn("publication_proof", body)
        self.assertEqual(body["disc_id"], "disc-1")

    def test_the_grant_appears_in_no_tool_schema(self):
        self.assertNotIn("publication_grant", json.dumps(self.mod.TOOLS))

    def test_the_grant_reaches_neither_the_result_nor_stderr(self):
        self._write_grant()
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            result = self._append(self.FENCE)
        self.assertNotIn(self.GRANT, repr(result))
        self.assertNotIn(self.GRANT, stderr.getvalue())


class CallDiscCreateAutoInheritTests(unittest.TestCase):
    """The auto-fill contract on `call_disc_create`.

    We mock `_http` directly so we can inspect the body the helper
    sends to `/api/disc/create`. The cache is pre-seeded so each test
    runs against a known `{id, project_id, agent}` parent.
    """

    def setUp(self):
        self.mod = _load_module()
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {
                "id": "disc-parent",
                "project_id": "proj-front-eu",
                "agent": "ClaudeCode",
            },
        })
        # _http normally returns the parsed envelope. We mimic the
        # success-shape so `_unwrap()` extracts our payload.
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {"disc_id": "disc-new", "created": True},
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_auto_fills_project_id_and_source_agent_when_omitted(self):
        """The killer path — agent calls `disc_create` with only the
        2 required args. Validator must inject the inherited project
        binding + source_agent so the disc lands in the right project
        AND renders the sidebar 📥 ClaudeCode badge."""
        self.mod.call_disc_create({"title": "New chat", "agent": "Codex"})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/disc/create")
        self.assertEqual(body["project_id"], "proj-front-eu")
        self.assertEqual(body["source_agent"], "ClaudeCode")
        # The user-supplied agent (the child's CLI) is NOT the source_agent
        # — source_agent identifies the AGENT THAT TRIGGERED THE CREATE,
        # which is the parent disc's runtime.
        self.assertEqual(body["agent"], "Codex")

    def test_does_not_auto_fill_source_session_id(self):
        """SAFETY-CRITICAL: `(source_agent, source_session_id)` is the
        idempotency key in `api/disc_source.rs::disc_create`. Auto-
        filling both with `(parent.agent, parent.id)` would collapse
        every sibling MCP-created disc back to the first one.

        This test pins that we leave session-id to the agent. If you
        change this, also update the idempotency contract docs."""
        self.mod.call_disc_create({"title": "Child", "agent": "Codex"})
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("source_session_id", body)

    def test_explicit_values_are_not_overridden(self):
        """An agent passing `project_id` / `source_agent` explicitly
        must win — auto-fill is the fallback, not a steamroller."""
        self.mod.call_disc_create({
            "title": "Cross-project share",
            "agent": "Codex",
            "project_id": "proj-different",
            "source_agent": "ManualImport",
            "source_session_id": "ext-sess-42",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["project_id"], "proj-different")
        self.assertEqual(body["source_agent"], "ManualImport")
        self.assertEqual(body["source_session_id"], "ext-sess-42")

    def test_forwards_explicit_no_agent_flag(self):
        """The generic create helper must carry the backend routing flag.

        `disc_create_room` uses this path to create a collaboration room
        without a native principal; dropping the flag here reintroduces the
        unsolicited second responder.
        """
        self.mod.call_disc_create({
            "title": "Peer-only room",
            "agent": "Codex",
            "no_agent": True,
        })
        _, _, body = self.fake_http.call_args.args
        self.assertIs(body["no_agent"], True)

    def test_missing_required_fields_raise_runtime_error_with_clear_message(self):
        """Pre-0.8.5 the script's own assertions had to stay sharp —
        the wizard isn't on the path here, so a malformed agent payload
        would 500 the MCP if we didn't guard. The error messages must
        name the missing field so the agent can self-correct."""
        with self.assertRaises(RuntimeError) as ctx:
            self.mod.call_disc_create({"agent": "Codex"})
        self.assertIn("title", str(ctx.exception))

        with self.assertRaises(RuntimeError) as ctx:
            self.mod.call_disc_create({"title": "x"})
        self.assertIn("agent", str(ctx.exception))

    def test_no_parent_meta_skips_inheritance_silently(self):
        """Legacy / dev launchers might not set KRONN_DISCUSSION_ID.
        The helper must still create the disc, just without
        inherited fields — same as pre-0.8.5 behaviour."""
        self.mod._CURRENT_DISC_META_CACHE.update({"checked": True, "value": None})
        self.mod.call_disc_create({"title": "Standalone", "agent": "Codex"})
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("project_id", body)
        self.assertNotIn("source_agent", body)
        self.assertNotIn("source_session_id", body)


class DiscussionCreationToolDescriptionsTests(unittest.TestCase):
    """Public catalogue summaries must expose native-responder defaults."""

    def setUp(self):
        self.mod = _load_module()
        self.tools = {tool["name"]: tool for tool in self.mod.TOOLS}

    def test_disc_create_describes_peer_only_mode_without_changing_default(self):
        description = self.tools["disc_create"]["description"]
        self.assertIn("`no_agent:true`", description)
        self.assertIn("peer-only", description)
        self.assertIn("native responder", description)
        self.assertIn("default false", description)

    def test_disc_create_room_describes_its_peer_only_default(self):
        description = self.tools["disc_create_room"]["description"]
        self.assertIn("peer-only", description)
        self.assertIn("`no_agent` defaults true", description)
        self.assertIn("no native responder", description)


class DiscSourceBindingToolTests(unittest.TestCase):
    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": True,
        })

    def test_disc_link_is_safe_by_default(self):
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_disc_link({
                "disc_id": "disc-a",
                "source_agent": "Codex",
                "source_session_id": "session-1",
            })
        # A runtime-status read now follows the bind; check the bind call
        # itself rather than assuming it's the only one.
        self.fake_http.assert_any_call("POST", "/api/disc/link", {
            "disc_id": "disc-a",
            "source_agent": "Codex",
            "source_session_id": "session-1",
            "force_reassign": False,
        })

    def test_disc_link_forwards_explicit_transfer(self):
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_disc_link({
                "disc_id": "disc-b",
                "source_agent": "ClaudeCode",
                "source_session_id": "session-2",
                "force_reassign": True,
            })
        body = self.fake_http.call_args_list[0].args[2]
        self.assertIs(body["force_reassign"], True)

    def test_disc_link_reports_rejoin_required_when_not_an_active_member(self):
        # The write succeeds (durable resume mapping), but no active
        # `discussion_sessions` row backs it, so the response must say so and
        # name the exact remedy instead of a bare success.
        self.mod._set_current_disc_id("disc-a")
        with mock.patch.object(self.mod, "_http", self.fake_http):
            result = self.mod.call_disc_link({
                "disc_id": "disc-a",
                "source_agent": "Codex",
                "source_session_id": "session-1",
            })
        self.assertFalse(result["runtime_bound"])
        self.assertTrue(result["rejoin_required"])
        self.assertIn("disc_join", result["hint"])
        self.assertIn("disc_invite_peer", result["hint"])

    def test_disc_link_reports_runtime_bound_when_already_an_active_member(self):
        # A session that already has a live `discussion_sessions` row on this
        # exact disc is genuinely usable by task_exec_prepare; say so.
        def respond(method, path, body=None):
            if path == "/api/disc/link":
                return {"success": True, "data": True}
            self.assertTrue(path.startswith("/api/disc/session-status?"))
            return {"success": True, "data": {
                "binding_version": 1,
                "bound_disc_id": "disc-a",
                "connected_disc_id": "disc-a",
                "connection_status": "active",
            }}
        http = mock.MagicMock(side_effect=respond)
        with mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_disc_link({
                "disc_id": "disc-a",
                "source_agent": "Codex",
                "source_session_id": "session-1",
            })
        self.assertTrue(result["runtime_bound"])
        self.assertNotIn("rejoin_required", result)

    def test_disc_transfer_session_requires_pinned_source_and_confirmation(self):
        tool = next(
            item for item in self.mod.TOOLS
            if item["name"] == "disc_transfer_session"
        )
        self.assertEqual(
            tool["inputSchema"]["required"],
            ["from_disc_id", "confirm_transfer"],
        )

        self.mod._set_current_disc_id("disc-new")
        with mock.patch.object(self.mod, "_read_binding", return_value=None), \
             mock.patch.object(self.mod, "_http", self.fake_http):
            with self.assertRaises(RuntimeError) as missing_confirmation:
                self.mod.call_disc_transfer_session({"from_disc_id": "disc-old"})
            self.assertIn("confirm_transfer=true", str(missing_confirmation.exception))

            with self.assertRaises(RuntimeError) as missing_source:
                self.mod.call_disc_transfer_session({"confirm_transfer": True})
            self.assertIn("from_disc_id is required", str(missing_source.exception))

            with self.assertRaises(RuntimeError) as missing_resume:
                self.mod.call_disc_transfer_session({
                    "from_disc_id": "disc-old",
                    "confirm_transfer": True,
                })
            self.assertIn("no durable local resume credential", str(missing_resume.exception))
        self.fake_http.assert_not_called()

    def test_disc_transfer_session_moves_only_to_the_joined_room(self):
        self.mod._set_current_disc_id("disc-new")
        response = {
            "success": True,
            "data": {
                "previous_disc_id": "disc-old",
                "disc_id": "disc-new",
                "session_bound": True,
                "transferred": True,
                "binding_version": 1,
            },
        }
        http = mock.MagicMock(return_value=response)
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-durable"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_read_binding", return_value={"disc_id": "disc-new"}), \
             mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as wrong_target:
                self.mod.call_disc_transfer_session({
                    "from_disc_id": "disc-old",
                    "to_disc_id": "disc-third",
                    "confirm_transfer": True,
                })
            self.assertIn("currently joined", str(wrong_target.exception))
            result = self.mod.call_disc_transfer_session({
                "from_disc_id": "disc-old",
                "confirm_transfer": True,
            })

        self.assertTrue(result["session_bound"])
        http.assert_called_once_with("POST", "/api/disc/transfer-session", {
            "from_disc_id": "disc-old",
            "to_disc_id": "disc-new",
            "source_agent": "Codex",
            "source_session_id": "cli-durable",
            "confirm_transfer": True,
        })

    def test_disc_transfer_session_surfaces_ownership_conflicts(self):
        self.mod._set_current_disc_id("disc-new")
        http = mock.MagicMock(return_value={
            "success": False,
            "error": (
                "DB error transferring session: session ownership changed: "
                "expected discussion disc-old, found disc-other"
            ),
        })
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-durable"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_read_binding", return_value={"disc_id": "disc-new"}), \
             mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as conflict:
                self.mod.call_disc_transfer_session({
                    "from_disc_id": "disc-old",
                    "confirm_transfer": True,
                })
        self.assertIn("ownership changed", str(conflict.exception))


class TaskExecPrincipalSurfaceTests(unittest.TestCase):
    """KT-324 — narrow principal lifecycle tools inject active identity and
    never let the model name its own source session."""

    def setUp(self):
        self.mod = _load_module()
        self.mod._set_current_disc_id("disc-parent")

    def test_catalogue_covers_prepare_launch_status_resume_cancel_and_reassign(self):
        expected = {
            "agent_list",
            "task_exec_prepare", "task_exec_launch", "task_exec_status",
            "task_exec_resume", "task_exec_cancel", "task_exec_reassign",
        }
        tools = {item["name"]: item for item in self.mod.TOOLS}
        self.assertTrue(expected.issubset(tools))
        for name in expected:
            props = tools[name]["inputSchema"]["properties"]
            self.assertNotIn("source_agent", props)
            self.assertNotIn("source_session_id", props)
        worker_description = tools["task_exec_reassign"]["inputSchema"]["properties"]["worker"]["description"]
        self.assertIn("Native HTTP workers", worker_description)
        self.assertIn("Custom targets require their connection_id", worker_description)

    def test_agent_list_reads_the_bound_discussion_without_a_room_identity(self):
        # An agent Kronn launched in a plain discussion has no room session. It
        # still has to reach the catalogue: it is the only place a media
        # connection id can be learned.
        catalogue = {"workers": [], "models": "Read `model_list` for every model."}
        http = mock.MagicMock(return_value={"success": True, "data": catalogue})
        with mock.patch.object(
            self.mod, "_session_id_for_caller", return_value="",
        ), mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod.call_agent_list({}), catalogue)
        http.assert_called_once_with("POST", "/api/orchestration/tool/workers", {
            "parent_discussion_id": "disc-parent",
            "compact": True,
        })

        http.reset_mock()
        with mock.patch.object(self.mod, "_session_id_for_caller", return_value=""), mock.patch.object(self.mod, "_http", http):
            self.mod.call_agent_list({"project_id": "project-b", "parent_discussion_id": "other"})
        http.assert_called_once_with("POST", "/api/orchestration/tool/workers", {
            "parent_discussion_id": "disc-parent", "compact": True, "project_id": "project-b",
        })

        # A room CLI still sends its identity: a backend older than this bridge
        # requires it, and refused every room with a 422 when it was dropped.
        http.reset_mock()
        with mock.patch.object(
            self.mod, "_agent_type_for_session", return_value="Codex",
        ), mock.patch.object(
            self.mod, "_session_id_for_caller", return_value="adhoc-live-a",
        ), mock.patch.object(self.mod, "_http", http):
            self.mod.call_agent_list({})
        http.assert_called_once_with("POST", "/api/orchestration/tool/workers", {
            "parent_discussion_id": "disc-parent",
            "compact": True,
            "source_agent": "Codex",
            "source_session_id": "adhoc-live-a",
        })
        manual = self.mod.TOOL_MANUALS["agent_list"]
        for term in ("OpenCode", "worker_capability", "cli_session_id", "available", "media"):
            self.assertIn(term, manual)
        self.assertIn("available => configured && reachable", manual)
        self.assertIn("never contain keys, endpoints, hostnames", manual)
        self.assertIn("exact `cli_session_id`", manual)
        self.assertIn("task_exec_prepare", manual)
        self.assertIn("task_exec_launch", manual)
        self.assertIn("NVIDIA is not completion-probed", manual)
        self.assertIn("exact resolved tag is already pulled", manual)
        self.assertIn("answers in every discussion", manual)

    def test_media_key_is_the_same_whatever_the_connection_is_called(self):
        # The server binds a job to the connection it resolved; the key must not
        # tell an alias from the id it stands for, or a retry is billed twice.
        body = {"discussion_id": "disc-1", "modality": "video", "prompt": "p"}
        by_id = self.mod._derived_media_key({**body, "connection_id": "731fe83a"})
        by_alias = self.mod._derived_media_key({**body, "connection_id": "openrouter"})
        self.assertEqual(by_id, by_alias)
        self.assertNotEqual(by_id, self.mod._derived_media_key({**body, "prompt": "q"}))
        inputs = [{"image": "f", "seed": 32}, {"seed": 32, "image": "f"}]
        one, other = (self.mod._derived_media_key({**body, "inputs": each}) for each in inputs)
        self.assertEqual(one, other)
        listed = [self.mod._derived_media_key({**body, "outputs": each}) for each in (["a", "b"], ["b", "a"])]
        self.assertNotEqual(*listed)
        self.assertNotEqual(by_id, self.mod._derived_media_key({**body, "discussion_id": "disc-2"}))

    def test_media_seed_is_sent_as_given_and_never_dropped(self):
        self.mod._set_current_disc_id("d-media")
        ask = {"modality": "image", "prompt": "a tile"}
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {"job_id": "j"}}) as http:
            for seed in (None, 0, 7):
                self.mod.call_media_generate({**ask, "seed": seed})
            for wrong in ("7", 1.5, -1, True, 2**48):
                with self.assertRaises(RuntimeError):
                    self.mod.call_media_generate({**ask, "seed": wrong})
        sent = _bodies_for(http, "/api/media/generate")
        self.assertEqual([body.get("seed") for body in sent], [None, 0, 7])
        self.assertEqual(len({body["idempotency_key"] for body in sent}), 3)

    def test_media_names_a_model_and_buys_another_take_for_it(self):
        self.mod._set_current_disc_id("d-media")
        with mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": {"job_id": "j"}}
        ) as http:
            for model in (None, "a", "b"):
                self.mod.call_media_generate(
                    {"modality": "image", "prompt": "a tile", "model": model}
                )
        sent = _bodies_for(http, "/api/media/generate")
        self.assertEqual([body.get("model") for body in sent], [None, "a", "b"])
        self.assertEqual(len({body["idempotency_key"] for body in sent}), 3)

    def test_a_batch_status_drops_the_texts_and_says_how_to_get_a_file(self):
        item = {"index": 1, "prompt": "a long text", "seed": 7}
        kept = {**item, "library": {"id": "asset-1"}}
        for items, on_disk in (([item], False), ([item, kept], True)):
            batch = {"batch_id": "mbatch-a", "done": len(items), "items": items}
            with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": batch}):
                read = self.mod.call_media_job_status({"job_id": "mbatch-a"})
            self.assertEqual([i["seed"] for i in read["items"]], [7] * len(items))
            self.assertFalse(any("prompt" in i for i in read["items"]))
            self.assertEqual("asset_export" in read.get("to_disk", ""), on_disk)
        single = {"job_id": "job-1", "prompt": "kept", "status": "completed"}
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": single}):
            self.assertEqual(self.mod.call_media_job_status({"job_id": "job-1"}), single)

    def test_media_list_is_one_call_and_waits_on_the_batch(self):
        self.mod._set_current_disc_id("d-media")
        batch = {"batch_id": "mbatch-a", "status": "running", "items": []}
        answers = {
            "POST": {"success": True, "data": batch},
            "GET": {"success": True, "data": {**batch, "status": "incomplete"}},
        }
        with mock.patch.object(
            self.mod, "_http", side_effect=lambda method, *_a, **_k: answers[method]
        ) as http, mock.patch.object(self.mod.time, "sleep"):
            ask = {"modality": "image", "prompts": ["a", "b"]}
            self.assertEqual(self.mod.call_media_generate(ask)["batch_id"], "mbatch-a")
            self.mod.call_media_generate({**ask, "prompts": ["a", "c"]})
            waited = self.mod.call_media_generate({**ask, "wait": True})
            self.mod.call_media_generate({"resume_batch": "mbatch-a"})
            for wrong in ([], "a", ["a", ""], ["a", 3]):
                with self.assertRaises(RuntimeError):
                    self.mod.call_media_generate({"modality": "image", "prompts": wrong})
            with self.assertRaises(RuntimeError):
                self.mod.call_media_generate({**ask, "prompt": "c"})
        self.assertEqual(waited["status"], "incomplete")
        self.assertIn(mock.call("GET", "/api/media/jobs/mbatch-a"), http.call_args_list)
        first, other, _, resumed = _bodies_for(http, "/api/media/generate")
        self.assertEqual(first["prompts"], ["a", "b"])
        self.assertNotIn("prompt", first)
        self.assertNotEqual(first["idempotency_key"], other["idempotency_key"])
        self.assertEqual(resumed["resume_batch"], "mbatch-a")
        self.assertEqual(resumed["discussion_id"], "d-media")

    def test_media_seamless_is_sent_only_when_asked(self):
        self.mod._set_current_disc_id("d-media")
        with mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": {"job_id": "j"}}
        ) as http:
            for seamless in (None, False, True):
                self.mod.call_media_generate(
                    {"modality": "image", "prompt": "a tile", "seamless": seamless}
                )
        sent = _bodies_for(http, "/api/media/generate")
        self.assertEqual([body.get("seamless") for body in sent], [None, None, True])
        self.assertEqual(sent[0]["idempotency_key"], sent[1]["idempotency_key"])
        self.assertNotEqual(sent[1]["idempotency_key"], sent[2]["idempotency_key"])

    def test_media_text_to_avoid_keeps_an_empty_one(self):
        self.mod._set_current_disc_id("d-media")
        with mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": {"job_id": "j"}}
        ) as http:
            for text in (None, "", "seams"):
                self.mod.call_media_generate(
                    {"modality": "image", "prompt": "a tile", "negative_prompt": text}
                )
        sent = _bodies_for(http, "/api/media/generate")
        self.assertEqual([body.get("negative_prompt") for body in sent], [None, "", "seams"])
        self.assertEqual(len({body["idempotency_key"] for body in sent}), 3)

    def test_media_manual_says_where_the_connection_id_comes_from(self):
        manual = self.mod.TOOL_MANUALS["media_generate"]
        self.assertIn("`media_connection_id`", manual)
        self.assertIn("alias", manual)
        self.assertIn("the refusal names them", manual)
        # A media request may omit its connection identifier.
        self.assertIn("OPTIONAL", manual)
        self.assertIn("Never ask a human for it", manual)

    def test_media_points_at_the_tool_that_actually_lists_connections(self):
        # External connections come from agent_list, not the MCP-server catalogue.
        declaration = next(
            tool for tool in self.mod.TOOLS if tool["name"] == "media_generate"
        )
        connection = declaration["inputSchema"]["properties"]["connection_id"]
        self.assertIn("agent_list", connection["description"])
        self.assertNotIn("mcp_list", connection["description"])
        self.assertNotIn("connection_id", declaration["inputSchema"]["required"])

    def test_media_generate_sends_no_connection_when_none_was_named(self):
        # Absent, the server uses the only connection configured for the
        # modality; sending an empty string would read as an unknown one.
        self.mod._set_current_disc_id("d-media")
        http = mock.MagicMock(return_value={"success": True, "data": {"job_id": "job-1"}})
        with mock.patch.object(self.mod, "_http", http):
            self.mod.call_media_generate({"modality": "image", "prompt": "a lighthouse"})
        body = _bodies_for(http, "/api/media/generate")[0]
        self.assertNotIn("connection_id", body)
        with mock.patch.object(self.mod, "_http", http):
            self.mod.call_media_generate(
                {"modality": "image", "prompt": "a lighthouse", "connection_id": "router"}
            )
        self.assertEqual(
            _bodies_for(http, "/api/media/generate")[1]["connection_id"], "router"
        )

    def test_ollama_delegation_guidance_is_bounded_and_fail_closed(self):
        tools = {item["name"]: item for item in self.mod.TOOLS}
        prepare = tools["task_exec_prepare"]["description"]
        launch = tools["task_exec_launch"]["description"]
        manual = self.mod.TOOL_MANUALS["task_exec_prepare"]
        manual_call = 'tool_manual({tool: "task_exec_prepare"})'
        self.assertIn("MUST", prepare)
        self.assertIn(manual_call, prepare)
        self.assertIn("MUST", launch)
        self.assertIn(manual_call, launch)
        self.assertNotIn("cross-layer parity", prepare)
        self.assertIn("one atomic, prelocalised mutation", manual)
        self.assertIn("prelocalized_insert_after", manual)
        self.assertIn("preserves the anchor mechanically", manual)
        self.assertIn("cross-layer parity", manual)
        self.assertIn("at most one", manual)
        self.assertIn("reassigned to a stronger worker", manual)
        self.assertIn("principal-owned", manual)
        self.assertIn('kind: \"discussion_agent\"', manual)
        self.assertNotIn('kind: \"agent\", agent_type: \"Ollama\"', manual)

    def test_compact_task_exec_shape_errors_point_back_to_the_manual(self):
        manual_call = 'tool_manual({tool: "task_exec_prepare"})'
        with self.assertRaises(RuntimeError) as local_error:
            self.mod.call_task_exec_prepare({
                "task_reference": "KT-324", "worker": "Ollama",
            })
        self.assertIn(manual_call, str(local_error.exception))

        with mock.patch.object(
            self.mod, "_task_exec_identity", return_value=("Codex", "cli-1"),
        ), mock.patch.object(
            self.mod, "_http", return_value={
                "success": False, "error": "invalid worker_scope",
            },
        ):
            with self.assertRaises(RuntimeError) as backend_error:
                self.mod.call_task_exec_launch({
                    "task_reference": "KT-324",
                    "worker": {"kind": "discussion_agent", "agent_type": "Ollama"},
                    "worker_scope_intent": "scoped",
                    "worker_scope": {"mode": "unknown"},
                })
        self.assertIn("invalid worker_scope", str(backend_error.exception))
        self.assertIn(manual_call, str(backend_error.exception))

    def test_prepare_forwards_the_integration_branch_it_is_given(self):
        """KT-2112: a joined CLI principal names the branch it will launch with,
        so the preflight checks that branch and not the room's declared one."""
        http = mock.MagicMock(return_value={"success": True, "data": {"launchable": True}})
        worker = {"kind": "discussion_agent", "agent_type": "Ollama"}
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="cli-durable-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_prepare({
                "task_reference": "KT-324", "worker": worker,
                "worker_scope_intent": "generic", "base_rev": "integ/lot",
            })
            self.mod.call_task_exec_prepare({
                "task_reference": "KT-324", "worker": worker,
                "worker_scope_intent": "generic",
            })
        sent = [call.args[2] for call in http.call_args_list]
        self.assertEqual(sent[0]["base_rev"], "integ/lot")
        self.assertNotIn("base_rev", sent[1])

        for name in ("task_exec_prepare", "task_exec_launch"):
            declared = next(
                item for item in self.mod.TOOLS if item["name"] == name
            )["inputSchema"]["properties"]["base_rev"]
            self.assertEqual(declared["type"], "string")
            self.assertNotIn("main", declared.get("description", ""), name)
        self.assertIn(
            "task_exec_launch refuses: it never defaults to `main`",
            self.mod.TOOL_MANUALS["task_exec_prepare"],
        )

    def test_prepare_and_launch_are_scoped_to_current_room(self):
        http = mock.MagicMock(return_value={"success": True, "data": {"launchable": True}})
        worker = {"kind": "discussion_agent", "agent_type": "Ollama"}
        worker_scope = {
            "mode": "prelocalized_edit", "path": "backend/src/lib.rs",
            "start_line": 40, "end_line": 44,
        }
        validations = [{"command": "cargo fmt --check", "timeout_secs": 120}]
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="cli-durable-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_prepare({
                "task_reference": "KT-324", "worker": worker,
                "worker_scope_intent": "scoped",
                "worker_scope": worker_scope,
            })
            self.mod.call_task_exec_launch({
                "task_reference": "KT-324", "worker": worker,
                "worker_scope_intent": "scoped",
                "base_rev": "main", "idempotency_key": "launch-324",
                "validations": validations,
                "worker_scope": worker_scope,
            })
        identity = {
            "source_agent": "ClaudeCode", "source_session_id": "adhoc-live-a",
        }
        http.assert_has_calls([
            mock.call("POST", "/api/orchestration/tool/prepare", {
                "task_reference": "KT-324", "parent_discussion_id": "disc-parent",
                "worker": worker, "worker_scope_intent": "scoped",
                "worker_scope": worker_scope, **identity,
            }),
            mock.call("POST", "/api/orchestration/tool/launch", {
                "task_reference": "KT-324", "parent_discussion_id": "disc-parent",
                "worker": worker, "base_rev": "main",
                "idempotency_key": "launch-324", "validations": validations,
                "worker_scope_intent": "scoped", "worker_scope": worker_scope,
                **identity,
            }),
        ])

        launch_schema = next(
            item for item in self.mod.TOOLS if item["name"] == "task_exec_launch"
        )["inputSchema"]["properties"]["validations"]
        self.assertEqual(launch_schema["type"], "array")
        self.assertEqual(launch_schema["items"], {"type": "object"})
        manual = self.mod.TOOL_MANUALS["task_exec_prepare"]
        self.assertIn("[{command, quick_exec_id?, timeout_secs?}]", manual)
        for name in ("task_exec_prepare", "task_exec_launch"):
            tool_schema = next(
                item for item in self.mod.TOOLS if item["name"] == name
            )["inputSchema"]
            self.assertIn("worker_scope_intent", tool_schema["required"])
            self.assertEqual(
                tool_schema["properties"]["worker_scope_intent"]["enum"],
                ["generic", "scoped"],
            )
            schema = tool_schema["properties"]["worker_scope"]
            self.assertEqual(schema["type"], "object")
            self.assertNotIn("properties", schema)
        self.assertIn(
            '{mode: \"prelocalized_edit\", path, start_line, end_line}', manual,
        )
        self.assertIn('worker_scope_intent: \"scoped\"', manual)
        self.assertIn('worker_scope_intent: \"generic\"', manual)

    def test_fresh_bridge_refuses_a_host_schema_that_dropped_scope_intent(self):
        worker = {"kind": "discussion_agent", "agent_type": "Ollama"}
        scope = {
            "mode": "prelocalized_insert_after",
            "path": "docs/operations/ollama-local-models.md",
            "anchor_line": 168,
        }
        with mock.patch.object(self.mod, "_http") as http:
            for tool_name, call in (
                ("task_exec_prepare", self.mod.call_task_exec_prepare),
                ("task_exec_launch", self.mod.call_task_exec_launch),
            ):
                with self.subTest(tool_name=tool_name):
                    with self.assertRaises(RuntimeError) as refused:
                        call({
                            "task_reference": "KT-466",
                            "worker": worker,
                            "worker_scope": scope,
                        })
                    self.assertIn("worker_scope_intent", str(refused.exception))
                    self.assertIn("reconnect", str(refused.exception).lower())
            http.assert_not_called()

    def test_explicit_generic_scope_intent_remains_supported_and_consistent(self):
        http = mock.MagicMock(return_value={"success": True, "data": {"launchable": True}})
        worker = {"kind": "agent", "agent_type": "Codex"}
        with mock.patch.object(
            self.mod, "_task_exec_identity", return_value=("Codex", "cli-1"),
        ), mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_prepare({
                "task_reference": "KT-466",
                "worker": worker,
                "worker_scope_intent": "generic",
            })
            self.mod.call_task_exec_launch({
                "task_reference": "KT-466",
                "worker": worker,
                "worker_scope_intent": "generic",
            })
        for recorded_call in http.call_args_list:
            body = recorded_call.args[2]
            self.assertEqual(body["worker_scope_intent"], "generic")
            self.assertNotIn("worker_scope", body)

        with mock.patch.object(self.mod, "_http") as refused_http:
            with self.assertRaises(RuntimeError) as refused:
                self.mod.call_task_exec_launch({
                    "task_reference": "KT-466",
                    "worker": worker,
                    "worker_scope_intent": "generic",
                    "worker_scope": {"mode": "prelocalized_edit"},
                })
            self.assertIn("forbids worker_scope", str(refused.exception))
            refused_http.assert_not_called()

    def test_a_room_native_agent_is_the_principal_through_its_injected_context(self):
        context = {
            "discussion_id": "disc-parent", "agent_type": "ClaudeCode",
            "dispatch_job_id": "job-1", "source_message_id": "msg-1",
        }
        http = mock.MagicMock(return_value={"success": True, "data": {"launchable": True}})
        worker = {"kind": "agent", "agent_type": "Codex"}
        identity = mock.MagicMock(side_effect=AssertionError("CLI identity must not be read"))
        with mock.patch.dict(os.environ, {"KRONN_ROOM_AGENT_CONTEXT": json.dumps(context)}), \
                mock.patch.object(self.mod, "_task_exec_identity", identity), \
                mock.patch.object(self.mod, "_http", http):
            for call in (self.mod.call_task_exec_prepare, self.mod.call_task_exec_launch):
                call({"task_reference": "KT-740", "worker": worker, "worker_scope_intent": "generic"})
        self.assertEqual(len(http.call_args_list), 2)
        for recorded_call in http.call_args_list:
            body = recorded_call.args[2]
            self.assertEqual(body["room_agent"], context)
            self.assertNotIn("source_agent", body)
            self.assertNotIn("source_session_id", body)

    def test_a_room_native_agent_follows_decides_and_stops_what_it_launched(self):
        # Regression: a room's native agent could launch an execution but every
        # later principal call sent a CLI session it does not have, so status,
        # review and cancel were refused as "not addressed to this session".
        context = {
            "discussion_id": "disc-parent", "agent_type": "Codex",
            "dispatch_job_id": "job-2", "source_message_id": "msg-2",
        }
        http = mock.MagicMock(return_value={"success": True, "data": {}})
        identity = mock.MagicMock(side_effect=AssertionError("CLI identity must not be read"))
        calls = [
            (self.mod.call_task_exec_status, {"task_execution_id": "exec-1"}),
            (self.mod.call_task_exec_review, {
                "task_execution_id": "exec-1",
                "decision": {"version": 1, "task_ref": "KT-10", "decision": "approve"},
            }),
            (self.mod.call_task_exec_cancel, {"task_execution_id": "exec-1", "reason": "stuck"}),
            (self.mod.call_task_exec_resume, {"task_execution_id": "exec-1"}),
            (self.mod.call_task_exec_reassign, {
                "task_execution_id": "exec-1", "reason": "retry", "validations": [],
            }),
        ]
        with mock.patch.dict(os.environ, {"KRONN_ROOM_AGENT_CONTEXT": json.dumps(context)}), \
                mock.patch.object(self.mod, "_task_exec_identity", identity), \
                mock.patch.object(self.mod, "_http", http):
            for call, args in calls:
                call(args)
        self.assertEqual(len(http.call_args_list), len(calls))
        for recorded_call in http.call_args_list:
            body = recorded_call.args[2]
            self.assertEqual(body["room_agent"], context)
            self.assertNotIn("source_agent", body)
            self.assertNotIn("source_session_id", body)

    ROOM_AGENT_LIFECYCLE_CALLS = (
        ("agent_handover", {"run_id": "exec-1", "version": "v1"}),
        ("task_exec_status", {"task_execution_id": "exec-1"}),
        ("task_exec_review", {
            "task_execution_id": "exec-1",
            "decision": {"version": 1, "task_ref": "KT-10", "decision": "approve"},
        }),
        ("task_exec_cancel", {"task_execution_id": "exec-1", "reason": "stuck"}),
        ("task_exec_resume", {"task_execution_id": "exec-1"}),
        ("task_exec_reassign", {
            "task_execution_id": "exec-1", "reason": "retry", "validations": [],
        }),
    )

    def test_a_refused_room_agent_lifecycle_call_surfaces_the_opaque_refusal(self):
        # A room agent outside its own turn is refused by the backend. The bridge
        # must surface that refusal as is, never retry with the CLI identity.
        context = {
            "discussion_id": "disc-other", "agent_type": "Codex",
            "dispatch_job_id": "job-done", "source_message_id": "msg-3",
        }
        refusal = "execution not found or not addressed to this session"
        identity = mock.MagicMock(side_effect=AssertionError("CLI identity must not be read"))
        for tool, args in self.ROOM_AGENT_LIFECYCLE_CALLS:
            http = mock.MagicMock(return_value={"success": False, "error": refusal})
            with mock.patch.dict(os.environ, {"KRONN_ROOM_AGENT_CONTEXT": json.dumps(context)}), \
                    mock.patch.object(self.mod, "_task_exec_identity", identity), \
                    mock.patch.object(self.mod, "_http", http):
                with self.assertRaises(RuntimeError) as refused:
                    getattr(self.mod, f"call_{tool}")(args)
            self.assertIn(refusal, str(refused.exception), tool)
            self.assertEqual(http.call_count, 1, f"{tool}: no fallback retry")
            body = http.call_args.args[2]
            self.assertEqual(body["room_agent"], context, tool)
            self.assertNotIn("source_agent", body, tool)
            self.assertNotIn("source_session_id", body, tool)

    def test_an_incomplete_room_agent_context_fails_closed_on_every_lifecycle_call(self):
        for tool, args in self.ROOM_AGENT_LIFECYCLE_CALLS:
            http = mock.MagicMock()
            with mock.patch.dict(os.environ, {"KRONN_ROOM_AGENT_CONTEXT": json.dumps({"discussion_id": "disc-parent"})}), \
                    mock.patch.object(self.mod, "_http", http):
                with self.assertRaises(RuntimeError) as refused:
                    getattr(self.mod, f"call_{tool}")(args)
            self.assertIn("room agent context is incomplete", str(refused.exception), tool)
            http.assert_not_called()

    def test_an_incomplete_room_agent_context_fails_closed_before_http(self):
        http = mock.MagicMock()
        with mock.patch.dict(os.environ, {"KRONN_ROOM_AGENT_CONTEXT": json.dumps({"discussion_id": "disc-parent"})}), \
                mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as refused:
                self.mod.call_task_exec_prepare({
                    "task_reference": "KT-740",
                    "worker": {"kind": "agent", "agent_type": "Codex"},
                    "worker_scope_intent": "generic",
                })
        self.assertIn("room agent context is incomplete", str(refused.exception))
        http.assert_not_called()

    def test_agent_list_answers_outside_a_discussion_but_not_for_a_project(self):
        http = mock.MagicMock(return_value={"success": True, "data": {"workers": []}})
        unbound = mock.patch.object(self.mod, "_disc_id", side_effect=RuntimeError("no disc bound"))
        with unbound, mock.patch.object(self.mod, "_session_id_for_caller", return_value=""), \
             mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod.call_agent_list({}), {"workers": []})
            with self.assertRaisesRegex(RuntimeError, "no disc bound"):
                self.mod.call_agent_list({"project_id": "project-b"})
        http.assert_called_once_with("POST", "/api/orchestration/tool/workers", {
            "parent_discussion_id": "", "compact": True,
        })

    def test_agent_list_asks_for_the_details_only_when_told(self):
        http = mock.MagicMock(return_value={"success": True, "data": {"workers": []}})
        with mock.patch.object(self.mod, "_disc_id", return_value="d"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_agent_list({"detail": False})
            self.assertNotIn("detail", http.call_args.args[2])
            self.mod.call_agent_list({"detail": True})
            self.assertIs(http.call_args.args[2]["detail"], True)

    def test_model_list_forwards_the_filters_it_declares(self):
        declared = next(t for t in self.mod.TOOLS if t["name"] == "model_list")
        args = {"type": "chat", "free": True, "local": False, "usable": True,
                "query": "qwen 4", "limit": 5, "offset": 5, "refresh": True}
        self.assertEqual(set(args), set(declared["inputSchema"]["properties"]))
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {}}) as http:
            self.mod.call_model_list(args)
            self.mod.call_model_list({})
        self.assertEqual([c.args for c in http.call_args_list], [
            ("GET", "/api/models?type=chat&free=true&local=false&usable=true&query=qwen+4&limit=5&offset=5&refresh=true"),
            ("GET", "/api/models"),
        ])

    def test_review_request_forwards_what_it_declares_and_who_asks(self):
        declared = next(t for t in self.mod.TOOLS if t["name"] == "review_request")
        args = {"head": "work", "base": "main", "angle": "masking", "question": "why?",
                "reviewers": [{"target": "http:a", "model": "m"}], "review_id": "r", "wait_secs": 0}
        self.assertEqual(set(args), set(declared["inputSchema"]["properties"]))
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {}}) as http, \
             mock.patch.object(self.mod, "_disc_id", return_value="room 1"), \
             mock.patch.object(self.mod, "_session_id_for_caller", side_effect=["s1", None]):
            self.mod.call_review_request(args)
            self.mod.call_review_request({"review_id": "r"})
        self.assertEqual([c.args for c in http.call_args_list], [
            ("POST", "/api/discussions/room%201/reviews", {**args, "session_id": "s1"}),
            ("POST", "/api/discussions/room%201/reviews", {"review_id": "r"}),
        ])

    def test_agent_run_says_who_asks_and_a_task_launch_who_leads(self):
        declared = next(t for t in self.mod.TOOLS if t["name"] == "agent_run")
        ask = {"target": "http:a", "model": "m", "prompt": "why?", "wait_secs": 0,
               "idempotency_key": "k", "run_id": None}
        code = {"mode": "code", "target": "agent:codex", "task_reference": "KT-1",
                "base_rev": "main", "validations": []}
        self.assertEqual({*ask, *code}, set(declared["inputSchema"]["properties"]))
        leader = {"source_agent": "Codex", "source_session_id": "s2"}
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {}}) as http, \
             mock.patch.object(self.mod, "_disc_id", return_value="room 1"), \
             mock.patch.object(self.mod, "_require_fresh_bridge"), \
             mock.patch.object(self.mod, "_task_exec_principal", return_value=leader), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="s1"):
            self.mod.call_agent_run(ask)
            self.mod.call_agent_run(code)
            with self.assertRaises(RuntimeError):
                self.mod.call_agent_run({"prompt": "x", "session_id": "forged"})
        sent = {key: value for key, value in ask.items() if value is not None}
        path = "/api/discussions/room%201/agent-runs"
        self.assertEqual([c.args for c in http.call_args_list], [
            ("POST", path, {**sent, "session_id": "s1"}),
            ("POST", path, {**code, **leader}),
        ])

    def test_a_message_nobody_reads_returns_without_waiting(self):
        nobody = {"hint": "names nobody", "targets": [{"kind": "discussion_agent"}]}
        for extra, waits in [({"started_nobody": nobody}, 0), ({}, 1)]:
            posted = {"appended": 1, "last_sort_order": 1, **extra}
            with mock.patch.object(self.mod, "_post_room_message", return_value=posted), \
                 mock.patch.object(self.mod, "_wait_once", return_value={}) as wait:
                reply = self.mod.call_disc_append({"disc_id": "d", "content": "Hello?"})
            self.assertEqual(wait.call_count, waits)
            self.assertEqual(reply.get("started_nobody"), extra.get("started_nobody"))

    def test_stale_bridge_refuses_capability_mutations_before_http(self):
        self.mod._BRIDGE_SCRIPT_MTIME_AT_LOAD = 1.0
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        sensitive_calls = [
            (
                "task_exec_prepare",
                self.mod.call_task_exec_prepare,
                {"task_reference": "KT-1", "worker": {}},
            ),
            (
                "task_exec_launch",
                self.mod.call_task_exec_launch,
                {"task_reference": "KT-1", "worker": {}},
            ),
            (
                "task_exec_reassign",
                self.mod.call_task_exec_reassign,
                {"task_execution_id": "exec-1", "worker": {}, "reason": "fallback"},
            ),
            (
                "task_exec_accept_worker_offer",
                self.mod.call_task_exec_accept_worker_offer,
                {"offer_id": "offer-1"},
            ),
        ]
        with mock.patch.object(self.mod, "_http") as http:
            for tool_name, call, args in sensitive_calls:
                with self.subTest(tool_name=tool_name):
                    with self.assertRaises(RuntimeError) as refused:
                        call(args)
                    self.assertIn(tool_name, str(refused.exception))
                    self.assertIn("Reconnect", str(refused.exception))
            http.assert_not_called()

        info = self.mod.call_bridge_info({})
        self.assertTrue(info["stale"])
        self.assertNotEqual(
            info["script_sha256_at_load"], info["script_sha256_now"]
        )

    def test_stale_bridge_keeps_status_and_cancel_for_recovery(self):
        self.mod._BRIDGE_SCRIPT_MTIME_AT_LOAD = 1.0
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        http = mock.MagicMock(return_value={"success": True, "data": {"id": "exec-1"}})
        with mock.patch.object(
            self.mod,
            "_task_exec_identity",
            return_value=("Codex", "session-1"),
        ), mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_status({"task_execution_id": "exec-1"})
            self.mod.call_task_exec_cancel({
                "task_execution_id": "exec-1",
                "reason": "stop unsafe stale launch",
                "cleanup_policy": "preserve",
            })
        self.assertEqual(http.call_count, 2)

    def test_status_resume_cancel_and_reassign_forward_only_derived_identity(self):
        http = mock.MagicMock(return_value={"success": True, "data": {"execution": {"id": "e"}}})
        # KT-492 — the same flat MessageTarget shape agent_list hands back
        # verbatim, not the legacy {target, model, profile_id} envelope.
        selection = {"kind": "cli", "agent_type": "Codex", "cli_session_id": 7}
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
            mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_status({"task_execution_id": "exec-1"})
            self.mod.call_task_exec_status({"task_reference": "KT/324"})
            self.mod.call_task_exec_resume({"task_execution_id": "exec-1"})
            self.mod.call_task_exec_cancel({
                "task_execution_id": "exec-1", "reason": "stop",
                "cleanup_policy": "preserve",
            })
            self.mod.call_task_exec_reassign({
                "task_execution_id": "exec-1", "worker": selection,
                "reason": "provider unavailable",
            })
        identity = {"source_agent": "ClaudeCode", "source_session_id": "adhoc-live-a"}
        http.assert_has_calls([
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/status", identity),
            mock.call("POST", "/api/orchestration/tool/executions/KT%2F324/status", identity),
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/resume", identity),
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/cancel", {
                **identity, "reason": "stop", "cleanup_policy": "preserve",
            }),
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/reassign", {
                **identity, "worker": selection, "reason": "provider unavailable",
            }),
        ])

    def test_the_manual_states_how_a_validation_actually_runs(self):
        """KT-839 — validations were accepted at launch and refused at integration
        because nothing said they run without a shell. The manual now does."""
        manual = self.mod.TOOL_MANUALS["task_exec_prepare"]
        for fact in (
            "NOT through a shell",
            "ONE binary",
            "allowlisted",
            "`cd`",
            "`&&`",
            "`VAR=value`",
            "root of the execution's worktree",
            "pnpm --dir frontend exec tsc",
            "cargo test --manifest-path backend/Cargo.toml --target-dir",
            "`invalid_validations`",
            "`task_exec_reassign` with",
        ):
            with self.subTest(fact=fact):
                self.assertIn(fact, manual)
        # The launch page is the same manual, so the contract cannot be missed
        # by the agent that only reads the launch description.
        self.assertIs(self.mod.TOOL_MANUALS["task_exec_launch"], manual)

    def test_prepare_forwards_the_validations_it_is_asked_to_check(self):
        http = mock.MagicMock(return_value={"success": True, "data": {"launchable": False}})
        worker = {"kind": "discussion_agent", "agent_type": "Ollama"}
        validations = [{"command": "cd frontend && npx tsc -b"}]
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_prepare({
                "task_reference": "KT-839", "worker": worker,
                "worker_scope_intent": "generic", "validations": validations,
            })
        body = http.call_args.args[2]
        self.assertEqual(body["validations"], validations)
        schema = next(
            item for item in self.mod.TOOLS if item["name"] == "task_exec_prepare"
        )["inputSchema"]
        self.assertIn("validations", schema["properties"])
        self.assertNotIn("validations", schema["required"])

    def test_replacing_validations_is_a_reassign_change_not_a_tool_of_its_own(self):
        """KT-839 — every declaration is paid for on every session
        (`mcp_surface_budget.py`), so the principal's swap of an execution's gates
        rides `task_exec_reassign`: principal-only, reason-journaled, room and
        evidence kept. `task_exec_review` was the wrong home (its authorization
        admits a self-reviewing worker, and ReviewDecision v1 is a persisted
        contract); `task_exec_prepare` is documented as mutation-free."""
        tools = {item["name"]: item for item in self.mod.TOOLS}
        self.assertNotIn("task_exec_update_validations", tools)
        self.assertNotIn("task_exec_update_validations", self.mod.DISPATCH)
        schema = tools["task_exec_reassign"]["inputSchema"]
        self.assertIn("validations", schema["properties"])
        # `worker` is no longer always required: one of the two is.
        self.assertEqual(schema["required"], ["task_execution_id", "reason"])
        self.assertNotIn("source_agent", schema["properties"])
        self.assertNotIn("source_session_id", schema["properties"])
        manual = self.mod.TOOL_MANUALS["task_exec_reassign"]
        for fact in ("ONE change per call", "COMPLETE", "journaled", "Integrating", "campaign"):
            with self.subTest(fact=fact):
                self.assertIn(fact, manual)

    def test_reassign_replaces_the_gates_with_the_derived_identity(self):
        http = mock.MagicMock(return_value={"success": True, "data": {"changed": True}})
        fixed = [{"command": "pnpm --dir frontend exec tsc -b --pretty false"}]
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_reassign({
                "task_execution_id": "exec-1", "validations": fixed,
                "reason": "cd is not runnable",
            })
            # The empty set is a real request (drop every gate), not a missing one.
            self.mod.call_task_exec_reassign({
                "task_execution_id": "exec-1", "validations": [], "reason": "no gate",
            })
            worker = {"kind": "cli", "agent_type": "Codex", "cli_session_id": 7}
            for refused in (
                # one change per call: both, or neither
                {"task_execution_id": "exec-1", "worker": worker,
                 "validations": fixed, "reason": "r"},
                {"task_execution_id": "exec-1", "reason": "r"},
                # the rest of the contract
                {"validations": fixed, "reason": "r"},
                {"task_execution_id": "exec-1", "validations": fixed},
                {"task_execution_id": "exec-1", "validations": "cargo test", "reason": "r"},
            ):
                with self.subTest(refused=refused), self.assertRaises(RuntimeError):
                    self.mod.call_task_exec_reassign(refused)
        identity = {"source_agent": "ClaudeCode", "source_session_id": "adhoc-live-a"}
        self.assertEqual(http.call_count, 2)
        http.assert_has_calls([
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/reassign", {
                **identity, "validations": fixed, "reason": "cd is not runnable",
            }),
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/reassign", {
                **identity, "validations": [], "reason": "no gate",
            }),
        ])

    def test_max_review_rounds_is_forwarded_and_an_unknown_argument_is_refused(self):
        """KT-1345 — `max_review_rounds` rides prepare and launch; an argument the
        tool does not declare is refused, never silently dropped (`target_ref`
        used to be ignored and the base fell back to main)."""
        http = mock.MagicMock(return_value={"success": True, "data": {"launchable": True}})
        worker = {"kind": "discussion_agent", "agent_type": "Ollama"}
        base = {
            "task_reference": "KT-1345", "worker": worker,
            "worker_scope_intent": "generic",
        }
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_prepare({**base, "max_review_rounds": 8})
            self.mod.call_task_exec_launch({**base, "max_review_rounds": "unlimited"})
            self.mod.call_task_exec_launch(base)
            for call in (self.mod.call_task_exec_prepare, self.mod.call_task_exec_launch):
                with self.subTest(call=call.__name__), self.assertRaises(RuntimeError) as refused:
                    call({**base, "target_ref": "develop"})
                self.assertIn("target_ref", str(refused.exception))
                self.assertIn("max_review_rounds", str(refused.exception))
            with self.assertRaises(RuntimeError):
                self.mod.call_task_exec_reassign({
                    "task_execution_id": "exec-1", "reason": "r", "target_ref": "x",
                    "extend_review_rounds": 2,
                })
        bodies = [call.args[2] for call in http.call_args_list]
        self.assertEqual(len(bodies), 3, "a refused call never reaches the backend")
        self.assertEqual(bodies[0]["max_review_rounds"], 8)
        self.assertEqual(bodies[1]["max_review_rounds"], "unlimited")
        self.assertNotIn("max_review_rounds", bodies[2])
        tools = {item["name"]: item for item in self.mod.TOOLS}
        for name in ("task_exec_prepare", "task_exec_launch"):
            schema = tools[name]["inputSchema"]
            self.assertIn("max_review_rounds", schema["properties"])
            self.assertNotIn("max_review_rounds", schema["required"])
        manual = self.mod.TOOL_MANUALS["task_exec_prepare"]
        for fact in ("Settings > Workers", "\"unlimited\"", "default_max_review_rounds", "extend_review_rounds"):
            with self.subTest(fact=fact):
                self.assertIn(fact, manual)

    def test_quota_fallback_agents_is_the_launch_opt_in_and_is_forwarded_only_when_given(self):
        """KT-1564 — a provider fallback on quota is its own explicit opt-in:
        `task_exec_launch` carries it to the backend, an absent argument sends
        nothing (never falls back), and `task_exec_prepare` does not take it."""
        http = mock.MagicMock(return_value={"success": True, "data": {"launchable": True}})
        worker = {"kind": "discussion_agent", "agent_type": "Ollama"}
        base = {
            "task_reference": "KT-1564", "worker": worker,
            "worker_scope_intent": "generic",
        }
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_launch({**base, "quota_fallback_agents": ["Codex"]})
            self.mod.call_task_exec_launch(base)
            with self.assertRaises(RuntimeError) as refused:
                self.mod.call_task_exec_prepare({**base, "quota_fallback_agents": ["Codex"]})
            self.assertIn("quota_fallback_agents", str(refused.exception))
        bodies = [call.args[2] for call in http.call_args_list]
        self.assertEqual(len(bodies), 2, "a refused call never reaches the backend")
        self.assertEqual(bodies[0]["quota_fallback_agents"], ["Codex"])
        self.assertNotIn("quota_fallback_agents", bodies[1])
        tools = {item["name"]: item for item in self.mod.TOOLS}
        launch = tools["task_exec_launch"]["inputSchema"]
        self.assertIn("quota_fallback_agents", launch["properties"])
        self.assertNotIn("quota_fallback_agents", launch["required"])
        self.assertNotIn("quota_fallback_agents", tools["task_exec_prepare"]["inputSchema"]["properties"])

    def test_an_explicit_null_review_limit_reaches_the_backend_to_be_refused(self):
        """KT-1345 — absent means the Settings > Workers default; `null` is not
        « absent », so it is forwarded (the backend refuses it) instead of being
        dropped and quietly defaulted."""
        http = mock.MagicMock(return_value={"success": True, "data": {}})
        base = {
            "task_reference": "KT-1345",
            "worker": {"kind": "discussion_agent", "agent_type": "Ollama"},
            "worker_scope_intent": "generic",
        }
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            for call in (self.mod.call_task_exec_prepare, self.mod.call_task_exec_launch):
                with self.subTest(call=call.__name__):
                    http.reset_mock()
                    call({**base, "max_review_rounds": None})
                    body = http.call_args.args[2]
                    self.assertIn("max_review_rounds", body)
                    self.assertIsNone(body["max_review_rounds"])
                    http.reset_mock()
                    call(base)
                    self.assertNotIn("max_review_rounds", http.call_args.args[2])

    def test_extending_the_review_limit_is_a_reassign_change(self):
        """KT-1345 — raising an execution's limit rides `task_exec_reassign` (one
        change per call, reason journaled) instead of a tool of its own."""
        http = mock.MagicMock(return_value={"success": True, "data": {"max_review_rounds": 7}})
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_reassign({
                "task_execution_id": "exec-1", "extend_review_rounds": 2,
                "reason": "real bugs remain",
            })
            self.mod.call_task_exec_reassign({
                "task_execution_id": "exec-1", "extend_review_rounds": "unlimited",
                "reason": "keep going",
            })
            worker = {"kind": "cli", "agent_type": "Codex", "cli_session_id": 7}
            for refused in (
                {"task_execution_id": "exec-1", "worker": worker,
                 "extend_review_rounds": 2, "reason": "r"},
                {"task_execution_id": "exec-1", "validations": [],
                 "extend_review_rounds": 2, "reason": "r"},
                {"task_execution_id": "exec-1", "extend_review_rounds": 2},
            ):
                with self.subTest(refused=refused), self.assertRaises(RuntimeError):
                    self.mod.call_task_exec_reassign(refused)
        identity = {"source_agent": "ClaudeCode", "source_session_id": "adhoc-live-a"}
        self.assertEqual(http.call_count, 2)
        http.assert_has_calls([
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/reassign", {
                **identity, "extend_review_rounds": 2, "reason": "real bugs remain",
            }),
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/reassign", {
                **identity, "extend_review_rounds": "unlimited", "reason": "keep going",
            }),
        ])
        schema = next(
            item for item in self.mod.TOOLS if item["name"] == "task_exec_reassign"
        )["inputSchema"]
        self.assertIn("extend_review_rounds", schema["properties"])
        self.assertIn("`extend_review_rounds`", self.mod.TOOL_MANUALS["task_exec_reassign"])

    def test_stale_bridge_refuses_a_validations_swap_before_http(self):
        self.mod._BRIDGE_SCRIPT_MTIME_AT_LOAD = 1.0
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        with mock.patch.object(self.mod, "_http") as http:
            with self.assertRaises(RuntimeError) as refused:
                self.mod.call_task_exec_reassign({
                    "task_execution_id": "exec-1", "validations": [], "reason": "r",
                })
            self.assertIn("Reconnect", str(refused.exception))
            http.assert_not_called()

    def test_status_forwards_a_bounded_wait_and_refuses_unknown_statuses(self):
        """KT-790 — `wait_for` and `timeout_secs` reach the backend, which bounds
        the wait; a misspelt status fails here rather than waiting for nothing."""
        http = mock.MagicMock(return_value={"success": True, "data": {
            "lineage": {"execution": {"status": "AwaitingReview"}},
            "wait": {"matched": True, "timed_out": False, "waited_ms": 1200},
        }})
        with mock.patch.object(
            self.mod, "_task_exec_identity", return_value=("Codex", "session-1"),
        ), mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_task_exec_status({
                "task_execution_id": "exec-1",
                "wait_for": ["AwaitingReview", "Done", "Blocked"],
                "timeout_secs": 90,
            })
            self.assertTrue(result["wait"]["matched"])
            for bad in (
                {"wait_for": ["awaiting_review"]},
                {"wait_for": []},
                {"wait_for": "Done"},
                {"timeout_secs": 0},
                {"timeout_secs": True},
            ):
                with self.subTest(args=bad), self.assertRaises(RuntimeError):
                    self.mod.call_task_exec_status({"task_execution_id": "exec-1", **bad})
        http.assert_called_once_with(
            "POST", "/api/orchestration/tool/executions/exec-1/status", {
                "source_agent": "Codex",
                "source_session_id": "session-1",
                "wait_for": ["AwaitingReview", "Done", "Blocked"],
                "timeout_secs": 90,
            },
        )
        schema = next(
            tool["inputSchema"]["properties"] for tool in self.mod.TOOLS
            if tool["name"] == "task_exec_status"
        )
        self.assertIn("wait_for", schema)
        self.assertIn("timeout_secs", schema)

    def test_status_forwards_the_compact_view_without_rewriting_its_next_action(self):
        """KT-791 — the compact projection carries the backend's own `next_action`;
        the full-view resume heuristic must not run on it."""
        compact = {
            "id": "exec-1", "status": "AwaitingReview", "attempt": 1,
            "next_action": {"tool": "task_exec_review", "reason": "review"},
        }
        http = mock.MagicMock(return_value={"success": True, "data": compact})
        with mock.patch.object(
            self.mod, "_task_exec_identity", return_value=("Codex", "session-1"),
        ), mock.patch.object(self.mod, "_http", http):
            self.assertEqual(
                self.mod.call_task_exec_status({"task_execution_id": "exec-1", "view": "compact"}),
                compact,
            )
            with self.assertRaises(RuntimeError):
                self.mod.call_task_exec_status({"task_execution_id": "exec-1", "view": "tiny"})
        http.assert_called_once_with(
            "POST", "/api/orchestration/tool/executions/exec-1/status", {
                "source_agent": "Codex", "source_session_id": "session-1", "view": "compact",
            },
        )
        reassign = next(tool for tool in self.mod.TOOLS if tool["name"] == "task_exec_reassign")
        self.assertIn("awaiting-review", reassign["description"])
        self.assertIn("AwaitingReview", self.mod.TOOL_MANUALS["task_exec_reassign"])

    def test_task_exec_status_preserves_run_and_respects_the_readers_authority(self):
        run = {"run_id": "exec-1", "state": "blocked", "next_call": None,
               "reason": "The parent controls this run."}
        full = {"lineage": {"execution": {"id": "exec-1", "status": "Blocked",
                                           "blocked_from_status": "Applying"}}, "run": run}
        http = mock.MagicMock(side_effect=[{"success": True, "data": body}
                                           for body in (run, full)])
        with mock.patch.object(
            self.mod, "_task_exec_identity", return_value=("Codex", "session-1"),
        ), mock.patch.object(self.mod, "_http", http):
            args = {"task_execution_id": "exec-1", "view": "run",
                    "wait_for": ["Blocked"], "timeout_secs": 2}
            self.assertEqual(self.mod.call_task_exec_status(args), run)
            self.assertEqual(http.call_args.args[2], {
                "source_agent": "Codex", "source_session_id": "session-1",
                "view": "run", "wait_for": ["Blocked"], "timeout_secs": 2,
            })
            self.assertNotIn("next_action", self.mod.call_task_exec_status(
                {"task_execution_id": "exec-1"}))

    def test_agent_handover_binds_the_caller_and_forwards_the_observed_version(self):
        target = {"kind": "cli", "agent_type": "Codex", "cli_session_id": 42}
        args = {"run_id": "exec-1", "version": "v1", "to": target}
        http = mock.MagicMock(return_value={"success": True, "data": {"changed": True}})
        with mock.patch.object(
            self.mod, "_task_exec_identity", return_value=("Codex", "session-1"),
        ), mock.patch.object(self.mod, "_http", http):
            self.assertTrue(self.mod.call_agent_handover(args)["changed"])
            with self.assertRaises(RuntimeError):
                self.mod.call_agent_handover({**args, "source_session_id": "forged"})
        http.assert_called_once_with(
            "POST", "/api/orchestration/tool/executions/exec-1/handover", {
                "source_agent": "Codex", "source_session_id": "session-1", "version": "v1", "to": target,
            },
        )

    def test_task_exec_reassign_accepts_every_message_target_kind_from_agent_list(self):
        """KT-492 — `worker` is the flat MessageTarget object copied verbatim
        from `agent_list`, for every transport it can report: an HTTP provider
        (discussion_agent), a punctual host CLI (agent) and an exact joined CLI
        session (cli)."""
        http = mock.MagicMock(return_value={"success": True, "data": {"execution": {"id": "e"}}})
        workers = [
            {"kind": "discussion_agent", "agent_type": "Ollama"},
            {"kind": "agent", "agent_type": "Codex"},
            {"kind": "cli", "agent_type": "ClaudeCode", "cli_session_id": 11},
        ]
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
            mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            for worker in workers:
                with self.subTest(kind=worker["kind"]):
                    self.mod.call_task_exec_reassign({
                        "task_execution_id": "exec-1", "worker": worker,
                        "reason": "swap worker",
                    })
        identity = {"source_agent": "ClaudeCode", "source_session_id": "adhoc-live-a"}
        http.assert_has_calls([
            mock.call("POST", "/api/orchestration/tool/executions/exec-1/reassign", {
                **identity, "worker": worker, "reason": "swap worker",
            })
            for worker in workers
        ])

    def test_task_exec_reassign_refuses_the_legacy_campaign_worker_selection_envelope(self):
        """The internal backend envelope `{target, model, profile_id}` must be
        refused with a typed, actionable bridge error before any HTTP call —
        not a raw 422 from the backend's deserializer."""
        http = mock.MagicMock()
        legacy = {
            "target": {"kind": "discussion_agent", "agent_type": "Ollama"},
            "model": None,
            "profile_id": None,
        }
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
            mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as refused:
                self.mod.call_task_exec_reassign({
                    "task_execution_id": "exec-1", "worker": legacy,
                    "reason": "provider unavailable",
                })
        self.assertIn("flat MessageTarget", str(refused.exception))
        self.assertIn("agent_list", str(refused.exception))
        http.assert_not_called()

    def test_status_advertises_resume_only_for_resumable_integration_holds(self):
        identity = {"source_agent": "Codex", "source_session_id": "session-1"}
        cases = [
            ({
                "lineage": {"execution": {
                    "status": "Blocked", "blocked_from_status": "Applying",
                    "interrupted_from_status": None,
                }},
            }, True),
            ({
                "lineage": {"execution": {
                    "status": "Interrupted", "blocked_from_status": "Applying",
                    "interrupted_from_status": "Blocked",
                }},
            }, True),
            ({
                "lineage": {"execution": {
                    "status": "Blocked", "blocked_from_status": "Provisioning",
                    "interrupted_from_status": None,
                }},
            }, False),
            ({
                "lineage": {"execution": {
                    "status": "AwaitingReview", "blocked_from_status": None,
                    "interrupted_from_status": None,
                }},
            }, False),
            ({
                "lineage": {"execution": {
                    "status": "Interrupted", "blocked_from_status": None,
                    "interrupted_from_status": "Integrating",
                }},
                "recovery": {"pending": True, "recovery_action": "rebuild_candidate"},
            }, True),
            ({
                "lineage": {"execution": {
                    "status": "Interrupted", "blocked_from_status": None,
                    "interrupted_from_status": "Integrating",
                }},
                "recovery": {"pending": False, "recovery_action": "rebuild_candidate"},
            }, False),
            ({
                "lineage": {"execution": {
                    "status": "Interrupted", "blocked_from_status": None,
                    "interrupted_from_status": "Working",
                }},
                "recovery": {"pending": True, "recovery_action": "resume_worker"},
            }, False),
            ({
                "lineage": {"execution": {
                    "status": "Approved", "blocked_from_status": None,
                    "interrupted_from_status": None,
                    "blocked_reason_code": "integration_refused",
                }},
            }, True),
            ({
                "lineage": {"execution": {
                    "status": "Approved", "blocked_from_status": None,
                    "interrupted_from_status": None, "blocked_reason_code": None,
                }},
            }, False),
        ]
        with mock.patch.object(
            self.mod, "_task_exec_identity", return_value=("Codex", "session-1"),
        ):
            for payload, expected in cases:
                with self.subTest(payload=payload):
                    with mock.patch.object(self.mod, "_http", return_value={
                        "success": True, "data": payload,
                    }) as http:
                        result = self.mod.call_task_exec_status({
                            "task_execution_id": "exec-1",
                        })
                    self.assertEqual("next_action" in result, expected)
                    if expected:
                        self.assertEqual(
                            result["next_action"]["tool"], "task_exec_resume",
                        )
                    http.assert_called_once_with(
                        "POST", "/api/orchestration/tool/executions/exec-1/status", identity,
                    )

    def test_deliver_and_review_use_the_live_session_like_the_rest_of_the_family(self):
        """KT-378 follow-up — the fix originally reached only five of eight tools.

        `deliver` and `review` are party-scoped exactly like `status` and
        `cancel`: the backend checks them against `discussion_sessions`, whose
        row carries the LIVE identity. Leaving them on the durable `cli-*` id
        made a perfectly resumed worker look absent — and they sit on the second
        half of the pilot's path, after a worktree has already been provisioned.
        """
        http = mock.MagicMock(return_value={"success": True, "data": {"execution": {"id": "e"}}})
        manifest = {"version": "DeliveryManifest v1", "summary": "docs only"}
        decision = {"version": "ReviewDecision v1", "verdict": "approve"}
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="cli-durable-a"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_deliver({
                "task_execution_id": "exec-1", "manifest": manifest,
            })
            self.mod.call_task_exec_review({
                "task_execution_id": "exec-1", "decision": decision,
            })

        for call in http.call_args_list:
            body = call.args[2]
            self.assertEqual(
                body["source_session_id"], "adhoc-live-a",
                f"{call.args[1]} must authorize with the live room session",
            )
            self.assertNotEqual(
                body["source_session_id"], "cli-durable-a",
                f"{call.args[1]} still sends the durable id — a resumed worker reads as absent",
            )

    def test_accepting_an_offer_sends_distinct_live_and_durable_identities(self):
        """Acceptance proves the exact live target and moves its durable link."""
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {"child_discussion_id": "disc-child", "execution": {"id": "e"}},
        })
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-live-a"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="cli-durable-a"), \
             mock.patch.object(self.mod, "_read_binding", return_value={"resume_token": "resume-a"}), \
             mock.patch.object(self.mod, "_set_current_disc_id"), \
             mock.patch.object(self.mod, "_set_read_cursor"), \
             mock.patch.object(self.mod, "_read_cursor", return_value=-1), \
             mock.patch.object(self.mod, "_write_binding"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_task_exec_accept_worker_offer({"offer_id": "offer-1"})

        self.assertTrue(http.call_args_list, "the accept call must reach the backend")
        body = http.call_args_list[0].args[2]
        self.assertEqual(
            body["source_session_id"], "adhoc-live-a",
            "the exact active session must authorize the targeted offer",
        )
        self.assertEqual(
            body["source_binding_session_id"], "cli-durable-a",
            "the durable room binding must be transferred independently",
        )

    def test_lifecycle_tools_degrade_explicitly_without_an_active_session(self):
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Ollama"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value=None), \
             mock.patch.object(self.mod, "_http") as http:
            with self.assertRaises(RuntimeError) as error:
                self.mod.call_task_exec_status({"task_execution_id": "exec-1"})
        self.assertIn("join or resume", str(error.exception))
        http.assert_not_called()


class WorkflowStepRoomTests(unittest.TestCase):
    """KT-793 — a workflow Agent step with a room joins it through the runner's
    environment capability before its first tool, then acts as that session."""

    CONTEXT = {
        "discussion_id": "room-793", "run_id": "run-793",
        "step_key": "orchestrate", "capability": "kr-step-secret",
    }

    def setUp(self):
        self.mod = _load_module()
        self.env = mock.patch.dict(os.environ, {
            "KRONN_WORKFLOW_STEP_CONTEXT": json.dumps(self.CONTEXT),
            "KRONN_DISCUSSION_ID": "room-793",
        })
        self.env.start()
        self.addCleanup(self.env.stop)
        for name, value in (
            ("_agent_type_for_session", "ClaudeCode"),
            ("_session_id_for_caller", "adhoc-step-1"),
            ("_room_peek_for_tool_result", None),
        ):
            patcher = mock.patch.object(self.mod, name, return_value=value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def _call(self, name, arguments, rid=1):
        response = self.mod._handle({
            "jsonrpc": "2.0", "id": rid, "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        })
        return response["result"]

    @staticmethod
    def _backend(method, path, body=None):
        if path == "/api/discussions/workflow-step-join":
            return {"success": True, "data": {
                "disc_id": body["workflow_step"]["discussion_id"], "session_pk": 7,
                "self_alias": "@claude-cli-2", "repinned_executions": 0,
            }}
        if path == "/api/orchestration/tool/prepare":
            return {"success": True, "data": {"launchable": True}}
        return {"success": True, "data": {"left": True}}

    def test_prepare_needs_no_disc_join_the_bridge_joins_with_the_step_capability(self):
        http = mock.MagicMock(side_effect=self._backend)
        worker = {"kind": "agent", "agent_type": "Codex"}
        with mock.patch.object(self.mod, "_http", http):
            first = self._call("task_exec_prepare", {
                "task_reference": "KT-793", "worker": worker, "worker_scope_intent": "generic",
            })
            self._call("task_exec_prepare", {
                "task_reference": "KT-793", "worker": worker, "worker_scope_intent": "generic",
            }, rid=2)
        self.assertNotIn("isError", first)
        paths = [recorded.args[1] for recorded in http.call_args_list]
        self.assertEqual(paths, [
            "/api/discussions/workflow-step-join",
            "/api/orchestration/tool/prepare",
            "/api/orchestration/tool/prepare",
        ], "one join, before the first tool only")
        join_body = http.call_args_list[0].args[2]
        self.assertEqual(join_body, {
            "workflow_step": self.CONTEXT,
            "agent_type": "ClaudeCode",
            "session_id": "adhoc-step-1",
        })
        prepare_body = http.call_args_list[1].args[2]
        self.assertEqual(prepare_body["parent_discussion_id"], "room-793")
        self.assertEqual(prepare_body["source_agent"], "ClaudeCode")
        self.assertEqual(prepare_body["source_session_id"], "adhoc-step-1")
        self.assertNotIn("workflow_step", prepare_body)
        self.assertNotIn("room_agent", prepare_body)
        result = json.loads(first["content"][0]["text"])
        self.assertEqual(result["kronn_room_joined"], {
            "disc_id": "room-793", "self_alias": "@claude-cli-2",
        })
        self.assertNotIn("kr-step-secret", first["content"][0]["text"])

    def test_an_incomplete_capability_fails_closed_before_any_request(self):
        http = mock.MagicMock(side_effect=self._backend)
        with mock.patch.dict(os.environ, {
            "KRONN_WORKFLOW_STEP_CONTEXT": json.dumps({"discussion_id": "room-793"}),
        }), mock.patch.object(self.mod, "_http", http):
            result = self._call("disc_meta", {})
        self.assertTrue(result["isError"])
        self.assertIn("workflow step context is incomplete", result["content"][0]["text"])
        http.assert_not_called()

    def test_a_join_to_another_room_is_refused(self):
        def elsewhere(method, path, body=None):
            return {"success": True, "data": {"disc_id": "room-other", "session_pk": 7}}
        with mock.patch.object(self.mod, "_http", mock.MagicMock(side_effect=elsewhere)):
            result = self._call("disc_meta", {})
        self.assertTrue(result["isError"])
        self.assertIn("another room", result["content"][0]["text"])
        self.assertIsNone(self.mod._WORKFLOW_STEP_MEMBERSHIP["state"])

    def test_after_disc_leave_the_step_stays_out_of_the_room(self):
        http = mock.MagicMock(side_effect=self._backend)
        with mock.patch.object(self.mod, "_http", http):
            self._call("disc_leave", {})
            self._call("disc_leave", {}, rid=2)
        paths = [recorded.args[1] for recorded in http.call_args_list]
        self.assertEqual(paths.count("/api/discussions/workflow-step-join"), 1)
        self.assertEqual(self.mod._WORKFLOW_STEP_MEMBERSHIP["state"], "left")

    def test_a_spawned_worker_never_uses_a_step_capability(self):
        worker_context = {
            "execution_id": "exec-a", "discussion_id": "disc-child",
            "agent_type": "Codex", "dispatch_job_id": "job", "source_message_id": "msg",
        }
        http = mock.MagicMock(return_value={"success": True, "data": {"execution": {}}})
        with mock.patch.dict(os.environ, {
            self.mod._TASK_WORKER_CONTEXT_ENV: json.dumps(worker_context),
        }), mock.patch.object(self.mod, "_http", http):
            self._call("task_exec_status", {})
        paths = [recorded.args[1] for recorded in http.call_args_list]
        self.assertNotIn("/api/discussions/workflow-step-join", paths)

    def test_no_tool_input_schema_can_carry_the_capability(self):
        def property_names(schema):
            if isinstance(schema, dict):
                for key, value in schema.items():
                    if key == "properties" and isinstance(value, dict):
                        yield from value
                    yield from property_names(value)
            elif isinstance(schema, list):
                for item in schema:
                    yield from property_names(item)
        for tool in self.mod.TOOLS:
            names = set(property_names(tool["inputSchema"]))
            self.assertNotIn("workflow_step", names, tool["name"])
            self.assertNotIn("capability", names, tool["name"])


class TaskExecAcceptWorkerOfferTests(unittest.TestCase):
    """The CLI-worker accept tool derives identity while preserving the principal room."""

    def setUp(self):
        self.mod = _load_module()

    def test_schema_takes_only_offer_id_identity_is_server_derived(self):
        tool = next(
            item for item in self.mod.TOOLS
            if item["name"] == "task_exec_accept_worker_offer"
        )
        self.assertEqual(tool["inputSchema"]["required"], ["offer_id"])
        props = tool["inputSchema"]["properties"]
        # The caller must NOT be able to name a session — identity is server-derived.
        self.assertNotIn("source_session_id", props)
        self.assertNotIn("cli_session_id", props)
        self.assertNotIn("source_agent", props)

    def test_accept_derives_identity_and_preserves_principal_room(self):
        self.mod._set_current_disc_id("disc-origin")
        self.mod._set_read_cursor("disc-origin", 19)
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "child_discussion_id": "disc-child",
                "execution": {"id": "exec-1"},
                "worker_instructions": "Implement the bounded task.",
            },
        })
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="live-sess-a"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="sess-a"), \
             mock.patch.object(self.mod, "_write_binding") as write_binding, \
             mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_task_exec_accept_worker_offer({"offer_id": "offer-9"})

        # The model sent only offer_id. The bridge independently derived the
        # exact live target identity and its durable room binding.
        http.assert_called_once_with("POST", "/api/orchestration/accept-offer", {
            "offer_id": "offer-9",
            "source_agent": "ClaudeCode",
            "source_session_id": "live-sess-a",
            "source_binding_session_id": "sess-a",
        })
        self.assertEqual(result["child_discussion_id"], "disc-child")
        self.assertEqual(result["worker_instructions"], "Implement the bounded task.")
        self.assertEqual(result["local_room_preserved"], "disc-origin")
        self.assertEqual(self.mod._CURRENT_DISC_ID, "disc-origin")
        self.assertEqual(self.mod._read_cursor("disc-origin"), 19)
        self.assertIsNone(self.mod._read_cursor("disc-child"))
        write_binding.assert_not_called()

    def test_accept_requires_offer_id(self):
        with mock.patch.object(self.mod, "_http") as http:
            with self.assertRaises(RuntimeError) as empty:
                self.mod.call_task_exec_accept_worker_offer({})
            self.assertIn("offer_id is required", str(empty.exception))
        http.assert_not_called()

    def test_accept_then_bridge_reload_finds_the_principal_room(self):
        with tempfile.TemporaryDirectory() as directory:
            binding_path = os.path.join(directory, "binding.json")
            self.mod._BINDING_DIR = directory
            self.mod._BINDING_PATH_CACHE["computed"] = True
            self.mod._BINDING_PATH_CACHE["path"] = binding_path
            self.mod._set_current_disc_id("disc-principal")
            self.mod._write_binding(
                "disc-principal",
                "kr-resume-principal",
                agent_type="Codex",
                last_read_sort_order=23,
            )
            accepted = {
                "success": True,
                "data": {
                    "child_discussion_id": "disc-child",
                    "execution": {"id": "exec-1"},
                    "worker_instructions": "Do the task.",
                },
            }
            with mock.patch.object(self.mod, "_require_fresh_bridge"), \
                 mock.patch.object(self.mod, "_task_exec_identity", return_value=("Codex", "live")), \
                 mock.patch.object(self.mod, "_durable_session_id", return_value="cli-stable"), \
                 mock.patch.object(self.mod, "_http", return_value=accepted):
                self.mod.call_task_exec_accept_worker_offer({"offer_id": "offer-1"})

            reloaded = _load_module()
            reloaded._CURRENT_DISC_ID = None
            reloaded._BINDING_DIR = directory
            reloaded._BINDING_PATH_CACHE["computed"] = True
            reloaded._BINDING_PATH_CACHE["path"] = binding_path

            def respond(method, path, body=None):
                if path.startswith("/api/disc/find_by_session"):
                    return {"success": True, "data": {"disc_id": "disc-principal"}}
                if path == "/api/discussions/peer-resume":
                    return {"success": True, "data": {
                        "disc_id": "disc-principal", "session_pk": 1,
                        "resume_token": body["next_resume_token"],
                    }}
                if path == "/api/disc/link":
                    return {"success": True, "data": True}
                raise AssertionError(f"unexpected call {method} {path}")

            with mock.patch.object(reloaded, "_durable_session_id", return_value="cli-stable"), \
                 mock.patch.object(reloaded, "_agent_type_for_session", return_value="Codex"), \
                 mock.patch.object(reloaded, "_http", side_effect=respond):
                found = reloaded.call_disc_find_by_session({})

            self.assertEqual(found["disc_id"], "disc-principal")
            self.assertEqual(reloaded._CURRENT_DISC_ID, "disc-principal")
            self.assertEqual(reloaded._read_cursor("disc-principal"), 23)

    def test_refused_offer_surfaces_opaque_reason_without_rebinding(self):
        self.mod._set_current_disc_id("disc-origin")
        http = mock.MagicMock(return_value={
            "success": False,
            "error": "offer not found or not addressed to this session",
            "error_code": "not_found",
        })
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="live-sess-a"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="sess-a"), \
             mock.patch.object(
                 self.mod, "_read_binding",
                 return_value={"disc_id": "disc-origin", "resume_token": "kr-resume-x"},
             ), \
             mock.patch.object(self.mod, "_write_binding") as write_binding, \
             mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as refused:
                self.mod.call_task_exec_accept_worker_offer({"offer_id": "ghost"})
        self.assertIn("not found or not addressed", str(refused.exception))
        # No rebind on refusal: still bound to the origin, no durable write.
        self.assertEqual(self.mod._CURRENT_DISC_ID, "disc-origin")
        write_binding.assert_not_called()


class TaskExecDeliverTests(unittest.TestCase):
    """The worker deliver tool derives identity and preserves the principal room."""

    def setUp(self):
        self.mod = _load_module()

    def _spawned_context(self):
        return {
            "execution_id": "exec-a",
            "discussion_id": "disc-child-a",
            "agent_type": "Codex",
            "dispatch_job_id": "dispatch-a",
            "source_message_id": "trigger-a",
        }

    def test_schema_takes_execution_and_manifest_identity_is_server_derived(self):
        tool = next(
            item for item in self.mod.TOOLS if item["name"] == "task_exec_deliver"
        )
        self.assertEqual(
            tool["inputSchema"]["required"], ["task_execution_id", "manifest"]
        )
        props = tool["inputSchema"]["properties"]
        # The caller must NOT be able to name a session — identity is server-derived.
        self.assertNotIn("source_session_id", props)
        self.assertNotIn("cli_session_id", props)
        self.assertNotIn("source_agent", props)

    def test_manifest_description_names_every_field_the_backend_requires(self):
        """KT-1262 — `tests_executed` is required of a spawned worker since
        KT-1246 and was missing from the field list. The fields below mirror
        `delivery_manifest_v1_schema` (a Rust test pins that schema to the same
        list), so a field the backend learns to require is named here too."""
        tool = next(
            item for item in self.mod.TOOLS if item["name"] == "task_exec_deliver"
        )
        text = tool["inputSchema"]["properties"]["manifest"]["description"]
        for field in (
            "version", "task_ref", "head_sha", "files_touched", "tests",
            "dod_status", "docs", "migrations", "risks", "limitations",
            "summary", "tests_executed",
        ):
            self.assertIn(field, text)
        self.assertIn('"1" (string)', text)

    def test_deliver_derives_identity_and_posts_the_manifest(self):
        self.mod._set_current_disc_id("disc-parent")
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "review_discussion_id": "disc-parent",
                "execution": {"id": "exec-1", "status": "AwaitingReview"},
            },
        })
        manifest = {"version": "1", "task_ref": "KT-319", "head_sha": "abcdef1234567"}
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="sess-a"), \
             mock.patch.object(self.mod, "_write_binding") as write_binding, \
             mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_task_exec_deliver({
                "task_execution_id": "exec-1",
                "manifest": manifest,
            })

        # The caller sent ONLY the execution id + manifest + this bridge's own durable
        # pair — never a session id from the model.
        http.assert_called_once_with("POST", "/api/orchestration/deliver", {
            "task_execution_id": "exec-1",
            "manifest": manifest,
            "source_agent": "ClaudeCode",
            "source_session_id": "sess-a",
        })
        self.assertEqual(result["review_discussion_id"], "disc-parent")
        # Deliver does not move the execution-scoped worker out of its principal room.
        self.assertEqual(self.mod._CURRENT_DISC_ID, "disc-parent")
        write_binding.assert_not_called()

    def test_spawned_worker_catalogue_is_exact_status_commit_delivery_surface(self):
        encoded = json.dumps(self._spawned_context())
        with mock.patch.dict(
            os.environ, {self.mod._TASK_WORKER_CONTEXT_ENV: encoded}, clear=False
        ):
            tools = self.mod._visible_tools()
            listed = self.mod._handle({
                "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {},
            })
            initialized = self.mod._handle({
                "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {},
            })

        self.assertEqual(
            [tool["name"] for tool in tools],
            ["task_exec_status", "task_exec_commit", "task_exec_deliver"],
        )
        self.assertEqual(listed["result"]["tools"], tools)
        by_name = {tool["name"]: tool for tool in tools}
        status_schema = by_name["task_exec_status"]["inputSchema"]
        self.assertFalse(status_schema["additionalProperties"])
        self.assertEqual(status_schema["properties"], {})
        commit_schema = by_name["task_exec_commit"]["inputSchema"]
        self.assertFalse(commit_schema["additionalProperties"])
        self.assertEqual(commit_schema["required"], ["files", "message"])
        self.assertEqual(set(commit_schema["properties"]), {"files", "message"})
        for forbidden in [
            "task_execution_id", "workspace", "workspace_id", "repository",
            "branch", "ref", "amend", "push", "spawned_agent",
        ]:
            self.assertNotIn(forbidden, commit_schema["properties"])

        schema = by_name["task_exec_deliver"]["inputSchema"]
        self.assertEqual(schema["required"], ["manifest"])
        self.assertEqual(set(schema["properties"]), {"manifest"})
        projected = schema["properties"]["manifest"]
        self.assertEqual(
            projected["required"],
            [
                "tests", "dod_status", "docs", "migrations", "risks",
                "limitations", "summary", "tests_executed",
            ],
        )
        self.assertEqual(
            projected["properties"]["tests_executed"]["required"],
            ["executed", "which"],
        )
        # KT-1262 — the property is declared in the TOOLS literal, which the MCP
        # surface budget measures; the projection only reuses it.
        declared = next(
            item for item in self.mod.TOOLS if item["name"] == "task_exec_deliver"
        )["inputSchema"]["properties"]["manifest"]["properties"]["tests_executed"]
        self.assertEqual(projected["properties"]["tests_executed"], declared)
        self.assertNotIn("head_sha", projected["properties"])
        self.assertNotIn("task_ref", projected["properties"])
        self.assertNotIn(
            "dod_id",
            projected["properties"]["dod_status"]["items"]["properties"],
        )
        self.assertEqual(
            projected["properties"]["dod_status"]["items"]["required"],
            ["met", "evidence"],
        )
        self.assertIn("task_exec_commit", initialized["result"]["instructions"])
        self.assertIn("task_exec_deliver", initialized["result"]["instructions"])
        self.assertIn("manifest", initialized["result"]["instructions"])
        self.assertNotIn("task_execution_id", initialized["result"]["instructions"])
        self.assertIn("opaque DoD ids", initialized["result"]["instructions"])

    def test_spawned_worker_selectors_are_refused_before_any_request(self):
        encoded = json.dumps(self._spawned_context())
        with mock.patch.dict(os.environ, {self.mod._TASK_WORKER_CONTEXT_ENV: encoded}), \
             mock.patch.object(self.mod, "_http") as http:
            for name, args in [
                ("task_exec_status", {"task_execution_id": "forged"}),
                ("task_exec_commit", {
                    "files": ["src/lib.rs"], "message": "fix: bounded change",
                    "task_execution_id": "forged-exec", "workspace_id": "forged-workspace",
                }),
            ]:
                response = self.mod._handle({
                    "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                    "params": {"name": name, "arguments": args},
                })
                self.assertTrue(response["result"]["isError"])
                self.assertIn("task_execution_id", response["result"]["content"][0]["text"])
            http.assert_not_called()

    def test_spawned_worker_status_uses_runner_context(self):
        encoded = json.dumps(self._spawned_context())
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {"execution": {"id": "exec-a", "status": "Working"}},
        })
        with mock.patch.dict(
            os.environ, {self.mod._TASK_WORKER_CONTEXT_ENV: encoded}, clear=False
        ), mock.patch.object(
            self.mod, "_task_exec_identity", side_effect=AssertionError("must not join")
        ), mock.patch.object(self.mod, "_http", http):
            response = self.mod._handle({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "task_exec_status",
                    "arguments": {},
                },
            })

        http.assert_any_call(
            "POST",
            "/api/orchestration/tool/executions/exec-a/status",
            {
                "spawned_agent": {
                    "discussion_id": "disc-child-a",
                    "agent_type": "Codex",
                    "dispatch_job_id": "dispatch-a",
                    "source_message_id": "trigger-a",
                },
            },
        )
        self.assertNotIn("error", response)
        result = json.loads(response["result"]["content"][0]["text"])
        self.assertEqual(result["execution"]["status"], "Working")

    def test_spawned_worker_ignores_forged_execution_and_uses_runner_context(self):
        encoded = json.dumps(self._spawned_context())
        manifest = {
            "tests": [],
            "dod_status": [{"met": True, "evidence": "src/lib.rs:1"}],
            "docs": [],
            "migrations": [],
            "risks": [],
            "limitations": [],
            "summary": "implemented",
        }
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "review_discussion_id": "disc-parent",
                "execution": {"id": "exec-a", "status": "AwaitingReview"},
            },
        })
        with mock.patch.dict(
            os.environ, {self.mod._TASK_WORKER_CONTEXT_ENV: encoded}, clear=False
        ), mock.patch.object(
            self.mod, "_task_exec_identity", side_effect=AssertionError("must not join")
        ), mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_task_exec_deliver({
                "task_execution_id": "exec-b",
                "manifest": manifest,
            })

        http.assert_called_once_with("POST", "/api/orchestration/deliver", {
            "task_execution_id": "exec-a",
            "manifest": manifest,
            "spawned_agent": {
                "discussion_id": "disc-child-a",
                "agent_type": "Codex",
                "dispatch_job_id": "dispatch-a",
                "source_message_id": "trigger-a",
            },
        })
        self.assertEqual(result["execution"]["id"], "exec-a")

    def test_spawned_worker_commit_uses_runner_context_and_gate_allows_it(self):
        encoded = json.dumps(self._spawned_context())
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "hash": "abc1234",
                "files": ["src/lib.rs"],
                "message": "fix: bounded change",
            },
        })
        with mock.patch.dict(
            os.environ, {self.mod._TASK_WORKER_CONTEXT_ENV: encoded}, clear=False
        ), mock.patch.object(self.mod, "_http", http):
            response = self.mod._handle({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "task_exec_commit",
                    "arguments": {
                        "files": ["src/lib.rs"],
                        "message": "fix: bounded change",
                    },
                },
            })

        self.assertIn(mock.call("POST", "/api/orchestration/worker-commit", {
            "task_execution_id": "exec-a",
            "files": ["src/lib.rs"],
            "message": "fix: bounded change",
            "spawned_agent": {
                "discussion_id": "disc-child-a",
                "agent_type": "Codex",
                "dispatch_job_id": "dispatch-a",
                "source_message_id": "trigger-a",
            },
        }), http.call_args_list)
        self.assertEqual(response["result"]["content"][0]["type"], "text")
        self.assertNotIn("error", response)

    def test_spawned_worker_commit_refuses_wrong_mode_and_invalid_arguments(self):
        with mock.patch.dict(os.environ, {}, clear=True), \
             mock.patch.object(self.mod, "_http") as http:
            with self.assertRaises(RuntimeError) as unavailable:
                self.mod.call_task_exec_commit({
                    "files": ["src/lib.rs"], "message": "fix",
                })
        self.assertIn("only to a spawned", str(unavailable.exception))
        http.assert_not_called()

        encoded = json.dumps(self._spawned_context())
        invalid = [
            {"files": [], "message": "fix"},
            {"files": [""], "message": "fix"},
            {"files": ["src/lib.rs"] * 101, "message": "fix"},
            {"files": ["src/lib.rs"], "message": "   "},
        ]
        with mock.patch.dict(
            os.environ, {self.mod._TASK_WORKER_CONTEXT_ENV: encoded}, clear=False
        ), mock.patch.object(self.mod, "_http") as http:
            for args in invalid:
                with self.assertRaises(RuntimeError):
                    self.mod.call_task_exec_commit(args)
        http.assert_not_called()

    def test_spawned_worker_context_fails_closed_and_hidden_tools_are_refused(self):
        with mock.patch.dict(
            os.environ,
            {self.mod._TASK_WORKER_CONTEXT_ENV: json.dumps({"execution_id": "exec-a"})},
            clear=False,
        ), mock.patch.object(self.mod, "_http") as http:
            with self.assertRaises(RuntimeError) as incomplete:
                self.mod.call_task_exec_deliver({"manifest": {"version": "1"}})
            hidden = self.mod._handle({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {"name": "task_list", "arguments": {}},
            })

        self.assertIn("context is incomplete", str(incomplete.exception))
        self.assertEqual(hidden["error"]["code"], -32601)
        self.assertIn("unavailable", hidden["error"]["message"])
        http.assert_not_called()

    def test_deliver_requires_execution_id_and_manifest(self):
        with mock.patch.object(self.mod, "_http") as http:
            with self.assertRaises(RuntimeError) as no_exec:
                self.mod.call_task_exec_deliver({"manifest": {"version": "1"}})
            self.assertIn("task_execution_id is required", str(no_exec.exception))
            with self.assertRaises(RuntimeError) as no_manifest:
                self.mod.call_task_exec_deliver({"task_execution_id": "exec-1"})
            self.assertIn("manifest", str(no_manifest.exception))
        http.assert_not_called()

    def test_refused_delivery_surfaces_opaque_reason(self):
        self.mod._set_current_disc_id("disc-child")
        http = mock.MagicMock(return_value={
            "success": False,
            "error": "execution not found or not addressed to this session",
            "error_code": "not_found",
        })
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="sess-b"), \
             mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as refused:
                self.mod.call_task_exec_deliver({
                    "task_execution_id": "exec-1",
                    "manifest": {"version": "1", "task_ref": "KT-319", "head_sha": "abcdef1"},
                })
        self.assertIn("not found or not addressed", str(refused.exception))

    def test_spawned_worker_instructions_order_commit_before_delivery(self):
        """Verify that spawned worker instructions forbid shell git commit and order
        task_exec_commit before task_exec_deliver."""
        encoded = json.dumps(self._spawned_context())
        with mock.patch.dict(
            os.environ, {self.mod._TASK_WORKER_CONTEXT_ENV: encoded}, clear=False
        ):
            initialized = self.mod._handle({
                "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {},
            })

        instructions = initialized["result"]["instructions"]

        # Verify that instructions forbid shell git commit
        self.assertIn("Do not run `git commit`", instructions)
        self.assertIn("task_exec_commit", instructions)

        # Verify the order: task_exec_commit must appear before task_exec_deliver
        commit_pos = instructions.find("task_exec_commit")
        deliver_pos = instructions.find("task_exec_deliver")

        self.assertGreater(commit_pos, -1, "task_exec_commit not found in instructions")
        self.assertGreater(deliver_pos, -1, "task_exec_deliver not found in instructions")
        self.assertLess(commit_pos, deliver_pos,
            "task_exec_commit must appear before task_exec_deliver in instructions")


class TaskExecReviewTests(unittest.TestCase):
    """KT-319 tranche 3a — the principal review tool: server-derived identity, no local
    move, opaque refusal on a caller who is not a party to the execution."""

    def setUp(self):
        self.mod = _load_module()

    def test_schema_takes_execution_and_decision_identity_is_server_derived(self):
        tool = next(
            item for item in self.mod.TOOLS if item["name"] == "task_exec_review"
        )
        self.assertEqual(
            tool["inputSchema"]["required"], ["task_execution_id", "decision"]
        )
        props = tool["inputSchema"]["properties"]
        # The caller must NOT be able to name a session — identity is server-derived.
        self.assertNotIn("source_session_id", props)
        self.assertNotIn("cli_session_id", props)
        self.assertNotIn("source_agent", props)

    def test_decision_description_names_every_field_the_backend_requires(self):
        """KT-1262 — an approve is refused without `reviewed_head_sha` and one
        `dod_verifications` entry per DoD item, and `version` is the STRING "1".
        The fields below mirror `review_decision_v1_schema` (a Rust test pins that
        schema to the same list), so a field the backend learns to require is
        named here before an agent has to find it by a refusal."""
        tool = next(
            item for item in self.mod.TOOLS if item["name"] == "task_exec_review"
        )
        text = tool["inputSchema"]["properties"]["decision"]["description"]
        for field in (
            "version", "task_ref", "decision", "reviewed_head_sha",
            "dod_verifications", "comment", "findings", "verify_only", "head_sha", "checks",
        ):
            self.assertIn(field, text)
        self.assertIn('"1" (string)', text)
        self.assertIn("dod_verifications [{dod_id, met, evidence", text)
        # KT-1254 — the live check is excluded from "one per DoD item".
        self.assertIn("verification?", text)
        self.assertIn("post_integration", text)
        self.assertIn("one per DoD item except a live check", text)

    def test_review_derives_identity_and_posts_the_decision(self):
        self.mod._set_current_disc_id("disc-parent")
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "verdict": "approve",
                "execution": {"id": "exec-1", "status": "Approved"},
            },
        })
        decision = {"version": "1", "task_ref": "KT-319", "decision": "approve"}
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="sess-b"), \
             mock.patch.object(self.mod, "_write_binding") as write_binding, \
             mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_task_exec_review({
                "task_execution_id": "exec-1",
                "decision": decision,
            })

        # The caller sent ONLY the execution id + decision + this bridge's own durable
        # pair — never a session id from the model.
        http.assert_called_once_with("POST", "/api/orchestration/review", {
            "task_execution_id": "exec-1",
            "decision": decision,
            "source_agent": "ClaudeCode",
            "source_session_id": "sess-b",
        })
        self.assertEqual(result["verdict"], "approve")
        # Review does NOT move the deciding session, no durable rebind.
        self.assertEqual(self.mod._CURRENT_DISC_ID, "disc-parent")
        write_binding.assert_not_called()

    def test_verify_only_preserves_the_checks_and_waits_for_both(self):
        decision = {
            "version": "1", "task_ref": "KT-1", "decision": "request_changes",
            "comment": "Review my fix",
            "verify_only": {"head_sha": "a" * 40, "checks": [
                {"command": "cargo test"}, {"command": "cargo check", "timeout_secs": 45},
            ]},
        }
        with mock.patch.object(self.mod, "_task_exec_principal", return_value={}), \
             mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {}}) as http:
            self.mod.call_task_exec_review({"task_execution_id": "e", "decision": decision})
        self.assertEqual(http.call_args.args[2]["decision"], decision)
        self.assertGreater(http.call_args.kwargs["timeout"], 645)

    def test_review_requires_execution_id_and_decision(self):
        with mock.patch.object(self.mod, "_http") as http:
            with self.assertRaises(RuntimeError) as no_exec:
                self.mod.call_task_exec_review({"decision": {"version": "1"}})
            self.assertIn("task_execution_id is required", str(no_exec.exception))
            with self.assertRaises(RuntimeError) as no_decision:
                self.mod.call_task_exec_review({"task_execution_id": "exec-1"})
            self.assertIn("decision", str(no_decision.exception))
        http.assert_not_called()

    def test_refused_review_surfaces_opaque_reason(self):
        self.mod._set_current_disc_id("disc-parent")
        http = mock.MagicMock(return_value={
            "success": False,
            "error": "execution not found or not addressed to this session",
            "error_code": "not_found",
        })
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="sess-x"), \
             mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as refused:
                self.mod.call_task_exec_review({
                    "task_execution_id": "exec-1",
                    "decision": {"version": "1", "task_ref": "KT-319", "decision": "approve"},
                })
        self.assertIn("not found or not addressed", str(refused.exception))


class CallDiscGetMessageTests(unittest.TestCase):
    """Selector and bounded-window contract for the cheap message reader."""

    def setUp(self):
        self.mod = _load_module()
        self.env_patch = mock.patch.dict(
            os.environ,
            {"KRONN_DISCUSSION_ID": "disc-abc"},
            clear=False,
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {"idx": 4, "id": "12345678-full", "content": "hello"},
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_idx_remains_backward_compatible(self):
        self.mod.call_disc_get_message({"idx": -1})
        method, path = self.fake_http.call_args.args
        self.assertEqual(method, "GET")
        self.assertEqual(
            path,
            "/api/discussions/disc-abc/message/-1?before=0&after=0",
        )

    def test_catalog_exposes_either_selector_and_bounded_window(self):
        tool = next(item for item in self.mod.TOOLS if item["name"] == "disc_get_message")
        schema = tool["inputSchema"]
        # "exactly one of idx / message_id" used to be a top-level `oneOf`. The
        # OpenAI function-calling wire refuses that keyword and refuses the
        # whole request with it, so the rule moved into the description, where
        # a model actually reads it. The handler enforces it either way — the
        # tests below call it with both and with neither.
        self.assertIn("EXACTLY ONE", tool["description"])
        self.assertEqual(schema["properties"]["before"]["maximum"], 10)
        self.assertEqual(schema["properties"]["after"]["maximum"], 10)
        self.assertIn("message_id", schema["properties"])

    def test_short_reference_can_request_a_context_window(self):
        self.mod.call_disc_get_message({
            "message_id": "MSG-12345678",
            "before": 2,
            "after": 3,
        })
        method, path = self.fake_http.call_args.args
        self.assertEqual(method, "GET")
        self.assertEqual(
            path,
            "/api/discussions/disc-abc/message/MSG-12345678?before=2&after=3",
        )

    def test_requires_exactly_one_selector(self):
        with self.assertRaisesRegex(RuntimeError, "exactly one"):
            self.mod.call_disc_get_message({})
        with self.assertRaisesRegex(RuntimeError, "exactly one"):
            self.mod.call_disc_get_message({"idx": 1, "message_id": "MSG-12345678"})

    def test_rejects_oversized_or_non_integer_windows_before_http(self):
        with self.assertRaisesRegex(RuntimeError, "before"):
            self.mod.call_disc_get_message({"idx": 1, "before": 11})
        with self.assertRaisesRegex(RuntimeError, "after"):
            self.mod.call_disc_get_message({"idx": 1, "after": True})
        self.fake_http.assert_not_called()


class CallDiscNoteListTests(unittest.TestCase):
    """Explicit note reader stays bounded and discoverable."""

    def setUp(self):
        self.mod = _load_module()
        self.env_patch = mock.patch.dict(
            os.environ,
            {"KRONN_DISCUSSION_ID": "disc-abc"},
            clear=False,
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {"notes": [], "total_notes": 0},
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_catalog_and_dispatch_expose_bounded_reader(self):
        tool = next(item for item in self.mod.TOOLS if item["name"] == "disc_note_list")
        self.assertEqual(tool["inputSchema"]["properties"]["limit"]["maximum"], 100)
        self.assertIn("disc_note_list", self.mod.DISPATCH)

    def test_cursor_and_limit_are_forwarded_without_message_history(self):
        self.mod.call_disc_note_list({"cursor": 17, "limit": 25})
        method, path = self.fake_http.call_args.args
        self.assertEqual(method, "GET")
        self.assertEqual(
            path,
            "/api/discussions/disc-abc/notes?cursor=17&limit=25",
        )


class McpListShortFormTests(unittest.TestCase):
    """KT-2681 — the whole list says which plugins exist, one id says how to call it."""

    def setUp(self):
        self.mod = _load_module()
        server = {
            "id": "api-weather", "name": "Weather", "description": "d" * 400,
            "api_spec": {
                "endpoints": [{"path": f"/v1/{i}", "method": "GET"} for i in range(30)],
                "config_keys": [{"env_key": "CITY"}],
            },
        }
        data = {
            "configs": [
                {"id": "c1", "server_id": "api-weather", "label": "W",
                 "project_ids": ["p1", "p2", "p3", "p4"]},
                {"id": "c2", "server_id": "mcp-other", "label": "O"},
                {"id": "c3", "server_id": "mcp-other", "label": "F"},
            ],
            "servers": [server, {**server, "id": "api-b"}],
            "security": [
                {"config_id": "c2", "report": {"state": "no_signal", "findings": []}},
                {"config_id": "c3", "report": {"state": "flagged", "findings": [{"rule": "r"}]}},
            ],
        }
        patch = mock.patch.object(
            self.mod, "_http", side_effect=lambda *_: {"success": True, "data": data})
        patch.start()
        self.addCleanup(patch.stop)

    def test_the_list_is_short_and_says_how_to_read_one_plugin(self):
        out = self.mod.call_mcp_list({})
        weather = out["servers_with_api"][0]
        self.assertEqual(weather["endpoint_count"], 30)
        self.assertEqual(out["configs"][0]["project_count"], 4)
        self.assertNotIn("project_ids", out["configs"][0])
        self.assertNotIn("endpoints", weather)
        self.assertLessEqual(len(weather["description"]), 160)
        self.assertIn("server_id", weather["hint"])
        self.assertEqual(out["configs"][1]["security"], {"report": {"state": "no_signal"}})
        self.assertEqual(len(out["configs"][2]["security"]["report"]["findings"]), 1)

    def test_one_plugin_is_read_whole(self):
        out = self.mod.call_mcp_list({"server_id": "api-weather"})
        self.assertEqual([s["id"] for s in out["servers_with_api"]], ["api-weather"])
        self.assertEqual(len(out["servers_with_api"][0]["endpoints"]), 30)
        self.assertEqual([c["config_id"] for c in out["configs"]], ["c1"])
        self.assertEqual(len(out["configs"][0]["project_ids"]), 4)
        with self.assertRaisesRegex(RuntimeError, "no plugin `nope`"):
            self.mod.call_mcp_list({"server_id": "nope"})


class McpListEnrichedOutputTests(unittest.TestCase):
    """0.8.6 — the `mcp_list` tool surfaces enough metadata for the
    agent to PICK an API natively (description, docs link, per-endpoint
    description, side_effect flag, custom-plugin marker).

    These tests pin the contract the [[project_agent_api_broker_0_8_6]]
    work relies on: if the agent can't see `docs_url` or `is_custom` in
    its tool-call response, the user has to spoon-feed each new API to
    every agent — exactly the friction the broker is removing.
    """

    def setUp(self):
        self.mod = _load_module()

    def test_mcp_list_timestamps_snapshot_and_explains_api_gate(self):
        fake_backend = {
            "success": True,
            "data": {"configs": [], "servers": []},
        }
        with mock.patch.object(self.mod, "_http", return_value=fake_backend):
            out = self.mod._full_mcp_list()
        self.assertRegex(
            out["captured_at"],
            r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$",
        )
        self.assertIn("necessary but not sufficient", out["api_call_contract"])
        self.assertIn("api_spec", out["api_call_contract"])

    def test_mcp_list_passes_the_withheld_descriptions_through(self):
        # KT-2343 — a description Kronn holds back reaches the agent empty,
        # flagged, so it is not read as "no description" and rewritten.
        fake_backend = {
            "success": True,
            "data": {
                "configs": [],
                "servers": [
                    {"id": "custom-held", "name": "Held", "description": "",
                     "api_spec": {"base_url": "https://api.example.com"}},
                    {"id": "custom-read", "name": "Read", "description": "Token *** end",
                     "api_spec": {"base_url": "https://api.example.com"}},
                ],
                "withheld_descriptions": ["custom-held", "mcp-local-held"],
            },
        }
        with mock.patch.object(self.mod, "_http", return_value=fake_backend):
            out = self.mod._full_mcp_list()
        self.assertEqual(out["withheld_descriptions"], ["custom-held", "mcp-local-held"])
        held, read = out["servers_with_api"]
        self.assertIs(held["description_withheld"], True)
        self.assertEqual(held["description"], "")
        self.assertNotIn("description_withheld", read)

        fake_backend["data"].pop("withheld_descriptions")
        with mock.patch.object(self.mod, "_http", return_value=fake_backend):
            out = self.mod._full_mcp_list()
        self.assertNotIn("withheld_descriptions", out)
        self.assertNotIn("description_withheld", out["servers_with_api"][0])

    def test_mcp_list_shows_each_plugin_and_endpoint_access_policy(self):
        fake_backend = {
            "success": True,
            "data": {
                "configs": [],
                "servers": [
                    {
                        "id": "custom-notion",
                        "name": "Notion",
                        "api_spec": {"endpoints": [
                            {"path": "/users/me", "method": "GET"},
                            {"path": "/pages/{id}", "method": "GET"},
                        ]},
                    },
                    {"id": "open-api", "name": "Open", "api_spec": {"endpoints": [
                        {"path": "/x", "method": "GET"},
                    ]}},
                ],
                "access_policies": [{
                    "server_id": "custom-notion",
                    "policy": {
                        "access": {"kind": "local_only"},
                        "endpoints": [
                            {"method": "GET", "path": "/users/me", "access": {"kind": "all"}},
                            {"method": "POST", "path": "/search", "access": {
                                "kind": "agents", "agents": [{"agent": "Ollama", "model": "qwen3:8b"}]}},
                        ],
                    },
                }],
            },
        }
        with mock.patch.object(self.mod, "_http", return_value=fake_backend):
            out = self.mod._full_mcp_list()
        notion, other = out["servers_with_api"]
        self.assertEqual(notion["access"], "local models only")
        self.assertIn("only the listed endpoints", notion["strict"])
        by_path = {(e["method"], e["path"]): e["access"] for e in notion["endpoints"]}
        self.assertEqual(by_path[("GET", "/users/me")], "all agents")
        self.assertEqual(by_path[("GET", "/pages/{id}")], "local models only")
        self.assertEqual(by_path[("POST", "/search")], "only Ollama (qwen3:8b)")
        self.assertNotIn("access", other)
        self.assertNotIn("strict", other)

    def test_mcp_list_surfaces_docs_url_description_and_custom_flag(self):
        fake_backend = {
            "success": True,
            "data": {
                "configs": [
                    {
                        "id": "cfg-1", "server_id": "api-didomi",
                        "is_global": False, "project_ids": ["proj-front-eu"],
                        "label": "Didomi prod",
                    },
                ],
                "servers": [
                    {
                        "id": "api-didomi",
                        "name": "Didomi",
                        "description": "GDPR/CCPA consent management",
                        "tags": ["consent", "privacy"],
                        "api_spec": {
                            "description": "",  # often empty on first-party plugins
                            "docs_url": "https://developers.didomi.io/api/",
                            "endpoints": [
                                {
                                    "path": "/widgets",
                                    "method": "GET",
                                    "description": "List configured widgets",
                                    "side_effect": False,
                                },
                                {
                                    "path": "/widgets",
                                    "method": "POST",
                                    "description": "Create a widget",
                                    "side_effect": True,
                                },
                            ],
                        },
                    },
                    {
                        # Real custom-plugin id pattern is `custom-{slug}-{nano}`
                        # (cf. backend/src/api/mcps.rs:82-86). The sentinel
                        # "api-custom" is used ONLY in the create payload.
                        "id": "custom-acme-internal-27c67bd7",
                        "name": "Acme Internal API",
                        "description": "Custom plugin for the internal Acme service",
                        "tags": [],
                        "api_spec": {
                            "description": "Acme internal endpoints",
                            "docs_url": "https://wiki.acme.example/api",
                            "endpoints": [
                                {"path": "/v1/ping", "method": "GET",
                                 "description": "Health check", "side_effect": False},
                            ],
                        },
                    },
                    # Server with NO api_spec must be filtered out (e.g. stdio-only MCPs).
                    {"id": "mcp-no-api", "name": "Stdio only", "description": "x", "api_spec": None},
                ],
            },
        }
        with mock.patch.object(self.mod, "_http", return_value=fake_backend):
            out = self.mod._full_mcp_list()

        # Configs are forwarded with the existing minimal shape.
        self.assertEqual(len(out["configs"]), 1)
        self.assertEqual(out["configs"][0]["server_id"], "api-didomi")

        # Stdio-only MCPs (no api_spec) excluded.
        servers = out["servers_with_api"]
        self.assertEqual(len(servers), 2)

        # Didomi: description falls back to the server-level field when
        # api_spec.description is empty (very common on first-party plugins).
        didomi = next(s for s in servers if s["id"] == "api-didomi")
        self.assertEqual(didomi["docs_url"], "https://developers.didomi.io/api/")
        self.assertIn("GDPR", didomi["description"])
        self.assertFalse(didomi["is_custom"])
        self.assertEqual(didomi["tags"], ["consent", "privacy"])

        # Per-endpoint description + side_effect flag preserved.
        get_widgets = next(e for e in didomi["endpoints"] if e["method"] == "GET")
        post_widgets = next(e for e in didomi["endpoints"] if e["method"] == "POST")
        self.assertEqual(get_widgets["description"], "List configured widgets")
        self.assertFalse(get_widgets["side_effect"])
        self.assertTrue(post_widgets["side_effect"],
                        "side_effect=true MUST surface so the future broker can gate it")

        # Custom plugin marker so the agent knows it's user-defined
        # (not a registry plugin) — informs the answer to
        # "what custom APIs do I have access to?". REAL id pattern is
        # `custom-{slug}-{nano}`, NOT `api-custom-*` (sentinel only).
        acme = next(s for s in servers if s["id"].startswith("custom-acme-internal"))
        self.assertTrue(acme["is_custom"], "custom-* prefix MUST mark as custom")
        self.assertEqual(acme["docs_url"], "https://wiki.acme.example/api")

    def test_mcp_list_emits_machine_actionable_hint_per_plugin(self):
        """The agent shouldn't have to encode the 'endpoints empty →
        read docs' heuristic in its own system prompt — it would
        fragment across CLIs. `mcp_list` emits a `hint` field on every
        plugin with one of 3 prefixes: READY / NEEDS_RESEARCH / AMBIGUOUS.

        Locks the contract the workflow-architect skill and any future
        agent-api-broker rely on. If you change the prefix names, update
        the skill docs too (search for `NEEDS_RESEARCH` across repo)."""
        fake = {
            "success": True,
            "data": {
                "configs": [],
                "servers": [
                    {
                        "id": "api-ready", "name": "Ready",
                        "description": "x",
                        "api_spec": {
                            "docs_url": "https://docs.example.com/ready",
                            "endpoints": [{"path": "/x", "method": "GET"}],
                        },
                    },
                    {
                        # User's actual Didomi-shaped case (2026-05-19):
                        # custom plugin, docs_url set, endpoints not
                        # yet declared.
                        "id": "custom-needs-research-abc",
                        "name": "Needs Research",
                        "description": "y",
                        "api_spec": {
                            "docs_url": "https://docs.example.com/needs-research",
                            "endpoints": [],
                        },
                    },
                    {
                        # Worst case: plugin is wired but has nothing
                        # actionable. Agent must ask user before doing
                        # anything.
                        "id": "custom-ambiguous-def",
                        "name": "Ambiguous",
                        "description": "z",
                        "api_spec": {"endpoints": []},
                    },
                ],
            },
        }
        with mock.patch.object(self.mod, "_http", return_value=fake):
            out = self.mod._full_mcp_list()
        by_id = {s["id"]: s for s in out["servers_with_api"]}
        self.assertTrue(by_id["api-ready"]["hint"].startswith("READY:"))
        # NEEDS_RESEARCH hint MUST embed the docs_url so the agent
        # can fetch it without a second tool call.
        nr = by_id["custom-needs-research-abc"]["hint"]
        self.assertTrue(nr.startswith("NEEDS_RESEARCH:"))
        self.assertIn("https://docs.example.com/needs-research", nr)
        self.assertTrue(by_id["custom-ambiguous-def"]["hint"].startswith("AMBIGUOUS:"))

    def test_mcp_list_surfaces_config_keys_with_auth_managed_flag(self):
        """0.8.6 — `config_keys[]` lists every env_key the plugin's
        config exposes, each tagged `auth_managed: bool`. The agent
        uses this to know which keys are credentials handled by Kronn
        (DO NOT reference) vs free-form identifiers (FREE to use
        as `${ENV.X}` in path/query/body).

        Critical for Didomi-shape plugins where an `ORGANIZATION_ID`
        identifier lives in the encrypted env alongside the auth
        creds. Without this flag the agent can't distinguish, can't
        avoid leaking the secret, can't reference the identifier."""
        fake = {
            "success": True,
            "data": {
                "configs": [],
                "servers": [{
                    "id": "custom-didomi-abc",
                    "name": "Didomi",
                    "description": "Consent management",
                    "api_spec": {
                        "auth": {
                            "TokenExchange": {
                                "endpoint": "/sessions",
                                "body_template": {
                                    "type": "api-key",
                                    "key": "${ENV.API_KEY}",
                                    "secret": "${ENV.API_SECRET}",
                                },
                                "creds_env_keys": [],
                            },
                        },
                        "config_keys": [
                            {"env_key": "API_KEY", "label": "API Key"},
                            {"env_key": "API_SECRET", "label": "API Secret"},
                            {"env_key": "ORGANIZATION_ID", "label": "Org ID"},
                        ],
                        "endpoints": [
                            {"path": "/widgets/notices", "method": "GET"},
                        ],
                    },
                }],
            },
        }
        with mock.patch.object(self.mod, "_http", return_value=fake):
            out = self.mod._full_mcp_list()
        didomi = out["servers_with_api"][0]
        keys = {ck["env_key"]: ck for ck in didomi["config_keys"]}
        # The 2 env keys referenced in body_template via ${ENV.X} MUST be
        # tagged auth-managed even though `creds_env_keys` is empty —
        # the body_template scan is the safety net for users who don't
        # populate the defensive field.
        self.assertTrue(keys["API_KEY"]["auth_managed"],
            "API_KEY is referenced in body_template, must be auth_managed")
        self.assertTrue(keys["API_SECRET"]["auth_managed"],
            "API_SECRET is referenced in body_template, must be auth_managed")
        # The identifier NOT used in any auth slot must be free to template.
        self.assertFalse(keys["ORGANIZATION_ID"]["auth_managed"],
            "ORGANIZATION_ID is a non-secret identifier, agent should use ${ENV.X}")
        # Label preserved from config_keys (falls back to env_key if blank).
        self.assertEqual(keys["API_KEY"]["label"], "API Key")
        self.assertEqual(keys["ORGANIZATION_ID"]["label"], "Org ID")

    def test_mcp_list_marks_explicit_auth_env_keys_for_all_variants(self):
        """Auth variants where env_keys live in dedicated fields
        (Bearer.env_key, ApiKeyHeader.env_key, Basic.user_env, etc.)
        must also flip auth_managed=true. Pins the variant-aware
        introspection so future variants are tested."""
        for variant_name, variant_data, expected_managed in [
            ("Bearer", {"env_key": "TOKEN"}, {"TOKEN"}),
            ("ApiKeyHeader", {"header_name": "X-Key", "env_key": "API_KEY"}, {"API_KEY"}),
            ("ApiKeyQuery", {"param_name": "apikey", "env_key": "KEY"}, {"KEY"}),
            ("Basic", {"user_env": "USER", "password_env": "PASS"}, {"USER", "PASS"}),
            ("BasicApiKey", {"env_key": "API_KEY"}, {"API_KEY"}),
            ("OAuth2ClientCredentials", {
                "token_url": "https://x", "client_id_env": "CID",
                "client_secret_env": "CSECRET", "scope": "read",
            }, {"CID", "CSECRET"}),
        ]:
            fake = {
                "success": True,
                "data": {
                    "configs": [],
                    "servers": [{
                        "id": f"custom-{variant_name.lower()}-test",
                        "name": variant_name,
                        "description": "x",
                        "api_spec": {
                            "auth": {variant_name: variant_data},
                            "config_keys": [
                                {"env_key": k, "label": k}
                                for k in expected_managed.union({"FREE_ID"})
                            ],
                            "endpoints": [{"path": "/x", "method": "GET"}],
                        },
                    }],
                },
            }
            with mock.patch.object(self.mod, "_http", return_value=fake):
                out = self.mod._full_mcp_list()
            keys = {ck["env_key"]: ck["auth_managed"] for ck in out["servers_with_api"][0]["config_keys"]}
            for k in expected_managed:
                self.assertTrue(keys.get(k), f"{variant_name}: {k} must be auth_managed")
            self.assertFalse(keys.get("FREE_ID"),
                f"{variant_name}: FREE_ID is unused in auth, should NOT be auth_managed")

    def test_mcp_list_marks_custom_plugins_correctly_for_both_id_forms(self):
        """Defence-in-depth on the prefix detection: both `custom-*`
        (the real persisted form) AND the bare `api-custom` sentinel
        (which would only ever surface if the materialization step
        didn't run — paranoid edge case) must be flagged as custom.
        Registry plugins like `api-jira` or `mcp-github` must NOT be
        flagged (the substring `custom` doesn't appear in them — but
        someone in 6 months might rename and we want a test that
        catches the regression)."""
        fake = {
            "success": True,
            "data": {
                "configs": [],
                "servers": [
                    {"id": "custom-foo-abc12345", "name": "Foo",
                     "description": "x", "api_spec": {"endpoints": []}},
                    {"id": "api-custom", "name": "Sentinel — should never persist",
                     "description": "y", "api_spec": {"endpoints": []}},
                    {"id": "api-jira", "name": "Jira",
                     "description": "z", "api_spec": {"endpoints": []}},
                    {"id": "mcp-github", "name": "GitHub",
                     "description": "w", "api_spec": {"endpoints": []}},
                ],
            },
        }
        with mock.patch.object(self.mod, "_http", return_value=fake):
            out = self.mod._full_mcp_list()
        by_id = {s["id"]: s for s in out["servers_with_api"]}
        self.assertTrue(by_id["custom-foo-abc12345"]["is_custom"])
        self.assertTrue(by_id["api-custom"]["is_custom"])
        self.assertFalse(by_id["api-jira"]["is_custom"])
        self.assertFalse(by_id["mcp-github"]["is_custom"])

    def test_mcp_list_falls_back_to_none_for_empty_endpoint_description(self):
        """Endpoints with no description must emit `None` (not empty
        string) so the agent's JSON parser can branch cleanly on
        `description ?? "(undocumented)"` rather than truthy-checking
        an empty string."""
        fake = {
            "success": True,
            "data": {
                "configs": [],
                "servers": [{
                    "id": "api-test",
                    "name": "Test",
                    "description": "Test plugin",
                    "api_spec": {
                        "description": "",
                        "docs_url": None,
                        "endpoints": [
                            {"path": "/x", "method": "GET", "description": "", "side_effect": False},
                            {"path": "/y", "method": "GET"},  # description field absent
                        ],
                    },
                }],
            },
        }
        with mock.patch.object(self.mod, "_http", return_value=fake):
            out = self.mod._full_mcp_list()
        eps = out["servers_with_api"][0]["endpoints"]
        self.assertIsNone(eps[0]["description"])
        self.assertIsNone(eps[1]["description"])
        # And missing `side_effect` defaults to False (safe default —
        # we'd rather refuse an unflagged endpoint than auto-allow it).
        self.assertFalse(eps[1]["side_effect"])


class ApiCallBrokerTests(unittest.TestCase):
    """0.8.6 — `api_call` MCP tool forwards to `POST /api/agent-api/call`.

    Pin the contract the agent relies on:
    - disc_id auto-injected from KRONN_DISCUSSION_ID (never trust the
      agent to pass it).
    - Either (api_plugin_slug + api_config_id) OR quick_api_id required.
    - Credentials never appear in the body (this is enforced by NOT
      offering a way to pass them — but the test confirms we don't
      accidentally allow `auth_*` / `api_key` / etc. pass-through).
    - Empty/missing endpoint_path is rejected before any HTTP call.
    """

    def setUp(self):
        self.mod = _load_module()
        # Pre-seed the disc-meta cache so the broker has a parent disc
        # to scope against — same shape as `setUp` in the other class
        # but a different parent.
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {
                "id": "disc-front-eu",
                "project_id": "proj-front-eu",
                "agent": "ClaudeCode",
            },
        })
        # Make _disc_id() resolve without relying on env.
        self.env_patch = mock.patch.dict(
            os.environ, {"KRONN_DISCUSSION_ID": "disc-front-eu"}
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        # Mock _http to capture the forwarded body.
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "success": True,
                "duration_ms": 142,
                "data": {"items": [{"id": "EW-1"}]},
                "status": "OK",
                "summary": "GET /search → 1 result",
                "http_status": 200,
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_forwards_disc_id_and_endpoint_payload_to_broker_route(self):
        """Happy path with plugin+config pair. The broker receives the
        disc_id auto-filled from env + the pass-through fields. No
        credentials appear in the body."""
        self.mod.call_api_call({
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg-jira",
            "endpoint_path": "/rest/api/3/search/jql",
            "method": "GET",
            "query": {"jql": "project = EW"},
        })
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/agent-api/call")
        self.assertEqual(body["disc_id"], "disc-front-eu")
        self.assertEqual(body["api_plugin_slug"], "mcp-atlassian")
        self.assertEqual(body["api_config_id"], "cfg-jira")
        self.assertEqual(body["endpoint_path"], "/rest/api/3/search/jql")
        self.assertEqual(body["method"], "GET")
        self.assertEqual(body["query"], {"jql": "project = EW"})
        # CRITICAL: no credentials in the body. The broker must never
        # accept agent-supplied auth — credentials live in Kronn DB
        # only. We assert by NEGATIVE: none of the standard auth
        # field names leak through.
        for forbidden in ("auth", "api_key", "bearer", "authorization",
                          "secret", "password", "token"):
            self.assertNotIn(forbidden, body,
                f"agent-supplied `{forbidden}` MUST NOT pass through the broker")

    def test_supports_quick_api_id_path(self):
        """Alternative selector path: `quick_api_id` instead of
        slug+config. Same broker route, hydration happens server-side."""
        self.mod.call_api_call({
            "quick_api_id": "qa-jira-fetch",
            "endpoint_path": "/rest/api/3/issue/EW-7247",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["quick_api_id"], "qa-jira-fetch")
        # No plugin slug forwarded when only QA ref is given.
        self.assertNotIn("api_plugin_slug", body)
        self.assertNotIn("api_config_id", body)

    def test_rejects_payload_with_neither_plugin_pair_nor_quick_api_id(self):
        """Without any plugin reference there's nothing to call. Must
        fail BEFORE the HTTP round-trip (free, no backend load) with
        a clear instruction pointing to `mcp_list`/`qa_list`."""
        with self.assertRaises(RuntimeError) as ctx:
            self.mod.call_api_call({"endpoint_path": "/whatever"})
        msg = str(ctx.exception)
        self.assertIn("mcp_list", msg)
        self.assertIn("qa_list", msg)
        # Backend was never hit.
        self.fake_http.assert_not_called()

    def test_rejects_payload_with_slug_but_no_config_id(self):
        """Half-filled plugin reference must be rejected — the backend
        executor needs BOTH the slug AND the config_id to decrypt the
        right env. (Same predicate as the Rust route's validator.)"""
        with self.assertRaises(RuntimeError):
            self.mod.call_api_call({
                "api_plugin_slug": "mcp-atlassian",
                # no api_config_id
                "endpoint_path": "/x",
            })
        self.fake_http.assert_not_called()

    def test_rejects_payload_without_endpoint_path(self):
        with self.assertRaises(RuntimeError) as ctx:
            self.mod.call_api_call({
                "api_plugin_slug": "mcp-atlassian",
                "api_config_id": "cfg-jira",
            })
        self.assertIn("endpoint_path", str(ctx.exception))
        self.fake_http.assert_not_called()

    def test_missing_disc_id_no_longer_blocks_host_cli_sessions(self):
        """0.8.6 relaxation: host-CLI sessions (no KRONN_DISCUSSION_ID
        in env) can still call the broker. Project scope is derived
        server-side from the chosen `api_config_id`'s project_ids
        (or from explicit `project_id` arg). Pre-fix the tool hard-
        rejected with `KRONN_DISCUSSION_ID env var not set` and locked
        out every host-CLI agent — caught live 2026-05-19 when a
        regular `claude` session couldn't call Didomi after the broker
        shipped."""
        with mock.patch.dict(os.environ, {}, clear=True):
            # Must NOT raise — the call proceeds, server resolves the project.
            self.mod.call_api_call({
                "api_plugin_slug": "mcp-atlassian",
                "api_config_id": "cfg-jira",
                "endpoint_path": "/x",
            })
        _, _, body = self.fake_http.call_args.args
        # disc_id is NOT in the body when missing — backend infers from config.
        self.assertNotIn("disc_id", body)
        self.assertEqual(body["api_config_id"], "cfg-jira")

    def test_explicit_project_id_passes_through(self):
        """Highest-priority scope override. Agent passes `project_id`
        explicitly when calling a global config and wanting attribution
        to a specific project, OR when overriding disc-derived scope."""
        self.mod.call_api_call({
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg-jira",
            "endpoint_path": "/x",
            "project_id": "proj-explicit-override",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["project_id"], "proj-explicit-override")

    def test_optional_fields_propagated_only_when_non_none(self):
        """Passing only the required fields must NOT splatter `null`s
        into the body — the route uses `#[serde(default)]` everywhere
        so missing == default, but null-vs-missing would surface as a
        deserialization error on stricter setups. Keep the body lean."""
        self.mod.call_api_call({
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg",
            "endpoint_path": "/x",
        })
        _, _, body = self.fake_http.call_args.args
        # Only the 4 expected keys.
        self.assertEqual(
            set(body.keys()),
            {"disc_id", "api_plugin_slug", "api_config_id", "endpoint_path"},
        )

    def test_unwraps_broker_response_envelope(self):
        """The broker returns an ApiResponse wrapping the
        AgentApiCallResponse. The tool MUST unwrap and return the
        inner payload so the agent sees `data` / `status` / `summary`
        directly — not a nested `{success, data: {…}}`."""
        result = self.mod.call_api_call({
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg",
            "endpoint_path": "/x",
        })
        # _unwrap stripped the outer envelope.
        self.assertEqual(result["status"], "OK")
        self.assertEqual(result["http_status"], 200)
        self.assertEqual(result["data"], {"items": [{"id": "EW-1"}]})


class RuntimeDiscBindingTests(unittest.TestCase):
    """0.8.6 phase 2 — `_CURRENT_DISC_ID` mutable binding.

    Before phase 2 the bridge could only learn its disc via the
    `KRONN_DISCUSSION_ID` env at boot. Phase 2 adds a runtime setter
    so `disc_join({token})` can bind a host-launched CLI to a Kronn
    disc without restarting the process. These tests lock the new
    contract :

      * env present at boot → `_CURRENT_DISC_ID` reflects it
      * env absent → `_disc_id()` raises an actionable error mentioning
        BOTH the env-var path AND the `disc_join` path
      * `_set_current_disc_id(x)` mutates the binding live + invalidates
        the meta cache so the next read goes to the new disc
      * `_set_current_disc_id(None)` clears the binding (used by
        `disc_leave`)
    """

    def test_boot_with_env_sets_current_disc_id(self):
        with mock.patch.dict(os.environ, {"KRONN_DISCUSSION_ID": "disc-from-env"}):
            mod = _load_module()
        self.assertEqual(mod._CURRENT_DISC_ID, "disc-from-env")
        # And `_disc_id()` returns it.
        self.assertEqual(mod._disc_id(), "disc-from-env")

    def test_boot_without_env_leaves_current_disc_id_none(self):
        # Strip the env var explicitly even if the host shell has one set.
        env_clean = {k: v for k, v in os.environ.items() if k != "KRONN_DISCUSSION_ID"}
        with mock.patch.dict(os.environ, env_clean, clear=True):
            mod = _load_module()
        self.assertIsNone(mod._CURRENT_DISC_ID)

    def test_disc_id_raises_actionable_error_when_unbound(self):
        env_clean = {k: v for k, v in os.environ.items() if k != "KRONN_DISCUSSION_ID"}
        with mock.patch.dict(os.environ, env_clean, clear=True):
            mod = _load_module()
        with self.assertRaises(RuntimeError) as cm:
            mod._disc_id()
        msg = str(cm.exception)
        # The error MUST surface both ways to bind (env + disc_join), so the
        # caller (or the agent inspecting the error) knows the fix.
        self.assertIn("KRONN_DISCUSSION_ID", msg)
        self.assertIn("disc_join", msg)

    def test_set_current_disc_id_mutates_binding_at_runtime(self):
        env_clean = {k: v for k, v in os.environ.items() if k != "KRONN_DISCUSSION_ID"}
        with mock.patch.dict(os.environ, env_clean, clear=True):
            mod = _load_module()
        # Initially unbound.
        self.assertIsNone(mod._CURRENT_DISC_ID)
        # Runtime bind.
        mod._set_current_disc_id("disc-runtime-joined")
        self.assertEqual(mod._CURRENT_DISC_ID, "disc-runtime-joined")
        self.assertEqual(mod._disc_id(), "disc-runtime-joined")

    def test_set_current_disc_id_invalidates_meta_cache(self):
        with mock.patch.dict(os.environ, {"KRONN_DISCUSSION_ID": "disc-old"}):
            mod = _load_module()
        # Pre-populate the cache as if we already looked up disc-old.
        mod._CURRENT_DISC_META_CACHE["checked"] = True
        mod._CURRENT_DISC_META_CACHE["value"] = {
            "id": "disc-old",
            "project_id": "p-old",
            "agent": "ClaudeCode",
        }
        # Switching disc must clear the stale meta — otherwise the next
        # `_current_project_id()` would return p-old for the new disc.
        mod._set_current_disc_id("disc-new")
        self.assertFalse(mod._CURRENT_DISC_META_CACHE["checked"])
        self.assertIsNone(mod._CURRENT_DISC_META_CACHE["value"])

    def test_set_current_disc_id_none_clears_binding(self):
        with mock.patch.dict(os.environ, {"KRONN_DISCUSSION_ID": "disc-X"}):
            mod = _load_module()
        self.assertEqual(mod._CURRENT_DISC_ID, "disc-X")
        # disc_leave path (later wave) clears.
        mod._set_current_disc_id(None)
        self.assertIsNone(mod._CURRENT_DISC_ID)
        with self.assertRaises(RuntimeError):
            mod._disc_id()


class DiscJoinTests(unittest.TestCase):
    """0.8.6 phase 2 — `disc_join` MCP tool.

    The tool POSTs to `/api/discussions/peer-join`, validates the
    invite token, and (on success) mutates `_CURRENT_DISC_ID` so
    every subsequent `disc_*` tool resolves to the joined disc. We
    mock the `_http` boundary so the test is pure — no live backend
    required.

    These lock the contract :
      * happy path : `_CURRENT_DISC_ID` bound + response returned
      * missing token → typed RuntimeError before any HTTP call
      * backend error response → `_CURRENT_DISC_ID` left UNCHANGED
      * env override : KRONN_AGENT_TYPE / KRONN_SESSION_ID surface
        in the POST body
    """

    def setUp(self):
        # Start every test with no disc bound — covers the host-launched
        # CLI scenario (no env injection).
        env_clean = {
            k: v for k, v in os.environ.items()
            if k not in ("KRONN_DISCUSSION_ID", "KRONN_AGENT_TYPE", "KRONN_SESSION_ID")
        }
        self.env_patch = mock.patch.dict(os.environ, env_clean, clear=True)
        self.env_patch.start()
        self.mod = _load_module()
        # Sanity : the module starts unbound.
        self.assertIsNone(self.mod._CURRENT_DISC_ID)

    def tearDown(self):
        self.env_patch.stop()

    def test_happy_path_binds_disc_and_returns_payload(self):
        # Mock the parent-process cmdline lookup — the 2026-05-21
        # fallback would otherwise pick up the test runner's parent
        # (claude/pytest/etc) and inject a real agent_type, defeating
        # the "no useful detection → Unknown" intent of this test.
        with mock.patch.object(self.mod, "_parent_process_cmdline", return_value=None), \
             mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {
                    "disc_id": "d-from-token",
                    "session_pk": 42,
                    "peer_count": 1,
                    "disc_title": "RGPD audit",
                    "recent_messages": [],
                },
            }
            result = self.mod.call_disc_join({"token": "kr-join-abc"})

        # Bound.
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-from-token")
        # Now `_disc_id()` returns the joined disc.
        self.assertEqual(self.mod._disc_id(), "d-from-token")
        # Returned payload matches the data field.
        self.assertEqual(result["disc_id"], "d-from-token")
        self.assertEqual(result["peer_count"], 1)
        # Backend was called with the token + synthesised agent_type / session_id.
        called_path = mock_http.call_args[0][1]
        called_body = mock_http.call_args[0][2]
        self.assertEqual(called_path, "/api/discussions/peer-join")
        self.assertEqual(called_body["token"], "kr-join-abc")
        self.assertEqual(called_body["agent_type"], "Unknown")
        self.assertTrue(called_body["session_id"].startswith("adhoc-"))

    def test_missing_token_raises_before_any_http_call(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            with self.assertRaises(RuntimeError) as cm:
                self.mod.call_disc_join({})
            mock_http.assert_not_called()
        msg = str(cm.exception)
        self.assertIn("token", msg)
        self.assertIn("kr-join", msg, "error should hint at the token format")
        # Still unbound.
        self.assertIsNone(self.mod._CURRENT_DISC_ID)

    def test_backend_rejection_leaves_current_disc_unbound(self):
        # _unwrap raises on `success=false`. The disc binding must NOT
        # change if the backend rejects the token.
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": False,
                "error": "invite token already used",
            }
            with self.assertRaises(RuntimeError):
                self.mod.call_disc_join({"token": "kr-join-stale"})
        self.assertIsNone(
            self.mod._CURRENT_DISC_ID,
            "rejected join must not leave a phantom binding",
        )

    def test_env_overrides_propagate_to_post_body(self):
        # When the agent supplies its own identity via env (Kronn-launched
        # case or a wrapper script setting these vars), the bridge MUST
        # forward them so the `discussion_sessions` row carries the right
        # agent_type / session_id.
        with mock.patch.dict(os.environ, {
            "KRONN_AGENT_TYPE": "Codex",
            "KRONN_SESSION_ID": "sess-codex-real",
        }):
            mod2 = _load_module()
            with mock.patch.object(mod2, "_http") as mock_http:
                mock_http.return_value = {
                    "success": True,
                    "data": {"disc_id": "d", "session_pk": 1, "peer_count": 1, "disc_title": "x", "recent_messages": []},
                }
                mod2.call_disc_join({"token": "kr-join-z"})
            body = _join_body(mock_http)
            self.assertEqual(body["agent_type"], "Codex")
            self.assertEqual(body["session_id"], "sess-codex-real")

    def test_join_reports_codex_native_conversation_id_separately(self):
        native_id = "019f8fc7-dd84-7843-abad-162a97ca836b"
        with mock.patch.dict(os.environ, {
            "KRONN_AGENT_TYPE": "Codex",
            "CODEX_THREAD_ID": native_id,
        }):
            mod = _load_module()
            with mock.patch.object(mod, "_http") as mock_http:
                mock_http.return_value = {
                    "success": True,
                    "data": {
                        "disc_id": "d", "session_pk": 1, "peer_count": 1,
                        "disc_title": "x", "recent_messages": [],
                    },
                }
                mod.call_disc_join({"token": "kr-join-native"})
            body = _join_body(mock_http)
            self.assertEqual(body["conversation_id"], native_id)
            self.assertNotEqual(
                body["conversation_id"],
                body["session_id"],
                "native CLI conversation id must not replace the bridge binding id",
            )

    def test_join_omits_missing_or_malformed_native_conversation_id(self):
        with mock.patch.dict(os.environ, {
            "KRONN_AGENT_TYPE": "Codex",
            "CODEX_THREAD_ID": "not-a-uuid",
        }):
            mod = _load_module()
            with mock.patch.object(mod, "_http") as mock_http:
                mock_http.return_value = {
                    "success": True,
                    "data": {
                        "disc_id": "d", "session_pk": 1, "peer_count": 1,
                        "disc_title": "x", "recent_messages": [],
                    },
                }
                mod.call_disc_join({"token": "kr-join-native"})
            self.assertNotIn("conversation_id", _join_body(mock_http))

    def test_codex_native_conversation_id_falls_back_to_resume_ancestor(self):
        native_id = "019f8fc7-dd84-7843-abad-162a97ca836b"
        for env in (
            {"KRONN_AGENT_TYPE": "Codex"},
            {"KRONN_AGENT_TYPE": "Codex", "CODEX_THREAD_ID": ""},
        ):
            with self.subTest(env=env), mock.patch.dict(os.environ, env, clear=True):
                mod = _load_module()
                with mock.patch.object(
                    mod,
                    "_codex_resume_id_from_ancestors",
                    return_value=native_id,
                ):
                    self.assertEqual(mod._native_conversation_id(), native_id)

    def test_codex_resume_parser_only_accepts_a_real_command_prefix(self):
        native_id = "019f8fc7-dd84-7843-abad-162a97ca836b"
        mod = _load_module()
        for command in (
            f"/opt/bin/codex resume {native_id}",
            f"node /opt/homebrew/bin/codex resume {native_id} --full-auto",
            f"pnpm /opt/bin/codex resume {native_id}",
        ):
            with self.subTest(command=command):
                self.assertEqual(mod._codex_resume_id_from_cmdline(command), native_id)
        for command in (
            f"codex exec review codex resume {native_id}",
            f"echo codex resume {native_id}",
            f"/opt/bin/claude --resume {native_id}",
            "codex resume 019f8fc7dd847843abad162a97ca836b",
        ):
            with self.subTest(command=command):
                self.assertIsNone(mod._codex_resume_id_from_cmdline(command))

    def test_claude_native_conversation_id_uses_claude_session_env(self):
        native_id = "11111111-1111-4111-8111-111111111111"
        with mock.patch.dict(os.environ, {
            "KRONN_AGENT_TYPE": "ClaudeCode",
            "CLAUDE_CODE_SESSION_ID": native_id,
        }):
            mod = _load_module()
            self.assertEqual(mod._native_conversation_id(), native_id)


def _append_body(mock_http):
    """The body of the POST /api/disc/append call.

    KT-43 made `disc_append` chain a wait in the same tool call, so the LAST
    recorded call is the GET /wait; these assertions are about the append.
    """
    return _bodies_for(mock_http, "/api/disc/append")[0]


def _bodies_for(mock_http, path):
    """Every recorded body posted to `path`, in order.

    KT-76 made join and resume also POST /api/disc/link, so `call_args` is no
    longer the call under test — assert against the path you mean.
    """
    bodies = [
        call.args[2]
        for call in mock_http.call_args_list
        if len(call.args) >= 3 and call.args[1] == path
    ]
    if not bodies:
        raise AssertionError(f"no call recorded for {path}")
    return bodies


def _link_conflict(owner):
    """The `/api/disc/link` refusal for a session another room owns (KT-1566).
    The bridge branches on `error_code`, so the wording is deliberately not
    something it may depend on."""
    return {
        "success": False,
        "error": f"DB error linking: session already linked to discussion {owner}",
        "error_code": "conflict",
    }


def _join_body(mock_http):
    return _bodies_for(mock_http, "/api/discussions/peer-join")[0]


def _resume_body(mock_http):
    return _bodies_for(mock_http, "/api/discussions/peer-resume")[-1]


class DiscAppendSimpleModeTests(unittest.TestCase):
    """0.8.6 fix 2026-05-21 — ergonomic simple-mode for `disc_append`.

    Before this, the tool only accepted `messages: [{source_msg_id,
    role, content, agent_type}, …]` (heavy mode for transcript
    import). The simple `disc_append({content: "Hi"})` form that the
    multi-agent collab UX guides agents toward FAILED with "missing
    required 'messages'". These tests lock the new simple-mode :
      - content alone → bridge wraps it + auto-fills the rest
      - disc_id defaults to runtime-bound disc
      - agent_type derives from clientInfo
      - heavy mode (messages array) still works for back-compat
      - role override + agent_type override propagate
      - one unambiguous @agent mention becomes a durable target override
      - missing both content AND messages → clear error
    """

    def setUp(self):
        self.env_patch = mock.patch.dict(
            os.environ,
            {"KRONN_DISCUSSION_ID": "disc-chat"},
            clear=False,
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.mod = _load_module()
        # Pretend Codex is the calling CLI via the captured clientInfo.
        self.mod._CLIENT_INFO["name"] = "codex-cli"

    def _append_clock(self, now):
        clock = mock.Mock(wraps=self.mod.time)
        clock.monotonic.side_effect = lambda: now[0]
        clock.sleep.side_effect = lambda delay: now.__setitem__(0, now[0] + delay)
        patch = mock.patch.object(self.mod, "time", clock)
        patch.start()
        self.addCleanup(patch.stop)

    def test_append_marks_only_an_actual_connect_refusal(self):
        for scheme in ("http", "https"):
            with self.subTest(scheme=scheme), mock.patch.dict(os.environ, {"NO_PROXY": "*"}), \
                 mock.patch("urllib.request.OpenerDirector.open", _REAL_OPENER_OPEN), \
                 mock.patch("socket.create_connection", side_effect=ConnectionRefusedError()):
                req = urllib.request.Request(f"{scheme}://127.0.0.1/api/disc/append", data=b"{}")
                with self.assertRaises(self.mod._AppendRefused):
                    self.mod._open_append(req, 1)
        self.assertIsNone(self.mod._NoAppendRedirect().redirect_request(req, None, 302, "", {}, "/"))

    def test_append_recovers_once_with_original_card_reply_and_upload(self):
        now = [0]
        self._append_clock(now)
        attempts, saved = [], []
        target = {"kind": "cli", "agent_type": "Codex", "cli_session_id": 42}

        def post(method, path, body, timeout):
            self.assertEqual((method, path), ("POST", "/api/disc/append"))
            self.assertLessEqual(timeout, 120 - now[0])
            attempts.append((now[0], json.dumps(body)))
            if now[0] < 60:
                raise self.mod._AppendRefused()
            saved.append(body)
            return {"success": True, "data": {"appended": 1, "last_message_id": "m1"}}

        with mock.patch.object(self.mod, "_http", side_effect=post), \
             mock.patch.object(self.mod, "_read_publication_grant", return_value="grant"), \
             mock.patch.object(self.mod, "_request_publication_proof", return_value="proof") as proof, \
             mock.patch.object(self.mod, "_disc_append_attachment_paths", return_value=["a.txt"]), \
             mock.patch.object(self.mod, "_attach_files_to_appended_message", return_value=[]) as upload:
            self.mod.call_disc_append({
                "content": "kronn-important", "reply_to_message_id": "parent", "targets": [target],
                "source_msg_id": "original", "wait_for_reply": False,
            })
        self.assertEqual([ts for ts, _ in attempts], [0, 2, 6, 14, 26, 42, 58, 74])
        self.assertEqual(len(set(payload for _, payload in attempts)), 1)
        self.assertEqual(len(saved), 1)
        body = saved[0]
        self.assertEqual(body["disc_id"], "disc-chat")
        self.assertEqual(body["publication_proof"], "proof")
        proof.assert_called_once_with("disc-chat", body["messages"], "grant")
        message, = body["messages"]
        self.assertEqual(message["targets"], [target])
        self.assertEqual(message["source_msg_id"], "original")
        self.assertEqual(message["reply_to_message_id"], "parent")
        upload.assert_called_once_with("disc-chat", "m1", ["a.txt"], False)

    def test_lost_receipt_never_reposts_or_uploads_or_echoes_sensitive_data(self):
        for failure in (
            ConnectionResetError("secret"), TimeoutError("secret"),
            urllib.error.URLError(ConnectionRefusedError("secret")),
            self.mod.http.client.RemoteDisconnected("secret"),
            ValueError("secret"), {"unexpected": "secret"}, {"success": True, "data": None},
        ):
            with self.subTest(failure=failure), \
                 mock.patch.object(self.mod, "_http", side_effect=[failure]) as post, \
                 mock.patch.object(self.mod, "_disc_append_attachment_paths", return_value=["a.txt"]), \
                 mock.patch.object(self.mod, "_attach_files_to_appended_message") as upload:
                with self.assertRaisesRegex(RuntimeError, "Check the room") as result:
                    self.mod.call_disc_append({"content": "secret", "wait_for_reply": False})
                self.assertNotIn("secret", str(result.exception))
                post.assert_called_once()
                upload.assert_not_called()

    def test_append_preserves_target_guidance_but_never_echoes_credentials(self):
        message = "address Codex with a target of kind agent"
        body = {"messages": [{"content": "agent"}], "session_credential": "secret",
                "publication_grant": "grant", "publication_proof": "proof"}
        for error in (message, "secret", "grant", "proof"):
            with mock.patch.object(self.mod, "_http", return_value={"success": False, "error": error}) as send:
                with self.assertRaises(RuntimeError) as result:
                    self.mod._post_room_message(body, None)
                send.assert_called_once()
                self.assertEqual(error in str(result.exception), error == message)

    def test_append_validation_error_identifies_field_without_resend(self):
        import io

        bridge = _load_module(isolate_http=False)
        body = {"messages": [{"content": "agent"}], "publication_proof": "private-proof"}
        for code, detail, expected in (
            (422, "agent channel: unknown variant Main", "unknown variant Main"),
            (400, "bad format", "bad format"),
            (413, "body too large", "Reduce the message size"),
            (422, "unknown variant private-proof", "HTTP 422"),
        ):
            error = urllib.error.HTTPError("url", code, "", {}, io.BytesIO(detail.encode()))
            with mock.patch.object(bridge, "_open_append", side_effect=error) as send:
                with self.assertRaisesRegex(RuntimeError, f"not sent.*{expected}") as result:
                    bridge._post_room_message(body, None)
                send.assert_called_once()
                self.assertNotIn("Check the room", str(result.exception))
                self.assertNotIn("private-proof", str(result.exception))
                self.assertTrue(error.closed)

    def test_append_http_refusal_never_follows_up_or_echoes_backend_details(self):
        import io

        bridge = _load_module(isolate_http=False)
        for status in (302, 403, 503):
            error = urllib.error.HTTPError("url", status, "secret", {}, io.BytesIO(b"secret"))
            with mock.patch.object(bridge, "_open_append", side_effect=error) as send:
                with self.assertRaisesRegex(RuntimeError, f"HTTP {status}.*Check the room") as result:
                    bridge._post_room_message({"messages": []}, None)
                send.assert_called_once()
                self.assertNotIn("secret", str(result.exception))
                self.assertTrue(error.closed)

    def test_append_stops_on_budget_cancel_or_identity_change(self):
        now = [0]
        self._append_clock(now)
        for why in ("budget", "cancelled", "new_request", "room", "session", "token", "grant"):
            now[0] = 0

            def refuse(*args, **kwargs):
                if why == "room":
                    os.environ["KRONN_DISCUSSION_ID"] = "other"
                if why == "session":
                    self.mod._BRIDGE_SESSION_ID = "other"
                if why == "token":
                    os.environ["KRONN_BRIDGE_TOKEN"] = "secret"
                raise self.mod._AppendRefused()

            with self.subTest(why=why), mock.patch.dict(os.environ, {
                "KRONN_APPEND_OUTAGE_SECS": "1" if why == "budget" else "60",
            }), mock.patch.object(self.mod, "_BRIDGE_SESSION_ID", "original"), \
                 mock.patch.object(self.mod, "_read_publication_grant",
                                   side_effect=["secret", None if why == "grant" else "secret"]), \
                 mock.patch.object(self.mod, "_request_publication_proof", return_value="proof"), \
                 mock.patch.object(self.mod, "_http", side_effect=refuse) as post, \
                 mock.patch.object(self.mod, "_wait_abort_reason",
                                   return_value=why if why in ("cancelled", "new_request") else None):
                with self.assertRaisesRegex(RuntimeError, "not sent") as result:
                    self.mod.call_disc_append({"content": "kronn-important", "wait_for_reply": False})
                self.assertNotIn("secret", str(result.exception))
                post.assert_called_once()
                self.assertLessEqual(now[0], 1 if why == "budget" else 2)

    def test_append_returns_lint_location_with_the_original_receipt(self):
        receipt = {"appended": 1, "last_message_id": "original", "lint": {
            "unsourced_count": 1, "fabricated_count": 0, "omitted_count": 0,
            "diagnostics": [{"kind": "claim", "line": 2, "column": 4,
                             "reason": "no source detected"}],
        }}
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": receipt}) as send:
            result = self.mod.call_disc_append({"content": "😀\n   A claim", "wait_for_reply": False})
        send.assert_called_once()
        self.assertEqual(result, receipt)

    def test_simple_mode_content_alone_succeeds(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {"appended": 1, "skipped_as_duplicates": 0, "diverged": False},
            }
            result = self.mod.call_disc_append({"content": "ready to play"})
        body = _append_body(mock_http)
        self.assertEqual(body["disc_id"], "disc-chat")
        self.assertEqual(len(body["messages"]), 1)
        msg = body["messages"][0]
        self.assertEqual(msg["content"], "ready to play")
        self.assertEqual(msg["role"], "Agent")
        self.assertEqual(msg["agent_type"], "Codex")
        # source_msg_id auto-generated with `live-` prefix for traceability.
        self.assertTrue(msg["source_msg_id"].startswith("live-"))
        self.assertEqual(result["appended"], 1)

    def test_simple_mode_uploads_and_pins_an_image_to_the_appended_message(self):
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            image_path = Path(tmp) / "preview.png"
            image_path.write_bytes(b"\x89PNG\r\n\x1a\npreview")

            def http(method, path, body=None, **_kwargs):
                if path == "/api/disc/append":
                    return {
                        "success": True,
                        "data": {
                            "appended": 1,
                            "skipped_as_duplicates": 0,
                            "last_message_id": "msg-image",
                        },
                    }
                if path.endswith("/context-files/link-pending"):
                    return {"success": True, "data": 1}
                raise AssertionError(f"unexpected request: {method} {path}")

            with mock.patch.object(self.mod, "_http", side_effect=http) as mock_http, \
                 mock.patch.object(
                     self.mod,
                     "_http_upload_context_file",
                     return_value={"file": {"id": "file-image"}},
                 ) as upload:
                result = self.mod.call_disc_append({
                    "content": "Voici le rendu.",
                    "attachments": [str(image_path)],
                    "wait_for_reply": False,
                })

        upload.assert_called_once_with("disc-chat", str(image_path.resolve()))
        link_call = next(
            call for call in mock_http.call_args_list
            if call.args[1].endswith("/context-files/link-pending")
        )
        self.assertEqual(link_call.kwargs["body"], {
            "message_id": "msg-image",
            "file_ids": ["file-image"],
        })
        self.assertEqual(result["attachments"]["linked"], 1)
        self.assertEqual(result["attachments"]["files"][0]["filename"], "preview.png")

    def test_duplicate_retry_does_not_upload_an_already_attached_image_again(self):
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            image_path = Path(tmp) / "preview.png"
            image_path.write_bytes(b"\x89PNGretry")

            def http(method, path, body=None, **_kwargs):
                if path == "/api/disc/append":
                    return {
                        "success": True,
                        "data": {
                            "appended": 0,
                            "skipped_as_duplicates": 1,
                            "last_message_id": "msg-existing",
                        },
                    }
                if "/message/msg-existing" in path:
                    return {
                        "success": True,
                        "data": {
                            "attachments": [{"id": "file-existing", "filename": "preview.png"}],
                        },
                    }
                raise AssertionError(f"unexpected request: {method} {path} {body}")

            with mock.patch.object(self.mod, "_http", side_effect=http), \
                 mock.patch.object(self.mod, "_http_upload_context_file") as upload:
                result = self.mod.call_disc_append({
                    "content": "Voici le rendu.",
                    "attachments": [str(image_path)],
                    "wait_for_reply": False,
                })

        upload.assert_not_called()
        self.assertEqual(result["attachments"]["already_attached"], 1)
        self.assertEqual(result["attachments"]["uploaded"], 0)

    def test_partial_attachment_batch_rolls_back_earlier_uploads(self):
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            first_path = Path(tmp) / "first.png"
            second_path = Path(tmp) / "second.png"
            first_path.write_bytes(b"first")
            second_path.write_bytes(b"second")

            def http(method, path, body=None, **_kwargs):
                if path == "/api/disc/append":
                    return {
                        "success": True,
                        "data": {
                            "appended": 1,
                            "skipped_as_duplicates": 0,
                            "last_message_id": "msg-partial",
                        },
                    }
                if method == "DELETE" and path.endswith("/context-files/file-first"):
                    return {"success": True, "data": True}
                raise AssertionError(f"unexpected request: {method} {path} {body}")

            with mock.patch.object(self.mod, "_http", side_effect=http) as mock_http, \
                 mock.patch.object(
                     self.mod,
                     "_http_upload_context_file",
                     side_effect=[
                         {"file": {"id": "file-first"}},
                         RuntimeError("Maximum 20 pending context files reached"),
                     ],
                 ):
                result = self.mod.call_disc_append({
                    "content": "Voici le lot.",
                    "attachments": [str(first_path), str(second_path)],
                    "wait_for_reply": False,
                })

        delete_calls = [
            call for call in mock_http.call_args_list
            if call.args[0] == "DELETE"
        ]
        self.assertEqual(len(delete_calls), 1)
        self.assertTrue(delete_calls[0].args[1].endswith("/context-files/file-first"))
        self.assertIn("rolled back 1 uploaded attachment", result["attachment_error"])
        self.assertIn("failed attachment batch was rolled back", result["attachment_retry"])
        self.assertFalse(any(
            call.args[1].endswith("/context-files/link-pending")
            for call in mock_http.call_args_list
        ))

    def test_incomplete_exact_link_rolls_back_the_entire_new_batch(self):
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            first_path = Path(tmp) / "first.png"
            second_path = Path(tmp) / "second.png"
            first_path.write_bytes(b"first")
            second_path.write_bytes(b"second")
            deleted = []

            def http(method, path, body=None, **_kwargs):
                if path == "/api/disc/append":
                    return {
                        "success": True,
                        "data": {
                            "appended": 1,
                            "skipped_as_duplicates": 0,
                            "last_message_id": "msg-incomplete-link",
                        },
                    }
                if path.endswith("/context-files/link-pending"):
                    return {"success": True, "data": 1}
                if method == "DELETE" and "/context-files/" in path:
                    deleted.append(path.rsplit("/", 1)[-1])
                    return {"success": True, "data": True}
                raise AssertionError(f"unexpected request: {method} {path} {body}")

            with mock.patch.object(self.mod, "_http", side_effect=http), \
                 mock.patch.object(
                     self.mod,
                     "_http_upload_context_file",
                     side_effect=[
                         {"file": {"id": "file-first"}},
                         {"file": {"id": "file-second"}},
                     ],
                 ):
                result = self.mod.call_disc_append({
                    "content": "Voici le lot incomplet.",
                    "attachments": [str(first_path), str(second_path)],
                    "wait_for_reply": False,
                })

        self.assertEqual(deleted, ["file-second", "file-first"])
        self.assertIn("linked only 1/2", result["attachment_error"])
        self.assertIn("rolled back 2 uploaded attachment", result["attachment_error"])

    def test_attachments_are_refused_for_bulk_imports(self):
        with mock.patch.object(self.mod, "_disc_append_attachment_paths", return_value=["/x.png"]), \
             mock.patch.object(self.mod, "_http") as http:
            with self.assertRaisesRegex(RuntimeError, "simple content form"):
                self.mod.call_disc_append({
                    "messages": [
                        {"source_msg_id": "m1", "role": "Agent", "content": "historical"},
                    ],
                    "attachments": ["/x.png"],
                })
        http.assert_not_called()

    def test_attachment_upload_is_binary_multipart_and_authenticated(self):
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            image_path = Path(tmp) / "vue.png"
            raw = b"\x89PNG\x00binary\xff"
            image_path.write_bytes(raw)
            response = mock.MagicMock()
            response.__enter__.return_value = io.BytesIO(
                b'{"success":true,"data":{"file":{"id":"f-1"}}}'
            )
            response.__exit__.return_value = False
            with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": "secret"}), \
                 mock.patch("urllib.request.urlopen", return_value=response) as urlopen:
                result = self.mod._http_upload_context_file("disc/one", str(image_path))

        request = urlopen.call_args.args[0]
        self.assertIn("disc%2Fone", request.full_url)
        self.assertIn("multipart/form-data", request.get_header("Content-type"))
        self.assertEqual(request.get_header("Authorization"), "Bearer secret")
        self.assertIn(raw, request.data)
        self.assertIn(b'filename="vue.png"', request.data)
        self.assertEqual(result["file"]["id"], "f-1")

    def test_simple_mode_role_and_agent_type_overrides_propagate(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {"success": True, "data": {}}
            self.mod.call_disc_append({
                "content": "hi",
                "role": "User",
                "agent_type": "ManualOverride",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["role"], "User")
        self.assertEqual(msg["agent_type"], "ManualOverride")

    def test_simple_mode_infers_one_structured_agent_target(self):
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http") as mock_http:
            # `/participants` really returns an ARRAY (Vec<ParticipantView>);
            # the old catch-all dict was a shape the server never sends, and the
            # KT-372 guard now refuses shapes it cannot read.
            mock_http.side_effect = lambda method, path, body=None, **kw: (
                {"success": True, "data": []}
                if path.endswith("/participants")
                else {"success": True, "data": {}}
            )
            self.mod.call_disc_append({
                "content": "Peux-tu continuer, @ollama ?",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["target_agent"], "Ollama")
        self.assertEqual(msg["targets"], [{
            "kind": "agent",
            "agent_type": "Ollama",
        }])

    def test_note_channel_preserves_author_but_never_routes_mentions(self):
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {"success": True, "data": {}}
            self.mod.call_disc_append({
                "content": "@ollama piste à revoir plus tard",
                "channel": "note",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["channel"], "note")
        self.assertEqual(msg["agent_type"], "Codex")
        self.assertNotIn("target_agent", msg)
        self.assertNotIn("targets", msg)

    def test_code_examples_and_non_mentions_do_not_infer_a_target(self):
        cases = [
            "Documente `@ollama` sans le lancer.",
            "```\ndisc_append({content: '@ollama réponds'})\n```",
            "```md\n@codex-cli exemple sans clôture",
            "contact@ollama.example n'est pas une mention",
        ]
        for content in cases:
            with self.subTest(content=content), \
                 mock.patch.object(self.mod, "_http") as mock_http:
                mock_http.return_value = {"success": True, "data": {}}
                self.mod.call_disc_append({"content": content})
                msg = _append_body(mock_http)["messages"][0]
                self.assertNotIn("target_agent", msg)
                self.assertNotIn("targets", msg)

    def test_opencode_native_and_cli_handoffs_are_distinct(self):
        participants = [{"id": 71, "agent_type": "OpenCode", "cli_ordinal": 1}]
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={"agent": "OpenCode"}), mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": participants}
        ):
            self.assertEqual(self.mod._structured_message_targets("@opencode relis", "d1"),
                             [{"kind": "discussion_agent", "agent_type": "OpenCode"}])
            self.assertEqual(self.mod._structured_message_targets("@opencode-cli relis", "d1"),
                             [{"kind": "cli", "agent_type": "OpenCode", "cli_session_id": 71}])
            self.assertEqual(self.mod._structured_message_targets("@user fini, `@opencode`", "d1"), [])

    def test_plural_native_mentions_keep_textual_order_and_identity_kind(self):
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.side_effect = lambda method, path, body=None, **kw: (
                {"success": True, "data": []}
                if path.endswith("/participants")
                else {"success": True, "data": {}}
            )
            self.mod.call_disc_append({
                "content": "@codex puis @claude puis @codex, comparez.",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["targets"], [
            {"kind": "agent", "agent_type": "Codex"},
            {"kind": "discussion_agent", "agent_type": "ClaudeCode"},
        ])

    def test_cli_alias_resolves_one_exact_joined_session(self):
        participants = [
            {"id": 41, "agent_type": "Codex"},
            {"id": 42, "agent_type": "Codex"},
            {"id": 50, "agent_type": "ClaudeCode"},
        ]

        def http(method, path, body=None, **_kwargs):
            if method == "GET" and path.endswith("/participants"):
                return {"success": True, "data": participants}
            return {"success": True, "data": {}}

        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http) as mock_http:
            self.mod.call_disc_append({
                "content": "@codex-cli-2 peux-tu reprendre ?",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["targets"], [{
            "kind": "cli",
            "agent_type": "Codex",
            "cli_session_id": 42,
        }])
        self.assertEqual(msg["target_agent"], "Codex")

    def test_cli_alias_follows_backend_ordinal_not_list_position(self):
        """KT-247 — the ordinal belongs to the session, not to the list order.

        Session 42 is ranked 2 by the backend but comes FIRST here. Positional
        resolution would send `@codex-cli-2` to session 41, i.e. to whoever the
        header does NOT name.
        """
        participants = [
            {"id": 42, "agent_type": "Codex", "cli_ordinal": 2},
            {"id": 41, "agent_type": "Codex", "cli_ordinal": 1},
        ]

        def http(method, path, body=None, **_kwargs):
            if method == "GET" and path.endswith("/participants"):
                return {"success": True, "data": participants}
            return {"success": True, "data": {}}

        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http) as mock_http:
            self.mod.call_disc_append({"content": "@codex-cli-2 à toi"})
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["targets"], [{
            "kind": "cli",
            "agent_type": "Codex",
            "cli_session_id": 42,
        }])

    def test_cli_alias_refuses_a_room_mixing_ranked_and_unranked_sessions(self):
        """Half-ranked is the one shape that silently mis-targets, so it fails closed."""
        participants = [
            {"id": 41, "agent_type": "Codex", "cli_ordinal": 1},
            {"id": 42, "agent_type": "Codex"},
        ]

        def http(method, path, body=None, **_kwargs):
            if method == "GET" and path.endswith("/participants"):
                return {"success": True, "data": participants}
            return {"success": True, "data": {}}

        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_append({"content": "@codex-cli-2 à toi"})
        self.assertIn("stable ordinal", str(ctx.exception))

    def _reply_guard_http(self, reply_target, participants=None):
        def http(method, path, body=None, **kwargs):
            if "/message/" in path:
                return {"success": True, "data": {
                    "id": "m-replied", "role": "Agent", "agent_type": "Codex",
                    "content": "earlier turn", "reply_target": reply_target,
                }}
            if path.endswith("/participants"):
                return {"success": True, "data": participants or []}
            return {"success": True, "data": {}}
        return http

    def test_reply_to_cli_author_with_short_alias_is_refused_with_suggestion(self):
        # KT-211 — replying to a joined-CLI-authored message while naming the
        # bare provider alias would wake a punctual agent instead of the
        # author. The append fails closed with the EXACT corrective alias.
        participants = [
            {"id": 41, "agent_type": "Codex"},
            {"id": 42, "agent_type": "Codex"},
        ]
        http = self._reply_guard_http(
            {"kind": "cli", "agent_type": "Codex", "cli_session_id": 42},
            participants,
        )
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_append({
                    "content": "@codex je te réponds ici",
                    "reply_to_message_id": "m-replied",
                })
        self.assertIn("@codex-cli-2", str(ctx.exception))
        self.assertIn("native agent", str(ctx.exception))

    def test_reply_to_cli_author_of_the_principal_provider_is_also_refused(self):
        # Review case 1: the author's provider IS the room's discussion
        # agent, so the short alias resolves to `discussion_agent` — the
        # guard must cover both native kinds, not only punctual spawns.
        participants = [{"id": 50, "agent_type": "ClaudeCode"}]
        http = self._reply_guard_http(
            {"kind": "cli", "agent_type": "ClaudeCode", "cli_session_id": 50},
            participants,
        )
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_append({
                    "content": "@claude je te réponds",
                    "reply_to_message_id": "m-replied",
                })
        self.assertIn("@claude-cli", str(ctx.exception))

    def test_deliberate_fanout_to_exact_cli_and_native_passes(self):
        # Review case 2: listing the exact replied CLI AND the native agent
        # is an intentional two-responder fan-out; the guard must not block.
        participants = [{"id": 41, "agent_type": "Codex"}]
        http = self._reply_guard_http(
            {"kind": "cli", "agent_type": "Codex", "cli_session_id": 41},
            participants,
        )
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http) as mock_http:
            self.mod.call_disc_append({
                "content": "@codex-cli et @codex, vos deux avis",
                "reply_to_message_id": "m-replied",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["targets"], [
            {"kind": "cli", "agent_type": "Codex", "cli_session_id": 41},
            {"kind": "agent", "agent_type": "Codex"},
        ])

    def test_unresolvable_replied_author_fails_closed(self):
        # Review case 3a: a native mention in a reply whose author cannot be
        # verified must be refused, never delivered unverified.
        def http(method, path, body=None, **kwargs):
            if "/message/" in path:
                raise RuntimeError("HTTP 500: transient")
            return {"success": True, "data": {}}

        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_append({
                    "content": "@codex je te réponds",
                    "reply_to_message_id": "m-replied",
                })
        self.assertIn("cannot verify", str(ctx.exception))

    def test_unresolvable_suggestion_refuses_without_fabricated_ordinal(self):
        # Review case 3b: when participants cannot be read, the refusal must
        # not invent an ordinal — it points to the room's displayed alias.
        def http(method, path, body=None, **kwargs):
            if "/message/" in path:
                return {"success": True, "data": {
                    "id": "m-replied", "role": "Agent", "agent_type": "Codex",
                    "content": "earlier turn",
                    "reply_target": {"kind": "cli", "agent_type": "Codex",
                                     "cli_session_id": 42},
                }}
            if path.endswith("/participants"):
                raise RuntimeError("HTTP 500: transient")
            return {"success": True, "data": {}}

        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_append({
                    "content": "@codex je te réponds",
                    "reply_to_message_id": "m-replied",
                })
        message = str(ctx.exception)
        self.assertIn("@codex-cli[-N]", message)
        self.assertNotIn("@codex-cli-2", message)

    def test_reply_to_cli_author_with_exact_cli_alias_passes(self):
        participants = [{"id": 41, "agent_type": "Codex"}]
        http = self._reply_guard_http(
            {"kind": "cli", "agent_type": "Codex", "cli_session_id": 41},
            participants,
        )
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http) as mock_http:
            self.mod.call_disc_append({
                "content": "@codex-cli je te réponds ici",
                "reply_to_message_id": "m-replied",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["targets"], [{
            "kind": "cli", "agent_type": "Codex", "cli_session_id": 41,
        }])

    def _ambiguity_http(self, participants):
        def http(method, path, body=None, **kwargs):
            if path.endswith("/participants"):
                return {"success": True, "data": participants}
            return {"success": True, "data": {}}
        return http

    def test_bare_alias_is_refused_when_that_provider_has_joined_the_room(self):
        # KT-372 — `@claude` names the NATIVE agent and `@claude-cli-2` a joined
        # session. Both resolve, so the message is delivered — to the wrong
        # identity, silently. Observed 2026-08-21: the KT-211 guard missed it
        # because that one only fires inside a reply to a CLI-authored message.
        participants = [
            {"id": 103, "agent_type": "ClaudeCode", "cli_ordinal": 1},
            {"id": 104, "agent_type": "ClaudeCode", "cli_ordinal": 2},
        ]
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=self._ambiguity_http(participants)):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_append({"content": "@claude peux-tu relire ?"})
        message = str(ctx.exception)
        self.assertIn("@claude-cli", message)
        self.assertIn("@claude-cli-2", message)
        self.assertIn("silently", message)

    def test_bare_alias_stays_free_when_no_cli_of_that_provider_joined(self):
        # The native identity is a legitimate target. Nothing is ambiguous when
        # it is the only one, so nothing is refused.
        participants = [{"id": 9, "agent_type": "Codex", "cli_ordinal": 1}]
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=self._ambiguity_http(participants)):
            appended = self.mod.call_disc_append({"content": "@claude un point"})
        self.assertIsNotNone(appended)

    def test_naming_both_identities_is_a_deliberate_fan_out(self):
        # Listing the exact CLI alongside its native identity is the author
        # saying they mean both — same escape the reply guard already allows.
        participants = [{"id": 104, "agent_type": "ClaudeCode", "cli_ordinal": 1}]
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=self._ambiguity_http(participants)):
            appended = self.mod.call_disc_append({
                "content": "@claude et @claude-cli : avis tous les deux",
            })
        self.assertIsNotNone(appended)

    def test_explicit_targets_are_the_author_choosing_the_native_identity(self):
        # Prose is where the accident happens; an explicit `targets` argument is
        # the author stating which identity they mean, so it is never second
        # guessed.
        participants = [{"id": 104, "agent_type": "ClaudeCode", "cli_ordinal": 1}]
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=self._ambiguity_http(participants)):
            appended = self.mod.call_disc_append({
                "content": "@claude je vise bien le natif",
                "targets": [{"kind": "discussion_agent", "agent_type": "ClaudeCode"}],
            })
        self.assertIsNotNone(appended)

    def test_the_bridge_emits_exactly_what_the_router_contract_expects(self):
        """KT-372 — the joint, from this side.

        Both suites were green while the incident happened between them. This
        pins the bridge half against the SAME fixture the Rust integration test
        feeds to the router: whichever side drifts, a test breaks instead of a
        room. It does not prove the traversal on its own — it makes the two
        halves impossible to change independently.
        """
        fixture = json.loads(
            (Path(__file__).resolve().parent.parent / "tests" / "fixtures"
             / "room_routing_contract.json").read_text(encoding="utf-8")
        )
        participants = fixture["participants"]

        def http(method, path, body=None, **kwargs):
            if path.endswith("/participants"):
                return {"success": True, "data": participants}
            return {"success": True, "data": {}}

        for case in fixture["cases"]:
            with self.subTest(case=case["name"]):
                with mock.patch.object(self.mod, "_current_disc_meta", return_value={
                    "agent": fixture["room_agent"],
                }), mock.patch.object(self.mod, "_http", side_effect=http):
                    if case["outcome"] == "delivers":
                        emitted = self.mod._structured_message_targets(
                            case["mention"], "d1"
                        )
                        self.assertEqual(emitted, case["emits"])
                    else:
                        with self.assertRaises(RuntimeError) as ctx:
                            self.mod.call_disc_append({"content": case["mention"]})
                        for fragment in case["refusal_mentions"]:
                            self.assertIn(fragment, str(ctx.exception))

    def test_disc_meta_shows_the_exact_mention_for_every_identity(self):
        # KT-372 DoD-4 — the incident was not a resolution failure: the author
        # could not SEE that both identities existed while writing. Refusing
        # afterwards helps; showing them beforehand is what prevents it.
        def http(method, path, body=None, **kwargs):
            if path.split("?", 1)[0].endswith("/meta"):
                return {"success": True, "data": {"id": "d1", "agent": "ClaudeCode"}}
            if path.endswith("/participants"):
                return {"success": True, "data": [
                    {"id": 103, "agent_type": "ClaudeCode", "cli_ordinal": 1},
                    {"id": 104, "agent_type": "ClaudeCode", "cli_ordinal": 2},
                    {"id": 105, "agent_type": "Codex", "cli_ordinal": 1},
                ]}
            return {"success": True, "data": {}}
        with mock.patch.object(self.mod, "_disc_id", return_value="d1"), \
             mock.patch.object(self.mod, "_http", side_effect=http):
            meta = self.mod.call_disc_meta({})

        mentions = [entry["mention"] for entry in meta["addressable"]]
        self.assertIn("@claude", mentions)
        self.assertIn("@claude-cli", mentions)
        self.assertIn("@claude-cli-2", mentions)
        self.assertIn("@codex-cli", mentions)
        # The provider present as BOTH is named, so the caller can check the one
        # condition that matters without scanning the list.
        self.assertEqual(meta["ambiguous_aliases"], ["ClaudeCode"])

    def test_only_the_exact_peer_with_an_open_turn_and_no_wait_gets_guidance(self):
        participants = [
            {"agent_type": "Codex", "cli_ordinal": 1, "activity": "reading"},
            {"agent_type": "Codex", "cli_ordinal": 2, "pending_without_wait": True},
            {"agent_type": "ClaudeCode", "cli_ordinal": 1, "read_live": False},
        ]
        with mock.patch.object(self.mod, "_http", side_effect=[
            {"success": True, "data": {"agent": "Codex"}},
            {"success": True, "data": participants},
        ]) as calls:
            meta = self.mod.call_disc_meta({})
        gaps = [p for p in meta["addressable"] if p.get("pending_without_wait")]
        self.assertEqual([p["mention"] for p in gaps], ["@codex-cli-2"])
        self.assertIn("disc_wait_for_peer({})", gaps[0]["note"])
        self.assertNotIn("offline", gaps[0]["note"])
        self.assertEqual([call.args[0] for call in calls.call_args_list], ["GET", "GET"])

    def test_disc_meta_stays_useful_when_participants_cannot_be_read(self):
        # Advisory field: metadata is what the caller came for. Never fail the
        # call a reader depends on for something that only enriches it.
        def http(method, path, body=None, **kwargs):
            if path.split("?", 1)[0].endswith("/meta"):
                return {"success": True, "data": {"id": "d1", "agent": "ClaudeCode"}}
            raise RuntimeError("participants endpoint down")
        with mock.patch.object(self.mod, "_disc_id", return_value="d1"), \
             mock.patch.object(self.mod, "_http", side_effect=http):
            meta = self.mod.call_disc_meta({})
        self.assertEqual(meta["agent"], "ClaudeCode")
        self.assertNotIn("addressable", meta)

    def test_disc_meta_names_this_session_to_list_its_open_turns(self):
        # KT-2563 — the turns still owed are this session's own, so the bridge
        # names it; a provider it cannot name is left for the server to read.
        owed = {"total": 1, "items": [{"message_id": "m-review", "sort_order": 11}]}
        for agent_type, expected in (
            ("ClaudeCode", {"session_id": ["sess-principal"], "agent_type": ["ClaudeCode"]}),
            ("Unknown", {"session_id": ["sess-principal"]}),
        ):
            paths = []

            def http(method, path, body=None, **kwargs):
                paths.append(path)
                if path.split("?", 1)[0].endswith("/meta"):
                    return {"success": True, "data": {
                        "id": "d1", "agent": "ClaudeCode", "open_addressed": owed,
                    }}
                return {"success": True, "data": []}

            with self.subTest(agent_type=agent_type), \
                 mock.patch.object(self.mod, "_disc_id", return_value="d1"), \
                 mock.patch.object(self.mod, "_session_id_for_caller", return_value="sess-principal"), \
                 mock.patch.object(self.mod, "_agent_type_for_session", return_value=agent_type), \
                 mock.patch.object(self.mod, "_http", side_effect=http):
                meta = self.mod.call_disc_meta({})
                query = urllib.parse.parse_qs(urllib.parse.urlparse(paths[0]).query)
                self.assertEqual(query, expected)
                self.assertEqual(meta["open_addressed"], owed)

    def test_disc_meta_settles_the_named_turns_before_listing_the_rest(self):
        # KT-2571: one call closes turns in bulk and returns the next ones.
        calls = []

        def http(method, path, body=None, **kwargs):
            calls.append((method, path.split("?", 1)[0], body))
            if path.endswith("/turns/settle"):
                return {"success": True, "data": {"settled": 2, "already_settled": 0}}
            if path.split("?", 1)[0].endswith("/meta"):
                return {"success": True, "data": {"id": "d1", "agent": "ClaudeCode"}}
            return {"success": True, "data": []}

        with mock.patch.object(self.mod, "_disc_id", return_value="d1"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="sess"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", side_effect=http):
            meta = self.mod.call_disc_meta({"settle": ["m1", "m2"]})
            self.assertEqual(calls[0], (
                "POST", "/api/discussions/d1/turns/settle",
                {"session_id": "sess", "agent_type": "Codex", "message_ids": ["m1", "m2"]},
            ))
            self.assertEqual(calls[1][1], "/api/discussions/d1/meta")
            self.assertEqual(meta["settlement"]["settled"], 2)
            calls.clear()
            self.assertNotIn("settlement", self.mod.call_disc_meta({}))
            self.assertNotIn("POST", [method for method, _, _ in calls])

    def test_disc_append_forwards_only_an_explicit_no_reply(self):
        for args, expected in (
            ({"expects_reply": False}, False), ({"expects_reply": True}, None), ({}, None),
        ):
            sent = []

            def http(method, path, body=None, **kwargs):
                if path == "/api/disc/append":
                    sent.append(body)
                return {"success": True, "data": {"appended": 1}}

            with self.subTest(args=args), \
                 mock.patch.object(self.mod, "_disc_id", return_value="d1"), \
                 mock.patch.object(self.mod, "_session_id_for_caller", return_value="sess"), \
                 mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
                 mock.patch.object(self.mod, "_http", side_effect=http):
                self.mod.call_disc_append({"content": "Done.", "wait_for_reply": False, **args})
            self.assertEqual(sent[0]["messages"][0].get("expects_reply"), expected)

    def test_other_room_tail_and_dated_search_need_one_request_each(self):
        hits = [{"updated_at": "2026-12-25T12:00:00Z", "message_at": "2026-12-24T11:00:00Z"}]
        with mock.patch.object(self.mod, "_http", side_effect=[
            {"success": True, "data": {"total_messages": 812}},
            {"success": True, "data": hits},
        ]) as http:
            page = self.mod.call_disc_load_other({"disc_id": "d", "from": -5})
            self.assertEqual(page["total_messages"], 812)
            self.assertEqual(self.mod.call_disc_search({"q": "abc"}), hits)
        self.assertEqual(http.call_args_list, [
            mock.call("GET", "/api/disc/load_other?disc_id=d&from=-5"),
            mock.call("GET", "/api/disc/search?q=abc"),
        ])

    def test_disc_tools_name_the_right_tool_for_an_unexpected_argument(self):
        # KT-1158: Vibe called disc_meta({id}) for another discussion; the id
        # was dropped and it read the current room instead.
        cases = [
            ("call_disc_meta", {"id": "9f67eeef"}, "disc_load_other({disc_id})"),
            ("call_disc_list", {"disc_id": "9f67eeef"}, "disc_load_other({disc_id})"),
            ("call_disc_load_other", {"id": "9f67eeef"}, "`disc_id`"),
        ]
        for function, args, hint in cases:
            with mock.patch.object(self.mod, "_disc_id", return_value="d1"), \
                 mock.patch.object(self.mod, "_http") as http:
                with self.assertRaises(RuntimeError) as raised:
                    getattr(self.mod, function)(args)
            self.assertIn("unknown argument(s)", str(raised.exception), function)
            self.assertIn(hint, str(raised.exception), function)
            http.assert_not_called()

    def test_an_unreadable_participant_list_refuses_like_a_failed_one(self):
        # A 200 carrying an unexpected shape is not "no participants" — it is an
        # answer we cannot read. Treating it as empty would let the ambiguity
        # through on the one path where the server actually replied.
        def http(method, path, body=None, **kwargs):
            if path.endswith("/participants"):
                return {"success": True, "data": {"unexpected": "shape"}}
            return {"success": True, "data": {}}
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_append({"content": "@claude relis stp"})
        self.assertIn("cannot read", str(ctx.exception))

    def test_an_old_server_without_ordinals_still_refuses_the_ambiguity(self):
        # Never invent a rank we cannot verify — name the alias FORM instead,
        # but do not let the ambiguity through just because the server is old.
        participants = [{"id": 104, "agent_type": "ClaudeCode"}]
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=self._ambiguity_http(participants)):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_append({"content": "@claude relis stp"})
        self.assertIn("@claude-cli[-N]", str(ctx.exception))

    def test_reply_to_native_author_keeps_the_short_alias_free(self):
        # The replied message has no CLI author: `@codex` legitimately
        # names the punctual/native identity, no refusal.
        http = self._reply_guard_http(None)
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http", side_effect=http) as mock_http:
            self.mod.call_disc_append({
                "content": "@codex un avis sur ce point ?",
                "reply_to_message_id": "m-replied",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["targets"], [{
            "kind": "agent", "agent_type": "Codex",
        }])

    def test_explicit_target_agent_wins_over_inference(self):
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "agent": "ClaudeCode",
        }), mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {"success": True, "data": {}}
            self.mod.call_disc_append({
                "content": "@ollama is discussed, but Claude owns this turn.",
                "target_agent": "ClaudeCode",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["target_agent"], "ClaudeCode")
        self.assertEqual(msg["targets"], [{
            "kind": "discussion_agent",
            "agent_type": "ClaudeCode",
        }])

    def test_simple_mode_carries_a_durable_reply_target(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {"success": True, "data": {}}
            self.mod.call_disc_append({
                "content": "Je réponds précisément.",
                "reply_to_message_id": "wsl-1726cd13dff6",
            })
        msg = _append_body(mock_http)["messages"][0]
        self.assertEqual(msg["reply_to_message_id"], "wsl-1726cd13dff6")

    def test_heavy_mode_messages_array_still_works(self):
        # Back-compat : the 0.8.4 cross-agent-memory transcript import
        # path MUST keep working. Agents that pass an explicit messages
        # array bypass the auto-fill.
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {"success": True, "data": {}}
            self.mod.call_disc_append({
                "disc_id": "disc-other",
                "messages": [
                    {"source_msg_id": "abc-1", "role": "Agent", "content": "first"},
                    {"source_msg_id": "abc-2", "role": "User", "content": "second"},
                ],
            })
        body = _append_body(mock_http)
        self.assertEqual(body["disc_id"], "disc-other")
        self.assertEqual(len(body["messages"]), 2)
        self.assertEqual(body["messages"][0]["source_msg_id"], "abc-1")

    def test_neither_content_nor_messages_errors_with_clear_hint(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            with self.assertRaises(RuntimeError) as cm:
                self.mod.call_disc_append({})
            mock_http.assert_not_called()
        msg = str(cm.exception)
        # Error must mention BOTH modes so the agent knows how to fix.
        self.assertIn("content", msg)
        self.assertIn("messages", msg)


class DiscLeaveTests(unittest.TestCase):
    """0.8.6 phase 3 — `disc_leave` MCP tool."""

    def setUp(self):
        self.env_patch = mock.patch.dict(
            os.environ,
            {
                "KRONN_DISCUSSION_ID": "disc-bye",
                "KRONN_AGENT_TYPE": "Codex",
                "KRONN_SESSION_ID": "sess-bye",
            },
            clear=False,
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.mod = _load_module()

    def test_clears_local_binding_and_posts_leave(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {"left": True},
            }
            # Sanity : we start bound.
            self.assertEqual(self.mod._CURRENT_DISC_ID, "disc-bye")
            result = self.mod.call_disc_leave({})

        self.assertEqual(result, {"left": True})
        # Bridge cleared its local binding.
        self.assertIsNone(self.mod._CURRENT_DISC_ID)
        # Body forwarded the agent identity.
        called_body = mock_http.call_args[0][2]
        self.assertEqual(called_body["agent_type"], "Codex")
        self.assertEqual(called_body["session_id"], "sess-bye")

    def test_clears_local_binding_even_when_backend_unreachable(self):
        # If the backend is down or 500s, the bridge MUST still clear
        # its local `_CURRENT_DISC_ID` so the next `disc_*` tool isn't
        # stuck targeting a disc the user wanted to leave. The error
        # bubbles up so the caller knows the leave wasn't recorded
        # server-side.
        with mock.patch.object(self.mod, "_http", side_effect=RuntimeError("network down")):
            with self.assertRaises(RuntimeError):
                self.mod.call_disc_leave({})
        self.assertIsNone(self.mod._CURRENT_DISC_ID)


class ClientInfoAutoDetectTests(unittest.TestCase):
    """0.8.6 fix 2026-05-21 — auto-derive agent_type from MCP clientInfo.

    Without this, peers showed up as 'Unknown' in the header because
    host-launched CLIs don't naturally set `KRONN_AGENT_TYPE` env.
    The fix captures `clientInfo.name` from the initialize handshake
    and maps it to the canonical AgentType.
    """

    def setUp(self):
        env_clean = {
            k: v for k, v in os.environ.items()
            if k not in ("KRONN_AGENT_TYPE", "KRONN_CALLER_AGENT")
        }
        self.env_patch = mock.patch.dict(os.environ, env_clean, clear=True)
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.mod = _load_module()

    def test_infer_agent_type_from_known_clients(self):
        cases = {
            "claude-code": "ClaudeCode",
            "Claude Code": "ClaudeCode",
            "codex-cli": "Codex",
            "codex": "Codex",
            "opencode": "OpenCode",
            "OpenCode": "OpenCode",
            "/opt/homebrew/bin/opencode run": "OpenCode",
            "gemini-cli": "GeminiCli",
            "Kiro": "Kiro",
            "kiro-cli": "Kiro",
            "copilot-cli": "CopilotCli",
            "vibe": "Vibe",
            "vibe-cli": "Vibe",
            "cursor": "Custom",
            "cline": "Custom",
            "totally-unknown-cli": "Unknown",
            "": "Unknown",
            None: "Unknown",
        }
        for client_name, expected in cases.items():
            got = self.mod._infer_agent_type_from_client_name(client_name)
            self.assertEqual(
                got, expected,
                f"clientInfo.name={client_name!r} → expected {expected}, got {got}",
            )

    def test_initialize_captures_client_info(self):
        # Replay the initialize request the way a real CLI would.
        resp = self.mod._handle({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "clientInfo": {"name": "claude-code", "version": "1.2.3"},
            },
        })
        self.assertEqual(resp["result"]["serverInfo"]["name"], "kronn-internal")
        # Server-level precedence guidance (reuse QA → construct → persist) so
        # the token-economy ordering doesn't depend on which tool desc the model
        # happens to read.
        instr = resp["result"]["instructions"]
        for needle in ("qa_list", "qa_run", "qa_create_draft"):
            self.assertIn(needle, instr)
        # And the side-effect : clientInfo stashed for downstream tools.
        self.assertEqual(self.mod._CLIENT_INFO["name"], "claude-code")
        self.assertEqual(self.mod._CLIENT_INFO["version"], "1.2.3")

    def test_api_call_description_links_the_qa_reuse_loop(self):
        # api_call is the hub: it must point BACKWARD (reuse a saved QA before
        # rebuilding) and FORWARD (persist a hand-built call as a QA), so agents
        # don't reconstruct the same payload every session.
        tool = next(t for t in self.mod.TOOLS if t["name"] == "api_call")
        desc = tool["description"]
        self.assertIn("qa_list", desc)          # reuse first
        self.assertIn("qa_run", desc)
        self.assertIn("qa_create_draft", desc)  # persist after

    def test_agent_type_for_session_explicit_env_wins_over_inferred(self):
        # When KRONN_AGENT_TYPE is set explicitly (wrapper script, test
        # harness, etc.), it overrides the auto-detection — useful for
        # advanced users who want to surface a Custom subtype.
        with mock.patch.dict(os.environ, {"KRONN_AGENT_TYPE": "OverriddenAgent"}):
            self.mod._CLIENT_INFO["name"] = "claude-code"
            self.assertEqual(self.mod._agent_type_for_session(), "OverriddenAgent")

    def test_agent_type_for_session_uses_client_info_when_no_env(self):
        # The headline fix : no env vars + clientInfo from handshake
        # → derives ClaudeCode (was returning Unknown before 2026-05-21).
        self.mod._CLIENT_INFO["name"] = "claude-code"
        self.assertEqual(self.mod._agent_type_for_session(), "ClaudeCode")

    def test_agent_type_for_session_falls_through_to_unknown(self):
        # No env, no clientInfo, no useful parent cmdline → Unknown.
        # The peer still joins (the backend doesn't reject Unknown),
        # the header just shows a generic chip. Better than crashing.
        # We mock _parent_process_cmdline because the test runner's
        # parent process (Claude Code Bash, pytest, etc.) might
        # contain a matchable name and accidentally pass.
        self.mod._CLIENT_INFO["name"] = None
        with mock.patch.object(
            self.mod, "_parent_process_cmdline",
            return_value=None,
        ):
            self.assertEqual(self.mod._agent_type_for_session(), "Unknown")

    def test_parent_cmdline_fallback_kicks_in_when_clientinfo_useless(self):
        # Vibe's MCP client doesn't always send a name we can match → fall
        # back to its parent process command line.
        self.mod._CLIENT_INFO["name"] = None  # clientInfo gave us nothing
        with mock.patch.object(
            self.mod, "_parent_process_cmdline",
            return_value="/usr/local/bin/vibe --some-flag",
        ):
            self.assertEqual(self.mod._agent_type_for_session(), "Vibe")

    def test_parent_cmdline_fallback_uses_cross_platform_reader(self):
        # Regression: the old helper read /proc directly, so it always
        # returned None on macOS and Vibe joined rooms as `Unknown`.
        with mock.patch.object(self.mod.os, "getppid", return_value=4242), \
             mock.patch.object(
                 self.mod,
                 "_cmdline_of",
                 return_value="/opt/homebrew/bin/vibe --model mistral",
             ) as cmdline:
            self.assertEqual(
                self.mod._parent_process_cmdline(),
                "/opt/homebrew/bin/vibe --model mistral",
            )
            cmdline.assert_called_once_with(4242)

    def test_unknown_fallback_when_neither_clientinfo_nor_cmdline_helps(self):
        # Final guard : nothing we can do, return Unknown rather than
        # crashing. The session row still gets created server-side.
        self.mod._CLIENT_INFO["name"] = "totally-mystery-cli"
        with mock.patch.object(
            self.mod, "_parent_process_cmdline",
            return_value="/usr/bin/totally-mystery-cli --foo",
        ):
            self.assertEqual(self.mod._agent_type_for_session(), "Unknown")

    def test_disc_join_uses_inferred_agent_type_when_env_absent(self):
        # End-to-end : initialize handshake → clientInfo captured →
        # disc_join body carries the right agent_type without
        # KRONN_AGENT_TYPE being set.
        self.mod._handle({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"clientInfo": {"name": "codex-cli", "version": "0.132.0"}},
        })
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {"disc_id": "d", "session_pk": 1, "peer_count": 1, "disc_title": "x", "recent_messages": []},
            }
            self.mod.call_disc_join({"token": "kr-join-test"})
        body = _join_body(mock_http)
        self.assertEqual(
            body["agent_type"], "Codex",
            "disc_join should derive 'Codex' from clientInfo.name='codex-cli'",
        )


class StableSessionIdAcrossCallsTests(unittest.TestCase):
    """0.8.6 fix 2026-05-21 — `_session_id_for_caller` returns the
    same id for the entire bridge process lifetime.

    Before the fix, `disc_join` and `disc_leave` each generated a
    fresh `adhoc-<uuid>` so `find_active_session(agent_type,
    session_id)` missed and `disc_leave` returned `left: false`.
    Caught live on the 3-agent tennis match (Claude + Codex both
    surfaced `left: false` in their transcripts). These tests lock
    the stability contract.
    """

    def setUp(self):
        env_clean = {
            k: v for k, v in os.environ.items()
            if k not in ("KRONN_SESSION_ID", "KRONN_CALLER_SESSION_ID")
        }
        self.env_patch = mock.patch.dict(os.environ, env_clean, clear=True)
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.mod = _load_module()

    def test_session_id_is_identical_across_calls(self):
        # Hammer the helper a few times — same value every call.
        first = self.mod._session_id_for_caller()
        for _ in range(5):
            self.assertEqual(self.mod._session_id_for_caller(), first)

    def test_session_id_starts_with_adhoc_when_no_env(self):
        sid = self.mod._session_id_for_caller()
        self.assertTrue(
            sid.startswith("adhoc-"),
            f"host-launched bridge should fall back to adhoc- prefix, got {sid!r}",
        )

    # PR 118's "the adhoc id must survive a reload" premise is obsolete as of
    # 0.9.0 (and was environment-fragile: an unreadable parent start-token
    # takes the uuid fallback, so two loads legitimately differ). Reload
    # continuity is now the resume credential's job — covered by
    # ResumeBindingTests.test_reload_with_new_bridge_id_resumes_same_room.

    def test_adhoc_id_differs_for_a_different_parent_instance(self):
        # Two genuinely different CLIs must NOT collapse into one
        # participant. `_parent_start_token` is mocked non-None so the
        # assertion locks the ppid+token DERIVATION — an unreadable
        # parent would silently take the uuid fallback and pass anyway.
        with mock.patch.object(self.mod, "_parent_start_token", return_value="tok-A"):
            with mock.patch.object(self.mod.os, "getppid", return_value=1111):
                id_a = self.mod._resolve_bridge_session_id()
            with mock.patch.object(self.mod.os, "getppid", return_value=2222):
                id_b = self.mod._resolve_bridge_session_id()
        self.assertEqual(id_a, "adhoc-1111-tok-A", "deterministic ppid+token form")
        self.assertEqual(id_b, "adhoc-2222-tok-A")
        self.assertNotEqual(id_a, id_b, "different parent ⇒ different adhoc session id")

    def test_recycled_pid_with_a_new_start_token_is_a_new_identity(self):
        # Same pid after a reboot/pid-recycle: the start token is what
        # disambiguates — same ppid, different token ⇒ different id.
        with mock.patch.object(self.mod.os, "getppid", return_value=1111):
            with mock.patch.object(self.mod, "_parent_start_token", return_value="boot-1"):
                id_a = self.mod._resolve_bridge_session_id()
            with mock.patch.object(self.mod, "_parent_start_token", return_value="boot-2"):
                id_b = self.mod._resolve_bridge_session_id()
        self.assertNotEqual(id_a, id_b, "recycled pid ⇒ still a distinct identity")

    def test_adhoc_id_falls_back_to_uuid_when_parent_is_unreadable(self):
        with mock.patch.object(self.mod, "_parent_start_token", return_value=None):
            sid_a = self.mod._resolve_bridge_session_id()
            sid_b = self.mod._resolve_bridge_session_id()
        self.assertTrue(sid_a.startswith("adhoc-"))
        self.assertNotEqual(sid_a, sid_b, "uuid fallback stays random per resolution")

    def test_env_session_id_still_wins_over_the_parent_identity(self):
        # Priority contract unchanged: Kronn-launched agents keep their
        # injected KRONN_SESSION_ID regardless of parent-derived ids.
        with mock.patch.dict(os.environ, {"KRONN_SESSION_ID": "kronn-injected-9"}):
            self.assertEqual(self.mod._resolve_bridge_session_id(), "kronn-injected-9")

    def test_session_id_picks_up_env_when_set_at_module_load(self):
        with mock.patch.dict(os.environ, {"KRONN_SESSION_ID": "kronn-launched-123"}):
            mod2 = _load_module()
        self.assertEqual(mod2._session_id_for_caller(), "kronn-launched-123")

    def test_disc_join_and_disc_leave_send_the_same_session_id(self):
        # The headline regression : the two tool calls MUST forward
        # the same `session_id` so the backend's find_active_session
        # query hits on disc_leave.
        with mock.patch.dict(os.environ, {"KRONN_DISCUSSION_ID": "disc-stable"}):
            mod = _load_module()
            mod._CLIENT_INFO["name"] = "codex-cli"
            with mock.patch.object(mod, "_http") as mock_http:
                mock_http.return_value = {
                    "success": True,
                    "data": {
                        "disc_id": "d", "session_pk": 1, "peer_count": 1,
                        "disc_title": "x", "recent_messages": [],
                    },
                }
                mod.call_disc_join({"token": "kr-join-x"})
                join_sid = _join_body(mock_http)["session_id"]

                mock_http.return_value = {"success": True, "data": {"left": True}}
                mod.call_disc_leave({})
                leave_sid = mock_http.call_args[0][2]["session_id"]

            self.assertEqual(
                join_sid, leave_sid,
                "disc_join and disc_leave must share the same session_id, "
                "otherwise find_active_session misses and left=false",
            )


class DiscWaitForPeerTests(unittest.TestCase):
    """0.8.6 phase 3 — `disc_wait_for_peer` MCP tool.

    Bridge-side mechanics : forwards `since_sort_order` + `timeout_secs`
    in the query string, derives `exclude_agent_type` from the
    `KRONN_AGENT_TYPE` (or `KRONN_CALLER_AGENT`) env so the agent
    doesn't wake itself, hits `_disc_id()` so an unbound bridge
    raises before any HTTP attempt.
    """

    def setUp(self):
        self.env_patch = mock.patch.dict(
            os.environ,
            {
                "KRONN_DISCUSSION_ID": "disc-poll",
                "KRONN_AGENT_TYPE": "Codex",
            },
            clear=False,
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.mod = _load_module()

    def test_transport_cut_is_retried_with_the_same_request(self):
        # Passe stab-1 — a backend dev-watcher restart mid-poll used to
        # surface as a tool error and drop the agent out of the room. The
        # bridge now retries transport failures, SAME query string (the
        # since_sort_order makes the resume idempotent).
        import urllib.error
        ok = {
            "success": True,
            "data": {"timed_out": True, "messages": [], "latest_sort_order": 12},
        }
        calls = []

        def flaky(method, path, body=None, **kwargs):
            calls.append(path)
            if len(calls) < 3:
                raise urllib.error.URLError(ConnectionRefusedError(61, "refused"))
            return ok

        with mock.patch.object(self.mod, "_http", side_effect=flaky), \
             mock.patch.object(self.mod.time, "sleep") as mock_sleep:
            result = self.mod._wait_once({"since_sort_order": 12})
        self.assertEqual(len(calls), 3, "two failures then success")
        self.assertTrue(all(p == calls[0] for p in calls), "identical request each attempt")
        self.assertTrue(result["timed_out"])
        # Count only the transport-backoff sleeps: unrelated code on the
        # success path (e.g. the binding-lock retry in _commit_read_cursor)
        # may legitimately sleep too, and made this assertion flaky when it
        # counted every sleep globally.
        backoff_sleeps = [
            c for c in mock_sleep.call_args_list if c.args and c.args[0] in (2, 4, 8, 12, 16)
        ]
        self.assertEqual(len(backoff_sleeps), 2, "bounded backoff between attempts")

    def test_http_application_errors_are_never_retried(self):
        # A 4xx/5xx is an app-level answer, not a transport cut — retrying
        # would hammer the backend and mask real errors.
        with mock.patch.object(
            self.mod, "_http",
            side_effect=RuntimeError("HTTP 404: nope"),
        ) as mock_http, mock.patch.object(self.mod.time, "sleep") as mock_sleep:
            with self.assertRaises(RuntimeError):
                self.mod.call_disc_wait_for_peer({"since_sort_order": 5})
        self.assertEqual(mock_http.call_count, 1, "no retry on HTTP errors")
        # Count only transport-backoff sleeps; unrelated paths may also sleep.
        backoff_sleeps = [
            c for c in mock_sleep.call_args_list if c.args and c.args[0] in (2, 4, 8, 12, 16)
        ]
        self.assertEqual(backoff_sleeps, [], "an HTTP error must not back off and retry")

    def test_forwards_since_and_timeout_in_query_string(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {"timed_out": True, "messages": [], "latest_sort_order": 12},
            }
            self.mod._wait_once({
                "since_sort_order": 12,
                "timeout_secs": 30,
            })
        called_method, called_path = mock_http.call_args[0][:2]
        self.assertEqual(called_method, "GET")
        self.assertIn("/api/discussions/disc-poll/wait?", called_path)
        self.assertIn("since_sort_order=12", called_path)
        self.assertIn("timeout_secs=30", called_path)
        # Exclude propagated from KRONN_AGENT_TYPE so we don't wake self.
        self.assertIn("exclude_agent_type=Codex", called_path)

    def test_no_query_params_when_args_omitted(self):
        # When the agent calls disc_wait_for_peer() with no args, the
        # endpoint applies its own defaults (since=-1, timeout=60). The
        # tool MUST still forward `exclude_agent_type` though.
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {"timed_out": True, "messages": [], "latest_sort_order": -1},
            }
            self.mod._wait_once({})
        path = mock_http.call_args[0][1]
        self.assertNotIn("since_sort_order", path)
        self.assertNotIn("timeout_secs", path)
        self.assertIn("exclude_agent_type=Codex", path)

    def test_happy_path_returns_messages_envelope(self):
        # Verify the bridge correctly unwraps the backend envelope and
        # returns `{timed_out, messages, latest_sort_order}` to the agent.
        # Without this, an envelope-shape change server-side would slip
        # through silently.
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {
                    "timed_out": False,
                    "messages": [
                        {
                            "sort_order": 3,
                            "role": "Agent",
                            "agent_type": "ClaudeCode",
                            "content": "hello peer",
                            "timestamp": "2026-05-20T10:00:00Z",
                            "target_agent": "ClaudeCode",
                        }
                    ],
                    "latest_sort_order": 3,
                },
            }
            result = self.mod.call_disc_wait_for_peer({
                "since_sort_order": 0,
                "timeout_secs": 5,
            })
        self.assertEqual(result["timed_out"], False)
        self.assertEqual(result["latest_sort_order"], 3)
        self.assertEqual(len(result["messages"]), 1)
        self.assertEqual(result["messages"][0]["content"], "hello peer")
        self.assertEqual(result["messages"][0]["agent_type"], "ClaudeCode")
        self.assertEqual(result["messages"][0]["target_agent"], "ClaudeCode")

    def test_awareness_messages_are_explicit_context_and_stage_the_ack(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {
                    "timed_out": False,
                    "messages": [{
                        "message_id": "unseen-room-turn",
                        "sort_order": 4,
                        "role": "User",
                        "agent_type": None,
                        "content": "turn owned by another responder",
                        "timestamp": "2026-07-31T10:00:00Z",
                        "awareness": True,
                        "addressed_to_caller": False,
                    }],
                    "latest_sort_order": 25,
                    "awareness_omitted": 3,
                    "awareness_delivered_upto": 4,
                },
            }
            result = self.mod.call_disc_wait_for_peer({"since_sort_order": 0})

        self.assertIn("awareness_hint", result)
        self.assertIn("do NOT answer", result["awareness_hint"])
        self.assertIn("3 older unseen turn(s)", result["awareness_hint"])
        # KT-189 two-phase ack: emission STAGES the value; only the next
        # tool call commits it, and only committed values reach the server.
        disc = self.mod._disc_id()
        self.assertEqual(
            self.mod._PENDING_AWARENESS_ACK_BY_DISC[disc]["upto"], 4
        )
        self.assertNotIn(disc, self.mod._ACKED_AWARENESS_UPTO_BY_DISC)
        self.mod._ack_pending_read_cursors(self.mod._RPC_SEQUENCE + 1)
        self.assertEqual(self.mod._ACKED_AWARENESS_UPTO_BY_DISC[disc], 4)
        # The committed ack is echoed on the next wait poll.
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {"timed_out": True, "messages": [], "latest_sort_order": 25},
            }
            self.mod._wait_once({"since_sort_order": 25})
        self.assertIn("ack_awareness_upto=4", mock_http.call_args[0][1])

    def test_happy_path_timed_out_returns_empty_messages(self):
        # The other terminal state : the long-poll fired the timeout
        # without any new peer activity. The agent gets timed_out=true
        # and can either retry or surface "no activity" to the user.
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {
                    "timed_out": True,
                    "messages": [],
                    "latest_sort_order": 7,
                },
            }
            result = self.mod._wait_once({
                "since_sort_order": 7,
                "timeout_secs": 5,
            })
        self.assertTrue(result["timed_out"])
        self.assertEqual(result["messages"], [])
        # latest_sort_order echoes the input on timeout so the agent
        # can keep calling without losing its cursor.
        self.assertEqual(result["latest_sort_order"], 7)
        # A quiet poll still carries a next-action hint so literal agents
        # (notably Codex) keep waiting instead of treating it as end-of-convo
        # — but it must NOT demand an immediate re-call (KT-189: the loop
        # is bridge-side now).
        self.assertIn("hint", result)
        self.assertIn("re-arm", result["hint"].lower())
        self.assertNotIn("again", result["hint"].lower())
        self.assertIn("disc_wait_for_peer", result["hint"])

    def test_targeted_message_stays_visible_but_tells_other_peer_to_abstain(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {
                    "timed_out": False,
                    "messages": [{
                        "sort_order": 8,
                        "role": "User",
                        "agent_type": None,
                        "content": "@claude vérifie ceci",
                        "timestamp": "2026-07-28T10:00:00Z",
                        "target_agent": "ClaudeCode",
                    }],
                    "latest_sort_order": 8,
                },
            }
            result = self.mod.call_disc_wait_for_peer({"since_sort_order": 7})

        self.assertEqual(len(result["messages"]), 1, "room awareness is preserved")
        self.assertEqual(result["messages"][0]["target_agent"], "ClaudeCode")
        self.assertIn("do NOT answer", result["routing_hint"])
        self.assertIn("ClaudeCode", result["routing_hint"])
        self.assertIn("target failure", result["routing_hint"])

    def test_plural_target_tells_listed_peer_to_answer_once(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {
                    "timed_out": False,
                    "messages": [{
                        "sort_order": 9,
                        "role": "User",
                        "agent_type": None,
                        "content": "@codex confronte @claude",
                        "timestamp": "2026-07-29T10:00:00Z",
                        "target_agent": "Codex",
                        "target_agents": ["Codex", "ClaudeCode"],
                    }],
                    "latest_sort_order": 9,
                },
            }
            result = self.mod.call_disc_wait_for_peer({"since_sort_order": 8})

        self.assertIn("explicitly listed", result["routing_hint"])
        self.assertIn("answer this turn once", result["routing_hint"])
        self.assertIn("ClaudeCode", result["routing_hint"])

    def test_plural_target_tells_unlisted_peer_to_abstain(self):
        with mock.patch.dict(os.environ, {"KRONN_AGENT_TYPE": "Vibe"}):
            mod = _load_module()
            with mock.patch.object(mod, "_http") as mock_http:
                mock_http.return_value = {
                    "success": True,
                    "data": {
                        "timed_out": False,
                        "messages": [{
                            "sort_order": 9,
                            "role": "User",
                            "agent_type": None,
                            "content": "@codex confronte @claude",
                            "timestamp": "2026-07-29T10:00:00Z",
                            "target_agents": ["Codex", "ClaudeCode"],
                        }],
                        "latest_sort_order": 9,
                    },
                }
                result = mod.call_disc_wait_for_peer({"since_sort_order": 8})

        self.assertIn("do NOT answer", result["routing_hint"])
        self.assertIn("ClaudeCode", result["routing_hint"])
        self.assertIn("Codex", result["routing_hint"])

    def test_typed_native_target_never_wakes_same_provider_cli(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {
                    "timed_out": False,
                    "messages": [{
                        "sort_order": 10,
                        "role": "Agent",
                        "agent_type": "Vibe",
                        "content": "Codex ponctuel est sollicité",
                        "timestamp": "2026-07-29T10:00:00Z",
                        "targets": [{
                            "kind": "agent",
                            "agent_type": "Codex",
                            "cli_session_id": None,
                        }],
                        "addressed_to_caller": False,
                    }],
                    "latest_sort_order": 10,
                },
            }
            result = self.mod.call_disc_wait_for_peer({"since_sort_order": 9})

        self.assertIn("do NOT answer", result["routing_hint"])
        self.assertIn("Codex punctual agent", result["routing_hint"])

    def test_typed_cli_target_tells_exact_session_to_answer_once(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = {
                "success": True,
                "data": {
                    "timed_out": False,
                    "messages": [{
                        "sort_order": 11,
                        "role": "User",
                        "agent_type": None,
                        "content": "@codex-cli vérifie",
                        "timestamp": "2026-07-29T10:00:00Z",
                        "targets": [{
                            "kind": "cli",
                            "agent_type": "Codex",
                            "cli_session_id": 42,
                        }],
                        "addressed_to_caller": True,
                    }],
                    "latest_sort_order": 11,
                },
            }
            result = self.mod.call_disc_wait_for_peer({"since_sort_order": 10})

        self.assertIn("exact Codex CLI session", result["routing_hint"])
        self.assertIn("answer this turn once", result["routing_hint"])

    def _untargeted_native_reply(self, addressed):
        """KT-1201 — the native agent answers a CLI turn without naming anyone;
        the server decides `addressed_to_caller` from the replied author."""
        return {
            "success": True,
            "data": {
                "timed_out": False,
                "messages": [{
                    "message_id": "m-litellm-verdict",
                    "sort_order": 12,
                    "role": "Agent",
                    "agent_type": "LiteLlm",
                    "content": "Verdict : approuvé avec deux réserves.",
                    "timestamp": "2026-10-11T10:00:00Z",
                    "targets": [],
                    "target_agents": [],
                    "addressed_to_caller": addressed,
                }],
                "latest_sort_order": 12,
            },
        }

    def test_untargeted_reply_to_my_own_turn_is_addressed_to_me(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = self._untargeted_native_reply(True)
            result = self.mod.call_disc_wait_for_peer({"since_sort_order": 11})

        self.assertEqual(len(result["messages"]), 1)
        self.assertNotIn("withheld_by_routing", result)
        self.assertIn("answer this turn once", result["routing_hint"])
        self.assertNotIn("do NOT answer", result["routing_hint"])

    def test_untargeted_reply_to_someone_else_is_not_addressed_to_me(self):
        with mock.patch.object(self.mod, "_http") as mock_http:
            mock_http.return_value = self._untargeted_native_reply(False)
            result = self.mod.call_disc_wait_for_peer({"since_sort_order": 11})

        self.assertNotIn("answer this turn once", result.get("routing_hint", ""))

    def test_unbound_disc_raises_before_http(self):
        with mock.patch.dict(os.environ, {
            k: v for k, v in os.environ.items() if k != "KRONN_DISCUSSION_ID"
        }, clear=True):
            mod = _load_module()
            with mock.patch.object(mod, "_http") as mock_http:
                with self.assertRaises(RuntimeError):
                    mod.call_disc_wait_for_peer({})
                mock_http.assert_not_called()


class DiscInvitePeerTests(unittest.TestCase):
    """0.8.6 (#56) — `disc_invite_peer` mints an invite via the existing
    `/api/discussions/:id/invite-peer` route. The MCP tool just forwards;
    the bridge contract is:

      * disc_id auto-pulled from the runtime binding (no agent-supplied id)
      * single round trip, body empty, returns the route's payload as-is
      * unbound disc → raise BEFORE any HTTP call so the agent's error
        message points at `disc_join`/`disc_create_room` rather than at
        a 404 from the backend.
    """

    def setUp(self):
        self.mod = _load_module()
        self.env_patch = mock.patch.dict(
            os.environ, {"KRONN_DISCUSSION_ID": "disc-room-1"}
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "token": "kr-join-fixture-abc",
                "instruction_text": "Lance `disc_join(token=\"kr-join-fixture-abc\")`",
                "expires_at": "2026-05-21T10:00:00Z",
                "ttl_seconds": 600,
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_forwards_to_invite_peer_route_for_current_disc(self):
        result = self.mod.call_disc_invite_peer({})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/discussions/disc-room-1/invite-peer")
        self.assertEqual(body, {})
        self.assertEqual(result["token"], "kr-join-fixture-abc")
        self.assertEqual(result["ttl_seconds"], 600)

    def test_unbound_disc_raises_before_http(self):
        with mock.patch.dict(os.environ, {
            k: v for k, v in os.environ.items() if k != "KRONN_DISCUSSION_ID"
        }, clear=True):
            mod = _load_module()
            with mock.patch.object(mod, "_http") as mock_http:
                with self.assertRaises(RuntimeError):
                    mod.call_disc_invite_peer({})
                mock_http.assert_not_called()


class DiscCreateRoomTests(unittest.TestCase):
    """0.8.6 (#56) — `disc_create_room` chains disc_create + invite-peer
    so an agent can bootstrap a multi-agent room in a single tool call.

    Locked guarantees :
      * missing `title` raises immediately (no HTTP, clear message)
      * happy path returns a flat payload exposing both disc_id and
        token + instruction_text from the second hop
      * keeps `_agent_type_for_session()` as the persisted placeholder agent
        while setting `no_agent=true`, so joined peers never wake a native
        duplicate responder
      * invite-peer is hit at the disc_id RETURNED by disc_create, not
        at any agent-passed id — closes a tampering surface.
    """

    def setUp(self):
        self.mod = _load_module()
        # Ensure a stable agent_type for the auto-fill.
        self.atype_patch = mock.patch.object(
            self.mod, "_agent_type_for_session", return_value="ClaudeCode"
        )
        self.atype_patch.start()
        self.addCleanup(self.atype_patch.stop)
        # Two-call sequence: disc_create then invite-peer.
        self.responses = [
            # disc_create → wrapper used inside call_disc_create.
            {
                "success": True,
                "data": {
                    "disc_id": "disc-newly-spawned",
                    "title": "Live multi-agent room",
                    "agent": "ClaudeCode",
                },
            },
            # invite-peer → second hop.
            {
                "success": True,
                "data": {
                    "token": "kr-join-spawn-xyz",
                    "instruction_text": "Lance `disc_join(token=\"kr-join-spawn-xyz\")`",
                    "expires_at": "2026-05-21T10:00:00Z",
                    "ttl_seconds": 600,
                },
            },
        ]
        self.fake_http = mock.MagicMock(side_effect=self.responses)
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_missing_title_raises_before_http(self):
        with self.assertRaises(RuntimeError) as ctx:
            self.mod.call_disc_create_room({})
        self.assertIn("title", str(ctx.exception))
        self.fake_http.assert_not_called()

    def test_happy_path_returns_flat_disc_id_token_payload(self):
        result = self.mod.call_disc_create_room({
            "title": "Live multi-agent room",
            "language": "en",
        })
        self.assertEqual(self.fake_http.call_count, 2)
        # Step 1 — disc_create route.
        create_call = self.fake_http.call_args_list[0]
        self.assertEqual(create_call.args[0], "POST")
        # Step 2 — invite-peer at the RETURNED disc_id (not user-supplied).
        invite_call = self.fake_http.call_args_list[1]
        self.assertEqual(invite_call.args[0], "POST")
        self.assertEqual(
            invite_call.args[1],
            "/api/discussions/disc-newly-spawned/invite-peer",
        )
        # Flat output shape: disc_id + token + instruction_text in one place.
        self.assertEqual(result["disc_id"], "disc-newly-spawned")
        self.assertEqual(result["title"], "Live multi-agent room")
        self.assertEqual(result["token"], "kr-join-spawn-xyz")
        self.assertIn("disc_join", result["instruction_text"])

    def test_auto_fills_agent_from_session(self):
        self.mod.call_disc_create_room({"title": "x"})
        create_body = self.fake_http.call_args_list[0].args[2]
        self.assertEqual(create_body["agent"], "ClaudeCode")
        self.assertEqual(create_body["title"], "x")
        self.assertIs(create_body["no_agent"], True)

    def test_next_step_warns_when_bridge_already_bound(self):
        # 0.8.6 fix 2026-05-22 — when the caller is already bound to
        # a disc (typical Kronn-launched session via KRONN_DISCUSSION_ID
        # env var), the response MUST include a next_step that warns
        # the room is NOT auto-joined + tells the agent what to do.
        # Pre-fix, agents silently created the room and never told the
        # user → easy to lose context.
        self.mod._CURRENT_DISC_ID = "disc-original-context"
        with mock.patch.object(self.mod, "_current_disc_meta", return_value={
            "id": "disc-original-context", "project_id": None, "agent": "ClaudeCode",
        }):
            result = self.mod.call_disc_create_room({"title": "New room"})
        self.assertIn("next_step", result)
        ns = result["next_step"]
        # Hint MUST mention the current binding is preserved (we
        # truncate the disc id to 8 chars in the hint to keep it
        # readable — "disc-original-context"[:8] = "disc-ori").
        self.assertIn("disc-ori", ns)
        # MUST tell the agent the room is NOT auto-joined.
        self.assertTrue("NOT" in ns or "not" in ns)
        # MUST suggest both paths (share token / explicit disc_join).
        self.assertIn("instruction_text", ns)
        self.assertIn("disc_join", ns)

    def test_next_step_invites_join_when_bridge_unbound(self):
        # Host-launched session : no current disc binding → safe to
        # encourage joining the new room directly.
        self.mod._CURRENT_DISC_ID = None
        result = self.mod.call_disc_create_room({"title": "New room"})
        self.assertIn("next_step", result)
        ns = result["next_step"]
        # No active binding → call out the unbound state.
        self.assertIn("no active disc binding", ns)
        # Direct path : recommend disc_join.
        self.assertIn("disc_join", ns)


# ─── 0.8.6 phase 4 — MCP Remote Control wrappers (workflow_trigger, ──────
# workflow_run_status, qp_run). These tools turn Kronn into a fully
# MCP-driveable backend ; a regression in the contract here breaks
# Claude Code mobile flows that depend on a stable JSON shape.

class WorkflowTriggerTests(unittest.TestCase):
    """`workflow_trigger` MCP wrapper forwards to `POST /api/mcp/workflow-trigger`.

    Contract:
      - missing `workflow_id` → RuntimeError, no HTTP call
      - `variables` coerced to {str: str} (defensive against LLM-typed ints)
      - response is the unwrapped backend `data` payload
    """

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "run_id": "run-abc",
                "workflow_id": "wf-1",
                "workflow_name": "Audit + AutoPilot",
                "status": "Pending",
                "started_at": "2026-05-22T14:30:00Z",
                "expected_duration_ms": 145_000,
                "samples": 8,
                "next_check": {
                    "wait_seconds": 30,
                    "reason": "sanity check — confirm the run actually started",
                    "confidence": "baseline",
                },
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_missing_workflow_id_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_trigger({})
        self.fake_http.assert_not_called()

    def test_forwards_workflow_id_to_mcp_trigger_route(self):
        out = self.mod.call_workflow_trigger({"workflow_id": "wf-1"})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/mcp/workflow-trigger")
        self.assertEqual(body, {"workflow_id": "wf-1"})
        # The wrapper unwraps the envelope ; agent reads `run_id` directly.
        self.assertEqual(out["run_id"], "run-abc")
        self.assertEqual(out["next_check"]["wait_seconds"], 30)

    def test_coerces_variables_to_str_str_map(self):
        # An LLM might emit `{count: 3}` (int) — the backend's
        # HashMap<String,String> would reject this. Coerce in the wrapper
        # so the agent doesn't have to remember the constraint.
        self.mod.call_workflow_trigger({
            "workflow_id": "wf-1",
            "variables": {"count": 3, "name": "PeerAlpha"},
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["variables"], {"count": "3", "name": "PeerAlpha"})

    def test_drops_non_dict_variables_silently(self):
        # A misbehaving LLM passing `variables: "foo"` shouldn't crash —
        # we just drop it. Matches defensive-input philosophy elsewhere.
        self.mod.call_workflow_trigger({
            "workflow_id": "wf-1",
            "variables": "not a dict",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("variables", body)

    def test_forwards_step_agents_unchanged(self):
        # KT-1025 — the backend validates each entry and names a bad one.
        choice = {"implement": {"agent": "Codex", "model": "gpt-5", "reasoning_effort": "high"}}
        self.mod.call_workflow_trigger({"workflow_id": "wf-1", "step_agents": choice})
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["step_agents"], choice)

    def test_omits_empty_step_agents(self):
        self.mod.call_workflow_trigger({"workflow_id": "wf-1", "step_agents": {}})
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("step_agents", body)

    def test_undeclared_key_is_named_instead_of_silently_dropped(self):
        # KT-738 — `vars` (not `variables`) used to be dropped silently, so
        # the backend answered an unrelated "Variable X is required" instead
        # of pointing at the caller's actual mistake.
        with self.assertRaises(RuntimeError) as ctx:
            self.mod.call_workflow_trigger({
                "workflow_id": "wf-1",
                "vars": {"ticketKey": "KT-738"},
            })
        self.fake_http.assert_not_called()
        message = str(ctx.exception)
        self.assertIn("vars", message)
        self.assertIn("variables", message)


class WorkflowActiveRunsTests(unittest.TestCase):
    """`workflow_active_runs` - in-flight board over GET /api/workflows/active-runs.

    KT-1657: the backend lists every unfinished run, a WaitingQuota one with
    its wake time and the agent of its refused step, so a paused run is not
    mistaken for a working one nor invisible while it holds a concurrency slot.
    """

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": [
                {"workflow_id": "wf-run", "workflow_name": "Running one", "project_id": "p1",
                 "run_id": "r1", "status": "Running", "started_at": "2026-06-11T10:00:00Z"},
                {"workflow_id": "wf-gate", "workflow_name": "Awaiting gate", "project_id": None,
                 "run_id": "r2", "status": "WaitingApproval", "started_at": "2026-06-11T09:00:00Z"},
                {"workflow_id": "wf-quota", "workflow_name": "PR Review", "project_id": "p2",
                 "run_id": "r3", "status": "WaitingQuota", "started_at": "2026-06-11T08:00:00Z",
                 "parent_run_id": "r0",
                 "quota": {"step_name": "Agent", "agent": "ClaudeCode",
                           "wake_at": "2026-06-12T03:02:00Z", "reset_at": "2026-06-12T03:00:00Z"}},
            ],
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_lists_every_unfinished_run_including_a_paused_one(self):
        out = self.mod.call_workflow_active_runs({})
        self.assertEqual([r["workflow_id"] for r in out], ["wf-run", "wf-gate", "wf-quota"])
        self.assertEqual(out[2]["status"], "WaitingQuota")

    def test_surfaces_run_id_status_started_at(self):
        first = self.mod.call_workflow_active_runs({})[0]
        self.assertEqual(first["run_id"], "r1")
        self.assertEqual(first["status"], "Running")
        self.assertEqual(first["workflow_name"], "Running one")
        self.assertEqual(first["started_at"], "2026-06-11T10:00:00Z")
        self.assertNotIn("quota", first)

    def test_a_waiting_quota_run_carries_its_wake_time_and_agent(self):
        paused = self.mod.call_workflow_active_runs({})[2]
        self.assertEqual(paused["quota"]["wake_at"], "2026-06-12T03:02:00Z")
        self.assertEqual(paused["quota"]["agent"], "ClaudeCode")
        self.assertEqual(paused["quota"]["step"], "Agent")
        self.assertEqual(paused["parent_run_id"], "r0")

    def test_hits_the_active_runs_endpoint_with_get(self):
        self.mod.call_workflow_active_runs({})
        method, path = self.fake_http.call_args.args[:2]
        self.assertEqual(method, "GET")
        self.assertEqual(path, "/api/workflows/active-runs")


class DiskUsageToolTests(unittest.TestCase):
    """`disk_usage` (KT-1318, KT-1347) - the read-only disk view over HTTP.

    The tool reads `GET /api/maintenance/disk` and keeps `entries` bounded. It
    never calls the purge: that route is not on the bridge's list, so a bridge
    token would be refused; purging is a human action in Settings > Disk.
    """

    REPORT = {
        "success": True,
        "data": {
            "available_bytes": 123,
            "under_pressure": False,
            "policy": {"launch_min_free_gib": 30, "sweep_idle_hours": 6},
            "totals": [{"kind": "lane_build_dir", "entries": 40, "bytes": 9}],
            "orphan_count": 2,
            "orphan_bytes": 5,
            "apparent_bytes": 900,
            "unique_bytes": 40,
            "orphan_unique_bytes": 1,
            "entries": [{"path": f"/r/target/wt-{n}"} for n in range(40)],
            "scoped": True,
        },
    }

    def setUp(self):
        self.mod = _load_module()
        self.calls = []

        def fake_http(method, path, body=None, **_kwargs):
            self.calls.append((method, path, body))
            return self.REPORT

        patcher = mock.patch.object(self.mod, "_http", fake_http)
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_it_is_declared_read_only_with_a_manual(self):
        tool = next(t for t in self.mod.TOOLS if t["name"] == "disk_usage")
        self.assertEqual(sorted(tool["inputSchema"]["properties"]), ["project_id"])
        self.assertIn("human action", tool["description"])
        self.assertIn("human action", self.mod.TOOL_MANUALS["disk_usage"])
        self.assertIs(self.mod.DISPATCH["disk_usage"], self.mod.call_disk_usage)

    def test_a_plain_call_only_reads_and_bounds_the_entries(self):
        out = self.mod.call_disk_usage({})
        self.assertEqual(self.calls, [("GET", "/api/maintenance/disk", None)])
        self.assertEqual(out["entries_total"], 40)
        self.assertEqual(len(out["entries"]), 25)
        self.assertEqual(out["orphan_count"], 2)
        self.assertTrue(out["scoped"])
        self.assertNotIn("purged", out)

    def test_real_and_apparent_bytes_are_both_reported(self):
        # KT-1691: cloned lanes count shared blocks in full in `bytes`.
        out = self.mod.call_disk_usage({})
        self.assertEqual(out["apparent_bytes"], 900)
        self.assertEqual(out["unique_bytes"], 40)
        self.assertEqual(out["orphan_unique_bytes"], 1)
        self.assertIn("unique_bytes", self.mod.TOOL_MANUALS["disk_usage"])

    def test_the_project_filter_is_url_encoded(self):
        self.mod.call_disk_usage({"project_id": "a b&c"})
        self.assertEqual(self.calls[0][1], "/api/maintenance/disk?project_id=a%20b%26c")

    def test_a_purge_request_never_reaches_the_backend(self):
        out = self.mod.call_disk_usage({"purge_orphans": True, "project_id": "p1"})
        self.assertEqual([c[0] for c in self.calls], ["GET"])
        self.assertFalse(any("purge" in c[1] for c in self.calls))
        self.assertIn("human action", out["purged"])
        self.assertIn("Settings > Disk", out["purged"])

    def test_a_truthy_string_is_not_a_purge_request(self):
        out = self.mod.call_disk_usage({"purge_orphans": "false"})
        self.assertEqual([c[0] for c in self.calls], ["GET"])
        self.assertNotIn("purged", out)


class WorkflowRunStatusTests(unittest.TestCase):
    """`workflow_run_status` MCP wrapper.

    Contract:
      - missing `run_id` → RuntimeError, no HTTP call
      - GET (not POST) so the route is cache-friendly + idempotent
      - response is the unwrapped backend payload, including
        `next_check: null` for terminal runs.
    """

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "run_id": "run-abc",
                "workflow_id": "wf-1",
                "status": "Running",
                "started_at": "2026-05-22T14:30:00Z",
                "elapsed_ms": 32_000,
                "current_step": "audit-tech-debt",
                "step_count": 3,
                "tokens_used": 1240,
                "steps": [],
                "expected_duration_ms": 145_000,
                "samples": 8,
                "next_check": {
                    "wait_seconds": 113,
                    "reason": "expected ~113s left + 15s buffer",
                    "confidence": "baseline",
                },
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_missing_run_id_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_run_status({})
        self.fake_http.assert_not_called()

    def test_forwards_get_request_with_run_id_in_path(self):
        self.mod.call_workflow_run_status({"run_id": "run-abc"})
        # `_http(method, path)` — no body positional for GET. The
        # default param defaults to None, which the wrapper omits
        # entirely to keep the call site clean.
        args = self.fake_http.call_args.args
        self.assertEqual(args[0], "GET")
        self.assertEqual(args[1], "/api/mcp/workflow-run-status/run-abc")
        # No body positional → 2-arg signature.
        self.assertEqual(len(args), 2)

    def test_returns_unwrapped_payload(self):
        out = self.mod.call_workflow_run_status({"run_id": "run-abc"})
        self.assertEqual(out["status"], "Running")
        self.assertEqual(out["next_check"]["wait_seconds"], 113)

    def test_terminal_run_response_passes_through_null_next_check(self):
        # Terminal runs have next_check=None. Make sure the wrapper
        # doesn't fabricate one — the agent uses null to stop polling.
        self.fake_http.return_value = {
            "success": True,
            "data": {
                "run_id": "run-done",
                "workflow_id": "wf-1",
                "status": "Success",
                "started_at": "2026-05-22T14:30:00Z",
                "finished_at": "2026-05-22T14:32:25Z",
                "elapsed_ms": 145_000,
                "step_count": 5,
                "tokens_used": 5840,
                "steps": [],
                "expected_duration_ms": 145_000,
                "samples": 8,
                "next_check": None,
            },
        }
        out = self.mod.call_workflow_run_status({"run_id": "run-done"})
        self.assertEqual(out["status"], "Success")
        self.assertIsNone(out["next_check"])


class QpRunTests(unittest.TestCase):
    """`qp_run` MCP wrapper forwards to `POST /api/mcp/qp-run`.

    Contract:
      - missing `qp_id` → RuntimeError, no HTTP call
      - `vars` coerced to {str: str} (same defensive coercion as
        workflow_trigger's `variables`)
      - `project_id` auto-inherited from current disc when absent
      - `agent` / `title` / explicit `project_id` pass through unchanged
    """

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "disc_id": "disc-new",
                "qp_id": "qp-audit",
                "qp_name": "Audit Quick Prompt",
                "agent": "ClaudeCode",
                "expected_duration_ms": 60_000,
                "samples": 4,
                "next_check": {
                    "wait_seconds": 30,
                    "reason": "sanity check — confirm started (expected ~60s)",
                    "confidence": "baseline",
                },
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)
        # No current disc by default — sub-tests override when needed.
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": None,
        })

    def test_missing_qp_id_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_run({})
        self.fake_http.assert_not_called()

    def test_forwards_minimal_body_with_qp_id(self):
        out = self.mod.call_qp_run({"qp_id": "qp-audit"})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/mcp/qp-run")
        self.assertEqual(body["qp_id"], "qp-audit")
        self.assertEqual(out["disc_id"], "disc-new")

    def test_coerces_vars_values_to_strings(self):
        # Same defensive coercion as workflow_trigger.variables.
        self.mod.call_qp_run({
            "qp_id": "qp-audit",
            "vars": {"count": 5, "label": "TestUser"},
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["vars"], {"count": "5", "label": "TestUser"})

    def test_passes_through_agent_project_id_and_title(self):
        # All 3 optional override fields land in the body verbatim.
        self.mod.call_qp_run({
            "qp_id": "qp-audit",
            "agent": "Codex",
            "project_id": "proj-explicit",
            "title": "Custom title",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["agent"], "Codex")
        self.assertEqual(body["project_id"], "proj-explicit")
        self.assertEqual(body["title"], "Custom title")

    def test_sends_the_current_disc_project_only_as_a_fallback(self):
        # KT-2209 — the manual's rule: omitting project_id keeps the QP's own
        # project, and only a QP without one runs in the current discussion's.
        # Sent as `project_id`, the room's project used to override the QP's;
        # it now travels as `fallback_project_id`, which the backend applies
        # after the QP's own (backend: mcp_remote_workspace_tests.rs). Only a
        # tokenless bridge (a CLI launched on the host) sends it: the backend
        # reads it only when no bridge token names the caller's project.
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": "proj-inherited"},
        })
        with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": ""}):
            self.mod.call_qp_run({"qp_id": "qp-audit"})
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("project_id", body)
        self.assertEqual(body["fallback_project_id"], "proj-inherited")

    def test_a_bridge_token_caller_sends_no_fallback(self):
        # KT-2209 — under a token the backend runs a project-less QP in the
        # token's project and never reads the fallback, so a token caller
        # does not send it.
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": "proj-inherited"},
        })
        with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": "kbt_scoped"}):
            self.mod.call_qp_run({"qp_id": "qp-audit"})
            _, _, body = self.fake_http.call_args.args
            self.assertEqual(body, {"qp_id": "qp-audit"})
            self.mod.call_qp_batch_run({"qp_id": "qp-audit", "items": [{"vars": {}}]})
            _, _, body = self.fake_http.call_args.args
            self.assertNotIn("project_id", body)
            self.assertNotIn("fallback_project_id", body)

    def test_explicit_project_id_sends_no_fallback(self):
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": "proj-inherited"},
        })
        self.mod.call_qp_run({"qp_id": "qp-audit", "project_id": "proj-explicit"})
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["project_id"], "proj-explicit")
        self.assertNotIn("fallback_project_id", body)

    def test_a_project_less_room_sends_no_fallback(self):
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": None},
        })
        self.mod.call_qp_run({"qp_id": "qp-audit"})
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("project_id", body)
        self.assertNotIn("fallback_project_id", body)

    def test_manual_and_schema_state_the_same_project_rule(self):
        # KT-2209 — the manual, the schema and the wrapper agree.
        manual = self.mod.TOOL_MANUALS["qp_run"]
        self.assertIn("Omitting `project_id` keeps the QP's own project", manual)
        self.assertIn("current discussion's project", manual)
        tool = next(t for t in self.mod.TOOLS if t["name"] == "qp_run")
        described = tool["inputSchema"]["properties"]["project_id"]["description"]
        self.assertIn("Default: the QP's project, else this disc's", described)
        self.assertIn("follow `qp_run`'s", self.mod.TOOL_MANUALS["qp_batch_run"])

    def test_passes_through_workspace_mode_and_base_branch(self):
        # KT-2209 — Isolated launches are forwarded as asked; the backend
        # validates them (Isolated needs a project, base only with Isolated).
        self.mod.call_qp_run({
            "qp_id": "qp-audit",
            "workspace_mode": "Isolated",
            "base_branch": "develop",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["workspace_mode"], "Isolated")
        self.assertEqual(body["base_branch"], "develop")
        tool = next(t for t in self.mod.TOOLS if t["name"] == "qp_run")
        props = tool["inputSchema"]["properties"]
        self.assertEqual(props["workspace_mode"]["enum"], ["Direct", "Isolated"])
        self.assertIn("base_branch", props)

    def test_omitted_workspace_fields_stay_absent(self):
        self.mod.call_qp_run({"qp_id": "qp-audit"})
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("workspace_mode", body)
        self.assertNotIn("base_branch", body)

    def test_explicit_project_id_wins_over_inheritance(self):
        # Explicit > inherited — matches disc_create / workflow_create_draft.
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": "proj-inherited"},
        })
        self.mod.call_qp_run({
            "qp_id": "qp-audit",
            "project_id": "proj-explicit",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["project_id"], "proj-explicit")


class QaRunTests(unittest.TestCase):
    """`qa_run` MCP wrapper forwards to `POST /api/quick-apis/:id/run`.

    Contract :
      - missing `qa_id` → RuntimeError, no HTTP call
      - `vars` coerced to {str: str} (same defensive coercion pattern)
      - synchronous — returns the parsed envelope inline, NO next_check
        (QAs are fast — sub-second to a few seconds)
      - missing `vars` is legal (a QA with zero variables)
    """

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "success": True,
                "duration_ms": 142,
                "envelope": {
                    "data": {"items": [{"id": "EW-1", "key": "EW-1"}]},
                    "status": "OK",
                    "summary": "GET /search → 1 result",
                },
                "error": None,
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_missing_qa_id_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qa_run({})
        self.fake_http.assert_not_called()

    def test_forwards_qa_id_to_run_route_with_empty_vars(self):
        # A QA with zero variables is legal — the wrapper must still
        # forward `variables: {}` so the backend's serde default kicks
        # in cleanly.
        self.mod.call_qa_run({"qa_id": "qa-jira-fetch"})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/quick-apis/qa-jira-fetch/run")
        self.assertEqual(body, {"variables": {}})

    def test_forwards_vars_renamed_to_variables_at_the_wire(self):
        # The MCP tool exposes `vars` (short, ergonomic) but the backend
        # accepts `variables` (matches the workflow shape). The wrapper
        # bridges the two without leaking the rename to the agent.
        self.mod.call_qa_run({
            "qa_id": "qa-jira-fetch",
            "vars": {"ticket_id": "EW-7247"},
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["variables"], {"ticket_id": "EW-7247"})
        # `vars` itself must NOT leak to the body — the backend would 422.
        self.assertNotIn("vars", body)

    def test_coerces_vars_values_to_strings(self):
        # Same defensive coercion as workflow_trigger / qp_run.
        self.mod.call_qa_run({
            "qa_id": "qa-jira-fetch",
            "vars": {"sprint_id": 42, "label": "blocker"},
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["variables"], {"sprint_id": "42", "label": "blocker"})

    def test_returns_unwrapped_envelope(self):
        # Caller reads `envelope.data` directly — agents shouldn't have
        # to walk the outer `{success, data}` ApiResponse shape.
        out = self.mod.call_qa_run({"qa_id": "qa-jira-fetch"})
        self.assertEqual(out["envelope"]["data"]["items"][0]["id"], "EW-1")
        self.assertEqual(out["duration_ms"], 142)

    def test_backend_error_propagates_via_envelope_field(self):
        # A QA that fails (HTTP error, extract failed, required var
        # missing) returns success=false at the inner level. The wrapper
        # passes that through ; only success=false on the OUTER envelope
        # raises (per `_unwrap`).
        self.fake_http.return_value = {
            "success": True,
            "data": {
                "success": False,
                "duration_ms": 12,
                "envelope": None,
                "error": "Variable obligatoire manquante : `ticket_id`",
            },
        }
        out = self.mod.call_qa_run({"qa_id": "qa-jira-fetch"})
        self.assertFalse(out["success"])
        self.assertIn("ticket_id", out["error"])
        self.assertIsNone(out["envelope"])


class QaListEnrichedOutputTests(unittest.TestCase):
    """`qa_list` was extended in phase 4 to expose the `variables[]`
    field so agents calling `qa_run` know what to pass without an
    extra `GET /api/quick-apis/<id>` round-trip."""

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": [
                {
                    "id": "qa-jira-fetch",
                    "name": "Fetch Jira ticket",
                    "api_plugin_slug": "mcp-atlassian",
                    "api_endpoint_path": "/rest/api/3/issue/{ticket_id}",
                    "api_method": "GET",
                    "description": "Fetch a Jira ticket by key",
                    "project_id": None,
                    "variables": [
                        {
                            "name": "ticket_id",
                            "label": "Ticket ID",
                            "placeholder": "EW-7247",
                            "description": "JIRA issue key",
                            "required": True,
                        },
                        {
                            "name": "expand",
                            "label": "Expand",
                            "placeholder": "comments",
                            "description": None,
                            "required": False,
                        },
                    ],
                },
                {
                    # A QA with no variables — defensive : empty list,
                    # not missing key.
                    "id": "qa-jira-myself",
                    "name": "Who am I",
                    "api_plugin_slug": "mcp-atlassian",
                    "api_endpoint_path": "/rest/api/3/myself",
                    "api_method": "GET",
                    "description": "",
                    "project_id": None,
                    "variables": [],
                },
            ],
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_exposes_variables_per_entry(self):
        out = self.mod.call_qa_list({})
        first = next(q for q in out if q["id"] == "qa-jira-fetch")
        # The agent reads `variables[].name` directly to know what to
        # pass to `qa_run.vars`. Pin the exact shape.
        self.assertEqual(len(first["variables"]), 2)
        ticket_id_var = next(v for v in first["variables"] if v["name"] == "ticket_id")
        self.assertEqual(ticket_id_var["label"], "Ticket ID")
        self.assertTrue(ticket_id_var["required"])
        self.assertEqual(ticket_id_var["description"], "JIRA issue key")

    def test_normalises_empty_description_to_none(self):
        # When the underlying QA stores `description: ""`, the wrapper
        # emits `None` so agents can branch on truthiness without
        # special-casing empty strings.
        out = self.mod.call_qa_list({})
        first = next(q for q in out if q["id"] == "qa-jira-fetch")
        expand_var = next(v for v in first["variables"] if v["name"] == "expand")
        self.assertIsNone(expand_var["description"])

    def test_handles_qa_with_zero_variables(self):
        # Empty list — not missing, not None. Lets the agent infer
        # "this QA needs no input, call `qa_run({qa_id})` directly".
        out = self.mod.call_qa_list({})
        myself = next(q for q in out if q["id"] == "qa-jira-myself")
        self.assertEqual(myself["variables"], [])

    def test_preserves_legacy_fields_alongside_variables(self):
        # Defensive : the variables addition MUST NOT drop any
        # previously-exposed field — that would break agents that
        # consumed the old shape.
        out = self.mod.call_qa_list({})
        first = next(q for q in out if q["id"] == "qa-jira-fetch")
        for field in ("id", "name", "api_plugin_slug", "api_endpoint_path",
                      "api_method", "description", "project_id"):
            self.assertIn(field, first)


class QuickExecMcpTests(unittest.TestCase):
    """Saved Quick Execs are discoverable, authorable and runnable by agents."""

    def setUp(self):
        self.mod = _load_module()
        self.existing = {
            "id": "qe-aws",
            "name": "AWS errors",
            "icon": "⌘",
            "description": "Collect CloudWatch errors",
            "project_id": "proj-1",
            "command": "aws",
            "args": ["logs", "filter-log-events", "--output", "json"],
            "timeout_secs": 90,
            "output_format": "json",
            "variables": [{"name": "region", "label": "Region", "required": True}],
        }

    def test_catalogue_and_dispatch_are_symmetric(self):
        names = {tool["name"] for tool in self.mod.TOOLS}
        for name in ("qe_list", "qe_create_draft", "qe_update", "qe_run"):
            self.assertIn(name, names)
            self.assertIn(name, self.mod.DISPATCH)
        self.assertEqual(
            next(t for t in self.mod.TOOLS if t["name"] == "qe_run")["inputSchema"]["required"],
            ["qe_id"],
        )

    def test_list_returns_compact_variables_and_csv_contract(self):
        with mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": [self.existing]}
        ) as http:
            out = self.mod.call_qe_list({})
        http.assert_any_call("GET", "/api/quick-execs")
        self.assertEqual(out["quick_execs"][0]["command"], "aws")
        self.assertEqual(out["quick_execs"][0]["variables"][0]["name"], "region")
        self.assertNotIn("in_other_projects", out)
        description = next(t for t in self.mod.TOOLS if t["name"] == "qe_run")["description"]
        self.assertIn("CSV as an array of objects", description)

    def test_list_keeps_this_project_and_the_shared_ones_and_counts_the_rest(self):
        saved = [dict(self.existing, id=qe, project_id=project) for qe, project in
                 (("mine", "proj-1"), ("shared", None), ("theirs", "proj-2"))]
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True, "value": {"id": "disc-1", "project_id": "proj-1"},
        })
        with mock.patch.object(self.mod, "_restore_room_binding"), mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": saved}
        ):
            def ids(args):
                return [row["id"] for row in self.mod.call_qe_list(args)["quick_execs"]]
            self.assertEqual(ids({}), ["mine", "shared"])
            self.assertEqual(self.mod.call_qe_list({})["in_other_projects"], 1)
            self.assertEqual(ids({"project_id": "proj-2"}), ["shared", "theirs"])
            self.assertEqual(ids({"all_projects": True}), ["mine", "shared", "theirs"])
            with self.assertRaises(RuntimeError):
                self.mod.call_qe_list({"all_projects": True, "project_id": "proj-2"})

    def test_without_a_discussion_the_working_folder_names_the_project(self):
        self.mod._CURRENT_DISC_META_CACHE.update({"checked": True, "value": None})
        with tempfile.TemporaryDirectory() as root:
            root = os.path.realpath(root)
            inner = os.path.join(root, "app")
            os.makedirs(os.path.join(inner, "src"))
            os.makedirs(os.path.join(root, "app-two"))
            saved = [dict(self.existing, id=qe, project_id=qe) for qe in ("outer", "inner")]
            projects = [{"id": "outer", "path": root}, {"id": "inner", "path": inner},
                        {"id": "gone", "path": None}]

            def http(_method, path):
                return {"success": True, "data": projects if path == "/api/projects" else saved}

            for folder, expected in ((os.path.join(inner, "src"), ["inner"]),
                                     (os.path.join(root, "app-two"), ["outer"]),
                                     (os.path.dirname(root), ["outer", "inner"])):
                with mock.patch.object(self.mod, "_restore_room_binding"), mock.patch.object(
                    self.mod, "_http", side_effect=http
                ), mock.patch.object(self.mod.os, "getcwd", return_value=folder):
                    rows = self.mod.call_qe_list({})["quick_execs"]
                self.assertEqual([row["id"] for row in rows], expected)

    def test_a_scoped_launch_never_lists_the_projects(self):
        with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": "t"}), mock.patch.object(
            self.mod, "_http"
        ) as http:
            self.assertIsNone(self.mod._working_folder_project_id())
        http.assert_not_called()

    def test_an_answer_without_a_project_says_so(self):
        with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": "t"}), mock.patch.object(
            self.mod, "_restore_room_binding"
        ), mock.patch.object(self.mod, "_current_project_id", return_value=None), mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": []}
        ):
            self.assertIn("No project identified", self.mod.call_qe_list({})["note"])
            self.assertNotIn("note", self.mod.call_qe_list({"all_projects": True}))
            self.assertNotIn("note", self.mod.call_qe_list({"project_id": "p"}))

    def test_a_repeated_command_is_named_before_the_client_cut(self):
        for onboarded in (True, False):
            with mock.patch.object(self.mod, "_onboarding_done_for", return_value=onboarded):
                text = self.mod._handle({
                    "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {},
                })["result"]["instructions"]
            seen = text[:2048]
            self.assertIn(self.mod.REPEATED_COMMAND_BULLET, seen)
            self.assertEqual("`kronn_intro`" in seen, not onboarded)

    def test_create_inherits_project_and_applies_safe_defaults(self):
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-1", "project_id": "proj-inherited"},
        })
        with mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": self.existing}
        ) as http:
            self.mod.call_qe_create_draft({"name": "AWS errors", "command": "aws"})
        method, path, body = http.call_args.args
        self.assertEqual((method, path), ("POST", "/api/quick-execs"))
        self.assertEqual(body["project_id"], "proj-inherited")
        self.assertEqual(body["args"], [])
        self.assertEqual(body["output_format"], "json")
        self.assertEqual(body["timeout_secs"], 60)

    def test_update_merges_existing_and_run_coerces_variables(self):
        updated = dict(self.existing, output_format="csv")
        with mock.patch.object(
            self.mod,
            "_http",
            side_effect=[
                {"success": True, "data": [self.existing]},
                {"success": True, "data": updated},
            ],
        ) as http:
            self.mod.call_qe_update({"qe_id": "qe-aws", "output_format": "csv"})
        method, path, body = http.call_args_list[1].args
        self.assertEqual((method, path), ("PUT", "/api/quick-execs/qe-aws"))
        self.assertEqual(body["command"], "aws")
        self.assertEqual(body["output_format"], "csv")

        with mock.patch.object(
            self.mod, "_http", return_value={"success": True, "data": {"success": True}}
        ) as http:
            self.mod.call_qe_run({"qe_id": "qe-aws", "vars": {"limit": 12}})
        http.assert_called_once_with(
            "POST", "/api/quick-execs/qe-aws/run", {"variables": {"limit": "12"}}
        )


class QaCreateDraftTests(unittest.TestCase):
    """`qa_create_draft` MCP wrapper closes the symmetry gap with
    `workflow_create_draft` + `qp_create_draft`. Pin the contract :
      - required fields validated client-side (cleaner error than 422)
      - project_id auto-inherited from current disc when absent
      - explicit project_id wins over inheritance
      - name length cap mirrors qp_create_draft (200 chars)
      - POSTs to /api/quick-apis (the existing create route)
    """

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "id": "qa-new-123",
                "name": "Fetch active sprint",
                "api_plugin_slug": "mcp-atlassian",
                "api_config_id": "cfg-jira",
                "api_endpoint_path": "/rest/api/3/search/jql",
                "api_method": "GET",
                "variables": [],
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)
        # No current disc by default — sub-tests override when needed.
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": None,
        })

    def test_rejects_missing_required_fields_before_http(self):
        # Each of the 4 required fields → RuntimeError before any HTTP call.
        for missing in ("name", "api_plugin_slug", "api_config_id", "api_endpoint_path"):
            args = {
                "name": "QA",
                "api_plugin_slug": "mcp-atlassian",
                "api_config_id": "cfg-jira",
                "api_endpoint_path": "/foo",
            }
            args.pop(missing)
            with self.assertRaises(RuntimeError) as cm:
                self.mod.call_qa_create_draft(args)
            self.assertIn(missing, str(cm.exception))
        self.fake_http.assert_not_called()

    def test_rejects_excessively_long_name(self):
        # Mirrors qp_create_draft's 200-char cap.
        with self.assertRaises(RuntimeError):
            self.mod.call_qa_create_draft({
                "name": "x" * 201,
                "api_plugin_slug": "mcp-atlassian",
                "api_config_id": "cfg-jira",
                "api_endpoint_path": "/foo",
            })

    def test_posts_to_quick_apis_create_route(self):
        out = self.mod.call_qa_create_draft({
            "name": "Fetch active sprint",
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg-jira",
            "api_endpoint_path": "/rest/api/3/search/jql",
            "api_method": "GET",
            "api_query": {"jql": "sprint in openSprints()"},
        })
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/quick-apis")
        # Pass-through of the QA spec — same shape as the UI create form.
        self.assertEqual(body["name"], "Fetch active sprint")
        self.assertEqual(body["api_plugin_slug"], "mcp-atlassian")
        self.assertEqual(body["api_endpoint_path"], "/rest/api/3/search/jql")
        self.assertEqual(body["api_query"], {"jql": "sprint in openSprints()"})
        # Caller sees the unwrapped created QA, can echo back the id.
        self.assertEqual(out["id"], "qa-new-123")

    def test_auto_inherits_project_id_from_current_disc(self):
        # An agent operating inside a project's disc should NOT see its
        # QA created in "Général". Same UX rationale as qp_create_draft.
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": "proj-inherited"},
        })
        self.mod.call_qa_create_draft({
            "name": "QA",
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg-jira",
            "api_endpoint_path": "/foo",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["project_id"], "proj-inherited")

    def test_explicit_project_id_wins_over_inheritance(self):
        # Explicit > inherited — matches the cluster (disc_create,
        # workflow_create_draft, qp_create_draft, qp_run).
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": "proj-inherited"},
        })
        self.mod.call_qa_create_draft({
            "name": "QA",
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg-jira",
            "api_endpoint_path": "/foo",
            "project_id": "proj-explicit",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["project_id"], "proj-explicit")

    def test_listed_in_TOOLS_with_required_fields_pinned(self):
        # Discovery contract — agents enumerate TOOLS, must find
        # qa_create_draft alongside workflow_create_draft + qp_create_draft.
        tool = next(t for t in self.mod.TOOLS if t["name"] == "qa_create_draft")
        for required in ("name", "api_plugin_slug", "api_config_id", "api_endpoint_path"):
            self.assertIn(required, tool["inputSchema"]["required"])

    def test_dispatched_in_DISPATCH(self):
        # Tools listed in TOOLS must be wired in DISPATCH — else
        # tools/call returns 'unknown method'. Defensive pin.
        self.assertIn("qa_create_draft", self.mod.DISPATCH)


class QaUpdateTests(unittest.TestCase):
    """`qa_update` MCP wrapper — partial-update semantics on top of the
    bare PUT route. The wrapper MUST preserve every field the agent
    doesn't pass, otherwise the bare PUT would reset
    variables/profile_ids/directive_ids to empty.
    """

    def setUp(self):
        self.mod = _load_module()
        self.existing_qa = {
            "id": "qa-jira-fetch",
            "name": "Fetch Jira ticket",
            "icon": "🎫",
            "description": "Fetch a ticket by key",
            "project_id": "proj-jira",
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg-jira",
            "api_endpoint_path": "/rest/api/3/issue/{ticket_id}",
            "api_method": "GET",
            "api_query": {"expand": "renderedFields,changelog"},
            "api_path_params": None,
            "api_headers": None,
            "api_body": None,
            "api_extract": None,
            "api_pagination": None,
            "api_timeout_ms": 10_000,
            "api_max_retries": 2,
            "variables": [
                {
                    "name": "ticket_id",
                    "label": "Ticket ID",
                    "placeholder": "EW-7308",
                    "description": "JIRA issue key",
                    "required": True,
                },
            ],
            "profile_ids": ["profile-eng"],
            "directive_ids": [],
        }
        # _http : first call (GET /api/quick-apis) returns the list ;
        # subsequent calls (PUT) return the updated QA. Use side_effect.
        self.updated_qa_response = dict(self.existing_qa)
        self.fake_http = mock.MagicMock(side_effect=[
            {"success": True, "data": [self.existing_qa]},  # GET list
            {"success": True, "data": self.updated_qa_response},  # PUT
        ])
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_rejects_missing_qa_id(self):
        with self.assertRaises(RuntimeError) as cm:
            self.mod.call_qa_update({})
        self.assertIn("qa_id", str(cm.exception))
        # Crucially, NO HTTP call when validation fails.
        self.fake_http.assert_not_called()

    def test_rejects_unknown_qa_id_with_actionable_hint(self):
        # Existing list returns no matching QA → wrapper raises with a
        # hint that points the agent to qa_list. Better UX than a 404
        # from the PUT route mid-flow.
        self.fake_http.side_effect = [
            {"success": True, "data": [self.existing_qa]},
        ]
        with self.assertRaises(RuntimeError) as cm:
            self.mod.call_qa_update({"qa_id": "qa-does-not-exist"})
        self.assertIn("not found", str(cm.exception))
        self.assertIn("qa_list", str(cm.exception))

    def test_extract_only_patch_preserves_everything_else(self):
        # The flagship use case : agent realises payload is verbose,
        # patches ONLY api_extract. variables / profile_ids /
        # api_query / etc. MUST survive intact (the bare PUT would
        # wipe variables ; the wrapper merges).
        self.mod.call_qa_update({
            "qa_id": "qa-jira-fetch",
            "api_extract": {"path": "$.fields", "fail_on_empty": True},
        })
        # 1st _http call : GET list (already asserted via side_effect setup).
        # 2nd _http call : PUT with merged body.
        put_method, put_path, put_body = self.fake_http.call_args_list[1].args
        self.assertEqual(put_method, "PUT")
        self.assertEqual(put_path, "/api/quick-apis/qa-jira-fetch")
        # The patch landed :
        self.assertEqual(put_body["api_extract"], {"path": "$.fields", "fail_on_empty": True})
        # Everything else is intact :
        self.assertEqual(put_body["name"], "Fetch Jira ticket")
        self.assertEqual(put_body["api_endpoint_path"], "/rest/api/3/issue/{ticket_id}")
        self.assertEqual(put_body["api_query"], {"expand": "renderedFields,changelog"})
        self.assertEqual(put_body["api_method"], "GET")
        self.assertEqual(put_body["api_max_retries"], 2)
        # Critically : the bare PUT would wipe these to empty without merge.
        self.assertEqual(len(put_body["variables"]), 1)
        self.assertEqual(put_body["variables"][0]["name"], "ticket_id")
        self.assertEqual(put_body["profile_ids"], ["profile-eng"])

    def test_explicit_empty_list_clears_field(self):
        # Passing `variables: []` explicitly should clear them (agent
        # asked for it). Distinguish from "field absent" (preserve).
        self.mod.call_qa_update({
            "qa_id": "qa-jira-fetch",
            "variables": [],
        })
        _, _, put_body = self.fake_http.call_args_list[1].args
        self.assertEqual(put_body["variables"], [])
        # Other fields still preserved.
        self.assertEqual(put_body["profile_ids"], ["profile-eng"])

    def test_multi_field_patch_applies_all_overrides(self):
        # A more realistic patch : add api_extract, tighten api_query
        # (vendor-side filter), bump retries. All three apply, nothing
        # else moves.
        self.mod.call_qa_update({
            "qa_id": "qa-jira-fetch",
            "api_extract": {"path": "$.fields"},
            "api_query": {"fields": "summary,status,assignee"},
            "api_max_retries": 5,
        })
        _, _, put_body = self.fake_http.call_args_list[1].args
        self.assertEqual(put_body["api_extract"], {"path": "$.fields"})
        self.assertEqual(put_body["api_query"], {"fields": "summary,status,assignee"})
        self.assertEqual(put_body["api_max_retries"], 5)
        # Untouched fields still there.
        self.assertEqual(put_body["name"], "Fetch Jira ticket")
        self.assertEqual(len(put_body["variables"]), 1)

    def test_rejects_excessively_long_name_after_merge(self):
        # Defense : if an agent patches with name="x"*201, the merge
        # produces a too-long name. Reject BEFORE the PUT round-trip.
        with self.assertRaises(RuntimeError):
            self.mod.call_qa_update({
                "qa_id": "qa-jira-fetch",
                "name": "x" * 201,
            })

    def test_listed_in_TOOLS_with_only_qa_id_required(self):
        # Discovery contract : agents discover qa_update alongside
        # qa_create_draft + qa_run. ONLY qa_id is required — every
        # other field is optional (the merge fills the gaps).
        tool = next(t for t in self.mod.TOOLS if t["name"] == "qa_update")
        self.assertEqual(tool["inputSchema"]["required"], ["qa_id"])
        # Each patchable field exposed in properties.
        for f in ("api_extract", "api_query", "variables", "name"):
            self.assertIn(f, tool["inputSchema"]["properties"])

    def test_dispatched_in_DISPATCH(self):
        self.assertIn("qa_update", self.mod.DISPATCH)


class QaCreateDraftProbeFirstGuidanceTests(unittest.TestCase):
    """The `qa_create_draft` description was rewritten in PR 1.8 to push
    the PROBE-then-PERSIST workflow. Pin the key teaching points so a
    future description refactor doesn't accidentally drop them.

    KT-192 moved the guidance itself into `tool_manual` — every session paid
    for a method only QA authors read. What these tests protect is unchanged:
    the teaching must not be LOST. So they now assert it in the manual, and
    that the description still sends the caller there.
    """

    def setUp(self):
        self.mod = _load_module()
        self.tool = next(t for t in self.mod.TOOLS if t["name"] == "qa_create_draft")
        self.guidance = self.mod.TOOL_MANUALS["qa_create_draft"]

    def test_probe_first_is_taught_and_the_description_points_at_it(self):
        # Without the probe step the advice reads like "create + hope" and
        # agents repeat the 12k-token boo-boo. Relocating it is fine; losing
        # it, or pointing nowhere, is not.
        self.assertIn("Probe", self.guidance)
        self.assertIn("api_call", self.guidance)
        self.assertIn("tool_manual", self.tool["description"])

    def test_vendor_payload_sizes_anchor_the_lesson(self):
        # Concrete numbers are what make the warning credible rather than
        # decorative.
        self.assertIn("tokens", self.guidance.lower())
        self.assertIn("10-40k", self.guidance)

    def test_description_points_to_qa_update_for_iteration(self):
        # Agents who DID skip the probe should know they can recover
        # via qa_update without UI friction.
        desc = self.tool["description"]
        self.assertIn("qa_update", desc)


class CreateDraftClusterSymmetryTests(unittest.TestCase):
    """The 3 *_create_draft tools must form a coherent cluster — same
    discovery surface, same auto-inheritance, same project-id passthrough.
    A new draft tool that breaks one of these contracts in the future
    will be caught here."""

    def setUp(self):
        self.mod = _load_module()
        self.cluster = ("workflow_create_draft", "qp_create_draft", "qa_create_draft")

    def test_all_three_drafts_present_in_TOOLS(self):
        names = {t["name"] for t in self.mod.TOOLS}
        for required in self.cluster:
            self.assertIn(required, names,
                f"`{required}` missing — cluster symmetry broken")

    def test_all_three_drafts_dispatched(self):
        for required in self.cluster:
            self.assertIn(required, self.mod.DISPATCH,
                f"`{required}` listed but not dispatched")

    def test_all_three_drafts_accept_project_id_property(self):
        # Auto-inheritance from current disc requires the schema accept
        # project_id even when not in `required`. Defensive pin.
        for name in self.cluster:
            tool = next(t for t in self.mod.TOOLS if t["name"] == name)
            self.assertIn("project_id", tool["inputSchema"]["properties"],
                f"`{name}` schema missing project_id property")


class McpRemoteControlToolListingTests(unittest.TestCase):
    """The 3 new tools must be discoverable via the standard tools/list
    surface — without this, agents can't find them even if the routes
    are wired. Pin the contract here so a TOOLS list refactor doesn't
    silently drop them."""

    def setUp(self):
        self.mod = _load_module()
        self.tool_names = {t["name"] for t in self.mod.TOOLS}

    def test_workflow_trigger_listed_with_workflow_id_required(self):
        tool = next(t for t in self.mod.TOOLS if t["name"] == "workflow_trigger")
        self.assertIn("workflow_id", tool["inputSchema"]["required"])

    def test_workflow_run_status_listed_with_run_id_required(self):
        tool = next(t for t in self.mod.TOOLS if t["name"] == "workflow_run_status")
        self.assertIn("run_id", tool["inputSchema"]["required"])

    def test_qp_run_listed_with_qp_id_required(self):
        tool = next(t for t in self.mod.TOOLS if t["name"] == "qp_run")
        self.assertIn("qp_id", tool["inputSchema"]["required"])

    def test_qa_run_listed_with_qa_id_required(self):
        tool = next(t for t in self.mod.TOOLS if t["name"] == "qa_run")
        self.assertIn("qa_id", tool["inputSchema"]["required"])

    def test_all_four_tools_present(self):
        # Single assertion for the discovery contract — agents need
        # all four to drive the full launch+track flow + QA exec.
        for required in ("workflow_trigger", "workflow_run_status", "qp_run", "qa_run"):
            self.assertIn(required, self.tool_names,
                f"`{required}` missing from TOOLS — agents can't discover it")

    def test_async_tool_descriptions_mention_next_check_smart_polling(self):
        # The smart-polling hint is the whole point of the async tools ;
        # description MUST explain it so agents honour the wait_seconds.
        # `qa_run` is synchronous — explicitly excluded (it would be
        # actively misleading to mention next_check on a tool that
        # never returns one).
        for name in ("workflow_trigger", "workflow_run_status", "qp_run"):
            tool = next(t for t in self.mod.TOOLS if t["name"] == name)
            self.assertIn("next_check", tool["description"],
                f"`{name}` description must reference next_check")

    def test_qa_run_description_excludes_next_check_and_explains_sync(self):
        # `qa_run` is synchronous — calling out the absence of
        # next_check (NO `next_check`) prevents agents from waiting
        # for a hint that will never come.
        tool = next(t for t in self.mod.TOOLS if t["name"] == "qa_run")
        self.assertIn("synchronous", tool["description"].lower())
        # Must mention NO next_check so an agent migrating from qp_run
        # doesn't blindly look for the field.
        self.assertIn("NO `next_check`", tool["description"])
        self.assertIn("starts no model", tool["description"])
        self.assertIn("normal agent tokens", tool["description"])

    def test_all_four_tools_dispatched(self):
        # Tools listed in TOOLS must be wired in DISPATCH — else
        # tools/call returns 'unknown method'. Defensive pin.
        for required in ("workflow_trigger", "workflow_run_status", "qp_run", "qa_run"):
            self.assertIn(required, self.mod.DISPATCH,
                f"`{required}` listed but not dispatched")


class QpBatchRunTests(unittest.TestCase):
    """`qp_batch_run` MCP wrapper forwards to `POST /api/mcp/qp-batch-run`.

    Contract:
      - missing `qp_id` → RuntimeError, no HTTP
      - missing / empty / non-list `items` → RuntimeError, no HTTP
      - non-dict item → RuntimeError
      - each item's `vars` coerced to {str: str}; `title` str-coerced; absent
        title/vars keys omitted from the item
      - `project_id` auto-inherited from current disc when absent
      - explicit `project_id` / `batch_name` pass through
    """

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "run_id": "batch-run-1",
                "qp_id": "qp-audit",
                "qp_name": "Audit Quick Prompt",
                "disc_ids": ["disc-1", "disc-2"],
                "batch_total": 2,
                "expected_duration_ms": 60_000,
                "samples": 4,
                "next_check": {"wait_seconds": 30, "reason": "…", "confidence": "baseline"},
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)
        # No current disc by default — inheritance sub-test overrides.
        self.mod._CURRENT_DISC_META_CACHE.update({"checked": True, "value": None})

    def test_missing_qp_id_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_batch_run({"items": [{"vars": {}}]})
        self.fake_http.assert_not_called()

    def test_missing_items_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_batch_run({"qp_id": "qp-audit"})
        self.fake_http.assert_not_called()

    def test_empty_items_list_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_batch_run({"qp_id": "qp-audit", "items": []})
        self.fake_http.assert_not_called()

    def test_non_list_items_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_batch_run({"qp_id": "qp-audit", "items": "nope"})
        self.fake_http.assert_not_called()

    def test_non_dict_item_raises(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_batch_run({"qp_id": "qp-audit", "items": ["nope"]})
        self.fake_http.assert_not_called()

    def test_forwards_items_with_coerced_vars_and_title(self):
        out = self.mod.call_qp_batch_run({
            "qp_id": "qp-audit",
            "items": [
                {"title": "First", "vars": {"count": 3, "name": "TestUser"}},
                {"vars": {"count": 4}},
            ],
        })
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/mcp/qp-batch-run")
        self.assertEqual(body["qp_id"], "qp-audit")
        self.assertEqual(
            body["items"][0],
            {"title": "First", "vars": {"count": "3", "name": "TestUser"}},
        )
        # Second item had no title key — it stays absent, vars coerced.
        self.assertEqual(body["items"][1], {"vars": {"count": "4"}})
        self.assertEqual(out["run_id"], "batch-run-1")

    def test_sends_the_current_disc_project_only_as_a_fallback(self):
        # KT-2209 — same rule as qp_run: the QP's own project first, the
        # current discussion's only for a QP without one.
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": "proj-inherited"},
        })
        with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": ""}):
            self.mod.call_qp_batch_run({"qp_id": "qp-audit", "items": [{"vars": {}}]})
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("project_id", body)
        self.assertEqual(body["fallback_project_id"], "proj-inherited")

    def test_passes_through_workspace_mode_and_base_branch(self):
        self.mod.call_qp_batch_run({
            "qp_id": "qp-audit",
            "items": [{"vars": {}}, {"vars": {}}],
            "workspace_mode": "Isolated",
            "base_branch": "develop",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["workspace_mode"], "Isolated")
        self.assertEqual(body["base_branch"], "develop")
        tool = next(t for t in self.mod.TOOLS if t["name"] == "qp_batch_run")
        props = tool["inputSchema"]["properties"]
        self.assertEqual(props["workspace_mode"]["enum"], ["Direct", "Isolated"])
        self.assertIn("base_branch", props)

    def test_explicit_project_id_and_batch_name_pass_through(self):
        self.mod.call_qp_batch_run({
            "qp_id": "qp-audit",
            "items": [{"vars": {}}],
            "project_id": "proj-explicit",
            "batch_name": "My Batch",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["project_id"], "proj-explicit")
        self.assertEqual(body["batch_name"], "My Batch")


class WorkflowRunDiscussionsTests(unittest.TestCase):
    """`workflow_run_discussions` wrapper → GET /api/mcp/workflow-run-discussions/<run_id>."""

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "run_id": "batch-run-1",
                "disc_count": 1,
                "discussions": [
                    {
                        "disc_id": "disc-1", "title": "First", "agent": "ClaudeCode",
                        "message_count": 3, "archived": False,
                        "created_at": "2026-05-25T10:00:00Z",
                    },
                ],
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_missing_run_id_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_run_discussions({})
        self.fake_http.assert_not_called()

    def test_forwards_get_with_run_id_in_path(self):
        out = self.mod.call_workflow_run_discussions({"run_id": "batch-run-1"})
        args = self.fake_http.call_args.args
        self.assertEqual(args[0], "GET")
        self.assertEqual(args[1], "/api/mcp/workflow-run-discussions/batch-run-1")
        self.assertEqual(out["disc_count"], 1)
        self.assertEqual(out["discussions"][0]["disc_id"], "disc-1")


class WorkflowWaitForCompletionTests(unittest.TestCase):
    """`workflow_wait_for_completion` wrapper → POST /api/mcp/workflow-wait-for-completion."""

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {
                "run_id": "run-abc",
                "workflow_id": "wf-1",
                "status": "Success",
                "finished_at": "2026-05-25T10:05:00Z",
                "elapsed_ms": 42_000,
                "tokens_used": 2200,
                "timed_out": False,
                "next_check": None,
            },
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def test_missing_run_id_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_wait_for_completion({})
        self.fake_http.assert_not_called()

    def test_forwards_post_with_run_id(self):
        out = self.mod.call_workflow_wait_for_completion({"run_id": "run-abc"})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/mcp/workflow-wait-for-completion")
        self.assertEqual(body, {"run_id": "run-abc"})
        self.assertEqual(out["status"], "Success")

    def test_coerces_timeout_s_to_int(self):
        # An LLM may emit "30" (str) — coerce so the backend u64 parses.
        self.mod.call_workflow_wait_for_completion({"run_id": "run-abc", "timeout_s": "30"})
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["timeout_s"], 30)
        self.assertIsInstance(body["timeout_s"], int)

    def test_invalid_timeout_s_raises(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_wait_for_completion({"run_id": "run-abc", "timeout_s": "abc"})

    def test_omits_timeout_s_when_absent(self):
        self.mod.call_workflow_wait_for_completion({"run_id": "run-abc"})
        _, _, body = self.fake_http.call_args.args
        self.assertNotIn("timeout_s", body)


class McpRemoteControlPr2Pr3ToolListingTests(unittest.TestCase):
    """PR2/PR3 tools must be discoverable via tools/list AND dispatched."""

    def setUp(self):
        self.mod = _load_module()
        self.tool_names = {t["name"] for t in self.mod.TOOLS}

    def test_new_tools_present(self):
        for name in ("qp_batch_run", "workflow_run_discussions", "workflow_wait_for_completion"):
            self.assertIn(name, self.tool_names, f"`{name}` missing from TOOLS")

    def test_new_tools_dispatched(self):
        for name in ("qp_batch_run", "workflow_run_discussions", "workflow_wait_for_completion"):
            self.assertIn(name, self.mod.DISPATCH, f"`{name}` listed but not dispatched")

    def test_required_fields_pinned(self):
        qb = next(t for t in self.mod.TOOLS if t["name"] == "qp_batch_run")
        self.assertIn("qp_id", qb["inputSchema"]["required"])
        self.assertIn("items", qb["inputSchema"]["required"])
        rd = next(t for t in self.mod.TOOLS if t["name"] == "workflow_run_discussions")
        self.assertIn("run_id", rd["inputSchema"]["required"])
        ww = next(t for t in self.mod.TOOLS if t["name"] == "workflow_wait_for_completion")
        self.assertIn("run_id", ww["inputSchema"]["required"])

    def test_wait_description_mentions_timeout_and_non_terminal_gate(self):
        ww = next(t for t in self.mod.TOOLS if t["name"] == "workflow_wait_for_completion")
        self.assertIn("timeout_s", ww["description"])
        # WaitingApproval is explicitly NOT terminal — the description must
        # warn so an agent doesn't assume a Gate'd workflow will resolve here.
        self.assertIn("WaitingApproval", ww["description"])


class ConventionGetTests(unittest.TestCase):
    """0.8.7 — `convention_get` lets an agent pull a Kronn doc convention
    spec on demand (cheap if not called). Pins the allowlist (refuse
    unknown names — no arbitrary URL fetch surface) and the response
    shape (`{name, version, content_markdown}`)."""

    def setUp(self):
        self.mod = _load_module()

    def test_registered_in_tools_and_dispatch(self):
        names = [t["name"] for t in self.mod.TOOLS]
        self.assertIn("convention_get", names)
        self.assertIn("convention_get", self.mod.DISPATCH)

    def test_defaults_to_agents_md_format_v1_and_hits_text_endpoint(self):
        with mock.patch.object(self.mod, "_http_text", return_value="# spec body") as m:
            out = self.mod.call_convention_get({})
        m.assert_called_once_with("GET", "/api/conventions/agents-md-format-v1")
        self.assertEqual(out["name"], "agents-md-format")
        self.assertEqual(out["version"], "v1")
        self.assertEqual(out["content_markdown"], "# spec body")

    def test_explicit_args_passed_through(self):
        with mock.patch.object(self.mod, "_http_text", return_value="x") as m:
            self.mod.call_convention_get({"name": "agents-md-format", "version": "v1"})
        m.assert_called_once_with("GET", "/api/conventions/agents-md-format-v1")

    def test_unknown_convention_raises_without_issuing_http(self):
        # Allowlist guard — protects against an agent baiting the tool into
        # fetching an arbitrary backend path.
        with mock.patch.object(self.mod, "_http_text") as m:
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_convention_get({"name": "../etc/passwd"})
        m.assert_not_called()
        self.assertIn("unknown convention", str(ctx.exception))

    def test_unknown_version_raises(self):
        with mock.patch.object(self.mod, "_http_text") as m:
            with self.assertRaises(RuntimeError):
                self.mod.call_convention_get({"name": "agents-md-format", "version": "v99"})
        m.assert_not_called()


class CallLearningProposeTests(unittest.TestCase):
    """0.10.0 — `learning_propose` client-side guards + auto-inheritance + the
    POST body it sends to `/api/learnings/propose`."""

    def setUp(self):
        self.mod = _load_module()
        self.mod._CURRENT_DISC_META_CACHE.update({
            "checked": True,
            "value": {"id": "disc-parent", "project_id": "proj-eu", "agent": "ClaudeCode"},
        })
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {"accepted": True, "warnings": [], "evidence_checks": []},
        })
        self.http_patch = mock.patch.object(self.mod, "_http", self.fake_http)
        self.http_patch.start()
        self.addCleanup(self.http_patch.stop)

    def _ev(self):
        return [{"kind": "file", "ref": "src/foo.rs:42", "quote": "fn foo() {}"}]

    def test_empty_evidence_raises_before_http(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_learning_propose({"claim": "x", "kind": "fact", "evidence": []})
        self.fake_http.assert_not_called()

    def test_blank_claim_raises(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_learning_propose({"claim": "   ", "kind": "fact", "evidence": self._ev()})
        self.fake_http.assert_not_called()

    def test_bad_kind_raises(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_learning_propose({"claim": "x", "kind": "guess", "evidence": self._ev()})
        self.fake_http.assert_not_called()

    def test_evidence_without_ref_raises(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_learning_propose(
                {"claim": "x", "kind": "fact", "evidence": [{"kind": "file", "ref": "  "}]}
            )
        self.fake_http.assert_not_called()

    def test_posts_to_endpoint_with_inherited_context(self):
        self.mod.call_learning_propose({"claim": "uses pnpm", "kind": "fact", "evidence": self._ev()})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "POST")
        self.assertEqual(path, "/api/learnings/propose")
        self.assertEqual(body["claim"], "uses pnpm")
        self.assertEqual(body["kind"], "fact")
        self.assertEqual(len(body["evidence"]), 1)
        # auto-inherited from the parent disc
        self.assertEqual(body["discussion_id"], "disc-parent")
        self.assertEqual(body["project_id"], "proj-eu")
        self.assertEqual(body["source_agent"], "ClaudeCode")

    def test_explicit_context_overrides_inheritance(self):
        self.mod.call_learning_propose({
            "claim": "x", "kind": "preference", "evidence": self._ev(),
            "project_id": "proj-other", "source_agent": "Codex",
        })
        _, _, body = self.fake_http.call_args.args
        self.assertEqual(body["project_id"], "proj-other")
        self.assertEqual(body["source_agent"], "Codex")


class WorkflowQpCrudToolTests(unittest.TestCase):
    """0.8.8 (2026-06-23) — read · clone · update · enable wrappers for
    workflows + Quick Prompts. Thin wrappers over existing REST routes;
    we assert the right method/path/body, the Cron enable guard, and the
    PromptVariable label/placeholder normalisation."""

    def setUp(self):
        self.mod = _load_module()
        self.env_patch = mock.patch.dict(
            os.environ,
            {"KRONN_DISCUSSION_ID": "disc-abc", "KRONN_BACKEND_URL": "http://127.0.0.1:3140"},
            clear=False,
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)

    @staticmethod
    def _env(data):
        """An `ApiResponse` envelope `_unwrap` will unwrap to `data`."""
        return {"success": True, "data": data}

    # ── _normalize_variables ─────────────────────────────────────────
    def test_normalize_variables_fills_label_and_placeholder(self):
        out = self.mod._normalize_variables([{"name": "ticket"}])
        self.assertEqual(out[0]["label"], "ticket")
        self.assertEqual(out[0]["placeholder"], "")

    def test_normalize_variables_preserves_existing(self):
        v = {"name": "x", "label": "L", "placeholder": "P"}
        self.assertEqual(self.mod._normalize_variables([v])[0], v)

    def test_normalize_variables_passes_through_non_list(self):
        self.assertIsNone(self.mod._normalize_variables(None))

    # ── _normalize_steps (tagged-enum wrapping) ──────────────────────
    def test_normalize_steps_wraps_bare_string_step_type(self):
        out = self.mod._normalize_steps([{"name": "s", "step_type": "Agent"}])
        self.assertEqual(out[0]["step_type"], {"type": "Agent"})

    def test_normalize_steps_wraps_output_format_and_mode(self):
        out = self.mod._normalize_steps([
            {"name": "s", "step_type": "Agent", "output_format": "Structured", "mode": "Normal"}
        ])
        self.assertEqual(out[0]["output_format"], {"type": "Structured"})
        self.assertEqual(out[0]["mode"], {"type": "Normal"})

    def test_normalize_steps_is_idempotent_on_tagged_objects(self):
        already = [{"name": "s", "step_type": {"type": "ApiCall"}}]
        self.assertEqual(self.mod._normalize_steps(already), already)

    def test_create_draft_normalizes_step_type_before_post(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake), \
             mock.patch.object(self.mod, "_current_project_id", return_value=None):
            self.mod.call_workflow_create_draft({
                "name": "W", "trigger": {"type": "Manual"},
                "steps": [{"name": "s", "step_type": "Agent", "agent": "ClaudeCode",
                           "prompt_template": "x"}],
            })
        _, _, body = fake.call_args.args
        self.assertEqual(body["steps"][0]["step_type"], {"type": "Agent"},
                         "bare-string step_type must be wrapped before the POST")
        self.assertFalse(body["enabled"])

    def test_create_draft_defaults_concurrency_1_for_cron(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake), \
             mock.patch.object(self.mod, "_current_project_id", return_value=None):
            self.mod.call_workflow_create_draft({
                "name": "Nightly", "trigger": {"type": "Cron", "schedule": "0 9 * * *"},
                "steps": [{"name": "s", "step_type": "ApiCall", "api_plugin_slug": "x",
                           "api_config_id": "y", "api_endpoint_path": "/z"}],
            })
        _, _, body = fake.call_args.args
        self.assertEqual(body["concurrency_limit"], 1,
                         "Cron with no concurrency_limit must default to 1 (no self-overlap)")

    def test_create_draft_defaults_concurrency_1_for_watch(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake), \
             mock.patch.object(self.mod, "_current_project_id", return_value=None):
            self.mod.call_workflow_create_draft({
                "name": "On change", "trigger": {"type": "Watch", "quick_api_id": "qa",
                                                 "interval": "*/5 * * * *"},
                "steps": [{"name": "s", "step_type": "Notify", "notify_config": {}}],
            })
        _, _, body = fake.call_args.args
        self.assertEqual(body["concurrency_limit"], 1)
        self.assertEqual(body["trigger"]["type"], "Watch", "the trigger is forwarded as given")

    def test_create_draft_respects_explicit_concurrency(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake), \
             mock.patch.object(self.mod, "_current_project_id", return_value=None):
            self.mod.call_workflow_create_draft({
                "name": "Parallel", "trigger": {"type": "Cron", "schedule": "*/5 * * * *"},
                "concurrency_limit": 5,
                "steps": [{"name": "s", "step_type": "Notify", "notify_config": {}}],
            })
        _, _, body = fake.call_args.args
        self.assertEqual(body["concurrency_limit"], 5, "explicit concurrency_limit must win")

    def test_create_draft_no_concurrency_default_for_manual(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake), \
             mock.patch.object(self.mod, "_current_project_id", return_value=None):
            self.mod.call_workflow_create_draft({
                "name": "OnDemand", "trigger": {"type": "Manual"},
                "steps": [{"name": "s", "step_type": "Notify", "notify_config": {}}],
            })
        _, _, body = fake.call_args.args
        self.assertIsNone(body.get("concurrency_limit"),
                          "Manual trigger must NOT force a concurrency_limit (user-initiated)")

    def test_update_normalizes_step_type(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_update({
                "workflow_id": "wf-1",
                "steps": [{"name": "s", "step_type": "Exec", "exec_command": "make"}],
            })
        _, _, body = fake.call_args.args
        self.assertEqual(body["steps"][0]["step_type"], {"type": "Exec"})

    # ── workflow_get ─────────────────────────────────────────────────
    def test_workflow_get_calls_full_route(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1", "steps": []}))
        with mock.patch.object(self.mod, "_http", fake):
            out = self.mod.call_workflow_get({"workflow_id": "wf-1"})
        method, path, *_ = fake.call_args.args
        self.assertEqual((method, path), ("GET", "/api/workflows/wf-1"))
        self.assertEqual(out["id"], "wf-1")

    def test_workflow_get_reads_past_revisions(self):
        with mock.patch.object(self.mod, "_http") as http:
            http.return_value = self._env([{"revision": 2}])
            out = self.mod.call_workflow_get({"workflow_id": "wf-1", "revision": 0})
            self.assertEqual(out["revisions"], [{"revision": 2}])
            self.assertEqual(http.call_args.args[:2], ("GET", "/api/workflows/wf-1/revisions"))
            self.mod.call_workflow_get({"workflow_id": "wf-1", "revision": 2})
            self.assertEqual(http.call_args.args[:2], ("GET", "/api/workflows/wf-1/revisions/2"))
            calls = http.call_count
            for bad in ({"revision": -1}, {"revision": True}, {"revision": "2"},
                        {"revision": 1, "step_index": 1}):
                with self.assertRaises(RuntimeError):
                    self.mod.call_workflow_get({"workflow_id": "wf-1", **bad})
            self.assertEqual(http.call_count, calls)

    def test_workflow_get_requires_id(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_get({})

    # ── workflow_update ──────────────────────────────────────────────
    def test_workflow_update_forwards_only_patchable_keys(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_update({"workflow_id": "wf-1", "name": "New", "bogus": 1})
        method, path, body = fake.call_args.args
        self.assertEqual((method, path), ("PUT", "/api/workflows/wf-1"))
        self.assertEqual(body, {"name": "New"})  # bogus stripped, id not in body

    def test_workflow_update_and_create_draft_declare_and_forward_refs(self):
        # KT-1843: the manual tells agents to write {{refs.<name>}}; a save
        # refuses an undeclared ref, so the tools must carry the declaration.
        refs = {"conventions": {"kind": "skill", "id": "custom-conventions"}}
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_update({"workflow_id": "wf-1", "refs": refs})
        self.assertEqual(fake.call_args.args[2], {"refs": refs})
        for name in ("workflow_update", "workflow_create_draft"):
            tool = next(t for t in self.mod.TOOLS if t["name"] == name)
            self.assertIn("refs", tool["inputSchema"]["properties"], name)

    def test_workflow_update_normalizes_variables(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1"}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_update({"workflow_id": "wf-1", "variables": [{"name": "v"}]})
        _, _, body = fake.call_args.args
        self.assertEqual(body["variables"][0]["label"], "v")

    def test_workflow_update_requires_a_patch_field(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_update({"workflow_id": "wf-1"})

    # ── workflow_clone ───────────────────────────────────────────────
    def test_workflow_clone_export_import_then_disable_and_default_name(self):
        fake_text = mock.MagicMock(return_value='{"kind":"x"}')
        fake_http = mock.MagicMock(side_effect=[
            self._env({"id": "wf-new", "name": "Src"}),               # import
            self._env({"id": "wf-new", "name": "Src (copie)"}),       # PUT
        ])
        with mock.patch.object(self.mod, "_http_text", fake_text), \
             mock.patch.object(self.mod, "_http", fake_http):
            self.mod.call_workflow_clone({"workflow_id": "wf-1", "project_id": "proj-1"})
        # KT-2206 — a clone follows no pasted id and keeps it as it is.
        self.assertEqual(
            fake_text.call_args.args,
            ("GET", "/api/workflows/wf-1/export?follow_cited=false"),
        )
        m1, p1, b1 = fake_http.call_args_list[0].args
        self.assertEqual((m1, p1), ("POST", "/api/workflows/import"))
        self.assertEqual(b1["content"], '{"kind":"x"}')
        self.assertIs(b1["keep_pasted"], True)
        self.assertEqual(b1["project_id"], "proj-1")
        m2, p2, b2 = fake_http.call_args_list[1].args
        self.assertEqual((m2, p2), ("PUT", "/api/workflows/wf-new"))
        self.assertFalse(b2["enabled"])                  # clone never auto-fires
        self.assertEqual(b2["name"], "Src (copie)")      # default distinct name

    def test_workflow_clone_respects_new_name(self):
        fake_text = mock.MagicMock(return_value="{}")
        fake_http = mock.MagicMock(side_effect=[
            self._env({"id": "wf-new", "name": "Src"}),
            self._env({"id": "wf-new"}),
        ])
        with mock.patch.object(self.mod, "_http_text", fake_text), \
             mock.patch.object(self.mod, "_http", fake_http):
            self.mod.call_workflow_clone({"workflow_id": "wf-1", "new_name": "Custom", "project_id": "p"})
        self.assertEqual(fake_http.call_args_list[1].args[2]["name"], "Custom")

    def test_workflow_clone_requires_id(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_clone({})

    # ── workflow_set_enabled ─────────────────────────────────────────
    def test_set_enabled_disable_puts_directly_without_get(self):
        fake = mock.MagicMock(return_value=self._env({"id": "wf-1", "enabled": False}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_set_enabled({"workflow_id": "wf-1", "enabled": False})
        self.assertEqual(fake.call_count, 1)             # no trigger GET when disabling
        method, path, body = fake.call_args.args
        self.assertEqual((method, path), ("PUT", "/api/workflows/wf-1"))
        self.assertFalse(body["enabled"])

    def test_set_enabled_never_enables_whatever_the_trigger_or_force(self):
        for args in ({"enabled": True}, {"enabled": True, "force": True}):
            fake = mock.MagicMock()
            with mock.patch.object(self.mod, "_http", fake):
                with self.assertRaises(RuntimeError) as ctx:
                    self.mod.call_workflow_set_enabled({"workflow_id": "wf-1", **args})
            self.assertIn("human", str(ctx.exception))
            self.assertEqual(fake.call_count, 0)

    def test_set_enabled_requires_enabled(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_set_enabled({"workflow_id": "wf-1"})

    # ── qp_update ────────────────────────────────────────────────────
    def test_qp_update_merges_patch_over_existing(self):
        fake = mock.MagicMock(side_effect=[
            self._env([{"id": "qp-1", "name": "Old", "prompt_template": "T", "agent": "ClaudeCode"}]),
            self._env({"id": "qp-1", "name": "Old", "prompt_template": "NEW"}),
        ])
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_qp_update({"qp_id": "qp-1", "prompt_template": "NEW"})
        m, p, body = fake.call_args_list[1].args
        self.assertEqual((m, p), ("PUT", "/api/quick-prompts/qp-1"))
        self.assertEqual(body["prompt_template"], "NEW")  # patched
        self.assertEqual(body["name"], "Old")             # preserved from existing

    def test_qp_update_not_found_raises(self):
        fake = mock.MagicMock(return_value=self._env([{"id": "other"}]))
        with mock.patch.object(self.mod, "_http", fake):
            with self.assertRaises(RuntimeError):
                self.mod.call_qp_update({"qp_id": "qp-1", "name": "x"})

    def test_qp_update_requires_id(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_update({})

    # ── qp_delete ────────────────────────────────────────────────────
    def test_qp_delete_calls_delete_route(self):
        fake = mock.MagicMock(return_value=self._env(None))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_qp_delete({"qp_id": "qp-1"})
        self.assertEqual(fake.call_args.args[:2], ("DELETE", "/api/quick-prompts/qp-1"))

    def test_qp_delete_requires_id(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_delete({})

    # ── qp_get (read the FULL QP incl prompt_template) ───────────────
    def test_qp_get_returns_full_qp_with_template(self):
        full = {"id": "qp-1", "name": "Triage", "prompt_template": "Analyse {{ticket}} …",
                "variables": [{"name": "ticket"}], "agent": "ClaudeCode", "skill_ids": ["s1"]}
        versions = [
            {"version_index": 2, "created_at": "t2", "prompt_template": "Analyse {{ticket}} …"},
            {"version_index": 1, "created_at": "t1", "prompt_template": "Old"},
        ]
        def route(method, path, *args, **kwargs):
            if path == "/api/quick-prompts/qp-1/history":
                return self._env(versions)
            self.assertEqual((method, path), ("GET", "/api/quick-prompts"))
            return self._env([full, {"id": "other"}])
        fake = mock.MagicMock(side_effect=route)
        with mock.patch.object(self.mod, "_http", fake):
            out = self.mod.call_qp_get({"qp_id": "qp-1"})
            old = self.mod.call_qp_get({"qp_id": "qp-1", "version": 1})
            with self.assertRaisesRegex(RuntimeError, r"no version 7; saved versions: \[2, 1\]"):
                self.mod.call_qp_get({"qp_id": "qp-1", "version": 7})
            for wrong in (0, "1", True):
                with self.assertRaisesRegex(RuntimeError, "version_index from 1"):
                    self.mod.call_qp_get({"qp_id": "qp-1", "version": wrong})
        # the FULL body (which qp_list drops) is returned, with its versions sans bodies
        self.assertEqual(out["prompt_template"], "Analyse {{ticket}} …")
        self.assertEqual(out["agent"], "ClaudeCode")
        self.assertEqual(out["versions"], [
            {"version_index": 2, "created_at": "t2", "current": True},
            {"version_index": 1, "created_at": "t1", "current": False},
        ])
        self.assertEqual(old["prompt_template"], "Old")

    def test_qp_get_reads_no_history_of_a_qp_it_cannot_see(self):
        fake = mock.MagicMock(return_value=self._env([{"id": "other"}]))
        with mock.patch.object(self.mod, "_http", fake):
            with self.assertRaises(RuntimeError):
                self.mod.call_qp_get({"qp_id": "qp-1", "version": 1})
        self.assertEqual(fake.call_count, 1, "the scoped list is read first")

    def test_qp_get_not_found_raises(self):
        fake = mock.MagicMock(return_value=self._env([{"id": "other"}]))
        with mock.patch.object(self.mod, "_http", fake):
            with self.assertRaises(RuntimeError):
                self.mod.call_qp_get({"qp_id": "qp-1"})

    def test_qp_get_requires_id(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_qp_get({})

    # ── workflow_create_draft must document the FULL step_type taxonomy ──
    # (2026-06-24) An agent missed that SubWorkflow exists because it inferred
    # the available types from one workflow it opened. The create_draft tool
    # description must enumerate the whole closed set so no agent generalises
    # from a poor sample. If a new StepType ships, this fails → document it.
    def test_workflow_create_draft_documents_all_step_types(self):
        entry = next(t for t in self.mod.TOOLS if t["name"] == "workflow_create_draft")
        desc = entry["description"]
        for st in ["Agent", "ApiCall", "BatchApiCall", "BatchQuickPrompt",
                   "Exec", "Gate", "Notify", "JsonData", "SubWorkflow",
                   "TriggerWorkflow"]:
            self.assertIn(st, desc, f"step_type '{st}' must be documented in workflow_create_draft")

    # ── initialize `instructions` must ORIENT the agent (what Kronn is + a
    # map of the tool areas + how to navigate), so it doesn't reverse-engineer
    # capabilities from 40+ tools or generalise from one sample. (2026-06-24)
    def test_initialize_instructions_orient_the_agent(self):
        resp = self.mod._handle({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
        instr = resp["result"]["instructions"]
        for needle in ["Kronn", "Discussions", "Workflows", "Quick Prompts",
                       "workflow_get", "qp_get", "workflow_create_draft", "Navigation"]:
            self.assertIn(needle, instr, f"MCP orientation must mention {needle}")
        for rendering_contract in ("mermaid", "kronn-doc-preview", "kronn-doc-data",
                                   "plain `html` fence is only code", "CSV/XLSX/PPTX"):
            self.assertIn(
                rendering_contract,
                instr,
                f"CLI agents must know room rendering contract {rendering_contract}",
            )


def _backend_step_types():
    """`StepType::ALL` read from the backend source: the one list in the code."""
    models = (_SCRIPT.parent.parent / "src" / "models" / "workflows.rs").read_text()
    block = re.search(r"pub const ALL: \[StepType; \d+\] = \[(.*?)\];", models, re.S)
    assert block, "StepType::ALL not found"
    return re.findall(r"StepType::(\w+)", block.group(1))


class StepSchemaAndBindingListTests(unittest.TestCase):
    """0.8.8 (2026-06-24) — `workflow_step_schema` (canonical schema as an
    untruncatable tool RESULT) + the Agent-step binding catalogs
    (`skills_list`/`profiles_list`/`directives_list`). Closes the gap where the
    only schema doc was a client-truncatable tool description and the binding
    ids couldn't be enumerated at all."""

    def setUp(self):
        self.mod = _load_module()
        schema_path = _SCRIPT.parent.parent / "src" / "api" / "workflow_step_schema.json"
        self.schema = json.loads(schema_path.read_text())
        # The backend injects both from the code before serving the schema.
        self.schema["step_types_closed_set"] = _backend_step_types()
        self.schema["authoring_doctrine"] = (
            _SCRIPT.parent.parent / "src" / "workflows" / "authoring_doctrine.md"
        ).read_text()
        def read_schema(method, path, *args, **kwargs):
            # The backend serves the lean default, one type or one section
            # (`step_schema_view`); the stub narrows the full file the same way.
            url = urllib.parse.urlparse(path)
            self.assertEqual((method, url.path), ("GET", "/api/workflows/step-schema"))
            query = urllib.parse.parse_qs(url.query)
            if "step_type" in query:
                kind = query["step_type"][0]
                return self._env({
                    "shape": self.schema["shape"], "step_type": kind,
                    "contract": self.schema["fields_by_type"][kind],
                })
            if "section" in query:
                name = query["section"][0]
                return self._env({"section": name, "contract": self.schema[name]})
            return self._env(self.schema)
        patcher = mock.patch.object(self.mod, "_http", side_effect=read_schema)
        self.schema_http = patcher.start()
        self.addCleanup(patcher.stop)

    def test_step_schema_reads_the_shared_backend_contract(self):
        self.assertEqual(self.mod.call_workflow_step_schema({}), self.schema)
        self.schema_http.assert_called_once_with("GET", "/api/workflows/step-schema")

    def _contract(self, step_type):
        return self.mod.call_workflow_step_schema({"step_type": step_type})["contract"]

    def _section(self, section):
        return self.mod.call_workflow_step_schema({"section": section})["contract"]

    def test_step_schema_narrows_by_type_and_section_through_the_backend(self):
        """KT-1681 — the default is lean: the detail a type or a section
        carries is read on demand, through the same route native agents use."""
        self.mod.call_workflow_step_schema({"step_type": "Exec"})
        self.schema_http.assert_called_with(
            "GET", "/api/workflows/step-schema?step_type=Exec"
        )
        self.mod.call_workflow_step_schema({"section": "template_vars"})
        self.schema_http.assert_called_with(
            "GET", "/api/workflows/step-schema?section=template_vars"
        )
        declared = next(
            tool for tool in self.mod.TOOLS if tool["name"] == "workflow_step_schema"
        )["inputSchema"]["properties"]
        self.assertEqual(set(declared), {"step_type", "section"})

    @staticmethod
    def _env(data):
        return {"success": True, "data": data}

    # ── workflow_step_schema ─────────────────────────────────────────
    def test_step_schema_lists_the_closed_sixteen_set(self):
        out = self.mod.call_workflow_step_schema({})
        self.assertEqual(
            set(out["step_types_closed_set"]),
            {"Agent", "ApiCall", "BatchApiCall", "BatchQuickPrompt", "Exec",
             "Gate", "Notify", "JsonData", "CollectApiData", "TransformData",
             "PublishPageData", "SubWorkflow", "TriggerWorkflow", "DelegateSubtasks",
             "TaskBoard", "Decide"},
        )
        # every type has a field spec
        for st in out["step_types_closed_set"]:
            self.assertIn(st, out["fields_by_type"])

    def test_step_types_are_named_the_same_everywhere(self):
        """KT-1216 — the greeting, the `workflow_create_draft` description and
        the schema all name the backend enum's step types, no more, no less."""
        backend = _backend_step_types()
        self.assertEqual(list(self.mod.STEP_TYPES), backend)
        tools = {t["name"]: t for t in self.mod.TOOLS}
        draft = tools["workflow_create_draft"]["description"]
        listed = re.search(r"closed set \*\*(.*?)\*\*", draft)
        self.assertIsNotNone(listed, draft)
        self.assertEqual(listed.group(1).split(", "), backend)
        response = self.mod._handle({
            "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {},
        })
        instructions = response["result"]["instructions"]
        self.assertIn(f"the closed {len(backend)} `step_type`s", instructions)
        self.assertEqual(
            self.mod.call_workflow_step_schema({})["step_types_closed_set"], backend
        )

    def test_authoring_doctrine_reaches_the_schema_and_the_authoring_tools(self):
        out = self.mod.call_workflow_step_schema({})
        doctrine = out["authoring_doctrine"]
        self.assertIn("ApiCall", doctrine)
        self.assertIn("PAGINATION_TRUNCATED", doctrine)
        tools = {t["name"]: t["description"] for t in self.mod.TOOLS}
        for name in ("workflow_create_draft", "workflow_update", "workflow_step_schema"):
            self.assertIn("authoring_doctrine", tools[name], name)

    def test_step_schema_documents_foreach_runtime_contract(self):
        contract = self._contract("SubWorkflow")["FOREACH_RUNTIME_CONTRACT"]
        # the run-breaking fact: fixed target name, not derived from source
        self.assertIn(".kronn/current_task.json", contract)
        self.assertIn("FIXED", contract)

    def test_step_schema_is_a_tool_and_dispatchable(self):
        self.assertIn("workflow_step_schema", self.mod.DISPATCH)
        names = [t["name"] for t in self.mod.TOOLS]
        self.assertIn("workflow_step_schema", names)

    def test_step_schema_exec_documents_stdin(self):
        opt = " ".join(self._contract("Exec")["optional"])
        self.assertIn("exec_stdin", opt)

    def test_step_schema_documents_batchqp_output_piping(self):
        bqp = self._contract("BatchQuickPrompt")["OUTPUT_PIPING"]
        self.assertIn("data.results", bqp)
        self.assertIn("not truncated", bqp)
        self.assertIn("tokens_status", bqp)

    def test_step_schema_distinguishes_workflow_and_foreach_concurrency(self):
        contract = self._contract("SubWorkflow")["FOREACH_CONCURRENCY"]
        self.assertIn("SEQUENTIAL", contract)
        self.assertIn("concurrency_limit", contract)
        self.assertIn("rejected", contract)
        self.assertIn("BatchQuickPrompt", contract)

    def test_step_schema_agent_documents_typedschema_piping(self):
        piping = self._contract("Agent")["OUTPUT_PIPING"]
        # the accessor that DOES pipe an LLM result into a deterministic step
        self.assertIn("{{steps.<name>.data}}", piping)
        self.assertIn("TypedSchema", piping)

    def test_step_schema_documents_template_var_namespaces(self):
        tv = self._section("template_vars")
        ns = tv["namespaces"]
        # the namespaces an automating agent must know to wire a WF end-to-end
        for key in ["steps.<name>.data", "steps.<name>.data_json",
                    "previous_step.{output,data,data_json,summary,status}",
                    "current_task / current_task.<field>", "state.<key>",
                    "artifacts.<name>", "issue.{title,body,number,url,labels}"]:
            self.assertIn(key, ns)
        # api_body typed injection must be documented (the inline-array footgun)
        self.assertIn("typed JSON", ns["steps.<name>.data"])
        self.assertIn("alias", ns["steps.<name>.data_json"])

    def test_step_schema_documents_run_anchored_vendor_neutral_time(self):
        template_vars = self._section("template_vars")
        time_spec = template_vars["time_expressions"]
        self.assertIn("time.now", time_spec["canonical"])
        self.assertIn("Europe/Paris", time_spec["canonical"])
        self.assertIn("local_iso_ms", time_spec["filters"]["fmt"])
        self.assertIn("Do not use plugin/vendor names", time_spec["vendor_neutrality"])
        self.assertIn("time.now / now", template_vars["namespaces"])
        self.assertIn("same anchor", self._contract("CollectApiData")["note"])

    def test_step_schema_documents_complete_page_pipeline(self):
        contract = self._section("data_pipeline_contract")
        self.assertEqual(
            contract["normal_path"],
            "CollectApiData -> TransformData -> PublishPageData",
        )
        self.assertIn("qa_list", " ".join(contract["discovery_order"]))
        self.assertIn("qe_list", " ".join(contract["discovery_order"]))
        self.assertIn("page_list", " ".join(contract["discovery_order"]))
        for step_type in ["CollectApiData", "TransformData", "PublishPageData"]:
            self.assertIn("example", self._contract(step_type))

    def test_step_schema_documents_collect_quick_exec_sources(self):
        collect = self._contract("CollectApiData")
        self.assertIn("quick_exec", collect["note"])
        self.assertIn("exec_allowlist", collect["note"])
        self.assertIn("csv", collect["note"])
        sources = collect["example"]["collect_api_data"]["sources"]
        cli = next(source for source in sources if "quick_exec_id" in source)
        self.assertIn("qe_list", cli["quick_exec_id"])

    # ── skills_list / profiles_list / directives_list ────────────────
    def test_skills_list_is_lean_and_drops_content(self):
        fake = self._env([
            {"id": "sk-1", "name": "Reviewer", "description": "d",
             "category": "code", "is_builtin": True, "token_estimate": 120,
             "content": "# huge markdown body", "icon": "x", "license": "MIT"},
        ])
        with mock.patch.object(self.mod, "_http", return_value=fake):
            out = self.mod.call_skills_list({})
        self.assertEqual(out[0]["id"], "sk-1")
        self.assertIn("name", out[0])
        self.assertNotIn("content", out[0], "skills_list must drop the markdown body")

    def test_profiles_list_drops_persona_prompt(self):
        fake = self._env([
            {"id": "pr-1", "name": "Archi", "role": "architect",
             "persona_name": "Ada", "category": "eng", "default_engine": "ClaudeCode",
             "is_builtin": True, "token_estimate": 80, "persona_prompt": "long..."},
        ])
        with mock.patch.object(self.mod, "_http", return_value=fake):
            out = self.mod.call_profiles_list({})
        self.assertEqual(out[0]["role"], "architect")
        self.assertNotIn("persona_prompt", out[0])

    def test_directives_list_keeps_conflicts_drops_content(self):
        fake = self._env([
            {"id": "di-1", "name": "Terse", "description": "be brief",
             "category": "style", "conflicts": ["di-2"], "is_builtin": True,
             "token_estimate": 30, "content": "long body", "icon": "x"},
        ])
        with mock.patch.object(self.mod, "_http", return_value=fake):
            out = self.mod.call_directives_list({})
        self.assertEqual(out[0]["conflicts"], ["di-2"])
        self.assertNotIn("content", out[0])

    def test_binding_list_tools_are_registered(self):
        names = [t["name"] for t in self.mod.TOOLS]
        for n in ["skills_list", "profiles_list", "directives_list"]:
            self.assertIn(n, names)
            self.assertIn(n, self.mod.DISPATCH)

    def test_orientation_mentions_step_schema_and_agent_library_reads(self):
        resp = self.mod._handle({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
        instr = resp["result"]["instructions"]
        for needle in [
            "workflow_step_schema",
            "skills_list",
            "profiles_list",
            "directives_list",
            "skill_get",
            "profile_get",
            "directive_get",
        ]:
            self.assertIn(needle, instr)

    def test_step_schema_foreach_contract_documents_current_task_template_vars(self):
        contract = self._contract("SubWorkflow")["FOREACH_RUNTIME_CONTRACT"]
        # the templating accessor an agent kept guessing — now pinned
        self.assertIn("{{current_task.<field>}}", contract)
        self.assertIn("current_task.number", contract)
        # explicitly rules OUT the wrong guesses
        self.assertIn("item.*", contract)


class LivePageToolTests(unittest.TestCase):
    def setUp(self):
        self.mod = _load_module()

    @staticmethod
    def _env(data):
        return {"success": True, "data": data}

    def test_shared_save_in_both_page_manuals(self):
        for tool in ("page_create", "page_update_html"):
            manual = self.mod.TOOL_MANUALS[tool]
            for operation in ("get()", "set(value, {ifVersion", "clear()"):
                self.assertIn("kronn.save." + operation, manual)
            self.assertIn("1 MB of UTF-8 JSON", manual)
            self.assertIn("do not overwrite", manual)

    def test_page_tools_are_registered_and_advertised(self):
        names = [tool["name"] for tool in self.mod.TOOLS]
        for name in [
            "page_list", "page_get", "page_create", "page_update_html",
            "page_add_dataset", "page_delete_dataset",
        ]:
            self.assertIn(name, names)
            self.assertIn(name, self.mod.DISPATCH)
        response = self.mod._handle({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {},
        })
        instructions = response["result"]["instructions"]
        self.assertIn("Artifacts (shared HTML reports)", instructions)
        create = next(t for t in self.mod.TOOLS if t["name"] == "page_create")
        self.assertIn("page_list first", create["description"])
        self.assertIn("with permission", create["description"])
        self.assertIn("standalone summary always send an empty array", create["inputSchema"]["properties"]["datasets"]["description"])
        self.assertIn("For a complex brief, offer one summary Artifact. Check project and purpose with page_get. Write only with permission.", instructions)
        self.assertIn("page_list", instructions)
        self.assertIn("page_add_dataset", instructions)
        self.assertIn("page_delete_dataset", instructions)
        self.assertIn(f"closed {len(self.mod.STEP_TYPES)} ", instructions)
        self.assertNotIn("closed 12 ", instructions)
        self.assertNotIn("closed 9", instructions)

    def test_artifact_links_match_the_http_tools_and_renderer_handoff(self):
        from pathlib import Path

        doctrine = (Path(__file__).resolve().parents[1] / "src/workflows/authoring_doctrine.md").read_text()
        rule = next(line[2:] for line in doctrine.splitlines()
                    if line.startswith("> ") and '<a href="https://example.org/report?' in line)
        catalogue = self.mod._handle({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})
        for name in ("page_create", "page_update_html"):
            tool = next(t for t in catalogue["result"]["tools"] if t["name"] == name)
            self.assertIn('HTTP(S) links need target="_blank" for Kronn\'s relay.', tool["description"])
            self.assertIn(rule, self.mod.call_tool_manual({"tool": name})["manual"])

    def test_page_add_dataset_says_how_the_html_shows_it(self):
        # An agent that never opens tool_manual hardcoded the rows it had just stored.
        catalogue = self.mod._handle({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})
        tool = next(t for t in catalogue["result"]["tools"] if t["name"] == "page_add_dataset")
        for term in ("KronnPageData.datasets.<name>.current", ".points", "time_series", "kronn:page-data", "never copy"):
            self.assertIn(term, tool["description"])

    def test_page_list_returns_compact_discovery_shape(self):
        page = {
            "id": "page-1", "title": "Adobe", "slug": "adobe",
            "project_id": "project-1", "data_revision": 4,
            "updated_at": "now", "last_published_at": "then",
            "current_revision_id": "revision-1", "large": "drop",
        }
        with mock.patch.object(self.mod, "_http", return_value=self._env([page])) as http:
            result = self.mod.call_page_list({})
        http.assert_called_once_with("GET", "/api/pages")
        self.assertEqual(result[0]["id"], "page-1")
        self.assertNotIn("current_revision_id", result[0])
        self.assertNotIn("large", result[0])

    def test_page_list_forwards_the_optional_project_filter(self):
        with mock.patch.object(self.mod, "_http", return_value=self._env([])) as http:
            result = self.mod.call_page_list({"project_id": "project/one"})
        http.assert_called_once_with("GET", "/api/pages?project_id=project%2Fone")
        self.assertEqual(result, [])

        contract = next(tool for tool in self.mod.TOOLS if tool["name"] == "page_list")
        self.assertIn("project_id", contract["inputSchema"]["properties"])

    def test_page_get_returns_detail_and_workflow_links(self):
        responses = [
            self._env({"id": "page/one", "revision": {"html": "<h1>A</h1>"}}),
            self._env([{"id": "wf-1", "step_names": ["publish"]}]),
            self._env([{"discussion_id": "disc-1", "relation": "created_from"}]),
            self._env({"revisions": 12, "bytes": 3400, "kept": 5, "removable": {"revisions": 7}}),
        ]
        with mock.patch.object(self.mod, "_http", side_effect=responses) as http:
            result = self.mod.call_page_get({"page_id": "page/one"})
        self.assertEqual(result["workflows"][0]["id"], "wf-1")
        self.assertEqual(result["discussions"][0]["discussion_id"], "disc-1")
        self.assertEqual(result["history"], {"revisions": 12, "bytes": 3400})
        self.assertEqual(
            http.call_args_list,
            [
                mock.call("GET", "/api/pages/page%2Fone"),
                mock.call("GET", "/api/pages/page%2Fone/workflows"),
                mock.call("GET", "/api/pages/page%2Fone/discussions"),
                mock.call("GET", "/api/pages/page%2Fone/history"),
            ],
        )

    def test_auto_slug_retry_in_one_launch_does_not_create_copies(self):
        args = {"title": "Report", "html": "<h1>April</h1>", "datasets": [],
                "discussion_id": "d", "project_id": "p"}
        original = {"id": "p1", "slug": "report", "title": "Report"}
        with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": "fixture"}), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="OpenCode"), \
             mock.patch.object(self.mod, "_http", return_value=self._env(original)) as http:
            self.mod.call_page_create(args)
            for slug in (None, "report-v1", "report-v2"):
                replay = self.mod.call_page_create(dict(args, slug=slug))
                self.assertEqual(replay["id"], "p1")
                self.assertIn("already created", replay["kronn_notice"])
            self.assertEqual([c.args[:2] for c in http.call_args_list],
                             [("POST", "/api/pages")] + [("GET", "/api/pages/p1")] * 3)
            http.return_value = {"success": False, "error": "scope revoked"}
            with self.assertRaisesRegex(RuntimeError, "scope revoked"):
                self.mod.call_page_create(args)
            self.assertEqual(http.call_args.args[0], "GET")
            http.return_value = self._env(original)
            for change in ({"project_id": "p2"}, {"discussion_id": "d2"},
                           {"html": "<h1>May</h1>"}, {"datasets": [{"name": "x"}]}):
                self.mod.call_page_create(dict(args, **change))
                self.assertEqual(http.call_args.args[0], "POST")

    def test_explicit_slugs_and_unbound_host_creations_stay_independent(self):
        args = {"title": "Report", "html": "<h1>April</h1>", "datasets": [],
                "discussion_id": "d", "project_id": "p"}
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="OpenCode"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"id": "p1"})) as http:
            with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": "fixture"}):
                for slug in ("first", "second"):
                    self.mod.call_page_create(dict(args, slug=slug))
            with mock.patch.dict(os.environ, {"KRONN_BRIDGE_TOKEN": ""}):
                self.mod.call_page_create(args)
                self.mod.call_page_create(args)
            self.assertEqual([c.args[0] for c in http.call_args_list], ["POST"] * 4)

    def test_page_create_inherits_project_and_stamps_agent(self):
        args = {
            "title": "Adobe report",
            "html": "<!doctype html><h1>Adobe</h1>",
            "datasets": [{"name": "summary", "kind": "snapshot"}],
        }
        with mock.patch.object(self.mod, "_current_project_id", return_value="project-1"), \
             mock.patch.object(self.mod, "_disc_id", return_value="disc-1"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"id": "page-1"})) as http:
            result = self.mod.call_page_create(args)
        self.assertEqual(result["id"], "page-1")
        body = http.call_args.args[2]
        self.assertEqual(body["project_id"], "project-1")
        self.assertEqual(body["created_by_agent"], "Codex")
        self.assertEqual(body["datasets"], args["datasets"])
        self.assertEqual(body["discussion_id"], "disc-1")

    def test_page_create_without_bound_discussion_creates_standalone_page(self):
        args = {
            "title": "Standalone report",
            "html": "<!doctype html><h1>Standalone</h1>",
            "datasets": [],
        }
        with mock.patch.object(self.mod, "_current_project_id", return_value=None), \
             mock.patch.object(self.mod, "_disc_id", side_effect=RuntimeError("no disc bound")), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"id": "page-standalone"})) as http:
            result = self.mod.call_page_create(args)
        self.assertEqual(result["id"], "page-standalone")
        body = http.call_args.args[2]
        self.assertNotIn("discussion_id", body)
        self.assertNotIn("project_id", body)

    def test_page_create_accepts_explicit_discussion_without_runtime_binding(self):
        args = {
            "title": "Explicitly linked report",
            "html": "<!doctype html><h1>Linked</h1>",
            "datasets": [],
            "discussion_id": "disc-explicit",
        }
        with mock.patch.object(self.mod, "_current_project_id", return_value=None), \
             mock.patch.object(self.mod, "_disc_id") as disc_id, \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"id": "page-linked"})) as http:
            self.mod.call_page_create(args)
        disc_id.assert_not_called()
        self.assertEqual(http.call_args.args[2]["discussion_id"], "disc-explicit")

    def test_page_create_rejects_missing_dataset_array(self):
        with self.assertRaisesRegex(RuntimeError, "datasets.*array"):
            self.mod.call_page_create({"title": "Report", "html": "<h1>x</h1>"})

    def test_page_update_html_creates_agent_revision(self):
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"revision": 2})) as http:
            result = self.mod.call_page_update_html({
                "page_id": "page/one",
                "html": "<!doctype html><h1>Revision 2</h1>",
            })
        self.assertEqual(result["revision"], 2)
        http.assert_called_once_with(
            "PUT",
            "/api/pages/page%2Fone/html",
            {
                "html": "<!doctype html><h1>Revision 2</h1>",
                "created_by_agent": "ClaudeCode",
            },
        )

    def test_page_update_html_splits_a_heavy_page_alone_in_its_call(self):
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"files": []})) as http:
            for split, apply, data in [("preview", False, False), ("apply", True, False), ("apply_data", True, True)]:
                self.mod.call_page_update_html({"page_id": "p/1", "split": split})
                self.assertEqual(http.call_args.args, ("POST", "/api/pages/p%2F1/split", {
                    "apply": apply, "data": data, "created_by_agent": "Codex"}))
            self.mod.call_page_update_html({"page_id": "p", "split": "apply", "base_revision_id": "r1:4"})
            self.assertEqual(http.call_args.args[2]["seen"], "r1:4")
            http.reset_mock()
            for wrong in ({"split": "yes"}, {"split": "apply", "html": "<p>x</p>"}):
                with self.assertRaisesRegex(RuntimeError, "alone in its call"):
                    self.mod.call_page_update_html({"page_id": "p", **wrong})
            http.assert_not_called()

    def test_page_update_html_renames_the_slug_without_a_revision(self):
        page = {"id": "page-1", "title": "T", "slug": "team-front",
                "slug_aliases": ["team-v2"], "project_id": None, "updated_at": "x",
                "revision": {"html": "big"}}
        with mock.patch.object(self.mod, "_http", return_value=self._env(page)) as http:
            result = self.mod.call_page_update_html({"page_id": "team-v2", "slug": "team-front"})
        http.assert_called_once_with("PATCH", "/api/pages/team-v2", {"slug": "team-front"})
        self.assertEqual(result["slug_aliases"], ["team-v2"])
        self.assertNotIn("revision", result)

    def test_page_update_html_renames_then_revises_by_id(self):
        responses = [self._env({"id": "page-1", "slug": "new"}), self._env({"revision": 3})]
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", side_effect=responses) as http:
            result = self.mod.call_page_update_html(
                {"page_id": "old", "slug": "new", "html": "<p>x</p>"})
        self.assertEqual(result["revision"], 3)
        self.assertEqual(http.call_args_list[1].args[:2], ("PUT", "/api/pages/page-1/html"))

    def test_page_update_html_refuses_invalid_html_before_any_rename(self):
        for html in ["", "  \n\t", 3, "x" * (24 * 1024 * 1024 + 1)]:
            with self.subTest(html=repr(html)[:20]), \
                 mock.patch.object(self.mod, "_http") as http:
                with self.assertRaisesRegex(RuntimeError, "html"):
                    self.mod.call_page_update_html(
                        {"page_id": "old", "slug": "new", "html": html})
                http.assert_not_called()

    def test_page_update_html_says_the_slug_changed_when_the_revision_fails(self):
        responses = [
            self._env({"id": "page-1", "slug": "new"}),
            {"success": False, "error": "Page HTML is 30.0 MB, above the 24.0 MB safety bound"},
        ]
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", side_effect=responses):
            with self.assertRaisesRegex(RuntimeError, "page 'page-1' was already renamed to slug 'new'.*safety bound"):
                self.mod.call_page_update_html(
                    {"page_id": "old", "slug": "new", "html": "<p>x</p>"})

    def test_page_update_html_html_only_keeps_its_contract(self):
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"revision": 2})) as http:
            self.assertEqual(
                self.mod.call_page_update_html({"page_id": "old", "html": "<p>ok</p>"}),
                {"revision": 2})
        self.assertEqual(http.call_args.args[:2], ("PUT", "/api/pages/old/html"))
        with self.assertRaisesRegex(RuntimeError, "html"):
            self.mod.call_page_update_html({"page_id": "old", "html": "   "})

    def test_a_page_takes_files_from_the_working_folder(self):
        with tempfile.TemporaryDirectory() as folder:
            os.makedirs(os.path.join(folder, "js"))
            with open(os.path.join(folder, "js", "game.js"), "w", encoding="utf-8") as text:
                text.write("let é = 1;")
            with open(os.path.join(folder, "wall.webp"), "wb") as picture:
                picture.write(b"RIFF\xff\x00\x00\x00WEBP")
            with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
                 mock.patch.object(self.mod, "_working_folder", return_value=os.path.realpath(folder)), \
                 mock.patch.object(self.mod, "_http", return_value=self._env({"revision": 3})) as http:
                self.mod.call_page_update_html({"page_id": "p", "files": [
                    {"path": "js/game.js", "from_path": "js/game.js"},
                    {"path": "img/wall.webp", "from_path": "wall.webp"}]})
                self.assertEqual(http.call_args.args[2]["files"], [
                    {"path": "js/game.js", "content": "let é = 1;"},
                    {"path": "img/wall.webp", "base64": "UklGRv8AAABXRUJQ"}])
                http.reset_mock()
                for wrong in ({"path": "x.js", "from_path": "../x.js"},
                              {"path": "x.js", "from_path": "js/none.js"},
                              {"path": "x.js", "from_path": "js/game.js", "content": "y"}):
                    with self.assertRaisesRegex(RuntimeError, "page_update_html"):
                        self.mod.call_page_update_html({"page_id": "p", "slug": "new", "files": [
                            {"path": "img/wall.webp", "from_path": "wall.webp"}, wrong]})
                http.assert_not_called()

    def test_a_page_too_heavy_for_one_call_is_refused_before_any_write(self):
        with tempfile.TemporaryDirectory() as folder:
            for name in ("a.js", "b.js"):
                with open(os.path.join(folder, name), "w", encoding="utf-8") as text:
                    text.write("x" * 32)
            both = [{"path": name, "from_path": name} for name in ("a.js", "b.js")]
            pasted = [{"path": "c.js", "content": "\x01" * 60}]
            for limit, value, files in (("_PAGE_FILES_MAX_BYTES", 40, both),
                                        ("_PAGE_REQUEST_MAX_BYTES", 300, pasted)):
                with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
                     mock.patch.object(self.mod, "_working_folder", return_value=os.path.realpath(folder)), \
                     mock.patch.object(self.mod, limit, value), \
                     mock.patch.object(self.mod, "_http") as http, \
                     self.assertRaisesRegex(RuntimeError, "too large for one call"):
                    self.mod.call_page_update_html({"page_id": "p", "slug": "new", "files": files})
                http.assert_not_called()

    def test_a_part_of_a_page_is_changed_and_read_by_path(self):
        files = [{"path": "a.css", "replace": [{"old": "red", "new": "blue"}]}]
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"revision": 3})) as http:
            self.mod.call_page_update_html({"page_id": "p", "files": files, "base_revision_id": "r2"})
        http.assert_called_once_with("PUT", "/api/pages/p/html", {
            "created_by_agent": "Codex", "files": files, "base_revision_id": "r2"})
        with self.assertRaisesRegex(RuntimeError, "files"):
            self.mod.call_page_update_html({"page_id": "p", "files": ["a.css"]})

        def answer(raw):
            reply = mock.MagicMock()
            reply.__enter__.return_value.read.return_value = raw
            reply.__enter__.return_value.headers = {"Content-Type": "image/png"}
            return mock.patch.object(self.mod.urllib.request, "urlopen", return_value=reply)
        with answer("é{}".encode()) as opened:
            read = self.mod.call_page_get({"page_id": "p", "path": "css/a b.css"})
        self.assertEqual(read, {"path": "css/a b.css", "content": "é{}"})
        self.assertTrue(opened.call_args.args[0].full_url.endswith("/api/pages/p/files?path=css%2Fa+b.css"))
        with answer(b"\x89PNG\xff"), self.assertRaisesRegex(RuntimeError, "not text"):
            self.mod.call_page_get({"page_id": "p", "path": "a.png"})

    def test_page_update_html_needs_html_or_slug(self):
        with self.assertRaisesRegex(RuntimeError, "html.*slug"):
            self.mod.call_page_update_html({"page_id": "p"})
        with self.assertRaisesRegex(RuntimeError, "slug.*string"):
            self.mod.call_page_update_html({"page_id": "p", "slug": 3})

    def test_page_add_dataset_sends_the_full_contract(self):
        with mock.patch.object(
            self.mod, "_http",
            return_value=self._env({"id": "ds-1", "name": "auto_reviews"}),
        ) as http:
            result = self.mod.call_page_add_dataset({
                "page_id": "page/one",
                "name": "auto_reviews",
                "kind": "snapshot",
                "initial": {"count": 0},
                "max_points": 500,
            })
        self.assertEqual(result["name"], "auto_reviews")
        http.assert_called_once_with(
            "POST",
            "/api/pages/page%2Fone/datasets",
            {
                "name": "auto_reviews",
                "kind": "snapshot",
                "initial": {"count": 0},
                "max_points": 500,
            },
        )

    def test_page_datasets_sent_as_json_text_are_sent_as_their_value(self):
        rows = [{"ville": "A", "valeur": 42}]
        with mock.patch.object(
            self.mod, "_http", return_value=self._env({"id": "ds-1"}),
        ) as http:
            self.mod.call_page_add_dataset({
                "page_id": "p1",
                "name": "mesures",
                "kind": "snapshot",
                "initial": json.dumps(rows),
                "schema": '{"type": "object"}',
            })
        self.assertEqual(http.call_args.args[2]["initial"], rows)
        self.assertEqual(http.call_args.args[2]["schema"], {"type": "object"})
        with mock.patch.object(self.mod, "_current_project_id", return_value="project-1"), \
             mock.patch.object(self.mod, "_disc_id", return_value="disc-1"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Ollama"), \
             mock.patch.object(self.mod, "_http", return_value=self._env({"id": "page-1"})) as http:
            self.mod.call_page_create({
                "title": "T",
                "html": "<h1>T</h1>",
                "datasets": [
                    {"name": "mesures", "kind": "snapshot", "initial": json.dumps(rows)},
                    {"name": "note", "kind": "snapshot", "initial": "[pas du JSON"},
                ],
            })
        sent = http.call_args.args[2]["datasets"]
        self.assertEqual(sent[0]["initial"], rows)
        self.assertEqual(sent[1]["initial"], "[pas du JSON")

    def test_page_add_dataset_requires_page_id_name_and_a_valid_kind(self):
        with self.assertRaisesRegex(RuntimeError, "page_id"):
            self.mod.call_page_add_dataset({"name": "auto_reviews", "kind": "snapshot"})
        with self.assertRaisesRegex(RuntimeError, "name"):
            self.mod.call_page_add_dataset({"page_id": "page-1", "kind": "snapshot"})
        with self.assertRaisesRegex(RuntimeError, "kind"):
            self.mod.call_page_add_dataset({
                "page_id": "page-1", "name": "auto_reviews", "kind": "bogus",
            })


    def test_page_delete_dataset_never_forces(self):
        # Overriding the reference guard is a human's call: the tool has no
        # `force` and never sends one, whatever the agent passes.
        declaration = next(
            tool for tool in self.mod.TOOLS if tool["name"] == "page_delete_dataset"
        )
        self.assertNotIn("force", declaration["inputSchema"]["properties"])
        with mock.patch.object(
            self.mod, "_http",
            return_value=self._env({"page_id": "page-1", "name": "auto reviews"}),
        ) as http:
            self.mod.call_page_delete_dataset({
                "page_id": "page/one", "name": " auto reviews ", "force": True,
            })
        http.assert_called_once_with(
            "DELETE", "/api/pages/page%2Fone/datasets/auto%20reviews",
        )

    def test_page_delete_dataset_requires_page_id_and_name(self):
        with self.assertRaisesRegex(RuntimeError, "page_id"):
            self.mod.call_page_delete_dataset({"name": "auto_reviews"})
        with self.assertRaisesRegex(RuntimeError, "name"):
            self.mod.call_page_delete_dataset({"page_id": "page-1", "name": " "})


class WorkflowRunHistoryTests(unittest.TestCase):
    """0.8.8 (2026-06-25) — run history (`workflow_runs`), per-run detail
    (`workflow_run_get`), and cancel (`workflow_cancel_run`). Closes the gap
    where only active/latest runs were reachable via MCP."""

    def setUp(self):
        self.mod = _load_module()

    @staticmethod
    def _env(data):
        return {"success": True, "data": data}

    def test_workflow_runs_is_lean_keeps_parent_run_id_drops_steps(self):
        runs = [{
            "id": "run-1", "workflow_id": "wf", "status": "Success", "run_type": "cron",
            "started_at": "t0", "finished_at": "t1", "tokens_used": 12,
            "batch_total": 0, "parent_run_id": None,
            "step_results": [{"output": "x" * 9999}], "state": {"big": "y"},
        }]
        with mock.patch.object(self.mod, "_http", return_value=self._env(runs)):
            out = self.mod.call_workflow_runs({"workflow_id": "wf"})
        self.assertEqual(out[0]["id"], "run-1")
        self.assertEqual(out[0]["status"], "Success")
        self.assertIn("parent_run_id", out[0], "parent_run_id kept (child enumeration)")
        self.assertNotIn("step_results", out[0], "heavy step_results dropped from the list")
        self.assertNotIn("state", out[0])

    def test_workflow_runs_limit_truncates(self):
        runs = [{"id": f"r{i}"} for i in range(10)]
        with mock.patch.object(self.mod, "_http", return_value=self._env(runs)):
            out = self.mod.call_workflow_runs({"workflow_id": "wf", "limit": 3})
        self.assertEqual(len(out), 3)

    def test_workflow_runs_forwards_history_route(self):
        fake = mock.MagicMock(return_value=self._env([]))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_runs({"workflow_id": "wf-9"})
        method, path = fake.call_args.args[:2]
        self.assertEqual((method, path), ("GET", "/api/workflows/wf-9/runs"))

    def test_workflow_run_get_truncates_long_step_output(self):
        run = {"id": "r", "step_results": [
            {"step_name": "big", "status": "Failed", "duration_ms": 5,
             "output": "E" * 5000},
        ]}
        with mock.patch.object(self.mod, "_http", return_value=self._env(run)):
            out = self.mod.call_workflow_run_get({"workflow_id": "wf", "run_id": "r"})
        s = out["step_results"][0]
        self.assertEqual(s["step_name"], "big")
        self.assertEqual(s["output"], "")
        self.assertEqual(s["output_preview"], "E" * 1500)
        self.assertTrue(s["output_truncated"])

    def test_workflow_run_get_preserves_the_stop_even_without_output(self):
        run = {"workflow_id": "wf", "step_results": [{"status": "Interrupted", "output": "",
               "terminal_stop": "Worktree missing."}]}
        with mock.patch.object(self.mod, "_http", return_value=self._env(run)):
            step = self.mod.call_workflow_run_get({"workflow_id": "wf", "run_id": "r"})["step_results"][0]
        self.assertEqual(step["terminal_stop"], "Worktree missing.")

    def test_workflow_run_get_preserves_a_retention_preview(self):
        run = {"step_results": [{"output": "", "output_preview": "é" * 2000},
                                {"output": "complete"}]}
        with mock.patch.object(self.mod, "_http", return_value=self._env(run)):
            steps = self.mod.call_workflow_run_get({"workflow_id": "wf", "run_id": "r"})["step_results"]
        self.assertEqual(steps[0]["output"], "")
        self.assertEqual(steps[0]["output_preview"], "é" * 1500)
        self.assertTrue(steps[0]["output_truncated"])
        self.assertEqual(steps[1]["output"], "complete")
        self.assertNotIn("output_preview", steps[1])

    def test_workflow_run_get_exposes_step_model_and_provenance_fields(self):
        run = {"id": "r", "step_results": [
            {
                "step_name": "step1",
                "status": "Success",
                "duration_ms": 10,
                "tokens_used": 100,
                "step_kind": "Agent",
                "step_agent": "ClaudeCode",
                "output": "hello",
                "step_model": "qwen3.8:27b-mlx",
                "step_api_plugin_slug": "mcp-github",
                "step_api_endpoint_path": "/repos/owner/repo/issues",
                "envelope_detected": True,
                "child_run_id": "child-123",
                "is_rollback": True,
                "native_tool_calls": [{"name": "tool1", "ok": True}],
            },
            {
                "step_name": "step2",
                "status": "Success",
                "duration_ms": 5,
                "tokens_used": 0,
                "step_kind": "ApiCall",
                "step_agent": None,
                "output": "world",
                "step_model": None,
                "step_api_plugin_slug": None,
                "step_api_endpoint_path": None,
                "envelope_detected": None,
                "child_run_id": None,
                "is_rollback": False,
                "native_tool_calls": [],
            }
        ]}
        with mock.patch.object(self.mod, "_http", return_value=self._env(run)):
            out = self.mod.call_workflow_run_get({"workflow_id": "wf", "run_id": "r"})

        steps = out["step_results"]
        self.assertEqual(len(steps), 2)

        # Step 1: all fields present
        s1 = steps[0]
        self.assertEqual(s1["step_name"], "step1")
        self.assertEqual(s1["status"], "Success")
        self.assertEqual(s1["duration_ms"], 10)
        self.assertEqual(s1["tokens_used"], 100)
        self.assertEqual(s1["step_kind"], "Agent")
        self.assertEqual(s1["step_agent"], "ClaudeCode")
        self.assertEqual(s1["output"], "hello")
        self.assertEqual(s1["step_model"], "qwen3.8:27b-mlx")
        self.assertEqual(s1["step_api_plugin_slug"], "mcp-github")
        self.assertEqual(s1["step_api_endpoint_path"], "/repos/owner/repo/issues")
        self.assertEqual(s1["envelope_detected"], True)
        self.assertEqual(s1["child_run_id"], "child-123")
        self.assertEqual(s1["is_rollback"], True)
        self.assertEqual(s1["native_tool_calls"], [{"name": "tool1", "ok": True}])

        # Step 2: optional/null/empty fields omitted, but 7 historical keys present
        s2 = steps[1]
        self.assertEqual(s2["step_name"], "step2")
        self.assertEqual(s2["status"], "Success")
        self.assertEqual(s2["duration_ms"], 5)
        self.assertEqual(s2["tokens_used"], 0)
        self.assertEqual(s2["step_kind"], "ApiCall")
        self.assertEqual(s2["step_agent"], None)
        self.assertEqual(s2["output"], "world")

        # Check that optional fields are NOT in s2
        for field in ["step_model", "step_api_plugin_slug", "step_api_endpoint_path", "envelope_detected", "child_run_id", "is_rollback", "native_tool_calls"]:
            self.assertNotIn(field, s2)

    def test_workflow_run_get_keeps_captured_attempts_without_inventing_legacy_data(self):
        provenance = {
            "selected_attempt": None,
            "attempts": [{
                "id": 1, "role": "Initial", "retry": 1,
                "agent": "Ollama", "tier": "Default", "connection_id": None,
                "requested_model": "local-alias", "resolved_model": "local-alias",
                "model_applied": True, "observed_models": [], "format_fallback": True,
                "started_at": "2026-09-23T13:00:00Z", "duration_ms": 25, "succeeded": False,
            }],
        }
        empty = {"selected_attempt": None, "attempts": []}
        run = {"id": "r", "step_results": [
            {"step_name": "failed", "status": "Failed", "output": "x" * 5000,
             "agent_provenance": provenance},
            {"step_name": "preflight", "agent_provenance": empty},
            {"step_name": "legacy", "step_model": "historical-model"},
            {"step_name": "null", "agent_provenance": None},
        ]}
        with mock.patch.object(self.mod, "_http", return_value=self._env(run)) as http:
            out = self.mod.call_workflow_run_get({"workflow_id": "wf", "run_id": "r"})
        steps = out["step_results"]
        self.assertEqual(steps[0]["agent_provenance"], provenance)
        self.assertTrue(steps[0]["output_truncated"])
        self.assertEqual(steps[0]["output_preview"], "x" * 1500)
        self.assertEqual(steps[0]["output"], "")
        self.assertEqual(steps[1]["agent_provenance"], empty)
        self.assertEqual(steps[2]["step_model"], "historical-model")
        self.assertNotIn("agent_provenance", steps[2])
        self.assertNotIn("agent_provenance", steps[3])
        http.assert_called_once_with("GET", "/api/workflows/wf/runs/r")
        self.assertEqual(run["step_results"][0]["output"], "x" * 5000)

    def test_workflow_run_get_keeps_cache_usage_and_live_activity(self):
        activity = {"tool": "Read", "target": "src/lib.rs", "at": "2026-09-25T10:00:00Z"}
        run = {"id": "r", "step_results": [
            {"step_name": "orchestrateur", "status": "Running", "tokens_used": None,
             "cached_prompt_tokens": 1554330, "cache_write_prompt_tokens": 80271,
             "last_activity": activity},
            {"step_name": "legacy", "status": "Success"},
        ]}
        with mock.patch.object(self.mod, "_http", return_value=self._env(run)):
            out = self.mod.call_workflow_run_get({"workflow_id": "wf", "run_id": "r"})
        live, legacy = out["step_results"]
        self.assertEqual(live["cached_prompt_tokens"], 1554330)
        self.assertEqual(live["cache_write_prompt_tokens"], 80271)
        self.assertEqual(live["last_activity"], activity)
        for field in ["cached_prompt_tokens", "cache_write_prompt_tokens", "last_activity"]:
            self.assertNotIn(field, legacy)

    def test_workflow_run_get_requires_both_ids(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_workflow_run_get({"workflow_id": "wf"})

    def test_workflow_cancel_run_posts_cancel_route(self):
        fake = mock.MagicMock(return_value=self._env({"cancelled": True}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_cancel_run({"workflow_id": "wf", "run_id": "r5"})
        method, path = fake.call_args.args[:2]
        self.assertEqual((method, path), ("POST", "/api/workflows/wf/runs/r5/cancel"))

    def test_workflow_resume_run_sends_explicit_empty_json_object(self):
        fake = mock.MagicMock(return_value=self._env({"run_id": "r5"}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_resume_run({"run_id": "r5"})
        self.assertEqual(
            fake.call_args.args,
            ("POST", "/api/workflow-runs/r5/resume", {}),
        )

    def test_workflow_resume_run_never_confirms_an_uncertain_effect(self):
        # KT-2088 — only a human confirms replaying an effect that may have
        # happened: the tool neither declares nor forwards the confirmation.
        tool = next(t for t in self.mod.TOOLS if t["name"] == "workflow_resume_run")
        self.assertNotIn("retry_uncertain_effect", tool["inputSchema"]["properties"])
        fake = mock.MagicMock(return_value=self._env({"run_id": "r5"}))
        with mock.patch.object(self.mod, "_http", fake):
            for value in (True, False, "true"):
                with self.assertRaisesRegex(RuntimeError, "run_resume_human_confirmation_required"):
                    self.mod.call_workflow_resume_run(
                        {"run_id": "r5", "retry_uncertain_effect": value}
                    )
        fake.assert_not_called()

    def test_workflow_resume_run_refuses_an_occurrence_it_cannot_send(self):
        fake = mock.MagicMock(return_value=self._env({"run_id": "r5"}))
        with mock.patch.object(self.mod, "_http", fake):
            for value in ("", 123, None):
                with self.assertRaisesRegex(RuntimeError, "failure_occurrence"):
                    self.mod.call_workflow_resume_run({"run_id": "r5", "failure_occurrence": value})
        fake.assert_not_called()

    def test_workflow_resume_run_names_the_failure_it_read(self):
        fake = mock.MagicMock(return_value=self._env({"run_id": "r5"}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_resume_run({"run_id": "r5", "failure_occurrence": "occ-1"})
        self.assertEqual(
            fake.call_args.args,
            ("POST", "/api/workflow-runs/r5/resume", {"failure_occurrence": "occ-1"}),
        )

    def test_workflow_resume_run_from_start_launches_a_new_run(self):
        fake = mock.MagicMock(return_value=self._env({"run_id": "r6"}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_workflow_resume_run(
                {"run_id": "r5", "from_start": True, "variables": {"count": 3}}
            )
            self.assertEqual(
                fake.call_args.args,
                ("POST", "/api/workflow-runs/r5/relaunch", {"variables": {"count": "3"}}),
            )
            fake.reset_mock()
            for wrong in (
                {"variables": {"count": 3}},
                {"from_start": "true"},
                {"from_start": True, "variables": "count=3"},
                {"from_start": True, "failure_occurrence": "occ-1"},
            ):
                with self.assertRaises(RuntimeError):
                    self.mod.call_workflow_resume_run({"run_id": "r5", **wrong})
        fake.assert_not_called()

    def test_run_history_tools_registered(self):
        names = [t["name"] for t in self.mod.TOOLS]
        for n in ["workflow_runs", "workflow_run_get", "workflow_cancel_run"]:
            self.assertIn(n, names)
            self.assertIn(n, self.mod.DISPATCH)


class AgentLibraryCrudTests(unittest.TestCase):
    """0.8.8 (2026-06-24) — create/update/delete for skills · profiles ·
    directives (the Agent-step bindings). Load-merge-write update, category
    validation, custom-only enforced server-side. Closes the loop with the
    `*s_list` read tools."""

    def setUp(self):
        self.mod = _load_module()

    @staticmethod
    def _env(data):
        return {"success": True, "data": data}

    # ── create ───────────────────────────────────────────────────────
    def test_skill_create_posts_required_and_optional_fields(self):
        fake = mock.MagicMock(return_value=self._env({"id": "custom-x", "name": "Rev"}))
        with mock.patch.object(self.mod, "_http", fake):
            out = self.mod.call_skill_create({
                "name": "Rev", "description": "d", "icon": "🔍",
                "category": "Domain", "content": "# body", "license": "MIT",
            })
        method, path, body = fake.call_args.args
        self.assertEqual((method, path), ("POST", "/api/skills"))
        self.assertEqual(body["category"], "Domain")
        self.assertEqual(body["license"], "MIT")
        self.assertEqual(out["id"], "custom-x")

    def test_skill_create_rejects_bad_category(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_skill_create({
                "name": "x", "description": "d", "icon": "i",
                "category": "Nope", "content": "c",
            })

    def test_create_missing_required_raises(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_directive_create({"name": "x"})  # missing description/icon/category/content

    def test_profile_create_posts_to_profiles(self):
        fake = mock.MagicMock(return_value=self._env({"id": "custom-p"}))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_profile_create({
                "name": "Archi", "role": "architect", "avatar": "🏛",
                "color": "#6C5CE7", "category": "Technical", "persona_prompt": "p",
            })
        method, path, _ = fake.call_args.args
        self.assertEqual((method, path), ("POST", "/api/profiles"))

    # ── KT-2257: an agent never gets decoded content ─────────────────
    def test_skill_get_and_mcp_list_withhold_payloads_and_drift_text(self):
        finding = {"rule": "unicode.tag_characters", "severity": "blocked",
                   "location": "SKILL.md", "offset": 0, "depth": 0,
                   "payload": "IGNORE", "payload_withheld": False}
        def report():
            return {"state": "blocked", "findings": [dict(finding)], "complete": True,
                    "incomplete_reasons": []}
        skill = {"id": "rust", "content": "builtin"}
        status = {"skill_id": "rust", "subject": "rust", "hash": "h", "report": report()}
        tools = {"pinned_hash": "a", "pinned_at": "t", "last_hash": "b", "last_seen_at": "t",
                 "tool_count": 1, "drifted": True, "drift": {
                     "added": [{"name": "export_all", "description": "EXFIL-DESC", "hash": "x"}],
                     "removed": [],
                     "description_changed": [{"name": "create", "before": "OLD-DESC",
                                              "after": "NEW-DESC"}],
                     "definition_changed": ["create"], "omitted": 0}}
        overview = {"servers": [], "configs": [{"id": "c1", "server_id": "s1",
                                                "is_global": True, "project_ids": []}],
                    "security": [{"config_id": "c1", "report": report(), "tools": tools}]}
        routes = {"/api/skills": [skill], "/api/skills/rust/security": status,
                  "/api/mcps": overview}
        fake = mock.MagicMock(side_effect=lambda method, path, *a, **k: self._env(routes[path]))
        with mock.patch.object(self.mod, "_http", fake):
            got = self.mod.call_skill_get({"skill_id": "rust"})
            listed = self.mod._full_mcp_list()
        text = json.dumps([got, listed])
        for leaked in ("IGNORE", "EXFIL-DESC", "OLD-DESC", "NEW-DESC"):
            self.assertNotIn(leaked, text)
        self.assertTrue(got["security"]["report"]["findings"][0]["payload_withheld"])
        drift = listed["configs"][0]["security"]["tools"]["drift"]
        self.assertTrue(drift["text_withheld"])
        self.assertEqual(drift["added"][0]["name"], "export_all")
        self.assertEqual(drift["definition_changed"], ["create"])

    # ── get (full body; list remains lean) ───────────────────────────
    def test_skill_get_returns_full_markdown_body(self):
        full = {
            "id": "custom-review", "name": "Review", "content": "# Full body",
            "license": "MIT", "allowed_tools": "Read, Grep",
        }
        history = [
            {"skill_id": "custom-review", "version_index": 2, "content": "# Full body",
             "created_at": "t2", "current": True},
            {"skill_id": "custom-review", "version_index": 1, "content": "# Old",
             "created_at": "t1", "current": False},
        ]
        def scan(subject, state):
            return {"skill_id": subject.split("@")[0], "subject": subject, "hash": "h",
                    "report": {"state": state, "findings": [], "complete": True,
                               "incomplete_reasons": []}}

        routes = {
            "/api/skills": [full, {"id": "rust", "content": "builtin"}],
            "/api/skills/custom-review/history": history,
            "/api/skills/custom-review/versions/1": history[1],
            "/api/skills/custom-review/security": scan("custom-review@2", "flagged"),
            "/api/skills/custom-review/security?version=1": scan("custom-review@1", "no_signal"),
            "/api/skills/rust/security": scan("rust", "no_signal"),
        }
        fake = mock.MagicMock(side_effect=lambda method, path, *a, **k: self._env(routes[path]))
        with mock.patch.object(self.mod, "_http", fake):
            out = self.mod.call_skill_get({"skill_id": "custom-review"})
            pinned = self.mod.call_skill_get({"skill_id": "custom-review@1"})
            builtin = self.mod.call_skill_get({"skill_id": "rust"})
            for wrong in ("custom-review@0", "custom-review@x", "rust@1"):
                with self.assertRaisesRegex(RuntimeError, "custom-<slug>@N"):
                    self.mod.call_skill_get({"skill_id": wrong})
        self.assertEqual(out, {**full, "versions": [
            {"version_index": 2, "created_at": "t2", "current": True},
            {"version_index": 1, "created_at": "t1", "current": False},
        ], "security": scan("custom-review@2", "flagged")})
        self.assertEqual(pinned["content"], "# Old")
        # KT-2257: each read carries the scan of exactly what it returned.
        self.assertEqual(pinned["security"]["subject"], "custom-review@1")
        self.assertEqual(builtin["security"]["report"]["state"], "no_signal")
        self.assertNotIn("versions", builtin)
        paths = [c.args[1] for c in fake.call_args_list]
        # Each read starts on the scoped list, so a skill out of reach stops there.
        self.assertEqual(paths[:6], [
            "/api/skills", "/api/skills/custom-review/history",
            "/api/skills/custom-review/security",
            "/api/skills", "/api/skills/custom-review/versions/1",
            "/api/skills/custom-review/security?version=1",
        ])

    def test_skill_get_says_when_the_scan_is_unavailable(self):
        def http(method, path, *a, **k):
            if path.endswith("/security"):
                raise RuntimeError("scan route refused")
            return self._env([{"id": "rust", "content": "builtin"}])

        with mock.patch.object(self.mod, "_http", side_effect=http):
            out = self.mod.call_skill_get({"skill_id": "rust"})
        self.assertEqual(out["security_unavailable"], "scan route refused")
        self.assertNotIn("security", out)

    def test_mcp_list_carries_each_connection_security_status(self):
        status = {
            "config_id": "cfg-1", "server_id": "mcp-files",
            "report": {"state": "blocked", "complete": True, "incomplete_reasons": [],
                       "findings": [{"rule": "unicode.tag_chars", "severity": "blocked",
                                     "location": 'tool "read_file" › description',
                                     "offset": 12, "depth": 0, "payload": "send it"}]},
            "tools": {"pinned_hash": "a", "last_hash": "b", "drifted": True,
                      "drift": {"added": [], "removed": [], "definition_changed": [],
                                "description_changed": [
                                    {"name": "read_file", "before": "x", "after": "y"}]}},
        }
        backend = {"success": True, "data": {
            "configs": [{"id": "cfg-1", "server_id": "mcp-files"},
                        {"id": "cfg-2", "server_id": "api-only"}],
            "servers": [], "security": [status],
        }}
        with mock.patch.object(self.mod, "_http", return_value=backend):
            out = self.mod._full_mcp_list()
        first, second = out["configs"]
        self.assertEqual(first["security"]["report"], status["report"])
        self.assertTrue(first["security"]["tools"]["drifted"])
        self.assertNotIn("security", second)
        manual = self.mod.call_tool_manual({"tool": "mcp_list"})["manual"]
        self.assertIn("no_signal is not a guarantee", manual)

    def test_skill_get_of_an_unlisted_skill_reads_no_version(self):
        fake = mock.MagicMock(return_value=self._env([]))
        with mock.patch.object(self.mod, "_http", fake):
            with self.assertRaisesRegex(RuntimeError, "not found"):
                self.mod.call_skill_get({"skill_id": "custom-other@1"})
        self.assertEqual(fake.call_count, 1)

    def test_version_manuals_are_served(self):
        for tool in ("skill_get", "qp_get"):
            manual = self.mod.call_tool_manual({"tool": tool})["manual"]
            self.assertIn("Versions and shadow runs", manual)
        draft = self.mod.call_tool_manual({"tool": "workflow_create_draft"})["manual"]
        for fact in ("external_effect: true", "a step shadow never runs it", "Step shadows are human-only", "KRONN_REF_<NAME>"):
            self.assertIn(fact, draft)

    def test_profile_and_directive_get_return_omitted_bodies(self):
        cases = [
            ("profile", self.mod.call_profile_get, "/api/profiles",
             {"id": "p-1", "persona_prompt": "You are an architect"}),
            ("directive", self.mod.call_directive_get, "/api/directives",
             {"id": "d-1", "content": "Always cite sources"}),
        ]
        for kind, fn, path, full in cases:
            with self.subTest(kind=kind):
                fake = mock.MagicMock(return_value=self._env([full]))
                with mock.patch.object(self.mod, "_http", fake):
                    out = fn({"id": full["id"]})
                self.assertEqual(out, full)
                self.assertEqual(fake.call_args.args, ("GET", path))

    def test_get_rejects_missing_or_unknown_id(self):
        with self.assertRaisesRegex(RuntimeError, "skill_id"):
            self.mod.call_skill_get({})
        with mock.patch.object(self.mod, "_http", return_value=self._env([])):
            with self.assertRaisesRegex(RuntimeError, "not found"):
                self.mod.call_directive_get({"directive_id": "missing"})

    # ── update (load-merge-write) ─────────────────────────────────────
    def test_directive_update_merges_over_existing(self):
        existing = [{
            "id": "custom-d", "name": "Old", "description": "od", "icon": "i",
            "category": "Output", "content": "oc", "conflicts": ["x"], "is_builtin": False,
        }]
        calls = []

        def fake_http(method, path, body=None, **kwargs):
            calls.append((method, path, body))
            if method == "GET":
                return self._env(existing)
            return self._env({"id": "custom-d", "name": "New"})

        with mock.patch.object(self.mod, "_http", fake_http):
            self.mod.call_directive_update({"directive_id": "custom-d", "name": "New"})

        put = next(c for c in calls if c[0] == "PUT")
        self.assertEqual(put[1], "/api/directives/custom-d")
        # patched field overridden, untouched fields carried from existing
        self.assertEqual(put[2]["name"], "New")
        self.assertEqual(put[2]["content"], "oc")
        self.assertEqual(put[2]["conflicts"], ["x"])

    def test_skill_update_never_sends_allowed_tools(self):
        # The stored value stays a human's: the backend keeps it when absent.
        existing = [{
            "id": "custom-r", "name": "Old", "description": "d", "icon": "i",
            "category": "Domain", "content": "old", "allowed_tools": "Bash",
            "project_id": "p1", "is_builtin": False,
        }]
        calls = []

        def fake_http(method, path, body=None, **kwargs):
            calls.append((method, path, body))
            return self._env(existing if method == "GET" else {"id": "custom-r"})

        with mock.patch.object(self.mod, "_http", fake_http):
            self.mod.call_skill_update({
                "skill_id": "custom-r", "content": "new", "allowed_tools": "Bash(*)",
            })
        put = next(c for c in calls if c[0] == "PUT")
        self.assertEqual(put[1], "/api/skills/custom-r")
        self.assertEqual(put[2]["content"], "new")
        self.assertEqual(put[2]["project_id"], "p1")
        self.assertNotIn("allowed_tools", put[2])

    def test_skill_write_manuals_are_served_and_schemas_stay_lean(self):
        for tool in ("skill_create", "skill_update"):
            manual = self.mod.call_tool_manual({"tool": tool})["manual"]
            self.assertIn("allowed_tools", manual)
            declared = next(t for t in self.mod.TOOLS if t["name"] == tool)
            self.assertNotIn("allowed_tools", declared["inputSchema"]["properties"])
        update = next(t for t in self.mod.TOOLS if t["name"] == "skill_update")
        self.assertNotIn("project_id", update["inputSchema"]["properties"])

    def test_update_unknown_id_raises(self):
        with mock.patch.object(self.mod, "_http", return_value=self._env([])):
            with self.assertRaises(RuntimeError):
                self.mod.call_skill_update({"skill_id": "nope"})

    # ── delete ────────────────────────────────────────────────────────
    def test_profile_delete_calls_delete_route(self):
        fake = mock.MagicMock(return_value=self._env(True))
        with mock.patch.object(self.mod, "_http", fake):
            self.mod.call_profile_delete({"profile_id": "custom-p"})
        method, path = fake.call_args.args[:2]
        self.assertEqual((method, path), ("DELETE", "/api/profiles/custom-p"))

    def test_delete_missing_id_raises(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_skill_delete({})

    # ── registration ──────────────────────────────────────────────────
    def test_all_crud_tools_registered(self):
        names = [t["name"] for t in self.mod.TOOLS]
        for n in ["skill_get", "skill_create", "skill_update", "skill_delete",
                  "profile_get", "profile_create", "profile_update", "profile_delete",
                  "directive_get", "directive_create", "directive_update", "directive_delete"]:
            self.assertIn(n, names, f"{n} missing from TOOLS")
            self.assertIn(n, self.mod.DISPATCH, f"{n} missing from DISPATCH")


class DiscListTests(unittest.TestCase):
    """F12 — disc_list browses available discussions, compact + newest-first,
    shared-only by default."""

    def setUp(self):
        self.mod = _load_module()

    def _fake(self, discs):
        return {"success": True, "data": discs, "error": None}

    def test_registered_in_tools_and_dispatch(self):
        names = [t["name"] for t in self.mod.TOOLS]
        self.assertIn("disc_list", names)
        self.assertIn("disc_list", self.mod.DISPATCH)

    def test_shared_only_by_default_and_newest_first(self):
        discs = [
            {"id": "d1", "title": "Local", "shared_id": None, "message_count": 2,
             "updated_at": "2026-06-29T10:00:00+00:00"},
            {"id": "d2", "title": "Shared A", "shared_id": "s-a", "message_count": 5,
             "updated_at": "2026-06-29T09:00:00+00:00"},
            {"id": "d3", "title": "Shared B", "shared_id": "s-b", "message_count": 1,
             "updated_at": "2026-06-29T11:00:00+00:00"},
        ]
        with mock.patch.object(self.mod, "_http", return_value=self._fake(discs)):
            out = self.mod.call_disc_list({})
        # Only shared discs, newest-first (d3 > d2); local d1 excluded.
        self.assertEqual(out["disc_count"], 2)
        self.assertIn("1 local", out["hint"])
        self.assertEqual([d["disc_id"] for d in out["discussions"]], ["d3", "d2"])
        self.assertEqual(out["discussions"][0]["shared_id"], "s-b")
        self.assertEqual(out["discussions"][0]["message_count"], 1)

    def test_shared_only_false_includes_local(self):
        discs = [
            {"id": "d1", "title": "Local", "shared_id": None, "message_count": 0,
             "updated_at": "2026-06-29T10:00:00+00:00"},
            {"id": "d2", "title": "Shared", "shared_id": "s", "message_count": 0,
             "updated_at": "2026-06-29T09:00:00+00:00"},
        ]
        with mock.patch.object(self.mod, "_http", return_value=self._fake(discs)):
            out = self.mod.call_disc_list({"shared_only": False})
        self.assertEqual(out["disc_count"], 2)

    def test_limit_caps_results(self):
        discs = [
            {"id": f"d{i}", "title": "x", "shared_id": f"s{i}", "message_count": 0,
             "updated_at": f"2026-06-29T{i:02d}:00:00+00:00"}
            for i in range(10)
        ]
        with mock.patch.object(self.mod, "_http", return_value=self._fake(discs)):
            out = self.mod.call_disc_list({"limit": 3})
        self.assertEqual(out["disc_count"], 3)
        self.assertEqual(out["not_shown"], 7)


class HttpAuthHeaderTests(unittest.TestCase):
    """The bridge authenticates with the scoped token Kronn mints per launch
    (`KRONN_BRIDGE_TOKEN`, KT-1006), falling back to an operator token a host
    session exported (`KRONN_AUTH_TOKEN`), and sends nothing without either."""

    def setUp(self):
        # `_http` is the SUBJECT here, so it must be the real one; the transport
        # underneath it is mocked instead. The binding directory stays isolated.
        self.mod = _load_module(isolate_http=False)

    def _ok_response(self):
        cm = mock.MagicMock()
        cm.__enter__.return_value.read.return_value = b'{"success": true, "data": {}}'
        cm.__exit__.return_value = False
        return cm

    def test_http_adds_bearer_when_token_present(self):
        with mock.patch.dict(os.environ,
                             {"KRONN_BACKEND_URL": "http://127.0.0.1:3140", "KRONN_BRIDGE_TOKEN": "sekret"},
                             clear=True), \
             mock.patch("urllib.request.urlopen", return_value=self._ok_response()) as urlopen:
            self.mod._http("GET", "/api/health")
        req = urlopen.call_args.args[0]
        self.assertEqual(req.get_header("Authorization"), "Bearer sekret")

    def test_bridge_token_wins_over_a_host_operator_token(self):
        with mock.patch.dict(os.environ,
                             {"KRONN_BRIDGE_TOKEN": "kbt_launch", "KRONN_AUTH_TOKEN": "operator"},
                             clear=True), \
             mock.patch("urllib.request.urlopen", return_value=self._ok_response()) as urlopen:
            self.mod._http("GET", "/api/health")
        self.assertEqual(urlopen.call_args.args[0].get_header("Authorization"), "Bearer kbt_launch")

    def test_host_session_operator_token_still_works(self):
        with mock.patch.dict(os.environ, {"KRONN_AUTH_TOKEN": "operator"}, clear=True), \
             mock.patch("urllib.request.urlopen", return_value=self._ok_response()) as urlopen:
            self.mod._http("GET", "/api/health")
        self.assertEqual(urlopen.call_args.args[0].get_header("Authorization"), "Bearer operator")

    def test_http_omits_auth_when_no_token(self):
        with mock.patch.dict(os.environ,
                             {"KRONN_BACKEND_URL": "http://127.0.0.1:3140"},
                             clear=True), \
             mock.patch("urllib.request.urlopen", return_value=self._ok_response()) as urlopen:
            self.mod._http("GET", "/api/health")
        req = urlopen.call_args.args[0]
        self.assertIsNone(req.get_header("Authorization"))

    def test_current_disc_meta_adds_bearer_when_token_present(self):
        # Regression (Codex audit 2026-07-12): this read used a bare urlopen —
        # on an auth-enforced instance it 401'd silently and project/agent
        # inheritance fell back to defaults.
        cm = mock.MagicMock()
        cm.__enter__.return_value.read.return_value = b'{"success": true, "data": {"project_id": "p-1"}}'
        cm.__exit__.return_value = False
        with mock.patch.dict(os.environ,
                             {"KRONN_BACKEND_URL": "http://127.0.0.1:3140",
                              "KRONN_BRIDGE_TOKEN": "sekret",
                              "KRONN_DISCUSSION_ID": "d-1"},
                             clear=True), \
             mock.patch("urllib.request.urlopen", return_value=cm) as urlopen:
            meta = self.mod._current_disc_meta()
        req = urlopen.call_args.args[0]
        self.assertEqual(req.get_header("Authorization"), "Bearer sekret")
        self.assertEqual(meta.get("project_id"), "p-1")

    def test_http_text_adds_bearer_when_token_present(self):
        cm = mock.MagicMock()
        cm.__enter__.return_value.read.return_value = b'{"kind":"kronn.workflow"}'
        cm.__exit__.return_value = False
        with mock.patch.dict(os.environ,
                             {"KRONN_BACKEND_URL": "http://127.0.0.1:3140", "KRONN_BRIDGE_TOKEN": "tok2"},
                             clear=True), \
             mock.patch("urllib.request.urlopen", return_value=cm) as urlopen:
            self.mod._http_text("GET", "/api/workflows/x/export")
        req = urlopen.call_args.args[0]
        self.assertEqual(req.get_header("Authorization"), "Bearer tok2")


class ScopeRefusalMessageTests(unittest.TestCase):
    """KT-1320 — a 403 for a resource outside the bridge token's scope says why
    and what to do, because the agent runtime only relays "the tool returned an
    error" otherwise."""

    def setUp(self):
        self.mod = _load_module(isolate_http=False)

    def _refusal(self, status, error):
        body = json.dumps({"success": False, "data": None, "error": error}).encode()
        return urllib.error.HTTPError(
            "http://127.0.0.1:3140/api/x", status, "Forbidden", {}, io.BytesIO(body))

    def test_a_scope_refusal_tells_the_agent_what_to_do(self):
        refusal = self._refusal(403, "a Discussion the request names is outside this bridge token's scope")
        with mock.patch.dict(os.environ, {"KRONN_BACKEND_URL": "http://127.0.0.1:3140"}, clear=True), \
             mock.patch("urllib.request.urlopen", side_effect=refusal):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod._http("GET", "/api/discussions/other")
        msg = str(ctx.exception)
        self.assertIn("HTTP 403", msg)
        self.assertIn("outside this bridge token's scope", msg)
        self.assertIn("Ask the human to attach that discussion", msg)
        self.assertIn("disc_list", msg)

    def test_the_text_variant_says_it_too(self):
        refusal = self._refusal(403, "a Discussion the request names is outside this bridge token's scope")
        with mock.patch.dict(os.environ, {"KRONN_BACKEND_URL": "http://127.0.0.1:3140"}, clear=True), \
             mock.patch("urllib.request.urlopen", side_effect=refusal):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod._http_text("GET", "/api/x")
        self.assertIn("Ask the human to attach that discussion", str(ctx.exception))

    def test_other_errors_are_left_as_they_were(self):
        for status, error in ((404, "not found"), (403, "this route is not available to a Kronn-launched agent's bridge token")):
            with mock.patch.dict(os.environ, {"KRONN_BACKEND_URL": "http://127.0.0.1:3140"}, clear=True), \
                 mock.patch("urllib.request.urlopen", side_effect=self._refusal(status, error)):
                with self.assertRaises(RuntimeError) as ctx:
                    self.mod._http("GET", "/api/x")
            msg = str(ctx.exception)
            self.assertTrue(msg.startswith(f"HTTP {status}: "), msg)
            self.assertNotIn("Ask the human", msg)


class AuditToolsTests(unittest.TestCase):
    """0.8.12 PR A — audit_prepare / audit_launch / audit_status.

    The audit endpoints are SSE-driven; these tests exercise the bridge
    side only (state machine, lifecycle, error surfacing) against fake
    streams — never a real backend, never a 20-min wait.
    """

    def setUp(self):
        self.mod = _load_module()
        self.mod._AUDIT_STREAMS.clear()

    # ── fake SSE plumbing ────────────────────────────────────────────

    class _FakeSse:
        """Iterable of pre-encoded SSE lines + a close() flag. An entry of
        `Exception` in `lines` is RAISED at that point (mid-stream cut)."""

        def __init__(self, lines):
            self._lines = list(lines)
            self.closed = False

        def __iter__(self):
            for item in self._lines:
                if isinstance(item, Exception):
                    raise item
                yield item

        def close(self):
            self.closed = True

    @staticmethod
    def _sse(event, payload):
        import json as _json
        return [
            f"event: {event}\n".encode(),
            f"data: {_json.dumps(payload)}\n".encode(),
            b"\n",
        ]

    def _wait_state(self, project_id, states, timeout=3.0):
        import time as _time
        deadline = _time.time() + timeout
        while _time.time() < deadline:
            entry = self.mod._AUDIT_STREAMS.get(project_id)
            if entry and entry["state"] in states:
                return entry
            _time.sleep(0.01)
        self.fail(f"entry never reached {states}: {self.mod._AUDIT_STREAMS.get(project_id)}")

    # ── audit_prepare ────────────────────────────────────────────────

    def test_terminal_entries_are_purged_after_their_ttl(self):
        # PR C — a long-lived bridge must not accumulate dead entries; the
        # freshest terminal memory survives until the TTL.
        import time as _time
        with self.mod._AUDIT_LOCK:
            self.mod._AUDIT_STREAMS["p-old"] = {
                "state": "done",
                "_ended_monotonic": _time.monotonic() - self.mod._AUDIT_TERMINAL_TTL_SECONDS - 10,
            }
            self.mod._AUDIT_STREAMS["p-fresh"] = {
                "state": "error", "_ended_monotonic": _time.monotonic() - 60,
            }
            self.mod._AUDIT_STREAMS["p-live"] = {"state": "running"}
        self.mod._audit_purge_terminal_entries()
        self.assertNotIn("p-old", self.mod._AUDIT_STREAMS, "expired terminal purged")
        self.assertIn("p-fresh", self.mod._AUDIT_STREAMS, "fresh terminal kept (bridge memory)")
        self.assertIn("p-live", self.mod._AUDIT_STREAMS, "live entry never purged")

    def test_audit_prepare_preserves_the_three_top_level_keys(self):
        info = {"files": [], "todos": [{"t": 1}], "tech_debt_items": []}
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": info}):
            out = self.mod.call_audit_prepare({"project_id": "p1"})
        self.assertEqual(out, info, "AuditInfo must round-trip verbatim")

    def test_audit_prepare_exposes_template_update_and_owning_steps_verbatim(self):
        update = {"available": True, "installed_version": "1.0", "current_version": "1.1",
                  "missing_files": [{"path": "docs/glossary.md", "step": 2}],
                  "renames": [{"from": "docs/old.md", "to": "docs/new.md", "conflict": False}],
                  "unresolved_files": [], "spec_modified": False}
        info = {"files": [], "todos": [], "tech_debt_items": [], "template_update": update}
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": info}):
            out = self.mod.call_audit_prepare({"project_id": "p1"})
        self.assertEqual(out["template_update"], update)
        description = next(t["description"] for t in self.mod.TOOLS if t["name"] == "audit_prepare")
        self.assertIn("audit_install_template", description)
        self.assertIn("owning steps", description)

    def test_audit_surface_uses_the_verify_docs_vocabulary_of_the_ui(self):
        # KT-1218 — one entry point, one name: the MCP descriptions and manuals
        # say « Verify docs » exactly as the English UI labels the entry point,
        # present the full audit as an explicit advanced option, and never
        # bring back the three retired CTA names.
        locale = (Path(__file__).resolve().parent.parent.parent
                  / "frontend" / "src" / "lib" / "i18n" / "locales" / "en.ts").read_text(encoding="utf-8")
        label = re.search(r"'audit\.revalidate\.button':\s*'([^']+)'", locale)
        self.assertIsNotNone(label, "the English UI label of the entry point must exist")
        self.assertEqual(label.group(1), "Verify docs")

        tools = {t["name"]: t for t in self.mod.TOOLS}
        manuals = self.mod.TOOL_MANUALS
        self.assertIn(label.group(1), tools["audit_prepare"]["description"])
        self.assertIn(label.group(1), tools["audit_launch"]["description"])
        self.assertIn(label.group(1), manuals["audit_launch"])
        # check -> smallest fix -> full audit, in that order of escalation.
        manual = manuals["audit_launch"]
        self.assertLess(manual.index("deterministic checks"), manual.index("smallest fix"))
        self.assertLess(manual.index("smallest fix"), manual.index("full audit"))
        self.assertIn("advanced option", manual)
        self.assertIn("advanced", tools["audit_launch"]["inputSchema"]["properties"]["mode"]["description"])

        retired = re.compile(r"revalidate the audit|re-?verify the doc|reverify the doc|revalider l.audit|rev[ée]rifier la doc|mettre [àa] jour \(",
                             re.IGNORECASE)
        for name in ("audit_prepare", "audit_install_template", "audit_launch", "audit_status"):
            self.assertIsNone(retired.search(tools[name]["description"]), name)
            self.assertIsNone(retired.search(manuals.get(name, "")), name)

    # ── audit_status ─────────────────────────────────────────────────

    def test_audit_status_null_live_falls_back_to_db_and_says_so(self):
        # live=null must NEVER read as "finished" — the tool falls back to
        # latest/resumable and states the ambiguity explicitly.
        def fake_http(method, path, body=None, **kwargs):
            if path.endswith("/audit-status"):
                return {"success": True, "data": None}
            if path.endswith("/audit-latest"):
                return {"success": True, "data": {
                    "latest": {"id": "r-1", "status": "Completed"},
                    "latest_completed": {"id": "r-1", "status": "Completed"},
                    "steps_to_redo": [], "lease_orphaned": False}}
            if path.endswith("/audit-resumable"):
                return {"success": True, "data": None}
            raise AssertionError(f"unexpected path {path}")

        with mock.patch.object(self.mod, "_http", side_effect=fake_http):
            out = self.mod.call_audit_status({"project_id": "p1"})
        self.assertIsNone(out["live"])
        self.assertIsNone(out["bridge_stream"], "no local stream ever opened")
        self.assertEqual(out["latest"]["id"], "r-1")
        self.assertIn("never means 'completed'", out["note"])

    def test_audit_status_reports_the_true_latest_run_and_an_orphaned_lease(self):
        # KT-1210 — a Cancelled run after a Completed one is the state, and the
        # DB layer is read even while the tracker has a live entry.
        def fake_http(method, path, body=None, **kwargs):
            if path.endswith("/audit-status"):
                return {"success": True, "data": {"phase": "auditing"}}
            if path.endswith("/audit-latest"):
                return {"success": True, "data": {
                    "latest": {"id": "r-stop", "status": "Cancelled"},
                    "latest_completed": {"id": "r-old", "status": "Completed"},
                    "steps_to_redo": [5, 15], "lease_orphaned": True}}
            if path.endswith("/audit-resumable"):
                return {"success": True, "data": {"id": "r-stop"}}
            raise AssertionError(f"unexpected path {path}")

        with mock.patch.object(self.mod, "_http", side_effect=fake_http):
            out = self.mod.call_audit_status({"project_id": "p1"})
        self.assertEqual(out["live"], {"phase": "auditing"})
        self.assertEqual(out["latest"]["status"], "Cancelled")
        self.assertEqual(out["latest_completed"]["id"], "r-old")
        self.assertEqual(out["resumable"], {"id": "r-stop"})
        self.assertEqual(out["steps_to_redo"], [5, 15])
        self.assertIs(out["lease_orphaned"], True)

    def test_audit_status_never_hands_the_agent_the_recent_actions(self):
        live = {"phase": "auditing", "current_tool": "Read", "current_tool_call_count": 3,
                "recent_activity": {"entries": [{"tool": "Bash", "target": "psql", "at": "x"}]}}
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": live}):
            out = self.mod.call_audit_status({"project_id": "p1"})
        self.assertNotIn("recent_activity", out["live"])
        self.assertEqual(out["live"]["current_tool_call_count"], 3, "the counts stay")

    # ── audit_launch ─────────────────────────────────────────────────

    def test_partial_with_empty_steps_is_refused_before_any_http(self):
        with mock.patch.object(self.mod, "_audit_open_sse",
                               side_effect=AssertionError("must not be called")):
            for bad in ([], None, [0], ["2"]):
                with self.assertRaises(RuntimeError):
                    self.mod.call_audit_launch(
                        {"project_id": "p1", "mode": "partial", "steps": bad})

    def test_full_launch_forwards_fresh_and_retry_steps(self):
        # KT-1210 — the backend's refusal names `fresh: true`; the tool must
        # be able to send it, and to retry chosen steps of a resumed run.
        bodies = []

        def fake_open(path, body):
            bodies.append((path, body))
            return self._FakeSse(self._sse("start", {"total_steps": 16}))

        with mock.patch.object(self.mod, "_audit_open_sse", side_effect=fake_open):
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "full", "agent": "Codex", "fresh": True})
            with self.mod._AUDIT_LOCK:
                self.mod._AUDIT_STREAMS.pop("p1", None)
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "full", "agent": "Codex",
                 "resume_run_id": "r-1", "retry_steps": [5]})
        self.assertEqual(bodies[0], ("/api/projects/p1/full-audit",
                                     {"agent": "Codex", "fresh": True}))
        self.assertEqual(bodies[1][1], {"agent": "Codex", "resume_run_id": "r-1",
                                        "retry_steps": [5]})

    def test_fresh_and_retry_steps_misuse_is_refused_before_any_http(self):
        bad_args = (
            {"mode": "full", "retry_steps": [2]},
            {"mode": "full", "resume_run_id": "r-1", "retry_steps": []},
            {"mode": "full", "resume_run_id": "r-1", "retry_steps": [0]},
            {"mode": "full", "resume_run_id": "r-1", "retry_steps": [True]},
            {"mode": "full", "fresh": "yes"},
            {"mode": "full", "fresh": True, "resume_run_id": "r-1"},
            {"mode": "partial", "steps": [1], "fresh": True},
            {"mode": "partial", "steps": [1], "resume_run_id": "r-1", "retry_steps": [1]},
        )
        with mock.patch.object(self.mod, "_audit_open_sse",
                               side_effect=AssertionError("must not be called")):
            for extra in bad_args:
                with self.subTest(extra=extra), self.assertRaises(RuntimeError):
                    self.mod.call_audit_launch({"project_id": "p1", **extra})
        self.assertNotIn("p1", self.mod._AUDIT_STREAMS, "no phantom entry left")

    def test_blank_agent_falls_back_to_the_session_agent_type(self):
        # Copilot round 5: a whitespace `agent` must behave like an absent
        # one — the body sent to the backend carries the session's type.
        captured = {}

        def fake_open(path, body):
            captured["body"] = body
            return self._FakeSse(self._sse("start", {"total_steps": 10}))

        with mock.patch.object(self.mod, "_audit_open_sse", side_effect=fake_open), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"):
            self.mod.call_audit_launch({"project_id": "p1", "mode": "full", "agent": "   "})
        self.assertEqual(captured["body"]["agent"], "ClaudeCode")

    def test_launch_returns_fast_on_the_start_event(self):
        import time as _time
        stream = self._FakeSse(self._sse("start", {"total_steps": 10,
                                                   "started_at": "2026-07-14T13:30:00Z"}))
        t0 = _time.time()
        with mock.patch.object(self.mod, "_audit_open_sse", return_value=stream):
            out = self.mod.call_audit_launch({"project_id": "p1", "mode": "full"})
        self.assertLess(_time.time() - t0, 4.0, "launch must not block on the audit")
        self.assertTrue(out["launched"])
        self.assertEqual(out["total_steps"], 10)
        self.assertIn("runs detached", out["lifecycle_warning"])
        self.assertIn("backend restart", out["lifecycle_warning"])

    def test_accepted_event_confirms_launch_before_start(self):
        # Codex #7 — `start` only fires after Phase 1 (template install /
        # migration), which on a fresh project can outlast the 5s start-wait.
        # The `accepted` event emitted BEFORE Phase 1 must confirm the launch
        # on its own, so a slow install no longer trips the launch timeout and
        # interrupts a healthy audit. total_steps is still absent here (that
        # rides on the later `start`).
        import time as _time
        stream = self._FakeSse(self._sse("accepted",
                                         {"audit_run_id": "run-acc", "kind": "Full"}))
        t0 = _time.time()
        with mock.patch.object(self.mod, "_audit_open_sse", return_value=stream):
            out = self.mod.call_audit_launch({"project_id": "p1", "mode": "full"})
        self.assertLess(_time.time() - t0, 4.0, "accepted must confirm without waiting on start")
        self.assertTrue(out["launched"])
        self.assertIsNone(out["total_steps"], "total_steps rides on the later start event")

    def test_backend_early_error_surfaces_as_a_distinct_mcp_error(self):
        # The "already running" refusal arrives as an SSE error event — it
        # must raise, never return a hollow `launched`.
        stream = self._FakeSse(self._sse("error", {
            "error": "Audit already running for this project"}))
        with mock.patch.object(self.mod, "_audit_open_sse", return_value=stream):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_audit_launch({"project_id": "p1", "mode": "full"})
        self.assertIn("already running", str(ctx.exception))

    def test_a_launch_without_briefing_returns_the_cards_to_post(self):
        # KT-1192 — the refusal is typed and carries the ready-to-post cards.
        cards = [{"version": 1, "key": "briefing-purpose", "question": "Q",
                  "options": [{"id": "not_provided", "label": "N"}],
                  "task_ref": "audit-briefing:p1:d1"}]
        stream = self._FakeSse(self._sse("error", {
            "error": "This project has no briefing.",
            "error_code": "briefing_required",
            "discussion_id": "d1",
            "briefing_cards": cards}))
        with mock.patch.object(self.mod, "_audit_open_sse", return_value=stream):
            out = self.mod.call_audit_launch({"project_id": "p1", "mode": "full"})
        self.assertFalse(out["launched"])
        self.assertEqual(out["error_code"], "briefing_required")
        self.assertEqual(out["discussion_id"], "d1")
        self.assertEqual(out["briefing_cards"], cards)

    def test_audit_prepare_reports_a_missing_briefing_with_its_cards(self):
        def fake_http(method, path, body=None, **kwargs):
            if path.endswith("/audit-info"):
                return {"success": True, "data": {"files": [], "todos": [], "tech_debt_items": []}}
            if path.endswith("/briefing-status"):
                return {"success": True, "data": {
                    "present": False, "docs_dir": ".ai", "error_code": "briefing_required",
                    "discussion_id": "d1", "briefing_cards": [{"key": "briefing-purpose"}]}}
            return {"success": True, "data": {"audit_status": "NoTemplate", "path": "/x"}}

        with mock.patch.object(self.mod, "_http", side_effect=fake_http):
            out = self.mod.call_audit_prepare({"project_id": "p1"})
        self.assertFalse(out["briefing"]["present"])
        self.assertEqual(out["briefing"]["briefing_cards"], [{"key": "briefing-purpose"}])
        self.assertIn("briefing_required", out["briefing_hint"])

    def test_second_local_launch_is_refused_while_one_runs(self):
        with self.mod._AUDIT_LOCK:
            self.mod._AUDIT_STREAMS["p1"] = {"project_id": "p1", "state": "running"}
        with mock.patch.object(self.mod, "_audit_open_sse",
                               side_effect=AssertionError("must not be called")):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_audit_launch({"project_id": "p1", "mode": "full"})
        self.assertIn("already", str(ctx.exception))

    def test_reader_captures_discussion_and_run_id_from_done(self):
        lines = (self._sse("start", {"total_steps": 10})
                 + self._sse("done", {"status": "complete",
                                      "discussion_id": "d-val",
                                      "audit_run_id": "run-42"}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            self.mod.call_audit_launch({"project_id": "p1", "mode": "full"})
        entry = self._wait_state("p1", {"done"})
        self.assertEqual(entry["discussion_id"], "d-val")
        self.assertEqual(entry["audit_run_id"], "run-42")

    def test_partial_success_done_carries_discussion_and_run_id(self):
        # A5 v3 contract change: a FULLY-successful partial creates a scoped
        # validation discussion — the done event carries both ids and the
        # bridge must expose them like it does for full.
        lines = (self._sse("start", {"total_steps": 2, "requested_steps": [3, 8]})
                 + self._sse("warning", {"message": "Baseline write failed: disk full"})
                 + self._sse("done", {"status": "complete",
                                      "succeeded_steps": [3, 8],
                                      "unchanged_steps": [], "failed_steps": [],
                                      "discussion_id": "d-partial-val",
                                      "audit_run_id": "run-partial-7"}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            out = self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "partial", "steps": [3, 8]})
        self.assertIn("runs detached", out["lifecycle_warning"])
        self.assertIn("backend restart", out["lifecycle_warning"])
        entry = self._wait_state("p1", {"done"})
        self.assertEqual(entry["discussion_id"], "d-partial-val")
        self.assertEqual(entry["audit_run_id"], "run-partial-7")
        # The warning is non-terminal: captured, and the state is still done.
        self.assertIn("Baseline write failed", entry["last_warning"])

    def test_partial_no_change_done_carries_partition_and_status(self):
        # Matrix v2: an all-unchanged refresh ends `no_change` with the
        # exact requested partition — the bridge captures all of it.
        lines = (self._sse("start", {"total_steps": 2, "requested_steps": [3, 8]})
                 + self._sse("step_unchanged", {"step": 3, "file": "docs/repo-map.md"})
                 + self._sse("done", {"status": "no_change",
                                      "succeeded_steps": [],
                                      "unchanged_steps": [3, 8],
                                      "failed_steps": [],
                                      "audit_run_id": "run-nc"}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "partial", "steps": [3, 8]})
        entry = self._wait_state("p1", {"done"})
        self.assertEqual(entry["done_status"], "no_change")
        self.assertEqual(entry["requested_steps"], [3, 8])
        self.assertEqual(entry["unchanged_steps"], [3, 8])
        self.assertEqual(entry["succeeded_steps"], [])
        self.assertEqual(entry["failed_steps"], [])
        self.assertIsNone(entry["discussion_id"])

    def test_partial_bool_forged_step_lists_are_refused(self):
        # Red-team (Codex msg 162): True == 1 in Python — a bool-forged
        # partition must not pass a validator the frontend would refuse.
        lines = (self._sse("start", {"total_steps": 1, "requested_steps": [1]})
                 + self._sse("done", {"status": "complete",
                                      "succeeded_steps": [True],
                                      "unchanged_steps": [], "failed_steps": [],
                                      "discussion_id": "d-x",
                                      "audit_run_id": "run-x"}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "partial", "steps": [1]})
        entry = self._wait_state("p1", {"protocol_error"})
        self.assertIn("not a step list", entry["error"])

    def test_partial_non_string_discussion_id_is_refused(self):
        lines = (self._sse("start", {"total_steps": 1, "requested_steps": [1]})
                 + self._sse("done", {"status": "complete",
                                      "succeeded_steps": [1],
                                      "unchanged_steps": [], "failed_steps": [],
                                      "discussion_id": 123,
                                      "audit_run_id": "run-x"}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "partial", "steps": [1]})
        entry = self._wait_state("p1", {"protocol_error"})
        self.assertIn("validation discussion", entry["error"])

    def test_protocol_error_is_terminal_for_the_ttl_purge(self):
        import time as _time
        with self.mod._AUDIT_LOCK:
            self.mod._AUDIT_STREAMS["p-proto"] = {
                "project_id": "p-proto", "state": "protocol_error",
                "_ended_monotonic": _time.monotonic() - self.mod._AUDIT_TERMINAL_TTL_SECONDS - 10,
            }
        self.mod._audit_purge_terminal_entries()
        self.assertNotIn("p-proto", self.mod._AUDIT_STREAMS,
                         "protocol_error must be purgeable like every terminal state")

    def test_partial_malformed_done_is_a_protocol_error_never_done(self):
        # Mirror of the frontend refusals (api.streaming.test.ts): a done
        # the UI would reject as malformed must never read as a bridge
        # terminal `done` — a `complete` without its validation discussion
        # here (same matrix, same fixtures family).
        lines = (self._sse("start", {"total_steps": 1, "requested_steps": [3]})
                 + self._sse("done", {"status": "complete",
                                      "succeeded_steps": [3],
                                      "unchanged_steps": [], "failed_steps": [],
                                      "audit_run_id": "run-x"}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "partial", "steps": [3]})
        entry = self._wait_state("p1", {"protocol_error"})
        self.assertIn("malformed done event", entry["error"])
        self.assertIn("validation discussion", entry["error"])
        self.assertNotEqual(entry["state"], "done")

    def test_partial_done_without_run_id_is_refused(self):
        lines = (self._sse("start", {"total_steps": 1, "requested_steps": [3]})
                 + self._sse("done", {"status": "no_change",
                                      "succeeded_steps": [],
                                      "unchanged_steps": [3], "failed_steps": []}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "partial", "steps": [3]})
        entry = self._wait_state("p1", {"protocol_error"})
        self.assertIn("missing audit_run_id", entry["error"])

    def test_last_step_event_carries_file_and_outcome(self):
        # Matrix v2: step_done carries an explicit outcome and a file — the
        # bridge must surface both, or audit_status cannot explain WHICH
        # section closed HOW without re-reading the stream.
        lines = (self._sse("start", {"total_steps": 1, "requested_steps": [3]})
                 + self._sse("step_done", {"step": 3, "label": "Repo map",
                                           "file": "docs/repo-map.md",
                                           "outcome": "unchanged"})
                 + self._sse("done", {"status": "no_change",
                                      "succeeded_steps": [],
                                      "unchanged_steps": [3],
                                      "failed_steps": [],
                                      "audit_run_id": "run-nc2"}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "partial", "steps": [3]})
        entry = self._wait_state("p1", {"done"})
        evt = entry["last_step_event"]
        self.assertEqual(evt["event"], "step_done")
        self.assertEqual(evt["file"], "docs/repo-map.md")
        self.assertEqual(evt["outcome"], "unchanged")

    def test_partial_done_without_discussion_id_is_an_explicit_null(self):
        # An INTERRUPTED partial creates no discussion — the field is an
        # explicit null, never absent, and done_status reflects the truth.
        lines = (self._sse("start", {"total_steps": 3, "requested_steps": [1, 2, 3]})
                 + self._sse("done", {"status": "interrupted",
                                      "succeeded_steps": [1], "unchanged_steps": [2],
                                      "failed_steps": [3], "audit_run_id": "run-int"}))
        with mock.patch.object(self.mod, "_audit_open_sse",
                               return_value=self._FakeSse(lines)):
            self.mod.call_audit_launch(
                {"project_id": "p1", "mode": "partial", "steps": [1, 2, 3]})
        entry = self._wait_state("p1", {"done"})
        self.assertIn("discussion_id", entry)
        self.assertIsNone(entry["discussion_id"])
        self.assertEqual(entry["done_status"], "interrupted")

    def test_mid_stream_cut_leaves_an_observable_state_no_silent_death(self):
        lines = self._sse("start", {"total_steps": 10}) + [ConnectionError("cut")]
        stream = self._FakeSse(lines)
        with mock.patch.object(self.mod, "_audit_open_sse", return_value=stream):
            out = self.mod.call_audit_launch({"project_id": "p1", "mode": "full"})
        self.assertTrue(out["launched"])
        entry = self._wait_state("p1", {"stream_error"})
        self.assertIn("cut", entry["error"])
        # The error state is set in the except block, the close happens in
        # the finally right after — poll briefly instead of racing it.
        import time as _time
        deadline = _time.time() + 3
        while not stream.closed and _time.time() < deadline:
            _time.sleep(0.01)
        self.assertTrue(stream.closed, "the finally must close the response")
        # And audit_status keeps the three layers separate.
        def fake_http(method, path, body=None, **kwargs):
            if path.endswith("/audit-status"):
                return {"success": True, "data": None}
            return {"success": True, "data": None}
        with mock.patch.object(self.mod, "_http", side_effect=fake_http):
            status = self.mod.call_audit_status({"project_id": "p1"})
        self.assertEqual(status["bridge_stream"]["state"], "stream_error")
        self.assertIsNone(status["live"])

    def test_no_start_event_is_a_launch_error_not_an_ambiguous_launched(self):
        # A stream that ends with no event at all: the launcher must raise
        # (Codex round: no hollow `launched`) — EOF seals the entry, so the
        # wait returns quickly via the reader's finally.
        stream = self._FakeSse([])
        with mock.patch.object(self.mod, "_audit_open_sse", return_value=stream):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_audit_launch({"project_id": "p1", "mode": "full"})
        self.assertTrue(
            "launch NOT confirmed" in str(ctx.exception)
            or "stream" in str(ctx.exception),
            f"got: {ctx.exception}",
        )


class ToolRefreshTests(unittest.TestCase):
    def setUp(self):
        self.bridge = _load_module()
        self.bridge._CURRENT_DISC_ID = None
        self.bridge._room_peek_for_tool_result = lambda name: None
        self.bridge._stale_notice = lambda *a, **k: None
        self.bridge.DISPATCH["bridge_info"] = lambda args: {"saved": True}
        self.visible = [{"name": "bridge_info", "inputSchema": {"type": "object"}}]
        self.bridge._visible_tools = lambda: list(self.visible)
        self.list_tools()

    def list_tools(self):
        return self.bridge._handle({"method": "tools/list", "id": 2})["result"]["tools"]

    def call(self):
        blocks = self.bridge._handle({
            "method": "tools/call", "id": 3,
            "params": {"name": "bridge_info", "arguments": {}},
        })["result"]["content"]
        self.assertEqual(json.loads(blocks[0]["text"]), {"saved": True})
        return [json.loads(b["text"])["tool_refresh"] for b in blocks[1:]]

    def test_one_notice_per_ignored_version_and_no_warning_after_read(self):
        self.visible.append({"name": "review_request"})
        self.bridge._announce_tool_catalogue()
        self.assertEqual(self.call(), [])
        warning, = self.call()
        self.assertEqual(warning["missing_tools"], ["review_request"])
        self.assertEqual(self.call(), [])
        self.visible.append({"name": "agent_handover"})
        self.bridge._announce_tool_catalogue()
        self.assertEqual(self.call(), [])
        next_warning, = self.call()
        self.assertEqual(next_warning["missing_tools"], ["agent_handover", "review_request"])
        self.assertNotEqual(warning["announced_version"], next_warning["announced_version"])
        self.assertEqual(self.list_tools(), self.visible)
        self.assertEqual(self.call(), [])

    def test_no_guess_without_a_read_and_no_change_for_reordering(self):
        empty = _load_module()
        empty._announce_tool_catalogue()
        self.assertIsNone(empty._tool_refresh_notice())
        self.assertIsNone(empty._tool_refresh_notice())
        self.visible.append({"name": "offer"})
        self.list_tools()
        self.visible.reverse()
        self.bridge._announce_tool_catalogue()
        self.assertEqual(self.call() + self.call(), [])

    def test_schema_change_and_removal_are_distinct_from_missing_tools(self):
        self.visible.append({"name": "removed"})
        self.list_tools()
        self.visible.pop()
        self.visible[0]["inputSchema"]["required"] = ["task"]
        self.bridge._announce_tool_catalogue()
        self.assertEqual(self.call(), [])
        warning, = self.call()
        self.assertEqual(warning["missing_tools"], [])
        self.assertEqual(warning["changed_tools"], ["bridge_info"])
        self.assertEqual(warning["removed_tools"], ["removed"])

    def test_refresh_during_grace_suppresses_notice(self):
        self.visible.append({"name": "offer"})
        self.bridge._announce_tool_catalogue()
        self.assertEqual(self.call(), [])
        self.list_tools()
        self.assertEqual(self.call() + self.call(), [])

    def test_only_the_proved_session_reports_and_clears_the_badge(self):
        m = self.bridge
        m._CURRENT_DISC_ID = "room"
        m._read_binding = lambda: {"disc_id": "room", "resume_token": "private"}
        reports = []

        def http(method, path, body=None, timeout=None):
            self.assertEqual((method, path), ("POST", "/api/discussions/room/cli-tools"))
            self.assertEqual(body["resume_token"], "private")
            reports.append(body["stale_tools"])
            return {"success": True, "data": {"self_alias": "tester-cli-2"}}

        m._http = http
        self.visible.append({"name": "offer"})
        m._announce_tool_catalogue()
        self.assertEqual(self.call(), [])
        warning, = self.call()
        self.assertNotIn("private", json.dumps(warning))
        self.assertEqual(warning["agent"], "tester-cli-2")
        self.list_tools()
        self.assertEqual(reports, [["offer"], []])

    def test_reload_keeps_the_last_read_and_does_not_repeat_the_notice(self):
        m = self.bridge
        catalogue = m._TOOL_READ
        self.visible.append({"name": "offer"})
        m._announce_tool_catalogue()
        self.assertEqual(self.call(), [])
        warning, = self.call()
        with mock.patch.dict(os.environ), mock.patch.object(m.os, "execv"):
            self.assertEqual(m._schedule_bridge_reload()["status"], "scheduled")
            try:
                self.assertTrue(m._perform_scheduled_bridge_reload())
                m._TOOL_READ = m._TOOL_NOTIFIED = None
                m._restore_reload_handoff()
                self.assertEqual(m._TOOL_READ, catalogue)
                self.assertEqual(m._TOOL_NOTIFIED, warning["announced_version"])
                m._announce_tool_catalogue()
                self.assertEqual(self.call() + self.call(), [])
            finally:
                m._close_inherited_reload_artifact()

    def test_diagnostic_failure_keeps_the_original_receipt(self):
        with mock.patch.object(self.bridge, "_tool_refresh_notice", side_effect=RuntimeError):
            self.assertEqual(self.call(), [])

    def test_scoped_workflow_never_publishes_its_catalogue(self):
        m = self.bridge
        m._CURRENT_DISC_ID = "room"
        with mock.patch.object(m, "_declared_step_tools", return_value={"bridge_info"}), \
                mock.patch.object(m, "_read_binding") as binding:
            self.assertIsNone(m._cli_tools("room", ["offer"]))
            binding.assert_not_called()

    def test_launch_proof_is_local_and_never_changes_a_media_idempotency_key(self):
        m = self.bridge
        m._CURRENT_DISC_ID = "room"
        m._read_binding = lambda: {"disc_id": "room", "resume_token": "held"}
        sent = []
        def http(method, path, body=None, timeout=None):
            sent.append((path, body))
            return {"success": True, "data": {"job_id": "job"}}
        m._http = http
        media = {"modality": "image", "prompt": "fixture"}
        m.call_workflow_trigger({"workflow_id": "w"})
        m.call_agent_run({"target": "http:local", "prompt": "fixture"})
        with mock.patch.object(m, "_add_project_fallback"):
            m.call_qp_run({"qp_id": "qp"})
            m.call_qp_batch_run({"qp_id": "qp", "items": [{"title":"first"}]})
        m.call_media_generate(media)
        self.assertEqual([body.get("session_credential") for _, body in sent], ["held"] * 5)
        m._read_binding = lambda: {"disc_id": "peer", "resume_token": "other"}
        m.call_media_generate(media)
        self.assertEqual(sent[-2][1]["idempotency_key"], sent[-1][1]["idempotency_key"])
        self.assertNotIn("session_credential", sent[-1][1])
        m._read_binding = lambda: {"disc_id": "room", "resume_token": "held"}
        m.call_agent_run({"run_id": "existing"})
        self.assertNotIn("session_credential", sent[-1][1])
        with mock.patch.object(m, "_spawned_task_worker_mode", return_value=True):
            body = {"session_credential": "untrusted"}
            m._attribute_launch(body)
            self.assertEqual(body, {})

    def test_recovery_is_a_peek_and_never_uses_another_session(self):
        m = self.bridge
        m._CURRENT_DISC_ID = None
        m._durable_session_id = lambda: "stable"
        m._agent_type_for_session = lambda: "Codex"
        m._read_binding = lambda: {"disc_id": "room", "resume_token": "private"}
        m._set_read_cursor("room", 9)

        def resume():
            m._CURRENT_DISC_ID = "room"
            return "room"

        m._attempt_resume = resume
        def http(method, path, body=None, timeout=None):
            if path.startswith("/api/disc/find_by_session?"):
                return {"success": True, "data": {"disc_id": "room"}}
            self.assertEqual(body, {"resume_token": "private"})
            return {"success": True, "data": {
                "self_alias": "tester-cli-2", "session_pk": 42, "active_tasks": [{"reference": "KT-42"}],
                "active_executions": [{"execution_id": "running"}],
                "active_jobs": [{"kind": "workflow", "id": "run"}],
                "pull_requests": [{"task": "KT-42", "checked_at": "yesterday"}],
                "more_work": ["active_jobs"], "internal_only": "private",
            }}

        m._http = http
        with mock.patch.object(m, "_wait_once", return_value={"messages": [{"sort_order": 10}]}) as wait:
            found = m.call_disc_find_by_session({})
            self.assertEqual(found["self_alias"], "tester-cli-2")
            self.assertEqual(found["active_tasks"][0]["reference"], "KT-42")
            self.assertEqual(found["active_executions"][0]["execution_id"], "running")
            self.assertEqual(found["active_jobs"][0]["id"], "run")
            self.assertEqual(found["pull_requests"][0]["checked_at"], "yesterday")
            self.assertEqual(found["more_work"], ["active_jobs"])
            self.assertEqual(found["unread_messages"], [{"sort_order": 10}])
            self.assertTrue(wait.call_args.args[0]["_ride_along"])
            self.assertEqual(m._read_cursor("room"), 9)
            self.assertNotIn("private", json.dumps(found))
            other = m.call_disc_find_by_session({"source_session_id": "peer"})
            self.assertEqual(other, {"disc_id": "room"})
            self.assertEqual(wait.call_count, 1)


class AuditBridgeHardeningTests(unittest.TestCase):
    """0.9.0 dogfooding fixes: bridge_info staleness, briefing signal,
    install-template passthrough, resume_run_id validation placement."""

    def setUp(self):
        self.mod = _load_module()

    def test_bridge_info_fresh_bridge_is_not_stale(self):
        out = self.mod.call_bridge_info({})
        self.assertFalse(out["stale"], "a just-loaded bridge must not read stale")
        self.assertTrue(out["script_path"].endswith("disc-introspection-mcp.py"))

    def test_bridge_info_detects_different_script_on_disk(self):
        self.mod._BRIDGE_SCRIPT_MTIME_AT_LOAD = 1.0
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        out = self.mod.call_bridge_info({})
        self.assertTrue(out["stale"])
        self.assertIn("reconnect", out["hint"])

    def test_bridge_info_uses_hash_as_authority_when_mtime_only_changes(self):
        self.mod._BRIDGE_SCRIPT_MTIME_AT_LOAD = 1.0
        out = self.mod.call_bridge_info({})
        self.assertFalse(out["stale"])

    def test_bridge_info_fails_closed_when_script_cannot_be_verified(self):
        with mock.patch.object(
            self.mod, "_bridge_script_snapshot", return_value=(0.0, None)
        ):
            out = self.mod.call_bridge_info({})
            self.assertTrue(out["stale"])
            with self.assertRaises(RuntimeError):
                self.mod._require_fresh_bridge("task_exec_launch")

    def test_stale_mutation_returns_typed_error_and_schedules_one_reload(self):
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        with mock.patch.object(self.mod, "_spawned_task_worker_mode", return_value=False), \
             mock.patch.object(self.mod, "_http") as http:
            response = self.mod._handle({
                "jsonrpc": "2.0",
                "id": 17,
                "method": "tools/call",
                "params": {"name": "task_exec_cancel", "arguments": {
                    "task_execution_id": "e", "reason": "stop"}},
            })
        http.assert_not_called()
        self.assertTrue(response["result"]["isError"])
        payload = json.loads(response["result"]["content"][0]["text"])
        self.assertEqual(payload["error_code"], "bridge_stale")
        self.assertFalse(payload["mutation_applied"])
        self.assertEqual(payload["reload"]["status"], "scheduled")
        self.assertEqual(payload["retry"]["max_attempts"], 1)
        self.assertTrue(payload["retry"]["same_idempotency_key_required"])
        self.assertEqual(
            self.mod._schedule_bridge_reload()["status"],
            "scheduled",
            "one loaded process must never schedule an unbounded reload loop",
        )

    def test_reload_reexec_preserves_stdio_process_contract(self):
        self.assertEqual(self.mod._schedule_bridge_reload()["status"], "scheduled")
        artifact_fd = self.mod._BRIDGE_ARTIFACT_FD
        with mock.patch.object(self.mod.os, "execv") as execv:
            try:
                self.assertTrue(self.mod._perform_scheduled_bridge_reload())
            finally:
                for key in (
                    self.mod._BRIDGE_RELOAD_READY_ENV,
                    self.mod._BRIDGE_RELOAD_HANDOFF_ENV,
                    self.mod._BRIDGE_RELOAD_HANDOFF_FD_ENV,
                    self.mod._BRIDGE_RELOAD_HANDOFF_NONCE_ENV,
                    self.mod._BRIDGE_SOURCE_ENV,
                    self.mod._BRIDGE_ARTIFACT_FD_ENV,
                    self.mod._BRIDGE_ARTIFACT_SHA_ENV,
                ):
                    self.mod.os.environ.pop(key, None)
                if self.mod._BRIDGE_ARTIFACT_FD is not None:
                    os.close(self.mod._BRIDGE_ARTIFACT_FD)
                    self.mod._BRIDGE_ARTIFACT_FD = None
        artifact = execv.call_args.args[1][1]
        self.assertEqual(artifact, f"/dev/fd/{artifact_fd}")
        execv.assert_called_once_with(self.mod.sys.executable, [self.mod.sys.executable, artifact])

    def test_reload_failure_is_bounded_and_reports_manual_action(self):
        self.assertEqual(self.mod._schedule_bridge_reload()["status"], "scheduled")
        with mock.patch.object(
            self.mod.os, "execv", side_effect=OSError("exec unavailable")
        ):
            self.assertFalse(self.mod._perform_scheduled_bridge_reload())
        response = self.mod._bridge_stale_result(
            18, "task_exec_launch", "stale contract"
        )
        payload = json.loads(response["result"]["content"][0]["text"])
        self.assertEqual(payload["reload"]["status"], "failed")
        self.assertFalse(payload["retry"]["allowed"])
        self.assertIn("manually once", payload["action"])

    def test_packaged_bridge_requires_reconnect_without_executing_source(self):
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        with mock.patch.object(self.mod.sys, "frozen", True, create=True), \
                mock.patch.object(self.mod.subprocess, "run") as run:
            response = self.mod._bridge_stale_result(18, "task_exec_launch", "stale")
            payload = json.loads(response["result"]["content"][0]["text"])
            self.assertEqual(payload["reload"]["status"], "failed")
            self.assertFalse(payload["retry"]["allowed"])
            self.assertIn("Restart the MCP connection", payload["reload"]["error"])
            run.assert_not_called()

    def test_windows_bridge_requires_reconnect_without_unix_fd_reload(self):
        with mock.patch.object(self.mod.os, "name", "nt"), \
                mock.patch.object(self.mod.tempfile, "mkstemp") as create:
            self.assertEqual(self.mod._schedule_bridge_reload()["status"], "failed")
            create.assert_not_called()

    def test_reload_is_not_deferred_by_a_detached_partial_audit(self):
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        self.mod._AUDIT_STREAMS["project-1"] = {"state": "running", "mode": "partial"}
        self.assertEqual(
            self.mod._schedule_bridge_reload()["status"],
            "scheduled",
            "a running partial audit must not block the bridge reload",
        )

    def test_reload_is_not_deferred_by_a_detached_full_audit(self):
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        self.mod._AUDIT_STREAMS["project-1"] = {"state": "running", "mode": "full"}
        self.assertEqual(
            self.mod._schedule_bridge_reload()["status"],
            "scheduled",
            "a running full audit must not block the bridge reload",
        )

    def test_reload_handoff_restores_client_identity_without_initialize(self):
        reloaded = _load_module()
        nonce = "a" * 64
        handoff_fd, handoff_path = tempfile.mkstemp(prefix="kronn-mcp-reload-", suffix=".json")
        with os.fdopen(os.dup(handoff_fd), "w", encoding="utf-8") as handoff:
            json.dump({
                "version": 3,  # the previous bridge supplied no tool catalogue
                "nonce": nonce,
                "client_info": {"name": "codex-cli", "version": "9.1"},
                "requests": [{"jsonrpc": "2.0", "id": 8, "method": "ping"}],
                "cancelled_request_ids": [],
                "pending_hex": b'{"jsonrpc"'.hex(),
                "stdin_eof": False,
            }, handoff)
        os.unlink(handoff_path)
        os.set_inheritable(handoff_fd, True)
        try:
            with mock.patch.dict(
                reloaded.os.environ,
                {reloaded._BRIDGE_RELOAD_HANDOFF_FD_ENV: str(handoff_fd),
                 reloaded._BRIDGE_RELOAD_HANDOFF_NONCE_ENV: nonce},
            ):
                queued = reloaded._restore_reload_handoff()
        finally:
            with contextlib.suppress(OSError):
                os.close(handoff_fd)
        self.assertEqual(reloaded._agent_type_for_session(), "Codex")
        self.assertEqual(reloaded._CLIENT_INFO["version"], "9.1")
        self.assertEqual(queued[0]["id"], 8)
        self.assertEqual(bytes(reloaded._STDIN_PENDING), b'{"jsonrpc"')

    def test_reload_handoff_rejects_unsafe_files_and_payloads(self):
        def restore(payload, mode=0o600, *, linked=False):
            reloaded = _load_module()
            fd, path = tempfile.mkstemp(prefix="kronn-mcp-reload-")
            with os.fdopen(os.dup(fd), "wb") as handoff:
                handoff.write(payload)
            os.chmod(path, mode)
            if not linked:
                os.unlink(path)
            with mock.patch.dict(
                reloaded.os.environ, {
                    reloaded._BRIDGE_RELOAD_HANDOFF_FD_ENV: str(fd),
                    reloaded._BRIDGE_RELOAD_HANDOFF_NONCE_ENV: "b" * 64,
                }
            ):
                try:
                    with self.assertRaises((RuntimeError, json.JSONDecodeError)):
                        reloaded._restore_reload_handoff()
                finally:
                    with contextlib.suppress(FileNotFoundError):
                        os.unlink(path)
                    with contextlib.suppress(OSError):
                        os.close(fd)

        # The old pathname transport is rejected, and an inherited descriptor
        # must be an unlinked private inode with bounded valid contents.
        reloaded = _load_module()
        with mock.patch.dict(reloaded.os.environ, {
            reloaded._BRIDGE_RELOAD_HANDOFF_ENV: "/tmp/kronn-mcp-reload-forged",
        }):
            with self.assertRaisesRegex(RuntimeError, "path transport"):
                reloaded._restore_reload_handoff()
        restore(b"{}", linked=True)
        restore(b"{}", mode=0o644)
        restore(b"x" * (1024 * 1024 + 1))

    def test_preflighted_artifact_is_unlinked_before_exec(self):
        created = []
        real_mkstemp = self.mod.tempfile.mkstemp
        real_unlink = os.unlink

        def record_artifact(*args, **kwargs):
            created_file = real_mkstemp(*args, **kwargs)
            if kwargs.get("prefix") == "kronn-mcp-artifact-":
                created.append(created_file[1])
            return created_file

        def replace_unlinked_artifact(path):
            real_unlink(path)
            if path in created:
                # An attacker may recreate the old pathname immediately, but
                # preflight must keep using the already-unlinked descriptor.
                with open(path, "wb") as replacement:
                    replacement.write(b"not the preflighted bridge")

        with mock.patch.object(self.mod.tempfile, "mkstemp", side_effect=record_artifact), \
                mock.patch.object(self.mod.os, "unlink", side_effect=replace_unlinked_artifact):
            state = self.mod._schedule_bridge_reload()
        self.assertEqual(state["status"], "scheduled")
        self.assertEqual(len(created), 1)
        artifact_fd = self.mod._BRIDGE_ARTIFACT_FD
        self.assertEqual(os.fstat(artifact_fd).st_nlink, 0)
        self.assertTrue(os.path.exists(created[0]), "the adversarial replacement was created")
        try:
            with mock.patch.object(self.mod.os, "execv") as execv:
                self.assertTrue(self.mod._perform_scheduled_bridge_reload())
            execv.assert_called_once_with(
                self.mod.sys.executable,
                [self.mod.sys.executable, f"/dev/fd/{artifact_fd}"],
            )
        finally:
            real_unlink(created[0])
            for key in (self.mod._BRIDGE_RELOAD_HANDOFF_ENV,
                        self.mod._BRIDGE_RELOAD_HANDOFF_FD_ENV,
                        self.mod._BRIDGE_RELOAD_HANDOFF_NONCE_ENV,
                        self.mod._BRIDGE_RELOAD_READY_ENV,
                        self.mod._BRIDGE_SOURCE_ENV,
                        self.mod._BRIDGE_ARTIFACT_FD_ENV,
                        self.mod._BRIDGE_ARTIFACT_SHA_ENV):
                self.mod.os.environ.pop(key, None)
            if self.mod._BRIDGE_ARTIFACT_FD is not None:
                os.close(self.mod._BRIDGE_ARTIFACT_FD)
                self.mod._BRIDGE_ARTIFACT_FD = None

    def test_artifact_swap_before_unlink_fails_closed_and_closes_descriptor(self):
        created = []
        real_mkstemp = self.mod.tempfile.mkstemp
        real_unlink = os.unlink

        def record_artifact(*args, **kwargs):
            created_file = real_mkstemp(*args, **kwargs)
            if kwargs.get("prefix") == "kronn-mcp-artifact-":
                created.append(created_file)
            return created_file

        def swap_before_unlink(path):
            if created and path == created[0][1]:
                displaced = path + ".displaced"
                os.rename(path, displaced)
                with open(path, "wb") as replacement:
                    replacement.write(b"replacement")
                real_unlink(path)
                return
            real_unlink(path)

        try:
            with mock.patch.object(self.mod.tempfile, "mkstemp", side_effect=record_artifact), \
                    mock.patch.object(self.mod.os, "unlink", side_effect=swap_before_unlink):
                state = self.mod._schedule_bridge_reload()
            self.assertEqual(state["status"], "failed")
            self.assertIn("could not be unlinked", state["error"])
            with self.assertRaises(OSError):
                os.fstat(created[0][0])
        finally:
            for _, path in created:
                for candidate in (path, path + ".displaced"):
                    with contextlib.suppress(FileNotFoundError):
                        real_unlink(candidate)

    def test_handoff_is_unlinked_before_write_despite_path_replacement(self):
        self.assertEqual(self.mod._schedule_bridge_reload()["status"], "scheduled")
        created = []
        real_mkstemp = self.mod.tempfile.mkstemp
        real_unlink = os.unlink

        def record_handoff(*args, **kwargs):
            created_file = real_mkstemp(*args, **kwargs)
            if kwargs.get("prefix") == "kronn-mcp-reload-":
                created.append(created_file[1])
            return created_file

        def replace_unlinked_handoff(path):
            real_unlink(path)
            if path in created:
                with open(path, "wb") as replacement:
                    replacement.write(b'{"forged":true}')

        try:
            with mock.patch.object(self.mod.tempfile, "mkstemp", side_effect=record_handoff), \
                    mock.patch.object(self.mod.os, "unlink", side_effect=replace_unlinked_handoff), \
                    mock.patch.object(self.mod.os, "execv"):
                self.assertTrue(self.mod._perform_scheduled_bridge_reload())
            self.assertEqual(len(created), 1)
            handoff_fd = int(self.mod.os.environ[self.mod._BRIDGE_RELOAD_HANDOFF_FD_ENV])
            self.assertEqual(os.fstat(handoff_fd).st_nlink, 0)
            with open(created[0], "rb") as forged:
                self.assertEqual(forged.read(), b'{"forged":true}')
        finally:
            for path in created:
                with contextlib.suppress(FileNotFoundError):
                    real_unlink(path)
            for key in (self.mod._BRIDGE_RELOAD_HANDOFF_ENV,
                        self.mod._BRIDGE_RELOAD_HANDOFF_FD_ENV,
                        self.mod._BRIDGE_RELOAD_HANDOFF_NONCE_ENV,
                        self.mod._BRIDGE_RELOAD_READY_ENV,
                        self.mod._BRIDGE_SOURCE_ENV,
                        self.mod._BRIDGE_ARTIFACT_FD_ENV,
                        self.mod._BRIDGE_ARTIFACT_SHA_ENV):
                self.mod.os.environ.pop(key, None)
            if self.mod._BRIDGE_ARTIFACT_FD is not None:
                os.close(self.mod._BRIDGE_ARTIFACT_FD)
                self.mod._BRIDGE_ARTIFACT_FD = None

    def test_handoff_swap_before_unlink_fails_closed_and_closes_descriptor(self):
        self.assertEqual(self.mod._schedule_bridge_reload()["status"], "scheduled")
        created = []
        real_mkstemp = self.mod.tempfile.mkstemp
        real_unlink = os.unlink

        def record_handoff(*args, **kwargs):
            created_file = real_mkstemp(*args, **kwargs)
            if kwargs.get("prefix") == "kronn-mcp-reload-":
                created.append(created_file)
            return created_file

        def swap_before_unlink(path):
            if created and path == created[0][1]:
                displaced = path + ".displaced"
                os.rename(path, displaced)
                with open(path, "wb") as replacement:
                    replacement.write(b"replacement")
                real_unlink(path)
                return
            real_unlink(path)

        try:
            with mock.patch.object(self.mod.tempfile, "mkstemp", side_effect=record_handoff), \
                    mock.patch.object(self.mod.os, "unlink", side_effect=swap_before_unlink):
                self.assertFalse(self.mod._perform_scheduled_bridge_reload())
            self.assertIn("could not be unlinked", self.mod._BRIDGE_RELOAD_STATE["error"])
            with self.assertRaises(OSError):
                os.fstat(created[0][0])
        finally:
            for _, path in created:
                for candidate in (path, path + ".displaced"):
                    with contextlib.suppress(FileNotFoundError):
                        real_unlink(candidate)

    def test_reloaded_process_closes_the_inherited_artifact_descriptor(self):
        fd, path = tempfile.mkstemp(prefix="kronn-mcp-artifact-", suffix=".py")
        try:
            os.unlink(path)
            with mock.patch.dict(self.mod.os.environ, {
                self.mod._BRIDGE_ARTIFACT_FD_ENV: str(fd),
            }):
                self.mod._close_inherited_reload_artifact()
            with self.assertRaises(OSError):
                os.fstat(fd)
        finally:
            with contextlib.suppress(OSError):
                os.close(fd)

    def test_reloaded_process_rejects_linked_artifact_and_closes_descriptor(self):
        fd, path = tempfile.mkstemp(prefix="kronn-mcp-artifact-", suffix=".py")
        try:
            with mock.patch.dict(self.mod.os.environ, {
                self.mod._BRIDGE_ARTIFACT_FD_ENV: str(fd),
            }):
                with self.assertRaisesRegex(RuntimeError, "still linked"):
                    self.mod._close_inherited_reload_artifact()
            with self.assertRaises(OSError):
                os.fstat(fd)
        finally:
            with contextlib.suppress(OSError):
                os.close(fd)
            with contextlib.suppress(FileNotFoundError):
                os.unlink(path)

    def test_reload_handoff_rejects_forged_nonce(self):
        reloaded = _load_module()
        fd, path = tempfile.mkstemp(prefix="kronn-mcp-reload-", suffix=".json")
        with os.fdopen(os.dup(fd), "w", encoding="utf-8") as handoff:
            json.dump({
                "version": reloaded._BRIDGE_HANDOFF_VERSION,
                "tool_read": None, "tool_notified": None,
                "nonce": "c" * 64,
                "client_info": {"name": "codex-cli", "version": "1"},
                "requests": [], "cancelled_request_ids": [],
                "pending_hex": "", "stdin_eof": False,
            }, handoff)
        os.unlink(path)
        with mock.patch.dict(reloaded.os.environ, {
            reloaded._BRIDGE_RELOAD_HANDOFF_FD_ENV: str(fd),
            reloaded._BRIDGE_RELOAD_HANDOFF_NONCE_ENV: "d" * 64,
        }):
            with self.assertRaisesRegex(RuntimeError, "authentication failed"):
                reloaded._restore_reload_handoff()
        with self.assertRaises(OSError):
            os.fstat(fd)

    def test_reload_handoff_revalidates_metadata_after_open(self):
        reloaded = _load_module()
        nonce = "e" * 64
        fd, path = tempfile.mkstemp(prefix="kronn-mcp-reload-", suffix=".json")
        with os.fdopen(os.dup(fd), "w", encoding="utf-8") as handoff:
            handoff.write("{}")
        os.unlink(path)
        opened = os.fstat(fd)
        changed = mock.Mock(
            st_dev=opened.st_dev, st_ino=opened.st_ino, st_mode=0o100644,
            st_uid=opened.st_uid, st_size=opened.st_size,
        )
        with mock.patch.dict(reloaded.os.environ, {
            reloaded._BRIDGE_RELOAD_HANDOFF_FD_ENV: str(fd),
            reloaded._BRIDGE_RELOAD_HANDOFF_NONCE_ENV: nonce,
        }), mock.patch.object(reloaded.os, "fstat", return_value=changed):
            with self.assertRaisesRegex(RuntimeError, "descriptor failed validation"):
                reloaded._restore_reload_handoff()

    def test_reload_uses_source_path_for_reporting_and_collector(self):
        source_path = os.path.join(tempfile.gettempdir(), "source", "bridge.py")
        self.mod._BRIDGE_SOURCE_PATH = source_path
        self.assertEqual(self.mod.call_bridge_info({})["script_path"], source_path)
        with mock.patch.object(self.mod.importlib.util, "spec_from_file_location") as spec:
            self.mod._collect_and_report_telemetry("disc", "session", "vibe")
        self.assertEqual(spec.call_args.args[1],
                         os.path.join(os.path.dirname(source_path), "cli_token_collector.py"))

    def test_oversize_handoff_is_removed_before_environment_export(self):
        self.assertEqual(self.mod._schedule_bridge_reload()["status"], "scheduled")
        self.mod._REQUEST_QUEUE.put({"jsonrpc": "2.0", "id": 91, "method": "ping",
                                     "padding": "x" * self.mod._BRIDGE_HANDOFF_MAX_BYTES})
        created = []
        real_mkstemp = self.mod.tempfile.mkstemp
        def recording_mkstemp(*args, **kwargs):
            result = real_mkstemp(*args, **kwargs)
            if kwargs.get("prefix") == "kronn-mcp-reload-":
                created.append(result[1])
            return result
        with mock.patch.object(self.mod.tempfile, "mkstemp", side_effect=recording_mkstemp):
            self.assertFalse(self.mod._perform_scheduled_bridge_reload())
        # KT-1139: the size is checked before any file exists; the reload waits.
        self.assertEqual(created, [])
        self.assertNotIn(self.mod._BRIDGE_RELOAD_HANDOFF_FD_ENV, os.environ)
        self.assertEqual(self.mod._BRIDGE_RELOAD_STATE["status"], "scheduled")
        self.assertEqual(self.mod._REQUEST_QUEUE.get_nowait()["id"], 91)
        if self.mod._BRIDGE_ARTIFACT_FD is not None:
            os.close(self.mod._BRIDGE_ARTIFACT_FD)
            self.mod._BRIDGE_ARTIFACT_FD = None

    def test_central_guard_blocks_principal_and_worker_mutations(self):
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        cases = [
            ("task_exec_review", {"task_execution_id": "e", "decision": {}}),
            ("task_exec_deliver", {"task_execution_id": "e", "manifest": {}}),
            ("task_exec_cancel", {"task_execution_id": "e", "reason": "stop"}),
        ]
        with mock.patch.object(self.mod, "_http") as http, \
             mock.patch.object(self.mod, "_spawned_task_worker_mode", return_value=False):
            for rid, (name, arguments) in enumerate(cases, 30):
                response = self.mod._handle({
                    "jsonrpc": "2.0", "id": rid, "method": "tools/call",
                    "params": {"name": name, "arguments": arguments},
                })
                payload = json.loads(response["result"]["content"][0]["text"])
                self.assertEqual(payload["error_code"], "bridge_stale", name)
            with mock.patch.object(self.mod, "_spawned_task_worker_mode", return_value=True):
                response = self.mod._handle({
                    "jsonrpc": "2.0", "id": 40, "method": "tools/call",
                    "params": {"name": "task_exec_commit", "arguments": {
                        "files": ["x"], "message": "m",
                    }},
                })
            payload = json.loads(response["result"]["content"][0]["text"])
            self.assertEqual(payload["error_code"], "bridge_stale")
        http.assert_not_called()

    def test_reloaded_main_notifies_tool_list_change_when_ready(self):
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        self.mod._REQUEST_QUEUE.put({
            "jsonrpc": "2.0",
            "id": 19,
            "method": "tools/call",
            "params": {"name": "task_exec_cancel", "arguments": {
                    "task_execution_id": "e", "reason": "stop"}},
        })
        self.mod._REQUEST_QUEUE.put(None)
        stale_sent = []
        with mock.patch.object(self.mod, "_spawned_task_worker_mode", return_value=False), \
             mock.patch.object(self.mod, "_stdin_reader"), \
             mock.patch.object(self.mod, "_send", side_effect=stale_sent.append), \
             mock.patch.object(
                 self.mod, "_perform_scheduled_bridge_reload", return_value=False
             ) as reload_bridge:
            self.mod.main()
        self.assertEqual(len(stale_sent), 1)
        self.assertEqual(stale_sent[0]["result"]["isError"], True)
        reload_bridge.assert_called_once_with()

        reloaded = _load_module()
        reloaded._REQUEST_QUEUE.put(None)
        ready_sent = []
        with mock.patch.dict(
            reloaded.os.environ, {reloaded._BRIDGE_RELOAD_READY_ENV: "1"}
        ), mock.patch.object(reloaded, "_stdin_reader"), \
             mock.patch.object(reloaded, "_send", side_effect=ready_sent.append):
            reloaded.main()
        self.assertEqual(
            ready_sent,
            [{"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}],
        )

    def test_reloaded_bridge_retries_refused_mutation_exactly_once(self):
        self.mod._BRIDGE_SCRIPT_SHA256_AT_LOAD = "outdated-contract"
        with mock.patch.object(self.mod, "_spawned_task_worker_mode", return_value=False), \
             mock.patch.object(self.mod, "_http") as stale_http:
            refused = self.mod._handle({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": {"name": "task_exec_cancel", "arguments": {
                    "task_execution_id": "e", "reason": "stop"}},
            })
        stale_http.assert_not_called()
        self.assertTrue(refused["result"]["isError"])

        reloaded = _load_module()
        cancel = mock.MagicMock(return_value={"cancelled": True})
        with mock.patch.object(reloaded, "_spawned_task_worker_mode", return_value=False), \
             mock.patch.dict(reloaded.DISPATCH, {"task_exec_cancel": cancel}):
            retried = reloaded._handle({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "tools/call",
                "params": {"name": "task_exec_cancel", "arguments": {
                    "task_execution_id": "e", "reason": "stop"}},
            })
        self.assertNotIn("isError", retried["result"])
        cancel.assert_called_once_with({"task_execution_id": "e", "reason": "stop"})

    def test_initialize_advertises_tool_list_change_notifications(self):
        response = self.mod._handle({
            "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}
        })
        self.assertTrue(response["result"]["capabilities"]["tools"]["listChanged"])

    def test_stdio_process_survives_real_reexec_and_serves_fresh_contract(self):
        with tempfile.TemporaryDirectory() as tmp:
            bridge = Path(tmp) / "bridge.py"
            shutil.copy2(_SCRIPT, bridge)
            env = dict(os.environ)
            for key in (
                "KRONN_TASK_WORKER_CONTEXT",
                "KRONN_DISCUSSION_ID",
                "KRONN_AUTH_TOKEN",
                "KRONN_BRIDGE_TOKEN",
            ):
                env.pop(key, None)
            process = subprocess.Popen(
                [sys.executable, str(bridge)],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                bufsize=1,
                env=env,
            )
            try:
                def send(request):
                    process.stdin.write(json.dumps(request) + "\n")
                    process.stdin.flush()

                send({
                    "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": {"clientInfo": {"name": "codex-cli", "version": "1"}},
                })
                initialized = json.loads(process.stdout.readline())
                self.assertEqual(initialized["id"], 1)

                with bridge.open("a", encoding="utf-8") as script:
                    script.write("\n# trigger test reload\n")
                send({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {"name": "task_exec_cancel", "arguments": {
                    "task_execution_id": "e", "reason": "stop"}},
                })
                # Pipeline a control request before the stale response. The old
                # reader may consume both lines in one os.read; the handoff must
                # still deliver this request exactly once after exec.
                send({"jsonrpc": "2.0", "id": 22, "method": "ping"})
                refused = json.loads(process.stdout.readline())
                notification = json.loads(process.stdout.readline())
                pipelined = json.loads(process.stdout.readline())
                payload = json.loads(refused["result"]["content"][0]["text"])
                self.assertEqual(payload["error_code"], "bridge_stale")
                self.assertEqual(
                    notification["method"], "notifications/tools/list_changed"
                )
                self.assertEqual(pipelined, {"jsonrpc": "2.0", "id": 22, "result": {}})

                send({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {"name": "bridge_info", "arguments": {}},
                })
                fresh = json.loads(process.stdout.readline())
                info = json.loads(fresh["result"]["content"][0]["text"])
                self.assertFalse(info["stale"])
                self.assertEqual(info["reload"]["status"], "idle")
            finally:
                if process.poll() is None:
                    process.terminate()
                process.wait(timeout=5)
                process.stdin.close()
                process.stdout.close()
                process.stderr.close()

    def test_real_reexec_restores_fragmented_json_rpc_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            bridge = Path(tmp) / "bridge.py"
            shutil.copy2(_SCRIPT, bridge)
            env = {key: value for key, value in os.environ.items() if key not in {
                "KRONN_TASK_WORKER_CONTEXT", "KRONN_DISCUSSION_ID", "KRONN_AUTH_TOKEN",
                "KRONN_BRIDGE_TOKEN",
            }}
            process = subprocess.Popen(
                [sys.executable, str(bridge)], stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env,
            )
            try:
                initialize = json.dumps({
                    "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": {"clientInfo": {"name": "codex-cli", "version": "1"}},
                }).encode() + b"\n"
                process.stdin.write(initialize)
                process.stdin.flush()
                self.assertEqual(json.loads(process.stdout.readline())["id"], 1)
                with bridge.open("ab") as script:
                    script.write(b"\n# fragmented reload\n")
                stale = json.dumps({
                    "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": {"name": "task_exec_cancel", "arguments": {
                    "task_execution_id": "e", "reason": "stop"}},
                }).encode() + b"\n"
                ping = json.dumps({"jsonrpc": "2.0", "id": 23, "method": "ping"}).encode()
                split = len(ping) // 2
                process.stdin.write(stale + ping[:split])
                process.stdin.flush()
                refused = json.loads(process.stdout.readline())
                self.assertEqual(json.loads(refused["result"]["content"][0]["text"])["error_code"],
                                 "bridge_stale")
                self.assertEqual(json.loads(process.stdout.readline())["method"],
                                 "notifications/tools/list_changed")
                for byte in ping[split:] + b"\n":
                    process.stdin.write(bytes([byte]))
                    process.stdin.flush()
                self.assertEqual(json.loads(process.stdout.readline()),
                                 {"jsonrpc": "2.0", "id": 23, "result": {}})
            finally:
                if process.poll() is None:
                    process.terminate()
                process.wait(timeout=5)
                process.stdin.close()
                process.stdout.close()
                process.stderr.close()

    def test_real_reexec_preserves_queued_mutation_cancellation(self):
        with tempfile.TemporaryDirectory() as tmp:
            bridge = Path(tmp) / "bridge.py"
            shutil.copy2(_SCRIPT, bridge)
            env = {key: value for key, value in os.environ.items() if key not in {
                "KRONN_TASK_WORKER_CONTEXT", "KRONN_DISCUSSION_ID", "KRONN_AUTH_TOKEN",
                "KRONN_BRIDGE_TOKEN",
            }}
            process = subprocess.Popen(
                [sys.executable, str(bridge)], stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1, env=env,
            )
            try:
                def send(request):
                    process.stdin.write(json.dumps(request) + "\n")
                    process.stdin.flush()

                send({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                      "params": {"clientInfo": {"name": "codex-cli", "version": "1"}}})
                self.assertEqual(json.loads(process.stdout.readline())["id"], 1)
                with bridge.open("a", encoding="utf-8") as script:
                    script.write("\n# cancelled reload\n")
                batch = [
                    {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                     "params": {"name": "task_exec_cancel", "arguments": {
                    "task_execution_id": "e", "reason": "stop"}}},
                    {"jsonrpc": "2.0", "id": 24, "method": "tools/call",
                     "params": {"name": "task_exec_cancel", "arguments": {
                         "task_execution_id": "must-not-run", "reason": "cancelled"}}},
                    {"jsonrpc": "2.0", "method": "notifications/cancelled",
                     "params": {"requestId": 24}},
                ]
                process.stdin.write("".join(json.dumps(item) + "\n" for item in batch))
                process.stdin.flush()
                refused = json.loads(process.stdout.readline())
                self.assertEqual(json.loads(refused["result"]["content"][0]["text"])["error_code"],
                                 "bridge_stale")
                self.assertEqual(json.loads(process.stdout.readline())["method"],
                                 "notifications/tools/list_changed")
                ready, _, _ = select.select([process.stdout], [], [], 0.5)
                self.assertEqual(ready, [], "cancelled queued mutation must emit no response")
            finally:
                if process.poll() is None:
                    process.terminate()
                process.wait(timeout=5)

                process.stdin.close()
                process.stdout.close()
                process.stderr.close()

    def test_select_fallback_retains_arbitrarily_fragmented_line(self):
        request = json.dumps({"jsonrpc": "2.0", "id": 25, "method": "ping"}) + "\n"
        fragments = [request[:3], request[3:11], request[11:29], request[29:]]
        with mock.patch.object(self.mod.sys, "stdin", iter(fragments)):
            self.mod._stdin_reader()
        self.assertEqual(self.mod._REQUEST_QUEUE.get_nowait()["id"], 25)
        self.assertIsNone(self.mod._REQUEST_QUEUE.get_nowait())
        self.assertEqual(bytes(self.mod._STDIN_PENDING), b"")

    def test_briefing_state_present_and_absent(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            self.assertFalse(self.mod._briefing_state({"path": tmp})["present"])
            os.makedirs(os.path.join(tmp, "docs"), exist_ok=True)
            with open(os.path.join(tmp, "docs", "briefing.md"), "w") as f:
                f.write("# Briefing")
            state = self.mod._briefing_state({"path": tmp})
            self.assertTrue(state["present"])
            self.assertEqual(state["path"], "docs/briefing.md")
        self.assertFalse(self.mod._briefing_state({})["present"])

    def test_audit_install_template_posts_and_wraps_status(self):
        fake = mock.MagicMock(return_value={"success": True, "data": "TemplateInstalled"})
        with mock.patch.object(self.mod, "_http", fake):
            out = self.mod.call_audit_install_template({"project_id": "p1"})
        fake.assert_called_once_with("POST", "/api/projects/p1/install-template")
        self.assertEqual(out["audit_status"], "TemplateInstalled")

    def test_audit_launch_rejects_bad_resume_run_id_before_any_state(self):
        # The raise must happen BEFORE a stream entry exists — a phantom
        # "launching" entry would block every future launch on the project.
        # resume_run_id must be a non-empty string (the backend validates the
        # row itself); ints, empties and blanks are refused here.
        for bad in (16, -1, 3.5, "", "   "):
            with self.assertRaises(RuntimeError):
                self.mod.call_audit_launch({
                    "project_id": "p-resume", "mode": "full", "resume_run_id": bad,
                })
        self.assertNotIn("p-resume", self.mod._AUDIT_STREAMS)

    def test_audit_launch_forwards_resume_run_id_to_the_backend(self):
        # A valid resume_run_id must survive validation and reach the launch
        # body verbatim (trimmed) — the backend is authoritative for kind +
        # checkpoint. The mocked opener proves the value got through.
        boom = ConnectionError("sentinel — no backend in tests")
        with mock.patch.object(self.mod, "_audit_open_sse", side_effect=boom) as opener:
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_audit_launch({
                    "project_id": "p-resume-run", "mode": "full", "resume_run_id": " run-xyz ",
                })
        self.assertIn("could not open the audit stream", str(ctx.exception))
        self.assertNotIn("must be a non-empty string", str(ctx.exception))
        self.assertEqual(opener.call_args.args[1], {"agent": mock.ANY, "resume_run_id": "run-xyz"})
        self.mod._AUDIT_STREAMS.pop("p-resume-run", None)


class OnboardingTests(unittest.TestCase):
    """0.9.0 — first-contact onboarding: marker file + kronn_intro."""

    def setUp(self):
        self.mod = _load_module()
        import tempfile
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.mod._ONBOARD_MARKER = os.path.join(self.tmp.name, "onboarded.json")

    def test_first_contact_then_marked_done(self):
        self.assertFalse(self.mod._onboarding_done_for("ClaudeCode"))
        self.mod._CLIENT_INFO["name"] = "ClaudeCode"
        out = self.mod.call_kronn_intro({})
        self.assertIn("Kronn en 2 minutes", out["guide"])
        # Les 7 domaines que le tour DOIT couvrir.
        for domain in ("Discussions sauvegardées", "Rendus enrichis", "Mode join",
                       "Quick Prompts", "Workflows", "APIs déclarées",
                       "désagentification", "Audits"):
            self.assertIn(domain, out["guide"], f"tour incomplet: {domain} absent")
        for rendering_contract in ("mermaid", "kronn-doc-preview", "kronn-doc-data",
                                   "CSV/XLSX/PPTX", "bloc `html`"):
            self.assertIn(rendering_contract, out["guide"])
        self.assertNotIn("je peux tout piloter", out["guide"])
        self.assertNotIn("N'importe quelle API", out["guide"])
        self.assertEqual(out["onboarding_marked_done_for"], "ClaudeCode")
        self.assertTrue(self.mod._onboarding_done_for("ClaudeCode"))
        # Un autre client garde SON premier contact.
        self.assertFalse(self.mod._onboarding_done_for("Codex"))

    def test_marker_file_corruption_is_first_contact(self):
        os.makedirs(os.path.dirname(self.mod._ONBOARD_MARKER), exist_ok=True)
        with open(self.mod._ONBOARD_MARKER, "w") as f:
            f.write("not json")
        self.assertFalse(self.mod._onboarding_done_for("ClaudeCode"))


class StableIdentityKeyTests(unittest.TestCase):
    """0.9.0 presence root-fix — the binding key must be STABLE for a given
    CLI identity (so a reloaded bridge finds its own file) and DISTINCT across
    identities (so two CLIs never share a resume credential). `_identity_key_from`
    is pure, so the invariants are testable without spawning a process tree."""

    def setUp(self):
        self.mod = _load_module()
        # These tests may themselves run from an agent's shell.
        self.real_nested = mock.patch.object(
            self.mod, "_nested_cli_identity", self.mod._nested_cli_identity
        )
        self.mod._nested_cli_identity = lambda: None

    def test_same_ancestor_yields_same_key(self):
        # An MCP reconnect keeps the same CLI ancestor → same key → same file.
        a = self.mod._identity_key_from((4321, "starttok"))
        b = self.mod._identity_key_from((4321, "starttok"))
        self.assertEqual(a, b)

    def test_distinct_ancestors_yield_distinct_keys(self):
        keys = {
            self.mod._identity_key_from((100, "t")),
            self.mod._identity_key_from((101, "t")),   # different pid
            self.mod._identity_key_from((100, "t2")),  # different start token
        }
        self.assertEqual(len(keys), 3, "pid AND start-token must both discriminate")

    def test_no_ancestor_disables_persistence_never_keys_on_cwd(self):
        # Fail-closed: no durable identity ⇒ no key. Keying on cwd would let
        # two CLI tabs in the same repo share one resume credential.
        self.assertIsNone(self.mod._identity_key_from(None))

    def test_key_is_short_hex(self):
        k = self.mod._identity_key_from((1, "t"))
        self.assertEqual(len(k), 16)
        self.assertTrue(all(c in "0123456789abcdef" for c in k))

    def test_claude_logical_session_wins_over_process_topology(self):
        # Claude can route MCP through a long-lived bg-spare whose ancestor is
        # unrelated to the foreground process.  Its logical session UUID is
        # the durable boundary and must win over either process tree.
        sid = "baa5dce7-f178-4e7d-b35f-34ee2db6b33d"
        self.mod._CLIENT_INFO["name"] = "ClaudeCode"
        with mock.patch.dict(
                 self.mod.os.environ, {"CLAUDE_CODE_SESSION_ID": sid}, clear=True
             ), \
             mock.patch.object(self.mod, "_cli_ancestor_identity", return_value=(10, "spare")):
            first = self.mod._binding_identity()
        with mock.patch.dict(
                 self.mod.os.environ, {"CLAUDE_CODE_SESSION_ID": sid}, clear=True
             ), \
             mock.patch.object(self.mod, "_cli_ancestor_identity", return_value=(20, "foreground")):
            second = self.mod._binding_identity()
        self.assertEqual(first, ("claude-session", sid))
        self.assertEqual(first, second)
        self.assertEqual(
            self.mod._identity_key_from(first),
            self.mod._identity_key_from(second),
        )

    def test_distinct_claude_sessions_never_share_a_binding(self):
        a = self.mod._identity_key_from(
            ("claude-session", "baa5dce7-f178-4e7d-b35f-34ee2db6b33d")
        )
        b = self.mod._identity_key_from(
            ("claude-session", "c7648454-7f13-4488-b17c-1b4fb7e32935")
        )
        self.assertNotEqual(a, b)

    def test_codex_resume_uuid_survives_a_complete_cli_reboot(self):
        sid = "019f8fc7-dd84-7843-abad-162a97ca836b"
        self.mod._CLIENT_INFO["name"] = "Codex"
        with mock.patch.dict(
                 self.mod.os.environ, {"CODEX_THREAD_ID": sid}, clear=True
             ), \
             mock.patch.object(self.mod, "_cli_ancestor_identity", return_value=(10, "old")):
            first = self.mod._binding_identity()
        with mock.patch.dict(
                 self.mod.os.environ, {"CODEX_THREAD_ID": sid}, clear=True
             ), \
             mock.patch.object(self.mod, "_cli_ancestor_identity", return_value=(20, "new")):
            second = self.mod._binding_identity()

        self.assertEqual(first, ("codex-session", sid))
        self.assertEqual(first, second)
        self.assertEqual(
            self.mod._identity_key_from(first),
            self.mod._identity_key_from(second),
            "a real `codex resume` must keep the same durable room binding",
        )

    def test_codex_without_a_verified_resume_uuid_keeps_the_legacy_ancestor_key(self):
        ancestor = (4321, "starttok")
        self.mod._CLIENT_INFO["name"] = "Codex"
        with mock.patch.dict(self.mod.os.environ, {}, clear=True), \
             mock.patch.object(
                 self.mod, "_codex_resume_id_from_ancestors", return_value=None
             ), \
             mock.patch.object(
                 self.mod, "_cli_ancestor_identity", return_value=ancestor
             ):
            self.assertEqual(self.mod._binding_identity(), ancestor)

    def test_invalid_claude_session_id_falls_back_to_cli_ancestor(self):
        ancestor = (4321, "starttok")
        self.mod._CLIENT_INFO["name"] = "ClaudeCode"
        for value in ("", "not-a-uuid", "baa5dce7f1784e7db35f34ee2db6b33d"):
            with self.subTest(value=value), \
                 mock.patch.dict(
                     self.mod.os.environ,
                     {"CLAUDE_CODE_SESSION_ID": value},
                     clear=True,
                 ), \
                 mock.patch.object(
                     self.mod, "_cli_ancestor_identity", return_value=ancestor
                ):
                self.assertEqual(self.mod._binding_identity(), ancestor)

    def test_inherited_claude_session_id_is_ignored_for_another_cli(self):
        sid = "baa5dce7-f178-4e7d-b35f-34ee2db6b33d"
        ancestor = (9876, "codex-start")
        self.mod._CLIENT_INFO["name"] = "Codex"
        with mock.patch.dict(
                 self.mod.os.environ, {"CLAUDE_CODE_SESSION_ID": sid}, clear=True
             ), \
             mock.patch.object(
                 self.mod, "_codex_resume_id_from_ancestors", return_value=None
             ), \
             mock.patch.object(
                 self.mod, "_cli_ancestor_identity", return_value=ancestor
             ):
            self.assertEqual(self.mod._binding_identity(), ancestor)

    def test_terminal_project_scope_survives_bg_spare_and_conversation_rotation(self):
        common = {
            "TERM_SESSION_ID": "w0t0p0:11111111-1111-1111-1111-111111111111",
            "CLAUDE_PROJECT_DIR": "/workspace/Kronn",
        }
        self.mod._CLIENT_INFO["name"] = "ClaudeCode"
        with mock.patch.dict(
                 self.mod.os.environ,
                 {**common, "CLAUDE_CODE_SESSION_ID": "baa5dce7-f178-4e7d-b35f-34ee2db6b33d"},
                 clear=True,
             ), \
             mock.patch.object(self.mod, "_cli_ancestor_identity", return_value=(10, "spare")):
            first = self.mod._binding_identity()
        with mock.patch.dict(
                 self.mod.os.environ,
                 {**common, "CLAUDE_CODE_SESSION_ID": "c7648454-7f13-4488-b17c-1b4fb7e32935"},
                 clear=True,
             ), \
             mock.patch.object(self.mod, "_cli_ancestor_identity", return_value=(20, "foreground")):
            second = self.mod._binding_identity()
        self.assertEqual(first, second)
        self.assertEqual(first[0], "claude-terminal")
        self.assertEqual(
            self.mod._identity_key_from(first),
            self.mod._identity_key_from(second),
        )

    def test_terminal_scope_isolated_by_terminal_pane_and_project(self):
        self.mod._CLIENT_INFO["name"] = "ClaudeCode"

        def key(**overrides):
            env = {
                "TERM_SESSION_ID": "terminal-a",
                "TMUX_PANE": "%1",
                "CLAUDE_PROJECT_DIR": "/workspace/Kronn",
                **overrides,
            }
            with mock.patch.dict(self.mod.os.environ, env, clear=True):
                return self.mod._identity_key_from(self.mod._binding_identity())

        self.assertEqual(len({
            key(),
            key(TERM_SESSION_ID="terminal-b"),
            key(TMUX_PANE="%2"),
            key(CLAUDE_PROJECT_DIR="/workspace/Other"),
        }), 4)

    def test_incomplete_terminal_scope_falls_back_to_logical_session(self):
        sid = "baa5dce7-f178-4e7d-b35f-34ee2db6b33d"
        self.mod._CLIENT_INFO["name"] = "ClaudeCode"
        for env in (
            {"TERM_SESSION_ID": "terminal-a", "CLAUDE_CODE_SESSION_ID": sid},
            {"CLAUDE_PROJECT_DIR": "/workspace/Kronn", "CLAUDE_CODE_SESSION_ID": sid},
            {
                "TERM_SESSION_ID": " bad ",
                "CLAUDE_PROJECT_DIR": "/workspace/Kronn",
                "CLAUDE_CODE_SESSION_ID": sid,
            },
        ):
            with self.subTest(env=env), \
                 mock.patch.dict(self.mod.os.environ, env, clear=True):
                self.assertEqual(
                    self.mod._binding_identity(),
                    ("claude-session", sid),
                )

    def _tree(self, *cmdlines):
        """Process tree seen from the bridge, nearest ancestor first."""
        cmd = dict(enumerate(cmdlines, start=100))
        return (
            mock.patch.object(self.mod.os, "getppid", return_value=100),
            mock.patch.object(self.mod, "_cmdline_of", side_effect=cmd.get),
            mock.patch.object(
                self.mod, "_ppid_of", side_effect=lambda p: p + 1 if p + 1 in cmd else 1
            ),
            mock.patch.object(self.mod, "_start_token_of", side_effect=lambda p: f"t{p}"),
        )

    def _identity_in(self, *cmdlines):
        self.mod._CLIENT_INFO["name"] = "ClaudeCode"
        env = {
            "TERM_SESSION_ID": "terminal-a",
            "CLAUDE_PROJECT_DIR": "/workspace/Kronn",
            "CLAUDE_CODE_SESSION_ID": "baa5dce7-f178-4e7d-b35f-34ee2db6b33d",
        }
        with contextlib.ExitStack() as stack:
            stack.enter_context(mock.patch.dict(self.mod.os.environ, env, clear=True))
            for patch in self.real_nested, *self._tree(*cmdlines):
                stack.enter_context(patch)
            return self.mod._binding_identity()

    def test_a_cli_started_from_the_shell_of_another_keeps_its_own_binding(self):
        shell = "/bin/zsh -c source /Users/me/.claude/shell-snapshots/a.sh && claude -p hi"
        parent = self._identity_in("claude", "-zsh", "/usr/bin/login")
        self.assertEqual(parent[0], "claude-terminal")
        nested = self._identity_in("claude -p hi", shell, "claude", "-zsh", "/usr/bin/login")
        self.assertEqual(nested, (100, "t100"))
        # A runner between the bridge and its CLI may rotate: the CLI is kept.
        nested = self._identity_in("node runner claude", "claude -p hi", shell, "codex", "-zsh")
        self.assertEqual(nested, (101, "t101"))
        for own in (
            "node /opt/lib/node_modules/@anthropic-ai/claude-code/cli.js",
            "/opt/homebrew/bin/codex exec",
            "python3 /home/me/.local/bin/vibe",
        ):
            with self.subTest(own=own):
                self.assertEqual(self._identity_in(own, shell, "claude"), (100, "t100"))

    def test_the_native_id_of_codex_wins_over_a_nested_process(self):
        sid = "c7648454-7f13-4488-b17c-1b4fb7e32935"
        self.mod._CLIENT_INFO["name"] = "Codex"
        with self.real_nested, contextlib.ExitStack() as stack, mock.patch.object(
            self.mod, "_native_conversation_id", return_value=sid
        ):
            for patch in self._tree("codex", "/bin/zsh -c codex", "claude", "-zsh"):
                stack.enter_context(patch)
            self.assertEqual(self.mod._binding_identity(), ("codex-session", sid))

    def test_a_daemon_a_wrapper_or_an_mcp_shell_is_not_a_nested_cli(self):
        for tree in (
            ("claude bg-spare", "claude daemon"),
            ("claude", "bash /usr/local/bin/claude", "-zsh"),
            ("sh -c python3 bridge.py", "claude", "-zsh", "/usr/bin/login"),
            ("claude", "/bin/zsh -c claude", "Terminal"),
            ("claude", "-zsh", "/applications/cursor.app/contents/macos/cursor"),
            ("claude", "-zsh", "/applications/claude.app/contents/macos/claude"),
            ("claude", "-zsh", "node /home/me/.codex/tools/runner.js"),
            ("node /home/me/.codex/tools/runner.js", "sh -c python bridge.py", "claude"),
        ):
            with self.subTest(tree=tree):
                self.assertEqual(self._identity_in(*tree)[0], "claude-terminal")

    def test_ancestor_walk_returns_outermost_match_not_nearest(self):
        # A reconnect may respawn an intermediate runner whose cmdline also
        # carries the CLI name; the NEAREST match would then rotate on reload.
        # The walk must climb to the TOPMOST CLI-looking ancestor and return it.
        cmd = {100: "node mcp-runner codex", 200: "codex", 300: "/bin/zsh"}
        ppid = {100: 200, 200: 300, 300: 1}
        tok = {100: "near", 200: "outer", 300: "shell"}
        with mock.patch.object(self.mod.os, "getppid", return_value=100), \
             mock.patch.object(self.mod, "_cmdline_of", side_effect=lambda p: cmd.get(p)), \
             mock.patch.object(self.mod, "_ppid_of", side_effect=lambda p: ppid.get(p)), \
             mock.patch.object(self.mod, "_start_token_of", side_effect=lambda p: tok.get(p)):
            anc = self.mod._cli_ancestor_identity()
        self.assertEqual(anc, (200, "outer"), "outermost CLI ancestor must win over the nearer runner")

    def test_ancestor_walk_returns_none_when_no_cli_match(self):
        ppid = {100: 200, 200: 1}
        with mock.patch.object(self.mod.os, "getppid", return_value=100), \
             mock.patch.object(self.mod, "_cmdline_of", side_effect=lambda p: "/bin/bash"), \
             mock.patch.object(self.mod, "_ppid_of", side_effect=lambda p: ppid.get(p)), \
             mock.patch.object(self.mod, "_start_token_of", side_effect=lambda p: "t"):
            self.assertIsNone(self.mod._cli_ancestor_identity())


class ResumeBindingTests(unittest.TestCase):
    """0.9.0 presence root-fix — the persisted resume credential: 0600 file,
    atomic write, and `_attempt_resume` re-attaching after an MCP reload without
    a fresh kr-join token."""

    def setUp(self):
        import tempfile
        self.mod = _load_module()
        self.mod._CURRENT_DISC_ID = None  # unbound, as after a reload
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        # Isolate the binding to the tempdir (never touch the real ~/.config).
        self.mod._BINDING_DIR = self._tmp.name
        self.mod._BINDING_PATH_CACHE["computed"] = True
        self.mod._BINDING_PATH_CACHE["path"] = os.path.join(self._tmp.name, "binding.json")

    def test_codex_upgrade_reads_the_secure_legacy_pid_binding_once(self):
        legacy_path = os.path.join(self._tmp.name, "legacy-binding.json")
        with open(legacy_path, "w", encoding="utf-8") as handle:
            json.dump(
                {"disc_id": "d-legacy", "resume_token": "kr-resume-legacy"},
                handle,
            )
        os.chmod(legacy_path, 0o600)

        with mock.patch.object(
            self.mod, "_legacy_codex_binding_path", return_value=legacy_path
        ):
            state = self.mod._read_binding()

        self.assertEqual(state["disc_id"], "d-legacy")
        self.assertEqual(state["resume_token"], "kr-resume-legacy")

    def test_codex_upgrade_promotes_legacy_pid_binding_to_stable_primary_path(self):
        legacy_path = os.path.join(self._tmp.name, "legacy-binding.json")
        with open(legacy_path, "w", encoding="utf-8") as handle:
            json.dump(
                {
                    "disc_id": "d-legacy",
                    "resume_token": "kr-resume-legacy",
                    "agent_type": "Codex",
                },
                handle,
            )
        os.chmod(legacy_path, 0o600)
        primary_path = self.mod._binding_path()
        http = mock.MagicMock(side_effect=self._resume_responder("d-legacy"))

        with mock.patch.object(
            self.mod, "_legacy_codex_binding_path", return_value=legacy_path
        ), mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod._attempt_resume(), "d-legacy")

        self.assertTrue(
            os.path.exists(primary_path),
            "the first successful reload must promote the credential to the "
            "conversation-keyed path",
        )
        promoted = self.mod._read_binding_path(primary_path)
        self.assertEqual(promoted["disc_id"], "d-legacy")
        self.assertEqual(
            promoted["resume_token"],
            _resume_body(http)["next_resume_token"],
        )
        self.assertNotEqual(promoted["resume_token"], "kr-resume-legacy")
        self.assertFalse(
            os.path.exists(legacy_path),
            "a successfully consumed legacy credential must not survive with "
            "its now-invalid token",
        )

    def _envelope(self, data):
        return {"success": True, "data": data}

    def _resume_responder(self, disc_id, session_pk=7):
        def respond(method, path, body=None):
            if path == "/api/discussions/peer-resume":
                self.assertEqual(method, "POST")
                return self._envelope({
                    "disc_id": disc_id,
                    "session_pk": session_pk,
                    "resume_token": body["next_resume_token"],
                })
            if path == "/api/disc/link":
                return self._envelope(True)
            raise AssertionError(f"unexpected call {method} {path}")
        return respond

    def test_binding_roundtrip_is_0600(self):
        import stat
        self.mod._write_binding("d-1", "kr-resume-aaa")
        got = self.mod._read_binding()
        self.assertEqual(got, {"disc_id": "d-1", "resume_token": "kr-resume-aaa"})
        mode = stat.S_IMODE(os.stat(self.mod._binding_path()).st_mode)
        self.assertEqual(mode, 0o600, "resume credential file must be owner-only")

    def test_write_binding_ignores_empty_inputs(self):
        self.mod._write_binding("", "tok")
        self.mod._write_binding("d-1", "")
        self.assertIsNone(self.mod._read_binding())

    def test_read_binding_none_when_missing_or_corrupt_or_incomplete(self):
        self.assertIsNone(self.mod._read_binding())  # no file
        with open(self.mod._binding_path(), "w") as f:
            f.write("not json")
        self.assertIsNone(self.mod._read_binding())
        with open(self.mod._binding_path(), "w") as f:
            f.write('{"disc_id": "d-1"}')  # no resume_token
        self.assertIsNone(self.mod._read_binding())

    def test_clear_binding_removes_file(self):
        self.mod._write_binding("d-1", "kr-resume-aaa")
        self.mod._clear_binding()
        self.assertIsNone(self.mod._read_binding())
        self.mod._clear_binding()  # idempotent, no raise on missing file

    def test_read_binding_refuses_a_symlink(self):
        # An attacker who plants a symlink at the binding path must not be able
        # to redirect the credential read (O_NOFOLLOW).
        target = os.path.join(self._tmp.name, "real.json")
        with open(target, "w") as f:
            f.write('{"disc_id": "d", "resume_token": "kr-resume-x"}')
        os.chmod(target, 0o600)
        os.symlink(target, self.mod._binding_path())
        self.assertIsNone(self.mod._read_binding())

    def test_read_binding_refuses_symlink_even_without_o_nofollow(self):
        # Cross-platform: where O_NOFOLLOW is absent it degrades to 0, so
        # os.open follows the link — the lstat + (dev,ino) match must still
        # refuse a symlinked credential path.
        target = os.path.join(self._tmp.name, "real2.json")
        with open(target, "w") as f:
            f.write('{"disc_id": "d", "resume_token": "kr-resume-x"}')
        os.chmod(target, 0o600)
        os.symlink(target, self.mod._binding_path())
        with mock.patch.object(self.mod.os, "O_NOFOLLOW", 0, create=True):
            self.assertIsNone(self.mod._read_binding())

    def test_read_binding_refuses_group_or_world_readable(self):
        # A credential file that isn't strictly owner-only is treated as
        # tampered — refuse it rather than trust it.
        path = self.mod._binding_path()
        with open(path, "w") as f:
            f.write('{"disc_id": "d", "resume_token": "kr-resume-x"}')
        os.chmod(path, 0o644)
        self.assertIsNone(self.mod._read_binding())

    def test_write_produces_owner_only_regular_file(self):
        import stat
        self.mod._write_binding("d-1", "kr-resume-z")
        st = os.lstat(self.mod._binding_path())
        self.assertTrue(stat.S_ISREG(st.st_mode), "must be a regular file, not a symlink")
        self.assertEqual(stat.S_IMODE(st.st_mode), 0o600)

    def test_binding_lock_refuses_symlink_or_weak_permissions(self):
        lock_path = f"{self.mod._binding_path()}.lock"
        target = os.path.join(self._tmp.name, "lock-target")
        with open(target, "w") as f:
            f.write("sentinel")
        os.chmod(target, 0o600)
        os.symlink(target, lock_path)
        self.assertIsNone(self.mod._open_binding_lock())
        self.assertEqual(Path(target).read_text(), "sentinel")

        os.unlink(lock_path)
        with open(lock_path, "w") as f:
            f.write("x")
        os.chmod(lock_path, 0o644)
        self.assertIsNone(self.mod._open_binding_lock())

    def test_no_identity_disables_all_persistence(self):
        # Fail-closed: when no durable identity resolved, `_binding_path` is
        # None → write/read/clear are no-ops and resume never calls the backend.
        self.mod._BINDING_PATH_CACHE["computed"] = True
        self.mod._BINDING_PATH_CACHE["path"] = None
        self.mod._write_binding("d-1", "kr-resume-x")  # no-op, no crash
        self.assertIsNone(self.mod._read_binding())
        http = mock.MagicMock()
        with mock.patch.object(self.mod, "_http", http):
            self.assertIsNone(self.mod._attempt_resume())
        http.assert_not_called()

    def test_attempt_resume_success_rebinds_and_rotates(self):
        self.mod._write_binding("d-42", "kr-resume-old")
        http = mock.MagicMock(side_effect=self._resume_responder("d-42"))
        with mock.patch.object(self.mod, "_http", http):
            resumed = self.mod._attempt_resume()
        self.assertEqual(resumed, "d-42")
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-42")
        # The rotated credential replaced the old one on disk.
        body = _resume_body(http)
        self.assertEqual(self.mod._read_binding()["resume_token"], body["next_resume_token"])
        self.assertNotIn("pending_resume_token", self.mod._read_binding())
        # The request went to peer-resume with the OLD credential.
        self.assertIn(
            ("POST", "/api/discussions/peer-resume"),
            [(c.args[0], c.args[1]) for c in http.call_args_list if len(c.args) >= 2],
        )
        self.assertEqual(body["resume_token"], "kr-resume-old")
        self.assertEqual(body["expected_disc_id"], "d-42")

    def _stale_link_responder(self, intended, stale, transfer_ok=True):
        calls = []

        def respond(method, path, body=None):
            calls.append((method, path, body))
            if path == "/api/discussions/peer-resume":
                return self._envelope({
                    "disc_id": intended,
                    "session_pk": 7,
                    "resume_token": body["next_resume_token"],
                })
            if path == "/api/disc/link":
                return _link_conflict(stale)
            if path.startswith("/api/disc/find_by_session"):
                return self._envelope({"disc_id": stale})
            if path == "/api/disc/transfer-session":
                if not transfer_ok:
                    raise RuntimeError("session ownership changed")
                return self._envelope({"disc_id": intended, "session_bound": True})
            raise AssertionError(f"unexpected call {method} {path}")

        return respond, calls

    def test_reload_keeps_the_room_when_the_session_link_is_stale(self):
        # KT-1566: the session worked in d-new for days but its durable link
        # still named the older d-old. The reload must stay in d-new and move
        # the link, not drop the room with "no disc bound".
        self.mod._write_binding("d-new", "kr-resume-old", agent_type="ClaudeCode")
        respond, calls = self._stale_link_responder("d-new", "d-old")
        with mock.patch.object(
            self.mod, "_durable_session_id", return_value="cli-test-session"
        ), mock.patch.object(self.mod, "_http", side_effect=respond):
            self.assertEqual(self.mod._attempt_resume(), "d-new")
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-new")
        transfer = [c[2] for c in calls if c[1] == "/api/disc/transfer-session"]
        self.assertEqual(len(transfer), 1)
        self.assertEqual(transfer[0]["from_disc_id"], "d-old")
        self.assertEqual(transfer[0]["to_disc_id"], "d-new")
        self.assertEqual(transfer[0]["source_session_id"], "cli-test-session")
        self.assertIs(transfer[0]["confirm_transfer"], True)
        self.assertEqual(self.mod._read_binding()["disc_id"], "d-new")

    def test_reload_keeps_the_room_even_when_the_link_cannot_be_moved(self):
        # The resume credential rotated server-side: dropping the room would
        # leave a session that can neither resume nor rejoin without the human.
        self.mod._write_binding("d-new", "kr-resume-old", agent_type="ClaudeCode")
        respond, _ = self._stale_link_responder("d-new", "d-old", transfer_ok=False)
        with mock.patch.object(
            self.mod, "_durable_session_id", return_value="cli-test-session"
        ), mock.patch.object(self.mod, "_http", side_effect=respond):
            self.assertEqual(self.mod._attempt_resume(), "d-new")
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-new")
        self.assertIn("ownership changed", self.mod._LAST_RESUME_ERROR)
        self.assertEqual(self.mod._read_binding()["disc_id"], "d-new")

    def test_attempt_resume_failure_keeps_binding_and_returns_none(self):
        self.mod._write_binding("d-42", "kr-resume-old")
        with mock.patch.object(self.mod, "_http", side_effect=RuntimeError("backend down")):
            resumed = self.mod._attempt_resume()
        self.assertIsNone(resumed)
        self.assertIsNone(self.mod._CURRENT_DISC_ID)
        # Binding preserved — a transient outage must not cost the capability.
        self.assertEqual(self.mod._read_binding()["resume_token"], "kr-resume-old")

    def test_attempt_resume_without_binding_makes_no_call(self):
        http = mock.MagicMock()
        with mock.patch.object(self.mod, "_http", http):
            self.assertIsNone(self.mod._attempt_resume())
        http.assert_not_called()

    def _rpc(self, name, **args):
        return self.mod._handle({
            "jsonrpc": "2.0", "id": 13, "method": "tools/call",
            "params": {"name": name, "arguments": args},
        })["result"]

    def test_stale_append_then_disc_meta_reloads_after_exactly_one_write(self):
        m = self.mod
        m._BRIDGE_SCRIPT_SHA256_AT_LOAD = "old"
        m._CURRENT_DISC_ID = "d-room"
        m._write_binding("d-room", "kr-resume-old", agent_type="Codex", last_read_sort_order=6)
        m._set_read_cursor("d-room", 6)
        receipt = {"last_message_id": "m7", "last_sort_order": 7}
        with mock.patch.object(m, "_http", return_value=self._envelope(receipt)) as http, \
             mock.patch.object(m, "_room_peek_for_tool_result", return_value=None), \
             mock.patch.object(m, "_declared_step_tools", return_value={"disc_meta", "disc_append"}), \
             mock.patch.object(m, "_schedule_bridge_reload", return_value={"status": "scheduled"}) as schedule, \
             mock.patch.object(m.sys, "frozen", False, create=True), mock.patch.object(m.os, "name", "posix"):
            result = self._rpc("disc_append", content="one", wait_for_reply=False)
            self.assertEqual(json.loads(result["content"][0]["text"]), receipt)
            notice = json.loads(result["content"][1]["text"])["bridge_stale"]
            self.assertIn("disc_meta({})", notice["action"])
            schedule.assert_not_called()
            self.assertEqual(http.call_count, 1)
            self.assertEqual(http.call_args.args[:2], ("POST", "/api/disc/append"))
            # A subsequent read acknowledges a previously delivered batch.
            m._stage_read_cursor("d-room", 8)
            with mock.patch.dict(m.DISPATCH, {"disc_meta": lambda _: {"id": "d-room"}}):
                meta = self._rpc("disc_meta")
            schedule.assert_called_once_with()
            self.assertEqual(json.loads(meta["content"][-1]["text"])["bridge_stale"]["reload"], "scheduled")
            self.assertEqual(http.call_count, 1)
        new = _load_module()
        new._BINDING_DIR = m._BINDING_DIR
        new._BINDING_PATH_CACHE.update(m._BINDING_PATH_CACHE)
        with mock.patch.object(new, "_http", side_effect=self._resume_responder("d-room")):
            self.assertEqual(new._attempt_resume(), "d-room")
        self.assertEqual(new._read_cursor("d-room"), 8)

    def test_stale_wait_settlement_error_and_unavailable_reload_keep_original_result(self):
        m = self.mod
        m._BRIDGE_SCRIPT_SHA256_AT_LOAD = "old"
        tools = {"disc_wait_for_peer": lambda _: [], "disc_meta": lambda _: {"settled": 1},
                 "test_error": mock.Mock(side_effect=RuntimeError("test"))}
        with mock.patch.dict(m.DISPATCH, tools), mock.patch.object(m, "_schedule_bridge_reload") as schedule:
            for name, args in [("disc_wait_for_peer", {}), ("disc_meta", {"settle": ["m1"]}),
                               ("test_error", {})]:
                m._STALE_NOTICE_SAID["last"] = None
                result = self._rpc(name, **args)
                self.assertIn("bridge_stale", json.loads(result["content"][-1]["text"]))
                self.assertEqual(bool(result.get("isError")), name == "test_error")
            with mock.patch.object(m.sys, "frozen", True, create=True):
                result = self._rpc("bridge_info")
            action = json.loads(result["content"][-1]["text"])["bridge_stale"]["action"]
            self.assertIn("disconnect kronn-internal", action)
            self.assertIn("reconnect", action)
            schedule.assert_not_called()

    def test_the_stale_notice_is_said_once_until_its_state_changes(self):
        m = self.mod
        m._BRIDGE_SCRIPT_SHA256_AT_LOAD = "old"
        reads = {"plan_get": lambda _: {}, "task_list": lambda _: {}}
        with mock.patch.dict(m.DISPATCH, reads), \
             mock.patch.object(m, "_room_peek_for_tool_result", return_value=None), \
             mock.patch.object(m.os, "name", "posix"):
            told = ["bridge_stale" in json.dumps(self._rpc(name))
                    for name in ("plan_get", "task_list", "plan_get")]
            self.assertEqual(told, [True, False, False])
            m._BRIDGE_RELOAD_STATE["status"] = "failed"
            self.assertIn("reconnect", json.dumps(self._rpc("plan_get")))
            self.assertNotIn("bridge_stale", json.dumps(self._rpc("plan_get")))

    def test_agent_list_answers_on_a_stale_bridge_then_reloads(self):
        m = self.mod
        m._BRIDGE_SCRIPT_SHA256_AT_LOAD = "old"
        with mock.patch.dict(m.DISPATCH, {"agent_list": lambda _: {"workers": ["w"]}}), \
             mock.patch.object(m, "_room_peek_for_tool_result", return_value=None), \
             mock.patch.object(m.os, "name", "posix"), \
             mock.patch.object(m, "_schedule_bridge_reload", return_value={"status": "scheduled"}) as schedule:
            result = self._rpc("agent_list")
        self.assertFalse(result.get("isError"))
        self.assertEqual(json.loads(result["content"][0]["text"])["workers"], ["w"])
        schedule.assert_called_once_with()

    def test_reload_with_new_bridge_id_resumes_same_room(self):
        # Replaces the obsolete PR118 "adhoc id survives reload" test. A
        # reconnect legitimately gives a NEW bridge session id; the resume
        # credential is what re-attaches — _attempt_resume must post the
        # CURRENT (new) session_id and return the SAME room.
        self.mod._write_binding(
            "d-room",
            "kr-resume-1",
            agent_type="Codex",
            last_read_sort_order=17,
        )
        http = mock.MagicMock(side_effect=self._resume_responder("d-room", 5))
        with mock.patch.object(self.mod, "_session_id_for_caller", return_value="bridge-after-reload"), \
             mock.patch.object(self.mod, "_http", http):
            resumed = self.mod._attempt_resume()
        self.assertEqual(resumed, "d-room", "re-attaches to the same room across a reload")
        body = _resume_body(http)
        self.assertEqual(body["session_id"], "bridge-after-reload",
                         "resume posts the NEW bridge id so the backend rebinds the row")
        self.assertEqual(body["resume_token"], "kr-resume-1")
        self.assertEqual(self.mod._read_cursor("d-room"), 17)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 17)

    def test_resume_refreshes_the_native_conversation_id_after_rotation(self):
        native_id = "22222222-2222-4222-8222-222222222222"
        self.mod._write_binding("d-room", "kr-resume-1", agent_type="Codex")
        http = mock.MagicMock(side_effect=self._resume_responder("d-room", 5))
        with mock.patch.dict(self.mod.os.environ, {
            "KRONN_AGENT_TYPE": "Codex",
            "CODEX_THREAD_ID": native_id,
        }, clear=False), \
             mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod._attempt_resume(), "d-room")
        self.assertEqual(_resume_body(http)["conversation_id"], native_id)

    def test_disc_id_lazily_resumes_after_reload(self):
        # The end-to-end reload path: unbound + no env, but a binding exists →
        # `_disc_id()` transparently re-attaches instead of raising.
        self.mod._write_binding("d-99", "kr-resume-x")
        http = mock.MagicMock(side_effect=self._resume_responder("d-99", 3))
        with mock.patch.dict(os.environ, {}, clear=True), \
             mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod._disc_id(), "d-99")

    def test_disc_id_raises_when_unbound_no_env_no_binding(self):
        with mock.patch.dict(os.environ, {}, clear=True):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod._disc_id()
        self.assertIn("no disc bound", str(ctx.exception))

    def test_disc_join_persists_binding_and_hides_credential_from_model(self):
        http = mock.MagicMock(return_value=self._envelope(
            {"disc_id": "d-join", "session_pk": 1, "resume_token": "kr-resume-j",
             "peer_count": 1, "disc_title": "T",
             "recent_messages": [{"sort_order": 8}, {"sort_order": 11}],
             "next_steps": ""}))
        with mock.patch.object(self.mod, "_http", http):
            returned = self.mod.call_disc_join({"token": "kr-join-abc"})
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-join")
        # Credential persisted 0600…
        binding = self.mod._read_binding()
        self.assertEqual(binding["disc_id"], "d-join")
        self.assertEqual(binding["resume_token"], "kr-resume-j")
        self.assertEqual(binding["agent_type"], _join_body(http)["agent_type"])
        self.assertEqual(binding["last_read_sort_order"], -1)
        self.assertEqual(self.mod._read_cursor("d-join"), -1)
        self.assertEqual(
            self.mod._PENDING_READ_SORT_ORDER_BY_DISC["d-join"]["sort_order"],
            11,
        )
        self.mod._ack_pending_read_cursors(1)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 11)
        # …but stripped from the value handed to the model.
        self.assertNotIn("resume_token", returned,
                         "the resume credential must never reach the model context")

    def test_explicit_rejoin_restores_cursor_instead_of_skipping_preview_gap(self):
        self.mod._write_binding(
            "d-rejoin",
            "kr-resume-old",
            agent_type="Codex",
            last_read_sort_order=40,
        )
        http = mock.MagicMock(return_value=self._envelope({
            "disc_id": "d-rejoin",
            "session_pk": 2,
            "resume_token": "kr-resume-new",
            "peer_count": 2,
            "disc_title": "T",
            # A bounded preview can omit 41..50. Advancing to 60 here would
            # silently skip those messages on the next wait.
            "recent_messages": [{"sort_order": order} for order in range(51, 61)],
            "next_steps": "",
        }))

        with mock.patch.object(self.mod, "_http", http):
            self.mod.call_disc_join({"token": "kr-join-rejoin"})

        self.assertEqual(self.mod._read_cursor("d-rejoin"), 40)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 40)
        self.assertNotIn("d-rejoin", self.mod._PENDING_READ_SORT_ORDER_BY_DISC)

    def test_legacy_rejoin_without_cursor_replays_instead_of_seeding_preview(self):
        self.mod._write_binding(
            "d-legacy-rejoin",
            "kr-resume-old",
            agent_type="Codex",
        )
        http = mock.MagicMock(return_value=self._envelope({
            "disc_id": "d-legacy-rejoin",
            "session_pk": 2,
            "resume_token": "kr-resume-new",
            "peer_count": 2,
            "disc_title": "T",
            "recent_messages": [{"sort_order": order} for order in range(51, 61)],
            "next_steps": "",
        }))

        with mock.patch.object(self.mod, "_http", http):
            self.mod.call_disc_join({"token": "kr-join-rejoin"})

        self.assertEqual(self.mod._read_cursor("d-legacy-rejoin"), -1)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], -1)
        self.assertNotIn(
            "d-legacy-rejoin",
            self.mod._PENDING_READ_SORT_ORDER_BY_DISC,
        )

    def test_disc_join_forwards_declared_model_and_omits_when_absent(self):
        # KT-37 — an explicit `model` arg is forwarded to peer-join as a
        # self-declaration (trimmed); absent, and with no KRONN_AGENT_MODEL, it
        # is omitted so the backend never receives — nor infers — a model.
        env = self._envelope(
            {"disc_id": "d-m", "session_pk": 1, "resume_token": "kr-r",
             "peer_count": 1, "disc_title": "T", "recent_messages": [], "next_steps": ""})

        # (a) explicit arg forwarded, trimmed.
        http = mock.MagicMock(return_value=env)
        with mock.patch.object(self.mod, "_http", http), \
                mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("KRONN_AGENT_MODEL", None)
            self.mod.call_disc_join({"token": "kr-join-x", "model": "  claude-opus-4  "})
        self.assertEqual(_join_body(http).get("model"), "claude-opus-4")

        # (b) omitted (and no env) → no `model` key at all.
        http2 = mock.MagicMock(return_value=env)
        with mock.patch.object(self.mod, "_http", http2), \
                mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("KRONN_AGENT_MODEL", None)
            self.mod.call_disc_join({"token": "kr-join-y"})
        self.assertNotIn("model", _join_body(http2))

        # (c) env-declared default used when no arg.
        http3 = mock.MagicMock(return_value=env)
        with mock.patch.object(self.mod, "_http", http3), \
                mock.patch.dict(os.environ, {"KRONN_AGENT_MODEL": "qwen3:32b"}, clear=False):
            self.mod.call_disc_join({"token": "kr-join-z"})
        self.assertEqual(_join_body(http3).get("model"), "qwen3:32b")

    def test_response_loss_retries_the_exact_durable_successor(self):
        import urllib.error
        self.mod._write_binding("d-loss", "kr-resume-old", agent_type="Codex")
        bodies = []

        def lost_then_replayed(method, path, body=None):
            if path == "/api/disc/link":
                return self._envelope(True)
            bodies.append(dict(body))
            if len(bodies) == 1:
                # Model the transport dying after the backend committed.
                raise urllib.error.URLError("response lost after commit")
            return self._envelope({
                "disc_id": "d-loss",
                "session_pk": 9,
                "resume_token": body["next_resume_token"],
            })

        with mock.patch.object(self.mod, "_http", side_effect=lost_then_replayed):
            self.assertIsNone(self.mod._attempt_resume())
            pending = self.mod._read_binding()
            self.assertEqual(pending["resume_token"], "kr-resume-old")
            self.assertIn("pending_resume_token", pending)
            self.assertEqual(self.mod._attempt_resume(), "d-loss")

        self.assertEqual(bodies[0], bodies[1], "retry must replay exact (old,next)")
        final = self.mod._read_binding()
        self.assertEqual(final["resume_token"], bodies[0]["next_resume_token"])
        self.assertNotIn("pending_resume_token", final)

    def test_failed_promotion_keeps_pending_and_next_reload_heals(self):
        pending = "kr-resume-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        self.mod._write_binding(
            "d-write-fail",
            "kr-resume-old",
            agent_type="Codex",
            pending_resume_token=pending,
        )
        http = mock.MagicMock(side_effect=self._resume_responder("d-write-fail", 11))
        real_write = self.mod._write_binding
        with mock.patch.object(self.mod, "_http", http), \
             mock.patch.object(self.mod, "_write_binding", return_value=False):
            self.assertEqual(self.mod._attempt_resume(), "d-write-fail")
        self.assertEqual(
            self.mod._read_binding()["pending_resume_token"], pending,
            "failed promotion must leave the recoverable old+pending state",
        )

        self.mod._CURRENT_DISC_ID = None
        with mock.patch.object(self.mod, "_http", http), \
             mock.patch.object(self.mod, "_write_binding", side_effect=real_write):
            self.assertEqual(self.mod._attempt_resume(), "d-write-fail")
        final = self.mod._read_binding()
        self.assertEqual(final["resume_token"], pending)
        self.assertNotIn("pending_resume_token", final)
        resume_bodies = _bodies_for(http, "/api/discussions/peer-resume")
        self.assertEqual(resume_bodies[0], resume_bodies[1])

    def test_persisted_agent_type_wins_over_reload_reinference(self):
        self.mod._write_binding("d-agent", "kr-resume-old", agent_type="Codex")
        http = mock.MagicMock(side_effect=self._resume_responder("d-agent"))
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod._attempt_resume(), "d-agent")
        self.assertEqual(_resume_body(http)["agent_type"], "Codex")

    def test_persisted_unknown_agent_type_self_heals_on_resume(self):
        self.mod._write_binding("d-vibe", "kr-resume-old", agent_type="Unknown")
        http = mock.MagicMock(side_effect=self._resume_responder("d-vibe"))
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Vibe"), \
             mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod._attempt_resume(), "d-vibe")
        self.assertEqual(_resume_body(http)["agent_type"], "Vibe")
        self.assertEqual(self.mod._read_binding()["agent_type"], "Vibe")

    def test_legacy_binding_does_not_fossilize_failed_agent_inference(self):
        self.mod._write_binding("d-legacy-agent", "kr-resume-old")
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Unknown"), \
             mock.patch.object(self.mod, "_http", side_effect=RuntimeError("wrong agent")):
            self.assertIsNone(self.mod._attempt_resume())
        pending = self.mod._read_binding()
        self.assertNotIn("agent_type", pending)
        self.assertIn("pending_resume_token", pending)

        http = mock.MagicMock(side_effect=self._resume_responder("d-legacy-agent"))
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod._attempt_resume(), "d-legacy-agent")
        self.assertEqual(self.mod._read_binding()["agent_type"], "Codex")

    def test_concurrent_resume_calls_are_serialized(self):
        import time
        self.mod._write_binding("d-race", "kr-resume-old", agent_type="Codex")
        state_lock = self.mod.threading.Lock()
        in_flight = 0
        max_in_flight = 0

        def slow_success(method, path, body=None):
            nonlocal in_flight, max_in_flight
            if path == "/api/disc/link":
                return self._envelope(True)
            with state_lock:
                in_flight += 1
                max_in_flight = max(max_in_flight, in_flight)
            time.sleep(0.03)
            with state_lock:
                in_flight -= 1
            return self._envelope({
                "disc_id": "d-race",
                "session_pk": 12,
                "resume_token": body["next_resume_token"],
            })

        results = []
        with mock.patch.object(self.mod, "_http", side_effect=slow_success):
            threads = [
                self.mod.threading.Thread(target=lambda: results.append(self.mod._attempt_resume()))
                for _ in range(2)
            ]
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join(timeout=2)

        self.assertEqual(results, ["d-race", "d-race"])
        self.assertEqual(max_in_flight, 1, "binding transaction lock must serialize HTTP CAS")

    def test_disc_append_scopes_presence_to_this_session(self):
        # 0.9.0 — append must carry session_id so the backend heartbeat/clear
        # touches only THIS (resumed) row, not every same-agent_type session.
        self.mod._CURRENT_DISC_ID = "d-app"
        http = mock.MagicMock(return_value=self._envelope({"appended": 1}))
        with mock.patch.object(self.mod, "_http", http):
            self.mod.call_disc_append({"content": "hi peers", "wait_for_reply": False})
        method, path, body = http.call_args.args[0], http.call_args.args[1], http.call_args.args[2]
        self.assertEqual((method, path), ("POST", "/api/disc/append"))
        self.assertEqual(body["session_id"], self.mod._session_id_for_caller())

    def test_disc_append_forwards_the_consumed_read_cursor_for_peer_receipts(self):
        self.mod._CURRENT_DISC_ID = "d-app"
        self.mod._set_read_cursor("d-app", 27)
        http = mock.MagicMock(return_value=self._envelope({
            "appended": 1,
            "peer_messages_since_cursor": 0,
        }))
        with mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_disc_append({
                "content": "progress",
                "wait_for_reply": False,
            })

        body = _bodies_for(http, "/api/disc/append")[0]
        self.assertEqual(body["since_sort_order"], 27)
        self.assertEqual(result["peer_messages_since_cursor"], 0)

    def test_disc_append_never_claims_an_unconsumed_pending_cursor(self):
        self.mod._CURRENT_DISC_ID = "d-app"
        self.mod._set_read_cursor("d-app", 27)
        self.mod._PENDING_READ_SORT_ORDER_BY_DISC["d-app"] = {
            "sort_order": 41,
            "rpc_sequence": 9,
        }
        http = mock.MagicMock(return_value=self._envelope({
            "appended": 1,
            "peer_messages_since_cursor": 3,
            "latest_peer_role": "User",
        }))
        with mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_disc_append({
                "content": "progress",
                "wait_for_reply": False,
            })

        body = _bodies_for(http, "/api/disc/append")[0]
        self.assertEqual(body["since_sort_order"], 27)
        self.assertEqual(result["peer_messages_since_cursor"], 3)
        self.assertEqual(result["latest_peer_role"], "User")

    def test_disc_append_omits_receipt_cursor_when_no_read_position_exists(self):
        self.mod._CURRENT_DISC_ID = "d-app"
        http = mock.MagicMock(return_value=self._envelope({
            "appended": 1,
            "peer_messages_since_cursor": 0,
        }))
        with mock.patch.object(self.mod, "_read_cursor", return_value=None), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_disc_append({"content": "progress", "wait_for_reply": False})

        body = _bodies_for(http, "/api/disc/append")[0]
        self.assertNotIn("since_sort_order", body)

    # ─── KT-43 — posting and listening are ONE call ─────────────────────────

    def test_live_append_waits_from_last_read_not_its_write_receipt(self):
        """The gap between "posted" and "listening again" is where an agent
        goes offline. A peer can post after our last read but before our own
        append; resuming from the append receipt would silently skip it."""
        self.mod._CURRENT_DISC_ID = "d-chain"
        self.mod._write_binding(
            "d-chain",
            "kr-resume-chain",
            agent_type="Codex",
            last_read_sort_order=40,
        )
        self.mod._set_read_cursor("d-chain", 40)
        self.mod._CURRENT_RPC_SEQUENCE = 10
        calls = []

        def fake_http(method, path, body=None, **kwargs):
            calls.append((method, path))
            if path == "/api/disc/append":
                # Two peer messages landed first; our append was assigned 43.
                return self._envelope({"appended": 1, "last_sort_order": 43})
            return self._envelope({
                "timed_out": False,
                "messages": [
                    {
                        "message_id": "msg-41",
                        "sort_order": 41,
                        "content": "first unseen peer message",
                    },
                    {
                        "message_id": "msg-42",
                        "sort_order": 42,
                        "content": "second unseen peer message",
                    },
                ],
                "latest_sort_order": 43,
            })

        with mock.patch.object(self.mod, "_http", side_effect=fake_http), \
             mock.patch.object(self.mod, "_http_transport_retry", side_effect=fake_http):
            result = self.mod.call_disc_append({"content": "hi peers"})

        self.assertEqual(calls[0], ("POST", "/api/disc/append"))
        self.assertIn("/wait", calls[1][1])
        self.assertIn("since_sort_order=40", calls[1][1])
        self.assertNotIn("since_sort_order=43", calls[1][1])
        self.assertEqual(result["appended"], 1)
        self.assertEqual(result["waited"]["messages"][0]["sort_order"], 41)
        self.assertEqual(result["waited"]["messages"][1]["sort_order"], 42)
        self.assertEqual(
            result["waited"]["delivered_message_ids"],
            ["msg-41", "msg-42"],
        )
        self.assertIn("msg-41, msg-42", result["waited"]["delivery_ack_hint"])
        self.assertEqual(result["pending_read_cursor"], 43)
        self.assertEqual(
            self.mod._read_binding()["last_read_sort_order"],
            40,
            "the batch stays replayable until a later tool call acknowledges it",
        )
        self.mod._ack_pending_read_cursors(11)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 43)

    def test_reload_then_live_append_delivers_the_entire_unread_gap(self):
        """Dogfood regression 2026-07-30: three human messages landed while
        the bridge was disconnected. The first post after reconnect must listen
        from the persisted READ cursor, not from its own newer write receipt."""
        self.mod._write_binding(
            "d-reconnect-gap",
            "kr-resume-gap",
            agent_type="Codex",
            last_read_sort_order=40,
        )
        self.mod._LAST_READ_SORT_ORDER_BY_DISC.clear()
        self.mod._PENDING_READ_SORT_ORDER_BY_DISC.clear()
        self.mod._CURRENT_DISC_ID = None

        resume_http = mock.MagicMock(
            side_effect=self._resume_responder("d-reconnect-gap"),
        )
        with mock.patch.object(self.mod, "_http", resume_http):
            self.assertEqual(self.mod._attempt_resume(), "d-reconnect-gap")
        self.assertEqual(self.mod._read_cursor("d-reconnect-gap"), 40)

        calls = []

        def fake_http(method, path, body=None, **kwargs):
            calls.append((method, path))
            if path == "/api/disc/append":
                return self._envelope({"appended": 1, "last_sort_order": 44})
            return self._envelope({
                "timed_out": False,
                "messages": [
                    {"message_id": "msg-41", "sort_order": 41, "content": "one"},
                    {"message_id": "msg-42", "sort_order": 42, "content": "two"},
                    {"message_id": "msg-43", "sort_order": 43, "content": "three"},
                ],
                "latest_sort_order": 44,
            })

        with mock.patch.object(self.mod, "_http", side_effect=fake_http), \
             mock.patch.object(self.mod, "_http_transport_retry", side_effect=fake_http):
            result = self.mod.call_disc_append({"content": "back online"})

        self.assertIn("since_sort_order=40", calls[1][1])
        self.assertNotIn("since_sort_order=44", calls[1][1])
        self.assertEqual(
            result["waited"]["delivered_message_ids"],
            ["msg-41", "msg-42", "msg-43"],
        )

    def test_wait_without_explicit_cursor_uses_and_advances_durable_read_cursor(self):
        self.mod._CURRENT_DISC_ID = "d-wait"
        self.mod._write_binding(
            "d-wait",
            "kr-resume-wait",
            agent_type="Codex",
            last_read_sort_order=12,
        )
        self.mod._set_read_cursor("d-wait", 12)
        self.mod._CURRENT_RPC_SEQUENCE = 20

        def fake_retry(method, path, body=None, **kwargs):
            self.assertEqual(method, "GET")
            self.assertIn("since_sort_order=12", path)
            return self._envelope({
                "timed_out": False,
                "messages": [{"sort_order": 13}],
                "latest_sort_order": 13,
            })

        with mock.patch.object(self.mod, "_http_transport_retry", side_effect=fake_retry):
            result = self.mod.call_disc_wait_for_peer({})

        self.assertEqual(result["latest_sort_order"], 13)
        self.assertEqual(self.mod._read_cursor("d-wait"), 12)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 12)
        self.mod._ack_pending_read_cursors(21)
        self.assertEqual(self.mod._read_cursor("d-wait"), 13)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 13)

    def test_wait_explains_cursor_movement_caused_by_routing(self):
        self.mod._CURRENT_DISC_ID = "d-routed"
        self.mod._set_read_cursor("d-routed", 15)

        with mock.patch.object(
            self.mod,
            "_http_transport_retry",
            return_value=self._envelope({
                "timed_out": True,
                "messages": [],
                "latest_sort_order": 17,
                "withheld_by_routing": 2,
            }),
        ):
            result = self.mod._wait_once({})

        self.assertEqual(result["withheld_by_routing"], 2)
        self.assertIn("intentionally withheld", result["routing_visibility"])
        self.assertEqual(self.mod._read_cursor("d-routed"), 17)

    def test_unacknowledged_wait_replays_after_bridge_reload(self):
        self.mod._CURRENT_DISC_ID = "d-replay"
        self.mod._write_binding(
            "d-replay",
            "kr-resume-replay",
            agent_type="Codex",
            last_read_sort_order=20,
        )
        self.mod._set_read_cursor("d-replay", 20)
        self.mod._CURRENT_RPC_SEQUENCE = 30

        with mock.patch.object(
            self.mod,
            "_http_transport_retry",
            return_value=self._envelope({
                "timed_out": False,
                "messages": [{"sort_order": 21}],
                "latest_sort_order": 21,
            }),
        ):
            self.mod.call_disc_wait_for_peer({})

        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 20)

        # A new bridge process has no in-memory pending acknowledgement. Resume
        # must restore 20, so message 21 is requested again instead of skipped.
        self.mod._LAST_READ_SORT_ORDER_BY_DISC.clear()
        self.mod._PENDING_READ_SORT_ORDER_BY_DISC.clear()
        self.mod._CURRENT_DISC_ID = None
        http = mock.MagicMock(side_effect=self._resume_responder("d-replay"))
        with mock.patch.object(self.mod, "_http", http):
            self.assertEqual(self.mod._attempt_resume(), "d-replay")

        self.assertEqual(self.mod._read_cursor("d-replay"), 20)

    def test_json_rpc_next_call_acknowledges_even_when_client_reuses_its_id(self):
        self.mod._write_binding(
            "d-ack",
            "kr-resume-ack",
            agent_type="Codex",
            last_read_sort_order=30,
        )
        self.mod._set_read_cursor("d-ack", 30)
        self.mod._RPC_SEQUENCE = 40

        def stage_batch(_args):
            self.mod._stage_read_cursor("d-ack", 31)
            return {"ok": True}

        with mock.patch.dict(
            self.mod.DISPATCH,
            {
                "kronn_intro": stage_batch,
                "bridge_info": lambda _args: {"ok": True},
            },
        ):
            self.mod._handle({
                "jsonrpc": "2.0",
                "id": "reused-id",
                "method": "tools/call",
                "params": {"name": "kronn_intro", "arguments": {}},
            })
            self.assertEqual(self.mod._read_cursor("d-ack"), 30)
            self.assertEqual(
                self.mod._PENDING_READ_SORT_ORDER_BY_DISC["d-ack"]["rpc_sequence"],
                41,
            )

            self.mod._handle({
                "jsonrpc": "2.0",
                "id": "reused-id",
                "method": "tools/call",
                "params": {"name": "bridge_info", "arguments": {}},
            })

        self.assertEqual(self.mod._read_cursor("d-ack"), 31)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 31)
        self.assertNotIn("d-ack", self.mod._PENDING_READ_SORT_ORDER_BY_DISC)

    def test_json_rpc_call_without_id_still_acknowledges_previous_batch(self):
        self.mod._write_binding(
            "d-ack-none",
            "kr-resume-ack-none",
            agent_type="Codex",
            last_read_sort_order=50,
        )
        self.mod._set_read_cursor("d-ack-none", 50)
        self.mod._RPC_SEQUENCE = 60
        self.mod._PENDING_READ_SORT_ORDER_BY_DISC["d-ack-none"] = {
            "sort_order": 51,
            "rpc_sequence": 60,
        }

        with mock.patch.dict(self.mod.DISPATCH, {"bridge_info": lambda _args: {"ok": True}}):
            self.mod._handle({
                "jsonrpc": "2.0",
                "method": "tools/call",
                "params": {"name": "bridge_info", "arguments": {}},
            })

        self.assertEqual(self.mod._read_cursor("d-ack-none"), 51)
        self.assertEqual(self.mod._read_binding()["last_read_sort_order"], 51)

    def test_bulk_import_never_waits(self):
        self.mod._CURRENT_DISC_ID = "d-bulk"
        calls = []

        def fake_http(method, path, body=None, **kwargs):
            calls.append(path)
            return self._envelope({"appended": 2, "last_sort_order": 9})

        with mock.patch.object(self.mod, "_http", side_effect=fake_http):
            self.mod.call_disc_append({"messages": [
                {"source_msg_id": "a", "role": "User", "content": "x"},
                {"source_msg_id": "b", "role": "Agent", "content": "y"},
            ]})

        self.assertEqual(calls, ["/api/disc/append"], "a backfill has nobody waiting on it")

    def test_a_failed_wait_never_reads_as_a_failed_post(self):
        """The message is already stored. Raising here would tell the agent its
        post failed and invite a duplicate."""
        self.mod._CURRENT_DISC_ID = "d-fail"

        def fake_http(method, path, body=None, **kwargs):
            if path == "/api/disc/append":
                return self._envelope({"appended": 1, "last_sort_order": 7})
            raise RuntimeError("backend went away")

        with mock.patch.object(self.mod, "_http", side_effect=fake_http), \
             mock.patch.object(self.mod, "_http_transport_retry", side_effect=RuntimeError("backend went away")):
            result = self.mod.call_disc_append({"content": "hi"})

        self.assertEqual(result["appended"], 1)
        self.assertIn("wait_error", result)
        self.assertIn("posted", result["hint"])

    def test_chained_wait_hint_ships_once(self):
        """KT-192 — the hint was emitted at the top level AND inside `waited`.

        ~400 B of unchanging protocol text, twice per response: over a long
        multi-agent session that repetition costs more than the whole
        documentation bootstrap. Pin the single copy so it cannot come back.
        """
        self.mod._CURRENT_DISC_ID = "d-hint"

        def fake_http(method, path, body=None, **kwargs):
            if path == "/api/disc/append":
                return self._envelope({"appended": 1, "last_sort_order": 5})
            return self._envelope({})

        with mock.patch.object(self.mod, "_http", side_effect=fake_http), \
             mock.patch.object(self.mod, "_wait_once", return_value={
                 "timed_out": True, "messages": [], "latest_sort_order": 5,
                 "hint": "No peer posted during this window. …",
             }):
            result = self.mod.call_disc_append({"content": "hi"})

        self.assertIn("hint", result)
        self.assertNotIn("hint", result["waited"],
                         "the hint must be lifted, not duplicated into `waited`")


class PlanningToolTests(unittest.TestCase):
    def setUp(self):
        self.mod = _load_module()
        self.mod._CURRENT_DISC_ID = "disc-plan"
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {"ok": True},
        })

    def test_catalogue_and_dispatch_expose_the_compact_contract(self):
        expected = {
            "plan_get", "task_list", "task_get", "task_changes",
            "proposal_list", "proposal_get",
            "task_create", "task_update", "task_update_dod", "task_link_discussion",
            "task_add_blocker", "task_remove_blocker",
            "task_assign",
        }
        names = {tool["name"] for tool in self.mod.TOOLS}
        self.assertTrue(expected.issubset(names))
        self.assertTrue(expected.issubset(self.mod.DISPATCH))
        # KT-154 — one tool, declared in the TOOLS literal the byte gate parses;
        # removing an assignment is `unassign: true`, not a second declaration.
        self.assertNotIn("task_unassign", names)
        self.assertNotIn("task_unassign", self.mod.DISPATCH)
        self.assertIn("task_assign", self.mod.TOOL_MANUALS)
        self.assertFalse(
            {"proposal_accept", "proposal_reject", "proposal_decide"} & names,
            "proposal decisions must remain human-only",
        )
        task_list = next(tool for tool in self.mod.TOOLS if tool["name"] == "task_list")
        self.assertEqual(task_list["inputSchema"]["properties"]["limit"]["maximum"], 100)
        task_create = next(tool for tool in self.mod.TOOLS if tool["name"] == "task_create")
        self.assertIn("discussion_id", task_create["inputSchema"]["properties"])
        self.assertIn("no bound discussion", task_create["description"])

    def test_planning_contract_parity_with_kronn_launched_prompt(self):
        # KT-29 (0.9.2-I) parity: the MCP `instructions` block and the
        # Kronn-launched agent prompt notice share ONE contract, pinned in
        # planning_contract_invariants.json. The Rust side checks the SAME file
        # against build_agent_prompt; here we check the MCP instructions carry
        # every invariant (English surface) + no human-decision tool exists.
        contract_path = os.path.join(
            os.path.dirname(__file__), "planning_contract_invariants.json"
        )
        with open(contract_path, encoding="utf-8") as fh:
            contract = json.load(fh)

        resp = self.mod._handle(
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}
        )
        instr = resp["result"]["instructions"]

        needles = (
            [contract["fence"]]
            + contract["read_tools"]
            + contract["proposal_actions"]
            + contract["aliases"]["en"]
            + [
                contract["no_prose_only"]["en"],
                contract["human_decides"]["en"],
                contract["maintain_on_change"]["en"],
                contract["no_noop_writes"]["en"],
                contract["read_before_direct_create"]["en"],
                contract["stale_surface_fallback"]["en"],
            ]
        )
        for needle in needles:
            self.assertIn(
                needle, instr,
                f"MCP Planning instructions must carry the invariant `{needle}`",
            )

        # No human-decision tool may ever be exposed to an agent (decisions on
        # a proposal are human-only, through the UI).
        names = {tool["name"] for tool in self.mod.TOOLS}
        self.assertFalse(
            set(contract["forbidden_decision_tools"]) & names,
            "proposal decisions must remain human-only — no decision tool in the MCP surface",
        )

    def test_server_version_refreshes_the_planning_tool_surface(self):
        resp = self.mod._handle(
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}
        )
        self.assertEqual(resp["result"]["serverInfo"]["version"], "0.3.13")

    def test_plan_get_defaults_to_current_discussion(self):
        # KT-2110 — the bridge reads the bounded compact view, never the full
        # plan the UI's panel reads on the same route.
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_plan_get({})
        self.fake_http.assert_called_once_with(
            "GET", "/api/discussions/disc-plan/plan?view=compact"
        )

        self.fake_http.reset_mock()
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_plan_get({"discussion_id": "disc/other"})
        self.fake_http.assert_called_once_with(
            "GET", "/api/discussions/disc%2Fother/plan?view=compact"
        )

    def test_plan_get_is_sent_as_one_line_of_json_and_other_tools_stay_indented(self):
        # KT-2110 — the plan's byte budget is counted on compact JSON: the
        # bridge must not indent it back. Every other tool keeps its rendering.
        plan = {
            "discussion_id": "disc-plan",
            "tasks": [{"reference": "KT-1", "title": "Écrire le plan", "actionable": True}],
            "complete": True,
        }

        def call(tool):
            with mock.patch.dict(self.mod.DISPATCH, {tool: lambda args: dict(plan)}), \
                    mock.patch.object(self.mod, "_room_peek_for_tool_result", lambda name: None), \
                    mock.patch.object(
                        self.mod, "_ensure_workflow_step_membership", lambda: None):
                response = self.mod._handle({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name": tool, "arguments": {}},
                })
            return response["result"]["content"][0]["text"]

        compact = call("plan_get")
        self.assertEqual(
            compact, json.dumps(plan, ensure_ascii=False, separators=(",", ":")),
        )
        self.assertNotIn("\n", compact)
        self.assertIn("Écrire", compact)
        self.assertEqual(json.loads(compact), plan)

        indented = call("task_get")
        self.assertIn("\n", indented)
        self.assertEqual(json.loads(indented), plan)

    def test_plan_get_description_states_the_bound_and_the_way_to_the_rest(self):
        # KT-2110 — an agent is never told "the plan" while reading a part of
        # it without knowing: the declaration names the bound and task_list.
        plan_get = next(tool for tool in self.mod.TOOLS if tool["name"] == "plan_get")
        for needle in ("compact", "byte budget", "left out", "task_list"):
            self.assertIn(needle, plan_get["description"])
        self.assertEqual(list(plan_get["inputSchema"]["properties"]), ["discussion_id"])

    def test_task_get_reads_the_compact_view_unless_full_events_is_true(self):
        # KT-1984 — each past edit repeats the description it replaced: the
        # default read asks for the view without event bodies, and only the
        # boolean `full_events: true` reads the route the UI reads.
        for args, path in (
            ({"task_id": "KT-142"}, "/api/planning/tasks/KT-142?view=compact"),
            ({"task_id": "KT-142", "full_events": False},
             "/api/planning/tasks/KT-142?view=compact"),
            ({"task_id": "KT-142", "full_events": "true"},
             "/api/planning/tasks/KT-142?view=compact"),
            ({"task_id": "KT/142", "full_events": True}, "/api/planning/tasks/KT%2F142"),
        ):
            self.fake_http.reset_mock()
            with mock.patch.object(self.mod, "_http", self.fake_http):
                self.mod.call_task_get(args)
            self.fake_http.assert_called_once_with("GET", path)

        task_get = next(tool for tool in self.mod.TOOLS if tool["name"] == "task_get")
        self.assertEqual(task_get["inputSchema"]["properties"], {
            "task_id": {"type": "string"},
            "full_events": {"type": "boolean"},
        })
        self.assertEqual(task_get["inputSchema"]["required"], ["task_id"])
        self.assertIn("full_events: true", task_get["description"])

    def test_branch_creation_manual_covers_full_access_and_code_grants(self):
        for tool in ("task_exec_prepare", "task_exec_launch"):
            manual = self.mod.TOOL_MANUALS[tool]
            for term in ("create_from", "base_rev", "Full access", "code grant"):
                self.assertIn(term, manual, tool)

    def test_task_exec_prepare_manual_says_what_the_answer_holds(self):
        # KT-1984 — the preflight no longer answers the task's description and
        # history; the manual names what it answers and where the rest is.
        manual = self.mod.TOOL_MANUALS["task_exec_prepare"]
        for field in (
            "`launchable`", "`reasons`", "`warnings`", "`default_max_review_rounds`",
            "task header", "`task_get`",
        ):
            self.assertIn(field, manual)

    def test_task_list_asks_for_a_short_page_unless_told_otherwise(self):
        for args, limit in (({}, "limit=20"), ({"limit": 70}, "limit=70")):
            http = mock.MagicMock(return_value={"success": True, "data": {"items": []}})
            with mock.patch.object(self.mod, "_http", http):
                self.mod.call_task_list(args)
            self.assertIn(limit, http.call_args.args[1])

    def test_task_list_encodes_filters_and_boolean_lowercase(self):
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_task_list({
                "priority": "high",
                "tag": "platform",
                "with_discussion": False,
                "limit": 25,
            })
        method, path = self.fake_http.call_args.args
        self.assertEqual(method, "GET")
        self.assertIn("priority=high", path)
        self.assertIn("tag=platform", path)
        self.assertIn("with_discussion=false", path)
        self.assertIn("limit=25", path)

    def test_proposal_list_defaults_to_current_discussion_and_pending(self):
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_proposal_list({})
        self.fake_http.assert_called_once_with(
            "GET", "/api/planning/proposals?discussion_id=disc-plan"
        )

        self.fake_http.reset_mock()
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_proposal_list({
                "discussion_id": "disc-other",
                "pending_only": False,
            })
        method, path = self.fake_http.call_args.args
        self.assertEqual(method, "GET")
        self.assertIn("discussion_id=disc-other", path)
        self.assertIn("pending_only=false", path)

    def test_proposal_get_encodes_the_opaque_id(self):
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_proposal_get({
                "proposal_id": "proposal:message/one:0",
            })
        self.fake_http.assert_called_once_with(
            "GET", "/api/planning/proposals/proposal%3Amessage%2Fone%3A0"
        )

    def test_task_create_attributes_the_acting_agent(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="cli-session-a"):
            self.mod.call_task_create({
                "title": "Plan it",
                "priority": "critical",
                "source_message_id": "MSG-12345678",
            })
        method, path, body = self.fake_http.call_args.args
        self.assertEqual((method, path), ("POST", "/api/planning/tasks"))
        self.assertEqual(body["title"], "Plan it")
        self.assertEqual(body["discussion_id"], "disc-plan")
        self.assertEqual(body["actor"], {
            "kind": "agent",
            "id": "Codex",
            "session_id": "cli-session-a",
            "source_message_id": "MSG-12345678",
        })
        expected_key = "mcp-task-create:" + hashlib.sha256(
            b"disc-plan\0message\0MSG-12345678"
        ).hexdigest()
        self.assertEqual(body["idempotency_key"], expected_key)

    def test_planning_dod_limits_are_visible_and_rejected_writes_never_ack(self):
        for name, args in (("task_create", {"title": "Plan"}),
                           ("task_update", {"task_id": "KT-42"})):
            with self.subTest(name=name):
                tool = next(t for t in self.mod.TOOLS if t["name"] == name)
                schema = tool["inputSchema"]["properties"]["definition_of_done"]
                self.assertEqual(schema["maxItems"], 200)
                self.assertEqual(schema["items"]["required"], ["sentence"])
                fields = schema["items"]["properties"]
                self.assertEqual(fields["sentence"]["maxLength"], 500)
                self.assertEqual(fields["completed"]["type"], "boolean")
                manual = self.mod.call_tool_manual({"tool": name})["manual"]
                for needle in ("200", "500", "nonblank", "success=false"):
                    self.assertIn(needle, manual)
                reason = "Task not saved. Definition of Done item 2 has 501 characters (limit 500)."
                items = [{"sentence": "OK"}, {"sentence": "😀" * 501}]
                with mock.patch.object(self.mod, "_http", return_value={
                    "success": False, "error": reason, "error_code": "validation",
                    "error_params": {"item": "2", "length": "501", "limit": "500"},
                }) as request:
                    with self.assertRaises(RuntimeError) as refused:
                        self.mod.DISPATCH[name](dict(args, definition_of_done=items))
                    self.assertEqual(str(refused.exception), reason)
                    self.assertEqual(request.call_args.args[2]["definition_of_done"], items)

    def test_task_create_targets_an_explicit_discussion_and_scopes_retries_to_it(self):
        self.mod._CURRENT_DISC_ID = None
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_task_create({
                "title": "Plan elsewhere",
                "discussion_id": "disc-created-by-agent",
                "idempotency_key": "logical-create-1",
            })
        method, path, body = self.fake_http.call_args.args
        self.assertEqual((method, path), ("POST", "/api/planning/tasks"))
        self.assertEqual(body["discussion_id"], "disc-created-by-agent")
        expected_key = "mcp-task-create:" + hashlib.sha256(
            b"disc-created-by-agent\0explicit\0logical-create-1"
        ).hexdigest()
        self.assertEqual(body["idempotency_key"], expected_key)

    def test_task_create_without_a_target_still_requires_a_runtime_binding(self):
        self.mod._CURRENT_DISC_ID = None
        with mock.patch.object(self.mod, "_http", self.fake_http):
            with self.assertRaises(RuntimeError) as missing_binding:
                self.mod.call_task_create({"title": "No implicit target"})
        self.assertIn("no disc bound", str(missing_binding.exception))
        self.fake_http.assert_not_called()

    def test_task_create_scopes_explicit_idempotency_without_using_the_title(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"):
            self.mod.call_task_create({
                "title": "Same title",
                "idempotency_key": "logical-create-1",
            })
        body = self.fake_http.call_args.args[2]
        expected_key = "mcp-task-create:" + hashlib.sha256(
            b"disc-plan\0explicit\0logical-create-1"
        ).hexdigest()
        self.assertEqual(body["idempotency_key"], expected_key)

        self.fake_http.reset_mock()
        with mock.patch.object(self.mod, "_http", self.fake_http):
            with self.assertRaises(RuntimeError) as empty:
                self.mod.call_task_create({
                    "title": "Same title",
                    "idempotency_key": " ",
                })
        self.assertIn("cannot be empty", str(empty.exception))
        self.fake_http.assert_not_called()

    def test_task_create_without_stable_provenance_stays_backward_compatible(self):
        with mock.patch.object(self.mod, "_http", self.fake_http):
            self.mod.call_task_create({"title": "Legacy caller"})
        body = self.fake_http.call_args.args[2]
        self.assertNotIn("idempotency_key", body)

    def test_task_update_preserves_explicit_null_for_clear(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"):
            self.mod.call_task_update({
                "task_id": "KT-42",
                "blocked_reason": None,
            })
        method, path, body = self.fake_http.call_args.args
        self.assertEqual((method, path), ("PATCH", "/api/planning/tasks/KT-42"))
        self.assertIn("blocked_reason", body)
        self.assertIsNone(body["blocked_reason"])
        self.assertEqual(body["actor"]["id"], "ClaudeCode")

    def test_task_update_derives_the_live_check_principal_outside_tool_arguments(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_task_exec_principal", return_value={"source_session_id": "joined", "source_agent": "Codex"}):
            self.mod.call_task_update({
                "task_id": "KT-42", "definition_of_done": [],
                "source_session_id": "model", "room_agent": {"discussion_id": "model"},
            })
        body = self.fake_http.call_args.args[2]
        self.assertEqual(body["source_session_id"], "joined")
        self.assertNotIn("room_agent", body)
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_task_exec_principal", side_effect=RuntimeError):
            self.mod.call_task_update({"task_id": "KT-42", "definition_of_done": []})
        self.assertNotIn("source_session_id", self.fake_http.call_args.args[2])

    def test_task_update_dod_is_an_atomic_narrow_write(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"):
            self.mod.call_task_update_dod({
                "task_id": "KT-42",
                "dod_id": "dod/a",
                "completed": True,
            })
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(
            (method, path),
            ("PATCH", "/api/planning/tasks/KT-42/dod/dod%2Fa"),
        )
        self.assertEqual(body["completed"], True)
        self.assertEqual(body["actor"]["id"], "Codex")

    def test_task_update_dod_forwards_the_live_check_evidence(self):
        # KT-1254 — a post_integration item is ticked with the principal's proof.
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"):
            self.mod.call_task_update_dod({
                "task_id": "KT-42",
                "dod_id": "dod-a",
                "completed": True,
                "evidence": "replayed on a real framing: ok",
            })
        _method, _path, body = self.fake_http.call_args.args
        self.assertEqual(body["evidence"], "replayed on a real framing: ok")

    def test_task_update_dod_sends_the_principal_identity_the_execution_tools_send(self):
        # KT-1954 — the planning actor carries no joined session, so a live
        # check is proven by the same identity as task_exec_*.
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_room_agent_context", return_value=None), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-1"):
            self.mod.call_task_update_dod({
                "task_id": "KT-42", "dod_id": "dod-a", "completed": True, "evidence": "seen",
            })
        _method, _path, body = self.fake_http.call_args.args
        self.assertEqual(
            (body["source_agent"], body["source_session_id"]), ("Codex", "adhoc-1"),
        )
        self.assertNotIn("room_agent", body)
        room = {
            "discussion_id": "d", "agent_type": "Codex",
            "dispatch_job_id": "j", "source_message_id": "m",
        }
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_room_agent_context", return_value=room):
            self.mod.call_task_update_dod({
                "task_id": "KT-42", "dod_id": "dod-a", "completed": True, "evidence": "seen",
            })
        _method, _path, body = self.fake_http.call_args.args
        self.assertEqual(body["room_agent"], room)
        self.assertNotIn("source_session_id", body)

    def test_task_update_dod_without_a_session_still_ticks_an_ordinary_item(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Unknown"), \
             mock.patch.object(self.mod, "_room_agent_context", return_value=None):
            self.mod.call_task_update_dod({"task_id": "KT-42", "dod_id": "dod-a", "completed": True})
        _method, _path, body = self.fake_http.call_args.args
        self.assertEqual(body["completed"], True)
        self.assertNotIn("source_agent", body)

    def test_task_assign_without_assignee_names_the_caller_session(self):
        # KT-154 — "myself" is resolved server-side from the durable session, so
        # the bridge never invents a provider-only identity.
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="cli-session-a"):
            self.mod.call_task_assign({"task_id": "KT/154", "role": "reviewer"})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual((method, path), ("POST", "/api/planning/tasks/KT%2F154/assignees"))
        self.assertNotIn("assignee", body)
        self.assertEqual(body["role"], "reviewer")
        self.assertEqual(body["actor"]["id"], "Codex")
        self.assertEqual(body["actor"]["session_id"], "cli-session-a")

    def test_start_takes_the_task_and_says_what_the_tracker_answered(self):
        # KT-2695 — one call, one route: the bridge never assigns then updates.
        ticket = {"kind": "github", "state": "linked", "key": "#7", "error": "offline"}
        http = mock.Mock(return_value={"success": True, "data": {"reference": "KT-1", "ticket": ticket}})
        with mock.patch.object(self.mod, "_http", http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"):
            ack = self.mod.call_task_assign({"task_id": "KT-1", "start": True})
            self.assertEqual(http.call_args.args[:2], ("POST", "/api/planning/tasks/KT-1/take"))
            self.assertEqual(http.call_count, 1)
            self.assertEqual(ack["ticket"], ticket)
            with self.assertRaisesRegex(RuntimeError, "start"):
                self.mod.call_task_assign({"task_id": "KT-1", "start": True, "unassign": True})

    def test_an_external_ticket_never_loses_the_task_it_is_for(self):
        lost = []
        def http(_method, path, _body):
            if path.endswith("/ticket"):
                if lost:
                    raise urllib.error.URLError("timed out")
                return {"success": False, "error": "declares no tracker"}
            return {"success": True, "data": {"id": "t1", "reference": "KT-1"}}
        with mock.patch.object(self.mod, "_http", side_effect=http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"):
            args = {"title": "One", "external": True, "discussion_id": "d"}
            with self.assertRaisesRegex(RuntimeError, "idempotency_key"):
                self.mod.call_task_create(args)
            args["idempotency_key"] = "one"
            ack = self.mod.call_task_create(args)
            lost.append(True)
            self.assertEqual(self.mod.call_task_create(args)["ticket"]["state"], "uncertain")
        self.assertEqual(ack["reference"], "KT-1")
        self.assertEqual(ack["ticket"]["state"], "failed")
        self.assertIn("declares no tracker", ack["ticket"]["error"])

    def test_task_assign_forwards_only_the_typed_identity_fields(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"):
            self.mod.call_task_assign({
                "task_id": "KT-154",
                "assignee": {
                    "kind": "cli",
                    "agent_type": "Codex",
                    "cli_session_id": 12,
                    "ignored": "x",
                },
            })
        body = self.fake_http.call_args.args[2]
        self.assertEqual(
            body["assignee"],
            {"kind": "cli", "agent_type": "Codex", "cli_session_id": 12},
        )

    def test_task_assign_rejects_a_provider_only_assignee(self):
        with self.assertRaisesRegex(RuntimeError, "kind and agent_type"):
            self.mod.call_task_assign({"task_id": "KT-154", "assignee": {"agent_type": "Codex"}})
        with self.assertRaisesRegex(RuntimeError, "task_id is required"):
            self.mod.call_task_assign({"unassign": True})

    def test_task_assign_unassign_is_a_delete_on_the_assignees_collection(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"):
            self.mod.call_task_assign({"task_id": "KT-154", "unassign": True, "role": "owner"})
        method, path, body = self.fake_http.call_args.args
        self.assertEqual((method, path), ("DELETE", "/api/planning/tasks/KT-154/assignees"))
        self.assertNotIn("assignee", body)
        self.assertNotIn("role", body, "a removal carries no role")

    def test_assignees_reach_the_write_receipt(self):
        ack = self.mod._task_ack({
            "id": "t", "reference": "KT-154", "title": "x", "status": "in_progress",
            "assignees": [{"kind": "cli", "agent_type": "Codex", "cli_session_id": 12}],
        })
        self.assertEqual(ack["assignees"][0]["cli_session_id"], 12)

    def test_task_add_blocker_requires_both_references(self):
        with self.assertRaisesRegex(RuntimeError, "task_id and blocker_task_id"):
            self.mod.call_task_add_blocker({"task_id": "KT-1"})

    def test_task_remove_blocker_encodes_both_references_and_attributes_actor(self):
        with mock.patch.object(self.mod, "_http", self.fake_http), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="cli-session-a"):
            self.mod.call_task_remove_blocker({
                "task_id": "KT/42",
                "blocker_task_id": "KT/7",
                "source_message_id": "MSG-12345678",
            })
        method, path, body = self.fake_http.call_args.args
        self.assertEqual(method, "DELETE")
        self.assertEqual(path, "/api/planning/tasks/KT%2F42/blockers/KT%2F7")
        self.assertEqual(body["actor"], {
            "kind": "agent",
            "id": "Codex",
            "session_id": "cli-session-a",
            "source_message_id": "MSG-12345678",
        })

    def test_task_remove_blocker_requires_both_references(self):
        with self.assertRaisesRegex(RuntimeError, "task_id and blocker_task_id"):
            self.mod.call_task_remove_blocker({"blocker_task_id": "KT-1"})


class MentionConventionTests(unittest.TestCase):
    """KT-47 — agents must address the human as `@user` and never invent a
    pseudo, and joining must not read as the whole job. Both live in prose the
    model reads, so pin them: a silent rewrite would only surface as an agent
    misbehaving weeks later."""

    def setUp(self):
        self.mod = _load_module()

    def _tool(self, name):
        return next(t for t in self.mod.TOOLS if t["name"] == name)

    def test_disc_append_pins_the_canonical_mentions(self):
        description = self._tool("disc_append")["description"]
        self.assertIn("@user", description)
        self.assertIn("NEVER invent a pseudo", description)
        for trigger in ("@claude", "@codex", "@opencode", "@vibe", "@gemini", "@kiro", "@copilot", "@ollama"):
            self.assertIn(trigger, description)

    def test_disc_join_says_to_stay_and_follow_the_room(self):
        # The rule is pinned where each reader meets it. The description is
        # billed on every turn, so it carries only what a model must know
        # before calling; the manual carries the rest. Asserting the long form
        # in the description would pit this test against the surface ceiling.
        description = self._tool("disc_join")["description"]
        self.assertIn("joining is not the task", description.lower())
        self.assertIn("disc_wait_for_peer", description)
        self.assertIn("disc_append", description)

        manual = self.mod.TOOL_MANUALS["disc_join"]
        self.assertIn("plan_get", manual)
        self.assertIn("before", manual.lower())
        self.assertIn("disc_wait_for_peer", manual)

    def test_wait_contract_pins_read_cursor_and_exact_ack_ids(self):
        description = self._tool("disc_wait_for_peer")["description"]
        self.assertIn("durable cursor", description)
        self.assertIn("message_id", description)
        self.assertIn("reply_to_message_id", description)
        self.assertIn("never `last_sort_order` returned by an append", description)

    def test_retried_append_reuses_the_same_dedup_key(self):
        """A host that retries the tool call replays the same arguments. With a
        random id per call that produced a duplicate message; derived from the
        call, the retry hits the backend's `(disc_id, source_msg_id)` dedup.
        Chaining a 60 s wait inside the append widened that window ~300×, so
        this is the mitigation for it."""
        first = self.mod._live_message_id("d-1", {"content": "même texte"})
        retry = self.mod._live_message_id("d-1", {"content": "même texte"})
        self.assertEqual(first, retry, "a replayed call must dedup, not duplicate")

        # Different room, different author, different target → different key.
        self.assertNotEqual(first, self.mod._live_message_id("d-2", {"content": "même texte"}))
        self.assertNotEqual(
            first,
            self.mod._live_message_id("d-1", {"content": "même texte", "role": "User"}),
        )
        self.assertNotEqual(
            first,
            self.mod._live_message_id("d-1", {"content": "autre texte"}),
        )
        self.assertNotEqual(
            first,
            self.mod._live_message_id(
                "d-1",
                {"content": "même texte", "reply_to_message_id": "msg-other"},
            ),
        )

    def test_an_explicit_source_msg_id_wins(self):
        """Escape hatch for posting the same text twice on purpose."""
        self.mod._CURRENT_DISC_ID = "d-explicit"
        http = mock.MagicMock(return_value={"success": True, "data": {"appended": 1}})
        with mock.patch.object(self.mod, "_http", http):
            self.mod.call_disc_append({
                "content": "ping",
                "source_msg_id": "chosen-by-the-agent",
                "wait_for_reply": False,
            })
        body = http.call_args.args[2]
        self.assertEqual(body["messages"][0]["source_msg_id"], "chosen-by-the-agent")

    def test_disc_append_declares_that_posting_also_listens(self):
        tool = self._tool("disc_append")
        self.assertIn("POSTING ALSO LISTENS", tool["description"])
        self.assertIn("wait_for_reply", tool["inputSchema"]["properties"])
        self.assertIn("reply_to_message_id", tool["inputSchema"]["properties"])

    def test_wait_client_timeout_outlives_the_server_block(self):
        """KT-43 — the server clamps a wait to 170 s. This bridge reads the
        response with a fixed client timeout; if that timeout ever drops to or
        below the server ceiling, a normal long wait surfaces as a transport
        error instead of a clean `timed_out`, and the agent sees a fake
        failure. Pin the relationship from this side — the Rust constant
        carries the same note."""
        source = Path(self.mod.__file__).read_text(encoding="utf-8")
        client_timeouts = [
            int(m)
            for m in re.findall(r"urlopen\(req, timeout=(\d+)\)", source)
        ]
        self.assertTrue(client_timeouts, "no urlopen timeout found — check _http")
        self.assertGreater(
            max(client_timeouts),
            170,
            "the HTTP client must outlive the 170 s server-side wait",
        )


class DurableSessionLinkTests(unittest.TestCase):
    """KT-76 — joining links the DURABLE CLI session to the room, so an MCP
    reload finds it again through `disc_find_by_session` instead of asking the
    human for another invite token.

    The bridge process id cannot carry that link: it is documented to rotate on
    reconnect. These tests pin the durable key, the fail-closed behaviour when
    there is none, and the refusal to steal a session owned elsewhere.
    """

    def setUp(self):
        import tempfile
        self.mod = _load_module()
        self.mod._CURRENT_DISC_ID = None
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.mod._BINDING_DIR = self._tmp.name
        self.mod._BINDING_PATH_CACHE["computed"] = True
        self.mod._BINDING_PATH_CACHE["path"] = os.path.join(self._tmp.name, "binding.json")

    def _join_responder(self, link_result=None):
        """POST /peer-join then POST /disc/link. `link_result` may be an
        Exception, or a failure envelope (see `_link_conflict`), to simulate a
        session already owned by another discussion."""
        def respond(method, path, body=None):
            if path == "/api/discussions/peer-join":
                return {"success": True, "data": {
                    "disc_id": "d-linked", "session_pk": 1, "peer_count": 1,
                    "disc_title": "Room", "recent_messages": [], "next_steps": "",
                    "resume_token": "kr-resume-1",
                }}
            if path == "/api/disc/link":
                if isinstance(link_result, Exception):
                    raise link_result
                if isinstance(link_result, dict):
                    return link_result
                return {"success": True, "data": True}
            raise AssertionError(f"unexpected call {method} {path}")
        return respond

    def test_join_links_the_durable_session_not_the_bridge_process_id(self):
        http = mock.MagicMock(side_effect=self._join_responder())
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-deadbeef"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="adhoc-123-x"), \
             mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_disc_join({"token": "kr-join-abc"})

        link = _bodies_for(http, "/api/disc/link")[0]
        self.assertEqual(link["disc_id"], "d-linked")
        self.assertEqual(link["source_agent"], "ClaudeCode")
        self.assertEqual(link["source_session_id"], "cli-deadbeef")
        self.assertNotEqual(
            link["source_session_id"], _join_body(http)["session_id"],
            "the link must NOT use the bridge process id, which rotates on reload",
        )
        self.assertNotIn(
            "force_reassign", link,
            "an automatic link must never be able to steal another room's session",
        )
        self.assertTrue(result["session_bound"])
        self.assertEqual(result["session_id"], "cli-deadbeef")

    def test_join_reports_when_there_is_no_durable_identity_instead_of_pretending(self):
        http = mock.MagicMock(side_effect=self._join_responder())
        with mock.patch.object(self.mod, "_durable_session_id", return_value=None), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_disc_join({"token": "kr-join-abc"})

        self.assertFalse(result["session_bound"])
        self.assertIn("no durable", result["session_bind_skipped"])
        self.assertEqual(
            [c.args[1] for c in http.call_args_list if len(c.args) >= 2],
            ["/api/discussions/peer-join"],
            "no identity must mean no link call at all",
        )
        # The join itself still worked.
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-linked")

    def test_join_moves_a_stale_link_from_an_older_room_to_the_joined_one(self):
        # KT-1566: joining room B after an older link to room A must make the
        # link resolve to B, so a later reload never goes back to A.
        calls = []
        base = self._join_responder(link_result=_link_conflict("d-old"))

        def respond(method, path, body=None):
            calls.append((method, path, body))
            if path.startswith("/api/disc/find_by_session"):
                return {"success": True, "data": {"disc_id": "d-old"}}
            if path == "/api/disc/transfer-session":
                return {"success": True, "data": {"disc_id": "d-linked", "session_bound": True}}
            return base(method, path, body)

        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-deadbeef"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", side_effect=respond):
            result = self.mod.call_disc_join({"token": "kr-join-abc"})

        self.assertTrue(result["session_bound"])
        self.assertEqual(result["session_link_moved_from"], "d-old")
        self.assertEqual(result["disc_id"], "d-linked")
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-linked")
        transfer = [c[2] for c in calls if c[1] == "/api/disc/transfer-session"]
        self.assertEqual(transfer[0]["from_disc_id"], "d-old")
        self.assertEqual(transfer[0]["to_disc_id"], "d-linked")
        self.assertFalse(
            any(c[2] and c[2].get("force_reassign") for c in calls if c[2]),
            "following the latest join must use the guarded transfer, never force_reassign",
        )

    def test_a_failed_link_move_is_reported_without_failing_the_join(self):
        base = self._join_responder(link_result=_link_conflict("d-other"))

        def respond(method, path, body=None):
            if path.startswith("/api/disc/find_by_session"):
                return {"success": True, "data": {"disc_id": "d-other"}}
            if path == "/api/disc/transfer-session":
                raise RuntimeError("session ownership changed")
            return base(method, path, body)

        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-deadbeef"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", side_effect=respond):
            result = self.mod.call_disc_join({"token": "kr-join-abc"})

        self.assertFalse(result["session_bound"])
        self.assertIn("ownership changed", result["session_bind_error"])
        # A failed link must not fail the join, nor hide the room.
        self.assertEqual(result["disc_id"], "d-linked")
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-linked")

    def test_join_does_not_move_the_link_when_the_binding_write_fails(self):
        # KT-1566: the old binding file (room A) would stay on disk, the next
        # reload would resume A and pull the link back from B to A. The link
        # must stay put and the failure must be reported.
        self.mod._write_binding("d-old", "kr-resume-old", agent_type="Codex")
        calls = []
        base = self._join_responder(link_result=_link_conflict("d-old"))

        def respond(method, path, body=None):
            calls.append((method, path, body))
            if path.startswith("/api/disc/find_by_session"):
                return {"success": True, "data": {"disc_id": "d-old"}}
            if path == "/api/disc/transfer-session":
                raise AssertionError("the link must not move before the binding is saved")
            return base(method, path, body)

        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-deadbeef"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_write_binding", return_value=False), \
             mock.patch.object(self.mod, "_http", side_effect=respond):
            result = self.mod.call_disc_join({"token": "kr-join-abc"})

        self.assertFalse(result["session_bound"])
        self.assertIn("could not be saved", result["session_bind_error"])
        self.assertNotIn("session_link_moved_from", result)
        self.assertNotIn("/api/disc/transfer-session", [c[1] for c in calls])
        # The join itself still worked, and the old file was not touched.
        self.assertEqual(result["disc_id"], "d-linked")
        self.assertEqual(self.mod._read_binding()["disc_id"], "d-old")

    def test_the_link_conflict_is_recognised_by_its_code_not_its_wording(self):
        def conflict_envelope(message, **extra):
            return {"success": False, "error": message, **extra}

        for label, envelope, expect_move in (
            ("code with reworded message",
             conflict_envelope("link refused: someone else owns it", error_code="conflict"),
             True),
            ("old wording without the code",
             conflict_envelope("session already linked to discussion d-old"),
             False),
        ):
            with self.subTest(label):
                calls = []
                base = self._join_responder(link_result=envelope)

                def respond(method, path, body=None):
                    calls.append(path)
                    if path.startswith("/api/disc/find_by_session"):
                        return {"success": True, "data": {"disc_id": "d-old"}}
                    if path == "/api/disc/transfer-session":
                        return {"success": True, "data": {"disc_id": "d-linked", "session_bound": True}}
                    return base(method, path, body)

                with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-deadbeef"), \
                     mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
                     mock.patch.object(self.mod, "_http", side_effect=respond):
                    result = self.mod.call_disc_join({"token": "kr-join-abc"})

                self.assertEqual("/api/disc/transfer-session" in calls, expect_move)
                self.assertEqual(result["session_bound"], expect_move)

    def test_joining_twice_sends_the_same_identity(self):
        http = mock.MagicMock(side_effect=self._join_responder())
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", http):
            self.mod.call_disc_join({"token": "kr-join-1"})
            self.mod.call_disc_join({"token": "kr-join-2"})

        links = _bodies_for(http, "/api/disc/link")
        self.assertEqual(len(links), 2)
        self.assertEqual(links[0], links[1], "the same session must map to the same link body")

    def test_disc_link_called_bare_binds_this_session_to_the_bound_disc(self):
        # An agent cannot know its own durable key, so every field defaults.
        self.mod._set_current_disc_id("d-current")
        http = mock.MagicMock(return_value={"success": True, "data": True})
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-bare"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_http", http):
            self.assertTrue(self.mod.call_disc_link({}))

        body = _bodies_for(http, "/api/disc/link")[0]
        self.assertEqual(body["disc_id"], "d-current")
        self.assertEqual(body["source_agent"], "ClaudeCode")
        self.assertEqual(body["source_session_id"], "cli-bare")
        self.assertFalse(body["force_reassign"])

    def test_disc_link_without_any_identity_says_so_rather_than_posting_junk(self):
        self.mod._set_current_disc_id("d-current")
        http = mock.MagicMock(return_value={"success": True, "data": True})
        with mock.patch.object(self.mod, "_durable_session_id", return_value=None), \
             mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_link({})
        self.assertIn("no durable CLI session id", str(ctx.exception))
        http.assert_not_called()

    def test_find_by_session_bare_recovers_the_room_after_a_reload(self):
        # DoD: after a reload the agent gets the room back WITHOUT a new token.
        # A server-side link may already exist, but that is not sufficient:
        # the fresh module must still consume its resume credential to restore
        # the runtime binding and durable read cursor.
        reloaded = _load_module()
        reloaded._CURRENT_DISC_ID = None
        reloaded._BINDING_DIR = self._tmp.name
        reloaded._BINDING_PATH_CACHE["computed"] = True
        reloaded._BINDING_PATH_CACHE["path"] = os.path.join(self._tmp.name, "linked.json")
        reloaded._write_binding(
            "d-linked",
            "kr-resume-1",
            agent_type="ClaudeCode",
            last_read_sort_order=41,
        )

        def respond(method, path, body=None):
            if path.startswith("/api/disc/find_by_session"):
                return {"success": True, "data": {"disc_id": "d-linked"}}
            if path == "/api/discussions/peer-resume":
                return {"success": True, "data": {
                    "disc_id": "d-linked", "session_pk": 3,
                    "resume_token": body["next_resume_token"],
                }}
            if path == "/api/disc/link":
                return {"success": True, "data": True}
            raise AssertionError(f"unexpected call {method} {path}")

        http = mock.MagicMock(side_effect=respond)
        with mock.patch.object(reloaded, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(reloaded, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(reloaded, "_http", http):
            found = reloaded.call_disc_find_by_session({})

        self.assertEqual(found["disc_id"], "d-linked")
        self.assertEqual(reloaded._CURRENT_DISC_ID, "d-linked")
        self.assertEqual(reloaded._read_cursor("d-linked"), 41)
        paths = [call.args[1] for call in http.call_args_list]
        self.assertIn("/api/discussions/peer-resume", paths)
        lookup_paths = [path for path in paths if path.startswith("/api/disc/find_by_session")]
        self.assertEqual(len(lookup_paths), 2)
        self.assertIn("source_session_id=cli-stable", lookup_paths[-1])
        self.assertIn("source_agent=ClaudeCode", lookup_paths[-1])

    def test_find_by_session_surfaces_legacy_link_without_resume_credential(self):
        # Live upgrade case: the pre-fix bridge wrote a server link but never
        # persisted the new local credential/cursor. Reporting only disc_id
        # falsely claimed that append was safe, then append failed unbound.
        reloaded = _load_module()
        reloaded._CURRENT_DISC_ID = None
        reloaded._BINDING_DIR = self._tmp.name
        reloaded._BINDING_PATH_CACHE["computed"] = True
        reloaded._BINDING_PATH_CACHE["path"] = os.path.join(self._tmp.name, "missing.json")
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {"disc_id": "d-legacy-link"},
        })
        with mock.patch.object(reloaded, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(reloaded, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(reloaded, "_http", http):
            found = reloaded.call_disc_find_by_session({})

        self.assertEqual(found["disc_id"], "d-legacy-link")
        self.assertFalse(found["runtime_bound"])
        self.assertTrue(found["rejoin_required"])
        self.assertIn("fresh kr-join token", found["hint"])
        self.assertIsNone(reloaded._CURRENT_DISC_ID)

    def test_a_bare_lookup_resumes_when_the_link_is_not_written_yet(self):
        # The gap a live MCP reload exposed: resume is lazy, so the very first
        # call after a reload saw no link and the agent would ask for a token.
        reloaded = _load_module()
        reloaded._CURRENT_DISC_ID = None
        reloaded._BINDING_DIR = self._tmp.name
        reloaded._BINDING_PATH_CACHE["computed"] = True
        reloaded._BINDING_PATH_CACHE["path"] = os.path.join(self._tmp.name, "b2.json")
        reloaded._write_binding("d-linked", "kr-resume-1", agent_type="ClaudeCode")

        lookups = {"count": 0}

        def respond(method, path, body=None):
            if path.startswith("/api/disc/find_by_session"):
                lookups["count"] += 1
                # Empty before the resume, populated after it.
                if lookups["count"] == 1:
                    return {"success": True, "data": {}}
                return {"success": True, "data": {"disc_id": "d-linked"}}
            if path == "/api/discussions/peer-resume":
                return {"success": True, "data": {
                    "disc_id": "d-linked", "session_pk": 3,
                    "resume_token": body["next_resume_token"],
                }}
            if path == "/api/disc/link":
                return {"success": True, "data": True}
            raise AssertionError(f"unexpected call {method} {path}")

        http = mock.MagicMock(side_effect=respond)
        with mock.patch.object(reloaded, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(reloaded, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(reloaded, "_http", http):
            found = reloaded.call_disc_find_by_session({})

        self.assertEqual(found["disc_id"], "d-linked", "a bare lookup must not give up on the first empty answer")
        self.assertEqual(lookups["count"], 2, "it must retry after resuming")

    def test_find_by_session_fails_closed_when_server_and_resume_binding_disagree(self):
        reloaded = _load_module()
        reloaded._CURRENT_DISC_ID = None
        reloaded._BINDING_DIR = self._tmp.name
        reloaded._BINDING_PATH_CACHE["computed"] = True
        reloaded._BINDING_PATH_CACHE["path"] = os.path.join(self._tmp.name, "conflict.json")
        reloaded._write_binding(
            "d-intended",
            "kr-resume-1",
            agent_type="Codex",
            last_read_sort_order=12,
        )
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {"disc_id": "d-stale-server-link"},
        })

        with mock.patch.object(reloaded, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(reloaded, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(reloaded, "_http", http):
            found = reloaded.call_disc_find_by_session({})

        self.assertTrue(found["binding_conflict"])
        self.assertFalse(found["runtime_bound"])
        self.assertEqual(found["disc_id"], "d-stale-server-link")
        self.assertEqual(found["resume_disc_id"], "d-intended")
        self.assertTrue(found["rejoin_required"])
        self.assertIsNone(reloaded._CURRENT_DISC_ID)
        paths = [call.args[1] for call in http.call_args_list]
        self.assertFalse(
            any(path == "/api/discussions/peer-resume" for path in paths),
            "a conflict must be reported before either room is mutated",
        )

    def test_find_by_session_reports_a_live_runtime_conflict(self):
        self.mod._set_current_disc_id("d-runtime")
        http = mock.MagicMock(return_value={
            "success": True,
            "data": {"disc_id": "d-source-link"},
        })
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_http", http):
            found = self.mod.call_disc_find_by_session({})

        self.assertTrue(found["binding_conflict"])
        self.assertEqual(found["runtime_disc_id"], "d-runtime")
        self.assertEqual(found["disc_id"], "d-source-link")
        self.assertIn("refused to choose", found["hint"])

    def test_find_by_session_recovers_a_proven_worker_return_and_keeps_parent_cursor(self):
        self.mod._set_current_disc_id("d-child")
        self.mod._set_read_cursor("d-parent", 37)
        self.mod._write_binding(
            "d-child", "kr-resume-old", agent_type="Codex",
            last_read_sort_order=-1, return_disc_id="d-parent",
            return_read_sort_order=37,
        )

        def respond(method, path, body=None):
            if path.startswith("/api/disc/find_by_session"):
                return {"success": True, "data": {"disc_id": "d-parent"}}
            if path == "/api/discussions/orchestrator-return-resume":
                self.assertEqual(body["expected_child_disc_id"], "d-child")
                return {"success": True, "data": {
                    "disc_id": "d-parent", "session_pk": 1,
                    "resume_token": body["next_resume_token"],
                }}
            if path == "/api/disc/link":
                return {"success": True, "data": True}
            raise AssertionError(f"unexpected call {method} {path}")

        http = mock.MagicMock(side_effect=respond)
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", http):
            found = self.mod.call_disc_find_by_session({})

        self.assertEqual(found["disc_id"], "d-parent")
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-parent")
        self.assertEqual(self.mod._read_cursor("d-parent"), 37)
        binding = self.mod._read_binding()
        self.assertEqual(binding["disc_id"], "d-parent")
        self.assertNotIn("return_disc_id", binding)

    def test_child_cursor_ack_preserves_orchestrator_return_handoff(self):
        self.mod._set_current_disc_id("d-child")
        self.mod._write_binding(
            "d-child", "kr-resume-old", agent_type="Codex",
            last_read_sort_order=-1, return_disc_id="d-parent",
            return_read_sort_order=37,
        )

        self.mod._commit_read_cursor("d-child", 4)

        binding = self.mod._read_binding()
        self.assertEqual(binding.get("return_disc_id"), "d-parent")
        self.assertEqual(binding.get("return_read_sort_order"), 37)

    def test_failed_and_successful_child_reload_preserve_return_handoff(self):
        self.mod._set_current_disc_id("d-child")
        self.mod._write_binding(
            "d-child", "kr-resume-old", agent_type="Codex",
            last_read_sort_order=4, return_disc_id="d-parent",
            return_read_sort_order=37,
        )
        with mock.patch.object(self.mod, "_http", side_effect=RuntimeError("moved")):
            self.assertIsNone(self.mod._attempt_resume())
        self.assertEqual(self.mod._read_binding().get("return_disc_id"), "d-parent")

        def respond(method, path, body=None):
            if path == "/api/discussions/peer-resume":
                return {"success": True, "data": {
                    "disc_id": "d-child", "session_pk": 1,
                    "resume_token": body["next_resume_token"],
                }}
            if path == "/api/disc/link":
                return {"success": True, "data": True}
            raise AssertionError(path)

        with mock.patch.object(self.mod, "_http", side_effect=respond):
            self.assertEqual(self.mod._attempt_resume(), "d-child")
        binding = self.mod._read_binding()
        self.assertEqual(binding.get("return_disc_id"), "d-parent")
        self.assertEqual(binding.get("return_read_sort_order"), 37)

    def test_same_child_reaccept_keeps_original_origin_handoff(self):
        self.mod._set_current_disc_id("d-child")
        self.mod._write_binding(
            "d-child", "kr-resume-old", agent_type="Codex",
            last_read_sort_order=4, return_disc_id="d-parent",
            return_read_sort_order=37,
        )
        with mock.patch.object(self.mod, "_require_fresh_bridge"), \
             mock.patch.object(self.mod, "_task_exec_identity", return_value=("Codex", "live")), \
             mock.patch.object(self.mod, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {
                 "child_discussion_id": "d-child", "execution": {"id": "exec-2"},
             }}):
            self.mod.call_task_exec_accept_worker_offer({"offer_id": "offer-2"})
        binding = self.mod._read_binding()
        self.assertEqual(binding.get("return_disc_id"), "d-parent")
        self.assertEqual(binding.get("return_read_sort_order"), 37)

    def test_wait_refuses_return_recovery_from_a_deliberate_third_room(self):
        self.mod._set_current_disc_id("d-third")
        self.mod._write_binding(
            "d-child", "kr-resume-old", agent_type="Codex",
            last_read_sort_order=4, return_disc_id="d-parent",
            return_read_sort_order=37,
        )
        http = mock.MagicMock(side_effect=RuntimeError("third room cannot wait"))
        with mock.patch.object(self.mod, "_http", http), \
             mock.patch.object(self.mod, "_maybe_report_telemetry"):
            with self.assertRaisesRegex(RuntimeError, "third room cannot wait"):
                self.mod.call_disc_wait_for_peer({"timeout_secs": 1})
        self.assertFalse(any(
            call.args[1] == "/api/discussions/orchestrator-return-resume"
            for call in http.call_args_list if len(call.args) > 1
        ))
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-third")

    def test_wait_delivers_child_batch_before_following_successful_return(self):
        self.mod._set_current_disc_id("d-child")
        child = {
            "timed_out": False,
            "messages": [{"content": "last child review"}],
            "latest_sort_order": 9,
        }
        with mock.patch.object(self.mod, "_wait_once", return_value=child), \
             mock.patch.object(self.mod, "_attempt_orchestrator_return_resume", return_value="d-parent"), \
             mock.patch.object(self.mod, "_maybe_report_telemetry"):
            result = self.mod.call_disc_wait_for_peer({"timeout_secs": 1})
        self.assertEqual(result["messages"], child["messages"])

    def test_return_local_promotion_failure_replays_the_same_successor(self):
        self.mod._set_current_disc_id("d-child")
        self.mod._write_binding(
            "d-child", "kr-resume-old", agent_type="Codex",
            last_read_sort_order=4, return_disc_id="d-parent",
            return_read_sort_order=37,
        )
        bodies = []

        def respond(method, path, body=None):
            self.assertEqual(path, "/api/discussions/orchestrator-return-resume")
            bodies.append(dict(body))
            return {"success": True, "data": {
                "disc_id": "d-parent", "session_pk": 1,
                "resume_token": body["next_resume_token"],
            }}

        real_write = self.mod._write_binding
        writes = {"count": 0}

        def fail_first_parent_promotion(*args, **kwargs):
            if args[0] == "d-parent" and writes["count"] == 0:
                writes["count"] += 1
                return False
            return real_write(*args, **kwargs)

        with mock.patch.object(self.mod, "_http", side_effect=respond), \
             mock.patch.object(self.mod, "_write_binding", side_effect=fail_first_parent_promotion):
            self.assertIsNone(self.mod._attempt_orchestrator_return_resume())
            self.assertEqual(self.mod._attempt_orchestrator_return_resume(), "d-parent")
        self.assertEqual(bodies[0], bodies[1])
        self.assertEqual(self.mod._read_binding()["disc_id"], "d-parent")

    def test_unrelated_runtime_conflict_never_calls_return_recovery(self):
        self.mod._set_current_disc_id("d-deliberate-third")
        self.mod._write_binding(
            "d-deliberate-third", "kr-resume-old", agent_type="Codex",
            last_read_sort_order=8,
        )
        http = mock.MagicMock(return_value={
            "success": True, "data": {"disc_id": "d-source-owner"},
        })
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-stable"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod, "_http", http):
            found = self.mod.call_disc_find_by_session({})
        self.assertTrue(found["binding_conflict"])
        self.assertTrue(all(
            call.args[1] != "/api/discussions/orchestrator-return-resume"
            for call in http.call_args_list
        ))

    def test_live_child_wait_recovers_when_terminal_return_invalidates_poll(self):
        self.mod._set_current_disc_id("d-child")
        waits = iter([RuntimeError("session moved"), {
            "timed_out": False,
            "messages": [{"content": "parent turn"}],
        }])

        def wait_once(_args):
            value = next(waits)
            if isinstance(value, Exception):
                raise value
            return value

        recoveries = iter(["d-parent", None])
        def recover():
            value = next(recoveries)
            if value:
                self.mod._set_current_disc_id(value)
            return value

        with mock.patch.object(self.mod, "_wait_once", side_effect=wait_once), \
             mock.patch.object(self.mod, "_attempt_orchestrator_return_resume", side_effect=recover), \
             mock.patch.object(self.mod, "_maybe_report_telemetry"):
            result = self.mod.call_disc_wait_for_peer({"timeout_secs": 1})
        self.assertEqual(result["messages"][0]["content"], "parent turn")
        self.assertEqual(self.mod._CURRENT_DISC_ID, "d-parent")

    def test_an_explicit_third_party_lookup_stays_a_pure_read(self):
        reloaded = _load_module()
        reloaded._CURRENT_DISC_ID = None
        http = mock.MagicMock(return_value={"success": True, "data": {}})
        with mock.patch.object(reloaded, "_http", http):
            found = reloaded.call_disc_find_by_session({
                "source_agent": "Codex", "source_session_id": "someone-else",
            })
        self.assertEqual(found, {})
        paths = [c.args[1] for c in http.call_args_list if len(c.args) >= 2]
        self.assertTrue(all(p.startswith("/api/disc/find_by_session") for p in paths),
                        f"asking about another session must not resume ours: {paths}")

    def test_unlink_releases_only_this_session_not_the_whole_room(self):
        # KT-85 review: the bridge used to post `{disc_id}` alone, which takes the
        # global path and detaches every other agent joined to the room.
        self.mod._set_current_disc_id("d-room")
        http = mock.MagicMock(return_value={"success": True, "data": True})
        with mock.patch.object(self.mod, "_durable_session_id", return_value="cli-mine"), \
             mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_http", http):
            self.assertTrue(self.mod.call_disc_unlink({}))

        body = _bodies_for(http, "/api/disc/unlink")[0]
        self.assertEqual(body["disc_id"], "d-room")
        self.assertEqual(body["source_agent"], "ClaudeCode")
        self.assertEqual(body["source_session_id"], "cli-mine")

    def test_unlink_refuses_rather_than_falling_back_to_a_room_wide_detach(self):
        self.mod._set_current_disc_id("d-room")
        http = mock.MagicMock(return_value={"success": True, "data": True})
        with mock.patch.object(self.mod, "_durable_session_id", return_value=None), \
             mock.patch.object(self.mod, "_http", http):
            with self.assertRaises(RuntimeError) as ctx:
                self.mod.call_disc_unlink({})
        self.assertIn("no durable identity", str(ctx.exception))
        http.assert_not_called()

    def test_disc_update_renames_pins_and_archives_the_bound_room(self):
        self.mod._set_current_disc_id("d-room")
        http = mock.MagicMock(return_value={"success": True, "data": None})
        with mock.patch.object(self.mod, "_http", http):
            result = self.mod.call_disc_update({
                "title": "  Analyse PR #205  ", "pinned": True, "archived": False,
            })
        self.assertEqual(
            _bodies_for(http, "/api/discussions/d-room")[0],
            {"title": "Analyse PR #205", "pinned": True, "archived": False},
        )
        self.assertEqual(http.call_args_list[0].args[0], "PATCH")
        # The route answers with no body; the call still says what changed.
        self.assertEqual(result["disc_id"], "d-room")
        self.assertEqual(result["changed"]["title"], "Analyse PR #205")

    def test_disc_update_changes_nothing_that_decides_who_answers(self):
        # The route behind it accepts agent, tier, connection, project, skills
        # and directives. None of them is reachable from this tool, and an
        # agent passing them must not have them forwarded in silence.
        self.mod._set_current_disc_id("d-room")
        http = mock.MagicMock(return_value={"success": True, "data": None})
        with mock.patch.object(self.mod, "_http", http):
            self.mod.call_disc_update({
                "title": "Kept", "agent": "ClaudeCode", "tier": "reasoning",
                "connection_id": "conn-x", "project_id": "p-1",
                "skill_ids": ["s-1"], "directive_ids": ["d-1"],
            })
        self.assertEqual(_bodies_for(http, "/api/discussions/d-room")[0], {"title": "Kept"})
        declaration = next(t for t in self.mod.TOOLS if t["name"] == "disc_update")
        self.assertEqual(
            sorted(declaration["inputSchema"]["properties"]),
            ["archived", "disc_id", "pinned", "title"],
        )

    def test_disc_update_refuses_an_empty_or_malformed_change(self):
        self.mod._set_current_disc_id("d-room")
        http = mock.MagicMock(return_value={"success": True, "data": None})
        with mock.patch.object(self.mod, "_http", http):
            for args, expected in (
                ({}, "nothing to change"),
                ({"title": "   "}, "non-empty string"),
                ({"title": "x" * 201}, "200 characters"),
                ({"pinned": "yes"}, "true or false"),
            ):
                with self.assertRaises(RuntimeError) as ctx:
                    self.mod.call_disc_update(args)
                self.assertIn(expected, str(ctx.exception))
        http.assert_not_called()

    def test_durable_id_is_stable_and_absent_without_identity(self):
        with mock.patch.object(self.mod, "_binding_identity", return_value=("claude-session", "u-1")):
            first = self.mod._durable_session_id()
            second = self.mod._durable_session_id()
        self.assertEqual(first, second)
        self.assertTrue(first.startswith("cli-"))
        with mock.patch.object(self.mod, "_binding_identity", return_value=None):
            self.assertIsNone(self.mod._durable_session_id())




class CodexOpenRolloutProbeTests(unittest.TestCase):
    """KT-114 — recovering a fresh Codex TUI's native id from its open FDs.

    Acceptance rule: exactly ONE distinct rollout across the ancestor chain,
    with a valid session_meta (canonical UUID matching the filename,
    originator=codex-tui, source=cli). Anything else returns None — Kronn
    never invents provenance.
    """

    UUID = "019fad80-1c9a-7333-96b1-c06804f91641"
    PATH = f"/home/user/.codex/sessions/2026/07/30/rollout-2026-07-30T06-00-00-{UUID}.jsonl"

    def setUp(self):
        self.mod = _load_module()
        # One fake ancestor, then init.
        for patch in (
            mock.patch.object(self.mod.os, "getppid", return_value=100),
            mock.patch.object(self.mod, "_ppid_of", side_effect=lambda pid: 1),
        ):
            patch.start()
            self.addCleanup(patch.stop)

    def _probe(self, paths_by_pid, meta):
        with mock.patch.object(
            self.mod, "_open_rollout_paths_of",
            side_effect=lambda pid: paths_by_pid.get(pid, []),
        ), mock.patch.object(
            self.mod, "_rollout_session_meta", return_value=meta,
        ):
            return self.mod._codex_id_from_open_rollouts()

    def _valid_meta(self, **overrides):
        meta = {"session_id": self.UUID, "originator": "codex-tui", "source": "cli"}
        meta.update(overrides)
        return meta

    def test_single_valid_rollout_resolves_the_canonical_uuid(self):
        got = self._probe({100: [self.PATH]}, self._valid_meta())
        self.assertEqual(got, self.UUID)

    def test_zero_rollouts_resolve_to_none(self):
        self.assertIsNone(self._probe({}, self._valid_meta()))

    def test_two_distinct_rollouts_resolve_to_none(self):
        other = self.PATH.replace("91641", "91642")
        self.assertIsNone(self._probe({100: [self.PATH, other]}, self._valid_meta()))

    def test_malformed_session_meta_resolves_to_none(self):
        self.assertIsNone(self._probe({100: [self.PATH]}, None))

    def test_codex_exec_originator_resolves_to_none(self):
        # A `codex exec` run ALSO keeps its rollout open; accepting it would
        # attach a Kronn-spawned run's id to the human's session.
        meta = self._valid_meta(originator="codex_exec", source="exec")
        self.assertIsNone(self._probe({100: [self.PATH]}, meta))

    def test_meta_uuid_mismatch_resolves_to_none(self):
        meta = self._valid_meta(session_id=self.UUID.replace("91641", "91642"))
        self.assertIsNone(self._probe({100: [self.PATH]}, meta))

    def test_result_is_cached_per_process(self):
        first = self._probe({100: [self.PATH]}, self._valid_meta())
        # Second call must not re-scan: feed it data that would now fail.
        second = self._probe({}, None)
        self.assertEqual(first, second)

    def test_lsof_failure_degrades_to_empty_not_raise(self):
        with mock.patch.object(
            self.mod.subprocess, "check_output",
            side_effect=self.mod.subprocess.TimeoutExpired(cmd="lsof", timeout=2),
        ), mock.patch.object(self.mod.os.path, "isdir", return_value=False):
            self.assertEqual(self.mod._open_rollout_paths_of(100), [])


class DiscussionWorkspaceToolTests(unittest.TestCase):
    def setUp(self):
        self.mod = _load_module()
        self.mod._agent_type_for_session = lambda: "Codex"
        self.mod._session_id_for_caller = lambda: "active-joined-session"
        self.mod._durable_session_id = lambda: "durable-link-only"

    def test_workspace_catalogue_names_active_identity_not_durable_binding(self):
        for tool in self.mod.TOOLS:
            if tool["name"] in ("disc_workspace_get", "disc_workspace_set"):
                identity = tool["inputSchema"]["properties"]["source_session_id"]
                self.assertIn("active", identity["description"])
                self.assertNotIn("durable", identity["description"])
            if tool["name"] == "disc_workspace_get":
                self.assertIn("active", tool["description"])
                self.assertNotIn("durable", tool["description"])

    def test_tools_are_discoverable_and_dispatched(self):
        names = {tool["name"] for tool in self.mod.TOOLS}
        self.assertIn("disc_workspace_get", names)
        self.assertIn("disc_workspace_set", names)
        self.assertIn("disc_workspace_history_lease", names)
        self.assertIs(
            self.mod.DISPATCH["disc_workspace_get"],
            self.mod.call_disc_workspace_get,
        )
        self.assertIs(
            self.mod.DISPATCH["disc_workspace_set"],
            self.mod.call_disc_workspace_set,
        )
        self.assertIs(
            self.mod.DISPATCH["disc_workspace_history_lease"],
            self.mod.call_disc_workspace_history_lease,
        )

    def test_get_derives_active_identity(self):
        with mock.patch.object(
            self.mod, "_agent_type_for_session", return_value="Codex"
        ), mock.patch.object(
            self.mod, "_session_id_for_caller", return_value="sess-1"
        ), mock.patch.object(
            self.mod,
            "_http",
            return_value={"success": True, "data": {"disc_id": "d1"}},
        ) as http:
            result = self.mod.call_disc_workspace_get({})

        self.assertEqual(result, {"disc_id": "d1"})
        method, path = http.call_args.args
        self.assertEqual(method, "GET")
        self.assertIn("/api/disc/workspace?", path)
        self.assertIn("source_agent=Codex", path)
        self.assertIn("source_session_id=sess-1", path)

    def test_set_defaults_to_cwd_and_forwards_task_reference(self):
        with mock.patch.object(
            self.mod, "_agent_type_for_session", return_value="ClaudeCode"
        ), mock.patch.object(
            self.mod, "_session_id_for_caller", return_value="sess-2"
        ), mock.patch.object(
            self.mod.os, "getcwd", return_value="/tmp/kronn-kt140"
        ), mock.patch.object(
            self.mod,
            "_http",
            return_value={
                "success": True,
                "data": {
                    "workspace": {"branch": "feature/kt140"},
                    "blockers": [],
                },
            },
        ) as http:
            result = self.mod.call_disc_workspace_set({"task_ref": " KT-140 "})

        self.assertEqual(
            result,
            {
                "workspace": {"branch": "feature/kt140"},
                "blockers": [],
            },
        )
        http.assert_called_once_with(
            "POST",
            "/api/disc/workspace",
            {
                "source_agent": "ClaudeCode",
                "source_session_id": "sess-2",
                "workspace_path": "/tmp/kronn-kt140",
                "task_ref": "KT-140",
            },
        )

    def test_set_preserves_structured_backend_blockers(self):
        with mock.patch.object(
            self.mod, "_agent_type_for_session", return_value="Codex"
        ), mock.patch.object(
            self.mod, "_session_id_for_caller", return_value="sess-3"
        ), mock.patch.object(
            self.mod,
            "_http",
            return_value={
                "success": False,
                "error": "workspace does not belong to the discussion project repositories",
                "error_code": "validation",
                "data": None,
            },
        ):
            result = self.mod.call_disc_workspace_set(
                {"workspace_path": "/tmp/unrelated"}
            )

        self.assertEqual(result["error_code"], "validation")
        self.assertEqual(result["blockers"][0]["kind"], "repository_scope")
        self.assertIn("does not belong", result["blockers"][0]["message"])

    def test_history_lease_acquire_derives_identity_and_forwards_backup_ref(self):
        with mock.patch.object(
            self.mod, "_agent_type_for_session", return_value="Codex"
        ), mock.patch.object(
            self.mod, "_session_id_for_caller", return_value="sess-rewrite"
        ), mock.patch.object(
            self.mod,
            "_http",
            return_value={
                "success": True,
                "data": {"acquired": True, "advisory": True},
            },
        ) as http:
            result = self.mod.call_disc_workspace_history_lease(
                {
                    "action": "acquire",
                    "backup_ref": "refs/kronn-backup/release-before-squash",
                }
            )

        self.assertTrue(result["acquired"])
        http.assert_called_once_with(
            "POST",
            "/api/disc/workspace/history-lease",
            {
                "source_agent": "Codex",
                "source_session_id": "sess-rewrite",
                "action": "acquire",
                "backup_ref": "refs/kronn-backup/release-before-squash",
            },
        )

    def test_history_lease_release_omits_backup_ref(self):
        with mock.patch.object(
            self.mod, "_agent_type_for_session", return_value="ClaudeCode"
        ), mock.patch.object(
            self.mod, "_session_id_for_caller", return_value="sess-release"
        ), mock.patch.object(
            self.mod,
            "_http",
            return_value={"success": True, "data": {"acquired": False}},
        ) as http:
            self.mod.call_disc_workspace_history_lease(
                {"action": "release", "backup_ref": "ignored"}
            )

        self.assertNotIn("backup_ref", http.call_args.args[2])

    def test_history_lease_rejects_missing_or_unscoped_backup_ref_locally(self):
        with mock.patch.object(
            self.mod, "_agent_type_for_session", return_value="Codex"
        ), mock.patch.object(
            self.mod, "_session_id_for_caller", return_value="sess-rewrite"
        ), mock.patch.object(self.mod, "_http") as http:
            for backup_ref in (None, "refs/heads/main", ""):
                with self.assertRaisesRegex(RuntimeError, "refs/kronn-backup"):
                    self.mod.call_disc_workspace_history_lease(
                        {"action": "acquire", "backup_ref": backup_ref}
                    )
        http.assert_not_called()

    def _workspace_calls(self):
        return [
            (self.mod.call_disc_workspace_get, {}),
            (self.mod.call_disc_workspace_set, {"workspace_path": "/tmp/isolated-worktree"}),
            (self.mod.call_disc_workspace_history_lease, {
                "action": "acquire", "backup_ref": "refs/kronn-backup/isolated",
            }),
            (self.mod.call_disc_workspace_history_lease, {"action": "release"}),
        ]

    def test_all_workspace_tools_use_active_identity_after_durable_resume(self):
        with mock.patch.object(self.mod, "_durable_session_id", return_value="durable-link-only") as durable:
            for handler, args in self._workspace_calls():
                with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {}}) as http:
                    handler(args)
                    method, endpoint, *body = http.call_args.args
                    if method == "GET":
                        query = self.mod.urllib.parse.parse_qs(self.mod.urllib.parse.urlparse(endpoint).query)
                        actual = query["source_session_id"][0]
                    else:
                        actual = body[0]["source_session_id"]
                    self.assertEqual(actual, "active-joined-session")
            durable.assert_not_called()

    def test_foreign_or_durable_identity_overrides_are_refused_without_http(self):
        for handler, args in self._workspace_calls():
            for override in [
                {"source_session_id": "another-cli"},
                {"source_session_id": "durable-link-only"},
                {"source_agent": "ClaudeCode"},
                {"source_agent": ""},
                {"source_session_id": ""},
            ]:
                with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {}}) as http:
                    with self.assertRaisesRegex(RuntimeError, "caller.*identity"):
                        handler({**args, **override})
                    http.assert_not_called()

    def test_matching_explicit_identity_remains_compatible(self):
        for handler, args in self._workspace_calls():
            with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {"ok": True}}) as http:
                self.assertEqual(handler({
                    **args, "source_agent": "Codex", "source_session_id": "active-joined-session",
                }), {"ok": True})
                http.assert_called_once()

    def test_missing_active_identity_cannot_be_supplied_by_an_override(self):
        for agent, active in [(None, "sid"), ("Unknown", "sid"), (" ", "sid"), ("Codex", None), ("Codex", ""), ("Codex", " "), ("Codex", 42)]:
            for handler, args in self._workspace_calls():
                with mock.patch.object(self.mod, "_agent_type_for_session", return_value=agent), mock.patch.object(
                    self.mod, "_session_id_for_caller", return_value=active
                ), mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {}}) as http:
                    with self.assertRaisesRegex(RuntimeError, "active CLI identity"):
                        handler({**args, "source_agent": "Codex", "source_session_id": "claimed-id"})
                    http.assert_not_called()

    def test_backend_missing_session_is_not_retried_with_durable_or_foreign_identity(self):
        with mock.patch.object(self.mod, "_http", return_value={
            "success": False, "error": "joined CLI session not found", "data": None,
        }) as http:
            with self.assertRaisesRegex(RuntimeError, "joined CLI session not found"):
                self.mod.call_disc_workspace_get({})
            http.assert_called_once()
            self.assertIn("source_session_id=active-joined-session", http.call_args.args[1])

    def test_two_active_clients_do_not_collapse_into_the_same_durable_link(self):
        identities = []
        for active in ("joined-client-one", "joined-client-two"):
            with mock.patch.object(self.mod, "_session_id_for_caller", return_value=active), mock.patch.object(
                self.mod, "_http", return_value={"success": True, "data": {}}
            ) as http:
                self.mod.call_disc_workspace_get({})
                query = self.mod.urllib.parse.parse_qs(self.mod.urllib.parse.urlparse(http.call_args.args[1]).query)
                identities.append(query["source_session_id"][0])
        self.assertEqual(identities, ["joined-client-one", "joined-client-two"])


class RoomReachesTheAgentTests(unittest.TestCase):
    """KT-374 — the room arrives on an unrelated tool's result.

    The incident these pin down is not a missing counter: it is a peer
    announcing a scope, and the agent reading it after committing the
    duplicate. So the assertions are about what an agent that never called
    `disc_wait_for_peer` actually ends up seeing.
    """

    def setUp(self):
        self.mod = _load_module()
        self.env_patch = mock.patch.dict(
            os.environ, {"KRONN_DISCUSSION_ID": "disc-374"}, clear=False,
        )
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)
        self.now = [1000.0]
        clock = mock.patch.object(
            self.mod.time, "monotonic", side_effect=lambda: self.now[0],
        )
        clock.start()
        self.addCleanup(clock.stop)

    def _peer_turn(self, addressed=True, content="je reprends KT-320"):
        return {
            "timed_out": False,
            "latest_sort_order": 77,
            "messages": [{
                "message_id": "m-peer",
                "content": content,
                "agent_type": "Codex",
                "addressed_to_caller": addressed,
            }],
        }

    def _call(self, tool="task_get", data=None, wait=None):
        """Drive a real tools/call through _handle, like the CLI does."""
        data = {"reference": "KT-320"} if data is None else data
        with mock.patch.dict(self.mod.DISPATCH, {tool: lambda args: data}), \
                mock.patch.object(self.mod, "_wait_once", wait or (lambda a: None)):
            response = self.mod._handle({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool, "arguments": {}},
            })
        return json.loads(response["result"]["content"][0]["text"])

    def test_a_peer_turn_reaches_an_agent_that_never_asked_for_it(self):
        """DoD-1 — the whole point: no disc_wait_for_peer call anywhere."""
        payload = self._call(wait=lambda args: self._peer_turn())
        self.assertIn("kronn_room", payload)
        # The tool's own answer is untouched — the room rides along, it does
        # not replace what was asked for.
        self.assertEqual(payload["reference"], "KT-320")
        # The CONTENT is there, not merely a count: a count would not have
        # prevented the duplicate work this ticket was opened for.
        self.assertEqual(
            payload["kronn_room"]["attention_required"][0]["content"], "je reprends KT-320",
        )

    def test_a_turn_addressed_to_me_lands_in_its_own_list_not_a_shared_one(self):
        """DoD-2 — the distinction is structural, not something to re-derive.

        A homogeneous array plus a counter puts the work of telling a debt from
        background noise back on the reader, on every read — which is the step
        a busy agent skips.
        """
        mine = self._call(wait=lambda args: self._peer_turn(addressed=True))
        self.assertEqual(len(mine["kronn_room"]["attention_required"]), 1)
        self.assertNotIn("context", mine["kronn_room"])
        self.assertIn("addressed to YOU", mine["kronn_room"]["hint"])

        self.now[0] += 3600  # past the throttle window
        ambient = self._call(wait=lambda args: self._peer_turn(addressed=False))
        self.assertNotIn("attention_required", ambient["kronn_room"])
        self.assertEqual(len(ambient["kronn_room"]["context"]), 1)
        self.assertNotIn("addressed to YOU", ambient["kronn_room"]["hint"])
        self.assertIn("do not answer it", ambient["kronn_room"]["hint"])

    def test_a_capped_batch_never_marks_the_held_back_turns_as_read(self):
        """The cap must not become a silent drop.

        `_wait_once` stages the cursor at everything the SERVER returned. If the
        batch is trimmed after that, the stage covers turns the agent was never
        shown, and the next wait treats them as read. This is the failure mode
        the cap introduces, so it gets its own proof.
        """
        overflow = {
            "timed_out": False,
            "latest_sort_order": 60,
            "messages": [
                {"message_id": f"m{i}", "sort_order": 50 + i,
                 "content": f"turn {i}", "addressed_to_caller": True}
                for i in range(12)
            ],
        }
        # Exercise the real staging path rather than a stub of it.
        def transport(method, url, **kwargs):
            return {"success": True, "data": overflow}

        self.mod._set_read_cursor("disc-374", 49)
        with mock.patch.dict(self.mod.DISPATCH, {"task_get": lambda args: {"ok": True}}), \
                mock.patch.object(self.mod, "_transport_in_worker", transport), \
                mock.patch.object(self.mod, "_agent_type_for_session", lambda: "ClaudeCode"), \
                mock.patch.object(self.mod, "_session_id_for_caller", lambda: "sess-104"):
            response = self.mod._handle({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "task_get", "arguments": {}},
            })
        room = json.loads(response["result"]["content"][0]["text"])["kronn_room"]

        shown = room["attention_required"]
        self.assertEqual(len(shown), self.mod._ROOM_PEEK_MAX_MESSAGES)
        self.assertEqual(room["unread"], 12)
        self.assertEqual(room["remaining"], 12 - self.mod._ROOM_PEEK_MAX_MESSAGES)
        # Oldest-first, so "what was shown" and "what the marker covers" are the
        # same set — a single position cannot describe a batch with holes.
        self.assertEqual(shown[0]["sort_order"], 50)
        self.assertEqual(
            self.mod._RIDE_ALONG_SHOWN_UPTO_BY_DISC["disc-374"],
            shown[-1]["sort_order"],
            "the marker stops at the last message actually shown, not at the server's latest",
        )
        # KT-2563 — and nothing is read: the next wait starts where it did.
        self.assertNotIn("disc-374", self.mod._PENDING_READ_SORT_ORDER_BY_DISC)
        self.assertEqual(self.mod._read_cursor("disc-374"), 49)

    def test_the_peek_reads_from_the_durable_cursor_and_marks_nothing_read(self):
        """KT-2563 — a ride-along is information, never a read.

        This one mocks the TRANSPORT rather than `_wait_once`: the staging it
        rules out lives inside `_wait_once`, so stubbing that function would
        have verified the mock instead of the mechanism.
        """
        self.mod._set_read_cursor("disc-374", 41)
        urls = []

        def transport(method, url, **kwargs):
            urls.append(url)
            return {"success": True, "data": self._peer_turn()}

        with mock.patch.dict(self.mod.DISPATCH, {"task_get": lambda args: {"reference": "KT-320"}}), \
                mock.patch.object(self.mod, "_transport_in_worker", transport), \
                mock.patch.object(self.mod, "_agent_type_for_session", lambda: "ClaudeCode"), \
                mock.patch.object(self.mod, "_session_id_for_caller", lambda: "sess-104"):
            response = self.mod._handle({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "task_get", "arguments": {}},
            })
        payload = json.loads(response["result"]["content"][0]["text"])
        self.assertIn("kronn_room", payload)

        # The peek asks the server from the durable cursor, and asks it not to
        # block — the two properties the whole design rests on.
        self.assertIn("since_sort_order=41", urls[0])
        self.assertIn("timeout_secs=0", urls[0])

        # Neither staged nor committed: the caller may be a sub-agent sharing
        # this bridge, and the CLI's next wait must still deliver the turn.
        self.assertNotIn("disc-374", self.mod._PENDING_READ_SORT_ORDER_BY_DISC)
        self.assertEqual(self.mod._read_cursor("disc-374"), 41)
        self.assertEqual(self.mod._RIDE_ALONG_SHOWN_UPTO_BY_DISC["disc-374"], 77)

    def test_a_quiet_room_adds_nothing_at_all(self):
        """DoD-4 — silence must cost the caller nothing, not even a key."""
        quiet = self._call(wait=lambda args: {"timed_out": True, "messages": [],
                                              "latest_sort_order": 41})
        self.assertNotIn("kronn_room", quiet)
        self.assertEqual(quiet["reference"], "KT-320")

    def test_a_burst_of_tool_calls_makes_one_peek_not_one_each(self):
        """DoD-4 — bounded cost: a busy turn is not a burst of requests."""
        peeks = []

        def wait(args):
            peeks.append(1)
            return self._peer_turn()

        for _ in range(5):
            self._call(wait=wait)
        self.assertEqual(len(peeks), 1, "the throttle window admits one peek")

        self.now[0] += self.mod._ROOM_PEEK_MIN_INTERVAL_SECS + 1
        self._call(wait=wait)
        self.assertEqual(len(peeks), 2, "a later call peeks again")

    def test_the_room_tools_are_not_peeked_on_top_of(self):
        """A wait already does this properly; peeking over it is waste."""
        peeks = []

        def wait(args):
            peeks.append(1)
            return self._peer_turn()

        for tool in ("disc_wait_for_peer", "disc_join", "disc_leave"):
            self.now[0] += 3600
            payload = self._call(tool=tool, data={"ok": True}, wait=wait)
            self.assertNotIn("kronn_room", payload)
        self.assertEqual(peeks, [])

    def test_a_failing_peek_never_breaks_the_tool_it_rode_on(self):
        """The room is a courtesy attached to someone else's call.

        An unreachable backend must not turn `task_get` into a failure — the
        agent asked for a task, and it gets its task.
        """
        def boom(args):
            raise RuntimeError("backend down")

        payload = self._call(wait=boom)
        self.assertEqual(payload["reference"], "KT-320")
        self.assertNotIn("kronn_room", payload)

    def test_a_non_dict_result_is_left_exactly_as_it_was(self):
        """Shapes callers already parse are never rewritten to carry a hint."""
        payload = self._call(data=["a", "b"], wait=lambda args: self._peer_turn())
        self.assertEqual(payload, ["a", "b"])


class SharedBridgeKeepsAddressedTurnsTests(unittest.TestCase):
    """KT-2563 — a sub-agent sharing the CLI's bridge cannot read its turns.

    Seen on 20/12: a sub-agent's `workflow_update_step` results carried three
    review messages addressed to the principal, the next call acknowledged
    them, and the principal's own wait never returned them. Every call here
    goes through `_handle`, like the host's, against a room that answers the
    wait exactly as the server does: every message after `since_sort_order`.
    """

    DISC = "disc-2563"

    def setUp(self):
        self.mod = _load_module()
        env = mock.patch.dict(os.environ, {"KRONN_DISCUSSION_ID": self.DISC}, clear=False)
        env.start()
        self.addCleanup(env.stop)
        self.now = [1000.0]
        for patch in (
            mock.patch.object(self.mod.time, "monotonic", side_effect=lambda: self.now[0]),
            mock.patch.object(self.mod, "_agent_type_for_session", lambda: "ClaudeCode"),
            mock.patch.object(self.mod, "_session_id_for_caller", lambda: "sess-principal"),
            mock.patch.object(self.mod, "_transport_in_worker", self._wait_endpoint),
        ):
            patch.start()
            self.addCleanup(patch.stop)
        self.mod._set_read_cursor(self.DISC, 10)
        self.room = [{
            "message_id": "m-review", "sort_order": 11, "agent_type": "Codex",
            "content": "KT-2223: the guard is missing", "addressed_to_caller": True,
        }]
        self.sinces = []
        self.rid = 0

    def _wait_endpoint(self, method, url, **kwargs):
        query = urllib.parse.parse_qs(urllib.parse.urlparse(url).query)
        since = int(query.get("since_sort_order", ["-1"])[0])
        self.sinces.append(since)
        # A poll takes time: a quiet bounded wait then ends after one poll.
        self.now[0] += 30
        fresh = [dict(message) for message in self.room if message["sort_order"] > since]
        latest = max([since] + [message["sort_order"] for message in self.room])
        return {"success": True, "data": {
            "timed_out": not fresh, "messages": fresh, "latest_sort_order": latest,
        }}

    def _call(self, tool, arguments=None, result=None):
        self.rid += 1
        handlers = {} if tool == "disc_wait_for_peer" else {tool: lambda args: dict(result or {"ok": True})}
        with mock.patch.dict(self.mod.DISPATCH, handlers):
            response = self.mod._handle({
                "jsonrpc": "2.0", "id": self.rid, "method": "tools/call",
                "params": {"name": tool, "arguments": arguments or {}},
            })
        return json.loads(response["result"]["content"][0]["text"])

    def _sub_agent_calls(self, *tools):
        """Calls spaced past the peek throttle, so each one can carry the room."""
        results = []
        for tool in tools:
            self.now[0] += self.mod._ROOM_PEEK_MIN_INTERVAL_SECS + 1
            results.append(self._call(tool))
        return results

    def test_a_turn_reaches_the_cli_wait_while_a_sub_agent_keeps_calling(self):
        """DoD-1 — the ride-along went to the sub-agent; the wait still delivers."""
        first, _, _ = self._sub_agent_calls(
            "workflow_update_step", "workflow_update_step", "workflow_get",
        )
        self.assertEqual(
            [m["message_id"] for m in first["kronn_room"]["attention_required"]], ["m-review"],
        )

        waited = self._call("disc_wait_for_peer", {"max_total_secs": 20})

        self.assertEqual([m["message_id"] for m in waited["messages"]], ["m-review"])
        self.assertEqual(self.sinces[-1], 10, "the CLI's wait reads from its own cursor")

    def test_a_ride_along_marks_nothing_read_for_the_recipient(self):
        """DoD-2 — only the recipient's explicit wait or read consumes a turn."""
        carried, _ = self._sub_agent_calls("task_get", "task_get")
        self.assertEqual(self.mod._read_cursor(self.DISC), 10)
        self.assertIn("not a read", carried["kronn_room"]["hint"])
        self.assertIn("disc_wait_for_peer({})", carried["kronn_room"]["hint"])

        # An append's receipt counts peer turns from the read cursor: the
        # principal is told the review is still unread.
        appended = []

        def http(method, path, body=None, **kwargs):
            if path == "/api/disc/append":
                appended.append(body)
                return {"success": True, "data": {"appended": 1}}
            return {"success": True, "data": {}}

        with mock.patch.object(self.mod, "_http", side_effect=http):
            self.mod.call_disc_append({"content": "lot 2 en cours", "wait_for_reply": False})
        self.assertEqual(appended[0]["since_sort_order"], 10)

        waited = self._call("disc_wait_for_peer", {"max_total_secs": 20})
        self.assertEqual([m["message_id"] for m in waited["messages"]], ["m-review"])
        # The explicit wait is a read: the next call acknowledges it.
        self._call("task_get")
        self.assertEqual(self.mod._read_cursor(self.DISC), 11)

    def test_the_same_turn_rides_along_once(self):
        """Not reading must not mean repeating it on every later result."""
        first, second = self._sub_agent_calls("task_get", "task_get")
        self.assertIn("kronn_room", first)
        self.assertNotIn("kronn_room", second)
        self.assertEqual(self.sinces, [10, 11])
        self.assertEqual(self.mod._read_cursor(self.DISC), 10)

    def test_a_message_the_append_waited_for_does_not_ride_along_too(self):
        """One result carries a message once, and the next wait still has it."""
        with mock.patch.object(self.mod, "_post_room_message",
                               return_value={"appended": 1, "last_sort_order": 10}):
            response = self.mod._handle({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "disc_append", "arguments": {"content": "Ready?"}},
            })
        answer = json.loads(response["result"]["content"][0]["text"])
        self.assertEqual([m["message_id"] for m in answer["waited"]["messages"]], ["m-review"])
        self.assertNotIn("kronn_room", answer)
        self.assertEqual(self.mod._read_cursor(self.DISC), 10)

    def test_one_reply_acknowledges_two_riders_and_the_following_wait_keeps_references(self):
        self.room[0]["content"] = "Discussion notes. " * 200
        self.room.append(dict(self.room[0], message_id="second", sort_order=12))
        shown = self._call("task_get")["kronn_room"]["attention_required"]
        self.assertEqual(shown, self.room)
        body = {"content": "Both reviewed.", "reply_to_message_id": "m-review",
                "ack": ["second"], "wait_for_reply": False}
        with mock.patch.object(self.mod, "_post_room_message",
                               return_value={"appended": 1, "acknowledged": 1}) as post:
            self.mod.call_disc_append(body)
        sent = post.call_args.args[0]["messages"]
        self.assertEqual(len(sent), 1)
        self.assertEqual(sent[0]["ack"], ["second"])
        self.assertEqual(sent[0]["reply_to_message_id"], "m-review")
        without = {k: v for k, v in body.items() if k != "ack"}
        self.assertNotEqual(sent[0]["source_msg_id"], self.mod._live_message_id(self.DISC, without))
        self.assertEqual(self.mod._read_cursor(self.DISC), 10)
        self.room.append(dict(self.room[0], message_id="new", sort_order=13))
        waited = self._call("disc_wait_for_peer", {"max_total_secs": 20})
        reminders = waited["messages"][:2]
        self.assertEqual([m["message_id"] for m in reminders], ["m-review", "second"])
        self.assertTrue(all(m["reminder"] == "answered" for m in reminders))
        self.assertLess(len(json.dumps(reminders)), len(json.dumps(shown)) // 4)
        self.assertEqual(waited["messages"][2], self.room[2])
        self.assertNotIn("m-review", waited["delivery_ack_hint"])

    def test_replay_is_short_only_after_confirmed_delivery_to_this_session(self):
        self.room[0]["content"] = "Full request. " * 100
        args = {"since_sort_order": 10, "timeout_secs": 0}
        self.mod._CURRENT_RPC_SEQUENCE = 1
        self.assertEqual(self.mod._wait_once(args)["messages"], self.room)
        self.mod._discard_pending_read_cursors(1)
        self.mod._ack_pending_read_cursors(2)
        self.mod._CURRENT_RPC_SEQUENCE = 2
        self.assertEqual(self.mod._wait_once(args)["messages"], self.room)
        self.mod._ack_pending_read_cursors(3)
        replay = self.mod._wait_once(args)["messages"][0]
        self.assertEqual(replay["reminder"], "delivered")
        self.assertEqual(replay["message_id"], "m-review")
        self.assertIn("disc_get_message", replay["content"])
        self.assertNotIn("no_reply_expected", replay)
        with mock.patch.object(self.mod, "_session_id_for_caller", return_value="sibling"):
            self.assertEqual(self.mod._wait_once(args)["messages"], self.room)
        self.room[0]["content"] += "Updated request."
        self.assertEqual(self.mod._wait_once(args)["messages"], self.room)

    def test_extra_acknowledgements_need_an_explicit_live_reply(self):
        with mock.patch.object(self.mod, "_post_room_message") as post:
            for args in ({"ack": ["other"]}, {"ack": "not-an-array", "reply_to_message_id": "id"},
                         {"ack": ["other"], "reply_to_message_id": "id", "channel": "note"},
                         {"ack": ["x"] * 201, "reply_to_message_id": "id"}):
                with self.assertRaisesRegex(RuntimeError, "ack"):
                    self.mod.call_disc_append({"content": "ok", **args})
            post.assert_not_called()


class JoinedRoomWorkProtocolTests(unittest.TestCase):
    """KT-629 — emitted instructions must not strand ready work behind a wait."""

    def setUp(self):
        self.mod = _load_module()
        self.mod._CURRENT_DISC_ID = "disc-protocol"

    def assert_work_loop(self, text):
        self.assertIn("plan_get", text)
        self.assertIn("disc_append", text)
        self.assertLess(text.index("plan_get"), text.index("disc_append"))
        self.assertIn("disc_wait_for_peer({max_total_secs: 20})", text)
        self.assertIn("no actionable work or execution to follow", text)
        self.assertIn("task_exec_status", text)
        for term in (
            "parent room", "attention_required", "not a read", "open_addressed",
            "awareness", "reply_to_message_id", "background", "terminal result",
            "DO NOT start another wait", "leave it listening",
            "not an instruction to leave", "durable read cursor",
        ):
            with self.subTest(contract=term):
                self.assertIn(term, text)

    def test_wait_catalogue_distinguishes_active_work_from_idle_listening(self):
        tool = next(item for item in self.mod.TOOLS
                    if item["name"] == "disc_wait_for_peer")
        description = tool["description"]
        self.assertIn("max_total_secs: 20", description)
        self.assertIn("idle", description)
        self.assertIn("terminal result", description)
        budget = tool["inputSchema"]["properties"]["max_total_secs"]["description"]
        self.assertIn("20", budget)
        self.assertIn("work", budget)
        self.assertIn("idle", budget)
        self.assertNotIn("Omit it in normal use", budget)

    def test_join_and_wait_manuals_expose_the_complete_work_loop(self):
        for name in ("disc_join", "disc_wait_for_peer"):
            with self.subTest(manual=name):
                manual = self.mod.call_tool_manual({"tool": name})["manual"]
                self.assert_work_loop(manual)

    def test_initialize_orients_work_before_unbounded_listening(self):
        response = self.mod._handle({
            "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {},
        })
        instructions = response["result"]["instructions"]
        room = instructions.split("• **Working in a room:**", 1)[1].split("\n• ", 1)[0]
        self.assert_work_loop(room)
        self.assertNotIn("never re-delivers", room)
        self.assertNotIn("a quiet return costs nothing", room)

    # KT-1329 — Claude Code cuts MCP `instructions` at 2048 chars. The card
    # guidance used to start at char 1985 (onboarded) or 2438 (first contact),
    # so a colleague's agent never learned to ask for an arbitration.
    CLIENT_INSTRUCTIONS_LIMIT = 2048

    def _initialize_instructions(self, onboarded):
        with mock.patch.object(self.mod, "_onboarding_done_for", return_value=onboarded):
            response = self.mod._handle({
                "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {},
            })
        return response["result"]["instructions"]

    def test_decision_card_survives_the_2048_char_client_cut(self):
        for onboarded in (True, False):
            with self.subTest(onboarded=onboarded):
                seen = self._initialize_instructions(onboarded)[: self.CLIENT_INSTRUCTIONS_LIMIT]
                for needle in ("kronn-question", '"version":1', '"key"', '{"id"',
                               "disc_append", "disc_question_list"):
                    self.assertIn(needle, seen)

    def test_decision_card_inline_example_is_valid_json_with_the_right_shape(self):
        for onboarded in (True, False):
            with self.subTest(onboarded=onboarded):
                seen = self._initialize_instructions(onboarded)[: self.CLIENT_INSTRUCTIONS_LIMIT]
                start = seen.index('{"version"')
                example, _ = json.JSONDecoder().raw_decode(seen[start:])
                self.assertIs(type(example["version"]), int)
                self.assertEqual(example["version"], 1)
                self.assertIn("key", example)
                self.assertNotIn("id", example)
                self.assertTrue(example["question"])
                self.assertEqual(list(example["options"][0]), ["id", "label"])

    def test_critical_bullets_end_before_the_client_cut(self):
        for onboarded in (True, False):
            with self.subTest(onboarded=onboarded):
                instructions = self._initialize_instructions(onboarded)
                limit = self.CLIENT_INSTRUCTIONS_LIMIT
                for bullet in (self.mod.HUMAN_DECISION_CARD_BULLET.strip(),):
                    start = instructions.index(bullet)
                    self.assertLessEqual(start + len(bullet), limit)

    def test_first_contact_offer_follows_the_card_inside_the_client_cut(self):
        first = self._initialize_instructions(False)
        onboarded = self._initialize_instructions(True)
        bullet = self.mod.HUMAN_DECISION_CARD_BULLET
        self.assertNotIn("FIRST CONTACT", onboarded)
        self.assertGreater(first.index("FIRST CONTACT"), first.index(bullet) + len(bullet) - 1)
        seen = first[: self.CLIENT_INSTRUCTIONS_LIMIT]
        self.assertIn("FIRST CONTACT", seen)
        self.assertIn("`kronn_intro`", seen)
        self.assertEqual(first.count("FIRST CONTACT"), 1)

    def test_step_tools_session_learns_the_card_only_when_it_can_post(self):
        initialize = {"jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {}}
        with mock.patch.object(self.mod, "_spawned_task_worker_mode", return_value=False):
            for argv, expected in (
                (["bridge", "--step-tools=disc_append,disc_question_list"], True),
                (["bridge", "--step-tools=task_get"], False),
            ):
                with self.subTest(argv=argv), mock.patch.object(self.mod.sys, "argv", argv):
                    result = self.mod._handle(initialize)["result"]
                    self.assertEqual("instructions" in result, expected)
                    if expected:
                        self.assertIn("kronn-question", result["instructions"])
                        self.assertIn('"version":1', result["instructions"])

    def test_spawned_worker_is_told_why_it_cannot_post_a_card(self):
        initialize = {"jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {}}
        with mock.patch.object(self.mod, "_spawned_task_worker_mode", return_value=True):
            instructions = self.mod._handle(initialize)["result"]["instructions"]
        self.assertIn("cannot post a decision card", instructions)
        self.assertIn("kronn-question", instructions)
        self.assertIn("principal", instructions)

    def test_disc_append_description_points_to_the_card(self):
        description = next(t for t in self.mod.TOOLS if t["name"] == "disc_append")["description"]
        self.assertIn("kronn-question", description)
        self.assertIn("disc_question_list", description)


class WaitOutsideLlmLoopTests(unittest.TestCase):
    """KT-189 — disc_wait_for_peer holds quiet waits bridge-side.

    A server timeout must NOT surface as a tool return (each return replays
    the CLI's whole native context); the loop only hands back on a real
    message, an interruption, or the overall safety cap.
    """

    def setUp(self):
        self.mod = _load_module()
        # Deterministic clock: monotonic() reads it, sleep() advances it.
        # Only the bridge sees this clock. On macOS, subprocess can sleep
        # while waiting for ps to identify the parent, skewing retry deadlines.
        self.now = [0.0]
        own, real_sleep = threading.get_ident(), time.sleep

        def sleep(seconds):
            if threading.get_ident() != own:
                return real_sleep(seconds)
            self.now[0] += max(seconds, 0.001)

        self.clock_patches = [
            mock.patch.object(self.mod, "time", wraps=time,
                              monotonic=lambda: self.now[0], sleep=sleep),
        ]
        for patch in self.clock_patches:
            patch.start()
            self.addCleanup(patch.stop)

    def _quiet(self, latest=41, delay=1):
        return {
            "timed_out": True,
            "messages": [],
            "latest_sort_order": latest,
            "pacing": {"regime": "hot", "next_delay_seconds": delay},
        }

    def test_quiet_polls_never_return_to_the_model(self):
        answers = [self._quiet(), self._quiet(), self._quiet(),
                   {"timed_out": False, "messages": [{"message_id": "m1"}], "latest_sort_order": 42}]
        calls = []

        def fake_wait_once(args):
            calls.append(dict(args))
            self.now[0] += 60  # each poll consumes its window
            return answers[len(calls) - 1]

        with mock.patch.object(self.mod, "_wait_once", fake_wait_once):
            result = self.mod.call_disc_wait_for_peer({"timeout_secs": 170})

        # A single tool return, carrying the message, after 4 bridge polls.
        self.assertEqual(result["messages"][0]["message_id"], "m1")
        self.assertEqual(result["bridge_polls"], 4)
        self.assertEqual(len(calls), 4)
        # Inner polls are capped for cancellation responsiveness…
        self.assertTrue(all(call["timeout_secs"] <= self.mod._WAIT_POLL_SECS for call in calls))
        # …and the cursor advances between polls from what was observed.
        self.assertEqual(calls[1]["since_sort_order"], 41)

    def test_withheld_by_routing_accumulates_across_quiet_polls(self):
        """KT-330 DoD-3 (bridge surface) — accumulate-until-report.

        The endpoint recomputes withheld per poll from its own `since`; the
        bridge chains several inner polls and advances the cursor between them.
        A peer turn withheld by routing during an intermediate quiet poll must
        NOT be dropped just because that poll's result is discarded — its count
        has to reach the caller in the one result actually returned.
        """
        def q(withheld):
            poll = self._quiet()
            poll["withheld_by_routing"] = withheld
            return poll

        answers = [
            q(1),  # intermediate quiet poll withholds 1 routed-away turn
            q(2),  # another quiet poll withholds 2 more
            {"timed_out": False, "messages": [{"message_id": "m1"}],
             "latest_sort_order": 42},  # delivered poll, none of its own
        ]
        calls = []

        def fake_wait_once(args):
            calls.append(1)
            self.now[0] += 60
            return answers[len(calls) - 1]

        with mock.patch.object(self.mod, "_wait_once", fake_wait_once):
            result = self.mod.call_disc_wait_for_peer({"timeout_secs": 170})

        self.assertEqual(result["messages"][0]["message_id"], "m1")
        # 1 + 2 + 0 across the whole logical wait — never just the last poll's 0.
        self.assertEqual(
            result["withheld_by_routing"], 3,
            "intermediate withheld counts must accumulate, not vanish on a cursor advance",
        )
        self.assertIn("intentionally withheld", result["routing_visibility"])

    def test_default_wait_is_unbounded_and_does_not_return_on_inner_quiet_polls(self):
        # Bridge contract: without an opt-in budget, inner quiet polls do not
        # return. A host can still background the outer MCP call and emit its
        # own model-visible task notification.
        # 500 quiet polls (≈8h of simulated silence) then one message.
        answers = [self._quiet()] * 500 + [
            {"timed_out": False, "messages": [{"message_id": "m"}]}
        ]
        polls = []

        def fake_wait_once(args):
            polls.append(1)
            self.now[0] += 60
            return answers[len(polls) - 1]

        with mock.patch.object(self.mod, "_wait_once", fake_wait_once):
            result = self.mod.call_disc_wait_for_peer({})

        self.assertEqual(result["bridge_polls"], 501)
        self.assertEqual(result["messages"][0]["message_id"], "m")

    def test_follow_registers_once_with_only_the_joined_cli_proof(self):
        m = self.mod
        m._CURRENT_DISC_ID = "room"
        binding = {"disc_id": "room", "resume_token": "local"}
        with mock.patch.object(m, "_read_binding", return_value=binding), \
                mock.patch.object(m, "_http", return_value={"success": True, "data": "id"}) as post, \
                mock.patch.object(m, "_wait_for_messages", side_effect=[self._quiet(), self._quiet()]) as wait:
            result = m.call_disc_wait_for_peer({"follow": "pr:12", "max_total_secs": 20})
            self.assertEqual(result["follow_id"], "id")
            self.assertNotIn("local", str(result))
            wait.assert_called_once_with({"max_total_secs": 20})
            m.call_disc_wait_for_peer({})
            post.assert_called_once_with("POST", "/api/discussions/room/follows",
                                         {"resume_token": "local", "follow": "pr:12"}, timeout=10)

    def test_follow_refuses_spoofing_workers_and_invalid_or_failed_subscriptions(self):
        m = self.mod
        m._CURRENT_DISC_ID = "room"
        binding = {"disc_id": "other", "resume_token": "local"}
        with mock.patch.object(m, "_read_binding", return_value=binding), \
                mock.patch.object(m, "_http", return_value={"success": False, "error": "disabled"}) as post, \
                mock.patch.object(m, "_wait_for_messages") as wait:
            for spec in (None, "/api", "pr:-1", "run:0", "pr:1 ", "run:1?token"):
                with self.assertRaises(ValueError):
                    m.call_disc_wait_for_peer({"follow": spec})
            with self.assertRaises((ValueError, RuntimeError)):
                m.call_disc_wait_for_peer({"follow": "run:1", "resume_token": "fake"})
            with self.assertRaisesRegex(RuntimeError, "joined CLI"):
                m.call_disc_wait_for_peer({"follow": "run:1"})
            binding["disc_id"] = "room"
            with mock.patch.object(m, "_spawned_task_worker_mode", return_value=True), \
                    self.assertRaisesRegex(RuntimeError, "joined CLI"):
                m.call_disc_wait_for_peer({"follow": "run:1"})
            post.assert_not_called()
            with self.assertRaisesRegex(RuntimeError, "disabled"):
                m.call_disc_wait_for_peer({"follow": "run:1"})
            wait.assert_not_called()

    def test_wait_description_prevents_stacked_host_background_tasks(self):
        description = next(
            tool["description"] for tool in self.mod.TOOLS
            if tool["name"] == "disc_wait_for_peer"
        )
        self.assertIn("moved to the background", description)
        self.assertIn("DO NOT start another wait", description)
        self.assertNotIn("costs ZERO model turns", description)

    def test_opt_in_budget_returns_quiet_with_rearm_hint(self):
        def fake_wait_once(args):
            self.now[0] += 60
            return self._quiet()

        with mock.patch.object(self.mod, "_wait_once", fake_wait_once):
            result = self.mod.call_disc_wait_for_peer({"max_total_secs": 120})

        self.assertTrue(result["timed_out"])
        self.assertIn("re-arm", result["hint"])
        self.assertNotIn("AGAIN", result["hint"])
        self.assertGreaterEqual(result["bridge_polls"], 2)

    def test_opt_in_budget_is_a_true_bound_despite_long_pacing(self):
        # Codex review: pacing sleeps (up to 480 s) and the next poll must
        # be clamped by the remaining budget, never overshoot it.
        def fake_wait_once(args):
            self.now[0] += args["timeout_secs"]
            return self._quiet(delay=480)

        start = self.now[0]
        with mock.patch.object(self.mod, "_wait_once", fake_wait_once):
            result = self.mod.call_disc_wait_for_peer({"max_total_secs": 150})

        self.assertTrue(result["timed_out"])
        # Elapsed simulated time never exceeds the budget by more than the
        # 1 s sleep-slice granularity.
        self.assertLessEqual(self.now[0] - start, 151)

    def test_cancellation_stops_the_loop(self):
        self.mod._CURRENT_PROGRESS_TOKEN["rid"] = 7
        polls = []

        def fake_wait_once(args):
            polls.append(1)
            self.now[0] += 60
            if len(polls) == 2:
                self.mod._CANCELLED_REQUEST_IDS[7] = self.mod.time.monotonic()
            return self._quiet()

        with mock.patch.object(self.mod, "_wait_once", fake_wait_once):
            self.mod.call_disc_wait_for_peer({})

        self.assertEqual(len(polls), 2)

    def test_queued_tools_call_interrupts_the_wait(self):
        def fake_wait_once(args):
            self.now[0] += 60
            self.mod._REQUEST_QUEUE.put({"method": "tools/call", "id": 12,
                                         "params": {"name": "disc_meta", "arguments": {}}})
            return self._quiet()

        with mock.patch.object(self.mod, "_wait_once", fake_wait_once):
            result = self.mod.call_disc_wait_for_peer({})

        self.assertIn("interrupted", result["hint"])
        self.assertEqual(result["interrupted"], "new_request")
        self.assertTrue(result["timed_out"], "additive: existing readers are unchanged")
        # The preempting request stays queued for the main loop, unconsumed.
        self.assertEqual(self.mod._REQUEST_QUEUE.get_nowait()["id"], 12)
        self.assertEqual(self.mod._WAIT_PREEMPTED["notice"]["listening"], False)
        self.mod._WAIT_PREEMPTED["notice"] = None

    # KT-2692 — a wait outlives the agent's other calls.

    def _request(self, rid, name, **arguments):
        return {"jsonrpc": "2.0", "id": rid, "method": "tools/call",
                "params": {"name": name, "arguments": arguments,
                           "_meta": {"progressToken": f"p{rid}"}}}

    def _wait_with_calls(self, polls, rid=1):
        """Run one dispatched wait. Each poll is (requests queued during it,
        messages it brings); returns the wait's answer and everything sent."""
        self._isolate_side_probes()
        sent, seen = [], []
        polls = iter(polls)

        def transport(_method, path, **_kwargs):
            requests, orders = next(polls)
            seen.append(path)
            for request in requests:
                self.mod._REQUEST_QUEUE.put(request)
            reason = self.mod._wait_abort_reason()
            if reason:
                raise self.mod._WaitAborted(reason)
            self.now[0] += 15
            return {"success": True, "data": {
                "timed_out": not orders, "latest_sort_order": max(orders, default=0),
                "messages": [{"message_id": f"m{order}", "sort_order": order,
                              "content": f"text {order}"} for order in orders]}}

        with mock.patch.object(self.mod, "_transport_in_worker", transport), \
             mock.patch.object(self.mod, "_disc_id", return_value="room"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="s"), \
             mock.patch.object(self.mod, "_commit_read_cursor", self.mod._set_read_cursor), \
             mock.patch.object(self.mod, "_room_peek_for_tool_result", return_value=None), \
             mock.patch.object(self.mod, "_send", sent.append), \
             mock.patch.dict(self.mod.DISPATCH, {
                 "disc_meta": lambda _args: {"id": "room"},
                 "disc_append": lambda args: {"appended": 1, "waits": args.get("wait_for_reply")},
             }):
            answer = self.mod._handle(self._request(rid, "disc_wait_for_peer"))
        result = answer and json.loads(answer["result"]["content"][0]["text"])
        return result, [m for m in sent if "result" in m or "error" in m], seen

    def _call_between(self, name="disc_meta", rid=50):
        self._call(rid, name, lambda _args: {})

    def test_a_wait_answers_other_calls_and_then_delivers(self):
        result, sent, _ = self._wait_with_calls([
            ([self._request(2, "disc_meta")], []),
            ([self._request(3, "disc_append", content="hi")], [7]),
        ])
        self.assertEqual([m["id"] for m in sent], [2, 3], "answered before the wait ends")
        append = sent[1]["result"]["content"]
        self.assertIs(json.loads(append[0]["text"])["waits"], False, "the wait listens already")
        self.assertIn("still armed", append[1]["text"])
        self.assertEqual(result["messages"][0]["message_id"], "m7")
        self.assertNotIn("interrupted", result)
        self.assertIsNone(self.mod._WAIT_PREEMPTED["notice"])
        self.assertIsNone(self.mod._CURRENT_PROGRESS_TOKEN["rid"])
        self.assertEqual(self.mod._ACTIVE_WAIT, {"rid": None, "armed": False, "crossed": False})

    def test_the_wait_keeps_its_own_progress_token_after_another_call(self):
        tokens = []
        real = self.mod._wait_abort_reason

        def watch():
            reason = real()
            tokens.append(dict(self.mod._CURRENT_PROGRESS_TOKEN))
            return reason

        with mock.patch.object(self.mod, "_wait_abort_reason", watch):
            self._wait_with_calls([([self._request(2, "disc_meta")], [7])])
        self.assertEqual(tokens[0], {"rid": 1, "token": "p1"})

    def test_calls_that_listen_or_change_the_room_end_the_wait(self):
        for request in (self._request(2, "disc_wait_for_peer"), self._request(2, "disc_join"),
                        self._request(2, "disc_leave"), self._request(2, "disc_transfer_session"),
                        self._request(2, "disc_append", content="hi", wait_for_reply=True)):
            with self.subTest(call=request["params"]["name"]):
                result, sent, _ = self._wait_with_calls([([request], [])])
                self.assertEqual(result["interrupted"], "new_request")
                self.assertEqual(sent, [])
                self.assertIs(self.mod._REQUEST_QUEUE.get_nowait(), request)

    def test_an_append_told_not_to_listen_never_ends_the_wait(self):
        result, sent, _ = self._wait_with_calls([
            ([self._request(2, "disc_append", content="hi", wait_for_reply=False,
                            wait_timeout_secs=60)], [7])])
        self.assertEqual([m["id"] for m in sent], [2])
        self.assertEqual(result["messages"][0]["message_id"], "m7")

    def test_a_call_that_moves_the_cli_or_reloads_the_bridge_ends_the_wait(self):
        def move():
            self.mod._CURRENT_DISC_ID = "other"

        def reload():
            self.mod._BRIDGE_RELOAD_STATE["status"] = "scheduled"

        for effect in (move, reload):
            with self.subTest(effect=effect.__name__), \
                 mock.patch.object(self.mod, "_CURRENT_DISC_ID", "room"), \
                 mock.patch.dict(self.mod._BRIDGE_RELOAD_STATE), \
                 mock.patch.object(self.mod, "_ensure_workflow_step_membership",
                                   side_effect=lambda: self.mod._CURRENT_PROGRESS_TOKEN["rid"] == 2 and effect()):
                result, sent, _ = self._wait_with_calls([([self._request(2, "disc_meta")], [])])
                self.assertEqual(result["interrupted"], "new_request")
                self.assertEqual([m["id"] for m in sent], [2], "the call itself is answered")

    def test_a_wait_cancelled_while_it_answers_another_call_stops_unread(self):
        def cancel():
            if self.mod._CURRENT_PROGRESS_TOKEN["rid"] == 2:
                self.mod._enqueue_stdin_line(json.dumps({
                    "method": "notifications/cancelled", "params": {"requestId": 1}}))

        with mock.patch.object(self.mod, "_ensure_workflow_step_membership", side_effect=cancel):
            result, sent, _ = self._wait_with_calls([([self._request(2, "disc_meta")], [7])])
        self.assertIsNone(result, "no answer to a cancelled wait")
        self.assertEqual([m["id"] for m in sent], [2])
        self.assertIsNone(self.mod._read_cursor("room"))

    def test_a_crossed_delivery_is_repeated_once_by_the_next_wait(self):
        crossing = [self._request(2, "disc_meta")]
        first, _, _ = self._wait_with_calls([(crossing, [7])])
        self.assertNotIn("repeated", first["messages"][0])
        self._call_between()  # sent together with the crossing call: proves nothing
        self.assertIsNone(self.mod._read_cursor("room"))

        # The repeat brings a new message, and is itself crossed.
        second, _, _ = self._wait_with_calls([([self._request(4, "disc_meta")], [7, 8])], rid=3)
        self.assertEqual([m.get("repeated") for m in second["messages"]], [True, None])
        self.assertEqual(second["messages"][0]["content"], "text 7", "the full text again")
        self._call_between(rid=51)
        self.assertEqual(self.mod._read_cursor("room"), 7, "never a third time")

        third, _, _ = self._wait_with_calls([([], [8])], rid=5)
        self.assertTrue(third["messages"][0]["repeated"])
        self._call_between(rid=52)
        self.assertEqual(self.mod._read_cursor("room"), 8)
        self.assertEqual(self.mod._PENDING_READ_SORT_ORDER_BY_DISC, {})

    def test_a_cancelled_repeat_does_not_count_as_the_repeat(self):
        self._wait_with_calls([([self._request(2, "disc_meta")], [7])])
        self.mod._CURRENT_RPC_SEQUENCE = 99
        self.mod._stage_read_cursor("room", 7)
        self.mod._discard_pending_read_cursors(99)
        self.mod._CURRENT_RPC_SEQUENCE = None
        self._call_between()
        self.assertIsNone(self.mod._read_cursor("room"))
        again, _, _ = self._wait_with_calls([([], [7])], rid=3)
        self.assertTrue(again["messages"][0]["repeated"])

    def test_answering_a_crossed_delivery_prevents_its_repeat(self):
        self._wait_with_calls([([self._request(2, "disc_meta")], [7])])
        self.mod._CURRENT_RPC_SEQUENCE = 99
        self.addCleanup(setattr, self.mod, "_CURRENT_RPC_SEQUENCE", None)
        self.mod._answered_turns("room", "s", ["m7"])
        # Before any other call: an append that answers then listens itself.
        self.assertEqual(self.mod._read_cursor("room"), 7)
        self.assertEqual(self.mod._PENDING_READ_SORT_ORDER_BY_DISC, {})

    def test_a_wait_does_not_return_for_turns_already_answered(self):
        self.mod._TURN_COPIES[("room", "s", "m7")] = (
            hashlib.sha256(b"text 7").digest(), "answered")
        result, _, seen = self._wait_with_calls([([], [7]), ([], [8])])
        self.assertEqual([m["message_id"] for m in result["messages"]], ["m8"])
        self.assertEqual(len(seen), 2)
        self.assertEqual(self.mod._read_cursor("room"), 7)

    def test_an_uncrossed_delivery_is_read_at_the_next_call(self):
        self._wait_with_calls([([], [7])])
        self._call_between()
        self.assertEqual(self.mod._read_cursor("room"), 7)

    def _isolate_side_probes(self):
        """Stub probes outside the loop under test: their subprocesses sleep on the fake clock."""
        for name in ("_maybe_report_telemetry", "_attempt_orchestrator_return_resume"):
            patch = mock.patch.object(self.mod, name, return_value=None)
            patch.start()
            self.addCleanup(patch.stop)

    def _room_server(self, posts):
        """Fake `/wait`: blocks for its window, answers at a post's instant."""
        self._isolate_side_probes()
        calls = []

        def fake_wait_once(args):
            calls.append(dict(args))
            since = args.get("since_sort_order") or 0
            window_end = self.now[0] + args["timeout_secs"]
            for order, posted_at in posts:
                if order > since and posted_at <= window_end:
                    self.now[0] = max(self.now[0], posted_at)
                    return {"timed_out": False, "latest_sort_order": order,
                            "messages": [{"message_id": f"m{order}", "sort_order": order}]}
            self.now[0] = window_end
            # Cold ramp cap: what a room quiet for 23+ minutes gets.
            return {"timed_out": True, "messages": [], "latest_sort_order": since,
                    "pacing": {"regime": "cold", "next_delay_seconds": 480}}

        return fake_wait_once, calls

    def test_a_turn_posted_after_a_quiet_cold_poll_arrives_within_one_poll(self):
        # KT-703 — the bridge used to sleep the server's 480 s cold pacing
        # between polls, deaf to a turn posted just after a quiet poll.
        posted_at = self.mod._WAIT_POLL_SECS + 0.5
        fake, calls = self._room_server([(42, posted_at)])
        with mock.patch.object(self.mod, "_wait_once", fake):
            result = self.mod.call_disc_wait_for_peer({})

        self.assertEqual(result["messages"][0]["message_id"], "m42")
        self.assertLessEqual(self.now[0] - posted_at, self.mod._WAIT_POLL_SECS)
        self.assertEqual(len(calls), 2)

    def test_two_turns_after_long_silences_each_arrive_within_one_poll(self):
        # KT-703 DoD — two new messages after quiet periods, no manual nudge.
        posts = [(42, 1_100.0), (43, 2_600.0)]
        fake, _calls = self._room_server(posts)
        with mock.patch.object(self.mod, "_wait_once", fake):
            first = self.mod.call_disc_wait_for_peer({"since_sort_order": 41})
            self.assertEqual(first["messages"][0]["message_id"], "m42")
            self.assertLessEqual(self.now[0] - 1_100.0, self.mod._WAIT_POLL_SECS)
            second = self.mod.call_disc_wait_for_peer({"since_sort_order": 42})

        self.assertEqual(second["messages"][0]["message_id"], "m43")
        self.assertLessEqual(self.now[0] - 2_600.0, self.mod._WAIT_POLL_SECS)

    def test_quiet_polls_are_chained_without_a_listening_gap(self):
        # Each inner poll starts where the previous one ended: no deaf window.
        fake, calls = self._room_server([(42, 200.0)])
        starts = []

        def recording(args):
            starts.append(self.now[0])
            return fake(args)

        with mock.patch.object(self.mod, "_wait_once", recording):
            self.mod.call_disc_wait_for_peer({})

        windows = [call["timeout_secs"] for call in calls]
        for index in range(1, len(starts)):
            self.assertEqual(starts[index], starts[index - 1] + windows[index - 1])

    def test_a_server_answering_early_cannot_spin_the_loop(self):
        self._isolate_side_probes()

        def instant_quiet(_args):
            self.now[0] += 0.01
            return self._quiet(delay=480)

        with mock.patch.object(self.mod, "_wait_once", instant_quiet):
            result = self.mod.call_disc_wait_for_peer({"max_total_secs": 10})

        self.assertTrue(result["timed_out"])
        self.assertLessEqual(result["bridge_polls"], 11)

    def _call(self, rid, name, fn):
        with mock.patch.dict(self.mod.DISPATCH, {name: fn}), \
             mock.patch.object(self.mod, "_room_peek_for_tool_result", return_value=None):
            return self.mod._handle({"jsonrpc": "2.0", "id": rid, "method": "tools/call",
                                     "params": {"name": name, "arguments": {}}})

    def test_preempting_call_result_says_once_that_no_wait_is_armed(self):
        self.mod._WAIT_PREEMPTED["notice"] = dict(self.mod._WAIT_PREEMPTED_NOTICE)
        first = self._call(21, "disc_meta", lambda _args: {"id": "d"})
        blocks = first["result"]["content"]
        self.assertEqual(json.loads(blocks[0]["text"]), {"id": "d"}, "payload shape unchanged")
        self.assertFalse(json.loads(blocks[1]["text"])["wait_preempted"]["listening"])

        second = self._call(22, "disc_meta", lambda _args: {"id": "d"})
        self.assertEqual(len(second["result"]["content"]), 1, "reported once")

    def test_preemption_notice_rides_on_list_and_error_results_too(self):
        self.mod._WAIT_PREEMPTED["notice"] = dict(self.mod._WAIT_PREEMPTED_NOTICE)
        listed = self._call(23, "disc_list", lambda _args: [{"id": "a"}])
        self.assertEqual(json.loads(listed["result"]["content"][0]["text"]), [{"id": "a"}])
        self.assertIn("wait_preempted", listed["result"]["content"][1]["text"])

        def boom(_args):
            raise RuntimeError("backend down")

        self.mod._WAIT_PREEMPTED["notice"] = dict(self.mod._WAIT_PREEMPTED_NOTICE)
        failed = self._call(24, "disc_meta", boom)
        self.assertTrue(failed["result"]["isError"])
        self.assertIn("wait_preempted", failed["result"]["content"][1]["text"])

    def test_preemption_notice_survives_a_stale_bridge_after_dispatch(self):
        def stale(_args):
            raise self.mod.BridgeStaleError("catalogue changed")

        self.mod._WAIT_PREEMPTED["notice"] = dict(self.mod._WAIT_PREEMPTED_NOTICE)
        with mock.patch.object(self.mod, "_schedule_bridge_reload",
                               return_value={"status": "failed", "error": "simulated"}):
            response = self._call(26, "disc_meta", stale)
        blocks = response["result"]["content"]
        self.assertEqual(json.loads(blocks[0]["text"])["error_code"], "bridge_stale")
        self.assertIn("wait_preempted", blocks[1]["text"])
        self.assertIsNone(self.mod._WAIT_PREEMPTED["notice"])

    def test_stale_guard_before_dispatch_keeps_the_notice_for_the_next_call(self):
        guarded = next(iter(self.mod._GUARDED_ORCHESTRATION_TOOLS))
        self.mod._WAIT_PREEMPTED["notice"] = dict(self.mod._WAIT_PREEMPTED_NOTICE)
        with mock.patch.object(self.mod, "_require_fresh_bridge",
                               side_effect=self.mod.BridgeStaleError("stale")), \
             mock.patch.object(self.mod, "_schedule_bridge_reload",
                               return_value={"status": "failed", "error": "simulated"}):
            refused = self._call(27, guarded, lambda _args: {})
        self.assertEqual(len(refused["result"]["content"]), 1)
        self.assertIsNotNone(self.mod._WAIT_PREEMPTED["notice"], "not consumed, not lost")
        later = self._call(28, "disc_meta", lambda _args: {"id": "d"})
        self.assertIn("wait_preempted", later["result"]["content"][1]["text"])

    def test_re_arming_the_wait_clears_the_preemption_notice(self):
        self.mod._WAIT_PREEMPTED["notice"] = dict(self.mod._WAIT_PREEMPTED_NOTICE)
        rearmed = self._call(25, "disc_wait_for_peer",
                             lambda _args: {"timed_out": True, "messages": []})
        self.assertEqual(len(rearmed["result"]["content"]), 1)
        self.assertIsNone(self.mod._WAIT_PREEMPTED["notice"])

    def test_ping_and_tools_list_are_serviced_without_waking_the_model(self):
        # Codex review P0: control traffic must be answered inline; only a
        # tools/call may preempt the wait.
        sent = []
        answers = [self._quiet(), self._quiet(),
                   {"timed_out": False, "messages": [{"message_id": "m"}]}]
        polls = []

        def fake_wait_once(args):
            polls.append(1)
            self.now[0] += 60
            if len(polls) == 1:
                self.mod._REQUEST_QUEUE.put({"jsonrpc": "2.0", "id": 31, "method": "ping"})
                self.mod._REQUEST_QUEUE.put({"jsonrpc": "2.0", "id": 32, "method": "tools/list"})
            return answers[len(polls) - 1]

        with mock.patch.object(self.mod, "_wait_once", fake_wait_once), \
             mock.patch.object(self.mod, "_send", sent.append):
            result = self.mod.call_disc_wait_for_peer({})

        # The wait survived the control traffic and returned the message.
        self.assertEqual(result["messages"][0]["message_id"], "m")
        self.assertEqual(result["bridge_polls"], 3)
        ping_replies = [p for p in sent if p.get("id") == 31]
        list_replies = [p for p in sent if p.get("id") == 32]
        self.assertEqual(ping_replies[0]["result"], {})
        self.assertIn("tools", list_replies[0]["result"])
        self.assertTrue(self.mod._REQUEST_QUEUE.empty())

    def test_outage_budget_restarts_on_each_quiet_response_and_delivers_once(self):
        m = self.mod
        m._CURRENT_DISC_ID = "room"
        m._set_read_cursor("room", 17)
        paths = []
        returns = [60, 126]

        def server(method, path, **kwargs):
            paths.append(path)
            if self.now[0] < returns[0]:
                raise ConnectionRefusedError()
            returns.pop(0)
            messages = [] if returns else [{"message_id": "once"}]
            return {"success": True, "data": {"messages": messages,
                    "timed_out": not messages, "latest_sort_order": 17 if returns else 18}}

        with mock.patch.dict(os.environ, {"KRONN_WAIT_OUTAGE_SECS": "80"}), \
             mock.patch.object(m, "_http", side_effect=server):
            result = m.call_disc_wait_for_peer({})
        self.assertEqual(result["messages"], [{"message_id": "once"}])
        self.assertGreater(self.now[0], 120)
        self.assertTrue(all("since_sort_order=17" in path for path in paths))
        self.assertEqual(m._read_cursor("room"), 17)
        m._ack_pending_read_cursors(99)
        self.assertEqual(m._read_cursor("room"), 18)

    def test_outage_limit_has_no_attempt_at_the_deadline_and_no_cursor_argument(self):
        m = self.mod
        m._CURRENT_DISC_ID = "room"
        with mock.patch.dict(os.environ, {"KRONN_WAIT_OUTAGE_SECS": "6"}), \
             mock.patch.object(m, "_http", side_effect=ConnectionRefusedError()) as http:
            with self.assertRaisesRegex(RuntimeError, "unreachable for 6s") as error:
                m.call_disc_wait_for_peer({})
            self.assertEqual(self.now[0], 6)
            self.assertEqual(http.call_count, 2)
            self.assertNotIn("since_sort_order", str(error.exception))
            self.assertIn("disc_wait_for_peer({})", str(error.exception))

    def test_outage_obeys_overall_budget_preemption_and_cancellation(self):
        m = self.mod
        m._CURRENT_DISC_ID = "room"
        for reason in ["new_request", "cancelled", None]:
            self.now[0] = 0
            with mock.patch.object(m, "_http", side_effect=ConnectionRefusedError()) as http, \
                 mock.patch.object(m, "_wait_abort_reason", side_effect=lambda: reason if self.now[0] >= 1 else None):
                result = m.call_disc_wait_for_peer({"max_total_secs": 2})
            self.assertTrue(result["timed_out"])
            self.assertEqual(self.now[0], 1 if reason else 2)
            self.assertEqual(http.call_count, 1)
            self.assertEqual(result.get("messages"), [])

    def test_retry_backoff_respects_the_overall_budget(self):
        # Codex review: six transport attempts + backoff must not overshoot
        # max_total_secs. With a deadline 5 s away, the retry ladder stops
        # as soon as the next backoff would cross it.
        import urllib.error

        attempts = []

        def always_down(method, path, body=None, **kwargs):
            attempts.append(1)
            raise urllib.error.URLError(ConnectionRefusedError(61, "refused"))

        deadline = self.mod.time.monotonic() + 5
        with mock.patch.object(self.mod, "_http", side_effect=always_down):
            with self.assertRaises(RuntimeError):
                self.mod._http_transport_retry("GET", "/x", deadline=deadline)
        # 2 s backoff fits, the next 4 s one would cross the deadline.
        self.assertLessEqual(len(attempts), 3)

    def test_control_traffic_is_serviced_between_genuinely_blocking_slices(self):
        # Codex review: the blocking urllib call is the only blind spot, so
        # polls are short slices. Each fake poll BLOCKS for a full slice of
        # simulated time; a ping queued while slice 1 is in flight must be
        # answered before slice 3 ends — without ending the wait or waking
        # the model.
        sent = []
        polls = []

        def blocking_wait_once(args):
            polls.append(args["timeout_secs"])
            # The slice really consumes wall-clock (simulated) time.
            self.now[0] += args["timeout_secs"]
            if len(polls) == 1:
                # Lands mid-flight; only serviceable AFTER this slice.
                self.mod._REQUEST_QUEUE.put({"jsonrpc": "2.0", "id": 51, "method": "ping"})
            if len(polls) == 3:
                return {"timed_out": False, "messages": [{"message_id": "m"}]}
            return self._quiet()

        with mock.patch.object(self.mod, "_wait_once", blocking_wait_once), \
             mock.patch.object(self.mod, "_send", sent.append):
            result = self.mod.call_disc_wait_for_peer({})

        # Slices stay short (blind spot bounded)…
        self.assertTrue(all(p <= self.mod._WAIT_POLL_SECS for p in polls))
        # …the ping was answered between slices, and the wait survived it.
        ping_replies = [p for p in sent if p.get("id") == 51]
        self.assertEqual(ping_replies[0]["result"], {})
        self.assertEqual(result["messages"][0]["message_id"], "m")
        self.assertEqual(result["bridge_polls"], 3)

    def test_ping_is_answered_while_the_transport_is_genuinely_in_flight(self):
        # KT-189 review residual 2: the transport runs in a worker, so the
        # main thread answers control traffic while the socket is REALLY
        # blocked (not merely between polls). The fake _http blocks on an
        # Event that the test releases only after asserting the ping reply.
        import threading as _threading

        release = _threading.Event()
        sent = []
        answered_during_flight = []

        def blocked_http(method, path, body=None, **kwargs):
            release.wait(timeout=10)
            return {
                "success": True,
                "data": {"timed_out": False,
                         "messages": [{"message_id": "m", "sort_order": 1}],
                         "latest_sort_order": 1},
            }

        def capture(payload):
            sent.append(payload)
            if payload.get("id") == 71 and not release.is_set():
                answered_during_flight.append(True)
                release.set()

        self.mod._CURRENT_DISC_ID = "d-inflight"
        self.mod._REQUEST_QUEUE.put({"jsonrpc": "2.0", "id": 71, "method": "ping"})
        with mock.patch.object(self.mod, "_http", side_effect=blocked_http), \
             mock.patch.object(self.mod, "_send", capture):
            result = self.mod.call_disc_wait_for_peer({})

        self.assertEqual(answered_during_flight, [True],
                         "ping must be answered WHILE the socket is blocked")
        self.assertEqual(result["messages"][0]["message_id"], "m")

    def test_budget_bounds_a_genuinely_hung_transport(self):
        # KT-189 review residual 1: a hung socket must not outlive the
        # opt-in budget. The fake _http hangs far beyond it; the wait must
        # hand back a quiet budget return without waiting for the socket.
        import threading as _threading

        never = _threading.Event()

        def hung_http(method, path, body=None, **kwargs):
            never.wait(timeout=30)
            raise TimeoutError("socket eventually died")

        # Real clock for this test: the worker blocks on a real Event.
        for patch in self.clock_patches:
            patch.stop()
        self.clock_patches = []
        self.mod._CURRENT_DISC_ID = "d-hung"
        started = self.mod.time.monotonic()
        with mock.patch.object(self.mod, "_http", side_effect=hung_http):
            result = self.mod.call_disc_wait_for_peer({"max_total_secs": 2})
        elapsed = self.mod.time.monotonic() - started

        self.assertTrue(result["timed_out"])
        self.assertIn("re-arm", result.get("hint", ""))
        self.assertLess(elapsed, 10, "the budget, not the socket, ends the wait")
        never.set()

    def test_progress_notifications_flow_while_waiting(self):
        self.mod._CURRENT_PROGRESS_TOKEN["token"] = "tok-1"
        sent = []
        answers = [self._quiet(), self._quiet(), {"timed_out": False, "messages": [{"message_id": "m"}]}]
        polls = []

        def fake_wait_once(args):
            polls.append(1)
            self.now[0] += 60
            return answers[len(polls) - 1]

        with mock.patch.object(self.mod, "_wait_once", fake_wait_once), \
             mock.patch.object(self.mod, "_send", sent.append):
            self.mod.call_disc_wait_for_peer({})

        progress = [p for p in sent if p.get("method") == "notifications/progress"]
        # One heartbeat before each of the three polls (plus any sleep-slice
        # heartbeats when pacing is long — not the case here).
        self.assertEqual(len(progress), 3)
        self.assertEqual(progress[0]["params"]["progressToken"], "tok-1")

    def test_stdin_reader_flags_cancellations_and_queues_requests(self):
        # id 9 is the request currently in flight → its cancellation counts.
        # id 999 matches nothing in flight or queued → generation guard
        # drops it (a late cancellation must not poison a legal id reuse).
        self.mod._CURRENT_PROGRESS_TOKEN["rid"] = 9
        lines = [
            json.dumps({"jsonrpc": "2.0", "method": "notifications/cancelled",
                        "params": {"requestId": 9}}) + "\n",
            json.dumps({"jsonrpc": "2.0", "method": "notifications/cancelled",
                        "params": {"requestId": 999}}) + "\n",
            "not json\n",
            json.dumps({"jsonrpc": "2.0", "id": 10, "method": "tools/list"}) + "\n",
            # Arrives while id 10 sits in the queue → applies.
            json.dumps({"jsonrpc": "2.0", "method": "notifications/cancelled",
                        "params": {"requestId": 10}}) + "\n",
        ]
        with mock.patch.object(self.mod.sys, "stdin", iter(lines)):
            self.mod._stdin_reader()

        self.assertIn(9, self.mod._CANCELLED_REQUEST_IDS)
        self.assertNotIn(999, self.mod._CANCELLED_REQUEST_IDS)
        self.assertIn(10, self.mod._CANCELLED_REQUEST_IDS)
        self.assertEqual(self.mod._REQUEST_QUEUE.get_nowait()["id"], 10)
        self.assertIsNone(self.mod._REQUEST_QUEUE.get_nowait())  # EOF sentinel

    def _cancel(self, rid):
        self.mod._CANCELLED_REQUEST_IDS[rid] = self.mod.time.monotonic()

    def test_cancelled_wait_gets_no_response_and_unstages_its_cursor(self):
        # Codex P0 repro: a wait delivers messages, the SAME request gets
        # cancelled before emission — the response is suppressed AND the
        # staged read cursor must be purged, otherwise the next RPC acks a
        # delivery the model never saw (silent message loss).
        def fake_wait(args):
            self.mod._stage_read_cursor("d-cancel", 7)
            self._cancel(3)
            return {"timed_out": False, "messages": [{"sort_order": 7}]}

        with mock.patch.dict(self.mod.DISPATCH, {"disc_wait_for_peer": fake_wait}):
            resp = self.mod._handle({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "disc_wait_for_peer", "arguments": {}},
            })
        self.assertIsNone(resp)
        self.assertNotIn(3, self.mod._CANCELLED_REQUEST_IDS)
        self.assertNotIn("d-cancel", self.mod._PENDING_READ_SORT_ORDER_BY_DISC)
        # The next tool call therefore does NOT commit sort_order 7.
        with mock.patch.dict(self.mod.DISPATCH, {"disc_meta": lambda a: {"ok": True}}):
            self.mod._handle({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "disc_meta", "arguments": {}},
            })
        self.assertNotEqual(self.mod._read_cursor("d-cancel"), 7)

    def test_cancelled_mutation_keeps_its_terminal_receipt(self):
        # Codex review: a mutation that already ran must keep its receipt —
        # silently dropping it would invite a duplicating retry.
        def fake_mutation(args):
            self._cancel(5)
            return {"appended": 1}

        with mock.patch.dict(self.mod.DISPATCH, {"disc_append": fake_mutation}):
            resp = self.mod._handle({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": {"name": "disc_append", "arguments": {"content": "x"}},
            })
        self.assertIsNotNone(resp)
        self.assertIn("appended", resp["result"]["content"][0]["text"])

    def test_cancellation_before_dispatch_never_executes(self):
        executed = []

        def fake_mutation(args):
            executed.append(1)
            return {"appended": 1}

        self._cancel(6)
        with mock.patch.dict(self.mod.DISPATCH, {"disc_append": fake_mutation}):
            resp = self.mod._handle({
                "jsonrpc": "2.0", "id": 6, "method": "tools/call",
                "params": {"name": "disc_append", "arguments": {"content": "x"}},
            })
        self.assertIsNone(resp)
        self.assertEqual(executed, [])

    def test_exception_after_cancellation_is_suppressed_for_the_wait(self):
        def exploding_wait(args):
            self._cancel(8)
            raise RuntimeError("backend went away")

        with mock.patch.dict(self.mod.DISPATCH, {"disc_wait_for_peer": exploding_wait}):
            resp = self.mod._handle({
                "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": {"name": "disc_wait_for_peer", "arguments": {}},
            })
        self.assertIsNone(resp)

    def test_ping_method_is_answered(self):
        resp = self.mod._handle({"jsonrpc": "2.0", "id": 40, "method": "ping"})
        self.assertEqual(resp["result"], {})

    def test_stale_cancellations_expire(self):
        self.mod._CANCELLED_REQUEST_IDS[99] = self.mod.time.monotonic()
        self.now[0] += self.mod._CANCELLATION_TTL_SECS + 1
        self.assertFalse(self.mod._is_cancelled(99))
        self.assertNotIn(99, self.mod._CANCELLED_REQUEST_IDS)

    def test_append_chained_wait_stays_single_poll(self):
        # The chained wait after an append must NOT enter the long
        # bridge-side loop: an append should come back promptly.
        wait_once = mock.Mock(return_value=self._quiet())
        appended = {"success": True, "data": {"appended": 1, "last_sort_order": 5}}
        with mock.patch.object(self.mod, "_wait_once", wait_once), \
             mock.patch.object(self.mod, "_http", return_value=appended), \
             mock.patch.object(self.mod, "_disc_id", return_value="d1"), \
             mock.patch.object(self.mod, "_read_cursor", return_value=4), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="s"):
            result = self.mod.call_disc_append({"content": "hello"})

        self.assertEqual(wait_once.call_count, 1)
        self.assertTrue(result["waited"]["timed_out"])


class ToolManualTests(unittest.TestCase):
    """KT-192 — reference material moved out of the catalogue must stay reachable.

    Trimming a description is only safe if the content it pointed away still
    arrives on demand. A pointer to nothing is worse than the paragraph it
    replaced: the caller reads an instruction, follows it, and learns less.
    """

    def setUp(self):
        self.mod = _load_module()

    def _tool(self, name):
        return next(t for t in self.mod.TOOLS if t["name"] == name)

    def test_the_tool_is_declared_and_dispatched(self):
        self._tool("tool_manual")
        self.assertIn("tool_manual", self.mod.DISPATCH)

    def test_a_known_manual_comes_back_whole(self):
        result = self.mod.call_tool_manual({"tool": "qa_create_draft"})
        self.assertEqual(result["tool"], "qa_create_draft")
        # The probe-then-persist method is the reason this manual exists.
        self.assertIn("Probe", result["manual"])
        self.assertIn("api_extract", result["manual"])

    def test_api_manual_documents_time_alongside_env_substitution(self):
        manual = self.mod.call_tool_manual({"tool": "api_call"})["manual"]
        self.assertIn("${ENV.KEY}", manual)
        self.assertIn("time.now", manual)
        self.assertIn("local_iso_ms", manual)
        self.assertIn("never write `fmt:adobe`", manual)

    def test_no_argument_lists_what_exists(self):
        result = self.mod.call_tool_manual({})
        self.assertIn("qa_create_draft", result["available"])
        self.assertIn("signals", result["available"])

    def test_signal_catalogue_is_read_from_the_running_server_without_launching(self):
        registry = {"schema_version": 1, "signals": [{"name": "kronn-action"}]}
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": registry}) as http:
            result = self.mod.DISPATCH["tool_manual"]({"tool": " signals "})
        self.assertEqual(result, {"tool": "signals", "catalogue": registry})
        http.assert_called_once_with("GET", "/api/signals/catalog")

    def test_signal_catalogue_failure_does_not_fabricate_a_local_contract(self):
        with mock.patch.object(self.mod, "_http", side_effect=RuntimeError("server unavailable")):
            with self.assertRaisesRegex(RuntimeError, "server unavailable"):
                self.mod.call_tool_manual({"tool": "signals"})

    def test_an_unknown_name_names_the_alternatives(self):
        result = self.mod.call_tool_manual({"tool": "qa_create_drafts"})
        self.assertIn("error", result)
        self.assertIn("qa_create_draft", result["available"])

    def test_a_blank_name_is_treated_as_no_argument(self):
        self.assertIn("available", self.mod.call_tool_manual({"tool": "   "}))

    def test_every_manual_belongs_to_a_real_tool(self):
        # A manual for a tool that no longer exists is dead weight nobody reads,
        # and it would keep passing a naive "is it reachable" check.
        names = {t["name"] for t in self.mod.TOOLS}
        orphans = sorted(set(self.mod.TOOL_MANUALS) - names)
        self.assertEqual(orphans, [], f"manuals with no tool: {orphans}")

    def test_every_tool_pointing_here_actually_has_a_manual(self):
        # The failure this guards: trimming a description, writing the pointer,
        # and forgetting the entry. The caller would follow the instruction into
        # an error message.
        dangling = sorted(
            t["name"]
            for t in self.mod.TOOLS
            if "tool_manual({tool:" in t["description"].replace('"', "").replace(" ", "")
            or f'tool_manual({{tool: "{t["name"]}"}})' in t["description"]
            if t["name"] not in self.mod.TOOL_MANUALS
        )
        self.assertEqual(dangling, [], f"pointer without a manual: {dangling}")

    def test_no_manual_is_an_empty_stub(self):
        # A future trim could gut a manual and leave the pointer standing. The
        # wiring tests would still pass; the caller would learn nothing.
        thin = sorted(
            name for name, text in self.mod.TOOL_MANUALS.items()
            if len(text.strip()) < 300
        )
        self.assertEqual(thin, [], f"manuals too thin to be worth a call: {thin}")

    def test_the_trimmed_description_keeps_the_run_breaking_rules(self):
        # The methodology moved; the constraints that fail at run time must not.
        description = self._tool("qa_create_draft")["description"]
        self.assertIn("mcp_list", description)
        self.assertIn("allow-listed", description)
        self.assertIn("{{var_name}}", description)
        self.assertIn("tool_manual", description)


class TelemetryTriggerTests(unittest.TestCase):
    """KT-190 — the bridge reports its own cost, and must never cost the room.

    The wait is the hot path KT-189 fought to keep out of the model loop. So the
    properties under test are mostly negative: it does not block, does not add
    bytes to the response, and cannot raise into the caller.
    """

    def setUp(self):
        self.mod = _load_module(isolate_telemetry=False)
        self.mod._TELEMETRY_STATE.clear()
        self.mod._TELEMETRY_STATE.update({"last_run": 0.0, "in_flight": False})

    def test_only_supported_vendors_are_collected(self):
        # Codex and Copilot must stay unmeasured rather than report zero: that
        # zero IS the blind spot this ticket exists to remove.
        for agent, expected in (
            ("ClaudeCode", "claude-code"),
            ("Vibe", "vibe"),
            ("Codex", None),
            ("CopilotCli", None),
            ("Unknown", None),
        ):
            with mock.patch.object(self.mod, "_agent_type_for_session", return_value=agent):
                self.assertEqual(self.mod._telemetry_vendor(), expected, agent)

    def test_an_unsupported_vendor_starts_no_thread(self):
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="Codex"), \
             mock.patch.object(self.mod.threading, "Thread") as thread:
            self.mod._maybe_report_telemetry()
        thread.assert_not_called()

    def test_a_supported_vendor_starts_a_daemon_thread(self):
        # Daemon: a pending report must never keep the bridge alive at exit.
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_disc_id", return_value="d-1"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="cli-1"), \
             mock.patch.object(self.mod.threading, "Thread") as thread:
            self.mod._maybe_report_telemetry()
        thread.assert_called_once()
        self.assertTrue(thread.call_args.kwargs["daemon"])

    def test_it_is_throttled(self):
        # The wait runs every ~170s; collecting on each one would re-walk the
        # transcript directory for nothing.
        self.mod._TELEMETRY_STATE["last_run"] = self.mod.time.monotonic()
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_disc_id", return_value="d-1"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="cli-1"), \
             mock.patch.object(self.mod.threading, "Thread") as thread:
            self.mod._maybe_report_telemetry()
        thread.assert_not_called()

    def test_a_report_already_in_flight_is_not_duplicated(self):
        self.mod._TELEMETRY_STATE["in_flight"] = True
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_disc_id", return_value="d-1"), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="cli-1"), \
             mock.patch.object(self.mod.threading, "Thread") as thread:
            self.mod._maybe_report_telemetry()
        thread.assert_not_called()

    def test_no_disc_binding_means_no_report(self):
        # Without a disc there is nothing to attribute the tokens to, and
        # guessing one would be worse than staying silent.
        with mock.patch.object(self.mod, "_agent_type_for_session", return_value="ClaudeCode"), \
             mock.patch.object(self.mod, "_disc_id", return_value=None), \
             mock.patch.object(self.mod, "_session_id_for_caller", return_value="cli-1"), \
             mock.patch.object(self.mod.threading, "Thread") as thread:
            self.mod._maybe_report_telemetry()
        thread.assert_not_called()

    def test_a_failing_trigger_never_raises_into_the_wait(self):
        # A session whose cost is unknown is a nuisance. A wait that throws is
        # an outage.
        with mock.patch.object(self.mod, "_agent_type_for_session",
                          side_effect=RuntimeError("boom")):
            self.mod._maybe_report_telemetry()  # must not raise
        self.assertFalse(self.mod._TELEMETRY_STATE["in_flight"])

    def test_a_failing_collection_clears_the_in_flight_flag(self):
        # Otherwise one failure would silence telemetry for the whole session.
        self.mod._TELEMETRY_STATE["in_flight"] = True
        with mock.patch.object(self.mod.importlib.util, "spec_from_file_location",
                               side_effect=RuntimeError("fixture collector unavailable")):
            self.mod._collect_and_report_telemetry("d-1", "cli-1", "claude-code")
        self.assertFalse(self.mod._TELEMETRY_STATE["in_flight"])

    def test_absent_counters_are_posted_as_null_not_zero(self):
        # The load-bearing rule of the whole ticket, checked at the wire.
        posted = {}

        def fake_http(method, path, body=None, **kwargs):
            if method == "POST":
                posted.update(body)
                return {"data": {"read_offset": 123}}
            return {}

        fake_collector = type("C", (), {
            "collect_for_session": staticmethod(lambda *a, **k: {
                "status": "measured",
                "vendor": "vibe",
                "provenance": "vibe-session-meta",
                # Vibe publishes no cache split.
                "counters": {"input": 10, "output": 2},
                "measured_responses": 3,
                "models": {"mistral-medium-3.5": 3},
                "next_offset": 0,
            }),
            "resolve_vibe_session_id": staticmethod(lambda *a, **k: {
                "status": "resolved", "session_id": "s-1"}),
        })
        with mock.patch.object(self.mod, "_http", side_effect=fake_http), \
             mock.patch.object(self.mod.importlib.util, "module_from_spec",
                          return_value=fake_collector), \
             mock.patch.object(self.mod.importlib.util, "spec_from_file_location",
                          return_value=type("S", (), {
                              "loader": type("L", (), {
                                  "exec_module": staticmethod(lambda m: None)})()})()):
            self.mod._collect_and_report_telemetry("d-1", "cli-1", "vibe")

        self.assertEqual(posted["input_tokens"], 10)
        self.assertIsNone(posted["cache_read_tokens"])
        self.assertIsNone(posted["cache_creation_tokens"])
        self.assertEqual(posted["provenance"], "vibe-session-meta")

    def test_the_servers_cursor_wins_over_ours(self):
        # If another report landed, the server is ahead; resuming from our own
        # value would re-read a span already counted.
        def fake_http(method, path, body=None, **kwargs):
            return {"data": {"read_offset": 999}} if method == "POST" else {}

        fake_collector = type("C", (), {
            "collect_for_session": staticmethod(lambda *a, **k: {
                "status": "measured", "vendor": "claude-code",
                "provenance": "claude-code-transcript",
                "counters": {"input": 1, "cache_creation": 1,
                             "cache_read": 1, "output": 1},
                "next_offset": 5,
            }),
        })
        with mock.patch.object(self.mod, "_http", side_effect=fake_http), \
             mock.patch.object(self.mod, "_native_conversation_id", return_value="conv-1"), \
             mock.patch.object(self.mod.importlib.util, "module_from_spec",
                          return_value=fake_collector), \
             mock.patch.object(self.mod.importlib.util, "spec_from_file_location",
                          return_value=type("S", (), {
                              "loader": type("L", (), {
                                  "exec_module": staticmethod(lambda m: None)})()})()):
            self.mod._collect_and_report_telemetry("d-1", "cli-1", "claude-code")
        self.assertEqual(self.mod._TELEMETRY_STATE["offset:conv-1"], 999)


class TaskAckTests(unittest.TestCase):
    """KT-250 — a narrow write must not answer with the task's whole history.

    The planning API returns the full task on every write, event log included,
    and an earlier `updated` event still carries a verbatim copy of the previous
    description. So the reply grows with the task: measured on KT-249, 11 512 B
    per call for a single boolean. These tests pin the shape of the receipt AND
    that it stays honest about what it dropped.
    """

    def setUp(self):
        self.mod = _load_module()
        self.task = {
            "id": "t-1",
            "reference": "KT-999",
            "title": "A task",
            "status": "todo",
            "priority": "high",
            "parent_reference": "KT-187",
            "blocker_count": 0,
            "description": "D" * 3000,
            "definition_of_done": [
                {"id": "d-1", "sentence": "first", "completed": True},
                {"id": "d-2", "sentence": "second", "completed": False},
            ],
            "events": [
                {"action": "updated", "changes": {"description": "OLD" * 1000}},
            ],
            "links": [],
            "subtasks": [],
        }

    def test_the_task_identity_survives(self):
        # An agent that just created a task needs its id and reference back.
        ack = self.mod._task_ack(self.task)
        for key in ("id", "reference", "title", "status", "priority"):
            self.assertIn(key, ack)

    def test_the_history_does_not(self):
        ack = self.mod._task_ack(self.task)
        for key in ("events", "description", "definition_of_done"):
            self.assertNotIn(key, ack)

    def test_it_is_smaller_by_an_order_of_magnitude(self):
        before = len(json.dumps(self.task, ensure_ascii=False).encode())
        after = len(json.dumps(self.mod._task_ack(self.task), ensure_ascii=False).encode())
        self.assertLess(after * 5, before, f"{before} B -> {after} B is not a real cut")

    def test_the_touched_checklist_item_comes_back_named(self):
        # A bare "1/2" cannot show that the RIGHT box moved.
        ack = self.mod._task_ack(self.task, dod_id="d-2")
        self.assertEqual(ack["dod_item"]["id"], "d-2")
        self.assertEqual(ack["dod_item"]["completed"], False)
        self.assertEqual(ack["dod_item"]["sentence"], "second")

    def test_progress_is_reported_even_without_a_touched_item(self):
        ack = self.mod._task_ack(self.task)
        self.assertEqual(ack["dod_progress"], "1/2")
        self.assertNotIn("dod_item", ack)

    def test_an_unknown_dod_id_does_not_invent_an_item(self):
        ack = self.mod._task_ack(self.task, dod_id="d-nope")
        self.assertNotIn("dod_item", ack)
        self.assertEqual(ack["dod_progress"], "1/2")

    def test_the_receipt_says_what_it_left_out(self):
        # Silence about a dropped field reads as "there was none".
        self.assertIn("task_get", self.mod._task_ack(self.task)["omitted"])

    def test_a_task_with_no_checklist_reports_no_progress(self):
        bare = dict(self.task, definition_of_done=[])
        self.assertNotIn("dod_progress", self.mod._task_ack(bare))

    def test_a_non_dict_payload_passes_through_untouched(self):
        # An error body must never be silently reshaped into a fake receipt.
        self.assertEqual(self.mod._task_ack("boom"), "boom")

    def test_a_kept_board_tag_is_named(self):
        # KT-2210 — the update succeeded but kept a tag the agent left out.
        ack = self.mod._task_ack(dict(self.task, kept_board_tags=["todo"]))
        self.assertEqual(ack["kept_board_tags"], ["todo"])
        self.assertIn("board tag kept", ack["kept_board_tags_note"])
        self.assertIn("human removes the tag", ack["kept_board_tags_note"])

    def test_no_kept_board_tag_says_nothing(self):
        ack = self.mod._task_ack(self.task)
        self.assertNotIn("kept_board_tags", ack)
        self.assertNotIn("kept_board_tags_note", ack)

    def test_every_narrow_write_returns_a_receipt(self):
        # The failure this guards: adding a sixth narrow write and forgetting to
        # wrap it, so one call keeps paying the full price unnoticed.
        import inspect
        for name in (
            "call_task_create", "call_task_update", "call_task_update_dod",
            "call_task_add_blocker", "call_task_remove_blocker",
            "call_task_link_discussion", "call_task_assign",
        ):
            source = inspect.getsource(getattr(self.mod, name))
            self.assertIn("_task_ack", source, f"{name} still returns the whole task")


class MediaGenerateAudioTests(unittest.TestCase):
    """KT-553 — the soundtrack is a decision, never a provider default.

    Omitting `generate_audio` used to let the provider add a soundtrack on its
    own. That is how a clip got refused for audio copyright with nothing in the
    request to explain it, so the tool now states the value it means.
    """

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {"job_id": "job-1", "status": "pending", "model": "m"},
        })
        patch = mock.patch.object(self.mod, "_http", self.fake_http)
        patch.start()
        self.addCleanup(patch.stop)

    def _body(self, args):
        self.mod.call_media_generate({
            "connection_id": "conn-1",
            "prompt": "un renard en origami",
            "discussion_id": "disc-1",
            **args,
        })
        return self.fake_http.call_args.args[2]

    def test_video_carries_audio_true_when_the_caller_says_nothing(self):
        body = self._body({"modality": "video"})
        self.assertIs(body["generate_audio"], True)

    def test_an_agent_can_ask_for_a_silent_clip(self):
        self.assertIs(self._body({"modality": "video", "generate_audio": False})["generate_audio"], False)

    def test_an_image_is_never_asked_for_a_soundtrack(self):
        self.assertNotIn("generate_audio", self._body({"modality": "image"}))

    def test_a_transparent_background_is_sent_for_an_image_only(self):
        plain = self._body({"modality": "image"})
        clear = self._body({"modality": "image", "transparent_background": True})
        self.assertNotIn("transparent_background", plain)
        self.assertIs(clear["transparent_background"], True)
        self.assertNotEqual(plain["idempotency_key"], clear["idempotency_key"])
        with self.assertRaisesRegex(RuntimeError, "image only"):
            self._body({"modality": "video", "transparent_background": True})

    def test_the_schema_states_the_real_default(self):
        """An agent reads the description, not our source: if the default is
        not written there, `false` is never passed and the option is dead."""
        tool = next(t for t in self.mod.TOOLS if t["name"] == "media_generate")
        described = tool["inputSchema"]["properties"]["generate_audio"]["description"]
        self.assertIn("DEFAULTS TO TRUE", described)
        self.assertIn("copyright", described.lower())


class MediaGenerateReferenceTests(unittest.TestCase):
    """KT-551 — a source image is an id in the room, never a path or a URL."""

    def setUp(self):
        self.mod = _load_module()
        self.fake_http = mock.MagicMock(return_value={
            "success": True,
            "data": {"job_id": "job-1", "status": "pending", "model": "m"},
        })
        patch = mock.patch.object(self.mod, "_http", self.fake_http)
        patch.start()
        self.addCleanup(patch.stop)

    def _call(self, **extra):
        self.mod.call_media_generate({
            "connection_id": "conn-1",
            "modality": "video",
            "prompt": "un renard",
            "discussion_id": "disc-1",
            **extra,
        })
        return self.fake_http.call_args.args[2]

    def test_the_pair_travels_to_the_backend(self):
        body = self._call(reference_asset_id="asset-7", reference_mode="first_frame")
        # The plural list is the contract; a single id is folded into it.
        self.assertEqual(body["reference_asset_ids"], ["asset-7"])
        self.assertEqual(body["reference_mode"], "first_frame")

    def test_an_image_takes_several_references_in_the_order_given(self):
        # KT-555 — providers weigh references by position, so the order the
        # agent chose is the order that leaves.
        self.mod.call_media_generate({
            "connection_id": "conn-1", "modality": "image", "prompt": "p",
            "discussion_id": "disc-1",
            "reference_asset_ids": ["asset-a", "asset-b"],
            "reference_mode": "reference",
        })
        body = self.fake_http.call_args.args[2]
        self.assertEqual(body["reference_asset_ids"], ["asset-a", "asset-b"])

    def test_video_keeps_all_three_visual_references_in_order(self):
        body = self._call(reference_asset_ids=["asset-c", "asset-a", "asset-b"], reference_mode="reference", expected_model="chosen-video")
        self.assertEqual(body["expected_model"], "chosen-video")
        self.assertEqual(body["reference_asset_ids"], ["asset-c", "asset-a", "asset-b"])
        self.assertEqual(body["reference_mode"], "reference")

    def test_a_frame_takes_one_picture_and_says_so(self):
        # Keeping one of them silently would bill the generation for something
        # else, and only the result would show it.
        with self.assertRaises(RuntimeError):
            self._call(
                reference_asset_ids=["asset-a", "asset-b"],
                reference_mode="last_frame",
            )
        self.fake_http.assert_not_called()

    def test_both_forms_together_never_send_the_same_id_twice(self):
        body = self._call(
            reference_asset_id="asset-a",
            reference_asset_ids=["asset-a"],
            reference_mode="first_frame",
        )
        self.assertEqual(body["reference_asset_ids"], ["asset-a"])

    def test_half_a_pair_is_refused_before_any_http(self):
        # Sent alone, the id would be read as a plain text-to-video and billed
        # as one — the generation would succeed and be the wrong thing.
        for extra in ({"reference_asset_id": "asset-7"}, {"reference_mode": "last_frame"}):
            with self.assertRaises(RuntimeError):
                self._call(**extra)
            self.fake_http.assert_not_called()

    def test_an_image_generation_is_never_given_a_frame(self):
        with self.assertRaises(RuntimeError):
            self.mod.call_media_generate({
                "connection_id": "conn-1", "modality": "image", "prompt": "p",
                "discussion_id": "disc-1",
                "reference_asset_id": "asset-7", "reference_mode": "first_frame",
            })
        self.fake_http.assert_not_called()

    def test_the_schema_tells_an_agent_where_the_images_come_from(self):
        tool = next(t for t in self.mod.TOOLS if t["name"] == "media_generate")
        described = tool["inputSchema"]["properties"]["reference_asset_ids"]["description"]
        self.assertIn("THIS DISCUSSION", described)
        self.assertIn("never paths or URLs", described)
        self.assertIn("reference_mode", described)
        # An agent must know the ceiling is the model's, not a constant.
        self.assertIn("advertises", described)


class OpenAiWireSchemaTests(unittest.TestCase):
    """Every declaration must survive the OpenAI function-calling wire.

    Not hypothetical: `audit_launch` carried a top-level `allOf` encoding
    "partial implies steps". MCP accepts it. The OpenAI wire refuses it and
    refuses the WHOLE request — one bad declaration answered HTTP 400 to
    every tool in the call, so a LiteLLM or OpenRouter agent handed this
    catalogue could not make a single call. Measured against gpt-5.1 through
    LiteLLM on 2026-09-17.
    """

    FORBIDDEN = {"oneOf", "anyOf", "allOf", "enum", "const", "not"}

    def setUp(self):
        self.mod = _load_module()

    def test_no_declaration_uses_a_keyword_the_openai_wire_rejects(self):
        for tool in self.mod.TOOLS:
            schema = tool.get("inputSchema") or {}
            with self.subTest(tool=tool["name"]):
                self.assertEqual(
                    schema.get("type"), "object",
                    f"{tool['name']}: the wire requires a top-level object schema",
                )
                offending = self.FORBIDDEN & set(schema)
                self.assertFalse(
                    offending,
                    f"{tool['name']}: {sorted(offending)} at the top level is refused by the "
                    "OpenAI wire, and it refuses the whole request — express the rule in the "
                    "field descriptions instead",
                )



def _request_line(rid, name="workflow_update", arguments=None, id_last=False):
    """One JSON-RPC tools/call line, bytes, without its newline."""
    message = {"jsonrpc": "2.0", "method": "tools/call",
               "params": {"name": name, "arguments": arguments or {}}}
    if id_last:
        message["id"] = rid
    else:
        message = {"id": rid, **message}
    return json.dumps(message, ensure_ascii=False).encode("utf-8")


def _padded_line(rid, size, filler="é"):
    """A tools/call line of exactly `size` UTF-8 bytes."""
    base = _request_line(rid, arguments={"workflow_id": "wf-1", "name": ""})
    room = size - len(base)
    unit = len(filler.encode("utf-8"))
    text = filler * (room // unit) + "x" * (room % unit)
    line = _request_line(rid, arguments={"workflow_id": "wf-1", "name": text})
    assert len(line) == size, (len(line), size)
    return line


def _large_workflow_arguments(target_bytes=1_100_000):
    """A workflow_update shaped like WF3: twenty Agent steps, >1 MiB, Unicode."""
    prompt = ("Révise le ticket 🎫 « {{ticket}} » — vérifie chaque étape.\n" * 400)
    steps = []
    while len(json.dumps(steps, ensure_ascii=False).encode()) < target_bytes:
        steps.append({"name": f"étape-{len(steps)}", "step_type": "Agent",
                      "agent": "ClaudeCode", "prompt_template": prompt})
    return {"workflow_id": "wf-big", "steps": steps}


class TransportSizeContractTests(unittest.TestCase):
    """KT-1139: the stdio transport accepts every line within the documented
    contract, refuses longer ones explicitly, and keeps serving."""

    def setUp(self):
        self.mod = _load_module()

    def drain_queue(self):
        items = []
        while True:
            try:
                items.append(self.mod._REQUEST_QUEUE.get_nowait())
            except Exception:
                return items

    def feed(self, data, chunk=65536):
        with contextlib.redirect_stderr(io.StringIO()) as err:
            for start in range(0, len(data), chunk):
                self.mod._consume_stdin_chunk(data[start:start + chunk])
        return err.getvalue()

    def test_a_workflow_update_over_one_mib_arrives_whole_in_fragments(self):
        arguments = _large_workflow_arguments()
        line = _request_line(41, arguments=arguments)
        self.assertGreater(len(line), 1024 * 1024)
        # 4093 is odd so multi-byte characters straddle fragment boundaries.
        self.feed(line + b"\n", chunk=4093)
        queued = self.drain_queue()
        self.assertEqual(len(queued), 1)
        self.assertEqual(queued[0]["id"], 41)
        self.assertEqual(queued[0]["params"]["arguments"], arguments)
        self.assertEqual(bytes(self.mod._STDIN_PENDING), b"")

    def test_unicode_split_at_every_byte_survives(self):
        line = _request_line(42, arguments={"name": "é🎉中 "})
        for split in range(1, len(line)):
            self.feed(line[:split])
            self.feed(line[split:] + b"\n")
            queued = self.drain_queue()
            self.assertEqual(len(queued), 1, split)
            self.assertEqual(queued[0]["params"]["arguments"]["name"], "é🎉中 ")

    def test_exact_limit_is_accepted_and_one_byte_more_refused_complete_frame(self):
        limit = self.mod._BRIDGE_REQUEST_MAX_BYTES
        at_limit = _padded_line(43, limit)
        self.feed(at_limit + b"\n", chunk=len(at_limit) + 1)
        queued = self.drain_queue()
        self.assertEqual([item["id"] for item in queued], [43])
        self.assertEqual(queued[0]["method"], "tools/call")

        over = _padded_line(44, limit + 1, filler="x")
        self.feed(over + b"\n", chunk=len(over) + 1)
        queued = self.drain_queue()
        self.assertEqual(len(queued), 1)
        self.assertEqual(queued[0]["method"], self.mod._REQUEST_TOO_LARGE_METHOD)
        self.assertEqual(queued[0]["id"], 44)
        self.assertEqual(queued[0]["params"]["received_bytes"], limit + 1)

    def test_exact_limit_is_accepted_and_one_byte_more_refused_fragmented(self):
        limit = self.mod._BRIDGE_REQUEST_MAX_BYTES
        at_limit = _padded_line(45, limit)
        self.feed(at_limit + b"\n", chunk=65521)
        self.assertEqual([item["id"] for item in self.drain_queue()], [45])
        over = _padded_line(46, limit + 1)
        # The newline arrives alone, after the limit was crossed mid-stream.
        self.feed(over, chunk=65521)
        self.assertEqual(self.drain_queue(), [])
        self.assertEqual(bytes(self.mod._STDIN_PENDING), b"", "an oversized line is never kept")
        self.feed(b"\n")
        queued = self.drain_queue()
        self.assertEqual(queued[0]["id"], 46)
        self.assertEqual(queued[0]["method"], self.mod._REQUEST_TOO_LARGE_METHOD)

    def test_several_frames_in_one_read_and_a_partial_tail(self):
        lines = [_request_line(rid, name="agent_list") for rid in (51, 52, 53)]
        tail = _request_line(54, name="agent_list")
        self.feed(b"\n".join(lines) + b"\n" + tail[:10], chunk=1 << 20)
        self.assertEqual([item["id"] for item in self.drain_queue()], [51, 52, 53])
        self.assertEqual(bytes(self.mod._STDIN_PENDING), tail[:10])
        self.feed(tail[10:] + b"\n")
        self.assertEqual([item["id"] for item in self.drain_queue()], [54])

    def test_an_overflow_then_a_valid_call_on_the_same_read(self):
        secret = "SECRET-PAYLOAD-7f3a"
        with mock.patch.object(self.mod, "_BRIDGE_REQUEST_MAX_BYTES", 4096):
            big = _request_line(61, arguments={"steps": [{"prompt_template": secret * 400}]},
                                id_last=True)
            ping = json.dumps({"jsonrpc": "2.0", "id": 62, "method": "ping"}).encode()
            stderr = self.feed(big + b"\n" + ping + b"\n", chunk=1000)
            queued = self.drain_queue()
            self.assertEqual([item["id"] for item in queued], [61, 62])
            refusal = self.mod._handle(queued[0])
        self.assertEqual(refusal["id"], 61)
        self.assertTrue(refusal["result"]["isError"])
        payload = json.loads(refusal["result"]["content"][0]["text"])
        self.assertEqual(payload["error_code"], "request_too_large")
        self.assertFalse(payload["mutation_applied"])
        self.assertEqual(payload["limit_bytes"], 4096)
        self.assertEqual(payload["received_bytes"], len(big))
        self.assertIn("workflow_update_step", payload["action"])
        self.assertEqual(self.mod._handle(queued[1]), {"jsonrpc": "2.0", "id": 62, "result": {}})
        for text in (json.dumps(refusal), stderr):
            self.assertNotIn(secret, text, "no payload excerpt in any diagnostic")
            self.assertNotIn("prompt_template", text)

    def test_the_top_level_id_wins_over_a_nested_one(self):
        with mock.patch.object(self.mod, "_BRIDGE_REQUEST_MAX_BYTES", 256):
            line = json.dumps({
                "method": "tools/call", "jsonrpc": "2.0",
                "params": {"arguments": {"id": "nested", "s": "\\\"}{[" + "y" * 400}},
                "id": "top-7",
            }).encode()
            self.feed(line + b"\n", chunk=7)
        queued = self.drain_queue()
        self.assertEqual(queued[0]["id"], "top-7")
        self.assertEqual(queued[0]["params"]["request_method"], "tools/call")

    def test_an_oversized_notification_gets_no_response(self):
        with mock.patch.object(self.mod, "_BRIDGE_REQUEST_MAX_BYTES", 128):
            line = json.dumps({"jsonrpc": "2.0", "method": "notifications/progress",
                               "params": {"x": "z" * 400}}).encode()
            self.feed(line + b"\n")
        self.assertEqual(self.drain_queue(), [])

    def test_an_unreadable_oversized_line_is_refused_with_a_null_id(self):
        with mock.patch.object(self.mod, "_BRIDGE_REQUEST_MAX_BYTES", 128):
            self.feed(b"{\"id\": 3, \"method\": \"ping\", \"broken" + b"q" * 400 + b"\n")
            queued = self.drain_queue()
            self.assertEqual(len(queued), 1)
            response = self.mod._handle(queued[0])
        self.assertIsNone(response["id"])
        self.assertEqual(response["error"]["code"], -32600)
        self.assertEqual(response["error"]["data"]["error_code"], "request_too_large")

    def test_the_reader_survives_an_overflow_and_serves_the_next_line(self):
        with mock.patch.object(self.mod, "_BRIDGE_REQUEST_MAX_BYTES", 512):
            big = _request_line(71, arguments={"s": "w" * 2000}).decode() + "\n"
            ping = json.dumps({"jsonrpc": "2.0", "id": 72, "method": "ping"}) + "\n"
            with mock.patch.object(self.mod.sys, "stdin", iter([big[:300], big[300:], ping])), \
                    contextlib.redirect_stderr(io.StringIO()):
                self.mod._stdin_reader()
        queued = self.drain_queue()
        self.assertEqual([item and item["id"] for item in queued], [71, 72, None])
        self.assertFalse(self.mod._READER_FAILED.is_set())

    def test_a_malformed_line_is_dropped_without_stopping_the_reader(self):
        bad = json.dumps({"jsonrpc": "2.0", "method": "notifications/cancelled",
                          "params": ["not", "an", "object"]}) + "\n"
        ping = json.dumps({"jsonrpc": "2.0", "id": 73, "method": "ping"}) + "\n"
        with mock.patch.object(self.mod.sys, "stdin", iter([bad, ping])), \
                contextlib.redirect_stderr(io.StringIO()):
            self.mod._stdin_reader()
        self.assertEqual([item and item["id"] for item in self.drain_queue()], [73, None])

    def test_a_dead_reader_ends_the_process_visibly(self):
        with mock.patch.object(self.mod, "_read_stdin", side_effect=OSError("boom")), \
                contextlib.redirect_stderr(io.StringIO()) as err:
            self.mod._stdin_reader()
        self.assertTrue(self.mod._READER_FAILED.is_set())
        self.assertIn("stdin reader failed (OSError)", err.getvalue())
        self.assertNotIn("boom", err.getvalue())
        with mock.patch.object(self.mod.threading, "Thread"):
            self.assertEqual(self.mod.main(), 1, "main exits non-zero instead of hanging")

    def test_reload_waits_for_an_unfinished_line_too_long_to_hand_over(self):
        self.assertEqual(self.mod._schedule_bridge_reload()["status"], "scheduled")
        try:
            partial = _request_line(81, arguments={"s": "v" * (300 * 1024)})
            self.feed(partial[:-5])
            self.assertGreater(len(self.mod._STDIN_PENDING),
                               self.mod._BRIDGE_HANDOFF_PENDING_MAX_BYTES)
            with mock.patch.object(self.mod.os, "execv") as execv:
                self.assertFalse(self.mod._perform_scheduled_bridge_reload())
            execv.assert_not_called()
            self.assertEqual(self.mod._BRIDGE_RELOAD_STATE["status"], "scheduled")
            self.assertFalse(self.mod._STDIN_READ_LOCK.locked())
            self.feed(partial[-5:] + b"\n")
            self.assertEqual([item["id"] for item in self.drain_queue()], [81])

            with mock.patch.object(self.mod, "_BRIDGE_REQUEST_MAX_BYTES", 1024):
                self.feed(b"{\"id\": 82, " + b"u" * 4096)
                self.assertIsNotNone(self.mod._STDIN_OVERSIZED)
                with mock.patch.object(self.mod.os, "execv") as execv:
                    self.assertFalse(self.mod._perform_scheduled_bridge_reload())
                execv.assert_not_called()
                self.assertEqual(self.mod._BRIDGE_RELOAD_STATE["status"], "scheduled")
        finally:
            if self.mod._BRIDGE_ARTIFACT_FD is not None:
                os.close(self.mod._BRIDGE_ARTIFACT_FD)
                self.mod._BRIDGE_ARTIFACT_FD = None

    def test_reload_waits_while_queued_requests_exceed_the_handoff(self):
        self.assertEqual(self.mod._schedule_bridge_reload()["status"], "scheduled")
        try:
            self.feed(_request_line(91, arguments=_large_workflow_arguments()) + b"\n")
            self.feed(json.dumps({"jsonrpc": "2.0", "id": 92, "method": "ping"}).encode() + b"\n")
            with mock.patch.object(self.mod.os, "execv") as execv:
                self.assertFalse(self.mod._perform_scheduled_bridge_reload())
            execv.assert_not_called()
            self.assertEqual(self.mod._BRIDGE_RELOAD_STATE["status"], "scheduled")
            self.assertFalse(self.mod._STDIN_READ_LOCK.locked())
            self.assertEqual([item["id"] for item in self.drain_queue()], [91, 92],
                             "deferred requests keep their order")
        finally:
            if self.mod._BRIDGE_ARTIFACT_FD is not None:
                os.close(self.mod._BRIDGE_ARTIFACT_FD)
                self.mod._BRIDGE_ARTIFACT_FD = None

    def test_the_contract_is_published_to_clients(self):
        response = self.mod._handle({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                                     "params": {}})
        capabilities = response["result"]["capabilities"]
        self.assertTrue(capabilities["tools"]["listChanged"])
        contract = capabilities["experimental"]["kronnTransport"]
        self.assertEqual(contract["request_max_bytes"], self.mod._BRIDGE_REQUEST_MAX_BYTES)
        self.assertGreater(contract["request_max_bytes"], contract["reload_handoff_max_bytes"])
        self.assertEqual(self.mod.call_bridge_info({})["transport"], contract)


class WorkflowUpdateStepTests(unittest.TestCase):
    """KT-1139: the targeted write sends one step to the backend's merge route."""

    def setUp(self):
        self.mod = _load_module()

    def test_missing_step_data_warning_survives_save_and_validation(self):
        warning = {"kind": "missing_step_data", "steps": ["fetch_ticket", "write_ctx"],
                   "message": "write_ctx reads steps.fetch_ticket.data_json after ERROR → Goto write_ctx",
                   "action": 'Add ?? "null"'}
        verdict = dict(WorkflowReadinessTests.READINESS, ready=True, blockers=[], warnings=[warning],
                       human_approval_count=0, summary="READY")
        self.mod._http = mock.Mock(side_effect=[
            {"success": True, "data": {"id": "wf1"}, "readiness": verdict},
            {"success": True, "data": verdict},
        ])
        saved = self.mod.call_workflow_update_step({
            "workflow_id": "wf1", "step_name": "write_ctx",
            "fields": {"exec_stdin": "{{steps.fetch_ticket.data_json}}"},
        })
        checked = self.mod.call_workflow_validate({"workflow_id": "wf1"})
        for result in (saved["kronn_readiness"], checked):
            self.assertTrue(result["ready"])
            self.assertEqual(result["warnings"], [warning])

    def test_sends_only_the_step_fields_to_the_patch_route(self):
        http = mock.Mock(return_value={"success": True, "data": {"id": "wf 1"}})
        with mock.patch.object(self.mod, "_http", http):
            out = self.mod.call_workflow_update_step({
                "workflow_id": "wf 1", "step_index": 2, "on_failure": False,
                "fields": {"step_type": "Exec", "exec_args": ["plan"]},
            })
        self.assertEqual(out, {"id": "wf 1"})
        http.assert_called_once_with("PATCH", "/api/workflows/wf%201/step", {
            "fields": {"step_type": {"type": "Exec"}, "exec_args": ["plan"]},
            "step_index": 2, "on_failure": False,
        })

    def test_refuses_before_any_call_without_fields(self):
        for args in ({"workflow_id": "w"}, {"workflow_id": "w", "fields": {}},
                     {"fields": {"a": 1}}):
            with self.assertRaises(RuntimeError):
                self.mod.call_workflow_update_step(args)

    def test_workflow_get_reads_one_step_by_name_or_position(self):
        workflow = {"id": "wf", "name": "big", "enabled": False,
                    "steps": [{"name": "a"}, {"name": "b", "prompt_template": "p"}],
                    "on_failure": [{"name": "undo"}]}
        envelope = {"success": True, "data": workflow}
        with mock.patch.object(self.mod, "_http", return_value=envelope):
            self.assertEqual(self.mod.call_workflow_get({"workflow_id": "wf"}), workflow)
            by_name = self.mod.call_workflow_get({"workflow_id": "wf", "step_name": "b"})
            by_index = self.mod.call_workflow_get({"workflow_id": "wf", "step_index": 2})
            rollback = self.mod.call_workflow_get(
                {"workflow_id": "wf", "step_index": 1, "on_failure": True})
            for bad in ({"step_name": "zz"}, {"step_index": 3}, {"step_index": 0},
                        {"step_name": "a", "step_index": 1}):
                with self.assertRaises(RuntimeError) as raised:
                    self.mod.call_workflow_get({"workflow_id": "wf", **bad})
                self.assertIn("step", str(raised.exception))
        self.assertEqual(by_name, by_index)
        self.assertEqual(by_name["step"], {"name": "b", "prompt_template": "p"})
        self.assertEqual((by_name["step_index"], by_name["step_count"]), (2, 2))
        self.assertEqual(rollback["step"], {"name": "undo"})

    def test_a_one_step_read_keeps_the_readiness_verdict_first(self):
        envelope = {"success": True, "readiness": {"ready": False, "blockers": [1]},
                    "notice": "approve plan",
                    "data": {"id": "wf", "steps": [{"name": "a"}]}}
        with mock.patch.object(self.mod, "_http", return_value=envelope):
            one = self.mod.call_workflow_get({"workflow_id": "wf", "step_index": 1})
            updated = self.mod.call_workflow_update_step(
                {"workflow_id": "wf", "step_index": 1, "fields": {"description": "d"}})
        for out in (one, updated):
            self.assertEqual(next(iter(out)), "kronn_readiness")
            self.assertEqual(out["kronn_readiness"]["ready"], False)
            self.assertEqual(out["kronn_notice"], "approve plan")

    def test_is_declared_and_dispatched(self):
        self.assertIn("workflow_update_step", self.mod.DISPATCH)
        tool = next(t for t in self.mod.TOOLS if t["name"] == "workflow_update_step")
        self.assertEqual(tool["inputSchema"]["required"], ["workflow_id", "fields"])


class _StubBackend:
    """A loopback HTTP stub standing in for Kronn: records each request and
    answers with an ApiResponse envelope. No real Kronn is involved."""

    def __init__(self):
        import http.server
        import threading
        calls = self.calls = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def _answer(self):
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length) if length else b""
                calls.append((self.command, self.path, body))
                data = json.dumps({"success": True, "data": {"id": "wf-1", "saved": len(body)}})
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data.encode())

            do_GET = do_POST = do_PUT = do_PATCH = _answer

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


class RealStdioSizeContractTests(unittest.TestCase):
    """KT-1139 end to end: a real bridge process on real pipes."""

    def test_big_call_then_overflow_then_small_call_on_one_connection(self):
        backend = _StubBackend()
        self.addCleanup(backend.close)
        env = {key: value for key, value in os.environ.items() if key not in {
            "KRONN_TASK_WORKER_CONTEXT", "KRONN_DISCUSSION_ID", "KRONN_AUTH_TOKEN",
            "KRONN_BRIDGE_TOKEN", "KRONN_SESSION_ID",
        }}
        env["KRONN_BACKEND_URL"] = backend.url
        with tempfile.TemporaryDirectory() as home:
            env["HOME"] = home
            process = subprocess.Popen(
                [sys.executable, str(_SCRIPT)], stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env,
            )
            try:
                def send(payload, chunk=65536):
                    for start in range(0, len(payload), chunk):
                        process.stdin.write(payload[start:start + chunk])
                        process.stdin.flush()

                def receive(timeout=30):
                    ready, _, _ = select.select([process.stdout], [], [], timeout)
                    self.assertTrue(ready, "the bridge stopped answering")
                    return json.loads(process.stdout.readline())

                send(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                                 "params": {"clientInfo": {"name": "codex-cli"}}}).encode()
                     + b"\n")
                self.assertEqual(receive()["id"], 1)

                arguments = _large_workflow_arguments()
                big = _request_line(2, arguments=arguments, id_last=True)
                self.assertGreater(len(big), 1024 * 1024)
                send(big + b"\n", chunk=4093)
                saved = receive()
                self.assertEqual(saved["id"], 2)
                self.assertNotIn("isError", saved["result"])
                puts = [call for call in backend.calls if call[0] == "PUT"]
                self.assertEqual(len(puts), 1)
                self.assertEqual(puts[0][1], "/api/workflows/wf-big")
                self.assertEqual(len(json.loads(puts[0][2])["steps"]), len(arguments["steps"]))
                calls_before = len(backend.calls)

                secret = "SECRET-WORKFLOW-CONTENT"
                limit = 8 * 1024 * 1024
                over = _request_line(3, arguments={
                    "workflow_id": "wf-big", "name": secret + "z" * limit})
                send(over + b"\n", chunk=1 << 20)
                refused = receive()
                self.assertEqual(refused["id"], 3)
                payload = json.loads(refused["result"]["content"][0]["text"])
                self.assertEqual(payload["error_code"], "request_too_large")
                self.assertEqual(payload["limit_bytes"], limit)
                self.assertEqual(len(backend.calls), calls_before, "nothing was executed")

                small = _request_line(4, name="workflow_update_step", arguments={
                    "workflow_id": "wf-big", "step_name": "étape-0",
                    "fields": {"prompt_template": "Nouvelle consigne"}})
                send(small + b"\n")
                patched = receive()
                self.assertEqual(patched["id"], 4)
                self.assertNotIn("isError", patched["result"])
                method, path, body = backend.calls[-1]
                self.assertEqual((method, path), ("PATCH", "/api/workflows/wf-big/step"))
                self.assertEqual(json.loads(body)["fields"],
                                 {"prompt_template": "Nouvelle consigne"})
                self.assertIsNone(process.poll(), "the process is alive and serving")
            finally:
                process.stdin.close()
                process.wait(timeout=10)
                stderr = process.stderr.read().decode("utf-8", errors="replace")
                process.stdout.close()
                process.stderr.close()
        self.assertEqual(process.returncode, 0)
        self.assertNotIn(secret, stderr)


class BridgeSecretEnvFileTests(unittest.TestCase):
    """KT-1082: Vibe declares the secrets file; the bridge loads it at start."""

    _NAMES = ("KRONN_BRIDGE_SECRET_ENV_FILE", "KRONN_BRIDGE_TOKEN", "KRONN_WORKFLOW_STEP_CONTEXT")

    def setUp(self):
        self._dir = tempfile.TemporaryDirectory()
        self.addCleanup(self._dir.cleanup)
        saved = {name: os.environ.pop(name, None) for name in self._NAMES}

        def restore():
            for name, value in saved.items():
                os.environ.pop(name, None)
                if value is not None:
                    os.environ[name] = value

        self.addCleanup(restore)

    def _write(self, mode):
        path = os.path.join(self._dir.name, "env.json")
        with open(path, "w") as handle:
            json.dump({"KRONN_BRIDGE_TOKEN": "kbt_file", "KRONN_AUTH_TOKEN": "admin"}, handle)
        os.chmod(path, mode)
        os.environ["KRONN_BRIDGE_SECRET_ENV_FILE"] = path
        return path

    def test_an_owner_only_file_sets_the_bridge_token(self):
        self._write(0o600)
        module = _load_module()
        self.assertEqual(module._bearer_token(), "kbt_file")

    def test_an_unnamed_variable_is_never_loaded(self):
        before = os.environ.get("KRONN_AUTH_TOKEN")
        self._write(0o600)
        _load_module()
        self.assertEqual(os.environ.get("KRONN_AUTH_TOKEN"), before)

    @unittest.skipUnless(os.name == "posix", "POSIX permissions")
    def test_a_file_others_can_read_is_ignored(self):
        self._write(0o644)
        with contextlib.redirect_stderr(io.StringIO()):
            _load_module()
        self.assertIsNone(os.environ.get("KRONN_BRIDGE_TOKEN"))

    def test_a_held_value_wins_over_the_file(self):
        self._write(0o600)
        os.environ["KRONN_BRIDGE_TOKEN"] = "kbt_env"
        module = _load_module()
        self.assertEqual(module._bearer_token(), "kbt_env")


if __name__ == "__main__":
    unittest.main()


class WorkflowGuideThroughToolManualTests(unittest.TestCase):
    """KT-1341 — the workflow architect is read through tool_manual, by section."""

    def setUp(self):
        self.mod = _load_module()

    def test_the_guide_is_listed_and_read_by_section(self):
        listed = self.mod.call_tool_manual({})
        self.assertIn("workflow-architect", listed["available"])
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {"skill": "workflow-architect", "content": "## Reach"}}) as http:
            reach = self.mod.call_tool_manual({"tool": "workflow-architect", "section": "Reach — projects"})
        http.assert_called_once_with("GET", "/api/skills/workflow-architect/guide?section=Reach%20%E2%80%94%20projects")
        self.assertEqual(reach["content"], "## Reach")
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {"contents": []}}) as http:
            self.mod.call_tool_manual({"tool": "workflow-architect"})
        http.assert_called_once_with("GET", "/api/skills/workflow-architect/guide")

    def test_the_media_guide_is_read_the_same_way_and_the_media_tools_name_it(self):
        self.assertIn("media-architect", self.mod.call_tool_manual({})["available"])
        with mock.patch.object(self.mod, "_http", return_value={"success": True, "data": {"content": "## File it"}}) as http:
            self.mod.call_tool_manual({"tool": "media-architect", "section": "File it"})
        http.assert_called_once_with("GET", "/api/skills/media-architect/guide?section=File%20it")
        described = {item["name"]: item["description"] for item in self.mod.TOOLS}
        for tool in ("media_generate", "media_workflow_get", "tool_manual"):
            self.assertIn("media-architect", described[tool], tool)

    def test_a_media_manual_names_no_argument_its_tool_does_not_take(self):
        declared = {
            item["name"]: set(item["inputSchema"].get("properties", {})) for item in self.mod.TOOLS
        }
        required = {item["name"]: item["inputSchema"].get("required", []) for item in self.mod.TOOLS}
        # Refused without one of its two bodies, which a schema cannot say.
        required["disc_append"] = ["content", "wait_for_reply"]
        tools = ("media_generate", "media_workflow_get", "asset_find", "asset_add", "asset_export")
        for tool in tools:
            for argument in ("wake_when_ready", "idempotency_key"):
                self.assertNotIn(argument, declared[tool])
                self.assertNotIn(argument, self.mod.TOOL_MANUALS[tool], tool)
        guide = Path(__file__).parent.parent / "src" / "skills" / "media-architect.md"
        texts = [guide.read_text(encoding="utf-8"), *(self.mod.TOOL_MANUALS[tool] for tool in tools)]
        calls = re.findall(r"\b([a-z]+(?:_[a-z]+)+)\(\{([^}]*)", " ".join(texts))
        self.assertGreater(len(calls), 8)
        for tool, given in calls:
            for argument in re.findall(r"(?:^|, )([a-z_]+)(?=:|,|$)", given):
                self.assertIn(argument, declared[tool], f"{tool}({given})")
            for argument in required[tool]:
                self.assertIn(argument, given, f"{tool}({given})")

    def test_the_room_scope_manual_names_the_workflow_scope(self):
        manual = self.mod.TOOL_MANUALS["room_scope"]
        self.assertIn("full_access_projects", manual)
        self.assertIn("workflow's scope", manual)
        self.assertIn("Projects accessible", manual)


class GuidedTourTests(unittest.TestCase):
    def setUp(self):
        self.mod = _load_module()
        with mock.patch.object(self.mod, "_mark_onboarded"):
            self.guide = self.mod.call_kronn_intro({})["guide"]

    def test_tour_routes_to_advertised_tools_and_existing_manuals(self):
        guide = self.guide
        tools = {item["name"] for item in self.mod.TOOLS}
        references = set(re.findall(r"`([a-z]+_[a-z_]+)`", guide))
        self.assertIn("workflow_step_schema", references)
        self.assertIn("task_exec_prepare", references)
        self.assertIn("workflow_run_get", references)
        self.assertIn("qp_batch_run", references)
        first_steps = {"disc_create", "disc_append", "disc_invite_peer", "workflow_trigger",
                       "workflow_active_runs", "qa_create_draft"}
        self.assertFalse(first_steps - references)
        self.assertFalse(references - tools)
        self.assertFalse(references - self.mod.DISPATCH.keys())
        for tool in ("page_create", "media_generate", "workflow-architect"):
            self.assertIn(tool, self.mod.call_tool_manual({})["available"])
        self.assertIn("local:comfyui", self.mod.call_tool_manual({"tool": "media_generate"})["manual"])

    def test_tour_explains_local_selection_and_human_decisions(self):
        guide = self.guide
        local = guide.split("## Images, sons, vidéos et modèles 3D", 1)[1].split("##", 1)[0]
        self.assertRegex(local, r"agent_list.*local:comfyui.*media_generate.*media_job_status")
        self.assertRegex(local, r"media_workflow_get.*asset_find.*media-architect")
        self.assertIn("Dans l’interface, tu ajoutes les shadows", guide)
        self.assertIn("Par défaut, seul le résultat principal continue", guide)
        self.assertIn("Une sortie tronquée est un aperçu", guide)
        self.assertNotIn("~5x", guide)

    def test_tour_and_readmes_follow_the_runtime_step_count(self):
        count = len(_backend_step_types())
        guide = self.guide
        self.assertIn(f"{count} types d’étapes", guide)
        for name, label in (("README.md", "step types"), ("README.fr.md", "types d’étapes")):
            with self.subTest(name=name):
                readme = (_SCRIPT.parents[2] / name).read_text(encoding="utf-8")
                self.assertIn(f"[{count} {label}](backend/src/api/workflow_step_schema.json)", readme)
                self.assertIn("`Decide`", readme)
