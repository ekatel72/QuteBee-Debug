# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from qutebee_debug import (
    AccessKind,
    CpuFlag,
    IoTargetFilter,
    QuteBee,
    StopReason,
    TraceFlags,
)

PC98_BIOS_ROM_SIZE = 96 * 1024
PC98_ITF_ROM_SIZE = 32 * 1024


def _make_d4_itf_rom() -> bytes:
    """Synthetic V30 ITF ROM:
    - 0x0016: write 0x42 to phys 0x000600 (watchpoint target)
    - 0x0026: INT 21h with AX=0x3D00, DS:DX -> "テスト.TXT\\0" (CP932) at F800:00A0
    - 0x0028: CALL 0x0090 (sets CX=0x1234 and RETs)
    - 0x002B: MOV AL, 0x55
    - 0x002D: IN AL, 0x33 (onboard I/O read)
    - 0x002F: NOP; JMP 0x002F
    - 0x00C0: V30 `test1 al, 0x03`, `add4s`
    """
    itf = bytearray([0x90] * PC98_ITF_ROM_SIZE)
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])

    main_code = bytes(
        [
            0xB8, 0x00, 0x00,  # 0x00: MOV AX, 0x0000
            0x8E, 0xD0,  # 0x03: MOV SS, AX
            0xBC, 0x00, 0x10,  # 0x05: MOV SP, 0x1000
            0x8E, 0xD8,  # 0x08: MOV DS, AX
            0xC7, 0x06, 0x84, 0x00, 0x80, 0x00,  # 0x0A: IVT 21h IP = 0x0080
            0xC7, 0x06, 0x86, 0x00, 0x00, 0xF8,  # 0x10: IVT 21h CS = 0xF800
            0xC6, 0x06, 0x00, 0x06, 0x42,  # 0x16: MOV BYTE PTR [0x0600], 0x42
            0xB8, 0x00, 0xF8,  # 0x1B: MOV AX, 0xF800
            0x8E, 0xD8,  # 0x1E: MOV DS, AX
            0xBA, 0xA0, 0x00,  # 0x20: MOV DX, 0x00A0
            0xB8, 0x00, 0x3D,  # 0x23: MOV AX, 0x3D00
            0xCD, 0x21,  # 0x26: INT 21h
            0xE8, 0x65, 0x00,  # 0x28: CALL 0x0090
            0xB0, 0x55,  # 0x2B: MOV AL, 0x55
            0xE4, 0x33,  # 0x2D: IN AL, 0x33
            0x90,  # 0x2F: NOP
            0xEB, 0xFD,  # 0x30: JMP 0x002F
        ]
    )
    itf[: len(main_code)] = main_code
    itf[0x0080] = 0xCF  # IRET
    itf[0x0090:0x0094] = bytes([0xB9, 0x34, 0x12, 0xC3])  # MOV CX, 0x1234; RET

    sjis_name = "テスト.TXT\x00".encode("cp932")
    itf[0x00A0 : 0x00A0 + len(sjis_name)] = sjis_name
    itf[0x00C0:0x00C6] = bytes([0x0F, 0x18, 0xC0, 0x03, 0x0F, 0x20])
    return bytes(itf)


def _create_d4_env(root: Path) -> Path:
    (root / "bios.rom").write_bytes(bytes([0x90] * PC98_BIOS_ROM_SIZE))
    (root / "itf.rom").write_bytes(_make_d4_itf_rom())
    cfg = root / "config.toml"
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


