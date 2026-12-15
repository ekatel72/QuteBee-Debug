# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
import struct
from typing import TYPE_CHECKING

from ._snapshot_ctypes import (
    CPU_PATCH_AX,
    CPU_PATCH_BP,
    CPU_PATCH_BX,
    CPU_PATCH_CS,
    CPU_PATCH_CX,
    CPU_PATCH_DI,
    CPU_PATCH_DS,
    CPU_PATCH_DX,
    CPU_PATCH_ES,
    CPU_PATCH_FLAGS,
    CPU_PATCH_IP,
    CPU_PATCH_SI,
    CPU_PATCH_SP,
    CPU_PATCH_SS,
    QB_GRAM_PLANE_SIZE,
    QB_INT_FILTER_AH,
    QB_INT_FILTER_AX,
    QB_IRQ_TRIGGER_DELIVERED,
    QB_IRQ_TRIGGER_RAISED,
    QB_TVRAM_SIZE,
    CCpuRegPatch,
    CQbBreakpointInfo,
    CQbBreakpointSpec,
    CQbTraceDmaEntry,
    CQbTraceExecEntry,
    CQbTraceIntEntry,
    CQbTraceIoEntry,
    CQbTraceStats,
)
from .errors import QuteBeeInvalidArgError
from .types import (
    AccessKind,
    BreakpointInfo,
    BreakpointKind,
    CpuFlag,
    IoTargetFilter,
    TraceDmaEntry,
    TraceExecEntry,
    TraceFlags,
    TraceIntEntry,
    TraceIoEntry,
    TraceStats,
)

if TYPE_CHECKING:
    from .session import HeadlessSession

_REG_PATCH_MASKS: dict[str, int] = {
    "ax": CPU_PATCH_AX,
    "bx": CPU_PATCH_BX,
    "cx": CPU_PATCH_CX,
    "dx": CPU_PATCH_DX,
    "sp": CPU_PATCH_SP,
    "bp": CPU_PATCH_BP,
    "si": CPU_PATCH_SI,
    "di": CPU_PATCH_DI,
    "es": CPU_PATCH_ES,
    "cs": CPU_PATCH_CS,
    "ss": CPU_PATCH_SS,
    "ds": CPU_PATCH_DS,
    "ip": CPU_PATCH_IP,
    "flags": CPU_PATCH_FLAGS,
}


