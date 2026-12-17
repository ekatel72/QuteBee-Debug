# SPDX-License-Identifier: GPL-2.0-or-later
"""PC-9801 bus mouse input, differential RAM pointer discovery, visual diff, and feedback control.

Works identically with both `HeadlessSession` (FFI) and `GuiSession` (IPC) via `BaseSession`.
NumPy is optional: when installed, RAM scanning and framebuffer diff use fast vectorized paths;
otherwise pure-Python stdlib fallbacks are used automatically.
"""
from __future__ import annotations

import math
import struct
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from typing import TYPE_CHECKING

from .errors import QuteBeeInvalidArgError, QuteBeeInvalidStateError, QuteBeeTimeoutError
from .input import MouseButton
from .types import AccessKind, DisasmLine, IoTargetFilter, StopReason, TraceFlags

if TYPE_CHECKING:
    from .session import BaseSession

# PC-9801 uPD8255 Bus Mouse I/O ports & hardware limits (`src-core/.../pc98_mouse.rs`)
PC98_MOUSE_PORT_A = 0x7FD9  # Port A: buttons (hi nibble, active-low) + latched counter nibble (lo)
PC98_MOUSE_PORT_B = 0x7FDB  # Port B
PC98_MOUSE_PORT_C = 0x7FDD  # Port C: bit7=HC latch, bit6=SXY, bit5=SHL, bit4=IRQ13 mask
PC98_MOUSE_PORT_CTRL = 0x7FDF  # uPD8255 control / BSR (write-only)
PC98_MOUSE_PORT_IRQRATE = 0xBFDB  # IRQ13 frequency divider (write-only)
PC98_MOUSE_IRQ = 13  # IRQ 13 = INT 15h
PC98_MOUSE_LATCH_LIMIT = 127  # Hardware counter clamps each HC latch to [-128, 127]

PC98_CONVENTIONAL_RAM_END = 0x0A0000  # 640 KiB
PC98_TVRAM_COLS = 80
PC98_TVRAM_ROWS = 25
PC98_TVRAM_CELL_W = 8
PC98_TVRAM_CELL_H = 16

CoordReader = Callable[["BaseSession"], tuple[float, float]]


@dataclass(frozen=True, slots=True)
class MouseCoordCandidate:
    """Candidate guest RAM physical address pair storing mouse `(x, y)` coordinates."""

    x_addr: int
    y_addr: int
    width: int
    signed: bool
    scale_x: float
    scale_y: float
    last_x: int
    last_y: int
    score: float

    @property
    def x_seg_off(self) -> tuple[int, int]:
        """Returns real-mode canonical `(seg, off)` for `x_addr`."""
        return ((self.x_addr >> 4) & 0xFFFF, self.x_addr & 0x000F)

    @property
    def y_seg_off(self) -> tuple[int, int]:
        """Returns real-mode canonical `(seg, off)` for `y_addr`."""
        return ((self.y_addr >> 4) & 0xFFFF, self.y_addr & 0x000F)


@dataclass(frozen=True, slots=True)
class CursorDiffResult:
    """Bounding box and representative positions of a cursor detected via micro-movement diff."""

    bbox: tuple[int, int, int, int]  # (x0, y0, x1, y1) inclusive
    center: tuple[float, float]
    anchor: tuple[int, int]  # (x0, y0) top-left corner (close to arrow tip when probing +dx/+dy)
    changed_pixels: int  # Pixel count for framebuffer, or changed cell count for tvram
    source: str  # "framebuffer" or "tvram"


@dataclass(frozen=True, slots=True)
class MouseMoveResult:
    """Outcome of feedback-controlled pointer convergence (`move_mouse_to` / `click_at`)."""

    converged: bool
    final_pos: tuple[float, float]
    target_pos: tuple[float, float]
    iterations: int
    total_dx_sent: int
    total_dy_sent: int


@dataclass(frozen=True, slots=True)
class MouseReaderHit:
    """Guest instruction site reading the PC-98 bus mouse I/O port (e.g. `0x7FD9`)."""

    cs: int
    ip: int
    phys_pc: int
    port: int
    frame_number: int
    disasm: list[DisasmLine]


# ---------------------------------------------------------------------------
# 1. Low-level chunked relative movement, homing, and clicking
# ---------------------------------------------------------------------------


def move_mouse_relative(
    emu: BaseSession,
    dx: int,
    dy: int,
    *,
    max_step: int = 48,
    settle_frames: int = 2,
    render: bool = False,
) -> None:
    """Sends a relative mouse displacement safely chunked for PC-98 uPD8255 `[-128, 127]` latches.

    Because the PC-9801 bus mouse hardware clamps each `HC` latch to signed 8-bit `[-128, 127]`,
    sending large displacements in a single frame can truncate motion. This helper splits
    `(dx, dy)` into steps bounded by `max_step` and advances `settle_frames` after each step.
    """
    step_limit = int(max_step)
    if step_limit < 1 or step_limit > PC98_MOUSE_LATCH_LIMIT:
        raise QuteBeeInvalidArgError(
            f"max_step must be in 1..={PC98_MOUSE_LATCH_LIMIT}, got {max_step}"
        )
    settle = int(settle_frames)
    if settle < 1:
        raise QuteBeeInvalidArgError(f"settle_frames must be >= 1, got {settle_frames}")

    rem_x = int(dx)
    rem_y = int(dy)
    if rem_x == 0 and rem_y == 0:
        return

    while rem_x != 0 or rem_y != 0:
        sx = max(-step_limit, min(step_limit, rem_x))
        sy = max(-step_limit, min(step_limit, rem_y))
        emu.push_mouse_move(sx, sy)
        emu.step_frames(settle, render=render)
        rem_x -= sx
        rem_y -= sy


