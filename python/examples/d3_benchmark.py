# SPDX-License-Identifier: GPL-2.0-or-later
"""D3 throughput benchmark for headless FFI execution.

Usage:
    PYTHONPATH=python python3 python/examples/d3_benchmark.py [config.toml]
"""
from __future__ import annotations

import sys
import tempfile
import time
from pathlib import Path

from qutebee_debug import QuteBee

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
enable_sound86 = true
""",
        encoding="utf-8",
    )
    return cfg


def run_benchmark(config_path: Path, frames_render: int = 300, frames_fast: int = 600) -> None:
    print(f"Benchmark config: {config_path}")

    with QuteBee.headless(
        config_path,
        deterministic_rtc=(1995, 1, 1, 0, 0, 0),
        disk_readonly=True,
        skip_sf2=True,
    ) as emu:
        # Warm-up
        emu.step_frames(30, render=False)

        # 1. Rendered 1-frame loop + zero-copy framebuffer & audio borrow
        t0 = time.perf_counter()
        for _ in range(frames_render):
            emu.step_frame(render=True)
            mv_fb, _w, _h, _stride = emu.screen_bgra_view()
            mv_au, _rate = emu.audio_view()
            _ = mv_fb[0] + len(mv_au)
        dt_render = time.perf_counter() - t0
        fps_render = frames_render / dt_render
        print(
            f"[Rendered + zero-copy borrow]  {frames_render} frames in {dt_render:.3f}s -> "
            f"{fps_render:.1f} FPS (target >= 200 FPS)"
        )

        # 2. Skip-render loop + UTF-8 text polling (wait_for_text workload)
        t1 = time.perf_counter()
        for _ in range(frames_fast):
            emu.step_frame(render=False)
            _ = emu.read_text_screen_utf8()
        dt_fast = time.perf_counter() - t1
        fps_fast = frames_fast / dt_fast
        print(
            f"[Skip-render + text polling]   {frames_fast} frames in {dt_fast:.3f}s -> "
            f"{fps_fast:.1f} FPS (target >= 500 FPS)"
        )

        # 3. Tight Rust batch fast-forward (`step_frames`)
        t2 = time.perf_counter()
        emu.step_frames(frames_fast, render=False)
        dt_batch = time.perf_counter() - t2
        fps_batch = frames_fast / dt_batch
        print(
            f"[Batch step_frames(skip)]      {frames_fast} frames in {dt_batch:.3f}s -> "
            f"{fps_batch:.1f} FPS"
        )


def main() -> None:
    if len(sys.argv) > 1:
        run_benchmark(Path(sys.argv[1]))
        return
    repo_cfg = Path(__file__).resolve().parents[2] / "config.toml"
    if repo_cfg.is_file():
        run_benchmark(repo_cfg)
    else:
        with tempfile.TemporaryDirectory(prefix="qutebee_bench_") as tmp:
            run_benchmark(_make_temp_config(Path(tmp)))


if __name__ == "__main__":
    main()