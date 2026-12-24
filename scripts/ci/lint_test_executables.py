#!/usr/bin/env python3
"""KT-2381: find in-process writes followed by chmod +x in Rust test code.

An executable still open for writing in a concurrent fork can fail with
ETXTBSY. Match the destination expression of a file write and a later
permission change in the same function. The scanner compares the source
expressions, not aliases or calls through another function.
"""
import re
import sys

from lint_windows_skips import ROOT, attribute_groups, mask, match_close, rust_files

FUNCTION = re.compile(r"\bfn\s+(\w+)[^;{]*\{")
CALL = re.compile(
    r"\b(fs\s*::\s*write|File\s*::\s*create|set_permissions|write_executable(?:_with_mode)?)\s*\("
)
MODE = re.compile(r"\b(?:from_mode|set_mode|mode)\s*\(\s*0o([0-7][0-7_]*)")
OPTIONS = re.compile(r"(?:File::options|OpenOptions::new)\s*\(\)[^;]*?\.open\s*\(")
FAKE_CLI = re.compile(r"\blet\s+(\w+)\s*=\s*fake_cli\s*\(")

# These tests exercise mode changes themselves and never execute these files.
# Scope the exception to the expression, not every fixture in the test.
MODE_TESTS = {
    ("checksums_test.rs", "source_tree_fingerprint_survives_hostile_paths_and_tracks_mode", 'dir.join("app.sh")'),
    ("fs_guard.rs", "copy_preserves_src_mode_and_stays_create_only", "src"),
    ("fs_guard.rs", "written_content_never_carries_setuid_setgid_or_sticky_bits", "target"),
    ("fs_guard.rs", "written_content_never_carries_setuid_setgid_or_sticky_bits", "template"),
    ("skill_migration.rs", "a_moved_script_keeps_its_executable_bit", "script"),
    ("worktree.rs", "a_submodule_without_file_modes_is_judged_as_git_reads_it", 'sub.join("lib.txt")'),
}


def test_ranges(path, text, masked):
    if "tests" in path.parts or re.search(r"(?:^|_)tests?(?:_|$)", path.stem):
        yield 0, len(text)
        return
    for attrs, start, end, _ in attribute_groups(text, masked):
        for _, inner, _ in attrs:
            if re.match(r"(?:\w+::)*test\b", inner) or re.match(r"cfg\s*\(.*\btest\b", inner, re.S):
                yield (0, len(text)) if start is None else (start, end)
                break


def destination(text, masked, start):
    """First argument. Keep string literals so distinct join paths stay distinct."""
    pos = start
    while pos < len(masked) and masked[pos] not in ",)":
        if masked[pos] in "([":
            pos = match_close(masked, pos, masked[pos], ")" if masked[pos] == "(" else "]")
        else:
            pos += 1
    return text[start:pos].strip().removeprefix("&").strip()


def findings(path, text):
    if not (MODE.search(text) or "fake_cli" in text or "write_executable" in text):
        return
    masked = mask(text)
    ranges = list(test_ranges(path, text, masked))
    for fn in FUNCTION.finditer(masked):
        if not any(start <= fn.start() < end for start, end in ranges):
            continue
        end = match_close(masked, fn.end() - 1, "{", "}")
        for options in OPTIONS.finditer(masked, fn.end(), end):
            if any(int(mode[1], 8) & 0o111 for mode in MODE.finditer(options[0])):
                yield text.count("\n", 0, options.start()) + 1
        executable = {m[1]: m.start() for m in FAKE_CLI.finditer(masked, fn.end(), end)}
        written = {}
        for call in CALL.finditer(masked, fn.end(), end):
            target = destination(text, masked, call.end())
            if (path.name, fn[1], target) in MODE_TESTS:
                continue
            if call[1].startswith("write_executable"):
                executable[target] = call.start()
                continue
            if call[1] != "set_permissions":
                if executable.get(target, end) < call.start():
                    yield text.count("\n", 0, call.start()) + 1
                else:
                    written[target] = call.start()
                continue
            if target not in written:
                continue
            close = match_close(masked, call.end() - 1, "(", ")")
            start = written[target]
            modes = MODE.finditer(masked, call.end(), close)
            if "from_mode" not in masked[call.end():close]:
                # A Permissions value built separately, then passed by name.
                modes = MODE.finditer(masked, start, close)
            if any(int(mode[1], 8) & 0o111 for mode in modes):
                yield text.count("\n", 0, start) + 1
                executable[target] = call.start()
                del written[target]


def main():
    errors = 0
    crates = ROOT / "backend" / "crates"
    for path in [*rust_files(), *sorted(crates.rglob("*.rs"))]:
        for line in findings(path.relative_to(ROOT), path.read_text(encoding="utf-8")):
            print(f"{path.relative_to(ROOT)}:{line}: use core::test_mode::write_executable for executable fixtures")
            errors += 1
    return int(errors > 0)


if __name__ == "__main__":
    sys.exit(main())
