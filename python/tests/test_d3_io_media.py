# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import json
import struct
import tempfile
import unittest
import wave
import zlib
from pathlib import Path

from qutebee_debug import (
    AudioRecorder,
    CaptureFlags,
    Key,
    MouseButton,
    QuteBee,
    QuteBeeInvalidStateError,
    QuteBeeTimeoutError,
    ascii_to_pc98_sequence,
)

PC98_BIOS_ROM_SIZE = 96 * 1024
PC98_ITF_ROM_SIZE = 32 * 1024


def _make_synthetic_2hd_fdd(tag: bytes = b"D3PY") -> bytes:
    buf = bytearray([0xE5] * (77 * 2 * 8 * 1024))
    buf[0:4] = tag
    return bytes(buf)


def _make_prompt_itf_rom() -> bytes:
    """Synthetic ITF ROM writing 'A>' to TVRAM with Master GDC display enabled."""
    itf = bytearray([0x90] * PC98_ITF_ROM_SIZE)
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])
    code = bytes(
        [
            0xB8, 0x00, 0xA0,  # MOV AX, 0xA000
            0x8E, 0xC0,  # MOV ES, AX
            0x26, 0xC7, 0x06, 0x00, 0x00, ord("A"), 0x00,
            0x26, 0xC7, 0x06, 0x02, 0x00, ord(">"), 0x00,
            0x26, 0xC6, 0x06, 0x00, 0x20, 0xE1,
            0x26, 0xC6, 0x06, 0x02, 0x20, 0xE1,
            0xB0, 0x0D,  # Master GDC START
            0xE6, 0x62,  # OUT 0x62, AL
            0x90,
            0xEB, 0xFD,
        ]
    )
    itf[: len(code)] = code
    return bytes(itf)


def _create_prompt_env(root: Path) -> tuple[Path, Path, bytes]:
    bios_path = root / "bios.rom"
    itf_path = root / "itf.rom"
    fdd_path = root / "disk0.hdm"
    cfg_path = root / "config.toml"

    fdd_orig = _make_synthetic_2hd_fdd()
    bios_path.write_bytes(bytes([0x90] * PC98_BIOS_ROM_SIZE))
    itf_path.write_bytes(_make_prompt_itf_rom())
    fdd_path.write_bytes(fdd_orig)
    cfg_path.write_text(
        """
[machine]
clock_mhz = 10.0

[machine.pc98]
bios_rom = "./bios.rom"
itf_rom = "./itf.rom"
cpu = "v30"
enable_sound86 = true
""",
        encoding="utf-8",
    )
    return cfg_path, fdd_path, fdd_orig


