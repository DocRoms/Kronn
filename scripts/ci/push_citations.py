"""KT-2590. Inspect affected single-line #symbol citations in the pushed Git objects.

This is a fast pre-push check, not the strict Rust gate. Never check out a ref,
run code from it, or read the index or working tree as evidence.
"""
from pathlib import Path
import re
import subprocess
import sys

from lint_private_identifiers import ZERO_SHA, _git, _push_base

DOCS = ("docs/*.md", "backend/docs/*.md", ":(exclude)docs/releases/**")
ANCHOR = re.compile(
    r"\[src:\s*file:\s*([^\s:\[\]]+):([0-9]{1,9})(?:-([0-9]{1,9}))?"
    r"#([a-zA-Z_$][a-zA-Z0-9_$.-]*)(?:@use)?\s*\]"
)


def affected(root, tip, base):
    """Index doc references once per tip. Open only targets affected by the push."""
    changed = None
    if base:
        diff = _git(root, "diff", "--no-renames", "--name-only", "-z", base, tip)
        diff.check_returncode()
        changed = set(diff.stdout.decode("utf-8", "replace").split("\0"))
    hits = _git(root, "grep", "-I", "-n", "-z", "-E", r"^[[:space:]]*```|\[src:",
                tip, "--", *DOCS)
    if hits.returncode == 1:  # no docs with markers
        return
    hits.check_returncode()
    fenced = set()
    for hit in hits.stdout.decode("utf-8", "replace").split("\n"):
        if not hit:
            continue
        name, line, text = hit.split("\0", 2)
        doc = name.split(":", 1)[1]
        if text.lstrip().startswith("```"):
            fenced.symmetric_difference_update([doc])
            continue
        if doc in fenced:
            continue
        for match in ANCHOR.finditer(text):
            path, start, end, symbol = match.groups()
            if changed is None or path in changed or doc in changed:
                yield doc, line, path, int(start), int(end or start), symbol


def check(root, tip, base):
    by_path = {}
    for doc, line, path, start, end, symbol in affected(root, tip, base):
        by_path.setdefault(path, []).append((doc, line, start, end, symbol))
    if not by_path:
        return False

    # A branch touching many docs can cite hundreds of files. Read one blob
    # at a time in one Git process, without invoking a shell or a text filter.
    failed = False
    with subprocess.Popen(["git", "-C", str(root), "cat-file", "--batch"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as git:
        for path, refs in by_path.items():
            git.stdin.write(f"{tip}:{path}\n".encode())
            git.stdin.flush()
            header = git.stdout.readline().split()
            if header[-1:] == [b"missing"]:
                lines = []
            else:
                size = int(header[-1])
                data = git.stdout.read(size)
                if git.stdout.read(1) != b"\n":
                    raise RuntimeError("Incomplete git cat-file reply")
                lines = data.decode("utf-8", "replace").splitlines() if header[1] == b"blob" else []
            for doc, line, start, end, symbol in refs:
                word = re.compile(r"(?<![\w$])" + re.escape(symbol) + r"(?![\w$])")
                if 1 <= start <= end <= len(lines) and any(word.search(row) for row in lines[start - 1:end]):
                    continue
                print(f"{tip[:10]} {doc}:{line}: stale citation, check {path}:{start}-{end}#{symbol}",
                      file=sys.stderr)
                failed = True
    if git.returncode:
        raise RuntimeError("Could not read the pushed tree")
    return failed


def main():
    root = Path(__file__).resolve().parents[2]
    failed = False
    for update in sys.stdin:
        fields = update.split()
        if len(fields) != 4 or fields[1] == ZERO_SHA:
            continue
        tip, remote = fields[1], fields[3]
        failed |= check(root, tip, _push_base(root, tip, remote))
    if failed:
        print("On the branch being pushed, run make docs-reanchor, review the ranges and commit the fixes.",
              file=sys.stderr)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
