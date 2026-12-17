# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import struct
import tempfile
import unittest
from pathlib import Path

from qutebee_debug import (
    MouseButton,
    PC98_MOUSE_PORT_A,
    QuteBee,
    click_at,
    detect_cursor_by_diff,
    find_mouse_xy_addresses,
    make_candidate_reader,
    make_diff_coord_reader,
    make_int33_coord_reader,
    move_mouse_to,
    trace_mouse_port_readers,
)

PC98_BIOS_ROM_SIZE = 96 * 1024
PC98_ITF_ROM_SIZE = 32 * 1024

# Fixed guest RAM layout used by the synthetic PC-98 bus mouse firmware:
#   0000:0800 (u16): mouse_x (clamped to 0..639)
#   0000:0802 (u16): mouse_y (clamped to 0..399)
#   0000:0804 (u16): noisy_frame_counter (increments every loop iteration — tests noise filtering!)
#   0000:0806 (u16): click_count (increments when left button active-low bit7 == 0)
#   0000:0808 (u16): prev_tvram_cell_offset (for erasing old text cursor)
#   0000:080A (u16): button_mask (bit0 = left, bit1 = right)
MOUSE_X_ADDR = 0x000800
MOUSE_Y_ADDR = 0x000802
NOISE_CNT_ADDR = 0x000804
CLICK_CNT_ADDR = 0x000806


