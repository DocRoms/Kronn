#!/usr/bin/env python3
"""Start a disposable 0.15.5 review project. No connection to a running instance."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import shlex
import shutil
import signal
import socket
import sqlite3
import subprocess
import tempfile
from threading import Thread
import time
import urllib.error
import urllib.request
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        if port < 10000:
            raise RuntimeError("Expected a high ephemeral port")
        return port


def start(folder, binary, port, ui):
    # The sandbox script clears the environment. Also isolate HOME for the
    # machine-wide build queue. Never let a test discover a real agent binary.
    wrapper = folder / "start"
    fake = folder / "bin"
    fake.mkdir()
    for agent in ("claude", "codex", "gemini", "opencode", "copilot", "vibe", "kiro-cli"):
        command = fake / agent
        command.write_text("#!/bin/sh\necho 'Offline acceptance fixture' >&2\nexit 1\n")
        command.chmod(0o700)
    wrapper.write_text(
        '#!/bin/sh\nset -eu\nexport HOME="$KRONN_HOST_HOME"\n'
        f'export PATH={shlex.quote(str(fake))}:"$PATH"\n'
        'printf "\\n[workers]\\nmax_concurrent_builds = 1\\n" >> "$KRONN_DATA_DIR/config.toml"\n'
        f'exec {shlex.quote(str(binary))}\n'
    )
    wrapper.chmod(0o700)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(folder),
               KRONN_E2E_BINARY=str(wrapper), KRONN_E2E_DEV_UI_PORT=str(ui))
    pid = subprocess.check_output(
        [ROOT / "scripts/e2e-sandbox-backend.sh", folder / "data", str(port)],
        env=env, text=True,
    )
    return int(pid)


class Sandbox:
    def __init__(self, folder, port):
        self.folder = folder
        self.repo = folder / "project"
        self.data = folder / "data"
        self.db = self.data / "kronn.db"
        assert port >= 10000 and (self.data / "sandbox-owner").read_text().strip() == "kronn-e2e-sandbox-v1"
        self.url = f"http://127.0.0.1:{port}"
        self.client = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def api(self, path, body=None, method=None, raw=False, agent=False):
        request = urllib.request.Request(
            self.url + "/api/" + path,
            data=json.dumps(body).encode() if body is not None else None,
            headers={"Content-Type": "application/json"}, method=method,
        )
        if agent:
            request.add_header("x-kronn-agent", "acceptance")
        try:
            with self.client.open(request, timeout=30) as reply:
                data = reply.read().decode()
        except urllib.error.HTTPError as error:
            data = error.read().decode()
            raise RuntimeError(f"{path}: {error.code} {data[:400]}") from error
        if raw:
            return data
        result = json.loads(data)
        if not result["success"]:
            raise RuntimeError(f"{path}: {result.get('error_code')} {result['error']}")
        return result["data"]

    def git(self, *args):
        env = dict(PATH="/usr/bin:/bin", HOME=str(self.data / "host-home"),
                   GIT_CONFIG_NOSYSTEM="1", LC_ALL="C")
        return subprocess.check_output(["git", "-C", self.repo, *args], env=env, text=True)

    def project(self):
        self.repo.mkdir()
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Kronn Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        (self.repo / "README.md").write_text("Kronn acceptance project\n")
        (self.repo / "Makefile").write_text("check:\n\t@sleep 3\n")
        self.git("add", ".")
        self.git("commit", "-qm", "Initial fixture")
        return self.api("projects", dict(path=str(self.repo), name="Kronn 0.15.5 checks", branch="main",
                            ai_configs=[], has_project=False, hidden=False))["id"]

    def workflow(self, project, name, steps, agent=False, **kwargs):
        return self.api("workflows", dict(project_id=project, name=name,
                        trigger={"type": "Manual"}, steps=steps, **kwargs), agent=agent)["id"]


def step(name, kind, **kwargs):
    return dict(name=name, step_type={"type": kind}, **kwargs)


def command(name, program, *args, **kwargs):
    return step(name, "Exec", exec_command=program, exec_args=args, **kwargs)


ISOLATED = dict(workspace_config=dict(require_isolation=True))
INPUTS = [dict(name="text", label="Text", placeholder="")]


def trigger(s, workflow, **values):
    path = f"workflows/{workflow}"
    s.api(path + "/trigger", {"variables": values}, raw=True)
    return s.api(path + "/runs")[0]


def finished(s, workflow, run):
    for _ in range(150):
        result = s.api(f"workflows/{workflow}/runs/{run}")
        if result["status"] not in ("Running", "Pending"):
            return result
        time.sleep(0.1)
    raise RuntimeError(f"Run {run} did not finish")


def export_check(s, p):
    f = s.workflow(p, "01-02 Export", [
        command("Perl", "perl", "-e", 'my $token = "kr-example-perl";\nprint "demo";'),
        command("PHP", "php", "-r", '$password = "kr-example-php";\necho "demo";'),
    ], exec_allowlist=["perl", "php"], enabled=False)
    raw = s.api(f"workflows/{f}/export", raw=True)
    assert "kr-example-" not in raw and "print" in raw
    fields = json.loads(raw)["redacted_fields"]
    assert {x["name"].split()[-1]: x.get("line") for x in fields} == {"Perl": 1, "PHP": None}
    s.api("workflows/import/preview", {"content": raw, "project_id": p})
    print("01 Import preview accepted. Perl line 1 masked, PHP argument masked in full.")


def disk_check(s, p):
    def checkout(label, last, expected):
        f = s.workflow(p, "03 " + label, [command("first", "cat", "README.md"), last],
                       exec_allowlist=["cat"], **ISOLATED)
        r = trigger(s, f)
        assert r["status"] == expected
        path = Path(r["workspace_path"]).resolve()
        assert s.repo.resolve() in path.parents
        return path

    def inventory():
        entries = s.api("maintenance/disk/worktrees?project_id=" + p)["entries"]
        return {Path(x["path"]).resolve(): x["unsaved"] for x in entries}

    missing = command("missing", "cat", "missing.txt")
    clean = checkout("Delete this clean run", missing, "Failed")
    dirty = checkout("Keep modified", missing, "Failed")
    active = checkout("Keep active", step("hold", "Gate", gate_message="Leave open"), "WaitingApproval")
    before = s.git("worktree", "list", "--porcelain")
    assert inventory()[dirty] is False
    (dirty / "README.md").write_text("Unsaved work\n")
    flags = inventory()
    assert flags[dirty] and flags[clean] is False and active in flags
    assert before == s.git("worktree", "list", "--porcelain")
    assert all(f"worktree {path}\n" in before for path in (dirty, clean, active))
    print("04 Unsaved change detected. Git worktree list unchanged.")


def resume_check(s, p):
    cli = s.folder / "bin/claude"
    assert any(x.get("path") == str(cli) and x["agent_type"] == "ClaudeCode" for x in s.api("agents"))
    counter = s.folder / "first"
    cwd = s.folder / "agent-cwd"
    f = s.workflow(p, "05 Resume agent", [
        command("first", "sh", "-c", 'echo one >> "$0"; cat README.md', str(counter)),
        step("second", "Agent", agent="ClaudeCode", prompt_template="Answer READY."),
    ], exec_allowlist=["sh"], **ISOLATED)
    run = trigger(s, f)
    assert run["status"] == "Failed" and run["step_results"][1]["status"] == "Failed"
    rid = run["id"]
    old = finished(s, f, rid)
    cli.write_text("""#!/bin/sh