def home_mouse_top_left(
    emu: BaseSession,
    *,
    sweeps: int = 12,
    step_dx: int = -64,
    step_dy: int = -64,
    settle_frames: int = 2,
    render: bool = False,
) -> None:
    """Drives the guest cursor reliably into the top-left `(0, 0)` corner via repeated sweeps."""
    if sweeps < 1:
        raise QuteBeeInvalidArgError(f"sweeps must be >= 1, got {sweeps}")
    if step_dx > 0 or step_dy > 0:
        raise QuteBeeInvalidArgError("step_dx and step_dy must be <= 0 for top-left homing")
    for _ in range(int(sweeps)):
        move_mouse_relative(
            emu,
            step_dx,
            step_dy,
            max_step=min(PC98_MOUSE_LATCH_LIMIT, max(abs(step_dx), abs(step_dy), 1)),
            settle_frames=settle_frames,
            render=render,
        )


def click_mouse(
    emu: BaseSession,
    button: MouseButton | str = MouseButton.LEFT,
    *,
    hold_frames: int = 3,
    release_frames: int = 3,
    clicks: int = 1,
    interval_frames: int = 4,
    render: bool = False,
) -> None:
    """Presses and releases a mouse button `clicks` times at the current cursor position."""
    if clicks < 1:
        raise QuteBeeInvalidArgError(f"clicks must be >= 1, got {clicks}")
    hold = max(1, int(hold_frames))
    release = max(1, int(release_frames))
    interval = max(0, int(interval_frames))

    for i in range(int(clicks)):
        emu.push_mouse_button(button, True)
        emu.step_frames(hold, render=render)
        emu.push_mouse_button(button, False)
        emu.step_frames(release, render=render)
        if i + 1 < clicks and interval > 0:
            emu.step_frames(interval, render=render)


# ---------------------------------------------------------------------------
# 2. Differential RAM scanner (`find_mouse_xy_addresses`)
# ---------------------------------------------------------------------------


def _try_import_numpy():
    try:
        import numpy as np  # type: ignore[import-not-found]

        return np
    except ImportError:
        return None


def _unpack_scalar(raw: bytes, width: int, signed: bool) -> int:
    if width == 1:
        fmt = "<b" if signed else "<B"
    elif width == 2:
        fmt = "<h" if signed else "<H"
    else:
        raise QuteBeeInvalidArgError(f"Unsupported coordinate width: {width} (expected 1 or 2)")
    return int(struct.unpack(fmt, raw)[0])


def _read_ram_values_at_offsets(
    buf: bytes, offsets: Sequence[int], width: int, signed: bool
) -> list[int]:
    if width == 1:
        if signed:
            return [b - 256 if b >= 128 else b for b in (buf[o] for o in offsets)]
        return [buf[o] for o in offsets]
    fmt = "<h" if signed else "<H"
    return [struct.unpack_from(fmt, buf, o)[0] for o in offsets]


