# SPDX-License-Identifier: GPL-2.0-or-later
"""D6 Example 05: Hot-swap FDD2 (`mimpi.img`), run `play.bat` / `play5.bat` / `play8.bat`, and record WAVs.

Workflow:
  1. Boot MS-DOS with audio & SoundFont synthesis enabled (`skip_sf2=False`).
  2. Hot-insert `python/examples/mimpi.img` into FDD2 (`drive=1`, or `--fdd-drive 0` for FDD1).
  3. Switch to the floppy's DOS drive (`B:` when booted from FDD1, or `C:` when booted from HDD0;
     auto-detected from `config.toml` by default, overrideable with `--dos-drive`).
  4. For each batch file (`play`, `play5`, `play8`):
     - Launch `<name>.bat` (which invokes `mimpiv3.exe`)
     - Record 48kHz stereo PCM audio into `<out-dir>/<name>.wav`
     - Detect end of playback by monitoring MIMPI's `MMM:TTT` measure:tick counter until it
       stops advancing for `--tail-seconds` (preserving trailing FM/MIDI decay)
     - Press `SPACE` to exit `mimpiv3.exe` and wait for the DOS prompt before the next track

Usage:
    PYTHONPATH=python python3 python/examples/05_mimpi_batch_record.py
    PYTHONPATH=python python3 python/examples/05_mimpi_batch_record.py config.toml --out-dir ./mimpi_wavs
    PYTHONPATH=python python3 python/examples/05_mimpi_batch_record.py config.toml --fdd-drive 1 --dos-drive B:
    PYTHONPATH=python python3 python/examples/05_mimpi_batch_record.py config.toml --gui
"""
from __future__ import annotations

import argparse
import array
import re
import sys
import time
from dataclasses import dataclass
from pathlib import Path

from qutebee_debug import (
    AudioRecorder,
    BaseSession,
    GuiSession,
    Key,
    QuteBee,
    QuteBeeTimeoutError,
)

# Standard PC-98 MS-DOS prompts ("A>", "B>", "C:\>", etc.)
PROMPT_RE = re.compile(r"^[A-Z]:?(?:\\[^\n]*)?>\s*$")
# MIMPI Version 3.x measure:tick counter (e.g. "147 009:185")
MIMPI_POS_RE = re.compile(r"\b(\d{3}:\d{3})\b")
# MIMPI sound interface indicator (e.g. "I/F = MPU", "I/F = FM", "I/F = BEEP")
MIMPI_IF_RE = re.compile(r"I/F\s*=\s*([A-Za-z0-9_+-]+)")

PC98_NOMINAL_FPS = 56.4


@dataclass(frozen=True, slots=True)
class TrackRecordingResult:
    batch_name: str
    wav_path: Path
    interface: str
    final_pos: str
    recorded_frames: int
    duration_sec: float
    peak_amp: float


def _active_prompt_line(screen_text: str) -> str | None:
    """Returns active DOS prompt line, ignoring PC-98 row 25 function-key guide bar."""
    lines = screen_text.splitlines()
    for subset in (lines, lines[:24] if len(lines) >= 25 else []):
        for line in reversed(subset):
            stripped = line.rstrip()
            if stripped:
                if PROMPT_RE.match(stripped):
                    return stripped
                break
    return None


def _wait_for_dos_prompt(
    emu: BaseSession,
    *,
    timeout_frames: int = 3600,
    settle_frames: int = 10,
    previous_screen: str | None = None,
    render: bool = False,
) -> tuple[str, str, int]:
    """Steps until an active DOS prompt is visible and stable."""
    stable = 0
    last_text = ""
    for frame in range(1, timeout_frames + 1):
        emu.step_frame(render=render)
        text = emu.read_text_screen_utf8()
        prompt = _active_prompt_line(text)
        changed = previous_screen is None or text != previous_screen
        if changed and prompt is not None:
            stable = stable + 1 if text == last_text else 1
            last_text = text
            if stable >= settle_frames:
                return text, prompt, frame
        else:
            stable = 0
            last_text = text

    final_text = emu.read_text_screen_utf8(include_when_display_off=True)
    raise QuteBeeTimeoutError(
        f"Timed out after {timeout_frames} frames waiting for DOS prompt.\n"
        f"--- Last text screen ---\n{final_text}"
    )


