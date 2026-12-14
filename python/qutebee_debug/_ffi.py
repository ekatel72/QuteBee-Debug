# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
import os
import sys
from pathlib import Path

from .errors import (
    QbStatus,
    QuteBeeAbiMismatchError,
    QuteBeeLibraryNotFoundError,
    status_to_exception,
)
from .types import DiskActivityKind, FrameMeta, RtcDateTime, StopReason

EXPECTED_FFI_ABI_VERSION = 1
EXPECTED_SNAPSHOT_ABI_VERSION = 1


class CQbRtcDateTime(ctypes.Structure):
    _fields_ = [
        ("year", ctypes.c_int32),
        ("month", ctypes.c_uint32),
        ("day", ctypes.c_uint32),
        ("hour", ctypes.c_uint32),
        ("minute", ctypes.c_uint32),
        ("second", ctypes.c_uint32),
    ]


class CQbSessionOptions(ctypes.Structure):
    _fields_ = [
        ("struct_size", ctypes.c_uint32),
        ("use_deterministic_rtc", ctypes.c_uint8),
        ("disk_readonly", ctypes.c_uint8),
        ("fdd_force_write_protect", ctypes.c_uint8),
        ("skip_sf2", ctypes.c_uint8),
        ("disable_audio_synth", ctypes.c_uint8),
        ("_pad0", ctypes.c_uint8 * 3),
        ("rtc_datetime", CQbRtcDateTime),
        ("archive_capacity", ctypes.c_uint32),
    ]


class CQbFrameMeta(ctypes.Structure):
    _fields_ = [
        ("frame_number", ctypes.c_uint64),
        ("total_cycles", ctypes.c_uint64),
        ("executed_instructions", ctypes.c_uint64),
        ("executed_cycles", ctypes.c_uint64),
        ("target_frame_rate_hz", ctypes.c_double),
        ("stop_reason", ctypes.c_uint32),
        ("break_id", ctypes.c_uint32),
        ("fdd_activity", ctypes.c_uint8 * 2),
        ("hdd_activity", ctypes.c_uint8 * 2),
        ("_pad", ctypes.c_uint8 * 4),
    ]

    def to_python(self) -> FrameMeta:
        return FrameMeta(
            frame_number=int(self.frame_number),
            total_cycles=int(self.total_cycles),
            executed_instructions=int(self.executed_instructions),
            executed_cycles=int(self.executed_cycles),
            target_frame_rate_hz=float(self.target_frame_rate_hz),
            stop_reason=StopReason(int(self.stop_reason)),
            break_id=int(self.break_id),
            fdd_activity=(
                DiskActivityKind(int(self.fdd_activity[0])),
                DiskActivityKind(int(self.fdd_activity[1])),
            ),
            hdd_activity=(
                DiskActivityKind(int(self.hdd_activity[0])),
                DiskActivityKind(int(self.hdd_activity[1])),
            ),
        )


def shared_library_filename() -> str:
    if sys.platform == "darwin":
        return "libqutebee_ffi.dylib"
    if sys.platform == "win32":
        return "qutebee_ffi.dll"
    return "libqutebee_ffi.so"


