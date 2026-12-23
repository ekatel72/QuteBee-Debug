# SPDX-License-Identifier: GPL-2.0-or-later
"""D6 Recipe 03: Reverse-engineer memory/VRAM writers (with D6-2 auto mouse-pointer discovery).

Modes:
  1. Direct physical address / range watchpoint:
     PYTHONPATH=python python3 python/examples/03_memory_watch_reverse.py config.toml \\
         --addr 0xA0000 --length 160 --fast-forward 60
  2. Pattern search (Shift-JIS text or hex bytes) -> auto watchpoint on first hit:
     PYTHONPATH=python python3 python/examples/03_memory_watch_reverse.py config.toml \\
         --search-text "SCORE" --fast-forward 180
  3. Automatic PC-98 bus mouse coordinate reverse-engineering (uses D6-2 mouse_helper):
     PYTHONPATH=python python3 python/examples/03_memory_watch_reverse.py config.toml \\
         --auto-mouse --fast-forward 180
"""
from __future__ import annotations

import argparse
from collections import deque
from dataclasses import dataclass
from pathlib import Path

from qutebee_debug import (
    AccessKind,
    BaseSession,
    DisasmLine,
    GuiSession,
    QuteBee,
    StopReason,
    TraceFlags,
    find_mouse_xy_addresses,
    trace_mouse_port_readers,
)


@dataclass(frozen=True, slots=True)
class WatchHitReport:
    hit_index: int
    frame: int
    writer_cs: int
    writer_ip: int
    writer_phys: int
    next_cs: int
    next_ip: int
    regs: dict[str, int]
    mem_after: bytes
    disasm: list[DisasmLine]
    recent_exec: list[tuple[int, int, int]]  # (cs, ip, opcode)


def watch_memory_writers(
    emu: BaseSession,
    start_phys: int,
    end_phys: int,
    *,
    max_hits: int = 5,
    max_frames_per_hit: int = 120,
    disasm_count: int = 10,
    recent_trace_count: int = 6,
    trigger_mouse_delta: tuple[int, int] | None = None,
    verbose: bool = True,
) -> list[WatchHitReport]:
    """Attaches a memory write watchpoint on `[start_phys..=end_phys]` and records writer code."""
    prev_trace = emu.trace.stats()
    wp_id = emu.breakpoints.add_watchpoint(
        start_phys,
        end_phys,
        access=AccessKind.WRITE,
        include_fetch=False,
    )
    reports: list[WatchHitReport] = []
    dump_len = min(32, max(1, end_phys - start_phys + 1))

    try:
        emu.trace.configure(prev_trace.flags | TraceFlags.EXEC, max(prev_trace.capacity, 512))
        emu.trace.clear()

        for hit_idx in range(1, max(1, int(max_hits)) + 1):
            if trigger_mouse_delta is not None:
                dx, dy = trigger_mouse_delta
                emu.push_mouse_move(dx, dy)

            res = emu.run_until_break(max_frames=max(1, int(max_frames_per_hit)), render=False)
            if res.stop_reason != StopReason.OBSERVER_BREAK or res.break_id != wp_id:
                if verbose and not reports:
                    print(
                        f"No write to [0x{start_phys:06X}..=0x{end_phys:06X}] within "
                        f"{max_frames_per_hit} frames (stop_reason={res.stop_reason.name})."
                    )
                break

            snap = emu.snapshot()
            regs_dict = emu.regs.as_dict()
            keep = max(1, int(recent_trace_count))
            recent_buf = deque(maxlen=keep)
            while True:
                batch = emu.trace.drain_exec(4096)
                if not batch:
                    break
                recent_buf.extend(batch)
            exec_entries = list(recent_buf)

            # Because memory events are evaluated at instruction completion, the last EXEC trace
            # entry identifies the exact instruction that wrote to memory.
            if exec_entries:
                writer = exec_entries[-1]
                w_cs, w_ip, w_phys = writer.cs, writer.ip, writer.phys_pc
                recent = [(e.cs, e.ip, e.opcode) for e in exec_entries]
            else:
                w_cs, w_ip, w_phys = regs_dict["cs"], regs_dict["ip"], regs_dict["phys_pc"]
                recent = []

            disasm = emu.disassemble(w_cs, w_ip, count=max(1, int(disasm_count)))
            mem_after = emu.mem.read_phys(start_phys, dump_len)

            rep = WatchHitReport(
                hit_index=hit_idx,
                frame=int(snap.frame_number),
                writer_cs=w_cs,
                writer_ip=w_ip,
                writer_phys=w_phys,
                next_cs=regs_dict["cs"],
                next_ip=regs_dict["ip"],
                regs=regs_dict,
                mem_after=mem_after,
                disasm=disasm,
                recent_exec=recent,
            )
            reports.append(rep)

            if verbose:
                print(
                    f"\n=== Write Hit #{rep.hit_index} @ frame {rep.frame} "
                    f"(watch 0x{start_phys:06X}..=0x{end_phys:06X}) ==="
                )
                print(
                    f"Writer PC : {rep.writer_cs:04X}:{rep.writer_ip:04X} "
                    f"(phys 0x{rep.writer_phys:06X}) -> next {rep.next_cs:04X}:{rep.next_ip:04X}"
                )
                print(
                    f"Registers : AX={regs_dict['ax']:04X} BX={regs_dict['bx']:04X} "
                    f"CX={regs_dict['cx']:04X} DX={regs_dict['dx']:04X} "
                    f"SI={regs_dict['si']:04X} DI={regs_dict['di']:04X} "
                    f"DS={regs_dict['ds']:04X} ES={regs_dict['es']:04X}"
                )
                print(f"Memory @ 0x{start_phys:06X}: {mem_after.hex(' ').upper()}")
                if recent:
                    trail = " -> ".join(f"{c:04X}:{i:04X}({op:02X})" for c, i, op in recent)
                    print(f"Recent PCs: {trail}")
                print("Disassembly from writer PC:")
                for line in disasm:
                    print(f"  {line}")
    finally:
        emu.breakpoints.remove(wp_id)
        emu.trace.configure(prev_trace.flags, prev_trace.capacity)

    return reports


