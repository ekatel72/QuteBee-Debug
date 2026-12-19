# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
import re
import struct
import subprocess
import tempfile
import threading
import time
from abc import ABC, abstractmethod
from collections.abc import Sequence
from datetime import datetime
from pathlib import Path
from typing import TypeVar
from collections import deque

from ._ffi import CQbFrameMeta, FfiBinding, load_ffi_binding
from ._ipc import (
    OP_ARCHIVE_CLEAR,
    OP_ARCHIVE_CONFIGURE,
    OP_ARCHIVE_EXPORT_DIR,
    OP_ARCHIVE_GET_AUDIO,
    OP_ARCHIVE_GET_BGRA,
    OP_ARCHIVE_GET_META,
    OP_ARCHIVE_GET_TEXT,
    OP_ARCHIVE_LEN,
    OP_BP_ADD,
    OP_BP_CLEAR_ALL,
    OP_BP_LIST,
    OP_BP_REMOVE,
    OP_BP_SET_ENABLED,
    OP_CLEAR_PENDING_INPUTS,
    OP_DISASSEMBLE,
    OP_DRAIN_TRACE_DMA,
    OP_DRAIN_TRACE_EXEC,
    OP_DRAIN_TRACE_INT,
    OP_DRAIN_TRACE_IO,
    OP_EJECT_FLOPPY,
    OP_GET_AUDIO_F32,
    OP_GET_CONTROL_STATE,
    OP_GET_FRAMEBUFFER_BGRA,
    OP_GET_FRAMEBUFFER_RGBA,
    OP_INSERT_FLOPPY_BYTES,
    OP_INSERT_FLOPPY_FILE,
    OP_PAUSE,
    OP_PEEK_PHYS,
    OP_PEEK_SEG_OFF,
    OP_POKE_PHYS,
    OP_POKE_SEG_OFF,
    OP_PUSH_KEY,
    OP_PUSH_MOUSE_BUTTON,
    OP_PUSH_MOUSE_MOVE,
    OP_READ_GRAM_PLANE,
    OP_READ_TEXT_SCREEN,
    OP_READ_TVRAM,
    OP_RELOAD_CLEAN,
    OP_RESET,
    OP_RESUME,
    OP_RUN_CYCLES,
    OP_RUN_UNTIL_BREAK,
    OP_SEARCH_MEMORY,
    OP_SET_CPU_REGS,
    OP_SET_FLOPPY_WP,
    OP_SET_PREVIEW_THROTTLE,
    OP_SHUTDOWN,
    OP_SNAPSHOT,
    OP_STEP_FRAME,
    OP_STEP_FRAMES,
    OP_STEP_INSTRUCTION,
    OP_STEP_OVER,
    OP_TRACE_CLEAR,
    OP_TRACE_CONFIGURE,
    OP_TRACE_STATS,
    OP_WAIT_FOR_PAUSE,
    IpcClient,
    decode_audio_payload,
    decode_bgra_payload,
    decode_bp_info_list,
    decode_control_state,
    decode_frame_meta,
    decode_rgba_payload,
    decode_run_result,
    decode_snapshot,
    decode_trace_dma,
    decode_trace_exec,
    decode_trace_int,
    decode_trace_io,
    decode_trace_stats,
    find_gui_executable,
    parse_disasm_tsv,
    parse_ready_line,
)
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
from .analyzer import BreakpointManager, MemoryView, RegistersView, TraceView
from .errors import (
    QuteBeeInvalidArgError,
    QuteBeeInvalidStateError,
    QuteBeeIoError,
    QuteBeeTimeoutError,
)
from .input import Key, MouseButton, ascii_to_pc98_sequence, parse_mouse_button
from .media import FrameArchiveView, write_png_rgba, write_ppm_rgba, write_wav_f32_stereo
from .types import (
    BreakpointInfo,
    CaptureFlags,
    DisasmLine,
    FrameMeta,
    GuiControlState,
    ResetKind,
    RtcDateTime,
    RunFlags,
    RunResult,
    TraceDmaEntry,
    TraceExecEntry,
    TraceIntEntry,
    TraceIoEntry,
    TraceStats,
)

_SessionT = TypeVar("_SessionT", bound="BaseSession")


def _resolve_capture_flags(
    *,
    render: bool,
    capture_flags: CaptureFlags | int | None,
) -> int:
    if capture_flags is not None:
        return int(capture_flags)
    return int(CaptureFlags.NONE if render else CaptureFlags.SKIP_RENDER)


def _close_process_pipes(proc: subprocess.Popen[str]) -> None:
    for pipe in (proc.stdout, proc.stderr, proc.stdin):
        if pipe is not None:
            try:
                pipe.close()
            except Exception:
                pass


def _terminate_process(
    proc: subprocess.Popen[str],
    *,
    graceful_wait: float = 0.0,
    terminate_wait: float = 3.0,
) -> None:
    """Cleanly stops a child GUI process, falling back to kill() and reaping it."""
    try:
        if graceful_wait > 0.0 and proc.poll() is None:
            try:
                proc.wait(timeout=graceful_wait)
            except subprocess.TimeoutExpired:
                pass
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=terminate_wait)
            except subprocess.TimeoutExpired:
                proc.kill()
                try:
                    proc.wait(timeout=2.0)
                except subprocess.TimeoutExpired:
                    pass
    finally:
        if proc.poll() is not None:
            _close_process_pipes(proc)

