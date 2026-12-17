# SPDX-License-Identifier: GPL-2.0-or-later
"""D6 Recipe 01: Automated MS-DOS boot, command execution, PNG/UTF-8 text/WAV capture.

Usage:
    PYTHONPATH=python python3 python/examples/01_boot_and_capture.py config.toml
    PYTHONPATH=python python3 python/examples/01_boot_and_capture.py config.toml \\
        --command "DIR /W" --audio-frames 60 --out-dir ./capture_out
    PYTHONPATH=python python3 python/examples/01_boot_and_capture.py config.toml --gui
"""
from __future__ import annotations

import argparse
import re
import sys
import time
from pathlib import Path

from qutebee_debug import (
    AudioRecorder,
    BaseSession,
    GuiSession,
    QuteBee,
    QuteBeeTimeoutError,
)

# Standard PC-98 MS-DOS prompts: "A>", "A:\>", "C:\DOS>", etc.
DEFAULT_PROMPT_RE = re.compile(r"^[A-Z]:?(?:\\[^\n]*)?>\s*$")


def _last_non_empty_line(lines: list[str]) -> str:
    for line in reversed(lines):
        stripped = line.rstrip()
        if stripped:
            return stripped
    return ""


def active_prompt_line(screen_text: str, prompt_re: re.Pattern[str]) -> str | None:
    """Returns the active DOS prompt line, ignoring PC-98 row 25 function-key guide bar."""
    lines = screen_text.splitlines()
    last_all = _last_non_empty_line(lines)
    if prompt_re.match(last_all):
        return last_all
    if len(lines) >= 25:
        last_24 = _last_non_empty_line(lines[:24])
        if prompt_re.match(last_24):
            return last_24
    return None


def wait_for_prompt_ready(
    emu: BaseSession,
    prompt_re: re.Pattern[str],
    *,
    timeout_frames: int,
    settle_frames: int = 10,
    previous_screen: str | None = None,
    render: bool = False,
) -> tuple[str, str, int]:
    """Steps until an active DOS prompt matches `prompt_re` and remains stable."""
    elapsed = 0
    stable = 0
    last_text = ""

    while elapsed < timeout_frames:
        emu.step_frame(render=render)
        elapsed += 1
        text = emu.read_text_screen_utf8()
        prompt_line = active_prompt_line(text, prompt_re)
        changed = previous_screen is None or text != previous_screen

        if changed and prompt_line is not None:
            if text == last_text:
                stable += 1
            else:
                stable = 1
                last_text = text
            if stable >= settle_frames:
                return text, prompt_line, elapsed
        else:
            stable = 0
            last_text = text

    final_text = emu.read_text_screen_utf8(include_when_display_off=True)
    raise QuteBeeTimeoutError(
        f"Timed out after {timeout_frames} frames waiting for DOS prompt.\n"
        f"--- Last captured text screen ---\n{final_text}"
    )


