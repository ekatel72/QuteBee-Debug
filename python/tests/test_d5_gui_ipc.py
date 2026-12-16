# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
import os
import socket
import struct
import sys
import tempfile
import threading
import unittest
from pathlib import Path

from qutebee_debug import (
    BaseSession,
    ControlMode,
    CpuFlag,
    GuiSession,
    QuteBee,
    QuteBeeAbiMismatchError,
    QuteBeeInvalidArgError,
    QuteBeeTimeoutError,
    StopReason,
    TraceFlags,
)
from qutebee_debug._ffi import EXPECTED_SNAPSHOT_ABI_VERSION
from qutebee_debug._ipc import (
    IPC_HEADER_STRUCT,
    IPC_MAGIC,
    IPC_VERSION,
    OP_HELLO,
    OP_WAIT_FOR_PAUSE,
    IpcClient,
    decode_control_state,
    find_gui_executable,
    parse_ready_line,
)
from qutebee_debug._snapshot_ctypes import CCpuRegPatch, CSystemSnapshot

PC98_BIOS_ROM_SIZE = 96 * 1024
PC98_ITF_ROM_SIZE = 32 * 1024


def _make_d5_test_config(tmp_dir: Path) -> Path:
    (tmp_dir / "bios.rom").write_bytes(bytes([0x90] * PC98_BIOS_ROM_SIZE))
    itf = bytearray([0x90] * PC98_ITF_ROM_SIZE)

    # Reset vector -> F800:0000
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])

    # F800:0000:
    #   MOV AX, 0x1234
    #   CALL 0x0020
    #   NOP          (0x0006 -> loop BP target)
    #   JMP 0x0006
    code = bytes(
        [
            0xB8, 0x34, 0x12,  # 0x0000: MOV AX, 0x1234
            0xE8, 0x1A, 0x00,  # 0x0003: CALL 0x0020 (next_ip=0x0006, rel=+0x1A)
            0x90,              # 0x0006: NOP
            0xEB, 0xFD,        # 0x0007: JMP 0x0006
        ]
    )
    itf[0x0000 : len(code)] = code

    # F800:0020: MOV BX, 0x5678; RET
    sub = bytes([0xBB, 0x78, 0x56, 0xC3])
    itf[0x0020 : 0x0020 + len(sub)] = sub

    # F800:0040: "テスト\0" (CP932)
    sjis = "テスト".encode("cp932") + b"\x00"
    itf[0x0040 : 0x0040 + len(sjis)] = sjis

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


def _run_common_analysis_scenario(emu: BaseSession) -> dict[str, object]:
    """Identical script executed against both `HeadlessSession` and `GuiSession`."""
    emu.trace.configure(TraceFlags.EXEC, capacity=512)

    # 1. Step reset vector (JMP FAR F800:0000) and then MOV AX, 0x1234
    r0 = emu.step_instruction()
    assert r0.stop_reason == StopReason.STEP_COMPLETE
    assert (emu.regs.cs, emu.regs.ip) == (0xF800, 0x0000)

    r1 = emu.step_instruction()
    assert r1.stop_reason == StopReason.STEP_COMPLETE
    assert emu.regs.ax == 0x1234
    assert (emu.regs.cs, emu.regs.ip) == (0xF800, 0x0003)

    # 2. Disassemble CALL 0x0020 and step over it
    lines = emu.disassemble(count=2)
    assert len(lines) == 2
    assert "call" in lines[0].text.lower()

    r2 = emu.step_over()
    assert r2.stop_reason == StopReason.STEP_COMPLETE
    assert (emu.regs.cs, emu.regs.ip) == (0xF800, 0x0006)
    assert emu.regs.bx == 0x5678

    # 3. Mutate registers & memory, search Shift-JIS text
    emu.regs.cx = 0xCAFE
    emu.regs.set_flag(CpuFlag.ZF, True)
    assert emu.regs.cx == 0xCAFE
    assert emu.regs.get_flag(CpuFlag.ZF)

    emu.mem.write_u16(0x0000, 0x0700, 0xBEEF)
    assert emu.mem.read_u16(0x0000, 0x0700) == 0xBEEF
    assert emu.mem.read_cstr(0xF800, 0x0040) == "テスト"
    hits = emu.mem.search("テスト", start_phys=0xF8000, end_phys=0xF8100)
    assert hits == [0xF8040]

    # 4. Execution BP inside loop & run_cycles hit
    bp_id = emu.breakpoints.add_exec(0xF800, 0x0006)
    r3 = emu.run_cycles(500)
    assert r3.stop_reason == StopReason.OBSERVER_BREAK
    assert r3.break_id == bp_id

    # 5. Frame step + RGBA screenshot buffer + trace stats
    emu.breakpoints.remove(bp_id)
    meta = emu.step_frame(render=True)
    rgba, w, h = emu.screen_rgba_bytes()
    assert w > 0 and h > 0 and len(rgba) == w * h * 4

    stats = emu.trace.stats()
    assert stats.exec_len > 0

    return {
        "ax": emu.regs.ax,
        "bx": emu.regs.bx,
        "cx": emu.regs.cx,
        "frame_number": meta.frame_number,
        "hits": hits,
    }