class RegistersView:
    """Property-based view for reading and mutating 16-bit CPU registers and FLAGS."""

    def __init__(self, session: HeadlessSession) -> None:
        self._session = session

    def _cpu(self):
        return self._session.snapshot().cpu

    def update(self, **kwargs: int) -> None:
        """Atomically updates one or more 16-bit registers (e.g. `emu.regs.update(cs=0x1000, ip=0x100)`)."""
        patch = CCpuRegPatch()
        mask = 0
        for name, val in kwargs.items():
            key = name.lower()
            bit = _REG_PATCH_MASKS.get(key)
            if bit is None:
                raise QuteBeeInvalidArgError(f"Unknown CPU register name: {name!r}")
            setattr(patch, key, int(val) & 0xFFFF)
            mask |= bit
        if mask == 0:
            return
        patch.mask = mask
        handle = self._session._require_handle()
        status = self._session.ffi.raw.qb_set_cpu_regs(handle, ctypes.byref(patch))
        self._session.ffi.check_status(status)

    def get_flag(self, flag: CpuFlag | int) -> bool:
        return bool(int(self._cpu().flags) & int(flag))

    def set_flag(self, flag: CpuFlag | int, value: bool) -> None:
        cur = int(self._cpu().flags)
        bit = int(flag)
        new_flags = (cur | bit) if value else (cur & ~bit)
        self.update(flags=new_flags)

    def as_dict(self) -> dict[str, int]:
        c = self._cpu()
        return {
            "ax": int(c.ax),
            "bx": int(c.bx),
            "cx": int(c.cx),
            "dx": int(c.dx),
            "sp": int(c.sp),
            "bp": int(c.bp),
            "si": int(c.si),
            "di": int(c.di),
            "es": int(c.es),
            "cs": int(c.cs),
            "ss": int(c.ss),
            "ds": int(c.ds),
            "ip": int(c.ip),
            "flags": int(c.flags),
            "phys_pc": int(c.phys_pc),
        }

    # --- 16-bit architectural registers ---
    @property
    def ax(self) -> int:
        return int(self._cpu().ax)

    @ax.setter
    def ax(self, value: int) -> None:
        self.update(ax=value)

    @property
    def bx(self) -> int:
        return int(self._cpu().bx)

    @bx.setter
    def bx(self, value: int) -> None:
        self.update(bx=value)

    @property
    def cx(self) -> int:
        return int(self._cpu().cx)

    @cx.setter
    def cx(self, value: int) -> None:
        self.update(cx=value)

    @property
    def dx(self) -> int:
        return int(self._cpu().dx)

    @dx.setter
    def dx(self, value: int) -> None:
        self.update(dx=value)

    @property
    def sp(self) -> int:
        return int(self._cpu().sp)

    @sp.setter
    def sp(self, value: int) -> None:
        self.update(sp=value)

    @property
    def bp(self) -> int:
        return int(self._cpu().bp)

    @bp.setter
    def bp(self, value: int) -> None:
        self.update(bp=value)

    @property
    def si(self) -> int:
        return int(self._cpu().si)

    @si.setter
    def si(self, value: int) -> None:
        self.update(si=value)

    @property
    def di(self) -> int:
        return int(self._cpu().di)

    @di.setter
    def di(self, value: int) -> None:
        self.update(di=value)

    @property
    def es(self) -> int:
        return int(self._cpu().es)

    @es.setter
    def es(self, value: int) -> None:
        self.update(es=value)

    @property
    def cs(self) -> int:
        return int(self._cpu().cs)

    @cs.setter
    def cs(self, value: int) -> None:
        self.update(cs=value)

    @property
    def ss(self) -> int:
        return int(self._cpu().ss)

    @ss.setter
    def ss(self, value: int) -> None:
        self.update(ss=value)

    @property
    def ds(self) -> int:
        return int(self._cpu().ds)

    @ds.setter
    def ds(self, value: int) -> None:
        self.update(ds=value)

    @property
    def ip(self) -> int:
        return int(self._cpu().ip)

    @ip.setter
    def ip(self, value: int) -> None:
        self.update(ip=value)

    @property
    def flags(self) -> int:
        return int(self._cpu().flags)

    @flags.setter
    def flags(self, value: int) -> None:
        self.update(flags=value)

    # --- 8-bit & derived read-only conveniences ---
    @property
    def al(self) -> int:
        return self.ax & 0xFF

    @property
    def ah(self) -> int:
        return (self.ax >> 8) & 0xFF

    @property
    def bl(self) -> int:
        return self.bx & 0xFF

    @property
    def bh(self) -> int:
        return (self.bx >> 8) & 0xFF

    @property
    def cl(self) -> int:
        return self.cx & 0xFF

    @property
    def ch(self) -> int:
        return (self.cx >> 8) & 0xFF

    @property
    def dl(self) -> int:
        return self.dx & 0xFF

    @property
    def dh(self) -> int:
        return (self.dx >> 8) & 0xFF

    @property
    def phys_pc(self) -> int:
        return int(self._cpu().phys_pc)

    @property
    def cycles(self) -> int:
        return int(self._cpu().cycles)