class BaseSession(ABC):
    """Common session interface shared by `HeadlessSession` (FFI) and `GuiSession` (IPC)."""

    def _init_views(self) -> None:
        self._archive = FrameArchiveView(self)
        self._regs = RegistersView(self)
        self._mem = MemoryView(self)
        self._breakpoints = BreakpointManager(self)
        self._trace = TraceView(self)

    @property
    def archive(self) -> FrameArchiveView:
        return self._archive

    @property
    def regs(self) -> RegistersView:
        return self._regs

    @property
    def mem(self) -> MemoryView:
        return self._mem

    @property
    def breakpoints(self) -> BreakpointManager:
        return self._breakpoints

    @property
    def trace(self) -> TraceView:
        return self._trace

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

    # --- Low-level input ---

    @abstractmethod
    def push_key(self, key: Key | int, pressed: bool, *, fire_cycle: int = 0) -> None:
        ...

    @abstractmethod
    def push_mouse_move(self, dx: int, dy: int) -> None:
        ...

    @abstractmethod
    def push_mouse_button(self, button: MouseButton | str, pressed: bool) -> None:
        ...

    @abstractmethod
    def clear_pending_inputs(self) -> None:
        ...

    # --- Floppy disk ---

    @abstractmethod
    def insert_floppy(
        self,
        drive: int,
        source: str | Path | bytes | bytearray,
        *,
        write_protected: bool = False,
    ) -> None:
        ...

    @abstractmethod
    def eject_floppy(self, drive: int) -> None:
        ...

    @abstractmethod
    def set_floppy_write_protected(self, drive: int, protected: bool) -> None:
        ...

    # --- Output (screen / audio / text) ---

    @abstractmethod
    def read_text_screen_utf8(self, *, include_when_display_off: bool = False) -> str:
        ...

    @abstractmethod
    def screen_rgba_bytes(self) -> tuple[bytearray, int, int]:
        ...

    @abstractmethod
    def screen_bgra_view(self) -> tuple[memoryview, int, int, int]:
        ...

    @abstractmethod
    def audio_view(self) -> tuple[memoryview, int]:
        ...

    # --- D4: Fine-grained execution & state inspection ---

    @abstractmethod
    def snapshot(self) -> CSystemSnapshot:
        ...

    @abstractmethod
    def step_instruction(self) -> RunResult:
        ...

    @abstractmethod
    def step_over(self, *, max_cycles: int = 10_000_000) -> RunResult:
        ...

    @abstractmethod
    def run_cycles(
        self,
        max_cycles: int,
        *,
        run_flags: RunFlags | int = RunFlags.NONE,
    ) -> RunResult:
        ...

    @abstractmethod
    def run_until_break(
        self,
        max_frames: int = 600,
        *,
        render: bool = False,
        capture_flags: CaptureFlags | int | None = None,
    ) -> RunResult:
        ...

    @abstractmethod
    def disassemble(
        self,
        seg: int | None = None,
        off: int | None = None,
        *,
        count: int = 10,
    ) -> list[DisasmLine]:
        ...

    # --- Internal backend hooks shared by RegistersView / MemoryView / BreakpointManager / TraceView / FrameArchiveView ---

    @abstractmethod
    def _apply_cpu_patch(self, patch: CCpuRegPatch) -> None:
        ...

    @abstractmethod
    def _peek_phys(self, addr24: int, length: int) -> bytes:
        ...

    @abstractmethod
    def _poke_phys(self, addr24: int, data: bytes) -> None:
        ...

    @abstractmethod
    def _peek_seg_off(self, seg: int, off: int, length: int) -> bytes:
        ...

    @abstractmethod
    def _poke_seg_off(self, seg: int, off: int, data: bytes) -> None:
        ...

    @abstractmethod
    def _read_tvram(self) -> bytes:
        ...

    @abstractmethod
    def _read_gram_plane(self, bank: int, plane: int) -> bytes:
        ...

    @abstractmethod
    def _search_memory(
        self,
        start_phys: int,
        end_phys: int,
        pattern: bytes,
        mask: bytes | None,
        max_hits: int,
    ) -> list[int]:
        ...

    @abstractmethod
    def _bp_add(self, spec: CQbBreakpointSpec) -> int:
        ...

    @abstractmethod
    def _bp_remove(self, bp_id: int) -> None:
        ...

    @abstractmethod
    def _bp_set_enabled(self, bp_id: int, enabled: bool) -> None:
        ...

    @abstractmethod
    def _bp_clear_all(self) -> None:
        ...

    @abstractmethod
    def _bp_list(self) -> list[BreakpointInfo]:
        ...

    @abstractmethod
    def _trace_configure(self, flags: int, capacity: int) -> None:
        ...

    @abstractmethod
    def _trace_clear(self) -> None:
        ...

    @abstractmethod
    def _trace_stats(self) -> TraceStats:
        ...

    @abstractmethod
    def _trace_drain_exec(self, max_entries: int) -> list[TraceExecEntry]:
        ...

    @abstractmethod
    def _trace_drain_io(self, max_entries: int) -> list[TraceIoEntry]:
        ...

    @abstractmethod
    def _trace_drain_int(self, max_entries: int) -> list[TraceIntEntry]:
        ...

    @abstractmethod
    def _trace_drain_dma(self, max_entries: int) -> list[TraceDmaEntry]:
        ...

    @abstractmethod
    def _archive_configure(self, capacity: int) -> None:
        ...

    @abstractmethod
    def _archive_clear(self) -> None:
        ...

    @abstractmethod
    def _archive_stats(self) -> tuple[int, int]:
        ...

    @abstractmethod
    def _archive_meta(self, index: int) -> FrameMeta:
        ...

    @abstractmethod
    def _archive_bgra_view(self, index: int) -> tuple[memoryview, int, int, int]:
        ...

    @abstractmethod
    def _archive_audio_view(self, index: int) -> tuple[memoryview, int]:
        ...

    @abstractmethod
    def _archive_text(self, index: int) -> str:
        ...

    @abstractmethod
    def _archive_export_dir(self, dir_path: Path) -> None:
        ...

    # --- High-level PyAutoGUI-style helpers (shared across Headless & GUI sessions) ---

    def press_key(
        self,
        key: Key | int,
        *,
        hold_frames: int = 2,
        release_frames: int = 2,
        modifiers: Sequence[Key | int] = (),
        render: bool = False,
    ) -> FrameMeta:
        """Presses `key` (optionally with modifiers), holds for `hold_frames`, then releases."""
        for mod in modifiers:
            self.push_key(mod, True)
        if modifiers:
            self.step_frame(render=render)
        self.push_key(key, True)
        meta = self.step_frames(max(1, hold_frames), render=render)
        self.push_key(key, False)
        if modifiers:
            self.step_frame(render=render)
            for mod in reversed(modifiers):
                self.push_key(mod, False)
        if release_frames > 0:
            meta = self.step_frames(release_frames, render=render)
        return meta

    def type_text(
        self,
        text: str,
        *,
        hold_frames: int = 2,
        interval_frames: int = 2,
        render: bool = False,
    ) -> None:
        """Types an ASCII string using PC-9801 JIS scan codes with automatic SHIFT handling."""
        for key, needs_shift in ascii_to_pc98_sequence(text):
            mods = (Key.SHIFT,) if needs_shift else ()
            self.press_key(
                key,
                hold_frames=hold_frames,
                release_frames=interval_frames,
                modifiers=mods,
                render=render,
            )

    def wait_for_text(
        self,
        pattern: str | re.Pattern[str],
        *,
        timeout_frames: int = 600,
        poll_interval: int = 1,
        include_when_display_off: bool = False,
        render: bool = False,
        regex: bool = False,
    ) -> str:
        """Fast-forwards until `pattern` appears on the UTF-8 text screen, returning the screen text."""
        if timeout_frames < 0:
            raise QuteBeeInvalidArgError(f"timeout_frames must be >= 0, got {timeout_frames}")
        if poll_interval < 1:
            raise QuteBeeInvalidArgError(f"poll_interval must be >= 1, got {poll_interval}")

        compiled = (
            pattern
            if isinstance(pattern, re.Pattern)
            else (re.compile(pattern) if regex else None)
        )

        def matches(screen: str) -> bool:
            if compiled is not None:
                return compiled.search(screen) is not None
            return str(pattern) in screen

        current = self.read_text_screen_utf8(include_when_display_off=include_when_display_off)
        if matches(current):
            return current

        elapsed = 0
        while elapsed < timeout_frames:
            step = min(poll_interval, timeout_frames - elapsed)
            if step == 1:
                self.step_frame(render=render)
            else:
                self.step_frames(step, render=render)
            elapsed += step
            current = self.read_text_screen_utf8(
                include_when_display_off=include_when_display_off
            )
            if matches(current):
                return current

        raise QuteBeeTimeoutError(
            f"Timed out after {timeout_frames} frames waiting for text {pattern!r}"
        )

    def screen_numpy(self, *, fmt: str = "rgba", copy: bool = False):
        """Returns the last rendered frame as a `(height, width, 4)` uint8 `numpy.ndarray`."""
        import numpy as np  # type: ignore[import-not-found]

        fmt_l = fmt.lower()
        if fmt_l == "bgra":
            mv, w, h, stride = self.screen_bgra_view()
            if w == 0 or h == 0:
                raise QuteBeeInvalidStateError(
                    "No rendered framebuffer available (last frame ran with skip_render=True)"
                )
            arr = np.frombuffer(mv, dtype=np.uint8).reshape((h, stride))[:, : w * 4]
            view = arr.reshape((h, w, 4))
            return view.copy() if copy else view
        if fmt_l == "rgba":
            buf, w, h = self.screen_rgba_bytes()
            arr = np.frombuffer(buf, dtype=np.uint8).reshape((h, w, 4))
            return arr.copy() if copy else arr
        raise QuteBeeInvalidArgError(
            f"Unsupported screen_numpy fmt: {fmt!r} (expected 'rgba' or 'bgra')"
        )

    def audio_numpy(self, *, copy: bool = False):
        """Returns the last frame's stereo audio as a `(N, 2)` float32 `numpy.ndarray` (48kHz)."""
        import numpy as np  # type: ignore[import-not-found]

        mv, _rate = self.audio_view()
        if len(mv) == 0:
            return np.zeros((0, 2), dtype=np.float32)
        arr = np.frombuffer(mv, dtype=np.float32).reshape((-1, 2))
        return arr.copy() if copy else arr

    def save_screenshot(self, path: str | Path) -> Path:
        """Saves the last rendered framebuffer to PNG (or PPM when extension is `.ppm`)."""
        out_path = Path(path)
        buf, w, h = self.screen_rgba_bytes()
        if out_path.suffix.lower() == ".ppm":
            return write_ppm_rgba(out_path, w, h, buf)
        return write_png_rgba(out_path, w, h, buf)

    def save_audio_wav(self, path: str | Path) -> Path:
        """Saves the last frame's stereo audio samples as a 48kHz 16-bit PCM WAV file."""
        mv, rate = self.audio_view()
        return write_wav_f32_stereo(path, mv, sample_rate=rate, channels=2)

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

    def push_key(self, key: Key | int, pressed: bool, *, fire_cycle: int = 0) -> None:
        handle = self._require_handle()
        scan = int(key)
        if scan < 0 or scan > 0x7F:
            raise QuteBeeInvalidArgError(f"scan_code must be in 0x00..=0x7F, got {scan:#x}")
        status = self._ffi.raw.qb_push_key(handle, scan, 1 if pressed else 0, int(fire_cycle))
        self._ffi.check_status(status)

    def push_mouse_move(self, dx: int, dy: int) -> None:
        handle = self._require_handle()
        status = self._ffi.raw.qb_push_mouse_move(handle, int(dx), int(dy))
        self._ffi.check_status(status)

    def push_mouse_button(self, button: MouseButton | str, pressed: bool) -> None:
        handle = self._require_handle()
        is_left = _resolve_mouse_button_is_left(button)
        status = self._ffi.raw.qb_push_mouse_button(handle, is_left, 1 if pressed else 0)
        self._ffi.check_status(status)

    def clear_pending_inputs(self) -> None:
        handle = self._require_handle()
        status = self._ffi.raw.qb_clear_pending_inputs(handle)
        self._ffi.check_status(status)

    def insert_floppy(
        self,
        drive: int,
        source: str | Path | bytes | bytearray,
        *,
        write_protected: bool = False,
    ) -> None:
        handle = self._require_handle()
        wp = 1 if write_protected else 0
        if isinstance(source, (bytes, bytearray)):
            raw = bytes(source)
            c_buf = (ctypes.c_uint8 * len(raw)).from_buffer_copy(raw)
            status = self._ffi.raw.qb_insert_floppy_bytes(
                handle, int(drive), c_buf, len(raw), wp
            )
        else:
            status = self._ffi.raw.qb_insert_floppy_file(
                handle, int(drive), str(Path(source)).encode("utf-8"), wp
            )
        self._ffi.check_status(status)

    def eject_floppy(self, drive: int) -> None:
        handle = self._require_handle()
        status = self._ffi.raw.qb_eject_floppy(handle, int(drive))
        self._ffi.check_status(status)

    def set_floppy_write_protected(self, drive: int, protected: bool) -> None:
        handle = self._require_handle()
        status = self._ffi.raw.qb_set_floppy_write_protected(
            handle, int(drive), 1 if protected else 0
        )
        self._ffi.check_status(status)

    def read_text_screen_utf8(self, *, include_when_display_off: bool = False) -> str:
        handle = self._require_handle()
        return self._ffi.read_text_screen_utf8(
            handle, include_when_display_off=include_when_display_off
        )

    def screen_rgba_bytes(self) -> tuple[bytearray, int, int]:
        handle = self._require_handle()
        return self._ffi.copy_framebuffer_rgba(handle)

    def screen_bgra_view(self) -> tuple[memoryview, int, int, int]:
        handle = self._require_handle()
        return self._ffi.borrow_framebuffer(handle)

    def audio_view(self) -> tuple[memoryview, int]:
        handle = self._require_handle()
        return self._ffi.borrow_audio(handle)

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
            pass

    def snapshot(self) -> CSystemSnapshot:
        handle = self._require_handle()
        snap = CSystemSnapshot()
        status = self._ffi.raw.qb_snapshot(handle, ctypes.byref(snap))
        self._ffi.check_status(status)
        return snap

    def step_instruction(self) -> RunResult:
        handle = self._require_handle()
        res = CQbRunResult()
        status = self._ffi.raw.qb_step_instruction(handle, ctypes.byref(res))
        self._ffi.check_status(status)
        return res.to_python()

    def step_over(self, *, max_cycles: int = 10_000_000) -> RunResult:
        handle = self._require_handle()
        res = CQbRunResult()
        status = self._ffi.raw.qb_step_over(handle, int(max_cycles), ctypes.byref(res))
        self._ffi.check_status(status)
        return res.to_python()

    def run_cycles(
        self,
        max_cycles: int,
        *,
        run_flags: RunFlags | int = RunFlags.NONE,
    ) -> RunResult:
        handle = self._require_handle()
        res = CQbRunResult()
        status = self._ffi.raw.qb_run_cycles(
            handle, int(max_cycles), int(run_flags), ctypes.byref(res)
        )
        self._ffi.check_status(status)
        return res.to_python()

    def run_until_break(
        self,
        max_frames: int = 600,
        *,
        render: bool = False,
        capture_flags: CaptureFlags | int | None = None,
    ) -> RunResult:
        if max_frames < 0 or max_frames > 0xFFFF_FFFF:
            raise QuteBeeInvalidArgError(f"max_frames must be in 0..=2^32-1, got {max_frames}")
        handle = self._require_handle()
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        res = CQbRunResult()
        status = self._ffi.raw.qb_run_until_break(
            handle, int(max_frames), flags, ctypes.byref(res)
        )
        self._ffi.check_status(status)
        return res.to_python()

    def disassemble(
        self,
        seg: int | None = None,
        off: int | None = None,
        *,
        count: int = 10,
    ) -> list[DisasmLine]:
        handle = self._require_handle()
        if seg is None or off is None:
            cpu = self.snapshot().cpu
            if seg is None:
                seg = int(cpu.cs)
            if off is None:
                off = int(cpu.ip)
        return self._ffi.disassemble(handle, seg, off, count)

    # --- Backend hooks ---

    def _apply_cpu_patch(self, patch: CCpuRegPatch) -> None:
        handle = self._require_handle()
        status = self._ffi.raw.qb_set_cpu_regs(handle, ctypes.byref(patch))
        self._ffi.check_status(status)

    def _peek_phys(self, addr24: int, length: int) -> bytes:
        handle = self._require_handle()
        buf = (ctypes.c_uint8 * length)()
        status = self._ffi.raw.qb_peek_phys(handle, addr24, buf, length)
        self._ffi.check_status(status)
        return bytes(buf)

    def _poke_phys(self, addr24: int, data: bytes) -> None:
        handle = self._require_handle()
        c_buf = (ctypes.c_uint8 * len(data)).from_buffer_copy(data)
        status = self._ffi.raw.qb_poke_phys(handle, addr24, c_buf, len(data))
        self._ffi.check_status(status)

    def _peek_seg_off(self, seg: int, off: int, length: int) -> bytes:
        handle = self._require_handle()
        buf = (ctypes.c_uint8 * length)()
        status = self._ffi.raw.qb_peek_seg_off(handle, seg, off, buf, length)
        self._ffi.check_status(status)
        return bytes(buf)

    def _poke_seg_off(self, seg: int, off: int, data: bytes) -> None:
        handle = self._require_handle()
        c_buf = (ctypes.c_uint8 * len(data)).from_buffer_copy(data)
        status = self._ffi.raw.qb_poke_seg_off(handle, seg, off, c_buf, len(data))
        self._ffi.check_status(status)

    def _read_tvram(self) -> bytes:
        handle = self._require_handle()
        buf = (ctypes.c_uint8 * QB_TVRAM_SIZE)()
        status = self._ffi.raw.qb_read_tvram(handle, buf)
        self._ffi.check_status(status)
        return bytes(buf)

    def _read_gram_plane(self, bank: int, plane: int) -> bytes:
        handle = self._require_handle()
        buf = (ctypes.c_uint8 * QB_GRAM_PLANE_SIZE)()
        status = self._ffi.raw.qb_read_gram_plane(handle, bank, plane, buf)
        self._ffi.check_status(status)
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
        status = self._ffi.raw.qb_search_memory(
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
        self._ffi.check_status(status)
        return [int(out_addrs[i]) for i in range(int(out_count.value))]

    def _bp_add(self, spec: CQbBreakpointSpec) -> int:
        handle = self._require_handle()
        out_id = ctypes.c_uint32()
        status = self._ffi.raw.qb_bp_add(handle, ctypes.byref(spec), ctypes.byref(out_id))
        self._ffi.check_status(status)
        return int(out_id.value)

    def _bp_remove(self, bp_id: int) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_bp_remove(handle, bp_id))

    def _bp_set_enabled(self, bp_id: int, enabled: bool) -> None:
        handle = self._require_handle()
        self._ffi.check_status(
            self._ffi.raw.qb_bp_set_enabled(handle, bp_id, 1 if enabled else 0)
        )

    def _bp_clear_all(self) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_bp_clear_all(handle))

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
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_trace_configure(handle, flags, capacity))

    def _trace_clear(self) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_trace_clear(handle))

    def _trace_stats(self) -> TraceStats:
        handle = self._require_handle()
        c_stats = CQbTraceStats()
        self._ffi.check_status(self._ffi.raw.qb_trace_stats(handle, ctypes.byref(c_stats)))
        return c_stats.to_python()

    def _trace_drain_exec(self, max_entries: int) -> list[TraceExecEntry]:
        handle = self._require_handle()
        buf = (CQbTraceExecEntry * max_entries)()
        count = ctypes.c_uint32()
        self._ffi.check_status(
            self._ffi.raw.qb_drain_trace_exec(handle, buf, max_entries, ctypes.byref(count))
        )
        return [buf[i].to_python() for i in range(int(count.value))]

    def _trace_drain_io(self, max_entries: int) -> list[TraceIoEntry]:
        handle = self._require_handle()
        buf = (CQbTraceIoEntry * max_entries)()
        count = ctypes.c_uint32()
        self._ffi.check_status(
            self._ffi.raw.qb_drain_trace_io(handle, buf, max_entries, ctypes.byref(count))
        )
        return [buf[i].to_python() for i in range(int(count.value))]

    def _trace_drain_int(self, max_entries: int) -> list[TraceIntEntry]:
        handle = self._require_handle()
        buf = (CQbTraceIntEntry * max_entries)()
        count = ctypes.c_uint32()
        self._ffi.check_status(
            self._ffi.raw.qb_drain_trace_int(handle, buf, max_entries, ctypes.byref(count))
        )
        return [buf[i].to_python() for i in range(int(count.value))]

    def _trace_drain_dma(self, max_entries: int) -> list[TraceDmaEntry]:
        handle = self._require_handle()
        buf = (CQbTraceDmaEntry * max_entries)()
        count = ctypes.c_uint32()
        self._ffi.check_status(
            self._ffi.raw.qb_drain_trace_dma(handle, buf, max_entries, ctypes.byref(count))
        )
        return [buf[i].to_python() for i in range(int(count.value))]

    def _archive_configure(self, capacity: int) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_archive_configure(handle, capacity))

    def _archive_clear(self) -> None:
        handle = self._require_handle()
        self._ffi.check_status(self._ffi.raw.qb_archive_clear(handle))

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
        handle = self._require_handle()
        return self._ffi.borrow_archive_framebuffer(handle, index)

    def _archive_audio_view(self, index: int) -> tuple[memoryview, int]:
        handle = self._require_handle()
        return self._ffi.borrow_archive_audio(handle, index)

    def _archive_text(self, index: int) -> str:
        handle = self._require_handle()
        return self._ffi.read_archive_text_utf8(handle, index)

    def _archive_export_dir(self, dir_path: Path) -> None:
        handle = self._require_handle()
        self._ffi.check_status(
            self._ffi.raw.qb_archive_export_dir(handle, str(dir_path).encode("utf-8"))
        )


