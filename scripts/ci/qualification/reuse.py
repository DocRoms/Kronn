"""Conservative reuse of individual Rust results across UI-only commits."""
import hashlib
import json
import os
import platform
import re
import subprocess
import sys


def git(*args):
    return subprocess.check_output(["git", *args], text=True, errors="strict").rstrip("\n")


def clean():
    return not git("status", "--porcelain", "--untracked-files=normal")


def fingerprint(base, checks):
    """Hash the inputs, never persist the caller's environment."""
    parts = [platform.platform(), sys.version, base, repr(checks)]
    parts.extend(f"{k}={v}" for k, v in sorted(os.environ.items())
                 if k.startswith(("CARGO", "RUST", "KRONN_", "LLVM", "CC", "CXX", "SDKROOT"))
                 or k == "PATH")
    for args in (["rustc", "-vV"], ["cargo", "-V"], ["cargo", "nextest", "--version"],
                 ["cargo", "llvm-cov", "--version"], ["cargo", "clippy", "-V"],
                 ["cargo", "fmt", "--version"], ["node", "--version"]):
        try:
            result = subprocess.run(args, capture_output=True, timeout=15)
            parts.append(repr((result.returncode, result.stdout, result.stderr)))
        except FileNotFoundError:
            parts.append("missing")
        except (OSError, subprocess.TimeoutExpired):
            return None
    return hashlib.sha256("\n".join(parts).encode()).hexdigest()


def ui_only(sha, head):
    if not re.fullmatch("[0-9a-f]{40,64}", sha):
        return False
    if subprocess.run(["git", "merge-base", "--is-ancestor", sha, head]).returncode:
        return False
    # Count both sides of renames. Unknown extensions and shared inputs run.
    output = git("diff", "--no-renames", "--name-only", "-z", sha, head)
    paths = output.rstrip("\0").split("\0") if output else []
    if not paths:
        return True
    if any(not p.startswith("frontend/src/") or p.startswith("frontend/src/types/")
           or not p.endswith((".tsx", ".ts", ".css")) for p in paths):
        return False
    # Rust includes e.g. the route table and the English settings catalogue.
    # A match anywhere in the backend is enough to decline reuse.
    result = subprocess.run(
        ["git", "grep", "-qF", "-f", "-", head, "--", "backend"],
        input="".join(p + "\n" for p in paths), text=True)
    return result.returncode == 1


class Results:
    def __init__(self, path, head, signature):
        self.path, self.head, self.signature = path, head, signature
        self.entries = {}
        if signature and path.exists():
            try:
                data = json.loads(path.read_text())
                if data["environment"] == signature and isinstance(data["checks"], dict):
                    self.entries = data["checks"]
            except (ValueError, KeyError, TypeError):
                pass

    def reusable(self, checks):
        hits = {}
        verified = {}
        for check in checks:
            sha = self.entries.get(check.name)
            if not check.reusable or check.skip or not isinstance(sha, str):
                continue
            if sha not in verified:
                try:
                    verified[sha] = ui_only(sha, self.head)
                except (OSError, UnicodeError, subprocess.CalledProcessError):
                    verified[sha] = False
            if verified[sha]:
                hits[check.name] = sha
        # A report cannot be regenerated from a different test run. Refresh
        # this group together if any requested part lacks a green result.
        group = {"rust-tests", "memory", "coverage", "key-coverage"}
        required = {c.name for c in checks if c.name in group and not c.skip}
        if not required.issubset(hits) or len({hits[k] for k in required}) > 1:
            for name in group:
                hits.pop(name, None)
        return hits

    def begin(self, checks, hits):
        # Revoke the old green before launching a process. A kill, a failed
        # run or a checkout change can then never resurrect that result.
        if not self.signature:
            self.path.unlink(missing_ok=True)
            return
        for check in checks:
            if check.name not in hits:
                self.entries.pop(check.name, None)
        self.save()

    def record(self, checks, results):
        if not self.signature:
            return
        for check in checks:
            if check.reusable and results[check.name] != "REUSED":
                self.entries.pop(check.name, None)
                if results[check.name] == "PASS":
                    self.entries[check.name] = self.head
        self.save()

    def save(self):
        temporary = self.path.with_suffix(".tmp")
        temporary.write_text(json.dumps({"environment": self.signature, "checks": self.entries}))
        temporary.replace(self.path)
