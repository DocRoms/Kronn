#!/usr/bin/env python3
"""Behavior smoke test for the frozen kronn-docs executable."""

from __future__ import annotations

import argparse
import json
import os
import platform
import socket
import subprocess
import tempfile
import time
import traceback
import urllib.request
import zipfile
from pathlib import Path


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def post_json(url: str, payload: dict[str, object]) -> dict[str, object]:
    request = urllib.request.Request(
        url,
        data=json.dumps(payload).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(request, timeout=15) as response:
        return json.load(response)


def smoke(executable: Path) -> None:
    port = free_port()
    env = os.environ.copy()
    env["KRONN_DOCS_PORT"] = str(port)
    if platform.system() == "Darwin":
        # `cargo run` sets this variable to Rust build directories. More
        # importantly, this simulates an installed Mac without Homebrew's
        # `/opt/homebrew/lib` fallback: the frozen exporter must use only the
        # libraries shipped inside its own `_internal` directory.
        env["DYLD_FALLBACK_LIBRARY_PATH"] = str(
            Path(tempfile.gettempdir()) / "kronn-no-external-dylibs"
        )
    child = subprocess.Popen(
        [str(executable.resolve())],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            try:
                with urllib.request.urlopen(
                    f"http://127.0.0.1:{port}/health", timeout=1
                ) as response:
                    assert json.load(response)["ok"] is True
                    break
            except Exception:
                if child.poll() is not None:
                    stdout, stderr = child.communicate()
                    raise AssertionError(
                        f"sidecar exited before ready\nstdout: {stdout}\nstderr: {stderr}"
                    )
                time.sleep(0.1)
        else:
            raise AssertionError("sidecar did not become healthy within 20 seconds")

        with tempfile.TemporaryDirectory() as tmp:
            output_dir = Path(tmp)
            docx = output_dir / "smoke.docx"
            pdf = output_dir / "smoke.pdf"
            styled_html = """
                <style>
                  :root { --bg: #0b1020; --text: #eef3ff; }
                  html, body { margin: 0; background: var(--bg); color: var(--text); }
                  .hero {
                    display: flex;
                    background: linear-gradient(135deg, #6d5dfc, #38bdf8);
                    border-radius: 18px;
                    padding: 22px;
                  }
                </style>
                <div class="hero"><h1>Kronn styled export</h1></div>
            """
            docx_response = post_json(
                f"http://127.0.0.1:{port}/docx",
                {"html": styled_html, "output_path": str(docx)},
            )
            pdf_response = post_json(
                f"http://127.0.0.1:{port}/pdf",
                {"html": styled_html, "output_path": str(pdf), "page_size": "A4"},
            )
            assert docx.is_file() and docx.stat().st_size > 0, docx_response
            assert pdf.is_file() and pdf.stat().st_size > 0, pdf_response
            # A PDF, not an error page written under its name.
            assert pdf.read_bytes().startswith(b"%PDF-"), pdf_response

            with zipfile.ZipFile(docx) as archive:
                document_xml = archive.read("word/document.xml").decode()
                page_images = [
                    name
                    for name in archive.namelist()
                    if name.startswith("word/media/")
                ]
            assert len(page_images) == 1
            assert "<w:drawing>" in document_xml
            assert 'w:top="0"' in document_xml
            assert 'w:right="0"' in document_xml
            assert 'w:bottom="0"' in document_xml
            assert 'w:left="0"' in document_xml

            # Each route imports its library lazily: every one must load and
            # write in the frozen build, not only the two above (KT-2584).
            xlsx = output_dir / "smoke.xlsx"
            xlsx_response = post_json(
                f"http://127.0.0.1:{port}/xlsx",
                {
                    "sheets": [
                        {"name": "Ventes", "rows": [["Ville", "Total"], ["Orléans", 12.5], ["Nîmes", 3]]}
                    ],
                    "output_path": str(xlsx),
                },
            )
            with zipfile.ZipFile(xlsx) as archive:
                sheet_xml = archive.read("xl/worksheets/sheet1.xml").decode()
                strings_xml = archive.read("xl/sharedStrings.xml").decode()
            assert '<dimension ref="A1:B3"/>' in sheet_xml, xlsx_response
            assert "<v>12.5</v>" in sheet_xml, xlsx_response
            assert "Orléans" in strings_xml and "Nîmes" in strings_xml, xlsx_response

            csv_file = output_dir / "smoke.csv"
            csv_response = post_json(
                f"http://127.0.0.1:{port}/csv",
                {
                    "rows": [["Ville", "Note"], ["Besançon", "élevée"], ["Saint-Étienne", "à revoir"]],
                    "output_path": str(csv_file),
                    "delimiter": ";",
                },
            )
            assert csv_file.read_bytes().decode("utf-8").splitlines() == [
                "Ville;Note",
                "Besançon;élevée",
                "Saint-Étienne;à revoir",
            ], csv_response

            pptx = output_dir / "smoke.pptx"
            pptx_response = post_json(
                f"http://127.0.0.1:{port}/pptx",
                {
                    "slides": [{"title": "Bilan", "bullets": ["Délais tenus", "Coûts maîtrisés"]}],
                    "output_path": str(pptx),
                },
            )
            with zipfile.ZipFile(pptx) as archive:
                slides = [
                    name
                    for name in archive.namelist()
                    if name.startswith("ppt/slides/slide") and name.endswith(".xml")
                ]
                slide_xml = archive.read("ppt/slides/slide1.xml").decode()
            assert slides == ["ppt/slides/slide1.xml"], pptx_response
            assert "Bilan" in slide_xml and "Délais tenus" in slide_xml, pptx_response
    finally:
        child.terminate()
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()

    print("kronn-docs frozen bundle smoke test passed (DOCX, PDF, XLSX, CSV, PPTX)")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    parser.add_argument(
        "--diagnostics",
        type=Path,
        help="Write a traceback here when the frozen exporter smoke test fails.",
    )
    args = parser.parse_args()

    if args.diagnostics:
        args.diagnostics.unlink(missing_ok=True)
    try:
        smoke(args.executable)
    except BaseException:
        diagnostics = traceback.format_exc()
        if args.diagnostics:
            args.diagnostics.parent.mkdir(parents=True, exist_ok=True)
            args.diagnostics.write_text(diagnostics, encoding="utf-8")
        raise


if __name__ == "__main__":
    main()