def _scan_axis_candidates(
    ram_snaps: list[bytes],
    probes: Sequence[tuple[int, int]],
    *,
    axis: int,
    ram_start: int,
    width: int,
    signed: bool,
    value_bounds: tuple[int, int],
    allow_unaligned: bool,
) -> dict[int, tuple[float, float, int]]:
    """Finds candidate offsets for X (`axis=0`) or Y (`axis=1`).

    `ram_snaps` layout:
      - `ram_snaps[0]`: baseline before stability pass
      - `ram_snaps[1]`: baseline after idle stability pass (addresses changing between 0 and 1 are rejected)
      - `ram_snaps[2 + i]`: snapshot after `probes[i]`

    Returns `{phys_addr: (avg_scale, scale_spread, last_value)}`.
    """
    lo_bound, hi_bound = value_bounds
    stride = 1 if allow_unaligned else width
    n_bytes = len(ram_snaps[0])
    if n_bytes < width:
        return {}

    np = _try_import_numpy()
    if np is not None:
        return _scan_axis_candidates_numpy(
            np,
            ram_snaps,
            probes,
            axis=axis,
            ram_start=ram_start,
            width=width,
            signed=signed,
            lo_bound=lo_bound,
            hi_bound=hi_bound,
            stride=stride,
        )

    # Pure-Python fallback (keeps memory low by pruning on the first active probe)
    max_off = n_bytes - width
    snap0 = ram_snaps[0]
    snap1 = ram_snaps[1]

    # Identify first probe where this axis moves so we prune 99.9% of RAM immediately
    first_active_idx = next((i for i, p in enumerate(probes) if p[axis] != 0), None)
    if first_active_idx is None:
        return {}

    fmt = ("<b" if signed else "<B") if width == 1 else ("<h" if signed else "<H")
    prev_active = ram_snaps[1 + first_active_idx]
    curr_active = ram_snaps[2 + first_active_idx]
    first_d = probes[first_active_idx][axis]
    max_abs_first = max(abs(first_d) * 8, 64)

    offsets: list[int] = []
    for off in range(0, max_off + 1, stride):
        # Skip addresses whose bytes changed during the idle stability pass
        if snap0[off : off + width] != snap1[off : off + width]:
            continue
        # Quick byte equality check before unpacking
        if prev_active[off : off + width] == curr_active[off : off + width]:
            continue
        v_prev = struct.unpack_from(fmt, prev_active, off)[0]
        v_curr = struct.unpack_from(fmt, curr_active, off)[0]
        dv = v_curr - v_prev
        if dv * first_d <= 0 or abs(dv) > max_abs_first:
            continue
        if not (lo_bound <= v_prev <= hi_bound and lo_bound <= v_curr <= hi_bound):
            continue
        offsets.append(off)

    if not offsets:
        return {}

    results: dict[int, tuple[float, float, int]] = {}
    for off in offsets:
        ok = True
        ratios: list[float] = []
        last_val = struct.unpack_from(fmt, ram_snaps[-1], off)[0]
        for i, (dx, dy) in enumerate(probes):
            d_axis = dx if axis == 0 else dy
            d_other = dy if axis == 0 else dx
            v_before = struct.unpack_from(fmt, ram_snaps[1 + i], off)[0]
            v_after = struct.unpack_from(fmt, ram_snaps[2 + i], off)[0]
            if not (lo_bound <= v_before <= hi_bound and lo_bound <= v_after <= hi_bound):
                ok = False
                break
            dv = v_after - v_before
            if d_axis == 0 and d_other != 0:
                if dv != 0:
                    ok = False
                    break
            elif d_axis != 0:
                if dv * d_axis <= 0 or abs(dv) > max(abs(d_axis) * 8, 64):
                    ok = False
                    break
                ratios.append(dv / float(d_axis))
        if ok and ratios:
            avg = sum(ratios) / len(ratios)
            spread = max(ratios) - min(ratios)
            results[ram_start + off] = (avg, spread, last_val)
    return results


def _scan_axis_candidates_numpy(
    np,
    ram_snaps: list[bytes],
    probes: Sequence[tuple[int, int]],
    *,
    axis: int,
    ram_start: int,
    width: int,
    signed: bool,
    lo_bound: int,
    hi_bound: int,
    stride: int,
) -> dict[int, tuple[float, float, int]]:
    dtype = (np.int8 if signed else np.uint8) if width == 1 else (np.dtype("<i2") if signed else np.dtype("<u2"))
    results: dict[int, tuple[float, float, int]] = {}

    phases = [0] if (width == 1 or stride == width) else [0, 1]
    for phase in phases:
        n_items = (len(ram_snaps[0]) - phase) // width
        if n_items <= 0:
            continue
        views = [
            np.frombuffer(snap, dtype=dtype, count=n_items, offset=phase).astype(np.int32)
            for snap in ram_snaps
        ]
        # 1. Stability filter: reject counters/timers that changed during idle frames
        mask = views[0] == views[1]
        mask &= (views[1] >= lo_bound) & (views[1] <= hi_bound)

        active_indices: list[int] = []
        for i, (dx, dy) in enumerate(probes):
            v_before = views[1 + i]
            v_after = views[2 + i]
            mask &= (v_after >= lo_bound) & (v_after <= hi_bound)
            dv = v_after - v_before
            d_axis = dx if axis == 0 else dy
            d_other = dy if axis == 0 else dx
            if d_axis == 0 and d_other != 0:
                mask &= dv == 0
            elif d_axis != 0:
                max_dv = max(abs(d_axis) * 8, 64)
                if d_axis > 0:
                    mask &= (dv > 0) & (dv <= max_dv)
                else:
                    mask &= (dv < 0) & (dv >= -max_dv)
                active_indices.append(i)
            if not np.any(mask):
                break

        if not active_indices or not np.any(mask):
            continue

        idxs = np.flatnonzero(mask)
        for idx in idxs.tolist():
            ratios = [
                float(views[2 + i][idx] - views[1 + i][idx]) / float(probes[i][axis])
                for i in active_indices
            ]
            avg = sum(ratios) / len(ratios)
            spread = max(ratios) - min(ratios)
            phys = ram_start + phase + idx * width
            results[phys] = (avg, spread, int(views[-1][idx]))

    return results


