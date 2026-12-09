#!/usr/bin/env python3
"""Standalone zero-dependency Komga v1-compatible local test comic source server.

Designed to test `aidoku --debug-source komga --base-url http://<host>:<port>`
end-to-end across LAN / Wi-Fi from physical Kindle Scribe or Paperwhite 6
without external internet or Cloudflare/WAF interference.

Serves real manga PNG pages from `assets/demo/` (or generates a valid fallback
high-contrast PNG when run standalone) and enforces optional `--api-key`.
"""

from __future__ import annotations

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import struct
import urllib.parse
import zlib


def _make_fallback_png(width: int = 320, height: int = 440, seed: int = 1) -> bytes:
    """Pure-stdlib 8-bit grayscale PNG generator with manga panel borders and tone."""
    margin = 20
    border = 4
    mid_y = height // 2
    rows = bytearray()
    for y in range(height):
        rows.append(0)  # PNG filter type 0 (None)
        for x in range(width):
            in_top = margin <= x < width - margin and margin <= y < mid_y - 6
            in_bot = margin <= x < width - margin and mid_y + 6 <= y < height - margin
            val = 248
            if in_top:
                edge = (
                    x < margin + border
                    or x >= width - margin - border
                    or y < margin + border
                    or y >= mid_y - 6 - border
                )
                val = 12 if edge else (32 if (x + y + seed * 13) % 23 < 3 else 180)
            elif in_bot:
                edge = (
                    x < margin + border
                    or x >= width - margin - border
                    or y < mid_y + 6 + border
                    or y >= height - margin - border
                )
                val = 12 if edge else (96 if ((x // 8) + (y // 8) + seed) % 2 == 0 else 224)
            rows.append(val)

    def _chunk(tag: bytes, payload: bytes) -> bytes:
        crc = zlib.crc32(tag + payload) & 0xFFFFFFFF
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0)
    idat = zlib.compress(bytes(rows), level=6)
    return (
        b"\x89PNG\r\n\x1a\n"
        + _chunk(b"IHDR", ihdr)
        + _chunk(b"IDAT", idat)
        + _chunk(b"IEND", b"")
    )


def _load_sample_pages(repo_root: Path) -> tuple[bytes, list[bytes]]:
    demo_dir = repo_root / "assets" / "demo"
    pages: list[bytes] = []
    if demo_dir.is_dir():
        for name in ("page-00.png", "page-01.png"):
            p = demo_dir / name
            if p.is_file():
                pages.append(p.read_bytes())
        if not pages:
            for candidate in sorted(demo_dir.rglob("*.png"))[:3]:
                if candidate.is_file():
                    pages.append(candidate.read_bytes())
    if not pages:
        pages = [_make_fallback_png(480, 640, 1), _make_fallback_png(480, 640, 2)]
    elif len(pages) == 1:
        pages.append(_make_fallback_png(480, 640, 2))
    cover = _make_fallback_png(160, 240, 7)
    return cover, pages


SERIES = [
    {
        "id": "lan-series-1",
        "title": "Kindle LAN Test Comic Vol. 1",
        "author": "KDK Local Source",
        "summary": "Self-hosted Komga v1 LAN test source for full Aidoku metadata & image fetch verification.",
        "genres": ["Adventure", "Sci-Fi"],
        "chapters": [
            {
                "id": "lan-ch-101",
                "title": "Chapter 1: LAN Handshake",
                "number": 1.0,
                "releaseDate": "2026-12-09",
            },
            {
                "id": "lan-ch-102",
                "title": "Chapter 2: Direct Scanout",
                "number": 2.0,
                "releaseDate": "2026-12-09",
            },
        ],
    },
    {
        "id": "lan-series-2",
        "title": "Paperwhite Ink Stories",
        "author": "KDK Local Source",
        "summary": "Second catalog entry for Komga fullTextSearch verification.",
        "genres": ["Slice of Life"],
        "chapters": [
            {
                "id": "lan-ch-201",
                "title": "Chapter 1: Quiet Page",
                "number": 1.0,
                "releaseDate": "2026-12-09",
            },
        ],
    },
]


def make_handler(cover_png: bytes, page_pngs: list[bytes], api_key: str | None):
    class KomgaTestHandler(BaseHTTPRequestHandler):
        def log_message(self, fmt: str, *args) -> None:  # noqa: D401
            print(f"[local-komga] {self.address_string()} - {fmt % args}", flush=True)

        def _send(self, code: int, content_type: str, body: bytes) -> None:
            self.send_response(code)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

        def _send_json(self, code: int, obj: object) -> None:
            self._send(code, "application/json", json.dumps(obj).encode("utf-8"))

        def _check_auth(self) -> bool:
            if not api_key:
                return True
            if self.headers.get("X-API-Key") != api_key:
                self._send_json(401, {"error": "invalid or missing X-API-Key"})
                return False
            return True

        def do_POST(self) -> None:  # noqa: N802
            if not self._check_auth():
                return
            path = urllib.parse.urlsplit(self.path).path
            length = int(self.headers.get("Content-Length", "0") or "0")
            raw = self.rfile.read(min(length, 1024 * 1024)) if length > 0 else b"{}"
            try:
                body = json.loads(raw.decode("utf-8")) if raw else {}
            except ValueError:
                body = {}

            if path == "/api/v1/series/list":
                q = str(body.get("fullTextSearch") or "").strip().lower()
                items = []
                for s in SERIES:
                    if q and q not in s["title"].lower() and q not in s["summary"].lower():
                        continue
                    items.append(
                        {
                            "id": s["id"],
                            "name": s["title"],
                            "booksCount": len(s["chapters"]),
                            "metadata": {
                                "title": s["title"],
                                "summary": s["summary"],
                                "status": "ONGOING",
                                "genres": s["genres"],
                                "tags": ["lan-test"],
                            },
                            "booksMetadata": {
                                "authors": [{"name": s["author"], "role": "writer"}]
                            },
                        }
                    )
                self._send_json(
                    200,
                    {
                        "content": items,
                        "last": True,
                        "totalPages": 1,
                        "totalElements": len(items),
                    },
                )
                return

            if path == "/api/v1/books/list":
                series_filter = None
                for cond in body.get("condition", {}).get("allOf", []):
                    if isinstance(cond, dict) and "seriesId" in cond:
                        series_filter = cond["seriesId"].get("value")
                items = []
                for s in SERIES:
                    if series_filter and s["id"] != series_filter:
                        continue
                    for ch in s["chapters"]:
                        items.append(
                            {
                                "id": ch["id"],
                                "name": ch["title"],
                                "createdDate": ch["releaseDate"],
                                "metadata": {
                                    "title": ch["title"],
                                    "numberSort": ch["number"],
                                    "releaseDate": ch["releaseDate"],
                                },
                                "media": {
                                    "mediaProfile": "DIVINA",
                                    "pagesCount": len(page_pngs),
                                },
                                "readProgress": {"completed": False},
                            }
                        )
                self._send_json(
                    200,
                    {
                        "content": items,
                        "last": True,
                        "totalPages": 1,
                        "totalElements": len(items),
                    },
                )
                return

            self._send_json(404, {"error": f"unknown POST {path}"})

        def do_GET(self) -> None:  # noqa: N802
            if not self._check_auth():
                return
            path = urllib.parse.urlsplit(self.path).path
            if path == "/health":
                self._send_json(200, {"ok": True, "pages": len(page_pngs)})
                return
            if path.startswith("/api/v1/series/") and path.endswith("/thumbnail"):
                self._send(200, "image/png", cover_png)
                return
            if path.startswith("/api/v1/books/") and path.endswith("/pages"):
                pages = [
                    {
                        "number": idx + 1,
                        "fileName": f"page-{idx + 1:02d}.png",
                        "mediaType": "image/png",
                    }
                    for idx in range(len(page_pngs))
                ]
                self._send_json(200, pages)
                return
            if path.startswith("/api/v1/books/") and "/pages/" in path:
                tail = path.rsplit("/", 1)[-1]
                idx = max(0, (int(tail) - 1) if tail.isdigit() else 0) % len(page_pngs)
                self._send(200, "image/png", page_pngs[idx])
                return
            self._send_json(404, {"error": f"unknown GET {path}"})

    return KomgaTestHandler


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bind", default="127.0.0.1", help="Bind address (e.g. 0.0.0.0 for LAN)")
    parser.add_argument("--port", type=int, default=18080, help="TCP port")
    parser.add_argument("--api-key", default="", help="Optional required X-API-Key header")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    cover_png, page_pngs = _load_sample_pages(repo_root)
    server = ThreadingHTTPServer(
        (args.bind, args.port),
        make_handler(cover_png, page_pngs, args.api_key or None),
    )
    print(
        f"[local-komga] listening on http://{args.bind}:{args.port} "
        f"(pages={len(page_pngs)}, api_key={'set' if args.api_key else 'none'})",
        flush=True,
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
