# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

from ._ffi import EXPECTED_FFI_ABI_VERSION, EXPECTED_SNAPSHOT_ABI_VERSION, load_ffi_binding
from .errors import (
    QbStatus,
    QuteBeeAbiMismatchError,
    QuteBeeBufferTooSmallError,
    QuteBeeConfigError,
    QuteBeeError,
    QuteBeeInvalidArgError,
    QuteBeeInvalidStateError,
    QuteBeeIoError,
    QuteBeeLibraryNotFoundError,
    QuteBeeNullPointerError,
    QuteBeePanicError,
    QuteBeeUnsupportedError,
    QuteBeeUtf8Error,
)
from .session import BaseSession, HeadlessSession, QuteBee
from .types import (
    CaptureFlags,
    DiskActivityKind,
    FrameMeta,
    ResetKind,
    RtcDateTime,
    StopReason,
)

__all__ = [
    "EXPECTED_FFI_ABI_VERSION",
    "EXPECTED_SNAPSHOT_ABI_VERSION",
    "load_ffi_binding",
    "QbStatus",
    "QuteBeeError",
    "QuteBeeLibraryNotFoundError",
    "QuteBeeAbiMismatchError",
    "QuteBeeInvalidArgError",
    "QuteBeeNullPointerError",
    "QuteBeeIoError",
    "QuteBeeConfigError",
    "QuteBeeInvalidStateError",
    "QuteBeeBufferTooSmallError",
    "QuteBeePanicError",
    "QuteBeeUtf8Error",
    "QuteBeeUnsupportedError",
    "BaseSession",
    "HeadlessSession",
    "QuteBee",
    "CaptureFlags",
    "DiskActivityKind",
    "FrameMeta",
    "ResetKind",
    "RtcDateTime",
    "StopReason",
]