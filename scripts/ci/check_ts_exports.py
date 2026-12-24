"""KT-2587. Cheap advisory only. The typegen-check build is authoritative."""
from __future__ import annotations

import os
from pathlib import Path
import re
import subprocess
import sys


EXPORT = re.compile(r"^\s*#\[ts\(\s*export\b")
ITEM = re.compile(r"^(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:struct|enum|type)\s+(\w+)")


def exports(source: bytes) -> dict[str, str]:
    """Compare whole rustfmt items, including outer docs, on both sides."""
    result = {}
    lines = source.decode("utf-8", errors="replace").splitlines()
    for pos, line in enumerate(lines):
        if not EXPORT.match(line):
            continue
        start = pos
        while start and lines[start - 1].lstrip().startswith(("///", "#[")):
            start -= 1
        for index in range(pos + 1, len(lines)):
            match = ITEM.match(lines[index])
            if match:
                indent, name = match.groups()
                end = index
                # A braced item closes at its own indentation. Tuple structs,
                # aliases and unit structs end with a semicolon.
                while end + 1 < len(lines):
                    current = lines[end].split("//", 1)[0].rstrip()
                    if (
                        current == indent + "}"
                        or (end == index and current.endswith("}"))
                        or current.endswith(";")
                    ):
                        break
                    end += 1
                result[name] = "\n".join(lines[start:end + 1])
                break
    return result


def git(*args: str) -> bytes:
    return subprocess.check_output(["git", *args])


def changed_exports(*revisions: str):
    # No rename detection: even moving an item out of a Rust file must
    # examine its old definition. NUL separation keeps paths unambiguous.
    records = iter(git("diff", "--raw", "--no-abbrev", "--no-renames", "-z",
                       *revisions, "--", "*.rs").split(b"\0"))
    for header in records:
        if not header:
            break
        path = Path(os.fsdecode(next(records)))
        before, after, old, new, _ = header[1:].decode().split()

        def read(mode: str, oid: str) -> bytes:
            if not mode.startswith("100"):
                return b""
            if oid.strip("0"):
                return git("cat-file", "blob", oid)
            # Unstaged worktree content has no object id.
            return path.read_bytes() if path.is_file() and not path.is_symlink() else b""

        left = exports(read(before, old))
        right = exports(read(after, new))
        for name in sorted(left.keys() | right.keys()):
            if left.get(name) != right.get(name):
                yield f"{path} ({name})"


if __name__ == "__main__":
    changed = set()
    for revisions in [(sys.argv[1], "HEAD"), ("--cached",), ()]:
        changed.update(changed_exports(*revisions))
    if changed:
        print("check-diff: #[ts(export)] changed. Run make typegen and check "
              "frontend/src/types/generated.ts.", file=sys.stderr)
        for item in sorted(changed):
            print(f"  {item}", file=sys.stderr)