class MemoryView:
    """High-level memory, VRAM, CP932/Shift-JIS string, hex dump, and pattern search helper."""

    def __init__(self, session: HeadlessSession) -> None:
        self._session = session

    def read_phys(self, addr24: int, length: int) -> bytes:
        if length < 0:
            raise QuteBeeInvalidArgError(f"length must be >= 0, got {length}")
        if length == 0:
            return b""
        handle = self._session._require_handle()
        buf = (ctypes.c_uint8 * length)()
        status = self._session.ffi.raw.qb_peek_phys(handle, int(addr24), buf, length)
        self._session.ffi.check_status(status)
        return bytes(buf)

    def write_phys(self, addr24: int, data: bytes | bytearray | memoryview) -> None:
        raw = bytes(data)
        if not raw:
            return
        handle = self._session._require_handle()
        c_buf = (ctypes.c_uint8 * len(raw)).from_buffer_copy(raw)
        status = self._session.ffi.raw.qb_poke_phys(handle, int(addr24), c_buf, len(raw))
        self._session.ffi.check_status(status)

    def read_bytes(self, seg: int, off: int, length: int) -> bytes:
        if length < 0:
            raise QuteBeeInvalidArgError(f"length must be >= 0, got {length}")
        if length == 0:
            return b""
        handle = self._session._require_handle()
        buf = (ctypes.c_uint8 * length)()
        status = self._session.ffi.raw.qb_peek_seg_off(
            handle, int(seg) & 0xFFFF, int(off) & 0xFFFF, buf, length
        )
        self._session.ffi.check_status(status)
        return bytes(buf)

    def write_bytes(self, seg: int, off: int, data: bytes | bytearray | memoryview) -> None:
        raw = bytes(data)
        if not raw:
            return
        handle = self._session._require_handle()
        c_buf = (ctypes.c_uint8 * len(raw)).from_buffer_copy(raw)
        status = self._session.ffi.raw.qb_poke_seg_off(
            handle, int(seg) & 0xFFFF, int(off) & 0xFFFF, c_buf, len(raw)
        )
        self._session.ffi.check_status(status)

    def read_u8(self, seg: int, off: int) -> int:
        return self.read_bytes(seg, off, 1)[0]

    def read_u16(self, seg: int, off: int) -> int:
        return struct.unpack("<H", self.read_bytes(seg, off, 2))[0]

    def read_u32(self, seg: int, off: int) -> int:
        return struct.unpack("<I", self.read_bytes(seg, off, 4))[0]

    def write_u8(self, seg: int, off: int, value: int) -> None:
        self.write_bytes(seg, off, bytes([int(value) & 0xFF]))

    def write_u16(self, seg: int, off: int, value: int) -> None:
        self.write_bytes(seg, off, struct.pack("<H", int(value) & 0xFFFF))

    def write_u32(self, seg: int, off: int, value: int) -> None:
        self.write_bytes(seg, off, struct.pack("<I", int(value) & 0xFFFF_FFFF))

    def read_cstr(
        self, seg: int, off: int, *, encoding: str = "cp932", max_len: int = 256
    ) -> str:
        """Reads a NUL-terminated string from `seg:off` (defaults to PC-98 Shift-JIS / CP932)."""
        raw = self.read_bytes(seg, off, max_len)
        nul = raw.find(b"\x00")
        trimmed = raw[:nul] if nul != -1 else raw
        return trimmed.decode(encoding, errors="replace")

    def read_dos_str(
        self,
        seg: int,
        off: int,
        *,
        terminator: bytes = b"$",
        encoding: str = "cp932",
        max_len: int = 256,
    ) -> str:
        """Reads a `$`-terminated MS-DOS string (e.g. for `INT 21h AH=09h`)."""
        raw = self.read_bytes(seg, off, max_len)
        end = raw.find(terminator)
        trimmed = raw[:end] if end != -1 else raw
        return trimmed.decode(encoding, errors="replace")

    def dump_hex(self, seg: int, off: int, length: int, *, bytes_per_line: int = 16) -> str:
        raw = self.read_bytes(seg, off, length)
        lines: list[str] = []
        for pos in range(0, len(raw), bytes_per_line):
            chunk = raw[pos : pos + bytes_per_line]
            cur_off = (off + pos) & 0xFFFF
            hex_part = " ".join(f"{b:02X}" for b in chunk)
            ascii_part = "".join(chr(b) if 0x20 <= b <= 0x7E else "." for b in chunk)
            lines.append(f"{seg:04X}:{cur_off:04X}  {hex_part:<{bytes_per_line * 3 - 1}}  |{ascii_part}|")
        return "\n".join(lines)

    def read_tvram(self) -> bytes:
        handle = self._session._require_handle()
        buf = (ctypes.c_uint8 * QB_TVRAM_SIZE)()
        status = self._session.ffi.raw.qb_read_tvram(handle, buf)
        self._session.ffi.check_status(status)
        return bytes(buf)

    def read_gram_plane(self, bank: int, plane: int) -> bytes:
        handle = self._session._require_handle()
        buf = (ctypes.c_uint8 * QB_GRAM_PLANE_SIZE)()
        status = self._session.ffi.raw.qb_read_gram_plane(handle, int(bank), int(plane), buf)
        self._session.ffi.check_status(status)
        return bytes(buf)

    def search(
        self,
        pattern: bytes | bytearray | str,
        *,
        start_phys: int = 0x000000,
        end_phys: int = 0x100000,
        mask: bytes | bytearray | None = None,
        max_hits: int = 64,
        encoding: str = "cp932",
    ) -> list[int]:
        """Searches physical memory `[start_phys, end_phys)` for bytes or CP932 string."""
        pat_bytes = pattern.encode(encoding) if isinstance(pattern, str) else bytes(pattern)
        if not pat_bytes:
            raise QuteBeeInvalidArgError("Search pattern must not be empty")
        if max_hits <= 0:
            return []

        handle = self._session._require_handle()
        c_pat = (ctypes.c_uint8 * len(pat_bytes)).from_buffer_copy(pat_bytes)
        if mask is not None:
            mask_bytes = bytes(mask)
            if len(mask_bytes) != len(pat_bytes):
                raise QuteBeeInvalidArgError("mask length must match pattern length")
            c_mask = (ctypes.c_uint8 * len(mask_bytes)).from_buffer_copy(mask_bytes)
        else:
            c_mask = None

        out_addrs = (ctypes.c_uint32 * max_hits)()
        out_count = ctypes.c_size_t()
        status = self._session.ffi.raw.qb_search_memory(
            handle,
            int(start_phys),
            int(end_phys),
            c_pat,
            c_mask,
            len(pat_bytes),
            out_addrs,
            max_hits,
            ctypes.byref(out_count),
        )
        self._session.ffi.check_status(status)
        return [int(out_addrs[i]) for i in range(int(out_count.value))]


