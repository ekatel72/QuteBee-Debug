# SPDX-License-Identifier: GPL-2.0-or-later
"""D5 GUI handoff workflow example: trace consecutive MS-DOS file loads and auto-exit.

Usage:
    PYTHONPATH=python python3 python/examples/d5_gui_handoff.py <path/to/config.toml>
    PYTHONPATH=python python3 python/examples/d5_gui_handoff.py <path/to/config.toml> --idle-timeout 3.0
"""
from __future__ import annotations

import argparse
from pathlib import Path

from qutebee_debug import (
    GuiSession,
    QuteBee,
    QuteBeeIoError,
    QuteBeeTimeoutError,
    StopReason,
)


def _record_file_event(
    emu: GuiSession,
    bp_map: dict[int, tuple[str, int, str]],
    break_id: int,
    frame_number: int,
    cs: int,
    ip: int,
    index: int,
    show_disasm: bool,
) -> tuple[int, str, str]:
    label, ah, ptr_reg = bp_map[break_id]
    regs = emu.regs
    off = regs.si if ptr_reg == "si" else regs.dx
    fname = emu.mem.read_cstr(regs.ds, off, encoding="cp932")
    print(
        f"[{index:3d}] frame={frame_number:6d}  {label:<8} "
        f"(INT 21h/{ah:02X}h AL={regs.al:02X}h)  {fname!r}  @ {cs:04X}:{ip:04X}",
        flush=True,
    )
    if show_disasm:
        for line in emu.disassemble(count=5):
            print(f"      {line}")
    return (frame_number, label, fname)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "Launch QuteBee GUI, trace consecutive MS-DOS file opens/executions "
            "(INT 21h AH=3Dh/4Bh/6Ch), and automatically shut down once loading goes idle."
        )
    )
    parser.add_argument("config", type=Path, help="Path to QuteBee config.toml")
    parser.add_argument(
        "--fast-forward",
        type=int,
        default=120,
        help="Initial frames to fast-forward before switching to live FreeRun (default: 120)",
    )
    parser.add_argument(
        "--initial-timeout",
        type=float,
        default=30.0,
        help="Seconds to wait for the first file access before exiting (default: 30.0)",
    )
    parser.add_argument(
        "--idle-timeout",
        type=float,
        default=5.0,
        help="Seconds of inactivity after the last file access to treat loading as finished (default: 5.0)",
    )
    parser.add_argument(
        "--max-events",
        type=int,
        default=0,
        help="Stop after recording this many file events (0 = unlimited, default: 0)",
    )
    parser.add_argument(
        "--disasm",
        action="store_true",
        help="Print 5 lines of disassembly at each file access breakpoint",
    )
    return parser.parse_args()


def main() -> None:
    args = parse_args()
    events: list[tuple[int, str, str]] = []

    with QuteBee.launch_gui(
        args.config,
        paused=True,
        disk_readonly=True,
        skip_sf2=True,
    ) as emu:
        print(f"Connected to GUI IPC at {emu.endpoint}", flush=True)
        emu.set_preview_throttle(every_n_frames=4)

        # Register INT 21h file-loading breakpoints BEFORE fast-forward so nothing is missed:
        #   AH=3Dh: Open Existing File (DS:DX = ASCIIZ filename)
        #   AH=4Bh: EXEC Load/Execute Program (DS:DX = ASCIIZ filename)
        #   AH=6Ch: Extended Open/Create (DOS 4+, DS:SI = ASCIIZ filename)
        bp_open = emu.breakpoints.add_soft_int(0x21, ah=0x3D)
        bp_exec = emu.breakpoints.add_soft_int(0x21, ah=0x4B)
        bp_ext_open = emu.breakpoints.add_soft_int(0x21, ah=0x6C)
        bp_map: dict[int, tuple[str, int, str]] = {
            bp_open: ("OPEN", 0x3D, "dx"),
            bp_exec: ("EXEC", 0x4B, "dx"),
            bp_ext_open: ("EXT_OPEN", 0x6C, "si"),
        }

        # 1. Optional fast-forward of early boot (stops early if a file BP hits)
        if args.fast_forward > 0:
            meta = emu.step_frames(args.fast_forward, render=True)
            if (
                meta.stop_reason == StopReason.OBSERVER_BREAK
                and meta.break_id in bp_map
            ):
                regs = emu.regs
                events.append(
                    _record_file_event(
                        emu,
                        bp_map,
                        meta.break_id,
                        meta.frame_number,
                        regs.cs,
                        regs.ip,
                        len(events) + 1,
                        args.disasm,
                    )
                )

        print(
            f"Tracing MS-DOS file loads in live FreeRun "
            f"(initial_timeout={args.initial_timeout:.1f}s, idle_timeout={args.idle_timeout:.1f}s)...",
            flush=True,
        )

        # 2. Continuously resume and record every file load until idle timeout or manual pause
        try:
            while True:
                if args.max_events > 0 and len(events) >= args.max_events:
                    print(
                        f"Reached --max-events={args.max_events}. Shutting down emulator...",
                        flush=True,
                    )
                    break

                emu.resume()
                wait_sec = args.idle_timeout if events else args.initial_timeout
                try:
                    state = emu.wait_for_pause(timeout=wait_sec)
                except QuteBeeTimeoutError:
                    if events:
                        print(
                            f"No further file accesses for {args.idle_timeout:.1f}s. "
                            "All files appear loaded; shutting down emulator...",
                            flush=True,
                        )
                    else:
                        print(
                            f"No file access observed within {args.initial_timeout:.1f}s. "
                            "Shutting down emulator...",
                            flush=True,
                        )
                    break

                if (
                    state.last_stop_reason == StopReason.OBSERVER_BREAK
                    and state.last_break_id in bp_map
                ):
                    events.append(
                        _record_file_event(
                            emu,
                            bp_map,
                            state.last_break_id,
                            state.frame_number,
                            state.cs,
                            state.ip,
                            len(events) + 1,
                            args.disasm,
                        )
                    )
                else:
                    print(
                        f"Stopped (mode={state.mode.name}, reason={state.last_stop_reason.name}, "
                        f"PC={state.cs:04X}:{state.ip:04X}). Shutting down emulator...",
                        flush=True,
                    )
                    break
        except QuteBeeIoError:
            print("GUI connection closed.", flush=True)
        except KeyboardInterrupt:
            print("\nInterrupted by user. Shutting down emulator...", flush=True)

    # `with` block exit sends OP_SHUTDOWN and cleanly closes the GUI process.
    print(f"\n=== Summary: {len(events)} file load event(s) ===")
    for idx, (frame_no, label, fname) in enumerate(events, start=1):
        print(f"  {idx:3d}. [frame {frame_no:6d}] {label:<8} {fname}")


if __name__ == "__main__":
    main()