def _build_synthetic_mouse_itf_rom(*, double_scale: bool = False) -> bytes:
    """Builds a 32 KiB PC-98 ITF ROM implementing:
    - Real uPD8255 bus mouse polling (ports 0x7FDF / 0x7FDD / 0x7FD9)
    - Clamped 16-bit (x, y) in RAM at 0000:0800 / 0000:0802 (optional 2x scale for gain test)
    - Noisy tick counter at 0000:0804
    - Left-click counter at 0000:0806
    - TVRAM text cursor rendering at A000:(row*80+col)*2 (reversing attribute + '*' glyph)
    - INT 33h AX=0003h handler returning (BX=buttons, CX=x, DX=y)
    """
    itf = bytearray([0x90] * PC98_ITF_ROM_SIZE)

    # Reset vector FFFF:0000 -> JMP FAR F800:0000
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])

    # --- INT 33h handler at F800:0200 ---
    #   CMP AX, 0x0003; JNE done
    #   PUSH DS; XOR BX, BX; MOV DS, BX
    #   MOV CX, [0x0800]; MOV DX, [0x0802]; MOV BX, [0x080A]
    #   POP DS
    # done: IRET
    int33 = bytes(
        [
            0x3D, 0x03, 0x00,        # cmp ax, 0x0003
            0x75, 0x12,              # jne +18 -> iret
            0x1E,                    # push ds
            0x31, 0xDB,              # xor bx, bx
            0x8E, 0xDB,              # mov ds, bx
            0x8B, 0x0E, 0x00, 0x08,  # mov cx, [0x0800]
            0x8B, 0x16, 0x02, 0x08,  # mov dx, [0x0802]
            0x8B, 0x1E, 0x0A, 0x08,  # mov bx, [0x080A]
            0x1F,                    # pop ds
            0xCF,                    # iret
        ]
    )
    itf[0x0200 : 0x0200 + len(int33)] = int33

    # --- Main firmware at F800:0000 ---
    code = bytearray()

    def emit(*bs: int) -> None:
        code.extend(bs)

    # Setup segments: DS=0, SS=0, SP=0x2000, ES=0xA000 (TVRAM)
    emit(0xFA)                                # cli
    emit(0x31, 0xC0)                          # xor ax, ax
    emit(0x8E, 0xD8)                          # mov ds, ax
    emit(0x8E, 0xD0)                          # mov ss, ax
    emit(0xBC, 0x00, 0x20)                    # mov sp, 0x2000
    emit(0xB8, 0x00, 0xA0, 0x8E, 0xC0)        # mov ax, 0xA000; mov es, ax

    # Enable text display via GDC master START command (port 0x62 = 0x0D)
    emit(0xB0, 0x0D, 0xE6, 0x62)

    # Clear first 2000 TVRAM cells (space + visible white attr 0xE1)
    emit(0x31, 0xFF, 0xB9, 0xD0, 0x07, 0xB8, 0x20, 0x00, 0xF3, 0xAB)  # rep stosw ' '
    emit(0xBF, 0x00, 0x20, 0xB9, 0xD0, 0x07, 0xB8, 0xE1, 0x00, 0xF3, 0xAB)  # rep stosw attr

    # Install INT 33h vector at 0000:(0x33*4 = 0x00CC) -> F800:0200
    emit(0xC7, 0x06, 0xCC, 0x00, 0x00, 0x02)  # mov word [0x00CC], 0x0200
    emit(0xC7, 0x06, 0xCE, 0x00, 0x00, 0xF8)  # mov word [0x00CE], 0xF800

    # Initialize mouse_x=160, mouse_y=120, noise=0, click=0, prev_cell=0, buttons=0
    emit(0xC7, 0x06, 0x00, 0x08, 0xA0, 0x00)  # [0x0800] = 160
    emit(0xC7, 0x06, 0x02, 0x08, 0x78, 0x00)  # [0x0802] = 120
    emit(0xC7, 0x06, 0x04, 0x08, 0x00, 0x00)  # [0x0804] = 0
    emit(0xC7, 0x06, 0x06, 0x08, 0x00, 0x00)  # [0x0806] = 0
    emit(0xC7, 0x06, 0x08, 0x08, 0x00, 0x00)  # [0x0808] = 0
    emit(0xC7, 0x06, 0x0A, 0x08, 0x00, 0x00)  # [0x080A] = 0

    # Initialize uPD8255 bus mouse mode (port 0x7FDF = 0x93)
    emit(0xBA, 0xDF, 0x7F, 0xB0, 0x93, 0xEE)

    # --- Main poll loop ---
    loop_off = len(code)

    # Delay ~6000 iterations so we poll a few times per frame instead of tight spinning
    emit(0xB9, 0x70, 0x17)                    # mov cx, 6000
    emit(0x90)                                # nop
    emit(0xE2, 0xFD)                          # loop -3

    # Increment noisy counter [0x0804]
    emit(0xFF, 0x06, 0x04, 0x08)              # inc word [0x0804]

    # Latch bus mouse: HC=0 (0x10 -> 0x7FDD), then HC=1 + X lo (0x90 -> 0x7FDD)
    emit(0xBA, 0xDD, 0x7F, 0xB0, 0x10, 0xEE)  # out 0x7FDD, 0x10 (HC=0, mask=1)
    emit(0xB0, 0x90, 0xEE)                    # out 0x7FDD, 0x90 (HC=1, X lo)
    emit(0xBA, 0xD9, 0x7F, 0xEC)              # in al, 0x7FD9
    emit(0x88, 0xC7)                          # mov bh, al (save buttons in BH hi nibble)
    emit(0x24, 0x0F, 0x88, 0xC3)              # and al, 0x0F; mov bl, al (BL = x_lo)

    # X hi: 0xB0 -> 0x7FDD
    emit(0xBA, 0xDD, 0x7F, 0xB0, 0xB0, 0xEE)
    emit(0xBA, 0xD9, 0x7F, 0xEC)              # in al, 0x7FD9
    emit(0xB1, 0x04, 0xD2, 0xE0, 0x08, 0xD8)  # shl al, 4; or al, bl -> AL = signed dx
    emit(0x98)                                # cbw -> AX = signed dx
    if double_scale:
        emit(0xD1, 0xE0)                      # shl ax, 1 (2x mickey ratio)
    emit(0x03, 0x06, 0x00, 0x08)              # add ax, [0x0800]
    # Clamp AX to [0, 639]
    emit(0x3D, 0x00, 0x00, 0x7D, 0x02, 0x31, 0xC0)  # cmp ax, 0; jge +2; xor ax, ax
    emit(0x3D, 0x7F, 0x02, 0x7E, 0x03, 0xB8, 0x7F, 0x02)  # cmp ax, 639; jle +3; mov ax, 639
    emit(0xA3, 0x00, 0x08)                    # mov [0x0800], ax

    # Y lo: 0xD0 -> 0x7FDD
    emit(0xBA, 0xDD, 0x7F, 0xB0, 0xD0, 0xEE)
    emit(0xBA, 0xD9, 0x7F, 0xEC)
    emit(0x24, 0x0F, 0x88, 0xC3)              # mov bl, al & 0x0F

    # Y hi: 0xF0 -> 0x7FDD
    emit(0xBA, 0xDD, 0x7F, 0xB0, 0xF0, 0xEE)
    emit(0xBA, 0xD9, 0x7F, 0xEC)
    emit(0xB1, 0x04, 0xD2, 0xE0, 0x08, 0xD8)  # shl al, 4; or al, bl -> AL = signed dy
    emit(0x98)                                # cbw -> AX = signed dy
    if double_scale:
        emit(0xD1, 0xE0)                      # shl ax, 1
    emit(0x03, 0x06, 0x02, 0x08)              # add ax, [0x0802]
    # Clamp AX to [0, 399]
    emit(0x3D, 0x00, 0x00, 0x7D, 0x02, 0x31, 0xC0)  # cmp ax, 0; jge +2; xor ax, ax
    emit(0x3D, 0x8F, 0x01, 0x7E, 0x03, 0xB8, 0x8F, 0x01)  # cmp ax, 399; jle +3; mov ax, 399
    emit(0xA3, 0x02, 0x08)                    # mov [0x0802], ax

    # Decode buttons from BH (active low: bit7=left, bit5=right) -> [0x080A] & click count [0x0806]
    emit(0x31, 0xC0)                          # xor ax, ax
    emit(0xF6, 0xC7, 0x80, 0x75, 0x07)        # test bh, 0x80; jnz +7
    emit(0x0C, 0x01)                          # or al, 1
    emit(0xFF, 0x06, 0x06, 0x08)              # inc word [0x0806]
    emit(0x90)                                # pad to 7 bytes
    emit(0xF6, 0xC7, 0x20, 0x75, 0x02)        # test bh, 0x20; jnz +2
    emit(0x0C, 0x02)                          # or al, 2
    emit(0xA3, 0x0A, 0x08)                    # mov [0x080A], ax

    # Erase previous TVRAM cursor cell at ES:[prev_cell]
    emit(0x8B, 0x3E, 0x08, 0x08)              # mov di, [0x0808]
    emit(0x26, 0xC7, 0x05, 0x20, 0x00)        # mov word es:[di], ' '
    emit(0x26, 0xC6, 0x85, 0x00, 0x20, 0xE1)  # mov byte es:[di+0x2000], 0xE1

    # Compute TVRAM cell offset = ((y >> 4) * 80 + (x >> 3)) * 2
    emit(0xA1, 0x02, 0x08)                    # mov ax, [0x0802] (y)
    emit(0xB1, 0x04, 0xD3, 0xE8)              # shr ax, 4 -> row (0..24)
    emit(0xBA, 0x50, 0x00, 0xF7, 0xE2)        # mov dx, 80; mul dx -> ax = row * 80
    emit(0x8B, 0x1E, 0x00, 0x08)              # mov bx, [0x0800] (x)
    emit(0xB1, 0x03, 0xD3, 0xEB)              # shr bx, 3 -> col (0..79)
    emit(0x01, 0xD8, 0xD1, 0xE0)              # add ax, bx; shl ax, 1 -> byte offset
    emit(0xA3, 0x08, 0x08, 0x89, 0xC7)        # mov [0x0808], ax; mov di, ax
    # Draw '*' with reversed attribute (0xE5)
    emit(0x26, 0xC7, 0x05, 0x2A, 0x00)        # mov word es:[di], '*'
    emit(0x26, 0xC6, 0x85, 0x00, 0x20, 0xE5)  # mov byte es:[di+0x2000], 0xE5

    # Also invoke INT 33h AX=0003h once per poll so INT 33h reader can be tested
    emit(0xB8, 0x03, 0x00, 0xCD, 0x33)        # mov ax, 0x0003; int 0x33

    # Jump back to loop_off (rel16)
    rel = (loop_off - (len(code) + 3)) & 0xFFFF
    emit(0xE9, rel & 0xFF, (rel >> 8) & 0xFF)

    itf[0x0000 : len(code)] = code
    return bytes(itf)


