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