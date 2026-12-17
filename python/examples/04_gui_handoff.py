# SPDX-License-Identifier: GPL-2.0-or-later
"""D6 Recipe 04: Interactive GUI handoff with automated boot, D6-2 mouse click, and BP analysis.

Workflow:
  1. Launch QuteBee GUI paused over local IPC (`QuteBee.launch_gui`).
  2. Automate navigation to target scene:
     - Optional fast-forward (`--fast-forward`), text wait (`--wait-text`), typing (`--type-text`)
     - Optional D6-2 mouse click (`--click X,Y`): automatically scans mouse (x, y) RAM via
       `find_mouse_xy_addresses`, falling back to `detect_cursor_by_diff` if needed, then
       converges and clicks with `click_at`.
  3. Install optional breakpoints (`--bp-int21-ah`, `--bp-exec`, `--bp-watch`).
  4. Hand off to human in live FreeRun (`emu.resume()`), waiting for Pause or BP hit.
  5. Inspect registers / disassembly / memory / mouse coordinates in a lightweight REPL
     (`r` resume, `s` step instruction, `o` step over, `f` step frame, `d` disasm,
      `m SEG:OFF LEN` hex dump, `q` quit).

Usage:
    PYTHONPATH=python python3 python/examples/04_gui_handoff.py config.toml
    PYTHONPATH=python python3 python/examples/04_gui_handoff.py config.toml \\
        --fast-forward 180 --click 320,200 --bp-int21-ah 3d
"""
from __future__ import annotations

import argparse
from pathlib import Path

from qutebee_debug import (
    AccessKind,
    CoordReader,
    GuiSession,
    MouseButton,
    QuteBee,
    QuteBeeIoError,
    QuteBeeTimeoutError,
    StopReason,
    click_at,
    detect_cursor_by_diff,
    find_mouse_xy_addresses,
    make_candidate_reader,
    make_diff_coord_reader,
)


def _parse_xy(spec: str) -> tuple[float, float]:
    parts = spec.split(",")
    if len(parts) != 2:
        raise argparse.ArgumentTypeError(f"Expected X,Y coordinate pair, got {spec!r}")
    return (float(parts[0].strip()), float(parts[1].strip()))


def _parse_seg_off(spec: str) -> tuple[int, int]:
    parts = spec.split(":")
    if len(parts) != 2:
        raise argparse.ArgumentTypeError(f"Expected SEG:OFF hex pair, got {spec!r}")
    return (int(parts[0].strip(), 16) & 0xFFFF, int(parts[1].strip(), 16) & 0xFFFF)


def _acquire_mouse_reader(
    emu: GuiSession,
    *,
    diff_mode: str = "framebuffer",
) -> tuple[CoordReader, str]:
    """Resolves the fastest available `CoordReader` (RAM scan first, visual diff fallback)."""
    print("[Mouse] Scanning 640KB RAM for guest mouse (x, y) variables...", flush=True)
    cands = find_mouse_xy_addresses(emu, settle_frames=3, restore_position=True, render=True)
    if cands:
        top = cands[0]
        desc = (
            f"RAM (X=0x{top.x_addr:06X}, Y=0x{top.y_addr:06X}, "
            f"scale={top.scale_x:.2f}/{top.scale_y:.2f}, score={top.score:.1f})"
        )
        return make_candidate_reader(top), desc

    print(
        f"[Mouse] No plain RAM variables found; falling back to detect_cursor_by_diff({diff_mode!r}).",
        flush=True,
    )
    probe = detect_cursor_by_diff(emu, probe_dx=8, probe_dy=0, mode=diff_mode, restore=True)
    if probe is None:
        raise RuntimeError(
            f"Could not detect cursor via RAM scan or {diff_mode!r} micro-movement diff."
        )
    reader = make_diff_coord_reader(
        probe_dx=8,
        probe_dy=0,
        settle_frames=2,
        mode=diff_mode,
        use_anchor=True,
    )
    return reader, f"diff({diff_mode}, initial bbox={probe.bbox})"


