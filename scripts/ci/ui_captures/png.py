"""Treat a fork's entire archive as untrusted. Never extract paths or run image tools."""

import io
import struct
import zipfile
import zlib

from plan import images

MAX_ARCHIVE = 24 * 1024 * 1024
MAX_IMAGE = 2 * 1024 * 1024
DIMENSIONS = {"desktop": (1440, 900), "mobile": (390, 844)}
SIGNATURE = b"\x89PNG\r\n\x1a\n"


def clean_png(data, device):
    # Chromium produces 8-bit RGB(A) non-interlaced screenshots. Preserve only
    # their required chunks and reject truncation, appended data and bad CRCs.
    if not data.startswith(SIGNATURE):
        raise ValueError("Expected PNG.")
    pos = len(SIGNATURE)
    header = None
    compressed = bytearray()
    while pos < len(data):
        size, kind = struct.unpack_from(">I4s", data, pos)
        end = pos + 12 + size
        if end > len(data):
            raise ValueError("Truncated PNG chunk.")
        chunk = data[pos + 8:end - 4]
        if zlib.crc32(kind + chunk) != int.from_bytes(data[end - 4:end], "big"):
            raise ValueError("Invalid PNG checksum.")
        if kind == b"IHDR" and pos == len(SIGNATURE):
            width, height, depth, color, compression, filtering, interlace = struct.unpack(">IIBBBBB", chunk)
            if ((width, height) != DIMENSIONS[device] or color not in (2, 6)
                    or (depth, compression, filtering, interlace) != (8, 0, 0, 0)):
                raise ValueError("Unexpected screenshot format or dimensions.")
            header = data[pos:end]
        elif not header:
            raise ValueError("Missing PNG header.")
        elif kind == b"IDAT":
            compressed.extend(chunk)
        elif kind == b"IEND" and not size and end == len(data):
            stride = width * (3 if color == 2 else 4) + 1
            decoder = zlib.decompressobj()
            pixels = decoder.decompress(compressed, stride * height + 1)
            if (not decoder.eof or decoder.unused_data or len(pixels) != stride * height
                    or any(f > 4 for f in pixels[::stride])):
                raise ValueError("Invalid PNG scanlines.")
            # Repack the bounded stream without optional metadata.
            body = b"IDAT" + zlib.compress(pixels, 3)
            return (SIGNATURE + header + struct.pack(">I", len(body) - 4)
                    + body + struct.pack(">I", zlib.crc32(body)) + data[pos:end])
        elif not kind[0] & 32:
            raise ValueError("Unexpected critical PNG chunk.")
        pos = end
    raise ValueError("Missing PNG end.")


def screenshots(raw, captures):
    if len(raw) > MAX_ARCHIVE:
        raise ValueError("Archive too large.")
    expected = dict(images(captures))
    result = {}
    total = 0
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        files = archive.infolist()
        if len(files) != len(expected):
            raise ValueError("Missing or extra captures.")
        for item in files:
            name = item.orig_filename
            total += item.file_size
            if (name not in expected or name in result or item.filename != name
                    or item.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                    or not 0 < item.file_size <= MAX_IMAGE or total > MAX_ARCHIVE
                    or (item.external_attr >> 16) & 0o170000 not in (0, 0o100000)):
                raise ValueError("Unexpected archive member.")
            result[name] = clean_png(archive.read(item), expected[name])
    return result
