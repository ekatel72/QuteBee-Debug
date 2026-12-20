# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import re
from abc import ABC, abstractmethod
from collections.abc import Sequence
from datetime import datetime
from pathlib import Path
from typing import TypeVar

from ._snapshot_ctypes import CCpuRegPatch, CQbBreakpointSpec, CSystemSnapshot
from .analyzer import BreakpointManager, MemoryView, RegistersView, TraceView
from .errors import QuteBeeInvalidArgError, QuteBeeInvalidStateError, QuteBeeTimeoutError
from .input import Key, MouseButton, ascii_to_pc98_sequence, parse_mouse_button
from .media import FrameArchiveView, write_png_rgba, write_ppm_rgba, write_wav_f32_stereo
from .types import (
    BreakpointInfo,
    CaptureFlags,
    DisasmLine,
    FrameMeta,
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
_U32_MAX = 0xFFFF_FFFF
_U64_MAX = 0xFFFF_FFFF_FFFF_FFFF


def _resolve_capture_flags(
    *,
    render: bool,
    capture_flags: CaptureFlags | int | None,
) -> int:
    if capture_flags is not None:
        return int(capture_flags)
    return int(CaptureFlags.NONE if render else CaptureFlags.SKIP_RENDER)


def _resolve_mouse_button_is_left(button: MouseButton | str) -> int:
    try:
        return 1 if parse_mouse_button(button) == MouseButton.LEFT else 0
    except ValueError as exc:
        raise QuteBeeInvalidArgError(str(exc)) from exc


def _validate_u32(value: int, name: str) -> int:
    iv = int(value)
    if iv < 0 or iv > _U32_MAX:
        raise QuteBeeInvalidArgError(f"{name} must be in 0..=2^32-1, got {value}")
    return iv


def _validate_u64(value: int, name: str) -> int:
    iv = int(value)
    if iv < 0 or iv > _U64_MAX:
        raise QuteBeeInvalidArgError(f"{name} must be in 0..=2^64-1, got {value}")
    return iv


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

    # --- Validated template methods (delegating to backend raw hooks) ---

    def step_frame(
        self,
        *,
        render: bool = True,
        capture_flags: CaptureFlags | int | None = None,
    ) -> FrameMeta:
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        return self._step_frame_raw(flags)

    def step_frames(
        self,
        count: int,
        *,
        render: bool = False,
        capture_flags: CaptureFlags | int | None = None,
    ) -> FrameMeta:
        n = _validate_u32(count, "count")
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        return self._step_frames_raw(n, flags)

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

    def push_key(self, key: Key | int, pressed: bool, *, fire_cycle: int = 0) -> None:
        scan = int(key)
        if scan < 0 or scan > 0x7F:
            raise QuteBeeInvalidArgError(f"scan_code must be in 0x00..=0x7F, got {scan:#x}")
        fc = _validate_u64(fire_cycle, "fire_cycle")
        self._push_key_raw(scan, bool(pressed), fc)

    @abstractmethod
    def push_mouse_move(self, dx: int, dy: int) -> None:
        ...

    def push_mouse_button(self, button: MouseButton | str, pressed: bool) -> None:
        is_left = _resolve_mouse_button_is_left(button)
        self._push_mouse_button_raw(is_left, bool(pressed))

    @abstractmethod
    def clear_pending_inputs(self) -> None:
        ...

    # --- Floppy disk ---

    def insert_floppy(
        self,
        drive: int,
        source: str | Path | bytes | bytearray,
        *,
        write_protected: bool = False,
    ) -> None:
        if isinstance(source, (bytes, bytearray)):
            self._insert_floppy_bytes(int(drive), bytes(source), bool(write_protected))
        else:
            self._insert_floppy_file(int(drive), Path(source), bool(write_protected))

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

    def step_over(self, *, max_cycles: int = 10_000_000) -> RunResult:
        return self._step_over_raw(_validate_u64(max_cycles, "max_cycles"))

    def run_cycles(
        self,
        max_cycles: int,
        *,
        run_flags: RunFlags | int = RunFlags.NONE,
    ) -> RunResult:
        return self._run_cycles_raw(_validate_u64(max_cycles, "max_cycles"), int(run_flags))

    def run_until_break(
        self,
        max_frames: int = 600,
        *,
        render: bool = False,
        capture_flags: CaptureFlags | int | None = None,
    ) -> RunResult:
        n = _validate_u32(max_frames, "max_frames")
        flags = _resolve_capture_flags(render=render, capture_flags=capture_flags)
        return self._run_until_break_raw(n, flags)

    def disassemble(
        self,
        seg: int | None = None,
        off: int | None = None,
        *,
        count: int = 10,
    ) -> list[DisasmLine]:
        n = _validate_u32(count, "count")
        if seg is None or off is None:
            cpu = self.snapshot().cpu
            if seg is None:
                seg = int(cpu.cs)
            if off is None:
                off = int(cpu.ip)
        return self._disassemble_raw(int(seg) & 0xFFFF, int(off) & 0xFFFF, n)

    # --- Raw execution / input / media hooks implemented by subclasses ---

    @abstractmethod
    def _step_frame_raw(self, flags: int) -> FrameMeta:
        ...

    @abstractmethod
    def _step_frames_raw(self, count: int, flags: int) -> FrameMeta:
        ...

    @abstractmethod
    def _step_over_raw(self, max_cycles: int) -> RunResult:
        ...

    @abstractmethod
    def _run_cycles_raw(self, max_cycles: int, run_flags: int) -> RunResult:
        ...

    @abstractmethod
    def _run_until_break_raw(self, max_frames: int, flags: int) -> RunResult:
        ...

    @abstractmethod
    def _disassemble_raw(self, seg: int, off: int, count: int) -> list[DisasmLine]:
        ...

    @abstractmethod
    def _push_key_raw(self, scan_code: int, pressed: bool, fire_cycle: int) -> None:
        ...

    @abstractmethod
    def _push_mouse_button_raw(self, is_left: int, pressed: bool) -> None:
        ...

    @abstractmethod
    def _insert_floppy_bytes(self, drive: int, raw: bytes, write_protected: bool) -> None:
        ...

    @abstractmethod
    def _insert_floppy_file(self, drive: int, path: Path, write_protected: bool) -> None:
        ...

    # --- Internal backend hooks shared by Views / Managers ---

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

    def __del__(self) -> None:
        try:
            self.close()
        except Exception:
            pass


# Re-export concrete backends after `BaseSession` is bound.
from ._session_gui import GuiSession, attach_gui_session, launch_gui_session  # noqa: E402
from ._session_headless import HeadlessSession  # noqa: E402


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
        return launch_gui_session(
            config_path,
            paused=paused,
            deterministic_rtc=deterministic_rtc,
            disk_readonly=disk_readonly,
            skip_sf2=skip_sf2,
            disable_audio_synth=disable_audio_synth,
            archive_capacity=archive_capacity,
            transport=transport,
            socket_path=socket_path,
            gui_path=gui_path,
            startup_timeout=startup_timeout,
        )

    @staticmethod
    def attach_gui(
        endpoint: str,
        *,
        token: str = "",
        timeout: float = 10.0,
    ) -> GuiSession:
        """Attaches to an already-running `qutebee-debug` GUI process over local IPC."""
        return attach_gui_session(endpoint, token=token, timeout=timeout)


__all__ = ["BaseSession", "HeadlessSession", "GuiSession", "QuteBee"]