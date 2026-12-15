# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
import re
from abc import ABC, abstractmethod
from datetime import datetime
from pathlib import Path
from typing import TypeVar
from collections.abc import Sequence

from ._ffi import CQbFrameMeta, FfiBinding, load_ffi_binding
from .errors import QuteBeeInvalidArgError, QuteBeeInvalidStateError, QuteBeeTimeoutError
from ._snapshot_ctypes import CQbRunResult, CSystemSnapshot
from .analyzer import BreakpointManager, MemoryView, RegistersView, TraceView
from .types import (
    CaptureFlags,
    DisasmLine,
    FrameMeta,
    ResetKind,
    RtcDateTime,
    RunFlags,
    RunResult,
)
from .input import Key, MouseButton, ascii_to_pc98_sequence
from .media import FrameArchiveView, write_png_rgba, write_ppm_rgba, write_wav_f32_stereo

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
        """Returns the last rendered frame as a `(height, width, 4)` uint8 `numpy.ndarray`.

        - `fmt="bgra"` with `copy=False`: zero-copy view directly over Rust's ARGB8888 buffer
          (valid until the next `step_*` / `reset` / `close`).
        - `fmt="rgba"`: RGBA8888 array converted in Rust (`qb_copy_framebuffer_rgba`).
        """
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
        raise QuteBeeInvalidArgError(f"Unsupported screen_numpy fmt: {fmt!r} (expected 'rgba' or 'bgra')")

    def audio_numpy(self, *, copy: bool = False):
        """Returns the last frame's stereo audio as a `(N, 2)` float32 `numpy.ndarray` (48kHz).

        With `copy=False` (default), returns a zero-copy view valid until the next `step_*`.
        """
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
        self._archive = FrameArchiveView(self)
        self._regs = RegistersView(self)
        self._mem = MemoryView(self)
        self._breakpoints = BreakpointManager(self)
        self._trace = TraceView(self)

    @property
    def is_closed(self) -> bool:
        return self._handle is None

    @property
    def ffi(self) -> FfiBinding:
        return self._ffi

    @property
    def archive(self) -> FrameArchiveView:
        return self._archive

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
        if isinstance(button, str):
            b = button.strip().lower()
            if b in ("left", "l"):
                is_left = 1
            elif b in ("right", "r"):
                is_left = 0
            else:
                raise QuteBeeInvalidArgError(f"Unknown mouse button: {button!r}")
        else:
            is_left = 1 if MouseButton(button) == MouseButton.LEFT else 0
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