def find_ffi_library(explicit_path: str | Path | None = None) -> Path:
    """Resolves the `qutebee-ffi` shared library path.

    Search order:
      1. `explicit_path` argument (if supplied)
      2. `QUTEBEE_FFI_LIB` environment variable
      3. Bundled library inside `qutebee_debug/` or `qutebee_debug/_libs/`
      4. Cargo workspace `target/release/`
      5. Cargo workspace `target/debug/`
    """
    if explicit_path is not None:
        p = Path(explicit_path).expanduser().resolve()
        if not p.is_file():
            raise QuteBeeLibraryNotFoundError(f"Explicit QuteBee FFI library not found: {p}")
        return p

    env_val = os.environ.get("QUTEBEE_FFI_LIB", "").strip()
    if env_val:
        p = Path(env_val).expanduser().resolve()
        if not p.is_file():
            raise QuteBeeLibraryNotFoundError(
                f"QUTEBEE_FFI_LIB points to a non-existent file: {p}"
            )
        return p

    lib_name = shared_library_filename()
    pkg_dir = Path(__file__).resolve().parent
    # Layout: <repo>/python/qutebee_debug/_ffi.py -> repo_root = pkg_dir.parent.parent
    repo_root = pkg_dir.parent.parent

    candidates = [
        pkg_dir / "_libs" / lib_name,
        pkg_dir / lib_name,
        repo_root / "target" / "release" / lib_name,
        repo_root / "target" / "debug" / lib_name,
        Path.cwd() / "target" / "release" / lib_name,
        Path.cwd() / "target" / "debug" / lib_name,
    ]
    for candidate in candidates:
        if candidate.is_file():
            return candidate

    searched = "\n  - ".join(str(c) for c in candidates)
    raise QuteBeeLibraryNotFoundError(
        f"Could not find {lib_name}. Build it with `cargo build --release -p qutebee-ffi` "
        f"or set QUTEBEE_FFI_LIB.\nSearched:\n  - {searched}"
    )


