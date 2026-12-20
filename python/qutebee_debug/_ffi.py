# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
import os
import sys
import threading
from pathlib import Path
from typing import Any

from ._snapshot_ctypes import (
    CCpuRegPatch,
    CQbBreakpointInfo,
    CQbBreakpointSpec,
    CQbRunResult,
    CQbTraceDmaEntry,
    CQbTraceExecEntry,
    CQbTraceIntEntry,
    CQbTraceIoEntry,
    CQbTraceStats,
    CSystemSnapshot,
)
from .errors import (
    QbStatus,
    QuteBeeAbiMismatchError,
    QuteBeeLibraryNotFoundError,
    status_to_exception,
)
from .types import DisasmLine, DiskActivityKind, FrameMeta, RtcDateTime, StopReason
from ._utils import parse_disasm_tsv

EXPECTED_FFI_ABI_VERSION = 3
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


_VOID_P = ctypes.c_void_p
_CHAR_P = ctypes.c_char_p
_U8 = ctypes.c_uint8
_U16 = ctypes.c_uint16
_U32 = ctypes.c_uint32
_I32 = ctypes.c_int32
_U64 = ctypes.c_uint64
_SIZE = ctypes.c_size_t
_P_U8 = ctypes.POINTER(ctypes.c_uint8)
_P_U32 = ctypes.POINTER(ctypes.c_uint32)
_P_SIZE = ctypes.POINTER(ctypes.c_size_t)
_P_VOID_P = ctypes.POINTER(ctypes.c_void_p)
_PP_U32 = ctypes.POINTER(ctypes.POINTER(ctypes.c_uint32))
_PP_F32 = ctypes.POINTER(ctypes.POINTER(ctypes.c_float))