def find_mouse_xy_addresses(
    emu: BaseSession,
    *,
    ram_start: int = 0x000400,
    ram_end: int = PC98_CONVENTIONAL_RAM_END,
    widths: tuple[int, ...] = (2,),
    signed: bool = True,
    probe_sequence: Sequence[tuple[int, int]] = (
        (24, 0),
        (24, 0),
        (-16, 0),
        (0, 20),
        (0, 20),
        (0, -12),
    ),
    settle_frames: int = 4,
    max_pair_distance: int = 32,
    value_bounds_x: tuple[int, int] = (-16, 656),
    value_bounds_y: tuple[int, int] = (-16, 416),
    allow_unaligned: bool = True,
    max_candidates: int = 16,
    restore_position: bool = True,
    render: bool = False,
) -> list[MouseCoordCandidate]:
    """Discovers guest RAM physical addresses holding mouse `(x, y)` coordinates via differential scans.

    How it works:
      1. Captures RAM before and after `settle_frames` with zero mouse movement to filter out
         constantly changing memory (timers, BIOS tick counters, frame counters).
      2. Sends a sequence of pure-X and pure-Y relative mouse probes, capturing RAM after each step.
      3. Retains addresses that move strictly monotonically with their own axis, stay invariant
         during orthogonal moves, and remain within `value_bounds_x` / `value_bounds_y`.
      4. Pairs X and Y addresses within `max_pair_distance` bytes and ranks them by adjacency,
         scale consistency, alignment, and X/Y scale symmetry.

    If a title stores coordinates in fixed-point / packed format or draws directly without storing
    plain RAM variables, fall back to `trace_mouse_port_readers(emu)` (port `0x7FD9` I/O Read BP)
    or `detect_cursor_by_diff(emu)`.
    """
    if ram_start < 0 or ram_end <= ram_start:
        raise QuteBeeInvalidArgError(f"Invalid RAM range [{ram_start:#x}..{ram_end:#x})")
    if not probe_sequence:
        raise QuteBeeInvalidArgError("probe_sequence must not be empty")
    for w in widths:
        if w not in (1, 2):
            raise QuteBeeInvalidArgError(f"widths entries must be 1 or 2, got {w}")

    ram_len = ram_end - ram_start
    ram_snaps: list[bytes] = []

    # Baseline + idle stability snapshot
    ram_snaps.append(emu.mem.read_phys(ram_start, ram_len))
    emu.step_frames(max(1, int(settle_frames)), render=render)
    ram_snaps.append(emu.mem.read_phys(ram_start, ram_len))

    total_dx = 0
    total_dy = 0
    for dx, dy in probe_sequence:
        move_mouse_relative(
            emu,
            dx,
            dy,
            settle_frames=settle_frames,
            render=render,
        )
        total_dx += int(dx)
        total_dy += int(dy)
        ram_snaps.append(emu.mem.read_phys(ram_start, ram_len))

    if restore_position and (total_dx != 0 or total_dy != 0):
        move_mouse_relative(
            emu,
            -total_dx,
            -total_dy,
            settle_frames=settle_frames,
            render=render,
        )

    candidates: list[MouseCoordCandidate] = []
    for width in widths:
        x_map = _scan_axis_candidates(
            ram_snaps,
            probe_sequence,
            axis=0,
            ram_start=ram_start,
            width=width,
            signed=signed,
            value_bounds=value_bounds_x,
            allow_unaligned=allow_unaligned,
        )
        y_map = _scan_axis_candidates(
            ram_snaps,
            probe_sequence,
            axis=1,
            ram_start=ram_start,
            width=width,
            signed=signed,
            value_bounds=value_bounds_y,
            allow_unaligned=allow_unaligned,
        )
        if not x_map or not y_map:
            continue

        y_addrs_sorted = sorted(y_map.keys())
        for x_addr, (sx, spread_x, last_x) in x_map.items():
            for y_addr in y_addrs_sorted:
                if y_addr == x_addr:
                    continue
                dist = abs(y_addr - x_addr)
                if dist > max_pair_distance:
                    if y_addr > x_addr:
                        break
                    continue
                sy, spread_y, last_y = y_map[y_addr]

                # Score higher for adjacent (x, y) structs, consistent scale, and alignment
                score = 100.0
                if y_addr == x_addr + width:
                    score += 40.0  # Classic `struct { int16_t x, y; }`
                elif x_addr == y_addr + width:
                    score += 30.0  # `struct { int16_t y, x; }`
                else:
                    score += max(0.0, 20.0 - float(dist))

                if width == 2 and (x_addr % 2 == 0) and (y_addr % 2 == 0):
                    score += 10.0

                score -= (spread_x + spread_y) * 25.0
                scale_diff = abs(sx - sy) / max(abs(sx), abs(sy), 1e-6)
                score += max(0.0, 15.0 * (1.0 - scale_diff))

                candidates.append(
                    MouseCoordCandidate(
                        x_addr=x_addr,
                        y_addr=y_addr,
                        width=width,
                        signed=signed,
                        scale_x=sx,
                        scale_y=sy,
                        last_x=last_x,
                        last_y=last_y,
                        score=round(score, 3),
                    )
                )

    candidates.sort(key=lambda c: (-c.score, abs(c.y_addr - c.x_addr), c.x_addr))
    return candidates[: max(0, int(max_candidates))]


# ---------------------------------------------------------------------------
# 3. Bus mouse I/O port (`0x7FD9`) reader reverse-lookup helper
# ---------------------------------------------------------------------------


