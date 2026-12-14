# SPDX-License-Identifier: GPL-2.0-or-later
"""D3 end-to-end test: boot MS-DOS, run `dir`, wait for completion, and save PNG.

Usage:
    PYTHONPATH=python python3 python/examples/d3_dos_dir_test.py
    PYTHONPATH=python python3 python/examples/d3_dos_dir_test.py --config config.toml --output dir_snapshot.png
"""
from __future__ import annotations

import argparse
import re
import sys
import time
from pathlib import Path

from qutebee_debug import QuteBee, QuteBeeTimeoutError

# Matches typical MS-DOS prompts such as "A>", "A:\>", "C:\DOS>", etc.
DEFAULT_PROMPT_RE = re.compile(r"^[A-Z]:?(?:\\[^\n]*)?>\s*$")


def _last_non_empty_line(lines: list[str]) -> str:
    for line in reversed(lines):
        stripped = line.rstrip()
        if stripped:
            return stripped
    return ""


def _active_prompt_line(screen_text: str, prompt_re: re.Pattern[str]) -> str | None:
    """Returns the active DOS prompt line if ready, ignoring PC-98 row 25 function-key bar."""
    lines = screen_text.splitlines()
    last_all = _last_non_empty_line(lines)
    if prompt_re.match(last_all):
        return last_all
    # Standard PC-98 MS-DOS reserves row 25 (index 24) for the function-key guide bar.
    if len(lines) >= 25:
        last_24 = _last_non_empty_line(lines[:24])
        if prompt_re.match(last_24):
            return last_24
    return None


def _wait_for_prompt_ready(
    emu,
    prompt_re: re.Pattern[str],
    *,
    timeout_frames: int,
    settle_frames: int = 10,
    previous_screen: str | None = None,
) -> tuple[str, str, int]:
    """Steps headless until the active console line is a DOS prompt and stays stable."""
    elapsed = 0
    stable = 0
    last_text = ""

    while elapsed < timeout_frames:
        emu.step_frame(render=False)
        elapsed += 1
        text = emu.read_text_screen_utf8()
        prompt_line = _active_prompt_line(text, prompt_re)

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


def run_dos_dir_test(
    config_path: Path,
    output_png: Path,
    *,
    command: str = "dir",
    boot_timeout_frames: int = 3600,
    cmd_timeout_frames: int = 1200,
    prompt_pattern: str = DEFAULT_PROMPT_RE.pattern,
    save_text_path: Path | None = None,
) -> Path:
    prompt_re = re.compile(prompt_pattern)
    t_start = time.perf_counter()

    print(f"[1/6] Loading config: {config_path}")
    with QuteBee.headless(
        config_path,
        deterministic_rtc=(1995, 1, 1, 0, 0, 0),
        disk_readonly=True,
        skip_sf2=True,
    ) as emu:
        print("[2/6] Emulator started (headless, disk_readonly=True).")

        print(f"[3/6] Waiting for DOS prompt (timeout={boot_timeout_frames} frames)...")
        boot_text, prompt_line, boot_frames = _wait_for_prompt_ready(
            emu,
            prompt_re,
            timeout_frames=boot_timeout_frames,
            settle_frames=10,
        )
        print(
            f"      DOS prompt ready at frame {boot_frames} "
            f"(prompt={prompt_line!r}, "
            f"elapsed={time.perf_counter() - t_start:.2f}s)."
        )

        print(f"[4/6] Typing {command!r} + RETURN...")
        emu.type_text(f"{command}\r", hold_frames=2, interval_frames=2, render=False)

        print(f"[5/6] Waiting for {command!r} output to finish...")
        after_text, _after_prompt, cmd_frames = _wait_for_prompt_ready(
            emu,
            prompt_re,
            timeout_frames=cmd_timeout_frames,
            settle_frames=15,
            previous_screen=boot_text,
        )
        print(f"      Command completed in {cmd_frames} frames.")

        print(f"[6/6] Rendering 1 frame and saving PNG snapshot -> {output_png}")
        emu.step_frame(render=True)
        saved_png = emu.save_screenshot(output_png)

        if save_text_path is not None:
            save_text_path.parent.mkdir(parents=True, exist_ok=True)
            save_text_path.write_text(after_text, encoding="utf-8")
            print(f"      Saved UTF-8 text screen -> {save_text_path}")

        print("\n--- Final PC-98 Text Screen ---")
        print(after_text.rstrip())
        print("-------------------------------")
        print(f"Done in {time.perf_counter() - t_start:.2f}s. PNG: {saved_png.resolve()}")
        return saved_png


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    repo_root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(
        description="Boot MS-DOS on QuteBee-Debug, run `dir`, and capture a PNG screenshot."
    )
    parser.add_argument(
        "--config",
        type=Path,
        default=repo_root / "config.toml",
        help="Path to QuteBee config.toml (default: ./config.toml)",
    )
    parser.add_argument(
        "--output",
        "-o",
        type=Path,
        default=repo_root / "dir_snapshot.png",
        help="Output PNG path (default: ./dir_snapshot.png)",
    )
    parser.add_argument(
        "--command",
        default="dir",
        help="DOS command to type (default: dir)",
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
        "--prompt-regex",
        default=DEFAULT_PROMPT_RE.pattern,
        help="Regex matching the DOS prompt line",
    )
    parser.add_argument(
        "--save-text",
        type=Path,
        default=None,
        help="Optional path to save the captured UTF-8 text screen",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
    try:
        run_dos_dir_test(
            args.config,
            args.output,
            command=args.command,
            boot_timeout_frames=args.boot_timeout,
            cmd_timeout_frames=args.cmd_timeout,
            prompt_pattern=args.prompt_regex,
            save_text_path=args.save_text,
        )
    except QuteBeeTimeoutError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