class FfiBinding:
    """Low-level `ctypes` wrapper around `qutebee-ffi` with ABI validation."""

    def __init__(self, lib_path: Path) -> None:
        self.lib_path = lib_path
        self._lib = ctypes.CDLL(str(lib_path))
        self._configure_signatures()
        self._verify_abi()

    def _configure_signatures(self) -> None:
        lib = self._lib

        # ABI & layout queries
        lib.qb_abi_version.argtypes = []
        lib.qb_abi_version.restype = ctypes.c_uint32

        lib.qb_snapshot_abi_version.argtypes = []
        lib.qb_snapshot_abi_version.restype = ctypes.c_uint32

        lib.qb_session_options_struct_size.argtypes = []
        lib.qb_session_options_struct_size.restype = ctypes.c_size_t

        lib.qb_frame_meta_struct_size.argtypes = []
        lib.qb_frame_meta_struct_size.restype = ctypes.c_size_t

        lib.qb_snapshot_struct_size.argtypes = []
        lib.qb_snapshot_struct_size.restype = ctypes.c_size_t

        # Error inspection
        lib.qb_last_error_message.argtypes = []
        lib.qb_last_error_message.restype = ctypes.c_char_p

        lib.qb_clear_last_error.argtypes = []
        lib.qb_clear_last_error.restype = None

        lib.qb_last_error_copy.argtypes = [
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_last_error_copy.restype = ctypes.c_int32

        # Lifecycle
        lib.qb_session_options_default.argtypes = [ctypes.POINTER(CQbSessionOptions)]
        lib.qb_session_options_default.restype = ctypes.c_int32

        lib.qb_session_create_from_config.argtypes = [
            ctypes.c_char_p,
            ctypes.POINTER(CQbSessionOptions),
            ctypes.POINTER(ctypes.c_void_p),
        ]
        lib.qb_session_create_from_config.restype = ctypes.c_int32

        lib.qb_session_reset.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        lib.qb_session_reset.restype = ctypes.c_int32

        lib.qb_session_reload_clean.argtypes = [ctypes.c_void_p]
        lib.qb_session_reload_clean.restype = ctypes.c_int32

        lib.qb_session_destroy.argtypes = [ctypes.c_void_p]
        lib.qb_session_destroy.restype = None

        # Execution
        lib.qb_step_frame.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.POINTER(CQbFrameMeta),
        ]
        lib.qb_step_frame.restype = ctypes.c_int32

        lib.qb_step_frames.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.POINTER(CQbFrameMeta),
        ]
        lib.qb_step_frames.restype = ctypes.c_int32

    def _verify_abi(self) -> None:
        ffi_ver = int(self._lib.qb_abi_version())
        if ffi_ver != EXPECTED_FFI_ABI_VERSION:
            raise QuteBeeAbiMismatchError(
                f"qutebee-ffi ABI version mismatch: library={ffi_ver}, "
                f"python={EXPECTED_FFI_ABI_VERSION} ({self.lib_path})"
            )

        snap_ver = int(self._lib.qb_snapshot_abi_version())
        if snap_ver != EXPECTED_SNAPSHOT_ABI_VERSION:
            raise QuteBeeAbiMismatchError(
                f"SystemSnapshot ABI version mismatch: library={snap_ver}, "
                f"python={EXPECTED_SNAPSHOT_ABI_VERSION} ({self.lib_path})"
            )

        opts_sz = int(self._lib.qb_session_options_struct_size())
        py_opts_sz = ctypes.sizeof(CQbSessionOptions)
        if opts_sz != py_opts_sz:
            raise QuteBeeAbiMismatchError(
                f"QbSessionOptions size mismatch: library={opts_sz}, python={py_opts_sz}"
            )

        meta_sz = int(self._lib.qb_frame_meta_struct_size())
        py_meta_sz = ctypes.sizeof(CQbFrameMeta)
        if meta_sz != py_meta_sz:
            raise QuteBeeAbiMismatchError(
                f"QbFrameMeta size mismatch: library={meta_sz}, python={py_meta_sz}"
            )

    @property
    def raw(self) -> ctypes.CDLL:
        return self._lib

    def abi_version(self) -> int:
        return int(self._lib.qb_abi_version())

    def snapshot_abi_version(self) -> int:
        return int(self._lib.qb_snapshot_abi_version())

    def snapshot_struct_size(self) -> int:
        return int(self._lib.qb_snapshot_struct_size())

    def last_error_message(self) -> str:
        raw_bytes: bytes | None = self._lib.qb_last_error_message()
        if not raw_bytes:
            return ""
        return raw_bytes.decode("utf-8", errors="replace")

    def check_status(self, status: int) -> None:
        if status != int(QbStatus.OK):
            raise status_to_exception(status, self.last_error_message())

    def build_options(
        self,
        *,
        deterministic_rtc: RtcDateTime | None,
        disk_readonly: bool,
        fdd_force_write_protect: bool,
        skip_sf2: bool,
        disable_audio_synth: bool,
        archive_capacity: int,
    ) -> CQbSessionOptions:
        opts = CQbSessionOptions()
        self.check_status(self._lib.qb_session_options_default(ctypes.byref(opts)))
        opts.disk_readonly = 1 if disk_readonly else 0
        opts.fdd_force_write_protect = 1 if fdd_force_write_protect else 0
        opts.skip_sf2 = 1 if skip_sf2 else 0
        opts.disable_audio_synth = 1 if disable_audio_synth else 0
        if archive_capacity < 0 or archive_capacity > 0xFFFF_FFFF:
            raise status_to_exception(
                int(QbStatus.ERR_INVALID_ARG),
                f"archive_capacity out of u32 range: {archive_capacity}",
            )
        opts.archive_capacity = archive_capacity
        if deterministic_rtc is not None:
            opts.use_deterministic_rtc = 1
            opts.rtc_datetime = CQbRtcDateTime(
                year=deterministic_rtc.year,
                month=deterministic_rtc.month,
                day=deterministic_rtc.day,
                hour=deterministic_rtc.hour,
                minute=deterministic_rtc.minute,
                second=deterministic_rtc.second,
            )
        else:
            opts.use_deterministic_rtc = 0
        return opts


_DEFAULT_BINDINGS: dict[Path, FfiBinding] = {}


def load_ffi_binding(lib_path: str | Path | None = None) -> FfiBinding:
    resolved = find_ffi_library(lib_path)
    cached = _DEFAULT_BINDINGS.get(resolved)
    if cached is not None:
        return cached
    binding = FfiBinding(resolved)
    _DEFAULT_BINDINGS[resolved] = binding
    return binding