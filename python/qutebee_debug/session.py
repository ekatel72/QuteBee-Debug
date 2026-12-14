# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
from abc import ABC, abstractmethod
from datetime import datetime
from pathlib import Path
from typing import TypeVar

from ._ffi import CQbFrameMeta, FfiBinding, load_ffi_binding
from .errors import QuteBeeInvalidArgError, QuteBeeInvalidStateError
from .types import CaptureFlags, FrameMeta, ResetKind, RtcDateTime

_SessionT = TypeVar("_SessionT", bound="BaseSession")


def _resolve_capture_flags(
    *,
    render: bool,
    capture_flags: CaptureFlags | int | None,
) -> int:
    if capture_flags is not None:
        return int(capture_flags)
    return int(CaptureFlags.NONE if render else CaptureFlags.SKIP_RENDER)


class BaseSession(ABC):
    """Common session interface shared by `HeadlessSession` (FFI) and future `GuiSession` (IPC)."""

    @property
    @abstractmethod
    def is_closed(self) -> bool:
        ...

    @abstractmethod
    def step_frame(
        self,
        *,
        render: bool = True,
        capture_flags: CaptureFlags | int | None = None,
    ) -> FrameMeta:
        ...

    @abstractmethod
    def step_frames(
        self,
        count: int,
        *,
        render: bool = False,
        capture_flags: CaptureFlags | int | None = None,
    ) -> FrameMeta:
        ...

    @abstractmethod
    def reset(self, kind: ResetKind = ResetKind.HARD) -> None:
        ...

    @abstractmethod
    def reload_clean(self) -> None:
        ...

    @abstractmethod
    def close(self) -> None:
        ...

    def __enter__(self: _SessionT) -> _SessionT:
        if self.is_closed:
            raise QuteBeeInvalidStateError("Cannot enter a closed QuteBee session")
        return self

    def __exit__(self, exc_type, exc_val, exc_tb) -> None:
        self.close()


class HeadlessSession(BaseSession):
    """In-process headless PC-9801 session backed directly by `qutebee-ffi`."""

    def __init__(
        self,
        config_path: str | Path,
        *,
        deterministic_rtc: RtcDateTime | datetime | tuple[int, int, int, int, int, int] | None = None,
        disk_readonly: bool = True,
        fdd_force_write_protect: bool = False,
        skip_sf2: bool = False,
        disable_audio_synth: bool = False,
        archive_capacity: int = 0,
        lib_path: str | Path | None = None,
    ) -> None:
        self._ffi: FfiBinding = load_ffi_binding(lib_path)
        self._handle: ctypes.c_void_p | None = None
        self.config_path = Path(config_path)

        rtc = RtcDateTime.from_any(deterministic_rtc) if deterministic_rtc is not None else None
        c_opts = self._ffi.build_options(
            deterministic_rtc=rtc,
            disk_readonly=disk_readonly,
            fdd_force_write_protect=fdd_force_write_protect,
            skip_sf2=skip_sf2,
            disable_audio_synth=disable_audio_synth,
            archive_capacity=archive_capacity,
        )

        out_handle = ctypes.c_void_p()
        cfg_bytes = str(self.config_path).encode("utf-8")
        status = self._ffi.raw.qb_session_create_from_config(
            cfg_bytes,
            ctypes.byref(c_opts),
            ctypes.byref(out_handle),
        )
        self._ffi.check_status(status)
        if not out_handle.value:
            raise QuteBeeInvalidStateError(
                "qb_session_create_from_config returned QB_OK with a NULL handle"
            )
        self._handle = out_handle

    @property
    def is_closed(self) -> bool:
        return self._handle is None

    @property
    def ffi(self) -> FfiBinding:
        return self._ffi

    def _require_handle(self) -> ctypes.c_void_p:
        if self._handle is None:
            raise QuteBeeInvalidStateError("Session is already closed")
        return self._handle

    def step_frame(
        self,
        *,
        render: bool = True,
        capture_flags: CaptureFlags | int | None = None,
    ) -> FrameMeta:
        handle = self._require_handle()
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        meta = CQbFrameMeta()
        status = self._ffi.raw.qb_step_frame(handle, flags, ctypes.byref(meta))
        self._ffi.check_status(status)
        return meta.to_python()

    def step_frames(
        self,
        count: int,
        *,
        render: bool = False,
        capture_flags: CaptureFlags | int | None = None,
    ) -> FrameMeta:
        if count < 0 or count > 0xFFFF_FFFF:
            raise QuteBeeInvalidArgError(f"count must be in 0..=2^32-1, got {count}")
        handle = self._require_handle()
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        meta = CQbFrameMeta()
        status = self._ffi.raw.qb_step_frames(handle, count, flags, ctypes.byref(meta))
        self._ffi.check_status(status)
        return meta.to_python()

    def reset(self, kind: ResetKind = ResetKind.HARD) -> None:
        handle = self._require_handle()
        status = self._ffi.raw.qb_session_reset(handle, int(kind))
        self._ffi.check_status(status)

    def reload_clean(self) -> None:
        handle = self._require_handle()
        status = self._ffi.raw.qb_session_reload_clean(handle)
        self._ffi.check_status(status)

    def close(self) -> None:
        handle = self._handle
        if handle is not None:
            self._handle = None
            self._ffi.raw.qb_session_destroy(handle)

    def __del__(self) -> None:
        try:
            self.close()
        except Exception:
            # Never raise during interpreter shutdown / GC finalization.
            pass


class QuteBee:
    """Entry-point factory for creating QuteBee-Debug sessions."""

    @staticmethod
    def headless(
        config_path: str | Path,
        *,
        deterministic_rtc: RtcDateTime | datetime | tuple[int, int, int, int, int, int] | None = None,
        disk_readonly: bool = True,
        fdd_force_write_protect: bool = False,
        skip_sf2: bool = False,
        disable_audio_synth: bool = False,
        archive_capacity: int = 0,
        lib_path: str | Path | None = None,
    ) -> HeadlessSession:
        return HeadlessSession(
            config_path,
            deterministic_rtc=deterministic_rtc,
            disk_readonly=disk_readonly,
            fdd_force_write_protect=fdd_force_write_protect,
            skip_sf2=skip_sf2,
            disable_audio_synth=disable_audio_synth,
            archive_capacity=archive_capacity,
            lib_path=lib_path,
        )