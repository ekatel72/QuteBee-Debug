# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import base64
import io
import json
import tempfile
import unittest
from pathlib import Path

from qutebee_debug.mcp_server import QuteBeeMcpServer


def _make_mcp_smoke_config(tmp_dir: Path) -> Path:
    (tmp_dir / "bios.rom").write_bytes(bytes([0x90] * (96 * 1024)))
    itf = bytearray([0x90] * (32 * 1024))
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])
    itf[0x0080] = 0xCF  # INT 21h IRET stub
    itf[0x0100:0x0109] = b"HELLO98!\x00"
    code = bytes(
        [
            0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xD0, 0xBC, 0x00, 0x20,
            0xC7, 0x06, 0x84, 0x00, 0x80, 0x00,                    # IVT INT 21h off
            0xC7, 0x06, 0x86, 0x00, 0x00, 0xF8,                    # IVT INT 21h seg
            0xB8, 0x00, 0xF8, 0x8E, 0xD8,                          # DS=F800
            0xB8, 0x00, 0x3D, 0xBA, 0x00, 0x01, 0xCD, 0x21,        # INT 21h AH=3Dh
            0x90, 0xEB, 0xFD,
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


class TestD6McpServer(unittest.TestCase):
    def test_mcp_stdio_session_bp_memory_and_screenshot(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_d6_mcp_") as tmp:
            cfg = _make_mcp_smoke_config(Path(tmp))
            server = QuteBeeMcpServer()

            def call(req_id: int, method: str, params: dict | None = None) -> dict:
                resp = server.handle_message(
                    {"jsonrpc": "2.0", "id": req_id, "method": method, "params": params or {}}
                )
                assert resp is not None
                return resp

            try:
                # 1. Initialize & tools/list
                init_resp = call(1, "initialize", {"protocolVersion": "2025-03-26"})
                self.assertEqual(init_resp["result"]["protocolVersion"], "2025-03-26")

                tools_resp = call(2, "tools/list")
                tool_names = {t["name"] for t in tools_resp["result"]["tools"]}
                self.assertIn("qutebee_start_session", tool_names)
                self.assertIn("qutebee_breakpoints", tool_names)
                self.assertIn("qutebee_capture_screenshot", tool_names)

                # 2. Start headless session
                start = call(
                    3,
                    "tools/call",
                    {
                        "name": "qutebee_start_session",
                        "arguments": {
                            "mode": "headless",
                            "config_path": str(cfg),
                            "deterministic_rtc": [1995, 1, 1, 0, 0, 0],
                        },
                    },
                )
                self.assertFalse(start["result"]["isError"])
                sid = json.loads(start["result"]["content"][0]["text"])["session_id"]

                # 3. Add INT 21h AH=3Dh BP & run until break
                bp = call(
                    4,
                    "tools/call",
                    {
                        "name": "qutebee_breakpoints",
                        "arguments": {
                            "session_id": sid,
                            "action": "add_soft_int",
                            "int_num": "0x21",
                            "ah": "0x3D",
                        },
                    },
                )
                self.assertFalse(bp["result"]["isError"])

                run = call(
                    5,
                    "tools/call",
                    {
                        "name": "qutebee_run_until_break",
                        "arguments": {"session_id": sid, "max_frames": 5},
                    },
                )
                run_data = json.loads(run["result"]["content"][0]["text"])
                self.assertEqual(run_data["stop_reason"], "OBSERVER_BREAK")

                # 4. Read DS:DX C-string
                mem = call(
                    6,
                    "tools/call",
                    {
                        "name": "qutebee_read_memory",
                        "arguments": {
                            "session_id": sid,
                            "seg": run_data["regs"]["ds"],
                            "off": run_data["regs"]["dx"],
                            "format": "cstr",
                        },
                    },
                )
                mem_data = json.loads(mem["result"]["content"][0]["text"])
                self.assertEqual(mem_data["text"], "HELLO98!")

                # 5. Capture inline PNG screenshot (stdlib zlib)
                shot = call(
                    7,
                    "tools/call",
                    {
                        "name": "qutebee_capture_screenshot",
                        "arguments": {"session_id": sid, "step_one_frame": True},
                    },
                )
                self.assertFalse(shot["result"]["isError"])
                img_block = shot["result"]["content"][1]
                self.assertEqual(img_block["type"], "image")
                self.assertEqual(img_block["mimeType"], "image/png")
                png_bytes = base64.b64decode(img_block["data"])
                self.assertTrue(png_bytes.startswith(b"\x89PNG\r\n\x1a\n"))

                # 6. Close session
                closed = call(
                    8,
                    "tools/call",
                    {"name": "qutebee_close_session", "arguments": {"session_id": sid}},
                )
                self.assertFalse(closed["result"]["isError"])
            finally:
                server.manager.close_all()

    def test_mcp_stdio_wire_loop(self) -> None:
        server = QuteBeeMcpServer()
        req = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}) + "\n"
        in_buf = io.BytesIO(req.encode("utf-8"))
        out_buf = io.BytesIO()
        server.serve_stdio(in_buf, out_buf)
        resp = json.loads(out_buf.getvalue().decode("utf-8").strip())
        self.assertEqual(resp, {"jsonrpc": "2.0", "id": 1, "result": {}})


if __name__ == "__main__":
    unittest.main()