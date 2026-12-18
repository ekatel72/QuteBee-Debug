# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from qutebee_debug import QuteBee

REPO_ROOT = Path(__file__).resolve().parents[2]
EXAMPLES_DIR = REPO_ROOT / "python" / "examples"


def _load_example_module(filename: str):
    path = EXAMPLES_DIR / filename
    spec = importlib.util.spec_from_file_location(f"qb_example_{path.stem}", path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


def _make_int21_smoke_config(tmp_dir: Path) -> Path:
    (tmp_dir / "bios.rom").write_bytes(bytes([0x90] * (96 * 1024)))
    itf = bytearray([0x90] * (32 * 1024))
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])
    itf[0x0080] = 0xCF  # INT 21h IRET stub
    itf[0x0100:0x010C] = b"USKCG16.SYS\x00"
    itf[0x0120:0x012B] = b"CONFIG.SYS\x00"

    code = bytes(
        [
            0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xD0, 0xBC, 0x00, 0x20,  # DS=SS=0, SP=0x2000
            0xC7, 0x06, 0x84, 0x00, 0x80, 0x00,                    # INT 21h off=0x0080
            0xC7, 0x06, 0x86, 0x00, 0x00, 0xF8,                    # INT 21h seg=0xF800
            0xB8, 0x00, 0xF8, 0x8E, 0xD8,                          # DS=0xF800
            0xB8, 0x00, 0x3D, 0xBA, 0x00, 0x01, 0xCD, 0x21,        # INT 21h AH=3Dh "USKCG16.SYS"
            0xB8, 0x00, 0x3D, 0xBA, 0x20, 0x01, 0xCD, 0x21,        # INT 21h AH=3Dh "CONFIG.SYS"
            0x31, 0xC0, 0x8E, 0xD8,                                # DS=0
            0xC7, 0x06, 0x00, 0x06, 0x34, 0x12,                    # mov word [0x0600], 0x1234
            0x90, 0xEB, 0xFD,                                      # idle loop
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


class TestD6ExamplesSmoke(unittest.TestCase):
    def test_all_examples_help_cli(self) -> None:
        env = {**os.environ, "PYTHONPATH": str(REPO_ROOT / "python")}
        for script in (
            "01_boot_and_capture.py",
            "02_int21_tracer.py",
            "03_memory_watch_reverse.py",
            "04_gui_handoff.py",
            "05_mimpi_batch_record.py",
            "06_mouse_figure8_plot.py",
        ):
            proc = subprocess.run(
                [sys.executable, str(EXAMPLES_DIR / script), "--help"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=f"{script} --help failed:\n{proc.stderr}")

        # Verify module CLIs exit cleanly with zero RuntimeWarning on stderr
        gdb_proc = subprocess.run(
            [sys.executable, "-m", "qutebee_debug.gdb_rsp", "--help"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(gdb_proc.returncode, 0, msg=f"gdb_rsp --help failed:\n{gdb_proc.stderr}")
        self.assertNotIn("RuntimeWarning", gdb_proc.stderr)

        mcp_proc = subprocess.run(
            [sys.executable, "-m", "qutebee_debug.mcp_server"],
            input="",
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(mcp_proc.returncode, 0, msg=f"mcp_server EOF exit failed:\n{mcp_proc.stderr}")
        self.assertEqual(mcp_proc.stdout, "")
        self.assertNotIn("RuntimeWarning", mcp_proc.stderr)

    def test_recipe_02_int21_tracer_and_03_memory_watch_headless(self) -> None:
        mod02 = _load_example_module("02_int21_tracer.py")
        mod03 = _load_example_module("03_memory_watch_reverse.py")

        with tempfile.TemporaryDirectory(prefix="qutebee_d6_ex_") as tmp:
            cfg = _make_int21_smoke_config(Path(tmp))

            # 02_int21_tracer: captures both INT 21h AH=3Dh calls
            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            ) as emu:
                recs = mod02.trace_interrupts(
                    emu,
                    int21_ah_filters=[0x3D],
                    max_frames=5,
                    max_events=10,
                    verbose=False,
                )
                self.assertEqual(len(recs), 2)
                self.assertIn("USKCG16.SYS", recs[0].detail)
                self.assertIn("CONFIG.SYS", recs[1].detail)

            # 03_memory_watch_reverse: locates exact writer PC for [0x000600]
            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            ) as emu:
                hits = mod03.watch_memory_writers(
                    emu,
                    0x000600,
                    0x000601,
                    max_hits=1,
                    max_frames_per_hit=5,
                    verbose=False,
                )
                self.assertEqual(len(hits), 1)
                self.assertEqual(hits[0].writer_cs, 0xF800)
                self.assertEqual(hits[0].mem_after, b"\x34\x12")
                self.assertTrue(any("mov" in line.text.lower() for line in hits[0].disasm))

    def test_recipe_03_auto_mouse_reverse_uses_d6_mouse_helper(self) -> None:
        mod03 = _load_example_module("03_memory_watch_reverse.py")
        tests_dir = str(Path(__file__).resolve().parent)
        if tests_dir not in sys.path:
            sys.path.insert(0, tests_dir)
        from test_d6_mouse_helper import _make_mouse_test_config

        with tempfile.TemporaryDirectory(prefix="qutebee_d6_ex_mouse_") as tmp:
            cfg = _make_mouse_test_config(Path(tmp), double_scale=False)
            with QuteBee.headless(
                cfg,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=True,
                skip_sf2=True,
                disable_audio_synth=True,
            ) as emu:
                emu.step_frames(3, render=False)
                reports = mod03.reverse_mouse_writer(
                    emu,
                    ram_start=0x000400,
                    ram_end=0x002000,
                    max_hits=2,
                    settle_frames=2,
                    verbose=False,
                )
                self.assertGreaterEqual(len(reports), 1)
                self.assertEqual(reports[0].writer_cs, 0xF800)
                self.assertTrue(any("mov" in line.text.lower() for line in reports[0].disasm))


if __name__ == "__main__":
    unittest.main()