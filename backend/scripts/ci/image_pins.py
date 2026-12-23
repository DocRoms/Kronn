#!/usr/bin/env python3
"""The published images start from known content.

  image_pins.py                     check, offline (CI)
  image_pins.py refresh-images      move each image to its tag's current digest
  image_pins.py refresh-downloads   record the sha256 of the pinned downloads

Every external image of a Dockerfile (`FROM`, `COPY --from`, a `RUN --mount`'s
`from=`, the `# syntax` line) carries a tag and a digest. The tools fetched with
`image/fetch.sh` have one sha256 per architecture in `image/downloads.sha256`.
The build only reads these values; the two refresh commands write them, for a
reviewed diff.
"""

from __future__ import annotations

import hashlib
import json
import pathlib
import re
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[3]
DOCKERFILES = [ROOT / "backend/Dockerfile", ROOT / "frontend/Dockerfile"]
TABLE = ROOT / "backend/image/downloads.sha256"
PLATFORMS = {"linux/amd64", "linux/arm64"}
PINNED = re.compile(r"[^\s@]+:[^\s@:/]+@sha256:[0-9a-f]{64}")

# tool -> (version ARG, archive URL, upstream checksum file, name per arch)
DOWNLOADS = {
    "glab": (
        "GLAB_VERSION",
        "https://gitlab.com/gitlab-org/cli/-/releases/v{v}/downloads/glab_{v}_linux_{a}.deb",
        "https://gitlab.com/gitlab-org/cli/-/releases/v{v}/downloads/checksums.txt",
        {"amd64": "amd64", "arm64": "arm64"},
    ),
    "fastly": (
        "FASTLY_CLI_VERSION",
        "https://github.com/fastly/cli/releases/download/v{v}/fastly_v{v}_linux-{a}.tar.gz",
        "https://github.com/fastly/cli/releases/download/v{v}/fastly_v{v}_SHA256SUMS",
        {"amd64": "amd64", "arm64": "arm64"},
    ),
    "fastly-mcp": (
        "FASTLY_MCP_VERSION",
        "https://github.com/fastly/mcp/releases/download/v{v}/fastly-mcp_v{v}_linux-{a}.tar.gz",
        "https://github.com/fastly/mcp/releases/download/v{v}/fastly-mcp_v{v}_SHA256SUMS",
        {"amd64": "amd64", "arm64": "arm64"},
    ),
    "bun": (
        "BUN_VERSION",
        "https://github.com/oven-sh/bun/releases/download/bun-v{v}/bun-linux-{a}.zip",
        "https://github.com/oven-sh/bun/releases/download/bun-v{v}/SHASUMS256.txt",
        {"amd64": "x64", "arm64": "aarch64"},
    ),
    "rtk": (
        "RTK_VERSION",
        "https://github.com/rtk-ai/rtk/releases/download/v{v}/rtk-oss-{a}.tar.gz",
        "https://github.com/rtk-ai/rtk/releases/download/v{v}/checksums.txt",
        {"amd64": "x86_64-unknown-linux-musl", "arm64": "aarch64-unknown-linux-gnu"},
    ),
}


def instructions(text: str) -> list[str]:
    """The Dockerfile's instructions, comments dropped and continuations joined."""
    joined, current = [], ""
    for line in text.splitlines():
        if line.lstrip().startswith("#"):
            continue
        current += line.rstrip()
        if current.endswith("\\"):
            current = current[:-1] + " "
            continue
        if current.strip():
            joined.append(current.strip())
        current = ""
    if current.strip():
        joined.append(current.strip())
    return joined


def external_images(text: str) -> list[str]:
    """Every image the build pulls: references to its own stages are left out."""
    images, stages = [], set()
    syntax = re.match(r"#\s*syntax\s*=\s*(\S+)", text)
    if syntax:
        images.append(syntax.group(1))
    count = 0
    for instruction in instructions(text):
        word, _, rest = instruction.partition(" ")
        word = word.upper()
        used = []
        if word == "FROM":
            parts = [part for part in rest.split() if not part.startswith("--")]
            used.append(parts[0])
        elif word in ("COPY", "ADD"):
            used += re.findall(r"(?:^|\s)--from=(\S+)", rest)
        elif word == "RUN":
            for mount in re.findall(r"--mount=(\S+)", rest):
                used += re.findall(r"(?:^|,)from=([^,\s]+)", mount)
        for name in used:
            # A stage is named case-insensitively, or by its position.
            is_stage = name.lower() in stages or (name.isdigit() and int(name) < count)
            if not is_stage and name != "scratch":
                images.append(name)
        if word == "FROM":
            count += 1
            if len(parts) == 3 and parts[1].upper() == "AS":
                stages.add(parts[2].lower())
    return images


def unpinned(text: str) -> list[str]:
    return [image for image in external_images(text) if not PINNED.fullmatch(image)]


def table_rows(text: str) -> list[tuple[str, ...]]:
    return [
        tuple(line.split())
        for line in text.splitlines()
        if line.strip() and not line.startswith("#")
    ]


