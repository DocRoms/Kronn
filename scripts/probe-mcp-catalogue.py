#!/usr/bin/env python3
"""Start every MCP server of the catalogue once and say whether it answers.

usage: scripts/probe-mcp-catalogue.py [--seconds N] [--kronn-image IMAGE] [id …]

Each program runs in a throwaway container with fake values, never on this
machine and never with a real account: `npx` and `uvx` in a bare image of their
runtime, glab in the image of the version Kronn's Dockerfile pins, an entry that
runs `docker` as the catalogue writes it, and fastly-mcp, which has no image, in
the one named by `--kronn-image`.
A remote server is asked to initialize over HTTP: 401 means it is there and
wants a sign-in. Needs Docker and network access.
"""
import argparse
import concurrent.futures
import json
import os
import pathlib
import queue
import re
import subprocess
import threading
import time
import urllib.error
import urllib.request
import uuid

BACKEND = pathlib.Path(__file__).resolve().parents[1] / "backend"
REGISTRY = BACKEND / "src/core/registry.rs"
GLAB = re.search(r"ARG GLAB_VERSION=(\S+)", (BACKEND / "Dockerfile").read_text()).group(1)
RUNTIMES = {
    "npx": "node:26-trixie-slim",
    "uvx": "ghcr.io/astral-sh/uv:python3.13-trixie-slim",
    "glab": f"gitlab/glab:v{GLAB}",
}
FAKE = {
    "MDB_MCP_CONNECTION_STRING": "mongodb://127.0.0.1:27017",
    "REDIS_HOST": "127.0.0.1",
    "MYSQL_HOST": "127.0.0.1",
    "POSTGRES_HOST": "127.0.0.1",
    "POSTGRES_PORT": "5432",
    "AWS_REGION": "eu-west-1",
    "SLACK_TEAM_ID": "T000",
    "SLACK_BOT_TOKEN": "xoxb-fake",
}
INITIALIZE = {
    "jsonrpc": "2.0",
    "id": 1,
    "method": "initialize",
    "params": {
        "protocolVersion": "2025-06-18",
        "capabilities": {},
        "clientInfo": {"name": "catalogue-probe", "version": "1"},
    },
}


def entries(source):
    """(id, launch, env_keys): launch is an argv, or (kind, address) for a remote server."""
    constants = dict(re.findall(r'const (\w+): &str\s*=\s*"([^"]+)"', source))
    catalogue = source[: source.index("pub fn legacy_registry_replacement")]
    pattern = (
        r'id: "(mcp-[^"]+)"\.into\(\).*?transport: McpTransport::(\w+)( \{.*?\n {12}\}|)'
        r".*?env_keys: vec!\[(.*?)\]"
    )
    for name, kind, body, env in re.findall(pattern, catalogue, re.S):
        if kind == "Stdio":
            args = re.search(r"args: (.*)", body, re.S).group(1)
            words = re.findall(r'"([^"]*)"|\b([A-Z][A-Z_]{4,})\b', args)
            launch = [re.search(r'command: "([^"]+)"', body).group(1)]
            launch += [text or constants[constant] for text, constant in words]
        elif kind in ("Sse", "Streamable"):
            launch = (kind, re.search(r'url: "([^"]+)"', body).group(1))
        else:
            continue
        yield name, launch, re.findall(r'"([^"]+)"', env)


def fake_value(key):
    return FAKE.get(key, "https://example.invalid" if "URL" in key or key.endswith("HOST") else "fake-key")


def probe_remote(kind, url):
    headers = {"User-Agent": "catalogue-probe/1", "Accept": "text/event-stream"}
    if kind == "Sse":
        # That transport opens with a GET whose stream names where to post.
        request = urllib.request.Request(url, headers=headers)
    else:
        headers |= {"Content-Type": "application/json"}
        headers["Accept"] = "application/json, text/event-stream"
        request = urllib.request.Request(url, json.dumps(INITIALIZE).encode(), headers)
    try:
        with urllib.request.urlopen(request, timeout=20) as answer:
            return "OK", f"HTTP {answer.status}"
    except urllib.error.HTTPError as error:
        return ("OK, wants a sign-in" if error.code == 401 else "FAILED"), f"HTTP {error.code}"
    except OSError as error:
        return "FAILED", str(error)


def probe_program(name, launch, env, seconds, kronn_image):
    # A name of its own: two passes never stop each other's containers.
    container = f"catalogue-probe-{name}-{uuid.uuid4().hex[:12]}"
    run = ["docker", "run", "--rm", "-i", "--init", "--name", container]
    # Every variable a container is handed gets a fake value, the ones the
    # catalogue's own `docker run` names included: none comes from this shell.
    handed = [word for flag, word in zip(launch, launch[1:]) if flag == "-e"]
    values = {key: fake_value(key) for key in [*env, *handed]}
    environment = [word for key in env for word in ("-e", key)]
    if launch[0] == "docker":
        rest = [word for word in launch[2:] if word not in ("--rm", "-i", "--init")]
        command = run + rest
    elif launch[0] in RUNTIMES:
        image = RUNTIMES[launch[0]]
        limits = ["--memory", "1500m", "-e", "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1"]
        command = run + limits + environment + ["--entrypoint", launch[0], image] + launch[1:]
    elif kronn_image:
        command = run + environment + ["--entrypoint", launch[0], kronn_image] + launch[1:]
    else:
        return "NOT PROBED", f"{launch[0]} comes with Kronn's image: pass --kronn-image"
    process = subprocess.Popen(
        command,
        env={**os.environ, **values},
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    lines, said = queue.Queue(), []

    def read_answers():
        for line in process.stdout:
            lines.put(line)
        lines.put(None)

    threading.Thread(target=read_answers, daemon=True).start()
    threading.Thread(target=lambda: said.extend(process.stderr), daemon=True).start()
    try:
        process.stdin.write(json.dumps(INITIALIZE) + "\n")
        process.stdin.flush()
    except OSError:
        pass
    result, deadline = "FAILED: no answer in time", time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            line = lines.get(timeout=1)
        except queue.Empty:
            continue
        if line is None:
            result = "FAILED: exited"
            break
        try:
            answer = json.loads(line)
        except ValueError:
            said.append(line)
            continue
        if isinstance(answer, dict) and answer.get("id") == 1:
            result = "OK" if "result" in answer else "FAILED: refused to initialize"
            break
    subprocess.run(["docker", "rm", "-f", container], capture_output=True, check=False)
    kept = [line.strip() for line in said if line.strip() and "npm notice" not in line]
    return result, "" if result == "OK" else " / ".join(kept)[-300:]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("--seconds", type=int, default=90, help="time given to each program")
    parser.add_argument("--kronn-image", help="image holding the CLIs Kronn bundles")
    parser.add_argument("ids", nargs="*", help="only these entries, such as mcp-azure")
    options = parser.parse_args()
    catalogue = [e for e in entries(REGISTRY.read_text()) if not options.ids or e[0] in options.ids]

    def probe(entry):
        name, launch, env = entry
        if isinstance(launch, tuple):
            return entry, probe_remote(*launch)
        return entry, probe_program(name, launch, env, options.seconds, options.kronn_image)

    failed = 0
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for (name, launch, _), (result, detail) in pool.map(probe, catalogue):
            failed += result.startswith("FAILED")
            shown = launch[1] if isinstance(launch, tuple) else " ".join(launch)
            print(f"{name} | {result} | {shown} | {detail}", flush=True)
    print(f"{len(catalogue)} entries, {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
