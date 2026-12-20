# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import struct
from typing import TYPE_CHECKING, overload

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
    QB_INT_FILTER_AH,
    QB_INT_FILTER_AX,
    QB_IRQ_TRIGGER_DELIVERED,
    QB_IRQ_TRIGGER_RAISED,
    CCpuRegPatch,
    CQbBreakpointSpec,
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
    from .session import BaseSession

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


class _Reg16:
    """Data descriptor for a read/write 16-bit architectural CPU register."""

    __slots__ = ("_name",)

    def __init__(self, name: str) -> None:
        self._name = name

    @overload
    def __get__(self, instance: None, owner: type[RegistersView]) -> _Reg16: ...

    @overload
    def __get__(self, instance: RegistersView, owner: type[RegistersView]) -> int: ...

    def __get__(
        self, instance: RegistersView | None, owner: type[RegistersView]
    ) -> int | _Reg16:
        if instance is None:
            return self
        return int(getattr(instance._cpu(), self._name))

    def __set__(self, instance: RegistersView, value: int) -> None:
        instance.update(**{self._name: value})


class _Reg8:
    """Read-only data descriptor for an 8-bit low/high slice of a 16-bit register."""

    __slots__ = ("_parent", "_shift")

    def __init__(self, parent: str, shift: int) -> None:
        self._parent = parent
        self._shift = shift

    @overload
    def __get__(self, instance: None, owner: type[RegistersView]) -> _Reg8: ...

    @overload
    def __get__(self, instance: RegistersView, owner: type[RegistersView]) -> int: ...

    def __get__(
        self, instance: RegistersView | None, owner: type[RegistersView]
    ) -> int | _Reg8:
        if instance is None:
            return self
        return (int(getattr(instance._cpu(), self._parent)) >> self._shift) & 0xFF

    def __set__(self, instance: RegistersView, value: int) -> None:
        raise AttributeError("8-bit CPU register view is read-only; assign the 16-bit register")


class RegistersView:
    """Property-based view for reading and mutating 16-bit CPU registers and FLAGS."""

    def __init__(self, session: BaseSession) -> None:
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
        self._session._apply_cpu_patch(patch)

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
    ax = _Reg16("ax")
    bx = _Reg16("bx")
    cx = _Reg16("cx")
    dx = _Reg16("dx")
    sp = _Reg16("sp")
    bp = _Reg16("bp")
    si = _Reg16("si")
    di = _Reg16("di")
    es = _Reg16("es")
    cs = _Reg16("cs")
    ss = _Reg16("ss")
    ds = _Reg16("ds")
    ip = _Reg16("ip")
    flags = _Reg16("flags")

    # --- 8-bit & derived read-only conveniences ---
    al = _Reg8("ax", 0)
    ah = _Reg8("ax", 8)
    bl = _Reg8("bx", 0)
    bh = _Reg8("bx", 8)
    cl = _Reg8("cx", 0)
    ch = _Reg8("cx", 8)
    dl = _Reg8("dx", 0)
    dh = _Reg8("dx", 8)

    @property
    def phys_pc(self) -> int:
        return int(self._cpu().phys_pc)

    @property
    def cycles(self) -> int:
        return int(self._cpu().cycles)


class MemoryView:
    """High-level memory, VRAM, CP932/Shift-JIS string, hex dump, and pattern search helper."""

    def __init__(self, session: BaseSession) -> None:
        self._session = session

    def read_phys(self, addr24: int, length: int) -> bytes:
        if length < 0:
            raise QuteBeeInvalidArgError(f"length must be >= 0, got {length}")
        if length == 0:
            return b""
        return self._session._peek_phys(int(addr24), int(length))

    def write_phys(self, addr24: int, data: bytes | bytearray | memoryview) -> None:
        raw = bytes(data)
        if not raw:
            return
        self._session._poke_phys(int(addr24), raw)

    def read_bytes(self, seg: int, off: int, length: int) -> bytes:
        if length < 0:
            raise QuteBeeInvalidArgError(f"length must be >= 0, got {length}")
        if length == 0:
            return b""
        return self._session._peek_seg_off(int(seg) & 0xFFFF, int(off) & 0xFFFF, int(length))

    def write_bytes(self, seg: int, off: int, data: bytes | bytearray | memoryview) -> None:
        raw = bytes(data)
        if not raw:
            return
        self._session._poke_seg_off(int(seg) & 0xFFFF, int(off) & 0xFFFF, raw)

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
            lines.append(
                f"{seg:04X}:{cur_off:04X}  {hex_part:<{bytes_per_line * 3 - 1}}  |{ascii_part}|"
            )
        return "\n".join(lines)

    def read_tvram(self) -> bytes:
        return self._session._read_tvram()

    def read_gram_plane(self, bank: int, plane: int) -> bytes:
        return self._session._read_gram_plane(int(bank), int(plane))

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
        mask_bytes: bytes | None = None
        if mask is not None:
            mask_bytes = bytes(mask)
            if len(mask_bytes) != len(pat_bytes):
                raise QuteBeeInvalidArgError("mask length must match pattern length")
        return self._session._search_memory(
            int(start_phys),
            int(end_phys),
            pat_bytes,
            mask_bytes,
            int(max_hits),
        )


class BreakpointManager:
    """High-level manager for Rust-side breakpoints and watchpoints."""

    def __init__(self, session: BaseSession) -> None:
        self._session = session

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
        return self._session._bp_add(spec)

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
        return self._session._bp_add(spec)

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
        return self._session._bp_add(spec)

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
        return self._session._bp_add(spec)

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
        return self._session._bp_add(spec)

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
        return self._session._bp_add(spec)

    def remove(self, bp_id: int) -> None:
        self._session._bp_remove(int(bp_id))

    def set_enabled(self, bp_id: int, enabled: bool) -> None:
        self._session._bp_set_enabled(int(bp_id), bool(enabled))

    def enable(self, bp_id: int) -> None:
        self.set_enabled(bp_id, True)

    def disable(self, bp_id: int) -> None:
        self.set_enabled(bp_id, False)

    def clear(self) -> None:
        self._session._bp_clear_all()

    def list(self) -> list[BreakpointInfo]:
        return self._session._bp_list()


class TraceView:
    """High-level wrapper for Rust-side fixed-capacity execution trace ring buffers."""

    def __init__(self, session: BaseSession) -> None:
        self._session = session

    def configure(self, flags: TraceFlags | int, capacity: int = 65_536) -> None:
        self._session._trace_configure(int(flags), int(capacity))

    def disable(self) -> None:
        self.configure(TraceFlags.NONE, 0)

    def clear(self) -> None:
        self._session._trace_clear()

    def stats(self) -> TraceStats:
        return self._session._trace_stats()

    def drain_exec(self, max_entries: int = 4096) -> list[TraceExecEntry]:
        if max_entries <= 0:
            return []
        return self._session._trace_drain_exec(int(max_entries))

    def drain_io(self, max_entries: int = 4096) -> list[TraceIoEntry]:
        if max_entries <= 0:
            return []
        return self._session._trace_drain_io(int(max_entries))

    def drain_int(self, max_entries: int = 4096) -> list[TraceIntEntry]:
        if max_entries <= 0:
            return []
        return self._session._trace_drain_int(int(max_entries))

    def drain_dma(self, max_entries: int = 4096) -> list[TraceDmaEntry]:
        if max_entries <= 0:
            return []
        return self._session._trace_drain_dma(int(max_entries))