def expected_downloads(dockerfile: str) -> dict[tuple[str, str, str, str], str]:
    """(tool, version, arch, archive) -> URL, for the versions the image pins."""
    wanted = {}
    for tool, (arg, url, _, arches) in DOWNLOADS.items():
        version = re.search(rf"^ARG {arg}=(\S+)$", dockerfile, re.M)
        if not version:
            raise SystemExit(f"backend/Dockerfile declares no {arg}")
        for arch, name in arches.items():
            full = url.format(v=version.group(1), a=name)
            wanted[(tool, version.group(1), arch, full.rsplit("/", 1)[1])] = full
    return wanted


def check_downloads(dockerfile: str, table: str) -> list[str]:
    problems = []
    rows = table_rows(table)
    for row in rows:
        if len(row) != 5 or not re.fullmatch(r"[0-9a-f]{64}", row[-1]):
            problems.append(f"downloads.sha256: malformed line: {' '.join(row)}")
    recorded = [row[:4] for row in rows]
    wanted = expected_downloads(dockerfile)
    for key in wanted:
        if recorded.count(key) != 1:
            problems.append(f"downloads.sha256: {' '.join(key)} is recorded {recorded.count(key)} times")
    for key in recorded:
        if key not in wanted:
            problems.append(f"downloads.sha256: {' '.join(key)} is not what the image downloads")
    fetched = set(re.findall(r"fetch\.sh ([a-z-]+) ", dockerfile))
    for tool in sorted(set(DOWNLOADS) ^ fetched):
        problems.append(f"backend/Dockerfile: {tool} is not downloaded through image/fetch.sh")
    for instruction in instructions(dockerfile):
        if instruction.startswith("RUN") and re.search(r"curl[^|&]*\s-\w*O", instruction):
            problems.append("backend/Dockerfile: a download bypasses image/fetch.sh")
    return problems


def check() -> int:
    problems = []
    for path in DOCKERFILES:
        for image in unpinned(path.read_text()):
            problems.append(f"{path.relative_to(ROOT)}: {image} has no tag and digest")
    problems += check_downloads(DOCKERFILES[0].read_text(), TABLE.read_text())
    for problem in problems:
        print(f"::error::{problem}")
    if problems:
        print("Refresh with backend/scripts/ci/image_pins.py refresh-images | refresh-downloads.")
        return 1
    print("Image pins: every external image has a digest, every download a sha256.")
    return 0


def inspect(reference: str, template: str) -> object:
    out = subprocess.run(
        ["docker", "buildx", "imagetools", "inspect", reference, "--format", template],
        check=True, capture_output=True, text=True,
    )
    return json.loads(out.stdout)


def described_version(images: dict) -> str:
    """The version an official image states in its environment or its labels."""
    config = images.get("linux/amd64", {}).get("config", {})
    for entry in config.get("Env") or []:
        name, _, value = entry.partition("=")
        if name in ("RUST_VERSION", "NODE_VERSION", "NGINX_VERSION"):
            return f"{name}={value}"
    labels = config.get("Labels") or {}
    created = images.get("linux/amd64", {}).get("created", "?")
    return labels.get("org.opencontainers.image.version", f"built {created}")


def refresh_images() -> int:
    moved = {}
    for path in DOCKERFILES:
        text = path.read_text()
        for image in dict.fromkeys(external_images(text)):
            tag = image.split("@", 1)[0]
            if tag not in moved:
                manifest = inspect(tag, "{{json .Manifest}}")
                offered = {
                    f"{m['platform']['os']}/{m['platform']['architecture']}"
                    for m in manifest.get("manifests", [])
                }
                if not PLATFORMS <= offered:
                    raise SystemExit(f"{tag}: no {', '.join(sorted(PLATFORMS - offered))}")
                version = described_version(inspect(tag, "{{json .Image}}"))
                moved[tag] = f"{tag}@{manifest['digest']}"
                print(f"{tag}\n  {version}\n  {manifest['digest']}\n  linux/amd64, linux/arm64")
            text = re.sub(rf"{re.escape(image)}(?=\s|$)", moved[tag], text)
        path.write_text(text)
    return 0


def fetch(url: str) -> bytes:
    with urllib.request.urlopen(url, timeout=120) as reply:
        return reply.read()


def refresh_downloads() -> int:
    lines = [
        "# <tool> <version> <arch> <archive> <sha256>, read by image/fetch.sh.",
        "# Written by scripts/ci/image_pins.py refresh-downloads, never by a build.",
    ]
    for (tool, version, arch, archive), url in expected_downloads(DOCKERFILES[0].read_text()).items():
        digest = hashlib.sha256(fetch(url)).hexdigest()
        published = fetch(DOWNLOADS[tool][2].format(v=version)).decode()
        if not re.search(rf"^{digest}\s+\*?(?:\./)?{re.escape(archive)}$", published, re.M):
            raise SystemExit(f"{archive}: {digest} is not the checksum its release publishes")
        lines.append(f"{tool} {version} {arch} {archive} {digest}")
        print(lines[-1])
    TABLE.write_text("\n".join(lines) + "\n")
    return 0


if __name__ == "__main__":
    commands = {"check": check, "refresh-images": refresh_images, "refresh-downloads": refresh_downloads}
    name = sys.argv[1] if len(sys.argv) > 1 else "check"
    if name not in commands:
        raise SystemExit(__doc__)
    sys.exit(commands[name]())