def reverse_mouse_writer(
    emu: BaseSession,
    *,
    ram_start: int = 0x000400,
    ram_end: int = 0x0A0000,
    max_hits: int = 4,
    settle_frames: int = 4,
    verbose: bool = True,
) -> list[WatchHitReport]:
    """Uses D6-2 `find_mouse_xy_addresses` to locate mouse `(x, y)` RAM and reverse-engineer its writer.

    Falls back automatically to `trace_mouse_port_readers` (port `0x7FD9` I/O Read BP) when no
    plain RAM coordinate pair is detected.
    """
    if verbose:
        print(
            f"[Auto-Mouse] Running differential RAM scan [0x{ram_start:06X}..0x{ram_end:06X})..."
        )
    cands = find_mouse_xy_addresses(
        emu,
        ram_start=ram_start,
        ram_end=ram_end,
        settle_frames=settle_frames,
        restore_position=True,
    )
    if not cands:
        if verbose:
            print(
                "[Auto-Mouse] No plain RAM (x, y) candidates found. "
                "Falling back to port 0x7FD9 I/O Read BP..."
            )
        hits = trace_mouse_port_readers(emu, max_hits=max_hits, disasm_count=10)
        if verbose:
            if not hits:
                print("[Auto-Mouse] No guest code read port 0x7FD9 during probe window.")
            for idx, h in enumerate(hits, start=1):
                print(
                    f"\n--- Port 0x{h.port:04X} Reader #{idx} @ "
                    f"{h.cs:04X}:{h.ip:04X} (phys 0x{h.phys_pc:06X}, frame {h.frame_number}) ---"
                )
                for line in h.disasm:
                    print(f"  {line}")
        return []

    top = cands[0]
    if verbose:
        print(f"[Auto-Mouse] Found {len(cands)} candidate(s). Top match:")
        for i, c in enumerate(cands[:5], start=1):
            print(
                f"  #{i}: X=0x{c.x_addr:06X} Y=0x{c.y_addr:06X} width={c.width}B "
                f"scale=({c.scale_x:.2f}, {c.scale_y:.2f}) last=({c.last_x}, {c.last_y}) "
                f"score={c.score:.1f}"
            )

    watch_start = min(top.x_addr, top.y_addr)
    watch_end = max(top.x_addr, top.y_addr) + top.width - 1
    return watch_memory_writers(
        emu,
        watch_start,
        watch_end,
        max_hits=max_hits,
        max_frames_per_hit=30,
        trigger_mouse_delta=(12, 8),
        verbose=verbose,
    )


