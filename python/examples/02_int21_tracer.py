# SPDX-License-Identifier: GPL-2.0-or-later
"""D6 Recipe 02: PC-98 INT 21h (MS-DOS) & INT 18h (BIOS) call tracer with argument decoding.

Usage:
    PYTHONPATH=python python3 python/examples/02_int21_tracer.py config.toml
    PYTHONPATH=python python3 python/examples/02_int21_tracer.py config.toml \\
        --int21-ah 09,3c,3d,41,4b,4c,6c --include-int18 --frames 600 --jsonl int_log.jsonl
    PYTHONPATH=python python3 python/examples/02_int21_tracer.py config.toml --all-int21 --max-events 200
"""
from __future__ import annotations

import argparse
import json
from dataclasses import asdict, dataclass
from pathlib import Path

from qutebee_debug import BaseSession, GuiSession, QuteBee, StopReason

INT21_NAMES: dict[int, str] = {
    0x09: "PRINT_STR($)",
    0x0E: "SELECT_DRIVE",
    0x19: "GET_DRIVE",
    0x25: "SET_INT_VEC",
    0x30: "GET_DOS_VER",
    0x35: "GET_INT_VEC",
    0x3B: "CHDIR",
    0x3C: "CREATE_FILE",
    0x3D: "OPEN_FILE",
    0x3E: "CLOSE_FILE",
    0x3F: "READ_FILE",
    0x40: "WRITE_FILE",
    0x41: "DELETE_FILE",
    0x43: "CHMOD_FILE",
    0x48: "ALLOC_MEM",
    0x49: "FREE_MEM",
    0x4A: "RESIZE_MEM",
    0x4B: "EXEC_PROG",
    0x4C: "EXIT_PROG",
    0x4E: "FIND_FIRST",
    0x6C: "EXT_OPEN",
}

INT18_NAMES: dict[int, str] = {
    0x00: "KBD_READ",
    0x01: "KBD_SENSE",
    0x02: "KBD_SHIFT_STS",
    0x03: "KBD_INIT",
    0x04: "KBD_KEY_GROUP",
    0x0A: "CRT_SET_MODE",
    0x0C: "TEXT_DISP_ON",
    0x0D: "TEXT_DISP_OFF",
    0x0E: "TEXT_CURSOR_AREA",
    0x10: "TEXT_CURSOR_ON",
    0x11: "TEXT_CURSOR_OFF",
    0x13: "TEXT_CURSOR_POS",
    0x16: "TEXT_VRAM_FILL",
    0x40: "GRAPH_DISP_ON",
    0x41: "GRAPH_DISP_OFF",
    0x42: "GRAPH_SET_AREA",
}

# INT 21h functions taking a CP932 ASCIIZ path in DS:DX
_INT21_ASCIIZ_DX = {0x3B, 0x3C, 0x3D, 0x41, 0x43, 0x4B, 0x4E}


@dataclass(frozen=True, slots=True)
class IntCallRecord:
    seq: int
    frame: int
    cycles: int
    int_num: int
    name: str
    caller_cs: int
    caller_ip: int
    ax: int
    bx: int
    cx: int
    dx: int
    ds: int
    es: int
    si: int
    di: int
    detail: str


def _peek_caller_cs_ip(emu: BaseSession) -> tuple[int, int]:
    """Reads return `CS:IP` pushed on `SS:SP` by the `INT` instruction."""
    regs = emu.regs
    ret_ip = emu.mem.read_u16(regs.ss, regs.sp)
    ret_cs = emu.mem.read_u16(regs.ss, (regs.sp + 2) & 0xFFFF)
    return ret_cs, ret_ip


