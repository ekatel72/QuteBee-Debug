# SPDX-License-Identifier: GPL-2.0-or-later
"""D4 static-dispatch observer tier overhead benchmark.

Usage:
    PYTHONPATH=python python3 python/examples/d4_overhead_benchmark.py [config.toml]
"""
from __future__ import annotations

import statistics
import sys
import tempfile
import time
from pathlib import Path

from qutebee_debug import AccessKind, QuteBee

PC98_BIOS_ROM_SIZE = 96 * 1024
PC98_ITF_ROM_SIZE = 32 * 1024


def _make_temp_config(tmp_dir: Path) -> Path:
    (tmp_dir / "bios.rom").write_bytes(bytes([0x90] * PC98_BIOS_ROM_SIZE))
    itf = bytearray([0x90] * PC98_ITF_ROM_SIZE)
    itf[0x7FF0:0x7FF5] = bytes([0xEA, 0x00, 0x00, 0x00, 0xF8])
    itf[0:3] = bytes([0x90, 0xEB, 0xFD])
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


def _measure_median_fps(emu, frames: int, trials: int = 5) -> float:
    samples: list[float] = []
    for _ in range(trials):
        t0 = time.perf_counter()
        emu.step_frames(frames, render=False)
        dt = time.perf_counter() - t0
        samples.append(frames / dt)
    return statistics.median(samples)


def run_benchmark(config_path: Path, frames: int = 400) -> None:
    print(f"D4 Observer Tier Benchmark: {config_path}")
    with QuteBee.headless(
        config_path,
        deterministic_rtc=(1995, 1, 1, 0, 0, 0),
        disk_readonly=True,
        skip_sf2=True,
        disable_audio_synth=True,
    ) as emu:
        # Warm-up
        emu.step_frames(30, render=False)

        fps_noop = _measure_median_fps(emu, frames)
        print(f"  [Tier 0: NoopObserver (0 BP)]        {fps_noop:8.1f} FPS (baseline)")

        # Disabled BP must still select Tier 0 (NoopObserver)
        bp_disabled = emu.breakpoints.add_exec(0x1234, 0x5678, enabled=False)
        fps_disabled = _measure_median_fps(emu, frames)
        delta_pct = abs(fps_disabled - fps_noop) / fps_noop * 100.0
        print(
            f"  [Tier 0: Disabled BP (NoopObserver)] {fps_disabled:8.1f} FPS "
            f"(delta={delta_pct:.2f}%, target <= 3%)"
        )
        emu.breakpoints.remove(bp_disabled)

        # Tier 1: ExecOnlyObserver
        bp_exec = emu.breakpoints.add_exec(0x1234, 0x5678)
        fps_exec = _measure_median_fps(emu, frames)
        print(f"  [Tier 1: ExecOnlyObserver]           {fps_exec:8.1f} FPS")
        emu.breakpoints.remove(bp_exec)

        # Tier 2: ExecIntObserver
        bp_int = emu.breakpoints.add_soft_int(0x21, ah=0x3D)
        fps_int = _measure_median_fps(emu, frames)
        print(f"  [Tier 2: ExecIntObserver]            {fps_int:8.1f} FPS")
        emu.breakpoints.remove(bp_int)

        # Tier 3: FullDebugObserver
        bp_mem = emu.breakpoints.add_watchpoint(0x000000, access=AccessKind.WRITE)
        fps_full = _measure_median_fps(emu, frames)
        print(f"  [Tier 3: FullDebugObserver]          {fps_full:8.1f} FPS")
        emu.breakpoints.remove(bp_mem)


def main() -> None:
    if len(sys.argv) > 1:
        run_benchmark(Path(sys.argv[1]))
        return
    with tempfile.TemporaryDirectory(prefix="qutebee_d4_bench_") as tmp:
        run_benchmark(_make_temp_config(Path(tmp)))


if __name__ == "__main__":
    main()