def _parse_int_auto(text: str) -> int:
    return int(text.strip(), 0)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Locate 16-bit writer code (CS:IP + disassembly) for a RAM/VRAM address or mouse X/Y."
    )
    parser.add_argument("config", type=Path, help="Path to QuteBee config.toml")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument(
        "--addr",
        type=_parse_int_auto,
        help="Start physical address to watch (e.g. 0xA0000 or 0x000800)",
    )
    group.add_argument(
        "--search-text",
        type=str,
        help="Search CP932/Shift-JIS string in RAM and watch the first match",
    )
    group.add_argument(
        "--search-hex",
        type=str,
        help="Search hex byte pattern (e.g. '34 12 78 56') in RAM and watch the first match",
    )
    group.add_argument(
        "--auto-mouse",
        action="store_true",
        help="Auto-discover guest mouse (x, y) RAM via D6-2 mouse_helper and watch its writer",
    )
    parser.add_argument(
        "--length",
        type=int,
        default=2,
        help="Byte length to watch with --addr (default: 2)",
    )
    parser.add_argument(
        "--fast-forward",
        type=int,
        default=60,
        help="Frames to fast-forward before searching / installing watchpoint (default: 60)",
    )
    parser.add_argument(
        "--max-hits",
        type=int,
        default=5,
        help="Maximum write hits to capture (default: 5)",
    )
    parser.add_argument(
        "--max-frames",
        type=int,
        default=180,
        help="Max frames to wait per write hit (default: 180)",
    )
    parser.add_argument(
        "--gui",
        action="store_true",
        help="Run with QuteBee GUI window via IPC instead of headless FFI",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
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
        if args.fast_forward > 0:
            print(f"Fast-forwarding {args.fast_forward} frames...")
            emu.step_frames(args.fast_forward, render=args.gui)

        if args.auto_mouse:
            reverse_mouse_writer(emu, max_hits=args.max_hits, verbose=True)
            return 0

        if args.addr is not None:
            start_phys = args.addr
            end_phys = start_phys + max(1, args.length) - 1
        elif args.search_text is not None:
            hits = emu.mem.search(args.search_text, start_phys=0x000000, end_phys=0x0A0000)
            if not hits:
                print(f"Pattern {args.search_text!r} not found in 640KB RAM.")
                return 1
            start_phys = hits[0]
            end_phys = start_phys + len(args.search_text.encode("cp932")) - 1
            print(f"Found {len(hits)} hit(s) for {args.search_text!r}; watching first @ 0x{start_phys:06X}")
        else:
            raw = bytes.fromhex(args.search_hex)
            hits = emu.mem.search(raw, start_phys=0x000000, end_phys=0x0A0000)
            if not hits:
                print(f"Hex pattern {raw.hex(' ').upper()} not found in 640KB RAM.")
                return 1
            start_phys = hits[0]
            end_phys = start_phys + len(raw) - 1
            print(f"Found {len(hits)} hit(s); watching first @ 0x{start_phys:06X}")

        watch_memory_writers(
            emu,
            start_phys,
            end_phys,
            max_hits=args.max_hits,
            max_frames_per_hit=args.max_frames,
            verbose=True,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