def _make_mouse_test_config(tmp_dir: Path, *, double_scale: bool = False) -> Path:
    (tmp_dir / "bios.rom").write_bytes(bytes([0x90] * PC98_BIOS_ROM_SIZE))
    (tmp_dir / "itf.rom").write_bytes(_build_synthetic_mouse_itf_rom(double_scale=double_scale))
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


class TestD6MouseHelper(unittest.TestCase):
    def test_differential_ram_scan_io_trace_diff_and_feedback_click(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_d6_mouse_") as tmp:
            cfg = _make_mouse_test_config(Path(tmp), double_scale=False)
            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            ) as emu:
                # Let synthetic firmware initialize RAM & TVRAM
                emu.step_frames(3, render=False)

                # 1. Differential RAM scan finds exact (0x0800, 0x0802) and ignores noisy counter at 0x0804
                cands = find_mouse_xy_addresses(
                    emu,
                    ram_start=0x000400,
                    ram_end=0x002000,
                    settle_frames=2,
                )
                self.assertGreaterEqual(len(cands), 1)
                top = cands[0]
                self.assertEqual((top.x_addr, top.y_addr), (MOUSE_X_ADDR, MOUSE_Y_ADDR))
                self.assertAlmostEqual(top.scale_x, 1.0, delta=0.15)
                self.assertAlmostEqual(top.scale_y, 1.0, delta=0.15)

                # 2. Port 0x7FD9 I/O Read BP reverse lookup locates `in al, dx`
                hits = trace_mouse_port_readers(emu, max_hits=2, max_frames_per_hit=5)
                self.assertGreaterEqual(len(hits), 1)
                self.assertEqual(hits[0].port, PC98_MOUSE_PORT_A)
                self.assertEqual(hits[0].cs, 0xF800)
                self.assertTrue(any("in" in line.text.lower() for line in hits[0].disasm))

                # 3. Feedback move & click using discovered RAM candidate
                ram_reader = make_candidate_reader(top)
                move_res = click_at(
                    emu,
                    320,
                    240,
                    read_pos=ram_reader,
                    button=MouseButton.LEFT,
                    tolerance=2.0,
                    settle_frames=2,
                    home_first=True,
                )
                self.assertTrue(move_res.converged)
                self.assertLessEqual(abs(move_res.final_pos[0] - 320), 2.0)
                self.assertLessEqual(abs(move_res.final_pos[1] - 240), 2.0)
                click_count = struct.unpack("<H", emu.mem.read_phys(CLICK_CNT_ADDR, 2))[0]
                self.assertGreater(click_count, 0)

                # 4. INT 33h AX=0003h reader matches RAM coordinates and drives move_mouse_to
                int33_reader = make_int33_coord_reader(max_frames=10)
                int33_pos = int33_reader(emu)
                self.assertEqual(int33_pos, ram_reader(emu))
                res_int33 = move_mouse_to(
                    emu, 120, 80, read_pos=int33_reader, tolerance=2.0, settle_frames=2
                )
                self.assertTrue(res_int33.converged)

                # 5. Micro-movement diff detection works in both TVRAM and framebuffer modes
                tvram_diff = detect_cursor_by_diff(
                    emu, probe_dx=16, probe_dy=0, settle_frames=2, mode="tvram", restore=True
                )
                self.assertIsNotNone(tvram_diff)
                assert tvram_diff is not None
                self.assertEqual(tvram_diff.source, "tvram")
                self.assertLessEqual(abs(tvram_diff.anchor[0] - 120), 16)
                self.assertLessEqual(abs(tvram_diff.anchor[1] - 80), 16)

                fb_diff = detect_cursor_by_diff(
                    emu, probe_dx=16, probe_dy=0, settle_frames=2, mode="framebuffer", restore=True
                )
                self.assertIsNotNone(fb_diff)
                assert fb_diff is not None
                self.assertEqual(fb_diff.source, "framebuffer")
                self.assertGreater(fb_diff.changed_pixels, 0)

                # 6. Diff-backed CoordReader converges to target cell without RAM addresses
                diff_reader = make_diff_coord_reader(
                    probe_dx=16, probe_dy=0, settle_frames=2, mode="tvram", use_anchor=True
                )
                res_diff = move_mouse_to(
                    emu, 240, 160, read_pos=diff_reader, tolerance=16.0, settle_frames=2
                )
                self.assertTrue(res_diff.converged)

    def test_adaptive_gain_converges_with_unknown_2x_mickey_ratio(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_d6_mouse2x_") as tmp:
            cfg = _make_mouse_test_config(Path(tmp), double_scale=True)
            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            ) as emu:
                emu.step_frames(3, render=False)
                cands = find_mouse_xy_addresses(
                    emu,
                    ram_start=0x000400,
                    ram_end=0x002000,
                    settle_frames=2,
                )
                self.assertGreaterEqual(len(cands), 1)
                top = cands[0]
                self.assertEqual((top.x_addr, top.y_addr), (MOUSE_X_ADDR, MOUSE_Y_ADDR))
                self.assertAlmostEqual(top.scale_x, 2.0, delta=0.25)

                res = move_mouse_to(
                    emu,
                    420,
                    260,
                    read_pos=make_candidate_reader(top),
                    tolerance=2.0,
                    settle_frames=2,
                )
                self.assertTrue(res.converged)
                self.assertLessEqual(abs(res.final_pos[0] - 420), 2.0)
                self.assertLessEqual(abs(res.final_pos[1] - 260), 2.0)


if __name__ == "__main__":
    unittest.main()