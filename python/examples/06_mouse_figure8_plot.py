# SPDX-License-Identifier: GPL-2.0-or-later
"""D6 Example 06: Plot a figure-8 of yellow circles by driving `MDEMO.EXE` via bus mouse.

Workflow:
  1. Launch QuteBee GUI in live FreeRun mode (`paused=False`, fixed default native 56.4 Hz FPS;
     or `--headless` for fast off-screen execution) and boot MS-DOS without pausing.
  2. Hot-insert `python/examples/mouse_test.img` into FDD1 (`drive=0`), switch to `B:`,
     enter `GLIB100`, and launch `MDEMO.EXE`.
  3. Discover the guest RAM physical addresses of `mouse_pos.{x, y}` automatically via
     `find_mouse_xy_addresses()` while continuing in live FreeRun mode.
  4. Move the pointer to the top of the figure-8 and left-click once to clear the screen.
  5. Trace a figure-8 waypoint path using randomized movement steps in `[min_speed, MAX_MOVE_SPEED]`,
     without equal-spacing or draw-tick synchronization (overlapping or separated circles are fine).
     Whenever the pointer comes within proximity of any of the next few waypoints ahead of the
     current index, that waypoint is considered reached and steering advances.
  6. Only when the figure-8 is complete, pause the GUI for the final 5-second viewing wait,
     then press a key to exit `MDEMO.EXE` and close the emulator.

Usage:
    PYTHONPATH=python python3 python/examples/06_mouse_figure8_plot.py
    PYTHONPATH=python python3 python/examples/06_mouse_figure8_plot.py config.toml --min_speed 4
    PYTHONPATH=python python3 python/examples/06_mouse_figure8_plot.py --headless --save-screenshot figure8.png
"""
from __future__ import annotations

import argparse
import math
import random
import re
import sys
import time
from collections.abc import Sequence
from pathlib import Path

from qutebee_debug import (
    BaseSession,
    CoordReader,
    GuiSession,
    Key,
    MouseButton,
    QuteBee,
    QuteBeeTimeoutError,
    ascii_to_pc98_sequence,
    find_mouse_xy_addresses,
    make_candidate_reader,
    move_mouse_to,
)

# Standard PC-98 MS-DOS prompts ("A>", "B>", "B:\GLIB100>", etc.)
PROMPT_RE = re.compile(r"^[A-Z]:?(?:\\[^\n]*)?>\s*$")
PC98_NOMINAL_FPS = 56.4

# Waypoint generation and randomized steering parameters
WAYPOINT_SPACING_PX = 14.0
LOOKAHEAD_POINTS = 4
PROXIMITY_RADIUS_PX = 12.0
DEFAULT_MIN_SPEED = 12.0
MAX_MOVE_SPEED = 20.0
MOVE_INTERVAL_FRAMES = 3
DEFAULT_AMP_X = 90.0
DEFAULT_AMP_Y = 170.0


