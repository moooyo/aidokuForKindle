#!/usr/bin/env python3
"""Exercise Aidoku static D-Bus LIPC sessions and lighting against a local mock D-Bus socket."""

from __future__ import annotations

import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import unittest

REPO = Path(__file__).resolve().parents[2]
SOURCE = REPO / "src/native_query/worker.c"
DBUS_SOURCE = REPO / "third_party/kindle-dev-kit/c/dbus_lipc/kindle_dbus.c"


def _align(buf: bytearray, alignment: int) -> None:
    while len(buf) % alignment != 0:
        buf.append(0)


def _dbus_str(buf: bytearray, text: str) -> None:
    raw = text.encode("utf-8")
    _align(buf, 4)
    buf.extend(struct.pack("<I", len(raw)))
    buf.extend(raw)
    buf.append(0)


def _hdr_field(buf: bytearray, code: int, sig: str, value) -> None:
    _align(buf, 8)
    buf.append(code)
    buf.append(len(sig))
    buf.extend(sig.encode("ascii"))
    buf.append(0)
    if sig == "u":
        _align(buf, 4)
        buf.extend(struct.pack("<I", value))
    elif sig in ("s", "o"):
        _dbus_str(buf, value)
    elif sig == "g":
        raw = value.encode("ascii")
        buf.append(len(raw))
        buf.extend(raw)
        buf.append(0)
    else:
        raise ValueError(f"unsupported sig {sig}")


def encode_frame(mtype: int, serial: int, fields: list[tuple[int, str, object]], body: bytes = b"") -> bytes:
    arr = bytearray()
    for code, sig, val in fields:
        _hdr_field(arr, code, sig, val)
    hdr = bytearray(struct.pack("<BBBBIII", ord("l"), mtype, 0, 1, len(body), serial, len(arr)))
    hdr.extend(arr)
    _align(hdr, 8)
    hdr.extend(body)
    return bytes(hdr)


def read_exact(conn: socket.socket, n: int) -> bytes:
    buf = bytearray()
    while len(buf) < n:
        chunk = conn.recv(n - len(buf))
        if not chunk:
            raise EOFError("EOF")
        buf.extend(chunk)
    return bytes(buf)


def read_sasl_line(conn: socket.socket) -> bytes:
    buf = bytearray()
    while not buf.endswith(b"\r\n"):
        buf.extend(read_exact(conn, 1))
    return bytes(buf)


def read_dbus_call(conn: socket.socket) -> dict[str, object]:
    hdr = read_exact(conn, 16)
    endian, mtype, _flags, ver, body_len, serial, fields_len = struct.unpack("<BBBBIII", hdr)
    assert endian == ord("l") and ver == 1
    fields_padded = (fields_len + 7) & ~7
    payload = read_exact(conn, fields_padded + body_len)
    pos = 0
    meta: dict[str, object] = {"mtype": mtype, "serial": serial}
    while pos < fields_len:
        pos = (pos + 7) & ~7
        code = payload[pos]
        siglen = payload[pos + 1]
        vsig = chr(payload[pos + 2])
        pos += 2 + siglen + 1
        if vsig in ("s", "o"):
            pos = (pos + 3) & ~3
            slen = struct.unpack_from("<I", payload, pos)[0]
            pos += 4
            val = payload[pos : pos + slen].decode("utf-8")
            pos += slen + 1
            if code == 2:
                meta["interface"] = val
            elif code == 3:
                meta["member"] = val
            elif code == 6:
                meta["dest"] = val
        elif vsig == "g":
            slen = payload[pos]
            pos += 1
            meta["sig"] = payload[pos : pos + slen].decode("ascii")
            pos += slen + 1
        elif vsig == "u":
            pos = (pos + 3) & ~3
            pos += 4
    body = payload[fields_padded:]
    if meta.get("sig") == "i" and len(body) >= 4:
        meta["arg_i"] = struct.unpack_from("<i", body, 0)[0]
    return meta