def run_boot_and_capture(
    config_path: Path,
    out_dir: Path,
    *,
    command: str = "DIR",
    use_gui: bool = False,
    boot_timeout_frames: int = 3600,
    cmd_timeout_frames: int = 1200,
    audio_frames: int = 60,
    archive_frames: int = 0,
    prompt_pattern: str = DEFAULT_PROMPT_RE.pattern,
    skip_sf2: bool = True,
) -> dict[str, Path]:
    """Boots MS-DOS, runs `command`, and saves PNG, UTF-8 text, WAV audio, and optional archive."""
    prompt_re = re.compile(prompt_pattern)
    out_dir.mkdir(parents=True, exist_ok=True)
    t0 = time.perf_counter()

    session_ctx = (
        QuteBee.launch_gui(
            config_path,
            paused=True,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=skip_sf2,
            archive_capacity=archive_frames,
        )
        if use_gui
        else QuteBee.headless(
            config_path,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=skip_sf2,
            archive_capacity=archive_frames,
        )
    )

    outputs: dict[str, Path] = {}
    with session_ctx as emu:
        if isinstance(emu, GuiSession):
            emu.set_preview_throttle(every_n_frames=6)
            print(f"[1/5] Connected to GUI IPC: {emu.endpoint}")
        else:
            print(f"[1/5] Started headless session: {config_path}")

        print(f"[2/5] Waiting for MS-DOS prompt (timeout={boot_timeout_frames} frames)...")
        boot_text, prompt_line, boot_frames = wait_for_prompt_ready(
            emu,
            prompt_re,
            timeout_frames=boot_timeout_frames,
            settle_frames=10,
            render=use_gui,
        )
        print(
            f"      Prompt {prompt_line!r} ready at frame {boot_frames} "
            f"({time.perf_counter() - t0:.2f}s)."
        )

        if command:
            print(f"[3/5] Typing {command!r} + RETURN...")
            emu.type_text(f"{command}\r", hold_frames=2, interval_frames=2, render=False)
            final_text, _after_prompt, cmd_frames = wait_for_prompt_ready(
                emu,
                prompt_re,
                timeout_frames=cmd_timeout_frames,
                settle_frames=15,
                previous_screen=boot_text,
                render=use_gui,
            )
            print(f"      Command finished in {cmd_frames} frames.")
        else:
            print("[3/5] No command specified; capturing boot screen directly.")
            final_text = boot_text

        # [4/5] Record stereo 48kHz audio WAV over `audio_frames` frames
        wav_path = out_dir / "audio.wav"
        print(f"[4/5] Recording {audio_frames} frames of 48kHz stereo audio -> {wav_path}")
        sample_rate = 48_000
        if audio_frames > 0:
            emu.step_frame(render=False)
            mv0, sample_rate = emu.audio_view()
            with AudioRecorder(wav_path, sample_rate=sample_rate, channels=2) as rec:
                rec.append(mv0)
                for _ in range(audio_frames - 1):
                    emu.step_frame(render=False)
                    mv, _ = emu.audio_view()
                    rec.append(mv)
            outputs["wav"] = wav_path

        # [5/5] Render final frame -> PNG + UTF-8 text (+ optional FrameArchive export)
        png_path = out_dir / "screen.png"
        txt_path = out_dir / "screen.txt"
        emu.step_frame(render=True)
        emu.save_screenshot(png_path)
        txt_path.write_text(final_text, encoding="utf-8")
        outputs["png"] = png_path
        outputs["text"] = txt_path

        if archive_frames > 0 and len(emu.archive) > 0:
            arc_dir = out_dir / "frame_archive"
            emu.archive.export_dir(arc_dir)
            outputs["archive"] = arc_dir
            print(f"      Exported {len(emu.archive)} archived frames -> {arc_dir}")

        print(f"[5/5] Done in {time.perf_counter() - t0:.2f}s.")
        print(f"      PNG : {png_path.resolve()}")
        print(f"      Text: {txt_path.resolve()}")
        if "wav" in outputs:
            print(f"      WAV : {wav_path.resolve()} ({sample_rate} Hz stereo)")
        print("\n--- Captured PC-98 Text Screen ---")
        print(final_text.rstrip())
        print("----------------------------------")

    return outputs


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Boot MS-DOS on QuteBee-Debug, run a command, and capture PNG/UTF-8 text/WAV."
    )
    parser.add_argument("config", type=Path, help="Path to QuteBee config.toml")
    parser.add_argument(
        "--out-dir",
        "-o",
        type=Path,
        default=Path("./capture_out"),
        help="Directory to write screen.png, screen.txt, and audio.wav (default: ./capture_out)",
    )
    parser.add_argument(
        "--command",
        default="DIR",
        help="MS-DOS command to run after prompt appears (empty string skips typing; default: DIR)",
    )
    parser.add_argument(
        "--gui",
        action="store_true",
        help="Run with QuteBee GUI window via IPC instead of headless FFI",
    )
    parser.add_argument(
        "--boot-timeout",
        type=int,
        default=3600,
        help="Max frames to wait for initial DOS prompt (default: 3600)",
    )
    parser.add_argument(
        "--cmd-timeout",
        type=int,
        default=1200,
        help="Max frames to wait for command completion (default: 1200)",
    )
    parser.add_argument(
        "--audio-frames",
        type=int,
        default=60,
        help="Number of frames of stereo WAV audio to record after command finishes (default: 60)",
    )
    parser.add_argument(
        "--archive-frames",
        type=int,
        default=0,
        help="If > 0, enable FrameArchive ring buffer and export recent frames to out-dir/frame_archive",
    )
    parser.add_argument(
        "--prompt-regex",
        default=DEFAULT_PROMPT_RE.pattern,
        help="Regex matching the DOS prompt line",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
    try:
        run_boot_and_capture(
            args.config,
            args.out_dir,
            command=args.command,
            use_gui=args.gui,
            boot_timeout_frames=args.boot_timeout,
            cmd_timeout_frames=args.cmd_timeout,
            audio_frames=args.audio_frames,
            archive_frames=args.archive_frames,
            prompt_pattern=args.prompt_regex,
        )
    except QuteBeeTimeoutError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())