def _audio_view_peak(mv: memoryview) -> float:
    if len(mv) == 0:
        return 0.0
    try:
        import numpy as np  # type: ignore[import-not-found]

        arr = np.frombuffer(mv, dtype=np.float32)
        return float(np.max(np.abs(arr))) if arr.size > 0 else 0.0
    except ImportError:
        samples = array.array("f")
        samples.frombytes(mv.tobytes())
        return max((abs(s) for s in samples), default=0.0)


def _resolve_dos_drive_letter(config_path: Path, fdd_drive: int, requested: str) -> tuple[str, str]:
    """Resolves the DOS drive letter (`B:` / `C:`) for `fdd_drive` (`0`=FDD1, `1`=FDD2)."""
    req = requested.strip().upper()
    if req and req != "AUTO":
        letter = req[0]
        return f"{letter}:", f"explicit (--dos-drive {letter}:)"

    # Inspect config.toml to see whether HDD0 (`hd0`) is configured without `fd0`.
    # On PC-98 MS-DOS:
    #   - Booting from FDD1 -> A:=FDD1, B:=FDD2
    #   - Booting from HDD0 -> A:=HDD0, B:=FDD1, C:=FDD2
    has_hd0 = False
    has_fd0 = False
    try:
        raw = config_path.read_text(encoding="utf-8", errors="replace")
        for line in raw.splitlines():
            s = line.split("#", 1)[0].strip()
            if re.match(r"^hd0\s*=\s*\S+", s):
                has_hd0 = True
            elif re.match(r"^fd0\s*=\s*\S+", s):
                has_fd0 = True
    except OSError:
        pass

    if has_hd0 and not has_fd0:
        drive_letter = "B:" if fdd_drive == 0 else "C:"
        return drive_letter, "auto (HDD0 boot -> A:=HDD0, B:=FDD1, C:=FDD2)"
    drive_letter = "A:" if fdd_drive == 0 else "B:"
    return drive_letter, "auto (FDD1 boot -> A:=FDD1, B:=FDD2)"