class GuiSession(BaseSession):
    """Out-of-process GUI PC-9801 session controlled over local binary IPC."""

    def __init__(
        self,
        client: IpcClient,
        *,
        token: str = "",
        process: subprocess.Popen[str] | None = None,
        owns_process: bool = False,
        temp_socket_dir: tempfile.TemporaryDirectory[str] | None = None,
    ) -> None:
        self._client: IpcClient | None = client
        self._endpoint = client.endpoint
        self._token = token
        self._process = process
        self._owns_process = owns_process
        self._temp_socket_dir = temp_socket_dir
        self._init_views()

    @property
    def endpoint(self) -> str:
        return self._endpoint

    @property
    def token(self) -> str:
        return self._token

    @property
    def is_closed(self) -> bool:
        return self._client is None or self._client.is_closed

    def _require_client(self) -> IpcClient:
        if self._client is None or self._client.is_closed:
            raise QuteBeeInvalidStateError("GuiSession is already closed")
        return self._client

    # --- GUI-specific handoff & throttling controls ---

    def pause(self) -> GuiControlState:
        """Pauses GUI emulation (preserving the latest rendered frame)."""
        resp = self._require_client().request(OP_PAUSE)
        return decode_control_state(resp)

    def resume(self) -> GuiControlState:
        """Resumes 56.4Hz real-time GUI emulation for manual interactive play."""
        resp = self._require_client().request(OP_RESUME)
        return decode_control_state(resp)

    def control_state(self) -> GuiControlState:
        """Queries current GUI runner mode, client connection flag, and CPU CS:IP."""
        resp = self._require_client().request(OP_GET_CONTROL_STATE)
        return decode_control_state(resp)

    def wait_for_pause(self, *, timeout: float = 60.0) -> GuiControlState:
        """Waits until the GUI pauses (manually or via breakpoint hit during `FreeRun`)."""
        if timeout < 0:
            raise QuteBeeInvalidArgError(f"timeout must be >= 0, got {timeout}")
        timeout_ms = min(int(timeout * 1000), 0xFFFF_FFFF)
        resp = self._require_client().request(
            OP_WAIT_FOR_PAUSE,
            struct.pack("<I", timeout_ms),
            timeout=timeout + 5.0,
        )
        if len(resp) != 33:
            raise QuteBeeIoError(f"Invalid OP_WAIT_FOR_PAUSE response size: {len(resp)}")
        reached = resp[0] != 0
        state = decode_control_state(resp[1:])
        if not reached:
            raise QuteBeeTimeoutError(f"Timed out after {timeout:.2f}s waiting for GUI pause")
        return state

    def set_preview_throttle(self, every_n_frames: int = 4) -> None:
        """Configures GUI preview repaint cadence during batched stepping (`0` = auto ~30ms)."""
        if every_n_frames < 0 or every_n_frames > 0xFFFF_FFFF:
            raise QuteBeeInvalidArgError(
                f"every_n_frames must be in 0..=2^32-1, got {every_n_frames}"
            )
        self._require_client().request(OP_SET_PREVIEW_THROTTLE, struct.pack("<I", every_n_frames))

    # --- BaseSession execution & lifecycle ---

    def step_frame(
        self,
        *,
        render: bool = True,
        capture_flags: CaptureFlags | int | None = None,
    ) -> FrameMeta:
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        resp = self._require_client().request(OP_STEP_FRAME, struct.pack("<I", flags))
        return decode_frame_meta(resp)

    def step_frames(
        self,
        count: int,
        *,
        render: bool = False,
        capture_flags: CaptureFlags | int | None = None,
    ) -> FrameMeta:
        if count < 0 or count > 0xFFFF_FFFF:
            raise QuteBeeInvalidArgError(f"count must be in 0..=2^32-1, got {count}")
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        resp = self._require_client().request(
            OP_STEP_FRAMES,
            struct.pack("<II", count, flags),
            timeout=max(30.0, count * 0.05),
        )
        return decode_frame_meta(resp)

    def reset(self, kind: ResetKind = ResetKind.HARD) -> None:
        self._require_client().request(OP_RESET, struct.pack("<I", int(kind)))

    def reload_clean(self) -> None:
        self._require_client().request(OP_RELOAD_CLEAN)

    def close(self, *, shutdown_gui: bool | None = None) -> None:
        do_shutdown = self._owns_process if shutdown_gui is None else bool(shutdown_gui)
        client = self._client
        self._client = None
        if client is not None and not client.is_closed:
            if do_shutdown:
                try:
                    client.request(OP_SHUTDOWN, timeout=3.0)
                except Exception:
                    pass
            client.close()

        proc = self._process
        self._process = None
        if proc is not None and do_shutdown:
            _terminate_process(proc, graceful_wait=5.0, terminate_wait=3.0)

        if self._temp_socket_dir is not None:
            try:
                self._temp_socket_dir.cleanup()
            except Exception:
                pass
            self._temp_socket_dir = None

    def __del__(self) -> None:
        try:
            self.close()
        except Exception:
            pass

    # --- Low-level input ---

    def push_key(self, key: Key | int, pressed: bool, *, fire_cycle: int = 0) -> None:
        scan = int(key)
        if scan < 0 or scan > 0x7F:
            raise QuteBeeInvalidArgError(f"scan_code must be in 0x00..=0x7F, got {scan:#x}")
        self._require_client().request(
            OP_PUSH_KEY,
            struct.pack("<BBHQ", scan, 1 if pressed else 0, 0, int(fire_cycle)),
        )

    def push_mouse_move(self, dx: int, dy: int) -> None:
        self._require_client().request(OP_PUSH_MOUSE_MOVE, struct.pack("<ii", int(dx), int(dy)))

    def push_mouse_button(self, button: MouseButton | str, pressed: bool) -> None:
        is_left = _resolve_mouse_button_is_left(button)
        self._require_client().request(
            OP_PUSH_MOUSE_BUTTON,
            struct.pack("<BB", is_left, 1 if pressed else 0),
        )

    def clear_pending_inputs(self) -> None:
        self._require_client().request(OP_CLEAR_PENDING_INPUTS)

    # --- Floppy disk ---

    def insert_floppy(
        self,
        drive: int,
        source: str | Path | bytes | bytearray,
        *,
        write_protected: bool = False,
    ) -> None:
        wp = 1 if write_protected else 0
        if isinstance(source, (bytes, bytearray)):
            payload = struct.pack("<IB", int(drive), wp) + bytes(source)
            self._require_client().request(OP_INSERT_FLOPPY_BYTES, payload)
        else:
            payload = struct.pack("<IB", int(drive), wp) + str(Path(source)).encode("utf-8")
            self._require_client().request(OP_INSERT_FLOPPY_FILE, payload)

    def eject_floppy(self, drive: int) -> None:
        self._require_client().request(OP_EJECT_FLOPPY, struct.pack("<I", int(drive)))

    def set_floppy_write_protected(self, drive: int, protected: bool) -> None:
        self._require_client().request(
            OP_SET_FLOPPY_WP,
            struct.pack("<IB", int(drive), 1 if protected else 0),
        )

    # --- Output (screen / audio / text) ---

    def read_text_screen_utf8(self, *, include_when_display_off: bool = False) -> str:
        resp = self._require_client().request(
            OP_READ_TEXT_SCREEN,
            struct.pack("<B", 1 if include_when_display_off else 0),
        )
        return resp.decode("utf-8", errors="replace")

    def screen_rgba_bytes(self) -> tuple[bytearray, int, int]:
        return decode_rgba_payload(self._require_client().request(OP_GET_FRAMEBUFFER_RGBA))

    def screen_bgra_view(self) -> tuple[memoryview, int, int, int]:
        return decode_bgra_payload(self._require_client().request(OP_GET_FRAMEBUFFER_BGRA))

    def audio_view(self) -> tuple[memoryview, int]:
        return decode_audio_payload(self._require_client().request(OP_GET_AUDIO_F32))

    # --- D4: Fine-grained execution & state inspection ---

    def snapshot(self) -> CSystemSnapshot:
        return decode_snapshot(self._require_client().request(OP_SNAPSHOT))

    def step_instruction(self) -> RunResult:
        resp = self._require_client().request(OP_STEP_INSTRUCTION)
        return decode_run_result(resp)

    def step_over(self, *, max_cycles: int = 10_000_000) -> RunResult:
        resp = self._require_client().request(OP_STEP_OVER, struct.pack("<Q", int(max_cycles)))
        return decode_run_result(resp)

    def run_cycles(
        self,
        max_cycles: int,
        *,
        run_flags: RunFlags | int = RunFlags.NONE,
    ) -> RunResult:
        resp = self._require_client().request(
            OP_RUN_CYCLES,
            struct.pack("<QI", int(max_cycles), int(run_flags)),
        )
        return decode_run_result(resp)

    def run_until_break(
        self,
        max_frames: int = 600,
        *,
        render: bool = False,
        capture_flags: CaptureFlags | int | None = None,
    ) -> RunResult:
        if max_frames < 0 or max_frames > 0xFFFF_FFFF:
            raise QuteBeeInvalidArgError(f"max_frames must be in 0..=2^32-1, got {max_frames}")
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        resp = self._require_client().request(
            OP_RUN_UNTIL_BREAK,
            struct.pack("<II", int(max_frames), flags),
            timeout=max(30.0, max_frames * 0.05),
        )
        return decode_run_result(resp)

    def disassemble(
        self,
        seg: int | None = None,
        off: int | None = None,
        *,
        count: int = 10,
    ) -> list[DisasmLine]:
        if seg is None or off is None:
            cpu = self.snapshot().cpu
            if seg is None:
                seg = int(cpu.cs)
            if off is None:
                off = int(cpu.ip)
        resp = self._require_client().request(
            OP_DISASSEMBLE,
            struct.pack("<HHI", int(seg) & 0xFFFF, int(off) & 0xFFFF, int(count)),
        )
        return parse_disasm_tsv(resp.decode("utf-8", errors="replace"))

    # --- Backend hooks ---

    def _apply_cpu_patch(self, patch: CCpuRegPatch) -> None:
        self._require_client().request(OP_SET_CPU_REGS, bytes(patch))

    def _peek_phys(self, addr24: int, length: int) -> bytes:
        return self._require_client().request(OP_PEEK_PHYS, struct.pack("<II", addr24, length))

    def _poke_phys(self, addr24: int, data: bytes) -> None:
        self._require_client().request(OP_POKE_PHYS, struct.pack("<I", addr24) + data)

    def _peek_seg_off(self, seg: int, off: int, length: int) -> bytes:
        return self._require_client().request(
            OP_PEEK_SEG_OFF,
            struct.pack("<HHI", seg, off, length),
        )

    def _poke_seg_off(self, seg: int, off: int, data: bytes) -> None:
        self._require_client().request(
            OP_POKE_SEG_OFF,
            struct.pack("<HH", seg, off) + data,
        )

    def _read_tvram(self) -> bytes:
        return self._require_client().request(OP_READ_TVRAM)

    def _read_gram_plane(self, bank: int, plane: int) -> bytes:
        return self._require_client().request(
            OP_READ_GRAM_PLANE,
            struct.pack("<II", bank, plane),
        )

    def _search_memory(
        self,
        start_phys: int,
        end_phys: int,
        pattern: bytes,
        mask: bytes | None,
        max_hits: int,
    ) -> list[int]:
        payload = (
            struct.pack("<IIIIB", start_phys, end_phys, max_hits, len(pattern), 1 if mask else 0)
            + pattern
            + (mask if mask is not None else b"")
        )
        resp = self._require_client().request(OP_SEARCH_MEMORY, payload)
        (count,) = struct.unpack_from("<I", resp, 0)
        return [struct.unpack_from("<I", resp, 4 + i * 4)[0] for i in range(count)]

    def _bp_add(self, spec: CQbBreakpointSpec) -> int:
        resp = self._require_client().request(OP_BP_ADD, bytes(spec))
        return int(struct.unpack("<I", resp)[0])

    def _bp_remove(self, bp_id: int) -> None:
        self._require_client().request(OP_BP_REMOVE, struct.pack("<I", bp_id))

    def _bp_set_enabled(self, bp_id: int, enabled: bool) -> None:
        self._require_client().request(
            OP_BP_SET_ENABLED,
            struct.pack("<IB", bp_id, 1 if enabled else 0),
        )

    def _bp_clear_all(self) -> None:
        self._require_client().request(OP_BP_CLEAR_ALL)

    def _bp_list(self) -> list[BreakpointInfo]:
        resp = self._require_client().request(OP_BP_LIST)
        return decode_bp_info_list(resp)

    def _trace_configure(self, flags: int, capacity: int) -> None:
        self._require_client().request(OP_TRACE_CONFIGURE, struct.pack("<II", flags, capacity))

    def _trace_clear(self) -> None:
        self._require_client().request(OP_TRACE_CLEAR)

    def _trace_stats(self) -> TraceStats:
        resp = self._require_client().request(OP_TRACE_STATS)
        return decode_trace_stats(resp)

    def _trace_drain_exec(self, max_entries: int) -> list[TraceExecEntry]:
        resp = self._require_client().request(OP_DRAIN_TRACE_EXEC, struct.pack("<I", max_entries))
        return decode_trace_exec(resp)

    def _trace_drain_io(self, max_entries: int) -> list[TraceIoEntry]:
        resp = self._require_client().request(OP_DRAIN_TRACE_IO, struct.pack("<I", max_entries))
        return decode_trace_io(resp)

    def _trace_drain_int(self, max_entries: int) -> list[TraceIntEntry]:
        resp = self._require_client().request(OP_DRAIN_TRACE_INT, struct.pack("<I", max_entries))
        return decode_trace_int(resp)

    def _trace_drain_dma(self, max_entries: int) -> list[TraceDmaEntry]:
        resp = self._require_client().request(OP_DRAIN_TRACE_DMA, struct.pack("<I", max_entries))
        return decode_trace_dma(resp)

    def _archive_configure(self, capacity: int) -> None:
        self._require_client().request(OP_ARCHIVE_CONFIGURE, struct.pack("<I", capacity))

    def _archive_clear(self) -> None:
        self._require_client().request(OP_ARCHIVE_CLEAR)

    def _archive_stats(self) -> tuple[int, int]:
        resp = self._require_client().request(OP_ARCHIVE_LEN)
        length, cap = struct.unpack("<II", resp)
        return int(length), int(cap)

    def _archive_meta(self, index: int) -> FrameMeta:
        resp = self._require_client().request(OP_ARCHIVE_GET_META, struct.pack("<I", index))
        return decode_frame_meta(resp)

    def _archive_bgra_view(self, index: int) -> tuple[memoryview, int, int, int]:
        resp = self._require_client().request(OP_ARCHIVE_GET_BGRA, struct.pack("<I", index))
        return decode_bgra_payload(resp)

    def _archive_audio_view(self, index: int) -> tuple[memoryview, int]:
        resp = self._require_client().request(OP_ARCHIVE_GET_AUDIO, struct.pack("<I", index))
        return decode_audio_payload(resp)

    def _archive_text(self, index: int) -> str:
        resp = self._require_client().request(OP_ARCHIVE_GET_TEXT, struct.pack("<I", index))
        return resp.decode("utf-8", errors="replace")

    def _archive_export_dir(self, dir_path: Path) -> None:
        self._require_client().request(OP_ARCHIVE_EXPORT_DIR, str(dir_path).encode("utf-8"))