def trace_mouse_port_readers(
    emu: BaseSession,
    *,
    max_hits: int = 4,
    max_frames_per_hit: int = 30,
    nudge_dx: int = 8,
    nudge_dy: int = 8,
    disasm_count: int = 8,
    port: int = PC98_MOUSE_PORT_A,
) -> list[MouseReaderHit]:
    """Locates guest code reading the PC-98 bus mouse I/O port (default `0x7FD9`) via I/O Read BP.

    Use this recipe when `find_mouse_xy_addresses` finds no plain RAM variables (e.g. fixed-point,
    scaled, or register-cached cursor positions). Temporarily enables `TraceFlags.EXEC` so each
    hit reports the exact `IN AL, DX` instruction's `CS:IP` rather than the following instruction.
    """
    prev_stats = emu.trace.stats()
    bp_id = emu.breakpoints.add_io(
        int(port),
        access=AccessKind.READ,
        target=IoTargetFilter.ONBOARD,
    )
    hits: list[MouseReaderHit] = []
    seen_pcs: set[tuple[int, int]] = set()

    try:
        emu.trace.configure(prev_stats.flags | TraceFlags.EXEC, max(prev_stats.capacity, 256))
        emu.trace.clear()

        for _ in range(max(1, int(max_hits)) * 4):
            if len(hits) >= max_hits:
                break
            if nudge_dx != 0 or nudge_dy != 0:
                emu.push_mouse_move(int(nudge_dx), int(nudge_dy))
            res = emu.run_until_break(max_frames=max(1, int(max_frames_per_hit)), render=False)
            if res.stop_reason != StopReason.OBSERVER_BREAK or res.break_id != bp_id:
                break

            exec_entries = emu.trace.drain_exec(4096)
            if exec_entries:
                last = exec_entries[-1]
                hit_cs, hit_ip, hit_phys = last.cs, last.ip, last.phys_pc
            else:
                snap_cpu = emu.snapshot().cpu
                hit_cs, hit_ip, hit_phys = int(snap_cpu.cs), int(snap_cpu.ip), int(snap_cpu.phys_pc)

            if (hit_cs, hit_ip) not in seen_pcs:
                seen_pcs.add((hit_cs, hit_ip))
                frame_no = int(emu.snapshot().frame_number)
                disasm = emu.disassemble(hit_cs, hit_ip, count=max(1, int(disasm_count)))
                hits.append(
                    MouseReaderHit(
                        cs=hit_cs,
                        ip=hit_ip,
                        phys_pc=hit_phys,
                        port=int(port),
                        frame_number=frame_no,
                        disasm=disasm,
                    )
                )
            # Advance 1 instruction so subsequent iterations can capture additional reader sites
            emu.step_instruction()
    finally:
        emu.breakpoints.remove(bp_id)
        emu.trace.configure(prev_stats.flags, prev_stats.capacity)

    return hits


# ---------------------------------------------------------------------------
# 4. Micro-movement visual / TVRAM cursor diff fallback (`detect_cursor_by_diff`)
# ---------------------------------------------------------------------------


def _diff_framebuffer(
    before_rgba: bytearray,
    after_rgba: bytearray,
    width: int,
    height: int,
    color_threshold: int,
) -> tuple[tuple[int, int, int, int], int] | None:
    np = _try_import_numpy()
    if np is not None:
        a = np.frombuffer(before_rgba, dtype=np.uint8).reshape((height, width, 4))[:, :, :3]
        b = np.frombuffer(after_rgba, dtype=np.uint8).reshape((height, width, 4))[:, :, :3]
        if color_threshold <= 0:
            diff_mask = np.any(a != b, axis=2)
        else:
            delta = np.abs(a.astype(np.int16) - b.astype(np.int16))
            diff_mask = np.any(delta > color_threshold, axis=2)
        ys, xs = np.nonzero(diff_mask)
        if xs.size == 0:
            return None
        bbox = (int(xs.min()), int(ys.min()), int(xs.max()), int(ys.max()))
        return bbox, int(xs.size)

    # Pure-Python fallback
    min_x, min_y = width, height
    max_x, max_y = -1, -1
    changed = 0
    row_stride = width * 4
    mv_a = memoryview(before_rgba)
    mv_b = memoryview(after_rgba)

    for y in range(height):
        row_off = y * row_stride
        row_a = mv_a[row_off : row_off + row_stride]
        row_b = mv_b[row_off : row_off + row_stride]
        if row_a == row_b:
            continue
        for x in range(width):
            p = x * 4
            if (
                abs(row_a[p] - row_b[p]) > color_threshold
                or abs(row_a[p + 1] - row_b[p + 1]) > color_threshold
                or abs(row_a[p + 2] - row_b[p + 2]) > color_threshold
            ):
                changed += 1
                if x < min_x:
                    min_x = x
                if x > max_x:
                    max_x = x
                if y < min_y:
                    min_y = y
                if y > max_y:
                    max_y = y

    if changed == 0:
        return None
    return (min_x, min_y, max_x, max_y), changed