def _record_single_mimpi_batch(
    emu: BaseSession,
    batch_name: str,
    wav_path: Path,
    *,
    prompt_screen_before: str,
    tail_seconds: float = 1.5,
    max_seconds: float = 120.0,
    start_timeout_seconds: float = 15.0,
    render: bool = False,
) -> tuple[TrackRecordingResult, str]:
    """Runs `<batch_name>.bat`, records WAV until MIMPI playback finishes, presses SPACE, and returns to DOS."""
    cmd = batch_name[:-4] if batch_name.lower().endswith(".bat") else batch_name
    print(f"\n[{cmd}.bat] Launching {cmd!r}...", flush=True)
    emu.type_text(f"{cmd}\r", hold_frames=2, interval_frames=2, render=render)

    start_limit_frames = max(60, int(round(start_timeout_seconds * PC98_NOMINAL_FPS)))
    max_record_frames = max(120, int(round(max_seconds * PC98_NOMINAL_FPS)))
    tail_frames = max(15, int(round(tail_seconds * PC98_NOMINAL_FPS)))

    # 1. Wait briefly for MIMPI UI to appear on screen
    mimpi_started = False
    detected_if = "UNKNOWN"
    last_pos = ""
    sample_rate = 48_000

    for _ in range(start_limit_frames):
        emu.step_frame(render=render)
        txt = emu.read_text_screen_utf8()
        if "MIMPI" in txt or MIMPI_POS_RE.search(txt):
            mimpi_started = True
            m_if = MIMPI_IF_RE.search(txt)
            if m_if:
                detected_if = m_if.group(1)
            m_pos = MIMPI_POS_RE.search(txt)
            if m_pos:
                last_pos = m_pos.group(1)
            _, sample_rate = emu.audio_view()
            break

    if not mimpi_started:
        screen_now = emu.read_text_screen_utf8(include_when_display_off=True)
        raise QuteBeeTimeoutError(
            f"MIMPI did not appear after running {cmd!r}.\n--- Screen ---\n{screen_now}"
        )

    print(
        f"[{cmd}.bat] MIMPI started (I/F={detected_if}, pos={last_pos or 'N/A'}). "
        f"Recording {sample_rate} Hz stereo -> {wav_path}",
        flush=True,
    )

    # 2. Record audio frame-by-frame until measure:tick counter stops advancing for `tail_frames`
    recorded_frames = 0
    peak_amp = 0.0
    pos_changes = 0
    stagnant_frames = 0
    last_screen = ""

    with AudioRecorder(wav_path, sample_rate=sample_rate, channels=2) as rec:
        # Capture the frame that just triggered MIMPI detection
        mv0, _ = emu.audio_view()
        if len(mv0) > 0:
            rec.append(mv0)
            peak_amp = max(peak_amp, _audio_view_peak(mv0))
            recorded_frames += 1

        for _ in range(max_record_frames):
            emu.step_frame(render=render)
            mv, _ = emu.audio_view()
            if len(mv) > 0:
                rec.append(mv)
                peak_amp = max(peak_amp, _audio_view_peak(mv))
            recorded_frames += 1

            # Poll text screen every 4 frames (fast, catches every measure:tick update)
            if recorded_frames % 4 == 0:
                txt = emu.read_text_screen_utf8()
                last_screen = txt
                if detected_if == "UNKNOWN":
                    m_if = MIMPI_IF_RE.search(txt)
                    if m_if:
                        detected_if = m_if.group(1)

                m_pos = MIMPI_POS_RE.search(txt)
                if m_pos:
                    pos = m_pos.group(1)
                    if pos != last_pos:
                        last_pos = pos
                        pos_changes += 1
                        stagnant_frames = 0
                    else:
                        stagnant_frames += 4
                else:
                    # If MIMPI exited on its own back to DOS prompt, stop recording
                    if _active_prompt_line(txt) is not None and txt != prompt_screen_before:
                        break
                    stagnant_frames += 4

                # Playback finished once the counter has advanced and then stayed frozen for `tail_frames`
                if pos_changes >= 2 and stagnant_frames >= tail_frames:
                    break
                # Safety fallback if counter never moved for 5 seconds
                if pos_changes == 0 and stagnant_frames >= int(5.0 * PC98_NOMINAL_FPS):
                    break

        duration_sec = rec.frames_written / float(sample_rate)

    print(
        f"[{cmd}.bat] Finished at pos={last_pos or 'N/A'} "
        f"({duration_sec:.2f}s, peak={peak_amp:.4f}). Pressing SPACE to return to DOS...",
        flush=True,
    )
    if detected_if.upper() == "MPU" and peak_amp < 1e-4:
        print(
            f"[{cmd}.bat] NOTE: I/F=MPU produced silence (peak={peak_amp:.4f}). "
            "Configure `midi_sf2_path` in config.toml to synthesize MPU-PC98II MIDI audio.",
            flush=True,
        )

    # 3. Press SPACE to exit MIMPI and wait for DOS prompt
    emu.press_key(Key.SPACE, hold_frames=3, release_frames=5, render=render)
    after_screen, prompt_line, ret_frames = _wait_for_dos_prompt(
        emu,
        timeout_frames=600,
        settle_frames=10,
        previous_screen=last_screen or prompt_screen_before,
        render=render,
    )
    print(f"[{cmd}.bat] Returned to DOS prompt {prompt_line!r} in {ret_frames} frames.", flush=True)

    result = TrackRecordingResult(
        batch_name=f"{cmd}.bat",
        wav_path=wav_path,
        interface=detected_if,
        final_pos=last_pos,
        recorded_frames=recorded_frames,
        duration_sec=duration_sec,
        peak_amp=peak_amp,
    )
    return result, after_screen