def _decode_int_detail(emu: BaseSession, int_num: int) -> tuple[str, str]:
    regs = emu.regs
    ah = regs.ah
    al = regs.al

    if int_num == 0x21:
        name = INT21_NAMES.get(ah, f"DOS_AH_{ah:02X}h")
        if ah in _INT21_ASCIIZ_DX:
            s = emu.mem.read_cstr(regs.ds, regs.dx, encoding="cp932")
            return name, f"DS:DX={regs.ds:04X}:{regs.dx:04X} {s!r}"
        if ah == 0x6C:
            s = emu.mem.read_cstr(regs.ds, regs.si, encoding="cp932")
            return name, f"DS:SI={regs.ds:04X}:{regs.si:04X} {s!r} mode={regs.bx:04X}"
        if ah == 0x09:
            s = emu.mem.read_dos_str(regs.ds, regs.dx, encoding="cp932", max_len=128)
            return name, f"DS:DX={regs.ds:04X}:{regs.dx:04X} {s!r}"
        if ah in (0x25, 0x35):
            return name, f"vec=INT {al:02X}h DS:DX={regs.ds:04X}:{regs.dx:04X}"
        if ah in (0x3E, 0x3F, 0x40):
            return name, f"handle={regs.bx} count={regs.cx} buf={regs.ds:04X}:{regs.dx:04X}"
        if ah == 0x4C:
            return name, f"exit_code={al}"
        return name, f"DS:DX={regs.ds:04X}:{regs.dx:04X}"

    if int_num == 0x18:
        name = INT18_NAMES.get(ah, f"BIOS18_AH_{ah:02X}h")
        if ah == 0x13:
            return name, f"cursor_vram_off={regs.dx:04X}"
        if ah in (0x0A, 0x42):
            return name, f"AL={al:02X}h CH={regs.ch:02X}h"
        return name, f"AX={regs.ax:04X} BX={regs.bx:04X} CX={regs.cx:04X} DX={regs.dx:04X}"

    return f"INT_{int_num:02X}h", f"AX={regs.ax:04X}"


def trace_interrupts(
    emu: BaseSession,
    *,
    int21_ah_filters: list[int] | None = None,
    all_int21: bool = False,
    include_int18: bool = False,
    int18_ah_filters: list[int] | None = None,
    max_frames: int = 900,
    max_events: int = 200,
    fast_forward_frames: int = 0,
    verbose: bool = True,
) -> list[IntCallRecord]:
    """Traces matching `INT 21h` / `INT 18h` calls on an active `BaseSession`."""
    if fast_forward_frames > 0:
        emu.step_frames(fast_forward_frames, render=False)

    bp_to_int: dict[int, int] = {}
    if all_int21:
        bp_to_int[emu.breakpoints.add_soft_int(0x21)] = 0x21
    else:
        for ah in (int21_ah_filters if int21_ah_filters is not None else [0x09, 0x3C, 0x3D, 0x41, 0x4B, 0x4C, 0x6C]):
            bp_to_int[emu.breakpoints.add_soft_int(0x21, ah=ah)] = 0x21

    if include_int18:
        if int18_ah_filters:
            for ah in int18_ah_filters:
                bp_to_int[emu.breakpoints.add_soft_int(0x18, ah=ah)] = 0x18
        else:
            bp_to_int[emu.breakpoints.add_soft_int(0x18)] = 0x18

    records: list[IntCallRecord] = []
    start_frame = int(emu.snapshot().frame_number)

    try:
        while len(records) < max_events:
            cur_frame = int(emu.snapshot().frame_number)
            remaining = max_frames - (cur_frame - start_frame)
            if remaining <= 0:
                break

            res = emu.run_until_break(max_frames=remaining, render=False)
            if res.stop_reason != StopReason.OBSERVER_BREAK or res.break_id not in bp_to_int:
                break

            int_num = bp_to_int[res.break_id]
            snap = emu.snapshot()
            regs = emu.regs
            caller_cs, caller_ip = _peek_caller_cs_ip(emu)
            name, detail = _decode_int_detail(emu, int_num)

            rec = IntCallRecord(
                seq=len(records) + 1,
                frame=int(snap.frame_number),
                cycles=int(snap.total_cycles),
                int_num=int_num,
                name=name,
                caller_cs=caller_cs,
                caller_ip=caller_ip,
                ax=regs.ax,
                bx=regs.bx,
                cx=regs.cx,
                dx=regs.dx,
                ds=regs.ds,
                es=regs.es,
                si=regs.si,
                di=regs.di,
                detail=detail,
            )
            records.append(rec)

            if verbose:
                print(
                    f"[{rec.seq:4d}] f={rec.frame:5d} INT {rec.int_num:02X}h "
                    f"{rec.name:<15} from {rec.caller_cs:04X}:{rec.caller_ip:04X} | "
                    f"AX={rec.ax:04X} BX={rec.bx:04X} CX={rec.cx:04X} DX={rec.dx:04X} | "
                    f"{rec.detail}",
                    flush=True,
                )
    finally:
        for bp_id in bp_to_int:
            emu.breakpoints.remove(bp_id)

    return records