def _diff_tvram(
    before_tvram: bytes,
    after_tvram: bytes,
    *,
    pixel_coords: bool = True,
) -> tuple[tuple[int, int, int, int], int] | None:
    """Compares PC-98 80x25 TVRAM cells (both character codes at `0x0000` and attrs at `0x2000`)."""
    min_c, min_r = PC98_TVRAM_COLS, PC98_TVRAM_ROWS
    max_c, max_r = -1, -1
    changed = 0

    for row in range(PC98_TVRAM_ROWS):
        base_cell = row * PC98_TVRAM_COLS
        for col in range(PC98_TVRAM_COLS):
            off = (base_cell + col) * 2
            char_diff = before_tvram[off : off + 2] != after_tvram[off : off + 2]
            attr_diff = (
                before_tvram[0x2000 + off] != after_tvram[0x2000 + off]
                if 0x2000 + off < len(before_tvram)
                else False
            )
            if char_diff or attr_diff:
                changed += 1
                if col < min_c:
                    min_c = col
                if col > max_c:
                    max_c = col
                if row < min_r:
                    min_r = row
                if row > max_r:
                    max_r = row

    if changed == 0:
        return None
    if pixel_coords:
        bbox = (
            min_c * PC98_TVRAM_CELL_W,
            min_r * PC98_TVRAM_CELL_H,
            (max_c + 1) * PC98_TVRAM_CELL_W - 1,
            (max_r + 1) * PC98_TVRAM_CELL_H - 1,
        )
    else:
        bbox = (min_c, min_r, max_c, max_r)
    return bbox, changed


def detect_cursor_by_diff(
    emu: BaseSession,
    *,
    probe_dx: int = 4,
    probe_dy: int = 0,
    settle_frames: int = 2,
    mode: str = "framebuffer",
    color_threshold: int = 0,
    tvram_pixel_coords: bool = True,
    restore: bool = True,
) -> CursorDiffResult | None:
    """Estimates cursor position on a static screen without prior RAM analysis via micro-movement diff.

    - `mode="framebuffer"`: compares rendered RGBA8888 pixels before and after `(probe_dx, probe_dy)`.
    - `mode="tvram"`: compares 80x25 PC-98 TVRAM character & attribute cells (fast, no pixel render).
      When `tvram_pixel_coords=True` (default), coordinates are returned in `640x400` pixel space.
    """
    mode_l = mode.strip().lower()
    if mode_l not in ("framebuffer", "tvram"):
        raise QuteBeeInvalidArgError(f"Unsupported diff mode: {mode!r} (expected 'framebuffer' or 'tvram')")
    if probe_dx == 0 and probe_dy == 0:
        raise QuteBeeInvalidArgError("probe_dx and probe_dy cannot both be 0")

    need_render = mode_l == "framebuffer"
    emu.step_frame(render=need_render)
    if need_render:
        before_rgba, w, h = emu.screen_rgba_bytes()
    else:
        before_tvram = emu.mem.read_tvram()

    move_mouse_relative(
        emu,
        probe_dx,
        probe_dy,
        settle_frames=settle_frames,
        render=need_render,
    )

    if need_render:
        after_rgba, w2, h2 = emu.screen_rgba_bytes()
        if (w, h) != (w2, h2):
            raise QuteBeeInvalidStateError(
                f"Framebuffer resolution changed during diff probe: {(w, h)} -> {(w2, h2)}"
            )
        diff = _diff_framebuffer(before_rgba, after_rgba, w, h, int(color_threshold))
    else:
        after_tvram = emu.mem.read_tvram()
        diff = _diff_tvram(before_tvram, after_tvram, pixel_coords=tvram_pixel_coords)

    if restore:
        move_mouse_relative(
            emu,
            -probe_dx,
            -probe_dy,
            settle_frames=settle_frames,
            render=False,
        )

    if diff is None:
        return None

    (x0, y0, x1, y1), changed = diff
    cx = (x0 + x1) / 2.0
    cy = (y0 + y1) / 2.0
    return CursorDiffResult(
        bbox=(x0, y0, x1, y1),
        center=(cx, cy),
        anchor=(x0, y0),
        changed_pixels=changed,
        source=mode_l,
    )


# ---------------------------------------------------------------------------
# 5. Pluggable coordinate readers (RAM / INT 33h / visual diff)
# ---------------------------------------------------------------------------


def make_ram_coord_reader(
    x_addr: int,
    y_addr: int,
    *,
    width: int = 2,
    signed: bool = True,
    scale_x: float = 1.0,
    scale_y: float = 1.0,
    offset_x: float = 0.0,
    offset_y: float = 0.0,
) -> CoordReader:
    """Creates a fast `CoordReader` reading guest `(x, y)` directly from physical RAM addresses."""
    if width not in (1, 2):
        raise QuteBeeInvalidArgError(f"width must be 1 or 2, got {width}")
    xa = int(x_addr)
    ya = int(y_addr)

    def _read(emu: BaseSession) -> tuple[float, float]:
        raw_x = emu.mem.read_phys(xa, width)
        raw_y = emu.mem.read_phys(ya, width)
        gx = _unpack_scalar(raw_x, width, signed) * scale_x + offset_x
        gy = _unpack_scalar(raw_y, width, signed) * scale_y + offset_y
        return (float(gx), float(gy))

    return _read


def make_candidate_reader(
    candidate: MouseCoordCandidate,
    *,
    scale_x: float = 1.0,
    scale_y: float = 1.0,
    offset_x: float = 0.0,
    offset_y: float = 0.0,
) -> CoordReader:
    """Creates a `CoordReader` directly from a `MouseCoordCandidate` returned by `find_mouse_xy_addresses`."""
    return make_ram_coord_reader(
        candidate.x_addr,
        candidate.y_addr,
        width=candidate.width,
        signed=candidate.signed,
        scale_x=scale_x,
        scale_y=scale_y,
        offset_x=offset_x,
        offset_y=offset_y,
    )