@unittest.skipUnless(sys.platform.startswith("linux"), "Run on test-env")
class WorkerTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix="aidoku-native-query-")
        cls.root = Path(cls.temporary.name)
        cls.worker = cls.root / "worker"
        subprocess.run(
            ["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
             str(SOURCE), str(DBUS_SOURCE), "-o", str(cls.worker)],
            check=True,
        )

    @classmethod
    def tearDownClass(cls):
        cls.temporary.cleanup()

    _sock_seq = 0

    def run_worker(self, requests: bytes, mode: str = "", arguments=("--session",)):
        type(self)._sock_seq += 1
        sock_path = self.root / f"d{type(self)._sock_seq}.sock"
        if sock_path.exists():
            sock_path.unlink()
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(str(sock_path))
        srv.listen(1)
        srv.settimeout(2.0)
        stop_accept = threading.Event()
        events: list[str] = []
        errors: list[BaseException] = []

        def serve():
            try:
                try:
                    conn, _ = srv.accept()
                except (TimeoutError, OSError):
                    if stop_accept.is_set():
                        return
                    raise
                events.append("open")
                with conn:
                    assert read_exact(conn, 1) == b"\x00"
                    assert read_sasl_line(conn).startswith(b"AUTH EXTERNAL ")
                    conn.sendall(b"OK deadbeef\r\n")
                    assert read_sasl_line(conn) == b"BEGIN\r\n"
                    hello = read_dbus_call(conn)
                    hbody = bytearray()
                    _dbus_str(hbody, ":1.42")
                    conn.sendall(encode_frame(2, 10, [(5, "u", hello["serial"]), (8, "g", "s")], bytes(hbody)))
                    seq = 100
                    while True:
                        try:
                            call = read_dbus_call(conn)
                        except EOFError:
                            break
                        seq += 1
                        member = str(call["member"])
                        dest = str(call["dest"])
                        if member.startswith("set") and member.endswith("Int"):
                            prop = member[3:-3]
                            val = int(call["arg_i"])
                            events.append(f"set:{dest}:{prop}:{val}")
                            st = 7 if mode == prop else 0
                            conn.sendall(encode_frame(2, seq, [(5, "u", call["serial"]), (8, "g", "u")], struct.pack("<I", st)))
                        elif member.startswith("get") and member.endswith("Int"):
                            prop = member[3:-3]
                            events.append(f"get:{dest}:{prop}")
                            table = {"battLevel": 88, "isCharging": 0, "flIntensity": 7, "currentAmberLevel": 3}
                            conn.sendall(encode_frame(2, seq, [(5, "u", call["serial"]), (8, "g", "ui")], struct.pack("<Ii", 0, table[prop])))
                        elif member.startswith("get") and member.endswith("Str"):
                            prop = member[3:-3]
                            events.append(f"get:{dest}:{prop}")
                            if prop in ("state", "load") and mode == "error":
                                conn.sendall(encode_frame(2, seq, [(5, "u", call["serial"]), (8, "g", "us")], struct.pack("<I", 7) + b"\x00\x00\x00\x00\x00"))
                                continue
                            if prop == "state" and mode == "long":
                                text = "x" * 129
                            elif prop == "load":
                                text = "screensaver langpicker blankwindow usb"
                            else:
                                text = {"state": "active", "epdcMode": "normal", "accelerometer": "U", "cmState": "connected"}[prop]
                            body = bytearray(struct.pack("<I", 0))
                            _dbus_str(body, text)
                            conn.sendall(encode_frame(2, seq, [(5, "u", call["serial"]), (8, "g", "us")], bytes(body)))
                events.append("close")
            except BaseException as exc:  # noqa: BLE001
                errors.append(exc)
            finally:
                srv.close()

        thread = threading.Thread(target=serve, daemon=True)
        thread.start()
        environment = dict(os.environ, DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={sock_path}")
        result = subprocess.run([str(self.worker), *arguments], input=requests, capture_output=True, timeout=7, env=environment)
        stop_accept.set()
        if not events:
            # Unblock accept() when worker rejected CLI args before connecting.
            srv.close()
        thread.join(timeout=3)
        self.assertEqual(errors, [])
        if arguments not in [("--session",), ("--startup-session",)]:
            return result, [], events
        if result.stdout:
            self.assertEqual(result.stdout[:4], b"AQ2\n" if arguments == ("--startup-session",) else b"AQ1\n")
        frames = []
        remaining = result.stdout[4:]
        while remaining:
            self.assertGreaterEqual(len(remaining), 4)
            opcode, status = remaining[:2]
            size = int.from_bytes(remaining[2:4], "big")
            self.assertLessEqual(size, 128)
            self.assertGreaterEqual(len(remaining), size + 4)
            frames.append((opcode, status, remaining[4 : 4 + size]))
            remaining = remaining[4 + size :]
        return result, frames, events

    def test_multiple_reads_share_one_connection(self):
        result, frames, events = self.run_worker(bytes(range(1, 9)))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([frame[0] for frame in frames], list(range(1, 9)))
        self.assertTrue(all(frame[1] == 0 for frame in frames))
        self.assertEqual([frame[2] for frame in frames],
                         [b"active", b"normal", b"U", b"connected", b"88", b"0", b"7", b"3"])
        self.assertEqual(events.count("open"), 1)
        self.assertEqual(events.count("close"), 1)

    def test_native_error_does_not_fabricate_a_value_or_discard_later_properties(self):
        result, frames, _ = self.run_worker(b"\x01\x05", "error")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(frames, [(1, 1, b""), (5, 0, b"88")])

    def test_oversized_string_is_rejected(self):
        result, frames, _ = self.run_worker(b"\x01", "long")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(frames, [(1, 2, b"")])

    def test_unknown_opcode_and_arbitrary_arguments_are_rejected(self):
        for opcode in [0, 9, 255]:
            result, frames, events = self.run_worker(bytes([opcode]))
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(frames, [])
            self.assertEqual(events, ["open", "close"])
        result, frames, events = self.run_worker(b"", arguments=("--set",))
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(frames, [])
        self.assertEqual(events, [])

    def test_eof_and_request_limit_close_the_session(self):
        result, frames, events = self.run_worker(b"")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(frames, [])
        self.assertEqual(events, ["open", "close"])
        result, frames, events = self.run_worker(b"\x05" * 33)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(frames), 32)
        self.assertEqual(events.count("close"), 1)

    def test_extended_startup_command_advertises_the_optional_read(self):
        result, frames, events = self.run_worker(b"\x09\x01", arguments=("--startup-session",))
        self.assertEqual(result.returncode, 0)
        self.assertEqual(frames, [(9, 0, b"screensaver langpicker blankwindow usb\n"), (1, 0, b"active")])
        self.assertEqual(events.count("open"), 1)
        self.assertEqual(events.count("close"), 1)

    def test_optional_property_errors_keep_the_extended_session_well_framed(self):
        result, frames, _ = self.run_worker(b"\x09\x05", "error", arguments=("--startup-session",))
        self.assertEqual(result.returncode, 0)
        self.assertEqual(frames, [(9, 1, b""), (5, 0, b"88")])

    def test_lighting_assignments_share_one_connection_and_skip_unchanged_values(self):
        result, _, events = self.run_worker(b"", arguments=("--apply-lighting", "0", "24"))
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"APPLIED\n")
        self.assertEqual(events, ["open", "set:com.lab126.powerd:flIntensity:0", "set:com.lab126.powerd:currentAmberLevel:24", "close"])
        result, _, events = self.run_worker(b"", arguments=("--apply-lighting", "-", "7"))
        self.assertEqual(result.returncode, 0)
        self.assertEqual(events, ["open", "set:com.lab126.powerd:currentAmberLevel:7", "close"])

    def test_invalid_lighting_arguments_do_not_open_or_write_native_services(self):
        for value in ["", "-1", "25", "300", "1x", "+1", "1 2"]:
            result, _, events = self.run_worker(b"", arguments=("--apply-lighting", value, "4"))
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")
            self.assertEqual(events, [])

    def test_failed_lighting_never_acknowledges_partial_success(self):
        for mode, setters in [("flIntensity", 1), ("currentAmberLevel", 2)]:
            result, _, events = self.run_worker(b"", mode, arguments=("--apply-lighting", "4", "6"))
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")
            self.assertEqual(sum(event.startswith("set:") for event in events), setters)
            self.assertEqual(events[-1], "close")


if __name__ == "__main__":
    unittest.main()