def run_mimpi_batch_recording(
    config_path: Path,
    image_path: Path,
    out_dir: Path,
    *,
    fdd_drive: int = 1,
    dos_drive: str = "auto",
    scripts: list[str] | None = None,
    tail_seconds: float = 1.5,
    max_seconds: float = 120.0,
    use_gui: bool = False,
) -> list[TrackRecordingResult]:
    """Boots DOS, inserts `image_path` into `fdd_drive`, switches drive, and records all batch scripts."""
    if not image_path.exists():
        raise FileNotFoundError(f"Floppy image not found: {image_path}")
    batch_list = scripts if scripts else ["play", "play5", "play8"]
    out_dir.mkdir(parents=True, exist_ok=True)
    drive_letter, drive_reason = _resolve_dos_drive_letter(config_path, fdd_drive, dos_drive)
    t_start = time.perf_counter()

    session_ctx = (
        QuteBee.launch_gui(
            config_path,
            paused=True,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=False,
            disable_audio_synth=False,
        )
        if use_gui
        else QuteBee.headless(
            config_path,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=False,
            disable_audio_synth=False,
        )
    )

    results: list[TrackRecordingResult] = []
    with session_ctx as emu:
        if isinstance(emu, GuiSession):
            emu.set_preview_throttle(every_n_frames=6)
            print(f"[1/4] Connected to GUI IPC: {emu.endpoint}", flush=True)
        else:
            print(f"[1/4] Started headless session: {config_path}", flush=True)

        print("[2/4] Waiting for MS-DOS prompt...", flush=True)
        boot_screen, boot_prompt, boot_frames = _wait_for_dos_prompt(
            emu,
            timeout_frames=3600,
            settle_frames=10,
            render=use_gui,
        )
        print(
            f"      Booted to {boot_prompt!r} at frame {boot_frames} "
            f"({time.perf_counter() - t_start:.2f}s).",
            flush=True,
        )

        print(
            f"[3/4] Inserting {image_path.name} into FDD{fdd_drive + 1} (drive={fdd_drive}) "
            f"and switching to {drive_letter} [{drive_reason}]...",
            flush=True,
        )
        emu.insert_floppy(fdd_drive, image_path, write_protected=True)
        emu.step_frames(5, render=use_gui)

        emu.type_text(f"{drive_letter}\r", hold_frames=2, interval_frames=2, render=use_gui)
        cur_screen, cur_prompt, _ = _wait_for_dos_prompt(
            emu,
            timeout_frames=600,
            settle_frames=10,
            previous_screen=boot_screen,
            render=use_gui,
        )
        print(f"      Current prompt: {cur_prompt!r}", flush=True)

        print(f"[4/4] Recording {len(batch_list)} batch script(s): {', '.join(batch_list)}", flush=True)
        for name in batch_list:
            stem = name[:-4] if name.lower().endswith(".bat") else name
            wav_path = out_dir / f"{stem}.wav"
            res, cur_screen = _record_single_mimpi_batch(
                emu,
                stem,
                wav_path,
                prompt_screen_before=cur_screen,
                tail_seconds=tail_seconds,
                max_seconds=max_seconds,
                render=use_gui,
            )
            results.append(res)

    elapsed = time.perf_counter() - t_start
    print(f"\n=== Recording Summary (wall time: {elapsed:.2f}s) ===")
    for r in results:
        print(
            f"  {r.batch_name:<10} -> {r.wav_path.resolve()}  "
            f"[I/F={r.interface:<4} dur={r.duration_sec:5.2f}s pos={r.final_pos or 'N/A'} peak={r.peak_amp:.4f}]"
        )
    return results


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    repo_root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(
        description=(
            "Boot MS-DOS, hot-insert mimpi.img into FDD2, run play/play5/play8.bat in sequence, "
            "record each track to WAV, and press SPACE after playback ends."
        )
    )
    parser.add_argument(
        "config",
        nargs="?",
        type=Path,
        default=repo_root / "config.toml",
        help="Path to QuteBee config.toml (default: ./config.toml)",
    )
    parser.add_argument(
        "--image",
        type=Path,
        default=Path(__file__).resolve().parent / "mimpi.img",
        help="Path to floppy image containing mimpiv3.exe and play*.bat (default: python/examples/mimpi.img)",
    )
    parser.add_argument(
        "--fdd-drive",
        type=int,
        choices=(0, 1),
        default=1,
        help="Floppy drive index to insert into: 0=FDD1, 1=FDD2 (default: 1)",
    )
    parser.add_argument(
        "--dos-drive",
        default="auto",
        help="DOS drive letter to switch to: 'auto', 'B:', or 'C:' (default: auto)",
    )
    parser.add_argument(
        "--scripts",
        nargs="+",
        default=["play", "play5", "play8"],
        help="Batch scripts to run sequentially (default: play play5 play8)",
    )
    parser.add_argument(
        "--out-dir",
        "-o",
        type=Path,
        default=repo_root / "mimpi_recordings",
        help="Output directory for play*.wav files (default: ./mimpi_recordings)",
    )
    parser.add_argument(
        "--tail-seconds",
        type=float,
        default=1.5,
        help="Seconds to keep recording after MIMPI's measure:tick stops advancing (default: 1.5)",
    )
    parser.add_argument(
        "--max-seconds",
        type=float,
        default=120.0,
        help="Maximum recording duration per batch script in seconds (default: 120.0)",
    )
    parser.add_argument(
        "--gui",
        action="store_true",
        help="Run with QuteBee GUI window via IPC instead of headless FFI",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
    try:
        run_mimpi_batch_recording(
            args.config,
            args.image,
            args.out_dir,
            fdd_drive=args.fdd_drive,
            dos_drive=args.dos_drive,
            scripts=args.scripts,
            tail_seconds=args.tail_seconds,
            max_seconds=args.max_seconds,
            use_gui=args.gui,
        )
    except (FileNotFoundError, QuteBeeTimeoutError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