def make_diff_coord_reader(
    *,
    probe_dx: int = 4,
    probe_dy: int = 0,
    settle_frames: int = 2,
    mode: str = "framebuffer",
    use_anchor: bool = True,
    color_threshold: int = 0,
    tvram_pixel_coords: bool = True,
) -> CoordReader:
    """Creates a `CoordReader` backed by `detect_cursor_by_diff` (requires no prior RAM analysis)."""

    def _read(emu: BaseSession) -> tuple[float, float]:
        res = detect_cursor_by_diff(
            emu,
            probe_dx=probe_dx,
            probe_dy=probe_dy,
            settle_frames=settle_frames,
            mode=mode,
            color_threshold=color_threshold,
            tvram_pixel_coords=tvram_pixel_coords,
            restore=True,
        )
        if res is None:
            raise QuteBeeInvalidStateError(
                f"detect_cursor_by_diff({mode!r}) observed no visual change for probe ({probe_dx}, {probe_dy})"
            )
        if use_anchor:
            return (float(res.anchor[0]), float(res.anchor[1]))
        return res.center

    return _read


def read_int33_position(
    emu: BaseSession,
    *,
    max_frames: int = 30,
    max_return_cycles: int = 200_000,
) -> tuple[int, int, int]:
    """Captures `(x, y, button_mask)` from the next guest `INT 33h AX=0003h` mouse-driver poll.

    Intercepts `INT 33h AX=0003h` at vector entry, reads the pushed return `CS:IP` from `SS:SP`,
    runs until `IRET` returns to the caller, and returns `(CX, DX, BX)`.
    """
    bp_int = emu.breakpoints.add_soft_int(0x33, ax=0x0003)
    bp_ret: int | None = None
    try:
        res = emu.run_until_break(max_frames=max(1, int(max_frames)), render=False)
        if res.stop_reason != StopReason.OBSERVER_BREAK or res.break_id != bp_int:
            raise QuteBeeTimeoutError(
                f"Guest did not invoke INT 33h AX=0003h within {max_frames} frames "
                f"(stop_reason={res.stop_reason.name})"
            )
        regs = emu.regs
        ret_ip = emu.mem.read_u16(regs.ss, regs.sp)
        ret_cs = emu.mem.read_u16(regs.ss, (regs.sp + 2) & 0xFFFF)
        bp_ret = emu.breakpoints.add_exec(ret_cs, ret_ip, temporary=True)
        ret_res = emu.run_cycles(max(1, int(max_return_cycles)))
        if ret_res.stop_reason != StopReason.OBSERVER_BREAK or ret_res.break_id != bp_ret:
            raise QuteBeeTimeoutError(
                f"INT 33h handler did not return to {ret_cs:04X}:{ret_ip:04X} within "
                f"{max_return_cycles} cycles (stop_reason={ret_res.stop_reason.name})"
            )
        bp_ret = None  # Temporary BP already consumed on hit
        out = emu.regs
        return (out.cx, out.dx, out.bx)
    finally:
        emu.breakpoints.remove(bp_int)
        if bp_ret is not None:
            try:
                emu.breakpoints.remove(bp_ret)
            except Exception:
                pass


def make_int33_coord_reader(
    *,
    max_frames: int = 30,
    max_return_cycles: int = 200_000,
) -> CoordReader:
    """Creates a `CoordReader` that observes guest `INT 33h AX=0003h` cursor polls."""

    def _read(emu: BaseSession) -> tuple[float, float]:
        x, y, _buttons = read_int33_position(
            emu,
            max_frames=max_frames,
            max_return_cycles=max_return_cycles,
        )
        return (float(x), float(y))

    return _read


# ---------------------------------------------------------------------------
# 6. Feedback-controlled pointer convergence & click (`move_mouse_to`, `click_at`)
# ---------------------------------------------------------------------------


def _clamp(value: float, lo: float, hi: float) -> float:
    return max(lo, min(hi, value))