class _FreeRunSessionProxy:
    """Thin proxy over `GuiSession` that advances time by waiting in live FreeRun mode.

    Calling `step_frame()` / `step_frames()` directly on `GuiSession` transitions the GUI
    runner into `Paused` mode. This proxy instead waits for `control_state().frame_number`
    to advance naturally at the emulator's default native FPS (56.4 Hz), so GUI mode never
    pauses until the final 5-second wait.
    """

    def __init__(self, emu: GuiSession) -> None:
        self._emu = emu

    def __getattr__(self, name: str):
        return getattr(self._emu, name)

    def _wait_frames(self, count: int) -> None:
        n = int(count)
        if n <= 0:
            return
        start_frame = self._emu.control_state().frame_number
        target_frame = start_frame + n
        timeout_sec = max(5.0, (n / PC98_NOMINAL_FPS) * 3.0 + 5.0)
        deadline = time.monotonic() + timeout_sec
        while True:
            state = self._emu.control_state()
            if state.frame_number >= target_frame:
                return
            if time.monotonic() >= deadline:
                raise QuteBeeTimeoutError(
                    f"Timed out waiting for FreeRun frame {target_frame} "
                    f"(stuck at frame {state.frame_number}, mode={state.mode.name})"
                )
            remaining_frames = target_frame - state.frame_number
            sleep_sec = min(0.015, max(0.002, (remaining_frames - 0.5) / PC98_NOMINAL_FPS))
            time.sleep(sleep_sec)

    def step_frame(self, *, render: bool = True, capture_flags: int | None = None) -> None:
        del render, capture_flags
        self._wait_frames(1)

    def step_frames(
        self,
        count: int,
        *,
        render: bool = False,
        capture_flags: int | None = None,
    ) -> None:
        del render, capture_flags
        self._wait_frames(count)

    def press_key(
        self,
        key: Key | int,
        *,
        hold_frames: int = 2,
        release_frames: int = 2,
        modifiers: Sequence[Key | int] = (),
        render: bool = False,
    ) -> None:
        del render
        for mod in modifiers:
            self._emu.push_key(mod, True)
        if modifiers:
            self._wait_frames(1)
        self._emu.push_key(key, True)
        self._wait_frames(max(1, int(hold_frames)))
        self._emu.push_key(key, False)
        if modifiers:
            self._wait_frames(1)
            for mod in reversed(modifiers):
                self._emu.push_key(mod, False)
        if release_frames > 0:
            self._wait_frames(int(release_frames))

    def type_text(
        self,
        text: str,
        *,
        hold_frames: int = 2,
        interval_frames: int = 2,
        render: bool = False,
    ) -> None:
        for key, needs_shift in ascii_to_pc98_sequence(text):
            mods = (Key.SHIFT,) if needs_shift else ()
            self.press_key(
                key,
                hold_frames=hold_frames,
                release_frames=interval_frames,
                modifiers=mods,
                render=render,
            )


def _active_prompt_line(screen_text: str) -> str | None:
    """Returns the active DOS prompt line, ignoring PC-98 row 25 function-key guide bar."""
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
    emu: BaseSession | _FreeRunSessionProxy,
    *,
    timeout_frames: int = 3600,
    settle_frames: int = 10,
    previous_screen: str | None = None,
    render: bool = False,
) -> tuple[str, str, int]:
    """Waits until an active DOS prompt is visible and stable."""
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


def _wait_for_mdemo_start(
    emu: BaseSession | _FreeRunSessionProxy,
    *,
    timeout_frames: int = 600,
    render: bool = False,
) -> int:
    """Waits until `MDEMO.EXE` clears the text screen (leaving no DOS prompt) and enters its loop."""
    blank_streak = 0
    for frame in range(1, timeout_frames + 1):
        emu.step_frame(render=render)
        text = emu.read_text_screen_utf8()
        if _active_prompt_line(text) is None:
            blank_streak += 1
            if blank_streak >= 10:
                return frame
        else:
            blank_streak = 0

    final_text = emu.read_text_screen_utf8(include_when_display_off=True)
    raise QuteBeeTimeoutError(
        f"Timed out after {timeout_frames} frames waiting for MDEMO.EXE to start.\n"
        f"--- Last text screen ---\n{final_text}"
    )


def generate_figure8_waypoints(
    *,
    center_x: float = 320.0,
    center_y: float = 200.0,
    amp_x: float = 135.0,
    amp_y: float = 155.0,
    waypoint_spacing_px: float = WAYPOINT_SPACING_PX,
    dense_samples: int = 4096,
) -> list[tuple[float, float]]:
    """Generates ordered guide waypoints along a closed figure-8 curve.

    Parametric form:
        x(t) = center_x - amp_x * sin(2 * t)
        y(t) = center_y - amp_y * cos(t)
    for t in [0, 2*pi]:
      - t in [0, pi]:   top -> left-upper bulge -> center -> right-lower bulge -> bottom (S-curve)
      - t in [pi, 2pi]: bottom -> left-lower bulge -> center -> right-upper bulge -> top (mirrored S)
    """
    if waypoint_spacing_px <= 0:
        raise ValueError(f"waypoint_spacing_px must be > 0, got {waypoint_spacing_px}")

    pts: list[tuple[float, float]] = []
    cum_len: list[float] = [0.0]

    for i in range(dense_samples + 1):
        t = (2.0 * math.pi * i) / dense_samples
        x = center_x - amp_x * math.sin(2.0 * t)
        y = center_y - amp_y * math.cos(t)
        if i > 0:
            px, py = pts[-1]
            cum_len.append(cum_len[-1] + math.hypot(x - px, y - py))
        pts.append((x, y))

    total_len = cum_len[-1]
    n_segments = max(16, int(round(total_len / waypoint_spacing_px)))
    step_len = total_len / n_segments

    waypoints: list[tuple[float, float]] = []
    j = 0
    for k in range(n_segments):
        target_s = k * step_len
        while j + 1 < len(cum_len) and cum_len[j + 1] < target_s:
            j += 1
        s0 = cum_len[j]
        s1 = cum_len[j + 1] if j + 1 < len(cum_len) else s0
        alpha = (target_s - s0) / (s1 - s0) if s1 > s0 else 0.0
        x0, y0 = pts[j]
        x1, y1 = pts[min(j + 1, len(pts) - 1)]
        waypoints.append((x0 + (x1 - x0) * alpha, y0 + (y1 - y0) * alpha))

    # Close the loop cleanly at the starting top point
    waypoints.append(waypoints[0])
    return waypoints


