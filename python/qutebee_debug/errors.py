# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

from enum import IntEnum

class QbStatus(IntEnum):
    OK = 0
    ERR_INVALID_ARG = -1
    ERR_NULL_PTR = -2
    ERR_IO = -3
    ERR_CONFIG = -4
    ERR_INVALID_STATE = -5
    ERR_BUFFER_TOO_SMALL = -6
    ERR_INTERNAL_PANIC = -7
    ERR_UTF8 = -8
    ERR_UNSUPPORTED = -9


class QuteBeeError(RuntimeError):
    """Base exception for all QuteBee-Debug errors."""

    def __init__(self, message: str, status: int | None = None) -> None:
        super().__init__(message)
        self.status = status


class QuteBeeLibraryNotFoundError(QuteBeeError):
    """Raised when libqutebee_ffi shared library cannot be located."""


class QuteBeeAbiMismatchError(QuteBeeError):
    """Raised when the loaded shared library ABI or struct layout does not match Python bindings."""


class QuteBeeInvalidArgError(QuteBeeError, ValueError):
    """Raised on QB_ERR_INVALID_ARG."""


class QuteBeeNullPointerError(QuteBeeError):
    """Raised on QB_ERR_NULL_PTR."""


class QuteBeeIoError(QuteBeeError, OSError):
    """Raised on QB_ERR_IO."""


class QuteBeeConfigError(QuteBeeError):
    """Raised on QB_ERR_CONFIG."""


class QuteBeeInvalidStateError(QuteBeeError):
    """Raised on QB_ERR_INVALID_STATE (or operations on a closed session)."""


class QuteBeeBufferTooSmallError(QuteBeeError):
    """Raised on QB_ERR_BUFFER_TOO_SMALL."""


class QuteBeePanicError(QuteBeeError):
    """Raised on QB_ERR_INTERNAL_PANIC (Rust panic caught at FFI boundary)."""


class QuteBeeUtf8Error(QuteBeeError, UnicodeError):
    """Raised on QB_ERR_UTF8."""


class QuteBeeUnsupportedError(QuteBeeError, NotImplementedError):
    """Raised on QB_ERR_UNSUPPORTED."""


class QuteBeeTimeoutError(QuteBeeError, TimeoutError):
    """Raised when a polling helper such as `wait_for_text()` exceeds its frame timeout."""

_STATUS_TO_EXC: dict[int, type[QuteBeeError]] = {
    int(QbStatus.ERR_INVALID_ARG): QuteBeeInvalidArgError,
    int(QbStatus.ERR_NULL_PTR): QuteBeeNullPointerError,
    int(QbStatus.ERR_IO): QuteBeeIoError,
    int(QbStatus.ERR_CONFIG): QuteBeeConfigError,
    int(QbStatus.ERR_INVALID_STATE): QuteBeeInvalidStateError,
    int(QbStatus.ERR_BUFFER_TOO_SMALL): QuteBeeBufferTooSmallError,
    int(QbStatus.ERR_INTERNAL_PANIC): QuteBeePanicError,
    int(QbStatus.ERR_UTF8): QuteBeeUtf8Error,
    int(QbStatus.ERR_UNSUPPORTED): QuteBeeUnsupportedError,
}


def status_to_exception(status: int, message: str) -> QuteBeeError:
    exc_cls = _STATUS_TO_EXC.get(int(status), QuteBeeError)
    detail = message.strip() if message else f"QuteBee FFI error (status={status})"
    return exc_cls(detail, status=int(status))