class BreakpointManager:
    """High-level manager for Rust-side breakpoints and watchpoints."""

    def __init__(self, session: HeadlessSession) -> None:
        self._session = session

    def _add_spec(self, spec: CQbBreakpointSpec) -> int:
        handle = self._session._require_handle()
        out_id = ctypes.c_uint32()
        status = self._session.ffi.raw.qb_bp_add(handle, ctypes.byref(spec), ctypes.byref(out_id))
        self._session.ffi.check_status(status)
        return int(out_id.value)

    def add_exec(
        self,
        cs: int,
        ip: int,
        *,
        enabled: bool = True,
        temporary: bool = False,
        ignore_count: int = 0,
    ) -> int:
        spec = CQbBreakpointSpec(
            kind=int(BreakpointKind.EXEC_CS_IP),
            enabled=1 if enabled else 0,
            temporary=1 if temporary else 0,
            ignore_count=int(ignore_count),
            seg_or_port_start=int(cs) & 0xFFFF,
            off_or_port_end=int(ip) & 0xFFFF,
        )
        return self._add_spec(spec)

    def add_exec_phys(
        self,
        phys_pc: int,
        *,
        enabled: bool = True,
        temporary: bool = False,
        ignore_count: int = 0,
    ) -> int:
        spec = CQbBreakpointSpec(
            kind=int(BreakpointKind.EXEC_PHYS),
            enabled=1 if enabled else 0,
            temporary=1 if temporary else 0,
            ignore_count=int(ignore_count),
            addr_start=int(phys_pc),
        )
        return self._add_spec(spec)

    def add_watchpoint(
        self,
        start_phys: int,
        end_phys: int | None = None,
        *,
        access: AccessKind | int = AccessKind.WRITE,
        include_fetch: bool = False,
        enabled: bool = True,
        temporary: bool = False,
        ignore_count: int = 0,
    ) -> int:
        end = start_phys if end_phys is None else end_phys
        spec = CQbBreakpointSpec(
            kind=int(BreakpointKind.MEMORY),
            access_mask=int(access),
            enabled=1 if enabled else 0,
            temporary=1 if temporary else 0,
            flags=1 if include_fetch else 0,
            ignore_count=int(ignore_count),
            addr_start=int(start_phys),
            addr_end=int(end),
        )
        return self._add_spec(spec)

    def add_io(
        self,
        port_start: int,
        port_end: int | None = None,
        *,
        access: AccessKind | int = AccessKind.READ_WRITE,
        target: IoTargetFilter | int = IoTargetFilter.ANY,
        cbus_slot: int = 0,
        enabled: bool = True,
        temporary: bool = False,
        ignore_count: int = 0,
    ) -> int:
        end = port_start if port_end is None else port_end
        spec = CQbBreakpointSpec(
            kind=int(BreakpointKind.IO),
            access_mask=int(access),
            enabled=1 if enabled else 0,
            temporary=1 if temporary else 0,
            flags=int(target),
            ignore_count=int(ignore_count),
            seg_or_port_start=int(port_start) & 0xFFFF,
            off_or_port_end=int(end) & 0xFFFF,
            int_ah_or_slot=int(cbus_slot) & 0xFF,
        )
        return self._add_spec(spec)

    def add_soft_int(
        self,
        int_num: int,
        *,
        ah: int | None = None,
        ax: int | None = None,
        enabled: bool = True,
        temporary: bool = False,
        ignore_count: int = 0,
    ) -> int:
        flags = 0
        if ah is not None:
            flags |= QB_INT_FILTER_AH
        if ax is not None:
            flags |= QB_INT_FILTER_AX
        spec = CQbBreakpointSpec(
            kind=int(BreakpointKind.SOFT_INT),
            enabled=1 if enabled else 0,
            temporary=1 if temporary else 0,
            flags=flags,
            ignore_count=int(ignore_count),
            int_or_irq=int(int_num) & 0xFF,
            int_ah_or_slot=(int(ah) & 0xFF) if ah is not None else 0,
            int_ax=(int(ax) & 0xFFFF) if ax is not None else 0,
        )
        return self._add_spec(spec)

    def add_irq(
        self,
        irq: int = 0xFF,
        *,
        on_raised: bool = False,
        on_delivered: bool = True,
        enabled: bool = True,
        temporary: bool = False,
        ignore_count: int = 0,
    ) -> int:
        flags = 0
        if on_raised:
            flags |= QB_IRQ_TRIGGER_RAISED
        if on_delivered:
            flags |= QB_IRQ_TRIGGER_DELIVERED
        spec = CQbBreakpointSpec(
            kind=int(BreakpointKind.IRQ),
            enabled=1 if enabled else 0,
            temporary=1 if temporary else 0,
            flags=flags,
            ignore_count=int(ignore_count),
            int_or_irq=int(irq) & 0xFF,
        )
        return self._add_spec(spec)

    def remove(self, bp_id: int) -> None:
        handle = self._session._require_handle()
        status = self._session.ffi.raw.qb_bp_remove(handle, int(bp_id))
        self._session.ffi.check_status(status)

    def set_enabled(self, bp_id: int, enabled: bool) -> None:
        handle = self._session._require_handle()
        status = self._session.ffi.raw.qb_bp_set_enabled(handle, int(bp_id), 1 if enabled else 0)
        self._session.ffi.check_status(status)

    def enable(self, bp_id: int) -> None:
        self.set_enabled(bp_id, True)

    def disable(self, bp_id: int) -> None:
        self.set_enabled(bp_id, False)

    def clear(self) -> None:
        handle = self._session._require_handle()
        status = self._session.ffi.raw.qb_bp_clear_all(handle)
        self._session.ffi.check_status(status)

    def list(self) -> list[BreakpointInfo]:
        handle = self._session._require_handle()
        count = ctypes.c_uint32()
        status = self._session.ffi.raw.qb_bp_list(handle, None, 0, ctypes.byref(count))
        self._session.ffi.check_status(status)
        n = int(count.value)
        if n == 0:
            return []
        buf = (CQbBreakpointInfo * n)()
        status = self._session.ffi.raw.qb_bp_list(handle, buf, n, ctypes.byref(count))
        self._session.ffi.check_status(status)
        return [buf[i].to_python() for i in range(int(count.value))]