def _resolve_mouse_button_is_left(button: MouseButton | str) -> int:
    try:
        return 1 if parse_mouse_button(button) == MouseButton.LEFT else 0
    except ValueError as exc:
        raise QuteBeeInvalidArgError(str(exc)) from exc


class QuteBee:
    """Entry-point factory for creating QuteBee-Debug headless and GUI sessions."""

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

    @staticmethod
    def launch_gui(
        config_path: str | Path,
        *,
        paused: bool = True,
        deterministic_rtc: RtcDateTime | datetime | tuple[int, int, int, int, int, int] | None = None,
        disk_readonly: bool = True,
        skip_sf2: bool = False,
        disable_audio_synth: bool = False,
        archive_capacity: int = 0,
        transport: str = "tcp",
        socket_path: str | Path | None = None,
        gui_path: str | Path | None = None,
        startup_timeout: float = 15.0,
    ) -> GuiSession:
        """Spawns `qutebee-debug` GUI process with local IPC enabled and connects automatically."""
        exe = find_gui_executable(gui_path)
        cmd: list[str] = [str(exe), "--config", str(Path(config_path))]

        temp_dir: tempfile.TemporaryDirectory[str] | None = None
        if transport == "unix":
            if socket_path is None:
                temp_dir = tempfile.TemporaryDirectory(prefix="qb_ipc_")
                sock_file = Path(temp_dir.name) / "ctrl.sock"
            else:
                sock_file = Path(socket_path)
            cmd.extend(["--control-socket", str(sock_file)])
        elif transport == "tcp":
            cmd.extend(["--control-port", "0"])
        else:
            raise QuteBeeInvalidArgError(
                f"Unsupported transport {transport!r} (expected 'tcp' or 'unix')"
            )

        if paused:
            cmd.append("--paused")
        if disk_readonly:
            cmd.append("--disk-readonly")
        if skip_sf2:
            cmd.append("--skip-sf2")
        if disable_audio_synth:
            cmd.append("--disable-audio-synth")
        if archive_capacity > 0:
            cmd.extend(["--archive-capacity", str(int(archive_capacity))])
        if deterministic_rtc is not None:
            dt = RtcDateTime.from_any(deterministic_rtc)
            cmd.extend(
                [
                    "--deterministic-rtc",
                    f"{dt.year:04d}-{dt.month:02d}-{dt.day:02d}T"
                    f"{dt.hour:02d}:{dt.minute:02d}:{dt.second:02d}",
                ]
            )

        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
        )

        ready: list[tuple[str, str]] = []
        stderr_tail: deque[str] = deque(maxlen=64)
        ready_event = threading.Event()

        def _drain_stdout() -> None:
            stream = proc.stdout
            if stream is None:
                return
            try:
                for line in stream:
                    if not ready_event.is_set():
                        parsed = parse_ready_line(line)
                        if parsed is not None:
                            ready.append(parsed)
                            ready_event.set()
            except ValueError:
                pass
            finally:
                try:
                    stream.close()
                except Exception:
                    pass

        def _drain_stderr() -> None:
            stream = proc.stderr
            if stream is None:
                return
            try:
                for line in stream:
                    stderr_tail.append(line.rstrip())
            except ValueError:
                pass
            finally:
                try:
                    stream.close()
                except Exception:
                    pass

        threading.Thread(target=_drain_stdout, daemon=True, name="qb-gui-stdout").start()
        stderr_thread = threading.Thread(
            target=_drain_stderr, daemon=True, name="qb-gui-stderr"
        )
        stderr_thread.start()

        deadline = time.monotonic() + startup_timeout
        while not ready_event.is_set():
            if proc.poll() is not None:
                stderr_thread.join(timeout=1.0)
                stderr_text = "\n".join(stderr_tail).strip()
                _close_process_pipes(proc)
                if temp_dir is not None:
                    temp_dir.cleanup()
                raise QuteBeeIoError(
                    f"QuteBee GUI exited prematurely (code={proc.returncode}): {stderr_text}"
                )
            if time.monotonic() >= deadline:
                _terminate_process(proc)
                if temp_dir is not None:
                    temp_dir.cleanup()
                raise QuteBeeTimeoutError(
                    f"Timed out after {startup_timeout:.1f}s waiting for QUTEBEE_IPC_READY"
                )
            ready_event.wait(timeout=0.05)

        endpoint, token = ready[0]
        try:
            client = IpcClient.connect(endpoint, token=token, timeout=startup_timeout)
        except Exception:
            _terminate_process(proc)
            if temp_dir is not None:
                temp_dir.cleanup()
            raise

        return GuiSession(
            client,
            token=token,
            process=proc,
            owns_process=True,
            temp_socket_dir=temp_dir,
        )

    @staticmethod
    def attach_gui(
        endpoint: str,
        *,
        token: str = "",
        timeout: float = 10.0,
    ) -> GuiSession:
        """Attaches to an already-running `qutebee-debug` GUI process over local IPC."""
        client = IpcClient.connect(endpoint, token=token, timeout=timeout)
        return GuiSession(client, token=token, owns_process=False)