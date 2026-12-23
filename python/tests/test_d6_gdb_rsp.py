# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import socket
import struct
import tempfile
import threading
import unittest
from pathlib import Path

from qutebee_debug import GdbRspServer, QuteBee


def _make_gdb_smoke_config(tmp_dir: Path) -> Path:
    """Minimal PC-9801 ROM that writes 0x1234 to [0x000600] and loops."""
    (tmp_dir / "bios.rom").write_bytes(bytes([0x90] * (96 * 1024)))
    itf = bytearray([0x90] * (32 * 1024))
    # Reset vector FFFF:0000 -> JMP FAR F800:0000
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])
    code = bytes(
        [
            0x31, 0xC0,                    # 0000: xor ax, ax
            0x8E, 0xD8,                    # 0002: mov ds, ax
            0xB8, 0x34, 0x12,              # 0004: mov ax, 0x1234
            0xA3, 0x00, 0x06,              # 0007: mov [0x0600], ax
            0x40,                          # 000A: inc ax
            0xEB, 0xFD,                    # 000B: jmp short 000A
        ]
    )
    itf[: len(code)] = code
    (tmp_dir / "itf.rom").write_bytes(bytes(itf))

    cfg = tmp_dir / "config.toml"
    cfg.write_text(
        """
[machine]
clock_mhz = 10.0

[machine.pc98]
bios_rom = "./bios.rom"
itf_rom = "./itf.rom"
cpu = "v30"
enable_sound86 = false
""",
        encoding="utf-8",
    )
    return cfg


def _send_rsp(sock: socket.socket, payload: str, *, no_ack: bool = False) -> str:
    raw = payload.encode("ascii")
    csum = sum(raw) & 0xFF
    sock.sendall(b"$" + raw + f"#{csum:02x}".encode("ascii"))

    buf = bytearray()
    while True:
        chunk = sock.recv(4096)
        if not chunk:
            raise EOFError("Unexpected EOF from GDB RSP server")
        buf.extend(chunk)
        start = buf.find(b"$")
        if start == -1:
            continue
        end = buf.find(b"#", start + 1)
        if end != -1 and len(buf) >= end + 3:
            body = bytes(buf[start + 1 : end])
            if not no_ack:
                sock.sendall(b"+")
            return body.decode("ascii", errors="replace")


class TestD6GdbRsp(unittest.TestCase):
    def test_gdb_rsp_registers_memory_watchpoint_and_monitor(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_d6_gdb_") as tmp:
            cfg = _make_gdb_smoke_config(Path(tmp))
            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            ) as emu:
                server = GdbRspServer(emu, host="127.0.0.1", port=0, verbose=False)
                host, port = server.bind()
                th = threading.Thread(target=server.serve_once, daemon=True)
                th.start()

                try:
                    with socket.create_connection((host, port), timeout=5.0) as cli:
                        cli.settimeout(5.0)

                        # Feature negotiation & NoAck mode
                        sup = _send_rsp(cli, "qSupported:multiprocess+")
                        self.assertIn("qXfer:features:read+", sup)
                        self.assertEqual(_send_rsp(cli, "QStartNoAckMode"), "OK")

                        # Target XML reports i8086
                        xml = _send_rsp(cli, "qXfer:features:read:target.xml:0,fff", no_ack=True)
                        self.assertIn("<architecture>i8086</architecture>", xml)

                        # Set write watchpoint at physical 0x000600 (2 bytes) & continue
                        self.assertEqual(_send_rsp(cli, "Z2,600,2", no_ack=True), "OK")
                        stop = _send_rsp(cli, "c", no_ack=True)
                        self.assertIn("watch:600", stop)

                        # Verify written memory via `m`
                        mem_hex = _send_rsp(cli, "m600,2", no_ack=True)
                        self.assertEqual(mem_hex, "3412")

                        # Verify AX == 0x1234 via `g`
                        regs_hex = _send_rsp(cli, "g", no_ack=True)
                        regs = struct.unpack("<16I", bytes.fromhex(regs_hex))
                        self.assertEqual(regs[0] & 0xFFFF, 0x1234)  # EAX/AX

                        # Write memory via `M` and read back
                        self.assertEqual(_send_rsp(cli, "M610,2:cdab", no_ack=True), "OK")
                        self.assertEqual(_send_rsp(cli, "m610,2", no_ack=True), "cdab")

                        # Custom `monitor regs`
                        mon_hex = _send_rsp(cli, "qRcmd," + b"regs".hex(), no_ack=True)
                        mon_text = bytes.fromhex(mon_hex).decode("utf-8")
                        self.assertIn("AX=1234", mon_text)

                        # Remove watchpoint and detach cleanly
                        self.assertEqual(_send_rsp(cli, "z2,600,2", no_ack=True), "OK")
                        self.assertEqual(_send_rsp(cli, "D", no_ack=True), "OK")
                finally:
                    server.stop()
                    th.join(timeout=5.0)
                    server.close()


    def test_monitor_bp_del_allows_readding_same_z_breakpoint(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_d6_gdb_del_") as tmp:
            cfg = _make_gdb_smoke_config(Path(tmp))
            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            ) as emu:
                server = GdbRspServer(emu, host="127.0.0.1", port=0, verbose=False)
                host, port = server.bind()
                th = threading.Thread(target=server.serve_once, daemon=True)
                th.start()

                try:
                    with socket.create_connection((host, port), timeout=5.0) as cli:
                        cli.settimeout(5.0)
                        _send_rsp(cli, "qSupported:multiprocess+")
                        self.assertEqual(_send_rsp(cli, "QStartNoAckMode"), "OK")

                        # Set write watchpoint via Z2, inspect its ID, then delete via `monitor bp del`
                        self.assertEqual(_send_rsp(cli, "Z2,600,2", no_ack=True), "OK")
                        list_hex = _send_rsp(cli, "qRcmd," + b"bp list".hex(), no_ack=True)
                        list_text = bytes.fromhex(list_hex).decode("utf-8")
                        bp_id = int(list_text.split()[0].lstrip("#"))

                        del_cmd = f"bp del {bp_id}".encode("ascii").hex()
                        del_hex = _send_rsp(cli, f"qRcmd,{del_cmd}", no_ack=True)
                        self.assertIn(f"Removed BP #{bp_id}", bytes.fromhex(del_hex).decode("utf-8"))

                        # Re-adding the exact same Z2 watchpoint must actually re-register and hit
                        self.assertEqual(_send_rsp(cli, "Z2,600,2", no_ack=True), "OK")
                        stop = _send_rsp(cli, "c", no_ack=True)
                        self.assertIn("watch:600", stop)

                        self.assertEqual(_send_rsp(cli, "D", no_ack=True), "OK")
                finally:
                    server.stop()
                    th.join(timeout=5.0)
                    server.close()


if __name__ == "__main__":
    unittest.main()