def _print_stop_context(
    emu: GuiSession,
    *,
    mouse_reader: CoordReader | None,
    int21_bp_id: int | None,
    last_stop_reason: StopReason,
    last_break_id: int,
) -> None:
    regs = emu.regs.as_dict()
    print(
        f"\n--- Stopped @ {regs['cs']:04X}:{regs['ip']:04X} "
        f"(phys 0x{regs['phys_pc']:06X}, reason={last_stop_reason.name}, bp={last_break_id}) ---"
    )
    print(
        f"AX={regs['ax']:04X} BX={regs['bx']:04X} CX={regs['cx']:04X} DX={regs['dx']:04X} "
        f"SP={regs['sp']:04X} BP={regs['bp']:04X} SI={regs['si']:04X} DI={regs['di']:04X}"
    )
    print(
        f"CS={regs['cs']:04X} DS={regs['ds']:04X} ES={regs['es']:04X} "
        f"SS={regs['ss']:04X} FLAGS={regs['flags']:04X}"
    )
    if (
        int21_bp_id is not None
        and last_stop_reason == StopReason.OBSERVER_BREAK
        and last_break_id == int21_bp_id
    ):
        ah = (regs["ax"] >> 8) & 0xFF
        if ah in (0x3C, 0x3D, 0x41, 0x4B):
            fname = emu.mem.read_cstr(regs["ds"], regs["dx"], encoding="cp932")
            print(f"INT 21h/{ah:02X}h DS:DX string: {fname!r}")
        elif ah == 0x6C:
            fname = emu.mem.read_cstr(regs["ds"], regs["si"], encoding="cp932")
            print(f"INT 21h/6Ch DS:SI string: {fname!r}")

    if mouse_reader is not None:
        try:
            mx, my = mouse_reader(emu)
            print(f"Mouse Pos: ({mx:.1f}, {my:.1f})")
        except Exception:
            pass

    print("Disassembly:")
    for line in emu.disassemble(count=6):
        print(f"  {line}")


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Launch QuteBee GUI, automate setup/mouse click, hand off to human, and debug."
    )
    parser.add_argument("config", type=Path, help="Path to QuteBee config.toml")
    parser.add_argument(
        "--fast-forward",
        type=int,
        default=120,
        help="Frames to fast-forward right after GUI launch (default: 120)",
    )
    parser.add_argument(
        "--wait-text",
        type=str,
        default=None,
        help="Optional text substring to wait for before typing/clicking",
    )
    parser.add_argument(
        "--type-text",
        type=str,
        default=None,
        help="Optional ASCII text to type automatically (use '\\r' for Enter)",
    )
    parser.add_argument(
        "--click",
        type=_parse_xy,
        default=None,
        help="Optional target pixel coordinate X,Y to move & click via D6-2 mouse_helper",
    )
    parser.add_argument(
        "--click-button",
        choices=("left", "right"),
        default="left",
        help="Mouse button for --click (default: left)",
    )
    parser.add_argument(
        "--diff-mode",
        choices=("framebuffer", "tvram"),
        default="framebuffer",
        help="Fallback diff mode if RAM mouse scan finds no candidates (default: framebuffer)",
    )
    parser.add_argument(
        "--bp-int21-ah",
        type=lambda s: int(s, 16) & 0xFF,
        default=None,
        help="Optional INT 21h AH breakpoint in hex (e.g. 3d for file open, 4b for EXEC)",
    )
    parser.add_argument(
        "--bp-exec",
        type=_parse_seg_off,
        default=None,
        help="Optional execution breakpoint CS:IP in hex (e.g. 1000:0100)",
    )
    parser.add_argument(
        "--bp-watch",
        type=lambda s: int(s, 0),
        default=None,
        help="Optional physical address write watchpoint (e.g. 0x000800)",
    )
    parser.add_argument(
        "--wait-timeout",
        type=float,
        default=120.0,
        help="Seconds to wait for Pause or BP hit in FreeRun mode (default: 120.0)",
    )
    parser.add_argument(
        "--non-interactive",
        action="store_true",
        help="Exit right after inspecting the first Pause/BP hit instead of opening the REPL",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
    mouse_reader: CoordReader | None = None

    with QuteBee.launch_gui(
        args.config,
        paused=True,
        disk_readonly=True,
        skip_sf2=True,
    ) as emu:
        print(f"Connected to GUI IPC at {emu.endpoint}", flush=True)
        emu.set_preview_throttle(every_n_frames=4)

        # 1. Automated navigation to target scene
        if args.fast_forward > 0:
            print(f"[1/4] Fast-forwarding {args.fast_forward} frames...", flush=True)
            emu.step_frames(args.fast_forward, render=True)

        if args.wait_text:
            print(f"[1/4] Waiting for text {args.wait_text!r}...", flush=True)
            emu.wait_for_text(args.wait_text, timeout_frames=3600, render=True)

        if args.type_text:
            decoded = args.type_text.replace("\\r", "\r").replace("\\n", "\n")
            print(f"[1/4] Typing {decoded!r}...", flush=True)
            emu.type_text(decoded, hold_frames=2, interval_frames=2, render=True)

        if args.click is not None:
            tx, ty = args.click
            mouse_reader, reader_desc = _acquire_mouse_reader(emu, diff_mode=args.diff_mode)
            print(f"[2/4] Moving & clicking ({tx:.0f}, {ty:.0f}) using {reader_desc}...", flush=True)
            btn = MouseButton.LEFT if args.click_button == "left" else MouseButton.RIGHT
            res = click_at(
                emu,
                tx,
                ty,
                read_pos=mouse_reader,
                button=btn,
                tolerance=4.0,
                render=True,
                require_converged=False,
            )
            print(
                f"      Click done (converged={res.converged}, final={res.final_pos}, "
                f"iters={res.iterations}).",
                flush=True,
            )

        # 2. Register requested breakpoints before handing off to live FreeRun
        bp_int21: int | None = None
        if args.bp_int21_ah is not None:
            bp_int21 = emu.breakpoints.add_soft_int(0x21, ah=args.bp_int21_ah)
            print(f"[3/4] Registered INT 21h AH={args.bp_int21_ah:02X}h BP #{bp_int21}")
        if args.bp_exec is not None:
            cs, ip = args.bp_exec
            bp_ex = emu.breakpoints.add_exec(cs, ip)
            print(f"[3/4] Registered Exec BP #{bp_ex} @ {cs:04X}:{ip:04X}")
        if args.bp_watch is not None:
            bp_wp = emu.breakpoints.add_watchpoint(args.bp_watch, access=AccessKind.WRITE)
            print(f"[3/4] Registered Write Watchpoint #{bp_wp} @ 0x{args.bp_watch:06X}")

        # 3. Hand off to human in live FreeRun & inspect on Pause/BP
        try:
            while True:
                print(
                    f"[4/4] GUI is running live. Interact manually or click Pause "
                    f"(timeout={args.wait_timeout:.0f}s)...",
                    flush=True,
                )
                emu.resume()
                try:
                    state = emu.wait_for_pause(timeout=args.wait_timeout)
                except QuteBeeTimeoutError:
                    print("Timed out waiting for Pause/BP. Shutting down GUI...")
                    break

                _print_stop_context(
                    emu,
                    mouse_reader=mouse_reader,
                    int21_bp_id=bp_int21,
                    last_stop_reason=state.last_stop_reason,
                    last_break_id=state.last_break_id,
                )

                if args.non_interactive:
                    break

                # Compact inspection REPL while GUI remains paused on latest frame
                while True:
                    cmd = input("\n[r=resume, s=step, o=step-over, f=frame, d=disasm, m SEG:OFF LEN, q=quit]> ").strip()
                    if not cmd or cmd == "r":
                        break
                    if cmd == "q":
                        return 0
                    if cmd == "s":
                        r = emu.step_instruction()
                        _print_stop_context(
                            emu,
                            mouse_reader=mouse_reader,
                            int21_bp_id=bp_int21,
                            last_stop_reason=r.stop_reason,
                            last_break_id=r.break_id,
                        )
                    elif cmd == "o":
                        r = emu.step_over()
                        _print_stop_context(
                            emu,
                            mouse_reader=mouse_reader,
                            int21_bp_id=bp_int21,
                            last_stop_reason=r.stop_reason,
                            last_break_id=r.break_id,
                        )
                    elif cmd == "f":
                        m = emu.step_frame(render=True)
                        _print_stop_context(
                            emu,
                            mouse_reader=mouse_reader,
                            int21_bp_id=bp_int21,
                            last_stop_reason=m.stop_reason,
                            last_break_id=m.break_id,
                        )
                    elif cmd == "d":
                        for line in emu.disassemble(count=12):
                            print(f"  {line}")
                    elif cmd.startswith("m "):
                        parts = cmd.split()
                        if len(parts) >= 2 and ":" in parts[1]:
                            seg, off = _parse_seg_off(parts[1])
                            length = int(parts[2], 0) if len(parts) >= 3 else 64
                            print(emu.mem.dump_hex(seg, off, length))
                        else:
                            print("Usage: m SEG:OFF [LEN]")
                    else:
                        print("Unknown command. Use: r, s, o, f, d, m SEG:OFF LEN, q")
        except (QuteBeeIoError, KeyboardInterrupt, EOFError):
            print("\nExiting GUI handoff session...")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())