case "$1" in
    --version|-v) echo fixture; exit 0;;
    auth) echo '{"loggedIn":true}'; exit 0;;
esac
pwd > %s
echo '{"type":"system","subtype":"init","session_id":"fixture"}'
for letter in R E A D Y; do
    echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"'"$letter"'"}}}'
    case "$PWD" in */05-Resume-agent-*) ;; *) sleep 1;; esac
done
echo '{"type":"result","subtype":"success","is_error":false,"result":"READY","terminal_reason":"completed"}'
""" % shlex.quote(str(cwd)))
    s.api(f"workflow-runs/{rid}/resume", {})
    new = finished(s, f, rid)
    assert new["id"] == rid and new["status"] == "Success"
    assert new["step_results"][0] == old["step_results"][0]
    assert new["step_results"][1]["output"].strip() == "READY"
    assert Path(cwd.read_text().strip()).resolve() == Path(old["workspace_path"]).resolve()
    assert counter.read_text() == "one\n"
    print("05 Same run, same checkout, first step ran once.", rid[:8])


def repeat_check(s, p, sink):
    url = f"http://127.0.0.1:{sink.server_port}/{sink.key}"
    child = s.workflow(p, "06 Local write", [
        command("write", "curl", "-q", "--noproxy", "*", "--fail", "-d", "one", url,
                external_effect=True),
        command("fail", "cat", "missing.txt"),
    ], exec_allowlist=["curl", "cat"], **ISOLATED)
    parent = s.workflow(p, "07 Confirm replay", [step("call", "SubWorkflow", sub_workflow_id=child)])
    run = trigger(s, parent)
    assert run["status"] == "Failed"
    path = "workflow-runs/" + run["id"] + "/resume"
    assert json.loads(s.api(path, {}, raw=True))["error_code"] == "run_resume_uncertain_effect"
    denied = s.api(path, {"retry_uncertain_effect": True}, agent=True, raw=True)
    assert json.loads(denied)["error_code"] == "run_resume_human_confirmation_required"
    assert sink.writes == 1
    print("06 Human confirmation required. One loopback POST.", run["id"][:8])


def guard_check(s, p):
    gate = step("gate", "JsonData", json_data_payload={"message": "Blocked"},
                on_result=[{"contains": "OK", "action": {"type": "Guard"}}])
    f = s.workflow(p, "08 Guard", [gate], variables=INPUTS)
    first = trigger(s, f, text="first")
    path = "workflow-runs/" + first["id"] + "/relaunch"
    launch = s.api(path, {"variables": {"text": "second"}})
    new = finished(s, f, launch["run_id"])
    old = finished(s, f, first["id"])
    assert old["status"] == new["status"] == "StoppedByGuard"
    assert old["step_results"][0]["condition_result"] == "Guard"
    assert not any(x["is_rollback"] for x in old["step_results"])
    assert new["relaunched_from_run_id"] == old["id"]
    assert s.api("workflow-runs/" + new["id"] + "/relaunch")["values"] == {"text": "second"}
    print("08 Guard retained, no rollback. Linked run has edited input.", new["id"][:8])


def builds(s, p):
    queue = s.data / "host-home/.cache/kronn/build-queue"
    pair = [s.workflow(p, "16 Build " + name, [command("build", "make", "check")],
                       exec_allowlist=["make"], **ISOLATED) for name in "AB"]
    waited = released = False
    with ThreadPoolExecutor(2) as pool:
        jobs = [pool.submit(trigger, s, pair[0])]
        while not all(job.done() for job in jobs):
            try:
                tickets = [json.loads(t.read_bytes()[1:]) for t in queue.glob("*.ticket")]
            except (FileNotFoundError, json.JSONDecodeError):
                time.sleep(0.05)
                continue
            states = [t["state"] for t in tickets]
            assert states.count("running") <= 1
            if len(jobs) == 1 and states == ["running"]:
                jobs.append(pool.submit(trigger, s, pair[1]))
            waited |= sorted(states) == ["running", "waiting"]
            released |= waited and states == ["running"] and any(j.done() for j in jobs)
            time.sleep(0.08)
        assert all(j.result()["status"] == "Success" for j in jobs)
    assert waited and released
    assert "host build queue: 1/1 slots in use" in (s.data / "kronn.log").read_text()
    print("16 Queue reported 1/1 slots in use. Second started after release. Both succeeded.")


def prompt(text):
    return [step("reply", "Agent", agent="ClaudeCode", prompt_template=text)]


def review(s, p):
    f = s.workflow(p, "09 Review", prompt("Original"), enabled=True)

    def revise(text):
        result = s.api("workflows/" + f, dict(steps=prompt(text)), method="PUT", agent=True)
        assert not result["enabled"]

    revise("First edit")
    labels = ("10-11 A", "10-11 B", "12 Fresh")
    for label in labels:
        g = s.workflow(p, label, [
            command("demo", "python3", "-c", f"import sys; print('{label}', sys.argv[1])", "{{text}}")
        ], variables=INPUTS, agent=True, exec_allowlist=["python3"])
        saved = s.api("workflows/" + g)
        assert not saved["enabled"] and saved["steps"][0]["exec_agent_written"]
    s.api("external-api/connections", dict(display_name="12 Dummy", mention_alias="fixture",
          origin_preset="other", endpoint="http://127.0.0.1:1/v1", api_key="fixture-value-only",
          tools_enabled=False))
    pending = {item["name"]: item for item in s.api("workflows/auto-disabled")}
    assert all(len(pending[x]["pending_lines"]) == 1 for x in labels)
    assert pending["09 Review"]["reason"] == "agent_edit"

    def next_edit():
        revise("Second edit")
        updated = s.api("workflows/" + f)
        assert not updated["enabled"] and updated["steps"][0]["prompt_template"] == "Second edit"

    return next_edit


def uid():
    return str(uuid4())


def seed(s, p):
    leaf = s.workflow(p, "13 Quota child", prompt("Test only"))
    root = s.workflow(p, "13 Quota parent", [step("call", "SubWorkflow", sub_workflow_id=leaf)])
    now = datetime.now(timezone.utc).replace(microsecond=0)
    stamp = now.isoformat()
    reset = now + timedelta(hours=8)
    branch = "fixture-" + uid()[:8]
    path = str(s.repo / ".kronn/worktrees" / branch)
    sha = s.git("rev-parse", "HEAD").strip()
    s.git("worktree", "add", "-q", "-b", branch, path, sha)

    # Refusals and conversation history are fixtures, never real provider calls.
    with sqlite3.connect(s.db) as db:
        db.execute("PRAGMA foreign_keys=ON")

        def insert(table, **fields):
            db.execute(f"INSERT INTO {table} ({','.join(fields)}) VALUES "
                       f"({','.join('?' for _ in fields)})", tuple(fields.values()))

        dates = dict(created_at=stamp, updated_at=stamp)

        def room(title, **fields):
            d = uid()
            insert("discussions", id=d, title=title, project_id=p, **dates, **fields)
            return d

        def message(d, n, content, role="User", **fields):
            m = uid()
            insert("messages", id=m, discussion_id=d, role=role, content=content, sort_order=n,
                   timestamp=stamp, agent_type=None if role == "User" else "ClaudeCode", **fields)
            db.execute("UPDATE discussions SET next_message_seq=?,message_count=? WHERE id=?", (n+1, n, d))
            return m

        def failed(d, reason):
            job = uid()
            insert("agent_dispatch_jobs", id=job, discussion_id=d, trigger_sort_order=1,
                   trigger_message_id=message(d, 1, "Local test"), dedupe_key=job, status="Failed",
                   available_at=stamp, claimed_at=stamp, last_error=reason, **dates)
            return job

        parent, child = uid(), uid()
        for rid, wf, name, extra in [
            (parent, root, "call", dict(child_run_id=child)),
            (child, leaf, "reply", dict(step_agent="ClaudeCode", step_model="fixture")),
        ]:
            wait = dict(id=uid(), wake_at=(reset + timedelta(minutes=5)).isoformat(),
                        reset_at=reset.isoformat(), attempt=1)
            result = dict(step_name=name, status="WaitingQuota", output="", duration_ms=0,
                          started_at=stamp, quota_wait=wait, **extra)
            insert("workflow_runs", id=rid, workflow_id=wf, project_id=p, started_at=stamp,
                   status="WaitingQuota", parent_run_id=parent if rid == child else None,
                   step_results_json=json.dumps([result]))

        audit = uid()
        insert("audit_runs", id=audit, project_id=p, kind="Full", agent_type="ClaudeCode",
               started_at=stamp, status="Interrupted")
        insert("audit_run_steps", audit_run_id=audit, step_index=0, file_label="13 audit.md",
               started_at=stamp, ended_at=stamp, cli_success=0,
               step_warning=f"Provider rate limit exceeded (reset at {reset:%Y-%m-%dT%H:%M:%SZ})")

        d = room("14 Reply after tool")
        job = failed(d, "agent finished without a durable reply")
        error = dict(kind="agent_error", retry_dispatch_id=job, status=429, tool_rounds=1,
                     summary="Interrupted · Retry-After 28800 s", detail="Local test",
                     tier="default", retried=False)
        message(d, 2, "[kronn:agent-error]\n" + json.dumps(error), "System",
                agent_dispatch_job_id=job, model="fixture")

        lead = room("15 Principal")
        sub = room("15 Worker", workspace_path=path, worktree_branch=branch)
        dispatch = failed(sub, "task worker refused by its provider: failure_kind=rate_limit; "
                          f"announced reset {reset:%Y-%m-%d %H:%M} UTC; no fallback link took it over.")
        run, task, execution, workspace = uid(), uid(), uid(), uid()
        insert("orchestration_runs", id=run, discussion_id=lead, project_id=p, **dates)
        insert("planning_tasks", id=task, task_number=155001, title="15 Worker", **dates)
        insert("task_executions", id=execution, orchestration_run_id=run, task_id=task,
               parent_discussion_id=lead, sub_discussion_id=sub, dispatch_job_id=dispatch,
               status="Interrupted", interrupted_from_status="Working", worker_target_kind="agent",
               worker_agent_type="ClaudeCode", child_branch=branch, base_sha=sha, **dates)
        insert("discussion_workspaces", id=workspace, disc_id=sub, project_id=p, task_id=task,
               workspace_path=path, canonical_path=path, branch=branch, head_sha=sha,
               ownership="managed", state="attached", parent_discussion_id=lead, base_sha=sha,
               task_execution_id=execution, **dates)
        db.execute("UPDATE task_executions SET workspace_id=? WHERE id=?", (workspace, execution))
        insert("task_execution_recovery", task_execution_id=execution, recovery_action="resume_worker",
               recovery_reason="failed", pending=1, last_activity_at=stamp, updated_at=stamp)

        history = room("17 Long history")
        for i in range(1, 200, 2):
            user = message(history, i, f"Question {i}")
            message(history, i+1, "Saffron lighthouse" if i == 3 else f"Reply {i+1}",
                    "Agent", reply_to_message_id=user)
        cards = room("18 Decisions")
        message(cards, 1, "Choose two settings.")
        specs = [dict(version=1, key=key, question=title,
                      options=[dict(id=x.lower(), label=x) for x in options])
                 for key, title, options in [("colour", "Colour?", ["Red", "Blue"]),
                                            ("shape", "Shape?", ["Disc", "Square"])]]
        fence = chr(96) * 3
        body = "\n\n".join(f"{fence}kronn-question\n{json.dumps(x)}\n{fence}" for x in specs)
        source = message(cards, 2, body, "Agent")
        for i, spec in enumerate(specs):
            insert("discussion_questions", id=uid(), discussion_id=cards, source_message_id=source,
                   fence_index=i, question_key=spec["key"], payload_json=json.dumps(spec), **dates)
    return cards


class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path != "/" + self.server.key:
            self.send_error(404)
            return
        self.server.writes += 1
        print("07 Local POST count", self.server.writes, flush=True)
        self.send_response(204)
        self.end_headers()

    def log_message(self, *_):
        pass


def prepare(s, sink):
    p = s.project()
    export_check(s, p)
    disk_check(s, p)
    resume_check(s, p)
    repeat_check(s, p, sink)
    guard_check(s, p)
    builds(s, p)
    revise = review(s, p)
    cards = seed(s, p)
    assert len(s.api(f"discussions/{cards}/questions")["questions"]) == 2
    rows = [r for r in s.api("activity")["rows"] if r.get("quota")]
    assert len(rows) == 4 and all(r["quota"].get("reset_at") for r in rows)
    actions = {r["actions"][0]["id"]: r["actions"][0]["args"] for r in rows}
    assert actions["resume_agent_turn"]["tool_rounds"] == "1"
    assert {"resume_audit", "resume_worker", "resume_workflow_run"} <= actions.keys()
    print("Owner fixtures ready. Four quota rows and two open questions.")
    return revise, cards


def owns(pid, port):
    listener = subprocess.run(["lsof", "-nP", f"-iTCP:{port}", "-sTCP:LISTEN", "-t"],
                              capture_output=True, text=True)
    return str(pid) in listener.stdout.split()


def serve(s, pid, port, ui, revise, cards):
    frontend = ROOT / "frontend"
    node = shutil.which("node")
    env = dict(PATH="/usr/bin:/bin", HOME=str(s.folder), KRONN_VITE_BACKEND_URL=s.url,
               KRONN_BACKEND_URL=s.url, VITE_DEV_PORT=str(ui), VITE_CACHE_DIR=str(s.folder / "vite"))
    vite = subprocess.Popen([node, "node_modules/vite/bin/vite.js", "--host", "127.0.0.1",
                             "--port", str(ui), "--strictPort"], cwd=frontend, env=env)
    try:
        url = f"http://127.0.0.1:{ui}"
        for _ in range(100):
            if vite.poll() is not None:
                raise RuntimeError("Vite stopped")
            try:
                with s.client.open(url + "/api/projects", timeout=2) as reply:
                    assert json.load(reply)["data"][0]["path"] == str(s.repo)
                    break
            except urllib.error.URLError:
                time.sleep(0.2)
        else:
            raise RuntimeError("UI proxy did not reach the disposable project")
        marker = s.folder / "edit"
        print(f"Project {url}\n18 {url}/discussions/{cards}?question=shape\n"
              f"09 While reviewing, run in another terminal: touch {marker}\n"
              "Ctrl+C stops the servers and removes this project.", flush=True)
        next_check = time.monotonic()
        counts = None
        while vite.poll() is None:
            if time.monotonic() >= next_check:
                if not owns(pid, port):
                    raise RuntimeError("Sandbox stopped")
                next_check = time.monotonic() + 5
                # Let the reviewer see whether a cancel or batch answer sent work.
                with sqlite3.connect(f"file:{s.db}?mode=ro", uri=True) as db:
                    current = db.execute("""
                        SELECT d.title, COUNT(j.id) FROM discussions d
                        LEFT JOIN agent_dispatch_jobs j ON j.discussion_id=d.id
                        WHERE d.title IN ('14 Reply after tool','15 Worker','18 Decisions')
                        GROUP BY d.title ORDER BY d.title""").fetchall()
                if current != counts:
                    print("Dispatch totals", dict(current), flush=True)
                    counts = current
            if marker.exists():
                marker.unlink()
                revise()
                print("09 Second agent edit saved.", flush=True)
            time.sleep(1)
    finally:
        vite.terminate()
        vite.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    parser.add_argument("--binary", type=Path, default=target / "debug/kronn")
    parser.add_argument("--check-only", action="store_true", help="Verify and discard the project")
    args = parser.parse_args()
    if not __debug__ or not args.binary.is_file():
        parser.error("Use Python without -O and pass --binary pointing to the candidate")
    os.umask(0o077)
    port, ui = free_port(), free_port()
    while ui == port:
        ui = free_port()
    with tempfile.TemporaryDirectory(prefix="kr-0155-", dir="/tmp") as tmp:
        folder = Path(tmp).resolve()
        pid = start(folder, args.binary.resolve(), port, ui)
        print(f"Sandbox {folder} backend {port} pid {pid}", flush=True)
        try:
            s = Sandbox(folder, port)
            with HTTPServer(("127.0.0.1", 0), Receiver) as sink:
                sink.key, sink.writes = uid(), 0
                Thread(target=sink.serve_forever, daemon=True).start()
                try:
                    revise, cards = prepare(s, sink)
                    if not args.check_only:
                        serve(s, pid, port, ui, revise, cards)
                finally:
                    sink.shutdown()
        finally:
            if owns(pid, port):
                os.kill(pid, signal.SIGTERM)
                for _ in range(50):
                    if not owns(pid, port):
                        break
                    time.sleep(0.1)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        main()
    except KeyboardInterrupt:
        pass
