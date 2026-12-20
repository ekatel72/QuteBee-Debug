# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import struct
import subprocess
import tempfile
import threading
import time
from collections import deque
from datetime import datetime
from pathlib import Path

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
from ._snapshot_ctypes import CCpuRegPatch, CQbBreakpointSpec, CSystemSnapshot
from .errors import (
    QuteBeeInvalidArgError,
    QuteBeeInvalidStateError,
    QuteBeeIoError,
    QuteBeeTimeoutError,
)
from .session import BaseSession
from .types import (
    BreakpointInfo,
    DisasmLine,
    FrameMeta,
    GuiControlState,
    ResetKind,
    RtcDateTime,
    RunResult,
    TraceDmaEntry,
    TraceExecEntry,
    TraceIntEntry,
    TraceIoEntry,
    TraceStats,
)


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
        return decode_control_state(self._require_client().request(OP_PAUSE))

    def resume(self) -> GuiControlState:
        """Resumes 56.4Hz real-time GUI emulation for manual interactive play."""
        return decode_control_state(self._require_client().request(OP_RESUME))

    def control_state(self) -> GuiControlState:
        """Queries current GUI runner mode, client connection flag, and CPU CS:IP."""
        return decode_control_state(self._require_client().request(OP_GET_CONTROL_STATE))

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

    # --- Execution & lifecycle ---

    def _step_frame_raw(self, flags: int) -> FrameMeta:
        resp = self._require_client().request(OP_STEP_FRAME, struct.pack("<I", flags))
        return decode_frame_meta(resp)

    def _step_frames_raw(self, count: int, flags: int) -> FrameMeta:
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

    # --- Low-level input ---

    def _push_key_raw(self, scan_code: int, pressed: bool, fire_cycle: int) -> None:
        self._require_client().request(
            OP_PUSH_KEY,
            struct.pack("<BBHQ", scan_code, 1 if pressed else 0, 0, fire_cycle),
        )

    def push_mouse_move(self, dx: int, dy: int) -> None:
        self._require_client().request(OP_PUSH_MOUSE_MOVE, struct.pack("<ii", int(dx), int(dy)))

    def _push_mouse_button_raw(self, is_left: int, pressed: bool) -> None:
        self._require_client().request(
            OP_PUSH_MOUSE_BUTTON,
            struct.pack("<BB", is_left, 1 if pressed else 0),
        )

    def clear_pending_inputs(self) -> None:
        self._require_client().request(OP_CLEAR_PENDING_INPUTS)

    # --- Floppy disk ---

    def _insert_floppy_bytes(self, drive: int, raw: bytes, write_protected: bool) -> None:
        payload = struct.pack("<IB", drive, 1 if write_protected else 0) + raw
        self._require_client().request(OP_INSERT_FLOPPY_BYTES, payload)

    def _insert_floppy_file(self, drive: int, path: Path, write_protected: bool) -> None:
        payload = struct.pack("<IB", drive, 1 if write_protected else 0) + str(path).encode("utf-8")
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
        return decode_run_result(self._require_client().request(OP_STEP_INSTRUCTION))

    def _step_over_raw(self, max_cycles: int) -> RunResult:
        resp = self._require_client().request(OP_STEP_OVER, struct.pack("<Q", max_cycles))
        return decode_run_result(resp)

    def _run_cycles_raw(self, max_cycles: int, run_flags: int) -> RunResult:
        resp = self._require_client().request(
            OP_RUN_CYCLES,
            struct.pack("<QI", max_cycles, run_flags),
        )
        return decode_run_result(resp)

    def _run_until_break_raw(self, max_frames: int, flags: int) -> RunResult:
        resp = self._require_client().request(
            OP_RUN_UNTIL_BREAK,
            struct.pack("<II", max_frames, flags),
            timeout=max(30.0, max_frames * 0.05),
        )
        return decode_run_result(resp)

    def _disassemble_raw(self, seg: int, off: int, count: int) -> list[DisasmLine]:
        resp = self._require_client().request(
            OP_DISASSEMBLE,
            struct.pack("<HHI", seg, off, count),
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
            OP_PEEK_SEG_OFF, struct.pack("<HHI", seg, off, length)
        )

    def _poke_seg_off(self, seg: int, off: int, data: bytes) -> None:
        self._require_client().request(OP_POKE_SEG_OFF, struct.pack("<HH", seg, off) + data)

    def _read_tvram(self) -> bytes:
        return self._require_client().request(OP_READ_TVRAM)

    def _read_gram_plane(self, bank: int, plane: int) -> bytes:
        return self._require_client().request(
            OP_READ_GRAM_PLANE, struct.pack("<II", bank, plane)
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
            OP_BP_SET_ENABLED, struct.pack("<IB", bp_id, 1 if enabled else 0)
        )

    def _bp_clear_all(self) -> None:
        self._require_client().request(OP_BP_CLEAR_ALL)

    def _bp_list(self) -> list[BreakpointInfo]:
        return decode_bp_info_list(self._require_client().request(OP_BP_LIST))

    def _trace_configure(self, flags: int, capacity: int) -> None:
        self._require_client().request(OP_TRACE_CONFIGURE, struct.pack("<II", flags, capacity))

    def _trace_clear(self) -> None:
        self._require_client().request(OP_TRACE_CLEAR)

    def _trace_stats(self) -> TraceStats:
        return decode_trace_stats(self._require_client().request(OP_TRACE_STATS))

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


def launch_gui_session(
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
    stderr_thread = threading.Thread(target=_drain_stderr, daemon=True, name="qb-gui-stderr")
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


def attach_gui_session(
    endpoint: str,
    *,
    token: str = "",
    timeout: float = 10.0,
) -> GuiSession:
    """Attaches to an already-running `qutebee-debug` GUI process over local IPC."""
    client = IpcClient.connect(endpoint, token=token, timeout=timeout)
    return GuiSession(client, token=token, owns_process=False)