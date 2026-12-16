# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime
from enum import IntEnum, IntFlag


class ResetKind(IntEnum):
    SOFT = 0
    HARD = 1


class StopReason(IntEnum):
    FRAME_COMPLETE = 0
    CYCLE_BUDGET = 1
    STEP_COMPLETE = 2
    OBSERVER_BREAK = 3
    CPU_HALTED = 4
    CPU_RESET = 5


class DiskActivityKind(IntEnum):
    IDLE = 0
    READ = 1
    WRITE = 2


class CaptureFlags(IntFlag):
    NONE = 0
    SKIP_RENDER = 1 << 0
    TVRAM = 1 << 1
    PALETTE = 1 << 2
    SNAPSHOT = 1 << 3
    TEXT_UTF8 = 1 << 4


class RunFlags(IntFlag):
    NONE = 0
    STOP_ON_HALT = 1 << 0
    STOP_ON_CPU_RESET = 1 << 1


class CpuFlag(IntFlag):
    """x86 / V30 / 80286 architectural FLAGS register bit positions."""

    CF = 1 << 0
    PF = 1 << 2
    AF = 1 << 4
    ZF = 1 << 6
    SF = 1 << 7
    TF = 1 << 8
    IF = 1 << 9
    DF = 1 << 10
    OF = 1 << 11
    NT = 1 << 14


class BreakpointKind(IntEnum):
    EXEC_CS_IP = 1
    EXEC_PHYS = 2
    MEMORY = 3
    IO = 4
    SOFT_INT = 5
    IRQ = 6


class AccessKind(IntFlag):
    READ = 1 << 0
    WRITE = 1 << 1
    READ_WRITE = READ | WRITE


class IoTargetFilter(IntEnum):
    ANY = 0
    ONBOARD = 1
    CBUS_ANY = 2
    CBUS_SLOT = 3
    UNMAPPED = 4


class TraceFlags(IntFlag):
    NONE = 0
    EXEC = 1 << 0
    IO = 1 << 1
    INT = 1 << 2
    DMA = 1 << 3
    ALL = EXEC | IO | INT | DMA


class TraceIntKind(IntEnum):
    SOFTWARE = 0
    IRQ_RAISED = 1
    IRQ_DELIVERED = 2


class TraceDmaDir(IntEnum):
    VERIFY = 0
    WRITE_TO_MEM = 1
    READ_FROM_MEM = 2


class ControlMode(IntEnum):
    FREE_RUN = 0
    PAUSED = 1
    EXTERNAL_STEPPING = 2


@dataclass(frozen=True, slots=True)
class RtcDateTime:
    year: int = 1992
    month: int = 1
    day: int = 1
    hour: int = 0
    minute: int = 0
    second: int = 0

    @classmethod
    def from_any(
        cls,
        value: RtcDateTime | datetime | tuple[int, int, int, int, int, int],
    ) -> RtcDateTime:
        if isinstance(value, cls):
            return value
        if isinstance(value, datetime):
            return cls(
                year=value.year,
                month=value.month,
                day=value.day,
                hour=value.hour,
                minute=value.minute,
                second=value.second,
            )
        if isinstance(value, tuple) and len(value) == 6:
            y, mo, d, h, mi, s = value
            return cls(int(y), int(mo), int(d), int(h), int(mi), int(s))
        raise TypeError(
            "deterministic_rtc must be RtcDateTime, datetime, or a 6-tuple (Y, M, D, h, m, s)"
        )


@dataclass(frozen=True, slots=True)
class FrameMeta:
    frame_number: int
    total_cycles: int
    executed_instructions: int
    executed_cycles: int
    target_frame_rate_hz: float
    stop_reason: StopReason
    break_id: int
    fdd_activity: tuple[DiskActivityKind, DiskActivityKind]
    hdd_activity: tuple[DiskActivityKind, DiskActivityKind]


@dataclass(frozen=True, slots=True)
class RunResult:
    executed_instructions: int
    executed_cycles: int
    total_cycles: int
    stop_reason: StopReason
    break_id: int


@dataclass(frozen=True, slots=True)
class BreakpointInfo:
    id: int
    kind: BreakpointKind
    enabled: bool
    temporary: bool
    ignore_count: int
    hit_count: int
    addr_start: int
    addr_end: int
    seg_or_port_start: int
    off_or_port_end: int
    access_mask: AccessKind
    flags: int
    int_or_irq: int
    int_ah_or_slot: int
    int_ax: int


@dataclass(frozen=True, slots=True)
class TraceExecEntry:
    total_cycles: int
    phys_pc: int
    cs: int
    ip: int
    instr_cycles: int
    opcode: int


@dataclass(frozen=True, slots=True)
class TraceIoEntry:
    total_cycles: int
    port: int
    value: int
    width: int
    is_write: bool
    target_kind: int
    cbus_slot: int


@dataclass(frozen=True, slots=True)
class TraceIntEntry:
    total_cycles: int
    cs: int
    ip: int
    ax: int
    int_num: int
    kind: TraceIntKind


@dataclass(frozen=True, slots=True)
class TraceDmaEntry:
    total_cycles: int
    phys_addr24: int
    ch: int
    byte_val: int
    dir: TraceDmaDir
    is_tc: bool


@dataclass(frozen=True, slots=True)
class TraceStats:
    flags: TraceFlags
    capacity: int
    exec_len: int
    io_len: int
    int_len: int
    dma_len: int
    dropped_exec: int
    dropped_io: int
    dropped_int: int
    dropped_dma: int


@dataclass(frozen=True, slots=True)
class DisasmLine:
    seg: int
    off: int
    raw_bytes: bytes
    text: str

    def __str__(self) -> str:
        hex_str = self.raw_bytes.hex().upper()
        return f"{self.seg:04X}:{self.off:04X}  {hex_str:<16}  {self.text}"

@dataclass(frozen=True, slots=True)
class GuiControlState:
    mode: ControlMode
    client_connected: bool
    cs: int
    ip: int
    last_stop_reason: StopReason
    last_break_id: int
    frame_number: int
    total_cycles: int