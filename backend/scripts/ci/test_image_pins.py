#!/usr/bin/env python3
"""The image pins on small samples: which image is external, what a download needs."""

from __future__ import annotations

import hashlib
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import image_pins  # noqa: E402

DIGEST = "sha256:" + "a" * 64


class ExternalImages(unittest.TestCase):
    def test_a_stage_of_the_build_is_not_an_external_image(self):
        sample = f"""# syntax=docker/dockerfile:1
FROM --platform=$BUILDPLATFORM rust:1-slim@{DIGEST} AS Builder
# FROM commented:1
FROM builder AS linter
FROM scratch
COPY --from=builder /a /a
COPY --from=0 /b /b
COPY --chown=1:1 --from=node:26-slim /c /c
RUN --mount=type=cache,target=/x \\
    --mount=type=bind,from=tools:2,target=/t \\
    # a comment inside
    true --from=ignored:1
"""
        self.assertEqual(
            image_pins.external_images(sample),
            ["docker/dockerfile:1", f"rust:1-slim@{DIGEST}", "node:26-slim", "tools:2"],
        )
        self.assertEqual(
            image_pins.unpinned(sample), ["docker/dockerfile:1", "node:26-slim", "tools:2"]
        )

    def test_a_digest_needs_its_tag_and_its_whole_length(self):
        for image, pinned in [
            (f"nginx:alpine@{DIGEST}", True),
            (f"ghcr.io/astral-sh/uv:0.14.0@{DIGEST}", True),
            (f"nginx@{DIGEST}", False),
            (f"localhost:5000/nginx@{DIGEST}", False),
            ("nginx:alpine@sha256:abc", False),
            ("nginx:alpine", False),
        ]:
            self.assertEqual(image_pins.unpinned(f"FROM {image}\n") == [], pinned, image)


class Downloads(unittest.TestCase):
    dockerfile = image_pins.DOCKERFILES[0].read_text()
    table = image_pins.TABLE.read_text()

    def test_the_repository_is_pinned(self):
        self.assertEqual(image_pins.check(), 0)

    def test_a_version_or_an_architecture_without_an_entry_is_named(self):
        bumped = re.sub(r"ARG BUN_VERSION=\S+", "ARG BUN_VERSION=99.0.0", self.dockerfile)
        problems = "\n".join(image_pins.check_downloads(bumped, self.table))
        self.assertIn("bun 99.0.0 amd64 bun-linux-x64.zip is recorded 0 times", problems)
        self.assertIn("is not what the image downloads", problems)

        no_arm = "\n".join(l for l in self.table.splitlines() if not l.startswith("rtk") or " arm64 " not in l)
        problems = image_pins.check_downloads(self.dockerfile, no_arm)
        self.assertEqual(len(problems), 1, problems)
        self.assertRegex(problems[0], r"rtk \S+ arm64 .* recorded 0 times")

    def test_a_download_outside_the_checked_script_is_refused(self):
        direct = self.dockerfile + '\nRUN curl -fsSLO "https://example.org/tool.tar.gz"\n'
        self.assertIn(
            "backend/Dockerfile: a download bypasses image/fetch.sh",
            image_pins.check_downloads(direct, self.table),
        )


class FetchScript(unittest.TestCase):
    def setUp(self):
        self.dir = pathlib.Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.dir)
        shutil.copy(image_pins.TABLE.parent / "fetch.sh", self.dir)
        self.source = self.dir / "release"
        self.source.mkdir()
        self.work = self.dir / "work"
        self.work.mkdir()
        (self.source / "tool.tgz").write_bytes(b"expected")
        good = hashlib.sha256(b"expected").hexdigest()
        (self.dir / "downloads.sha256").write_text(f"# table\ntool 1.0 amd64 tool.tgz {good}\n")

    def fetch(self, *args):
        return subprocess.run(
            ["sh", str(self.dir / "fetch.sh"), *args, (self.source / "tool.tgz").as_uri()],
            cwd=self.work, capture_output=True, text=True,
        )

    def test_the_expected_archive_is_kept(self):
        done = self.fetch("tool", "1.0", "amd64")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual((self.work / "tool.tgz").read_bytes(), b"expected")

    def test_another_content_or_no_entry_stops_the_build_and_leaves_nothing(self):
        for version, arch in [("2.0", "amd64"), ("1.0", "arm64")]:
            done = self.fetch("tool", version, arch)
            self.assertNotEqual(done.returncode, 0, (version, arch))
            self.assertIn("no single sha256", done.stderr)
        (self.source / "tool.tgz").write_bytes(b"replaced")
        done = self.fetch("tool", "1.0", "amd64")
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("is not the content", done.stderr)
        self.assertEqual(list(self.work.iterdir()), [])


class Ccusage(unittest.TestCase):
    def test_the_lockfile_covers_the_native_binary_of_both_architectures(self):
        import json

        folder = image_pins.TABLE.parent / "ccusage"
        wanted = json.loads((folder / "package.json").read_text())["dependencies"]["ccusage"]
        packages = json.loads((folder / "package-lock.json").read_text())["packages"]
        for name in ["ccusage", "@ccusage/ccusage-linux-x64", "@ccusage/ccusage-linux-arm64"]:
            locked = packages[f"node_modules/{name}"]
            self.assertEqual(locked["version"], wanted, name)
            self.assertTrue(locked["integrity"].startswith("sha512-"), name)
            self.assertTrue(locked["resolved"].startswith("https://registry.npmjs.org/"), name)


if __name__ == "__main__":
    unittest.main()
