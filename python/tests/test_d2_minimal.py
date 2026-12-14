# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import struct
import tempfile
import unittest
from pathlib import Path

from qutebee_debug import (
    EXPECTED_FFI_ABI_VERSION,
    EXPECTED_SNAPSHOT_ABI_VERSION,
    CaptureFlags,
    QuteBee,
    QuteBeeConfigError,
    QuteBeeInvalidArgError,
    QuteBeeInvalidStateError,
    QuteBeeIoError,
    ResetKind,
    StopReason,
    load_ffi_binding,
)

PC98_BIOS_ROM_SIZE = 96 * 1024
PC98_ITF_ROM_SIZE = 32 * 1024


def _make_synthetic_2hd_fdd() -> bytes:
    buf = bytearray([0xE5] * (77 * 2 * 8 * 1024))
    buf[0:4] = b"QB98"
    return bytes(buf)


def _make_synthetic_5mb_hdi() -> bytes:
    body = 33 * 4 * 153 * 256
    buf = bytearray(4096 + body)
    struct.pack_into("<I", buf, 8, 4096)
    struct.pack_into("<I", buf, 12, body)
    struct.pack_into("<I", buf, 16, 256)
    struct.pack_into("<I", buf, 20, 33)
    struct.pack_into("<I", buf, 24, 4)
    struct.pack_into("<I", buf, 28, 153)
    buf[4096] = 0xEB
    return bytes(buf)


def _create_synthetic_env(root: Path) -> tuple[Path, Path, Path, bytes, bytes]:
    bios_path = root / "bios.rom"
    itf_path = root / "itf.rom"
    fdd_path = root / "disk0.hdm"
    hdd_path = root / "disk0.hdi"
    cfg_path = root / "config.toml"

    # Synthetic BIOS + ITF: FFFF:0000 -> JMP FAR F800:0000 -> NOP; JMP -3
    bios = bytes([0x90] * PC98_BIOS_ROM_SIZE)
    itf = bytearray([0x90] * PC98_ITF_ROM_SIZE)
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])
    itf[0:3] = bytes([0x90, 0xEB, 0xFD])

    fdd_orig = _make_synthetic_2hd_fdd()
    hdd_orig = _make_synthetic_5mb_hdi()

    bios_path.write_bytes(bios)
    itf_path.write_bytes(bytes(itf))
    fdd_path.write_bytes(fdd_orig)
    hdd_path.write_bytes(hdd_orig)

    cfg_path.write_text(
        """
[machine]
clock_mhz = 10.0

[machine.pc98]
bios_rom = "./bios.rom"
itf_rom = "./itf.rom"
fd0 = "./disk0.hdm"
hd0 = "./disk0.hdi"
cpu = "v30"
enable_sound86 = true

[ui]
language = "eng"
""",
        encoding="utf-8",
    )
    return cfg_path, fdd_path, hdd_path, fdd_orig, hdd_orig


class TestD2MinimalBindings(unittest.TestCase):
    def test_abi_versions_and_snapshot_size(self) -> None:
        ffi = load_ffi_binding()
        self.assertEqual(ffi.abi_version(), EXPECTED_FFI_ABI_VERSION)
        self.assertEqual(ffi.snapshot_abi_version(), EXPECTED_SNAPSHOT_ABI_VERSION)
        self.assertGreater(ffi.snapshot_struct_size(), 0)

    def test_lifecycle_100_frames_reset_and_nondestructive(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_py_d2_") as tmp:
            cfg_path, fdd_path, hdd_path, fdd_orig, hdd_orig = _create_synthetic_env(Path(tmp))

            with QuteBee.headless(
                cfg_path,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
            ) as emu:
                self.assertFalse(emu.is_closed)

                m1 = emu.step_frame(render=True)
                self.assertEqual(m1.frame_number, 1)
                self.assertEqual(m1.stop_reason, StopReason.FRAME_COMPLETE)
                self.assertGreater(m1.executed_instructions, 0)
                self.assertGreater(m1.executed_cycles, 0)
                self.assertGreater(m1.target_frame_rate_hz, 50.0)

                m100 = emu.step_frames(99, render=False)
                self.assertEqual(m100.frame_number, 100)
                self.assertEqual(m100.stop_reason, StopReason.FRAME_COMPLETE)
                self.assertGreater(m100.total_cycles, m1.total_cycles)

                emu.reset(ResetKind.SOFT)
                emu.reset(ResetKind.HARD)
                emu.reload_clean()

                after_reload = emu.step_frame(capture_flags=CaptureFlags.SKIP_RENDER)
                self.assertEqual(after_reload.frame_number, 1)

            # Context exit must have closed the session; repeated close() is idempotent
            self.assertTrue(emu.is_closed)
            emu.close()
            with self.assertRaises(QuteBeeInvalidStateError):
                emu.step_frame()

            # Host FDD/HDD files must remain byte-identical
            self.assertEqual(fdd_path.read_bytes(), fdd_orig)
            self.assertEqual(hdd_path.read_bytes(), hdd_orig)

    def test_deterministic_reproducibility_and_repeated_create_destroy(self) -> None:
        with tempfile.TemporaryDirectory(prefix="qutebee_py_det_") as tmp:
            cfg_path, *_ = _create_synthetic_env(Path(tmp))

            results = []
            for _ in range(10):
                with QuteBee.headless(
                    cfg_path,
                    deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                    disk_readonly=True,
                    disable_audio_synth=True,
                ) as emu:
                    meta = emu.step_frames(20, render=False)
                    results.append(meta)

            first = results[0]
            self.assertEqual(first.frame_number, 20)
            for other in results[1:]:
                self.assertEqual(other, first)

    def test_error_mapping(self) -> None:
        with self.assertRaises(QuteBeeIoError):
            QuteBee.headless("/nonexistent/path/config.toml")

        with tempfile.TemporaryDirectory(prefix="qutebee_py_err_") as tmp:
            tmp_dir = Path(tmp)
            broken = tmp_dir / "broken.toml"
            broken.write_text("bad = [toml", encoding="utf-8")
            with self.assertRaises(QuteBeeConfigError):
                QuteBee.headless(broken)

            cfg_path, *_ = _create_synthetic_env(tmp_dir)
            with self.assertRaises(QuteBeeInvalidArgError):
                QuteBee.headless(cfg_path, deterministic_rtc=(1995, 13, 1, 0, 0, 0))

            with QuteBee.headless(cfg_path) as emu:
                with self.assertRaises(QuteBeeInvalidArgError):
                    emu.step_frame(capture_flags=0x8000_0000)

    def test_real_config_toml_100_frames_if_present(self) -> None:
        repo_root = Path(__file__).resolve().parents[2]
        real_cfg = repo_root / "config.toml"
        if not real_cfg.is_file():
            self.skipTest("No local config.toml present at repository root")

        with QuteBee.headless(
            real_cfg,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=True,
        ) as emu:
            meta = emu.step_frames(100, render=False)
            self.assertEqual(meta.frame_number, 100)
            self.assertEqual(meta.stop_reason, StopReason.FRAME_COMPLETE)


if __name__ == "__main__":
    unittest.main()