def _parse_hex_list(csv_text: str) -> list[int]:
    out: list[int] = []
    for tok in csv_text.split(","):
        s = tok.strip()
        if not s:
            continue
        out.append(int(s, 16) & 0xFF)
    return out


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Trace PC-98 INT 21h (MS-DOS) and INT 18h (BIOS) calls with arguments."
    )
    parser.add_argument("config", type=Path, help="Path to QuteBee config.toml")
    parser.add_argument(
        "--int21-ah",
        default="09,3c,3d,41,4b,4c,6c",
        help="Comma-separated hex AH filters for INT 21h (default: 09,3c,3d,41,4b,4c,6c)",
    )
    parser.add_argument(
        "--all-int21",
        action="store_true",
        help="Trace ALL INT 21h calls (overrides --int21-ah)",
    )
    parser.add_argument(
        "--include-int18",
        action="store_true",
        help="Also trace PC-98 INT 18h (CRT/Keyboard BIOS) calls",
    )
    parser.add_argument(
        "--int18-ah",
        default="",
        help="Optional comma-separated hex AH filters for INT 18h (empty = all INT 18h)",
    )
    parser.add_argument(
        "--fast-forward",
        type=int,
        default=0,
        help="Frames to skip before enabling breakpoints (default: 0)",
    )
    parser.add_argument(
        "--frames",
        type=int,
        default=900,
        help="Maximum emulated frames to trace (default: 900)",
    )
    parser.add_argument(
        "--max-events",
        type=int,
        default=200,
        help="Maximum interrupt calls to capture (default: 200)",
    )
    parser.add_argument(
        "--jsonl",
        type=Path,
        default=None,
        help="Optional path to save captured records as JSON Lines (.jsonl)",
    )
    parser.add_argument(
        "--gui",
        action="store_true",
        help="Run with QuteBee GUI window via IPC instead of headless FFI",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
    int21_ah = _parse_hex_list(args.int21_ah)
    int18_ah = _parse_hex_list(args.int18_ah) if args.int18_ah.strip() else None

    session_ctx = (
        QuteBee.launch_gui(
            args.config,
            paused=True,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=True,
            disable_audio_synth=True,
        )
        if args.gui
        else QuteBee.headless(
            args.config,
            deterministic_rtc=(1995, 1, 1, 0, 0, 0),
            disk_readonly=True,
            skip_sf2=True,
            disable_audio_synth=True,
        )
    )

    with session_ctx as emu:
        if isinstance(emu, GuiSession):
            emu.set_preview_throttle(every_n_frames=6)
        records = trace_interrupts(
            emu,
            int21_ah_filters=int21_ah,
            all_int21=args.all_int21,
            include_int18=args.include_int18,
            int18_ah_filters=int18_ah,
            max_frames=args.frames,
            max_events=args.max_events,
            fast_forward_frames=args.fast_forward,
            verbose=True,
        )

    if args.jsonl is not None:
        args.jsonl.parent.mkdir(parents=True, exist_ok=True)
        with args.jsonl.open("w", encoding="utf-8") as fp:
            for rec in records:
                fp.write(json.dumps(asdict(rec), ensure_ascii=False) + "\n")
        print(f"Saved {len(records)} records -> {args.jsonl.resolve()}")
    else:
        print(f"\nCaptured {len(records)} interrupt event(s).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())