def _follow_waypoints_randomly(
    emu: BaseSession | _FreeRunSessionProxy,
    waypoints: Sequence[tuple[float, float]],
    *,
    read_pos: CoordReader,
    min_speed: float = DEFAULT_MIN_SPEED,
    max_speed: float = MAX_MOVE_SPEED,
    lookahead_points: int = LOOKAHEAD_POINTS,
    proximity_radius: float = PROXIMITY_RADIUS_PX,
    move_interval_frames: int = MOVE_INTERVAL_FRAMES,
    scale_x: float = 1.0,
    scale_y: float = 1.0,
    render: bool = True,
    rng: random.Random | None = None,
) -> tuple[int, tuple[float, float]]:
    """Steers the bus mouse along `waypoints` with randomized step sizes and lookahead proximity.

    - Movement magnitude per update is drawn uniformly from `[min_speed, max_speed]`.
    - From `current_idx`, checks the next `lookahead_points` waypoints ahead
      (`current_idx + 1 .. min(current_idx + lookahead_points, last_idx)`). If the pointer is
      within `proximity_radius` of any of those waypoints, `current_idx` advances to the furthest
      matching waypoint in that window.
    - Does not synchronize to `MDEMO.EXE`'s drawing cadence, so circles naturally overlap when
      moving slowly and separate when moving quickly.
    """
    if len(waypoints) < 2:
        return 0, read_pos(emu)  # type: ignore[arg-type]
    if min_speed <= 0.0 or min_speed > max_speed:
        raise ValueError(
            f"min_speed must satisfy 0 < min_speed <= {max_speed:g}, got {min_speed}"
        )

    rand = rng if rng is not None else random.Random()
    sx_inv = (1.0 / scale_x) if abs(scale_x) > 1e-3 else 1.0
    sy_inv = (1.0 / scale_y) if abs(scale_y) > 1e-3 else 1.0
    last_idx = len(waypoints) - 1
    current_idx = 0
    moves = 0
    max_moves = max(2000, len(waypoints) * 40)
    next_log_idx = max(1, len(waypoints) // 4)

    while current_idx < last_idx and moves < max_moves:
        cur_x, cur_y = read_pos(emu)  # type: ignore[arg-type]

        # Check proximity against the next `lookahead_points` waypoints ahead.
        window_end = min(current_idx + lookahead_points, last_idx)
        reached_idx: int | None = None
        for cand_idx in range(current_idx + 1, window_end + 1):
            wx, wy = waypoints[cand_idx]
            if math.hypot(wx - cur_x, wy - cur_y) <= proximity_radius:
                reached_idx = cand_idx

        if reached_idx is not None:
            current_idx = reached_idx
            if current_idx >= next_log_idx or current_idx == last_idx:
                print(
                    f"      Waypoint {current_idx + 1:2d}/{len(waypoints)} reached "
                    f"@ ({cur_x:5.1f}, {cur_y:5.1f}) [moves={moves}]",
                    flush=True,
                )
                while next_log_idx <= current_idx and next_log_idx < last_idx:
                    next_log_idx = min(last_idx, next_log_idx + max(1, len(waypoints) // 4))
            if current_idx >= last_idx:
                break

        target_x, target_y = waypoints[current_idx + 1]
        err_x = target_x - cur_x
        err_y = target_y - cur_y
        dist = math.hypot(err_x, err_y)
        if dist <= 1e-6:
            current_idx += 1
            continue

        step_px = rand.uniform(min_speed, max_speed)
        raw_dx = (err_x / dist) * step_px * sx_inv
        raw_dy = (err_y / dist) * step_px * sy_inv
        dx = int(round(raw_dx))
        dy = int(round(raw_dy))
        if dx == 0 and dy == 0:
            if abs(raw_dx) >= abs(raw_dy):
                dx = 1 if raw_dx > 0 else -1
            else:
                dy = 1 if raw_dy > 0 else -1

        emu.push_mouse_move(dx, dy)
        emu.step_frames(move_interval_frames, render=render)
        moves += 1

    if current_idx < last_idx:
        raise QuteBeeTimeoutError(
            f"Figure-8 tracing did not complete within {max_moves} moves "
            f"(stopped at waypoint {current_idx}/{last_idx})."
        )

    return moves, read_pos(emu)  # type: ignore[arg-type]


def run_figure8_demo(
    config_path: Path,
    image_path: Path,
    *,
    fdd_drive: int = 0,
    dos_drive: str = "B:",
    subdir: str = "GLIB100",
    program: str = "MDEMO",
    min_speed: float = DEFAULT_MIN_SPEED,
    max_speed: float = MAX_MOVE_SPEED,
    amp_x: float = DEFAULT_AMP_X,
    amp_y: float = DEFAULT_AMP_Y,
    use_gui: bool = True,
    wait_after_seconds: float = 5.0,
    save_screenshot: Path | None = None,
) -> None:
    if not image_path.exists():
        raise FileNotFoundError(f"Floppy image not found: {image_path}")
    if min_speed <= 0.0 or min_speed > max_speed:
        raise ValueError(
            f"--min_speed must satisfy 0 < min_speed <= {max_speed:g}, got {min_speed}"
        )

    drive_letter = dos_drive.strip().upper()
    if not drive_letter.endswith(":"):
        drive_letter += ":"

    waypoints = generate_figure8_waypoints(
        center_x=320.0,
        center_y=192.0,
        amp_x=amp_x,
        amp_y=amp_y,
        waypoint_spacing_px=WAYPOINT_SPACING_PX,
    )
    t_start = time.perf_counter()

    # In GUI mode, launch unpaused (`paused=False`) so playback runs continuously at the
    # emulator's fixed default native FPS (56.4 Hz) without pausing until the final wait.
    session_ctx = (
        QuteBee.launch_gui(
            config_path,
            paused=False,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=True,
            disable_audio_synth=True,
        )
        if use_gui
        else QuteBee.headless(
            config_path,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=True,
            disable_audio_synth=True,
        )
    )

    with session_ctx as emu:
        live_emu: BaseSession | _FreeRunSessionProxy
        if isinstance(emu, GuiSession):
            live_emu = _FreeRunSessionProxy(emu)
            print(
                f"[1/6] Connected to GUI IPC (FreeRun @ default {PC98_NOMINAL_FPS:.1f} FPS): "
                f"{emu.endpoint}",
                flush=True,
            )
        else:
            live_emu = emu
            print(f"[1/6] Started headless session: {config_path}", flush=True)

        # 1. Boot MS-DOS (live FreeRun in GUI mode)
        print("[2/6] Booting MS-DOS...", flush=True)
        boot_screen, boot_prompt, boot_frames = _wait_for_dos_prompt(
            live_emu,
            timeout_frames=3600,
            settle_frames=10,
            render=use_gui,
        )
        print(
            f"      Booted to {boot_prompt!r} at frame {boot_frames} "
            f"({time.perf_counter() - t_start:.2f}s).",
            flush=True,
        )

        # 2. Insert mouse_test.img into FDD1 (drive=0), switch to B:, launch MDEMO.EXE
        print(
            f"[3/6] Inserting {image_path.name} into FDD{fdd_drive + 1} (drive={fdd_drive}), "
            f"switching to {drive_letter}, and launching {program}...",
            flush=True,
        )
        emu.insert_floppy(fdd_drive, image_path, write_protected=True)
        live_emu.step_frames(5, render=use_gui)

        live_emu.type_text(f"{drive_letter}\r", hold_frames=2, interval_frames=2, render=use_gui)
        cur_screen, cur_prompt, _ = _wait_for_dos_prompt(
            live_emu,
            timeout_frames=600,
            settle_frames=10,
            previous_screen=boot_screen,
            render=use_gui,
        )
        print(f"      Switched to {cur_prompt!r}", flush=True)

        if subdir.strip():
            live_emu.type_text(
                f"CD {subdir.strip()}\r", hold_frames=2, interval_frames=2, render=use_gui
            )
            cur_screen, cur_prompt, _ = _wait_for_dos_prompt(
                live_emu,
                timeout_frames=600,
                settle_frames=10,
                previous_screen=cur_screen,
                render=use_gui,
            )
            print(f"      Directory prompt: {cur_prompt!r}", flush=True)

        live_emu.type_text(f"{program}\r", hold_frames=2, interval_frames=2, render=use_gui)
        start_frames = _wait_for_mdemo_start(live_emu, timeout_frames=600, render=use_gui)
        print(f"      {program} active ({start_frames} frames after command).", flush=True)

        # 3. Discover mouse (x, y) RAM addresses (still unpaused in GUI mode)
        print("[4/6] Scanning 640KB RAM for guest mouse (x, y) addresses...", flush=True)
        cands = find_mouse_xy_addresses(
            live_emu,  # type: ignore[arg-type]
            settle_frames=4,
            restore_position=True,
            render=use_gui,
        )
        if not cands:
            raise RuntimeError("Failed to locate mouse (x, y) RAM addresses in MDEMO.EXE.")

        top = cands[0]
        x_seg, x_off = top.x_seg_off
        y_seg, y_off = top.y_seg_off
        print(
            f"      Found mouse coords: X=0x{top.x_addr:06X} ({x_seg:04X}:{x_off:04X}), "
            f"Y=0x{top.y_addr:06X} ({y_seg:04X}:{y_off:04X}), "
            f"scale=({top.scale_x:.2f}, {top.scale_y:.2f}), score={top.score:.1f}",
            flush=True,
        )
        read_pos = make_candidate_reader(top)

        # 4. Move to start point (top of figure-8), then left-click to clear screen
        p0_x, p0_y = waypoints[0]
        print(
            f"[5/6] Moving to start ({p0_x:.0f}, {p0_y:.0f}), left-clicking to clear, "
            f"then tracing {len(waypoints)} waypoints "
            f"(speed={min_speed:g}..{max_speed:g}px, lookahead={LOOKAHEAD_POINTS}, "
            f"radius={PROXIMITY_RADIUS_PX:g}px)...",
            flush=True,
        )
        res = move_mouse_to(
            live_emu,  # type: ignore[arg-type]
            p0_x,
            p0_y,
            read_pos=read_pos,
            tolerance=2.0,
            max_step=48,
            settle_frames=3,
            render=use_gui,
        )
        if not res.converged:
            print(
                f"      Warning: initial move ended at {res.final_pos} (target=({p0_x:.1f}, {p0_y:.1f}))",
                flush=True,
            )

        # Left-click clears MDEMO.EXE's screen to black
        emu.push_mouse_button(MouseButton.LEFT, True)
        live_emu.step_frames(2, render=use_gui)
        emu.push_mouse_button(MouseButton.LEFT, False)
        live_emu.step_frames(2, render=use_gui)

        # 5. Follow figure-8 waypoints with random movement steps & lookahead proximity
        total_moves, (fx, fy) = _follow_waypoints_randomly(
            live_emu,
            waypoints,
            read_pos=read_pos,
            min_speed=min_speed,
            max_speed=max_speed,
            lookahead_points=LOOKAHEAD_POINTS,
            proximity_radius=PROXIMITY_RADIUS_PX,
            move_interval_frames=MOVE_INTERVAL_FRAMES,
            scale_x=top.scale_x,
            scale_y=top.scale_y,
            render=use_gui,
        )

        # Let the final movement settle and render cleanly
        live_emu.step_frames(3, render=True)
        print(
            f"      Figure-8 complete! ({total_moves} mouse moves, final pos=({fx:.1f}, {fy:.1f}))",
            flush=True,
        )

        # 6. First pause in GUI mode: freeze the completed figure-8 for the final 5-second wait
        if isinstance(emu, GuiSession) and wait_after_seconds > 0.0:
            emu.pause()

        if save_screenshot is not None:
            save_screenshot.parent.mkdir(parents=True, exist_ok=True)
            emu.save_screenshot(save_screenshot)
            print(f"      Saved screenshot to {save_screenshot.resolve()}", flush=True)

        if wait_after_seconds > 0.0:
            print(
                f"[6/6] Paused — waiting {wait_after_seconds:.1f} seconds before exiting...",
                flush=True,
            )
            deadline = time.perf_counter() + wait_after_seconds
            while True:
                remaining = deadline - time.perf_counter()
                if remaining <= 0.0:
                    break
                time.sleep(min(0.1, remaining))
        else:
            print("[6/6] Exiting MDEMO.EXE immediately (--wait-after 0)...", flush=True)

        emu.press_key(Key.SPACE, hold_frames=2, release_frames=4, render=use_gui)
        emu.step_frames(10, render=use_gui)
        print(f"Done (total wall time: {time.perf_counter() - t_start:.2f}s).", flush=True)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    repo_root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(
        description=(
            "Boot MS-DOS in live FreeRun mode, run MDEMO.EXE from mouse_test.img, "
            "and plot a figure-8 via randomized mouse movement."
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
        default=Path(__file__).resolve().parent / "mouse_test.img",
        help="Path to mouse_test.img (default: python/examples/mouse_test.img)",
    )
    parser.add_argument(
        "--fdd-drive",
        type=int,
        choices=(0, 1),
        default=0,
        help="Floppy drive index: 0=FDD1, 1=FDD2 (default: 0 = FDD1)",
    )
    parser.add_argument(
        "--dos-drive",
        default="B:",
        help="DOS drive letter for the floppy (default: B:)",
    )
    parser.add_argument(
        "--subdir",
        default="GLIB100",
        help="Subdirectory containing MDEMO.EXE (default: GLIB100; empty for root)",
    )
    parser.add_argument(
        "--program",
        default="MDEMO",
        help="DOS program name to launch (default: MDEMO)",
    )
    parser.add_argument(
        "--min_speed",
        "--min-speed",
        dest="min_speed",
        type=float,
        default=DEFAULT_MIN_SPEED,
        help=(
            f"Minimum random mouse movement step in pixels per update "
            f"(0 < min_speed <= {MAX_MOVE_SPEED:g}, default: {DEFAULT_MIN_SPEED:g})"
        ),
    )
    parser.add_argument(
        "--amp-x",
        type=float,
        default=DEFAULT_AMP_X,
        help=f"Horizontal half-width of the figure-8 in pixels (default: {DEFAULT_AMP_X:g})",
    )
    parser.add_argument(
        "--amp-y",
        type=float,
        default=DEFAULT_AMP_Y,
        help=f"Vertical half-height of the figure-8 in pixels (default: {DEFAULT_AMP_Y:g})",
    )
    parser.add_argument(
        "--wait-after",
        type=float,
        default=5.0,
        help="Seconds to pause and wait after completing the figure-8 before exiting (default: 5.0)",
    )
    parser.add_argument(
        "--headless",
        action="store_true",
        help="Run headless via FFI instead of launching the GUI window",
    )
    parser.add_argument(
        "--save-screenshot",
        type=Path,
        default=None,
        help="Optional output path to save a PNG/PPM screenshot of the completed figure-8",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
    try:
        run_figure8_demo(
            args.config,
            args.image,
            fdd_drive=args.fdd_drive,
            dos_drive=args.dos_drive,
            subdir=args.subdir,
            program=args.program,
            min_speed=args.min_speed,
            amp_x=args.amp_x,
            amp_y=args.amp_y,
            use_gui=not args.headless,
            wait_after_seconds=args.wait_after,
            save_screenshot=args.save_screenshot,
        )
    except (FileNotFoundError, ValueError, RuntimeError, QuteBeeTimeoutError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