class TestD4DebugAnalysis(unittest.TestCase):
    def test_int21_3d_bp_shiftjis_step_over_disasm_patch_and_trace(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_py_d4_") as tmp:
            cfg = _create_d4_env(Path(tmp))

            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
            ) as emu:
                # Enable ring-buffer tracing
                emu.trace.configure(TraceFlags.EXEC | TraceFlags.INT | TraceFlags.IO, capacity=512)

                # Register memory write watchpoint, INT 21h AH=3Dh BP, and onboard I/O BP
                wp_id = emu.breakpoints.add_watchpoint(0x000600, access=AccessKind.WRITE)
                int_id = emu.breakpoints.add_soft_int(0x21, ah=0x3D)
                io_id = emu.breakpoints.add_io(
                    0x0033, access=AccessKind.READ, target=IoTargetFilter.ONBOARD
                )
                self.assertEqual(len(emu.breakpoints.list()), 3)

                # 1. Watchpoint hit on data write to 0x000600
                res = emu.run_until_break(max_frames=5)
                self.assertEqual(res.stop_reason, StopReason.OBSERVER_BREAK)
                self.assertEqual(res.break_id, wp_id)
                self.assertEqual(emu.mem.read_phys(0x000600, 1), b"\x42")

                # 2. Break on INT 21h AH=3Dh (DOS Open File)
                res = emu.run_cycles(50_000)
                self.assertEqual(res.stop_reason, StopReason.OBSERVER_BREAK)
                self.assertEqual(res.break_id, int_id)
                self.assertEqual(emu.regs.ah, 0x3D)

                # Read Shift-JIS (CP932) filename from DS:DX
                filename = emu.mem.read_cstr(emu.regs.ds, emu.regs.dx, encoding="cp932")
                self.assertEqual(filename, "テスト.TXT")

                # Step out of INT 21h handler (`IRET`) -> lands on CALL 0x0090 at F800:0028
                res = emu.step_instruction()
                self.assertEqual(res.stop_reason, StopReason.STEP_COMPLETE)
                self.assertEqual((emu.regs.cs, emu.regs.ip), (0xF800, 0x0028))

                # Disassemble around CS:IP and verify `call`
                lines = emu.disassemble(count=3)
                self.assertEqual(len(lines), 3)
                self.assertIn("call", lines[0].text.lower())

                # Step over CALL 0x0090 -> lands on F800:002B with CX == 0x1234
                res = emu.step_over()
                self.assertEqual(res.stop_reason, StopReason.STEP_COMPLETE)
                self.assertEqual((emu.regs.cs, emu.regs.ip), (0xF800, 0x002B))
                self.assertEqual(emu.regs.cx, 0x1234)

                # Patch registers, flags, and memory; search with Shift-JIS & wildcard mask
                emu.regs.ax = 0x1357
                emu.regs.set_flag(CpuFlag.ZF, True)
                self.assertEqual(emu.regs.ax, 0x1357)
                self.assertTrue(emu.regs.get_flag(CpuFlag.ZF))

                emu.mem.write_u16(0x0000, 0x0720, 0xBEEF)
                self.assertEqual(emu.mem.read_u16(0x0000, 0x0720), 0xBEEF)
                self.assertIn("EF BE", emu.mem.dump_hex(0x0000, 0x0720, 4))

                hits_sjis = emu.mem.search("テスト.TXT", start_phys=0xF8000, end_phys=0xF8200)
                self.assertEqual(hits_sjis, [0xF80A0])

                # Wildcard mask search: match 0x83, ??, 0x83, 0x58
                hits_masked = emu.mem.search(
                    b"\x83\x00\x83\x58",
                    start_phys=0xF8000,
                    end_phys=0xF8200,
                    mask=b"\xFF\x00\xFF\xFF",
                )
                self.assertEqual(hits_masked, [0xF80A0])

                # Continue -> hits I/O read BP on port 0x33
                res = emu.run_cycles(50_000)
                self.assertEqual(res.stop_reason, StopReason.OBSERVER_BREAK)
                self.assertEqual(res.break_id, io_id)

                # Verify execution BP resume behavior inside the NOP; JMP loop at F800:002F
                loop_bp = emu.breakpoints.add_exec(0xF800, 0x002F)
                res1 = emu.run_cycles(5_000)
                self.assertEqual(res1.stop_reason, StopReason.OBSERVER_BREAK)
                self.assertEqual(res1.break_id, loop_bp)
                self.assertEqual((emu.regs.cs, emu.regs.ip), (0xF800, 0x002F))

                # Continuing must advance past F800:002F and break on the NEXT loop iteration!
                res2 = emu.run_cycles(5_000)
                self.assertEqual(res2.stop_reason, StopReason.OBSERVER_BREAK)
                self.assertEqual(res2.break_id, loop_bp)
                self.assertGreaterEqual(res2.executed_instructions, 2)

                # Disassemble V30 0x0F extended instructions
                v30_lines = emu.disassemble(0xF800, 0x00C0, count=2)
                self.assertEqual(v30_lines[0].text, "test1 al, 0x03")
                self.assertEqual(v30_lines[1].text, "add4s")

                # Verify VRAM & trace drain
                self.assertEqual(len(emu.mem.read_tvram()), 0x4000)
                self.assertEqual(len(emu.mem.read_gram_plane(0, 0)), 0x8000)
                stats = emu.trace.stats()
                self.assertGreater(stats.exec_len, 0)
                self.assertGreaterEqual(stats.int_len, 1)
                self.assertGreaterEqual(stats.io_len, 1)
                ints = emu.trace.drain_int(32)
                self.assertTrue(any(e.int_num == 0x21 and e.ax == 0x3D00 for e in ints))


if __name__ == "__main__":
    unittest.main()