def _gui_available() -> bool:
    if os.environ.get("QUTEBEE_SKIP_GUI_TESTS") == "1":
        return False
    try:
        find_gui_executable()
    except Exception:
        return False
    if sys.platform.startswith("linux"):
        return bool(os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"))
    return True


class TestD5GuiIpc(unittest.TestCase):
    def test_parse_ready_line_and_control_state_decode(self) -> None:
        self.assertEqual(
            parse_ready_line("QUTEBEE_IPC_READY endpoint=tcp://127.0.0.1:49801 token=deadbeef\n"),
            ("tcp://127.0.0.1:49801", "deadbeef"),
        )
        self.assertEqual(
            parse_ready_line("QUTEBEE_IPC_READY endpoint=unix:///tmp/qb.sock token=\n"),
            ("unix:///tmp/qb.sock", ""),
        )
        self.assertIsNone(parse_ready_line("some unrelated log line"))

        raw = struct.pack("<BBHHHIIQQ", 1, 1, 0xF800, 0x0006, 0, 3, 9, 42, 99999)
        st = decode_control_state(raw)
        self.assertEqual(st.mode, ControlMode.PAUSED)
        self.assertTrue(st.client_connected)
        self.assertEqual((st.cs, st.ip), (0xF800, 0x0006))
        self.assertEqual(st.last_stop_reason, StopReason.OBSERVER_BREAK)
        self.assertEqual(st.last_break_id, 9)
        self.assertEqual(st.frame_number, 42)
        self.assertEqual(st.total_cycles, 99999)

    def test_ipc_client_auth_abi_and_wait_timeout_with_mock_server(self) -> None:
        srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        srv.bind(("127.0.0.1", 0))
        srv.listen(4)
        port = srv.getsockname()[1]

        def _serve_once(expected_token: str, bad_snap_size: bool = False) -> None:
            conn, _ = srv.accept()
            with conn:
                hdr = conn.recv(IPC_HEADER_STRUCT.size)
                _magic, _ver, op, _st, plen = IPC_HEADER_STRUCT.unpack(hdr)
                body = conn.recv(plen) if plen else b""
                if op == OP_HELLO:
                    if body.decode("utf-8") != expected_token:
                        err = b"Invalid token"
                        conn.sendall(IPC_HEADER_STRUCT.pack(IPC_MAGIC, IPC_VERSION, op, -1, len(err)))
                        conn.sendall(err)
                        return
                    snap_sz = 1 if bad_snap_size else ctypes.sizeof(CSystemSnapshot)
                    resp = struct.pack(
                        "<HHIII",
                        IPC_VERSION,
                        0,
                        EXPECTED_SNAPSHOT_ABI_VERSION,
                        snap_sz,
                        ctypes.sizeof(CCpuRegPatch),
                    )
                    conn.sendall(IPC_HEADER_STRUCT.pack(IPC_MAGIC, IPC_VERSION, op, 0, len(resp)))
                    conn.sendall(resp)
                # Handle optional second request (OP_WAIT_FOR_PAUSE -> timed out)
                hdr2 = conn.recv(IPC_HEADER_STRUCT.size)
                if len(hdr2) == IPC_HEADER_STRUCT.size:
                    _m, _v, op2, _s, plen2 = IPC_HEADER_STRUCT.unpack(hdr2)
                    if plen2:
                        conn.recv(plen2)
                    if op2 == OP_WAIT_FOR_PAUSE:
                        st_bytes = struct.pack("<BBHHHIIQQ", 0, 1, 0, 0, 0, 0, 0, 1, 100)
                        payload = b"\x00" + st_bytes  # reached = 0 (timeout)
                        conn.sendall(
                            IPC_HEADER_STRUCT.pack(IPC_MAGIC, IPC_VERSION, op2, 0, len(payload))
                        )
                        conn.sendall(payload)

        try:
            # 1. Wrong token rejected
            t1 = threading.Thread(target=_serve_once, args=("secret", False), daemon=True)
            t1.start()
            with self.assertRaises(QuteBeeInvalidArgError):
                IpcClient.connect(f"tcp://127.0.0.1:{port}", token="wrong")
            t1.join(timeout=2.0)

            # 2. Snapshot size mismatch rejected
            t2 = threading.Thread(target=_serve_once, args=("secret", True), daemon=True)
            t2.start()
            with self.assertRaises(QuteBeeAbiMismatchError):
                IpcClient.connect(f"tcp://127.0.0.1:{port}", token="secret")
            t2.join(timeout=2.0)

            # 3. wait_for_pause timeout mapped to QuteBeeTimeoutError
            t3 = threading.Thread(target=_serve_once, args=("secret", False), daemon=True)
            t3.start()
            client = IpcClient.connect(f"tcp://127.0.0.1:{port}", token="secret")
            gui = GuiSession(client, owns_process=False)
            try:
                with self.assertRaises(QuteBeeTimeoutError):
                    gui.wait_for_pause(timeout=0.05)
            finally:
                gui.close()
            t3.join(timeout=2.0)
        finally:
            srv.close()

    @unittest.skipUnless(_gui_available(), "qutebee-debug GUI binary or display not available")
    def test_gui_launch_attach_and_headless_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_d5_gui_") as tmp:
            cfg = _make_d5_test_config(Path(tmp))

            # 1. Run common scenario on HeadlessSession
            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            ) as headless:
                headless_out = _run_common_analysis_scenario(headless)

            # 2. Run identical scenario on GuiSession (1-line factory swap!)
            gui = QuteBee.launch_gui(
                cfg,
                paused=True,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            )
            try:
                gui.set_preview_throttle(every_n_frames=2)
                gui_out = _run_common_analysis_scenario(gui)
                self.assertEqual(gui_out, headless_out)

                # 3. Handoff test: resume FreeRun -> detach -> attach_gui -> BP auto-pause -> wait_for_pause
                endpoint = gui.endpoint
                token = gui.token
                gui.resume()
                gui.close(shutdown_gui=False)

                attached = QuteBee.attach_gui(endpoint, token=token)
                try:
                    bp_id = attached.breakpoints.add_exec(0xF800, 0x0006)
                    paused_state = attached.wait_for_pause(timeout=5.0)
                    self.assertEqual(paused_state.mode, ControlMode.PAUSED)
                    self.assertEqual(paused_state.last_stop_reason, StopReason.OBSERVER_BREAK)
                    self.assertEqual(paused_state.last_break_id, bp_id)
                    self.assertEqual((attached.regs.cs, attached.regs.ip), (0xF800, 0x0006))

                    attached.breakpoints.remove(bp_id)
                    resumed = attached.resume()
                    self.assertEqual(resumed.mode, ControlMode.FREE_RUN)
                finally:
                    attached.close(shutdown_gui=True)
            finally:
                if not gui.is_closed:
                    gui.close(shutdown_gui=True)


if __name__ == "__main__":
    unittest.main()