# Declarative C ABI signature table: (symbol_name, argtypes, restype)
_FFI_SIGNATURES: tuple[tuple[str, list[Any], Any], ...] = (
    # ABI & layout queries
    ("qb_abi_version", [], _U32),
    ("qb_snapshot_abi_version", [], _U32),
    ("qb_session_options_struct_size", [], _SIZE),
    ("qb_frame_meta_struct_size", [], _SIZE),
    ("qb_snapshot_struct_size", [], _SIZE),
    ("qb_cpu_reg_patch_struct_size", [], _SIZE),
    ("qb_run_result_struct_size", [], _SIZE),
    ("qb_bp_spec_struct_size", [], _SIZE),
    ("qb_bp_info_struct_size", [], _SIZE),
    # Error inspection
    ("qb_last_error_message", [], _CHAR_P),
    ("qb_clear_last_error", [], None),
    ("qb_last_error_copy", [_P_U8, _U32, _P_U32], _I32),
    # Lifecycle
    ("qb_session_options_default", [ctypes.POINTER(CQbSessionOptions)], _I32),
    ("qb_session_create_from_config", [_CHAR_P, ctypes.POINTER(CQbSessionOptions), _P_VOID_P], _I32),
    ("qb_session_reset", [_VOID_P, _U32], _I32),
    ("qb_session_reload_clean", [_VOID_P], _I32),
    ("qb_session_destroy", [_VOID_P], None),
    # Frame execution
    ("qb_step_frame", [_VOID_P, _U32, ctypes.POINTER(CQbFrameMeta)], _I32),
    ("qb_step_frames", [_VOID_P, _U32, _U32, ctypes.POINTER(CQbFrameMeta)], _I32),
    # D3: Input
    ("qb_push_key", [_VOID_P, _U8, _U8, _U64], _I32),
    ("qb_push_mouse_move", [_VOID_P, _I32, _I32], _I32),
    ("qb_push_mouse_button", [_VOID_P, _U8, _U8], _I32),
    ("qb_clear_pending_inputs", [_VOID_P], _I32),
    # D3: Floppy Disk
    ("qb_insert_floppy_file", [_VOID_P, _U32, _CHAR_P, _U8], _I32),
    ("qb_insert_floppy_bytes", [_VOID_P, _U32, _P_U8, _SIZE, _U8], _I32),
    ("qb_eject_floppy", [_VOID_P, _U32], _I32),
    ("qb_set_floppy_write_protected", [_VOID_P, _U32, _U8], _I32),
    # D3: Zero-copy outputs & text
    ("qb_borrow_framebuffer", [_VOID_P, _PP_U32, _P_U32, _P_U32, _P_U32], _I32),
    ("qb_copy_framebuffer_rgba", [_VOID_P, _P_U8, _SIZE, _P_SIZE], _I32),
    ("qb_borrow_audio_f32", [_VOID_P, _PP_F32, _P_U32, _P_U32], _I32),
    ("qb_read_text_screen_utf8", [_VOID_P, _U8, _P_U8, _U32, _P_U32], _I32),
    # D3: FrameArchive
    ("qb_archive_configure", [_VOID_P, _U32], _I32),
    ("qb_archive_clear", [_VOID_P], _I32),
    ("qb_archive_len", [_VOID_P, _P_U32, _P_U32], _I32),
    ("qb_archive_get_meta", [_VOID_P, _U32, ctypes.POINTER(CQbFrameMeta)], _I32),
    ("qb_archive_borrow_framebuffer", [_VOID_P, _U32, _PP_U32, _P_U32, _P_U32, _P_U32], _I32),
    ("qb_archive_borrow_audio_f32", [_VOID_P, _U32, _PP_F32, _P_U32, _P_U32], _I32),
    ("qb_archive_read_text_utf8", [_VOID_P, _U32, _P_U8, _U32, _P_U32], _I32),
    ("qb_archive_export_dir", [_VOID_P, _CHAR_P], _I32),
    # D4: Fine-grained execution
    ("qb_step_instruction", [_VOID_P, ctypes.POINTER(CQbRunResult)], _I32),
    ("qb_step_over", [_VOID_P, _U64, ctypes.POINTER(CQbRunResult)], _I32),
    ("qb_run_cycles", [_VOID_P, _U64, _U32, ctypes.POINTER(CQbRunResult)], _I32),
    ("qb_run_until_break", [_VOID_P, _U32, _U32, ctypes.POINTER(CQbRunResult)], _I32),
    # D4: State inspection, mutation, search & disassembly
    ("qb_snapshot", [_VOID_P, ctypes.POINTER(CSystemSnapshot)], _I32),
    ("qb_set_cpu_regs", [_VOID_P, ctypes.POINTER(CCpuRegPatch)], _I32),
    ("qb_peek_phys", [_VOID_P, _U32, _P_U8, _SIZE], _I32),
    ("qb_poke_phys", [_VOID_P, _U32, _P_U8, _SIZE], _I32),
    ("qb_peek_seg_off", [_VOID_P, _U16, _U16, _P_U8, _SIZE], _I32),
    ("qb_poke_seg_off", [_VOID_P, _U16, _U16, _P_U8, _SIZE], _I32),
    ("qb_read_tvram", [_VOID_P, _P_U8], _I32),
    ("qb_read_gram_plane", [_VOID_P, _U32, _U32, _P_U8], _I32),
    ("qb_search_memory", [_VOID_P, _U32, _U32, _P_U8, _P_U8, _SIZE, _P_U32, _SIZE, _P_SIZE], _I32),
    ("qb_disassemble", [_VOID_P, _U16, _U16, _U32, _P_U8, _U32, _P_U32], _I32),
    # D4: Breakpoints & watchpoints
    ("qb_bp_add", [_VOID_P, ctypes.POINTER(CQbBreakpointSpec), _P_U32], _I32),
    ("qb_bp_remove", [_VOID_P, _U32], _I32),
    ("qb_bp_set_enabled", [_VOID_P, _U32, _U8], _I32),
    ("qb_bp_clear_all", [_VOID_P], _I32),
    ("qb_bp_list", [_VOID_P, ctypes.POINTER(CQbBreakpointInfo), _U32, _P_U32], _I32),
    # D4: Ring-buffer trace
    ("qb_trace_configure", [_VOID_P, _U32, _U32], _I32),
    ("qb_trace_clear", [_VOID_P], _I32),
    ("qb_trace_stats", [_VOID_P, ctypes.POINTER(CQbTraceStats)], _I32),
    ("qb_drain_trace_exec", [_VOID_P, ctypes.POINTER(CQbTraceExecEntry), _U32, _P_U32], _I32),
    ("qb_drain_trace_io", [_VOID_P, ctypes.POINTER(CQbTraceIoEntry), _U32, _P_U32], _I32),
    ("qb_drain_trace_int", [_VOID_P, ctypes.POINTER(CQbTraceIntEntry), _U32, _P_U32], _I32),
    ("qb_drain_trace_dma", [_VOID_P, ctypes.POINTER(CQbTraceDmaEntry), _U32, _P_U32], _I32),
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
        for name, argtypes, restype in _FFI_SIGNATURES:
            fn = getattr(lib, name)
            fn.argtypes = argtypes
            fn.restype = restype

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

        size_checks = [
            ("SystemSnapshot", int(self._lib.qb_snapshot_struct_size()), ctypes.sizeof(CSystemSnapshot)),
            ("CpuRegPatch", int(self._lib.qb_cpu_reg_patch_struct_size()), ctypes.sizeof(CCpuRegPatch)),
            ("QbRunResult", int(self._lib.qb_run_result_struct_size()), ctypes.sizeof(CQbRunResult)),
            ("QbBreakpointSpec", int(self._lib.qb_bp_spec_struct_size()), ctypes.sizeof(CQbBreakpointSpec)),
            ("QbBreakpointInfo", int(self._lib.qb_bp_info_struct_size()), ctypes.sizeof(CQbBreakpointInfo)),
        ]
        for name, lib_sz, py_sz in size_checks:
            if lib_sz != py_sz:
                raise QuteBeeAbiMismatchError(
                    f"{name} size mismatch: library={lib_sz}, python={py_sz}"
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

    @staticmethod
    def _ptr_to_framebuffer_view(
        ptr: ctypes.POINTER(ctypes.c_uint32),
        width: int,
        height: int,
        stride_bytes: int,
    ) -> tuple[memoryview, int, int, int]:
        addr = ctypes.cast(ptr, ctypes.c_void_p).value
        if not addr or width == 0 or height == 0 or stride_bytes == 0:
            return memoryview(b""), 0, 0, 0
        total_bytes = height * stride_bytes
        raw_arr = (ctypes.c_uint8 * total_bytes).from_address(addr)
        return memoryview(raw_arr).cast("B"), width, height, stride_bytes

    @staticmethod
    def _ptr_to_audio_view(
        ptr: ctypes.POINTER(ctypes.c_float),
        sample_count: int,
        sample_rate: int,
    ) -> tuple[memoryview, int]:
        addr = ctypes.cast(ptr, ctypes.c_void_p).value
        if not addr or sample_count == 0:
            return memoryview(bytearray()).cast("f"), sample_rate
        raw_arr = (ctypes.c_float * sample_count).from_address(addr)
        return memoryview(raw_arr).cast("B").cast("f"), sample_rate

    def _borrow_fb_via(self, call_fn) -> tuple[memoryview, int, int, int]:
        ptr = ctypes.POINTER(ctypes.c_uint32)()
        w = ctypes.c_uint32()
        h = ctypes.c_uint32()
        stride = ctypes.c_uint32()
        status = call_fn(
            ctypes.byref(ptr),
            ctypes.byref(w),
            ctypes.byref(h),
            ctypes.byref(stride),
        )
        self.check_status(status)
        return self._ptr_to_framebuffer_view(ptr, int(w.value), int(h.value), int(stride.value))

    def _borrow_audio_via(self, call_fn) -> tuple[memoryview, int]:
        ptr = ctypes.POINTER(ctypes.c_float)()
        count = ctypes.c_uint32()
        rate = ctypes.c_uint32()
        status = call_fn(ctypes.byref(ptr), ctypes.byref(count), ctypes.byref(rate))
        self.check_status(status)
        return self._ptr_to_audio_view(ptr, int(count.value), int(rate.value))

    def borrow_framebuffer(self, handle: ctypes.c_void_p) -> tuple[memoryview, int, int, int]:
        return self._borrow_fb_via(
            lambda p, w, h, s: self._lib.qb_borrow_framebuffer(handle, p, w, h, s)
        )

    def borrow_archive_framebuffer(
        self, handle: ctypes.c_void_p, index: int
    ) -> tuple[memoryview, int, int, int]:
        return self._borrow_fb_via(
            lambda p, w, h, s: self._lib.qb_archive_borrow_framebuffer(handle, index, p, w, h, s)
        )

    def copy_framebuffer_rgba(self, handle: ctypes.c_void_p) -> tuple[bytearray, int, int]:
        # Query current rendered framebuffer dimensions, then copy RGBA pixels.
        _, w, h, _ = self.borrow_framebuffer(handle)
        if w == 0 or h == 0:
            from .errors import QuteBeeInvalidStateError

            raise QuteBeeInvalidStateError(
                "No rendered framebuffer available (last frame ran with skip_render=True)"
            )
        needed = w * h * 4
        buf = bytearray(needed)
        c_buf = (ctypes.c_uint8 * needed).from_buffer(buf)
        out_len = ctypes.c_size_t()
        status = self._lib.qb_copy_framebuffer_rgba(
            handle, c_buf, needed, ctypes.byref(out_len)
        )
        self.check_status(status)
        return buf, w, h

    def borrow_audio(self, handle: ctypes.c_void_p) -> tuple[memoryview, int]:
        return self._borrow_audio_via(
            lambda p, n, r: self._lib.qb_borrow_audio_f32(handle, p, n, r)
        )

    def borrow_archive_audio(self, handle: ctypes.c_void_p, index: int) -> tuple[memoryview, int]:
        return self._borrow_audio_via(
            lambda p, n, r: self._lib.qb_archive_borrow_audio_f32(handle, index, p, n, r)
        )

    def _read_utf8_with_fast_buf(self, call_fn) -> str:
        # 8 KiB covers standard 80x25 PC-98 UTF-8 text screens in a single FFI call.
        cap = 8192
        buf = (ctypes.c_uint8 * cap)()
        out_len = ctypes.c_uint32()
        status = call_fn(buf, cap, ctypes.byref(out_len))
        if status == int(QbStatus.ERR_BUFFER_TOO_SMALL):
            cap = int(out_len.value) + 1
            buf = (ctypes.c_uint8 * cap)()
            status = call_fn(buf, cap, ctypes.byref(out_len))
        self.check_status(status)
        return bytes(buf[: int(out_len.value)]).decode("utf-8", errors="replace")

    def read_text_screen_utf8(
        self, handle: ctypes.c_void_p, *, include_when_display_off: bool = False
    ) -> str:
        flag = 1 if include_when_display_off else 0
        return self._read_utf8_with_fast_buf(
            lambda buf, cap, out_len: self._lib.qb_read_text_screen_utf8(
                handle, flag, buf, cap, out_len
            )
        )

    def read_archive_text_utf8(self, handle: ctypes.c_void_p, index: int) -> str:
        return self._read_utf8_with_fast_buf(
            lambda buf, cap, out_len: self._lib.qb_archive_read_text_utf8(
                handle, index, buf, cap, out_len
            )
        )

    def disassemble(
        self, handle: ctypes.c_void_p, seg: int, off: int, count: int
    ) -> list[DisasmLine]:
        raw_text = self._read_utf8_with_fast_buf(
            lambda buf, cap, out_len: self._lib.qb_disassemble(
                handle, int(seg) & 0xFFFF, int(off) & 0xFFFF, int(count), buf, cap, out_len
            )
        )
        return parse_disasm_tsv(raw_text)


_DEFAULT_BINDINGS_LOCK = threading.Lock()
_DEFAULT_BINDINGS: dict[Path, FfiBinding] = {}


def load_ffi_binding(lib_path: str | Path | None = None) -> FfiBinding:
    resolved = find_ffi_library(lib_path)
    with _DEFAULT_BINDINGS_LOCK:
        cached = _DEFAULT_BINDINGS.get(resolved)
        if cached is not None:
            return cached
        binding = FfiBinding(resolved)
        _DEFAULT_BINDINGS[resolved] = binding
        return binding