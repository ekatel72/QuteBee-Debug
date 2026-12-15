# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
import os
import sys
from pathlib import Path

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

        # D3: Input
        lib.qb_push_key.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint8,
            ctypes.c_uint8,
            ctypes.c_uint64,
        ]
        lib.qb_push_key.restype = ctypes.c_int32

        lib.qb_push_mouse_move.argtypes = [ctypes.c_void_p, ctypes.c_int32, ctypes.c_int32]
        lib.qb_push_mouse_move.restype = ctypes.c_int32

        lib.qb_push_mouse_button.argtypes = [ctypes.c_void_p, ctypes.c_uint8, ctypes.c_uint8]
        lib.qb_push_mouse_button.restype = ctypes.c_int32

        lib.qb_clear_pending_inputs.argtypes = [ctypes.c_void_p]
        lib.qb_clear_pending_inputs.restype = ctypes.c_int32

        # D3: Floppy Disk
        lib.qb_insert_floppy_file.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.c_char_p,
            ctypes.c_uint8,
        ]
        lib.qb_insert_floppy_file.restype = ctypes.c_int32

        lib.qb_insert_floppy_bytes.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_size_t,
            ctypes.c_uint8,
        ]
        lib.qb_insert_floppy_bytes.restype = ctypes.c_int32

        lib.qb_eject_floppy.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        lib.qb_eject_floppy.restype = ctypes.c_int32

        lib.qb_set_floppy_write_protected.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.c_uint8,
        ]
        lib.qb_set_floppy_write_protected.restype = ctypes.c_int32

        # D3: Zero-copy outputs & text
        lib.qb_borrow_framebuffer.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.POINTER(ctypes.c_uint32)),
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_borrow_framebuffer.restype = ctypes.c_int32

        lib.qb_copy_framebuffer_rgba.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_size_t,
            ctypes.POINTER(ctypes.c_size_t),
        ]
        lib.qb_copy_framebuffer_rgba.restype = ctypes.c_int32

        lib.qb_borrow_audio_f32.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.POINTER(ctypes.c_float)),
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_borrow_audio_f32.restype = ctypes.c_int32

        lib.qb_read_text_screen_utf8.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint8,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_read_text_screen_utf8.restype = ctypes.c_int32

        # D3: FrameArchive
        lib.qb_archive_configure.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        lib.qb_archive_configure.restype = ctypes.c_int32

        lib.qb_archive_clear.argtypes = [ctypes.c_void_p]
        lib.qb_archive_clear.restype = ctypes.c_int32

        lib.qb_archive_len.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_archive_len.restype = ctypes.c_int32

        lib.qb_archive_get_meta.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.POINTER(CQbFrameMeta),
        ]
        lib.qb_archive_get_meta.restype = ctypes.c_int32

        lib.qb_archive_borrow_framebuffer.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.POINTER(ctypes.c_uint32)),
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_archive_borrow_framebuffer.restype = ctypes.c_int32

        lib.qb_archive_borrow_audio_f32.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.POINTER(ctypes.c_float)),
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_archive_borrow_audio_f32.restype = ctypes.c_int32

        lib.qb_archive_read_text_utf8.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_archive_read_text_utf8.restype = ctypes.c_int32

        lib.qb_archive_export_dir.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
        lib.qb_archive_export_dir.restype = ctypes.c_int32

        # D4: Layout queries
        lib.qb_cpu_reg_patch_struct_size.argtypes = []
        lib.qb_cpu_reg_patch_struct_size.restype = ctypes.c_size_t

        lib.qb_run_result_struct_size.argtypes = []
        lib.qb_run_result_struct_size.restype = ctypes.c_size_t

        lib.qb_bp_spec_struct_size.argtypes = []
        lib.qb_bp_spec_struct_size.restype = ctypes.c_size_t

        lib.qb_bp_info_struct_size.argtypes = []
        lib.qb_bp_info_struct_size.restype = ctypes.c_size_t

        # D4: Fine-grained execution
        lib.qb_step_instruction.argtypes = [ctypes.c_void_p, ctypes.POINTER(CQbRunResult)]
        lib.qb_step_instruction.restype = ctypes.c_int32

        lib.qb_step_over.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint64,
            ctypes.POINTER(CQbRunResult),
        ]
        lib.qb_step_over.restype = ctypes.c_int32

        lib.qb_run_cycles.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint64,
            ctypes.c_uint32,
            ctypes.POINTER(CQbRunResult),
        ]
        lib.qb_run_cycles.restype = ctypes.c_int32

        lib.qb_run_until_break.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.POINTER(CQbRunResult),
        ]
        lib.qb_run_until_break.restype = ctypes.c_int32

        # D4: State inspection, mutation, search & disassembly
        lib.qb_snapshot.argtypes = [ctypes.c_void_p, ctypes.POINTER(CSystemSnapshot)]
        lib.qb_snapshot.restype = ctypes.c_int32

        lib.qb_set_cpu_regs.argtypes = [ctypes.c_void_p, ctypes.POINTER(CCpuRegPatch)]
        lib.qb_set_cpu_regs.restype = ctypes.c_int32

        lib.qb_peek_phys.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_size_t,
        ]
        lib.qb_peek_phys.restype = ctypes.c_int32

        lib.qb_poke_phys.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_size_t,
        ]
        lib.qb_poke_phys.restype = ctypes.c_int32

        lib.qb_peek_seg_off.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint16,
            ctypes.c_uint16,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_size_t,
        ]
        lib.qb_peek_seg_off.restype = ctypes.c_int32

        lib.qb_poke_seg_off.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint16,
            ctypes.c_uint16,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_size_t,
        ]
        lib.qb_poke_seg_off.restype = ctypes.c_int32

        lib.qb_read_tvram.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_uint8)]
        lib.qb_read_tvram.restype = ctypes.c_int32

        lib.qb_read_gram_plane.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint8),
        ]
        lib.qb_read_gram_plane.restype = ctypes.c_int32

        lib.qb_search_memory.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_size_t,
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.c_size_t,
            ctypes.POINTER(ctypes.c_size_t),
        ]
        lib.qb_search_memory.restype = ctypes.c_int32

        lib.qb_disassemble.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint16,
            ctypes.c_uint16,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint8),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_disassemble.restype = ctypes.c_int32

        # D4: Breakpoints & watchpoints
        lib.qb_bp_add.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(CQbBreakpointSpec),
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_bp_add.restype = ctypes.c_int32

        lib.qb_bp_remove.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        lib.qb_bp_remove.restype = ctypes.c_int32

        lib.qb_bp_set_enabled.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint8]
        lib.qb_bp_set_enabled.restype = ctypes.c_int32

        lib.qb_bp_clear_all.argtypes = [ctypes.c_void_p]
        lib.qb_bp_clear_all.restype = ctypes.c_int32

        lib.qb_bp_list.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(CQbBreakpointInfo),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_bp_list.restype = ctypes.c_int32

        # D4: Ring-buffer trace
        lib.qb_trace_configure.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32]
        lib.qb_trace_configure.restype = ctypes.c_int32

        lib.qb_trace_clear.argtypes = [ctypes.c_void_p]
        lib.qb_trace_clear.restype = ctypes.c_int32

        lib.qb_trace_stats.argtypes = [ctypes.c_void_p, ctypes.POINTER(CQbTraceStats)]
        lib.qb_trace_stats.restype = ctypes.c_int32

        lib.qb_drain_trace_exec.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(CQbTraceExecEntry),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_drain_trace_exec.restype = ctypes.c_int32

        lib.qb_drain_trace_io.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(CQbTraceIoEntry),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_drain_trace_io.restype = ctypes.c_int32

        lib.qb_drain_trace_int.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(CQbTraceIntEntry),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_drain_trace_int.restype = ctypes.c_int32

        lib.qb_drain_trace_dma.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(CQbTraceDmaEntry),
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.qb_drain_trace_dma.restype = ctypes.c_int32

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

    def borrow_framebuffer(self, handle: ctypes.c_void_p) -> tuple[memoryview, int, int, int]:
        ptr = ctypes.POINTER(ctypes.c_uint32)()
        w = ctypes.c_uint32()
        h = ctypes.c_uint32()
        stride = ctypes.c_uint32()
        status = self._lib.qb_borrow_framebuffer(
            handle,
            ctypes.byref(ptr),
            ctypes.byref(w),
            ctypes.byref(h),
            ctypes.byref(stride),
        )
        self.check_status(status)
        return self._ptr_to_framebuffer_view(ptr, int(w.value), int(h.value), int(stride.value))

    def borrow_archive_framebuffer(
        self, handle: ctypes.c_void_p, index: int
    ) -> tuple[memoryview, int, int, int]:
        ptr = ctypes.POINTER(ctypes.c_uint32)()
        w = ctypes.c_uint32()
        h = ctypes.c_uint32()
        stride = ctypes.c_uint32()
        status = self._lib.qb_archive_borrow_framebuffer(
            handle,
            index,
            ctypes.byref(ptr),
            ctypes.byref(w),
            ctypes.byref(h),
            ctypes.byref(stride),
        )
        self.check_status(status)
        return self._ptr_to_framebuffer_view(ptr, int(w.value), int(h.value), int(stride.value))

    def copy_framebuffer_rgba(self, handle: ctypes.c_void_p) -> tuple[bytearray, int, int]:
        # Fast path: allocate standard 640x400x4 buffer for single FFI call.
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
        ptr = ctypes.POINTER(ctypes.c_float)()
        count = ctypes.c_uint32()
        rate = ctypes.c_uint32()
        status = self._lib.qb_borrow_audio_f32(
            handle, ctypes.byref(ptr), ctypes.byref(count), ctypes.byref(rate)
        )
        self.check_status(status)
        return self._ptr_to_audio_view(ptr, int(count.value), int(rate.value))

    def borrow_archive_audio(self, handle: ctypes.c_void_p, index: int) -> tuple[memoryview, int]:
        ptr = ctypes.POINTER(ctypes.c_float)()
        count = ctypes.c_uint32()
        rate = ctypes.c_uint32()
        status = self._lib.qb_archive_borrow_audio_f32(
            handle, index, ctypes.byref(ptr), ctypes.byref(count), ctypes.byref(rate)
        )
        self.check_status(status)
        return self._ptr_to_audio_view(ptr, int(count.value), int(rate.value))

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
        if not raw_text:
            return []
        result: list[DisasmLine] = []
        for line in raw_text.splitlines():
            parts = line.split("\t", 2)
            if len(parts) != 3:
                continue
            addr_s, hex_s, asm_s = parts
            seg_s, off_s = addr_s.split(":", 1)
            result.append(
                DisasmLine(
                    seg=int(seg_s, 16),
                    off=int(off_s, 16),
                    raw_bytes=bytes.fromhex(hex_s),
                    text=asm_s,
                )
            )
        return result


_DEFAULT_BINDINGS: dict[Path, FfiBinding] = {}


def load_ffi_binding(lib_path: str | Path | None = None) -> FfiBinding:
    resolved = find_ffi_library(lib_path)
    cached = _DEFAULT_BINDINGS.get(resolved)
    if cached is not None:
        return cached
    binding = FfiBinding(resolved)
    _DEFAULT_BINDINGS[resolved] = binding
    return binding