class TraceView:
    """High-level wrapper for Rust-side fixed-capacity execution trace ring buffers."""

    def __init__(self, session: HeadlessSession) -> None:
        self._session = session

    def configure(self, flags: TraceFlags | int, capacity: int = 65_536) -> None:
        handle = self._session._require_handle()
        status = self._session.ffi.raw.qb_trace_configure(handle, int(flags), int(capacity))
        self._session.ffi.check_status(status)

    def disable(self) -> None:
        self.configure(TraceFlags.NONE, 0)

    def clear(self) -> None:
        handle = self._session._require_handle()
        status = self._session.ffi.raw.qb_trace_clear(handle)
        self._session.ffi.check_status(status)

    def stats(self) -> TraceStats:
        handle = self._session._require_handle()
        c_stats = CQbTraceStats()
        status = self._session.ffi.raw.qb_trace_stats(handle, ctypes.byref(c_stats))
        self._session.ffi.check_status(status)
        return c_stats.to_python()

    def drain_exec(self, max_entries: int = 4096) -> list[TraceExecEntry]:
        if max_entries <= 0:
            return []
        handle = self._session._require_handle()
        buf = (CQbTraceExecEntry * max_entries)()
        count = ctypes.c_uint32()
        status = self._session.ffi.raw.qb_drain_trace_exec(
            handle, buf, max_entries, ctypes.byref(count)
        )
        self._session.ffi.check_status(status)
        return [buf[i].to_python() for i in range(int(count.value))]

    def drain_io(self, max_entries: int = 4096) -> list[TraceIoEntry]:
        if max_entries <= 0:
            return []
        handle = self._session._require_handle()
        buf = (CQbTraceIoEntry * max_entries)()
        count = ctypes.c_uint32()
        status = self._session.ffi.raw.qb_drain_trace_io(
            handle, buf, max_entries, ctypes.byref(count)
        )
        self._session.ffi.check_status(status)
        return [buf[i].to_python() for i in range(int(count.value))]

    def drain_int(self, max_entries: int = 4096) -> list[TraceIntEntry]:
        if max_entries <= 0:
            return []
        handle = self._session._require_handle()
        buf = (CQbTraceIntEntry * max_entries)()
        count = ctypes.c_uint32()
        status = self._session.ffi.raw.qb_drain_trace_int(
            handle, buf, max_entries, ctypes.byref(count)
        )
        self._session.ffi.check_status(status)
        return [buf[i].to_python() for i in range(int(count.value))]

    def drain_dma(self, max_entries: int = 4096) -> list[TraceDmaEntry]:
        if max_entries <= 0:
            return []
        handle = self._session._require_handle()
        buf = (CQbTraceDmaEntry * max_entries)()
        count = ctypes.c_uint32()
        status = self._session.ffi.raw.qb_drain_trace_dma(
            handle, buf, max_entries, ctypes.byref(count)
        )
        self._session.ffi.check_status(status)
        return [buf[i].to_python() for i in range(int(count.value))]