def move_mouse_to(
    emu: BaseSession,
    target_x: float,
    target_y: float,
    *,
    read_pos: CoordReader,
    tolerance: float = 2.0,
    max_iterations: int = 32,
    max_step: int = 48,
    settle_frames: int = 2,
    initial_gain: float = 0.85,
    min_gain: float = 0.25,
    max_gain: float = 4.0,
    stall_limit: int = 4,
    home_first: bool = False,
    render: bool = False,
) -> MouseMoveResult:
    """Moves the guest mouse cursor to `(target_x, target_y)` using closed-loop adaptive feedback.

    Works even when the guest software's mickey-to-pixel ratio or acceleration curve is unknown.
    `read_pos` can be any `CoordReader` (RAM reader, `INT 33h` reader, or visual diff reader).
    """
    if tolerance < 0:
        raise QuteBeeInvalidArgError(f"tolerance must be >= 0, got {tolerance}")
    if max_iterations < 1:
        raise QuteBeeInvalidArgError(f"max_iterations must be >= 1, got {max_iterations}")

    if home_first:
        home_mouse_top_left(emu, settle_frames=settle_frames, render=render)

    gain_x = _clamp(float(initial_gain), min_gain, max_gain)
    gain_y = _clamp(float(initial_gain), min_gain, max_gain)
    total_dx = 0
    total_dy = 0
    stall_count = 0

    cur_x, cur_y = read_pos(emu)
    for it in range(1, int(max_iterations) + 1):
        err_x = float(target_x) - cur_x
        err_y = float(target_y) - cur_y
        if abs(err_x) <= tolerance and abs(err_y) <= tolerance:
            return MouseMoveResult(
                converged=True,
                final_pos=(cur_x, cur_y),
                target_pos=(float(target_x), float(target_y)),
                iterations=it - 1,
                total_dx_sent=total_dx,
                total_dy_sent=total_dy,
            )

        dx = 0
        if abs(err_x) > tolerance:
            raw_dx = err_x * gain_x
            dx = int(round(raw_dx))
            if dx == 0:
                dx = 1 if err_x > 0 else -1
            dx = max(-max_step, min(max_step, dx))

        dy = 0
        if abs(err_y) > tolerance:
            raw_dy = err_y * gain_y
            dy = int(round(raw_dy))
            if dy == 0:
                dy = 1 if err_y > 0 else -1
            dy = max(-max_step, min(max_step, dy))

        move_mouse_relative(
            emu,
            dx,
            dy,
            max_step=max_step,
            settle_frames=settle_frames,
            render=render,
        )
        total_dx += dx
        total_dy += dy

        new_x, new_y = read_pos(emu)
        obs_x = new_x - cur_x
        obs_y = new_y - cur_y

        # Adaptive per-axis gain update
        if dx != 0:
            if obs_x * dx > 0:
                measured_gx = abs(dx / obs_x)
                gain_x = _clamp(0.5 * gain_x + 0.5 * measured_gx, min_gain, max_gain)
            elif obs_x == 0:
                gain_x = _clamp(gain_x * 1.5, min_gain, max_gain)
        if dy != 0:
            if obs_y * dy > 0:
                measured_gy = abs(dy / obs_y)
                gain_y = _clamp(0.5 * gain_y + 0.5 * measured_gy, min_gain, max_gain)
            elif obs_y == 0:
                gain_y = _clamp(gain_y * 1.5, min_gain, max_gain)

        prev_dist = math.hypot(err_x, err_y)
        new_dist = math.hypot(float(target_x) - new_x, float(target_y) - new_y)
        if abs(obs_x) < 1e-6 and abs(obs_y) < 1e-6:
            stall_count += 1
        elif new_dist >= prev_dist and abs(new_dist - prev_dist) < 1e-6:
            stall_count += 1
        else:
            stall_count = 0

        cur_x, cur_y = new_x, new_y

        if abs(float(target_x) - cur_x) <= tolerance and abs(float(target_y) - cur_y) <= tolerance:
            return MouseMoveResult(
                converged=True,
                final_pos=(cur_x, cur_y),
                target_pos=(float(target_x), float(target_y)),
                iterations=it,
                total_dx_sent=total_dx,
                total_dy_sent=total_dy,
            )

        if stall_count >= stall_limit:
            return MouseMoveResult(
                converged=False,
                final_pos=(cur_x, cur_y),
                target_pos=(float(target_x), float(target_y)),
                iterations=it,
                total_dx_sent=total_dx,
                total_dy_sent=total_dy,
            )

    return MouseMoveResult(
        converged=False,
        final_pos=(cur_x, cur_y),
        target_pos=(float(target_x), float(target_y)),
        iterations=int(max_iterations),
        total_dx_sent=total_dx,
        total_dy_sent=total_dy,
    )


def click_at(
    emu: BaseSession,
    target_x: float,
    target_y: float,
    *,
    read_pos: CoordReader,
    button: MouseButton | str = MouseButton.LEFT,
    clicks: int = 1,
    hold_frames: int = 3,
    release_frames: int = 3,
    interval_frames: int = 4,
    tolerance: float = 2.0,
    max_iterations: int = 32,
    max_step: int = 48,
    settle_frames: int = 2,
    initial_gain: float = 0.85,
    home_first: bool = False,
    require_converged: bool = True,
    render: bool = False,
) -> MouseMoveResult:
    """Moves the cursor to `(target_x, target_y)` via `move_mouse_to` and performs a mouse click."""
    res = move_mouse_to(
        emu,
        target_x,
        target_y,
        read_pos=read_pos,
        tolerance=tolerance,
        max_iterations=max_iterations,
        max_step=max_step,
        settle_frames=settle_frames,
        initial_gain=initial_gain,
        home_first=home_first,
        render=render,
    )
    if require_converged and not res.converged:
        raise QuteBeeTimeoutError(
            f"Mouse did not converge to ({target_x}, {target_y}) within {res.iterations} "
            f"iterations (final_pos={res.final_pos})"
        )
    click_mouse(
        emu,
        button=button,
        hold_frames=hold_frames,
        release_frames=release_frames,
        clicks=clicks,
        interval_frames=interval_frames,
        render=render,
    )
    return res