class TestD3IoMediaAndArchive(unittest.TestCase):
    def test_pc98_jis_ascii_mapping(self) -> None:
        seq = ascii_to_pc98_sequence("DIR A:\\*._*\r\n")
        self.assertEqual(
            seq,
            [
                (Key.D, True),
                (Key.I, True),
                (Key.R, True),
                (Key.SPACE, False),
                (Key.A, True),
                (Key.COLON, False),
                (Key.YEN, False),
                (Key.COLON, True),  # JIS Shift+':' = '*'
                (Key.PERIOD, False),
                (Key.UNDERSCORE, True),  # PC-9801 Shift+0x33 = '_'
                (Key.COLON, True),
                (Key.RETURN, False),
            ],
        )

    def test_wait_for_text_typing_png_wav_fdd_and_archive(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_py_d3_") as tmp:
            root = Path(tmp)
            cfg_path, fdd_path, fdd_orig = _create_prompt_env(root)

            with QuteBee.headless(
                cfg_path,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
            ) as emu:
                # Wait for 'A>' written by synthetic ITF ROM
                text = emu.wait_for_text("A>", timeout_frames=10, render=False)
                self.assertIn("A>", text)

                # Timeout on absent string
                with self.assertRaises(QuteBeeTimeoutError):
                    emu.wait_for_text("NONEXISTENT_PROMPT", timeout_frames=3, render=False)

                # Keyboard, mouse, and dynamic FDD operations
                emu.insert_floppy(0, fdd_path, write_protected=False)
                emu.set_floppy_write_protected(0, True)
                emu.insert_floppy(1, _make_synthetic_2hd_fdd(b"MEM1"), write_protected=True)
                emu.eject_floppy(1)
                emu.push_mouse_move(8, -4)
                emu.push_mouse_button(MouseButton.LEFT, True)
                emu.push_mouse_button("right", False)
                emu.type_text("DIR\r", hold_frames=1, interval_frames=1, render=False)

                # Rendered frame + zero-copy BGRA view + PNG/PPM + AudioRecorder WAV
                wav_path = root / "capture.wav"
                with AudioRecorder(wav_path) as rec:
                    for _ in range(3):
                        emu.step_frame(render=True)
                        mv_audio, rate = emu.audio_view()
                        self.assertEqual(rate, 48_000)
                        self.assertGreater(len(mv_audio), 0)
                        self.assertEqual(len(mv_audio) % 2, 0)
                        rec.append(mv_audio)

                mv_fb, w, h, stride = emu.screen_bgra_view()
                self.assertEqual((w, h, stride), (640, 400, 640 * 4))
                self.assertEqual(len(mv_fb), 640 * 400 * 4)

                # Save & validate PNG (header + IHDR dimensions + zlib IDAT decompression)
                png_path = emu.save_screenshot(root / "frame.png")
                png_bytes = png_path.read_bytes()
                self.assertEqual(png_bytes[:8], b"\x89PNG\r\n\x1a\n")
                ihdr_w, ihdr_h = struct.unpack(">II", png_bytes[16:24])
                self.assertEqual((ihdr_w, ihdr_h), (640, 400))

                # Save PPM as well
                ppm_path = emu.save_screenshot(root / "frame.ppm")
                self.assertTrue(ppm_path.read_bytes().startswith(b"P6\n640 400\n255\n"))

                # Validate WAV
                with wave.open(str(wav_path), "rb") as wf:
                    self.assertEqual(wf.getnchannels(), 2)
                    self.assertEqual(wf.getsampwidth(), 2)
                    self.assertEqual(wf.getframerate(), 48_000)
                    self.assertGreater(wf.getnframes(), 2000)

                # Optional NumPy zero-copy check (runs if numpy is installed)
                try:
                    import numpy as np  # type: ignore[import-not-found]
                except ImportError:
                    np = None
                if np is not None:
                    img_rgba = emu.screen_numpy(fmt="rgba")
                    img_bgra = emu.screen_numpy(fmt="bgra", copy=False)
                    pcm = emu.audio_numpy(copy=False)
                    self.assertEqual(img_rgba.shape, (400, 640, 4))
                    self.assertEqual(img_bgra.shape, (400, 640, 4))
                    self.assertEqual(pcm.ndim, 2)
                    self.assertEqual(pcm.shape[1], 2)

                # FrameArchive ring buffer & disk export
                emu.archive.configure(4)
                self.assertEqual(emu.archive.capacity, 4)
                for _ in range(5):
                    emu.step_frame(
                        capture_flags=CaptureFlags.TEXT_UTF8 | CaptureFlags.SNAPSHOT
                    )
                self.assertEqual(len(emu.archive), 4)
                latest_meta = emu.archive.meta(-1)
                oldest_meta = emu.archive.meta(0)
                self.assertEqual(latest_meta.frame_number - oldest_meta.frame_number, 3)
                self.assertIn("A>", emu.archive.text(-1))

                export_dir = emu.archive.export_dir(root / "archive_dump")
                manifest = json.loads((export_dir / "manifest.json").read_text(encoding="utf-8"))
                self.assertEqual(len(manifest["frames"]), 4)
                first_png = (export_dir / manifest["frames"][0]["png"]).read_bytes()
                self.assertEqual(first_png[:8], b"\x89PNG\r\n\x1a\n")
                # Decompress Rust-written IDAT zlib payload to prove PNG spec compliance
                idat_pos = first_png.index(b"IDAT")
                idat_len = struct.unpack(">I", first_png[idat_pos - 4 : idat_pos])[0]
                raw_scanlines = zlib.decompress(
                    first_png[idat_pos + 4 : idat_pos + 4 + idat_len]
                )
                self.assertEqual(len(raw_scanlines), 400 * (1 + 640 * 3))

                # skip_render -> screen_rgba_bytes raises clear state error
                emu.archive.configure(0)
                emu.step_frame(render=False)
                with self.assertRaises(QuteBeeInvalidStateError):
                    emu.screen_rgba_bytes()

            self.assertEqual(fdd_path.read_bytes(), fdd_orig)


if __name__ == "__main__":
    unittest.main()