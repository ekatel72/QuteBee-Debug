# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
from datetime import datetime
from pathlib import Path
from typing import Any

from ._ffi import CQbFrameMeta, FfiBinding, load_ffi_binding
from ._snapshot_ctypes import (
    QB_GRAM_PLANE_SIZE,
    QB_TVRAM_SIZE,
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
from .errors import QuteBeeInvalidStateError
from .session import BaseSession
from .types import (
    BreakpointInfo,
    DisasmLine,
    FrameMeta,
    ResetKind,
    RtcDateTime,
    RunResult,
    TraceDmaEntry,
    TraceExecEntry,
    TraceIntEntry,
    TraceIoEntry,
    TraceStats,
)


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
        self._init_views()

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

    # --- Execution & lifecycle ---

    def _step_frame_raw(self, flags: int) -> FrameMeta:
        handle = self._require_handle()
        meta = CQbFrameMeta()
        self._ffi.check_status(self._ffi.raw.qb_step_frame(handle, flags, ctypes.byref(meta)))
        return meta.to_python()

    def _step_frames_raw(self, count: int, flags: int) -> FrameMeta:
        handle = self._require_handle()
        meta = CQbFrameMeta()
        self._ffi.check_status(
            self._ffi.raw.qb_step_frames(handle, count, flags, ctypes.byref(meta))
        )
        return meta.to_python()

    def reset(self, kind: ResetKind = ResetKind.HARD) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_session_reset(handle, int(kind)))

    def reload_clean(self) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_session_reload_clean(handle))

    def close(self) -> None:
        handle = self._handle
        if handle is not None:
            self._handle = None
            self._ffi.raw.qb_session_destroy(handle)

    # --- Input & floppy ---

    def _push_key_raw(self, scan_code: int, pressed: bool, fire_cycle: int) -> None:
        handle = self._require_handle()
        self._ffi.check_status(
            self._ffi.raw.qb_push_key(handle, scan_code, 1 if pressed else 0, fire_cycle)
        )

    def push_mouse_move(self, dx: int, dy: int) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_push_mouse_move(handle, int(dx), int(dy)))

    def _push_mouse_button_raw(self, is_left: int, pressed: bool) -> None:
        handle = self._require_handle()
        self._ffi.check_status(
            self._ffi.raw.qb_push_mouse_button(handle, is_left, 1 if pressed else 0)
        )

    def clear_pending_inputs(self) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_clear_pending_inputs(handle))

    def _insert_floppy_bytes(self, drive: int, raw: bytes, write_protected: bool) -> None:
        handle = self._require_handle()
        c_buf = (ctypes.c_uint8 * len(raw)).from_buffer_copy(raw)
        self._ffi.check_status(
            self._ffi.raw.qb_insert_floppy_bytes(
                handle, drive, c_buf, len(raw), 1 if write_protected else 0
            )
        )

    def _insert_floppy_file(self, drive: int, path: Path, write_protected: bool) -> None:
        handle = self._require_handle()
        self._ffi.check_status(
            self._ffi.raw.qb_insert_floppy_file(
                handle, drive, str(path).encode("utf-8"), 1 if write_protected else 0
            )
        )

    def eject_floppy(self, drive: int) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_eject_floppy(handle, int(drive)))

    def set_floppy_write_protected(self, drive: int, protected: bool) -> None:
        handle = self._require_handle()
        self._ffi.check_status(
            self._ffi.raw.qb_set_floppy_write_protected(handle, int(drive), 1 if protected else 0)
        )

    # --- Output (screen / audio / text) ---

    def read_text_screen_utf8(self, *, include_when_display_off: bool = False) -> str:
        return self._ffi.read_text_screen_utf8(
            self._require_handle(), include_when_display_off=include_when_display_off
        )

    def screen_rgba_bytes(self) -> tuple[bytearray, int, int]:
        return self._ffi.copy_framebuffer_rgba(self._require_handle())

    def screen_bgra_view(self) -> tuple[memoryview, int, int, int]:
        return self._ffi.borrow_framebuffer(self._require_handle())

    def audio_view(self) -> tuple[memoryview, int]:
        return self._ffi.borrow_audio(self._require_handle())

    # --- D4: Fine-grained execution & state inspection ---

    def snapshot(self) -> CSystemSnapshot:
        handle = self._require_handle()
        snap = CSystemSnapshot()
        self._ffi.check_status(self._ffi.raw.qb_snapshot(handle, ctypes.byref(snap)))
        return snap

    def step_instruction(self) -> RunResult:
        handle = self._require_handle()
        res = CQbRunResult()
        self._ffi.check_status(self._ffi.raw.qb_step_instruction(handle, ctypes.byref(res)))
        return res.to_python()

    def _step_over_raw(self, max_cycles: int) -> RunResult:
        handle = self._require_handle()
        res = CQbRunResult()
        self._ffi.check_status(self._ffi.raw.qb_step_over(handle, max_cycles, ctypes.byref(res)))
        return res.to_python()

    def _run_cycles_raw(self, max_cycles: int, run_flags: int) -> RunResult:
        handle = self._require_handle()
        res = CQbRunResult()
        self._ffi.check_status(
            self._ffi.raw.qb_run_cycles(handle, max_cycles, run_flags, ctypes.byref(res))
        )
        return res.to_python()

    def _run_until_break_raw(self, max_frames: int, flags: int) -> RunResult:
        handle = self._require_handle()
        res = CQbRunResult()
        self._ffi.check_status(
            self._ffi.raw.qb_run_until_break(handle, max_frames, flags, ctypes.byref(res))
        )
        return res.to_python()

    def _disassemble_raw(self, seg: int, off: int, count: int) -> list[DisasmLine]:
        return self._ffi.disassemble(self._require_handle(), seg, off, count)

    # --- Backend hooks ---

    def _apply_cpu_patch(self, patch: CCpuRegPatch) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_set_cpu_regs(handle, ctypes.byref(patch)))

    def _peek_phys(self, addr24: int, length: int) -> bytes:
        handle = self._require_handle()
        buf = (ctypes.c_uint8 * length)()
        self._ffi.check_status(self._ffi.raw.qb_peek_phys(handle, addr24, buf, length))
        return bytes(buf)

    def _poke_phys(self, addr24: int, data: bytes) -> None:
        handle = self._require_handle()
        c_buf = (ctypes.c_uint8 * len(data)).from_buffer_copy(data)
        self._ffi.check_status(self._ffi.raw.qb_poke_phys(handle, addr24, c_buf, len(data)))

    def _peek_seg_off(self, seg: int, off: int, length: int) -> bytes:
        handle = self._require_handle()
        buf = (ctypes.c_uint8 * length)()
        self._ffi.check_status(self._ffi.raw.qb_peek_seg_off(handle, seg, off, buf, length))
        return bytes(buf)

    def _poke_seg_off(self, seg: int, off: int, data: bytes) -> None:
        handle = self._require_handle()
        c_buf = (ctypes.c_uint8 * len(data)).from_buffer_copy(data)
        self._ffi.check_status(self._ffi.raw.qb_poke_seg_off(handle, seg, off, c_buf, len(data)))

    def _read_tvram(self) -> bytes:
        handle = self._require_handle()
        buf = (ctypes.c_uint8 * QB_TVRAM_SIZE)()
        self._ffi.check_status(self._ffi.raw.qb_read_tvram(handle, buf))
        return bytes(buf)

    def _read_gram_plane(self, bank: int, plane: int) -> bytes:
        handle = self._require_handle()
        buf = (ctypes.c_uint8 * QB_GRAM_PLANE_SIZE)()
        self._ffi.check_status(self._ffi.raw.qb_read_gram_plane(handle, bank, plane, buf))
        return bytes(buf)

    def _search_memory(
        self,
        start_phys: int,
        end_phys: int,
        pattern: bytes,
        mask: bytes | None,
        max_hits: int,
    ) -> list[int]:
        handle = self._require_handle()
        c_pat = (ctypes.c_uint8 * len(pattern)).from_buffer_copy(pattern)
        c_mask = (ctypes.c_uint8 * len(mask)).from_buffer_copy(mask) if mask is not None else None
        out_addrs = (ctypes.c_uint32 * max_hits)()
        out_count = ctypes.c_size_t()
        self._ffi.check_status(
            self._ffi.raw.qb_search_memory(
                handle,
                start_phys,
                end_phys,
                c_pat,
                c_mask,
                len(pattern),
                out_addrs,
                max_hits,
                ctypes.byref(out_count),
            )
        )
        return [int(out_addrs[i]) for i in range(int(out_count.value))]

    def _bp_add(self, spec: CQbBreakpointSpec) -> int:
        handle = self._require_handle()
        out_id = ctypes.c_uint32()
        self._ffi.check_status(
            self._ffi.raw.qb_bp_add(handle, ctypes.byref(spec), ctypes.byref(out_id))
        )
        return int(out_id.value)

    def _bp_remove(self, bp_id: int) -> None:
        self._ffi.check_status(self._ffi.raw.qb_bp_remove(self._require_handle(), bp_id))

    def _bp_set_enabled(self, bp_id: int, enabled: bool) -> None:
        self._ffi.check_status(
            self._ffi.raw.qb_bp_set_enabled(self._require_handle(), bp_id, 1 if enabled else 0)
        )

    def _bp_clear_all(self) -> None:
        self._ffi.check_status(self._ffi.raw.qb_bp_clear_all(self._require_handle()))

    def _bp_list(self) -> list[BreakpointInfo]:
        handle = self._require_handle()
        count = ctypes.c_uint32()
        self._ffi.check_status(self._ffi.raw.qb_bp_list(handle, None, 0, ctypes.byref(count)))
        n = int(count.value)
        if n == 0:
            return []
        buf = (CQbBreakpointInfo * n)()
        self._ffi.check_status(self._ffi.raw.qb_bp_list(handle, buf, n, ctypes.byref(count)))
        return [buf[i].to_python() for i in range(int(count.value))]

    def _trace_configure(self, flags: int, capacity: int) -> None:
        self._ffi.check_status(
            self._ffi.raw.qb_trace_configure(self._require_handle(), flags, capacity)
        )

    def _trace_clear(self) -> None:
        self._ffi.check_status(self._ffi.raw.qb_trace_clear(self._require_handle()))

    def _trace_stats(self) -> TraceStats:
        handle = self._require_handle()
        c_stats = CQbTraceStats()
        self._ffi.check_status(self._ffi.raw.qb_trace_stats(handle, ctypes.byref(c_stats)))
        return c_stats.to_python()

    def _drain_trace(self, c_type: Any, fn: Any, max_entries: int) -> list[Any]:
        handle = self._require_handle()
        buf = (c_type * max_entries)()
        count = ctypes.c_uint32()
        self._ffi.check_status(fn(handle, buf, max_entries, ctypes.byref(count)))
        return [buf[i].to_python() for i in range(int(count.value))]

    def _trace_drain_exec(self, max_entries: int) -> list[TraceExecEntry]:
        return self._drain_trace(CQbTraceExecEntry, self._ffi.raw.qb_drain_trace_exec, max_entries)

    def _trace_drain_io(self, max_entries: int) -> list[TraceIoEntry]:
        return self._drain_trace(CQbTraceIoEntry, self._ffi.raw.qb_drain_trace_io, max_entries)

    def _trace_drain_int(self, max_entries: int) -> list[TraceIntEntry]:
        return self._drain_trace(CQbTraceIntEntry, self._ffi.raw.qb_drain_trace_int, max_entries)

    def _trace_drain_dma(self, max_entries: int) -> list[TraceDmaEntry]:
        return self._drain_trace(CQbTraceDmaEntry, self._ffi.raw.qb_drain_trace_dma, max_entries)

    def _archive_configure(self, capacity: int) -> None:
        self._ffi.check_status(self._ffi.raw.qb_archive_configure(self._require_handle(), capacity))

    def _archive_clear(self) -> None:
        self._ffi.check_status(self._ffi.raw.qb_archive_clear(self._require_handle()))

    def _archive_stats(self) -> tuple[int, int]:
        handle = self._require_handle()
        out_len = ctypes.c_uint32()
        out_cap = ctypes.c_uint32()
        self._ffi.check_status(
            self._ffi.raw.qb_archive_len(handle, ctypes.byref(out_len), ctypes.byref(out_cap))
        )
        return int(out_len.value), int(out_cap.value)

    def _archive_meta(self, index: int) -> FrameMeta:
        handle = self._require_handle()
        c_meta = CQbFrameMeta()
        self._ffi.check_status(
            self._ffi.raw.qb_archive_get_meta(handle, index, ctypes.byref(c_meta))
        )
        return c_meta.to_python()

    def _archive_bgra_view(self, index: int) -> tuple[memoryview, int, int, int]:
        return self._ffi.borrow_archive_framebuffer(self._require_handle(), index)

    def _archive_audio_view(self, index: int) -> tuple[memoryview, int]:
        return self._ffi.borrow_archive_audio(self._require_handle(), index)

    def _archive_text(self, index: int) -> str:
        return self._ffi.read_archive_text_utf8(self._require_handle(), index)

    def _archive_export_dir(self, dir_path: Path) -> None:
        self._ffi.check_status(
            self._ffi.raw.qb_archive_export_dir(
                self._require_handle(), str(dir_path).encode("utf-8")
            )
        )