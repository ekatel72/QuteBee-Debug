# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes
import os
import shutil
import socket
import struct
import sys
from pathlib import Path

from ._ffi import (
    EXPECTED_SNAPSHOT_ABI_VERSION,
    CQbFrameMeta,
)
from ._snapshot_ctypes import (
    CCpuRegPatch,
    CQbBreakpointInfo,
    CQbRunResult,
    CQbTraceDmaEntry,
    CQbTraceExecEntry,
    CQbTraceIntEntry,
    CQbTraceIoEntry,
    CQbTraceStats,
    CSystemSnapshot,
)
from .errors import (
    QuteBeeAbiMismatchError,
    QuteBeeInvalidArgError,
    QuteBeeIoError,
    status_to_exception,
)
from .types import (
    BreakpointInfo,
    ControlMode,
    DisasmLine,
    FrameMeta,
    GuiControlState,
    RunResult,
    StopReason,
    TraceDmaEntry,
    TraceExecEntry,
    TraceIntEntry,
    TraceIoEntry,
    TraceStats,
)
from ._utils import parse_disasm_tsv

IPC_MAGIC = b"QBIP"
IPC_VERSION = 1
IPC_HEADER_STRUCT = struct.Struct("<4sHHiI")
IPC_MAX_PAYLOAD_BYTES = 64 * 1024 * 1024

# --- Wire opcodes (1:1 with `src-debug/src/ipc_protocol/mod.rs`) ---
OP_HELLO = 0x0001
OP_PING = 0x0002
OP_SHUTDOWN = 0x0003

OP_PAUSE = 0x0010
OP_RESUME = 0x0011
OP_GET_CONTROL_STATE = 0x0012
OP_WAIT_FOR_PAUSE = 0x0013
OP_SET_PREVIEW_THROTTLE = 0x0014

OP_STEP_FRAME = 0x0020
OP_STEP_FRAMES = 0x0021
OP_RESET = 0x0022
OP_RELOAD_CLEAN = 0x0023
OP_STEP_INSTRUCTION = 0x0024
OP_STEP_OVER = 0x0025
OP_RUN_CYCLES = 0x0026
OP_RUN_UNTIL_BREAK = 0x0027

OP_PUSH_KEY = 0x0030
OP_PUSH_MOUSE_MOVE = 0x0031
OP_PUSH_MOUSE_BUTTON = 0x0032
OP_CLEAR_PENDING_INPUTS = 0x0033
OP_INSERT_FLOPPY_BYTES = 0x0034
OP_INSERT_FLOPPY_FILE = 0x0035
OP_EJECT_FLOPPY = 0x0036
OP_SET_FLOPPY_WP = 0x0037

OP_READ_TEXT_SCREEN = 0x0040
OP_GET_FRAMEBUFFER_BGRA = 0x0041
OP_GET_FRAMEBUFFER_RGBA = 0x0042
OP_GET_AUDIO_F32 = 0x0043

OP_ARCHIVE_CONFIGURE = 0x0048
OP_ARCHIVE_CLEAR = 0x0049
OP_ARCHIVE_LEN = 0x004A
OP_ARCHIVE_GET_META = 0x004B
OP_ARCHIVE_GET_BGRA = 0x004C
OP_ARCHIVE_GET_AUDIO = 0x004D
OP_ARCHIVE_GET_TEXT = 0x004E
OP_ARCHIVE_EXPORT_DIR = 0x004F

OP_SNAPSHOT = 0x0050
OP_SET_CPU_REGS = 0x0051
OP_PEEK_PHYS = 0x0052
OP_POKE_PHYS = 0x0053
OP_PEEK_SEG_OFF = 0x0054
OP_POKE_SEG_OFF = 0x0055
OP_READ_TVRAM = 0x0056
OP_READ_GRAM_PLANE = 0x0057
OP_SEARCH_MEMORY = 0x0058
OP_DISASSEMBLE = 0x0059

OP_BP_ADD = 0x0060
OP_BP_REMOVE = 0x0061
OP_BP_SET_ENABLED = 0x0062
OP_BP_CLEAR_ALL = 0x0063
OP_BP_LIST = 0x0064

OP_TRACE_CONFIGURE = 0x0070
OP_TRACE_CLEAR = 0x0071
OP_TRACE_STATS = 0x0072
OP_DRAIN_TRACE_EXEC = 0x0073
OP_DRAIN_TRACE_IO = 0x0074
OP_DRAIN_TRACE_INT = 0x0075
OP_DRAIN_TRACE_DMA = 0x0076

_CONTROL_STATE_STRUCT = struct.Struct("<BBHHHIIQQ")


def find_gui_executable(gui_path: str | Path | None = None) -> Path:
    """Locates the `qutebee-debug` GUI binary (explicit path, env var, target/, or PATH)."""
    if gui_path is not None:
        p = Path(gui_path)
        if p.is_file():
            return p
        raise QuteBeeIoError(f"QuteBee GUI executable not found: {p}")

    env_path = os.environ.get("QUTEBEE_GUI_PATH")
    if env_path:
        p = Path(env_path)
        if p.is_file():
            return p
        raise QuteBeeIoError(f"QUTEBEE_GUI_PATH does not exist: {p}")

    exe_name = "qutebee-debug.exe" if sys.platform == "win32" else "qutebee-debug"
    repo_root = Path(__file__).resolve().parents[2]
    candidates = [
        repo_root / "target" / "release" / exe_name,
        repo_root / "target" / "debug" / exe_name,
    ]
    for cand in candidates:
        if cand.is_file():
            return cand

    which = shutil.which(exe_name)
    if which:
        return Path(which)

    searched = ", ".join(str(c) for c in candidates)
    raise QuteBeeIoError(
        f"Could not find {exe_name}. Build with `cargo build --release -p qutebee-gui` "
        f"or pass gui_path / set QUTEBEE_GUI_PATH. Searched: {searched}"
    )


def parse_ready_line(line: str) -> tuple[str, str] | None:
    """Parses `QUTEBEE_IPC_READY endpoint=<URL> token=<HEX>` emitted by the GUI process."""
    s = line.strip()
    if not s.startswith("QUTEBEE_IPC_READY "):
        return None
    endpoint = ""
    token = ""
    for part in s.split()[1:]:
        if part.startswith("endpoint="):
            endpoint = part[len("endpoint=") :]
        elif part.startswith("token="):
            token = part[len("token=") :]
    if not endpoint:
        return None
    return endpoint, token


def decode_control_state(data: bytes) -> GuiControlState:
    if len(data) != _CONTROL_STATE_STRUCT.size:
        raise QuteBeeAbiMismatchError(
            f"ControlState size mismatch: expected {_CONTROL_STATE_STRUCT.size}, got {len(data)}"
        )
    mode, connected, cs, ip, _pad, stop_reason, break_id, frame_no, total_cycles = (
        _CONTROL_STATE_STRUCT.unpack(data)
    )
    return GuiControlState(
        mode=ControlMode(mode),
        client_connected=bool(connected),
        cs=cs,
        ip=ip,
        last_stop_reason=StopReason(stop_reason),
        last_break_id=break_id,
        frame_number=frame_no,
        total_cycles=total_cycles,
    )


def _decode_struct(data: bytes, cls, name: str):
    expected = ctypes.sizeof(cls)
    if len(data) != expected:
        raise QuteBeeAbiMismatchError(
            f"{name} size mismatch: expected {expected}, got {len(data)}"
        )
    return cls.from_buffer_copy(data)


def decode_frame_meta(data: bytes) -> FrameMeta:
    return _decode_struct(data, CQbFrameMeta, "FrameMeta").to_python()


def decode_run_result(data: bytes) -> RunResult:
    return _decode_struct(data, CQbRunResult, "RunResult").to_python()


def decode_trace_stats(data: bytes) -> TraceStats:
    return _decode_struct(data, CQbTraceStats, "TraceStats").to_python()


def decode_snapshot(data: bytes) -> CSystemSnapshot:
    return _decode_struct(data, CSystemSnapshot, "SystemSnapshot")


def decode_bp_info_list(data: bytes) -> list[BreakpointInfo]:
    return _decode_struct_array(data, CQbBreakpointInfo, "Breakpoint list")


def decode_trace_exec(data: bytes) -> list[TraceExecEntry]:
    return _decode_struct_array(data, CQbTraceExecEntry, "TraceExec")


def decode_trace_io(data: bytes) -> list[TraceIoEntry]:
    return _decode_struct_array(data, CQbTraceIoEntry, "TraceIo")


def decode_trace_int(data: bytes) -> list[TraceIntEntry]:
    return _decode_struct_array(data, CQbTraceIntEntry, "TraceInt")


def decode_trace_dma(data: bytes) -> list[TraceDmaEntry]:
    return _decode_struct_array(data, CQbTraceDmaEntry, "TraceDma")


def _decode_struct_array(data: bytes, cls, name: str = "Array"):
    if len(data) < 4:
        raise QuteBeeAbiMismatchError(f"Truncated {name} response")
    (count,) = struct.unpack_from("<I", data, 0)
    elem_sz = ctypes.sizeof(cls)
    if len(data) != 4 + count * elem_sz:
        raise QuteBeeAbiMismatchError(f"{name} payload size mismatch")
    return [cls.from_buffer_copy(data, 4 + i * elem_sz).to_python() for i in range(count)]


def decode_rgba_payload(data: bytes) -> tuple[bytearray, int, int]:
    if len(data) < 8:
        raise QuteBeeAbiMismatchError("Truncated RGBA framebuffer response")
    w, h = struct.unpack_from("<II", data, 0)
    expected = int(w) * int(h) * 4
    if len(data) != 8 + expected:
        raise QuteBeeAbiMismatchError(
            f"RGBA payload size mismatch: expected {8 + expected}, got {len(data)}"
        )
    return bytearray(data[8:]), int(w), int(h)


def decode_bgra_payload(data: bytes) -> tuple[memoryview, int, int, int]:
    if len(data) < 12:
        raise QuteBeeAbiMismatchError("Truncated BGRA framebuffer response")
    w, h, stride = struct.unpack_from("<III", data, 0)
    if w == 0 or h == 0 or stride == 0:
        return memoryview(b""), 0, 0, 0
    expected = int(h) * int(stride)
    if len(data) != 12 + expected:
        raise QuteBeeAbiMismatchError(
            f"BGRA payload size mismatch: expected {12 + expected}, got {len(data)}"
        )
    return memoryview(bytearray(data[12:])).cast("B"), int(w), int(h), int(stride)


def decode_audio_payload(data: bytes) -> tuple[memoryview, int]:
    if len(data) < 8:
        raise QuteBeeAbiMismatchError("Truncated audio response")
    rate, count = struct.unpack_from("<II", data, 0)
    if count == 0:
        return memoryview(bytearray()).cast("f"), int(rate)
    expected = int(count) * 4
    if len(data) != 8 + expected:
        raise QuteBeeAbiMismatchError(
            f"Audio payload size mismatch: expected {8 + expected}, got {len(data)}"
        )
    return memoryview(bytearray(data[8:])).cast("B").cast("f"), int(rate)


class IpcClient:
    """Synchronous length-prefixed binary IPC client for `qutebee-debug` GUI."""

    def __init__(self, endpoint: str, sock: socket.socket) -> None:
        self.endpoint = endpoint
        self._sock: socket.socket | None = sock

    @classmethod
    def connect(
        cls,
        endpoint: str,
        *,
        token: str = "",
        timeout: float = 10.0,
    ) -> IpcClient:
        sock = _open_socket(endpoint, timeout)
        client = cls(endpoint, sock)
        try:
            client.hello(token)
        except Exception:
            client.close()
            raise
        return client

    @property
    def is_closed(self) -> bool:
        return self._sock is None

    def hello(self, token: str = "") -> None:
        resp = self.request(OP_HELLO, token.encode("utf-8"))
        if len(resp) != 16:
            raise QuteBeeAbiMismatchError(
                f"Invalid OP_HELLO response length: expected 16, got {len(resp)}"
            )
        ipc_ver, _pad, snap_ver, snap_sz, patch_sz = struct.unpack("<HHIII", resp)
        if ipc_ver != IPC_VERSION:
            raise QuteBeeAbiMismatchError(
                f"IPC protocol version mismatch: server={ipc_ver}, python={IPC_VERSION}"
            )
        if snap_ver != EXPECTED_SNAPSHOT_ABI_VERSION:
            raise QuteBeeAbiMismatchError(
                f"SystemSnapshot ABI mismatch: server={snap_ver}, python={EXPECTED_SNAPSHOT_ABI_VERSION}"
            )
        py_snap_sz = ctypes.sizeof(CSystemSnapshot)
        if snap_sz != py_snap_sz:
            raise QuteBeeAbiMismatchError(
                f"SystemSnapshot size mismatch: server={snap_sz}, python={py_snap_sz}"
            )
        py_patch_sz = ctypes.sizeof(CCpuRegPatch)
        if patch_sz != py_patch_sz:
            raise QuteBeeAbiMismatchError(
                f"CpuRegPatch size mismatch: server={patch_sz}, python={py_patch_sz}"
            )

    def request(
        self,
        opcode: int,
        payload: bytes | bytearray | memoryview = b"",
        *,
        timeout: float | None = None,
    ) -> bytes:
        sock = self._sock
        if sock is None:
            raise QuteBeeIoError("IPC client connection is already closed")

        body = bytes(payload)
        header = IPC_HEADER_STRUCT.pack(IPC_MAGIC, IPC_VERSION, int(opcode), 0, len(body))

        prev_timeout = sock.gettimeout()
        if timeout is not None:
            sock.settimeout(timeout)
        try:
            sock.sendall(header)
            if body:
                sock.sendall(body)

            raw_hdr = _recv_exact(sock, IPC_HEADER_STRUCT.size)
            magic, version, resp_op, status, resp_len = IPC_HEADER_STRUCT.unpack(raw_hdr)
            if magic != IPC_MAGIC:
                self.close()
                raise QuteBeeIoError(f"Invalid IPC response magic: {magic!r}")
            if version != IPC_VERSION:
                self.close()
                raise QuteBeeAbiMismatchError(f"Unexpected IPC response version: {version}")
            if resp_op != int(opcode):
                self.close()
                raise QuteBeeIoError(
                    f"IPC opcode mismatch: sent 0x{opcode:04X}, got 0x{resp_op:04X}"
                )
            if resp_len > IPC_MAX_PAYLOAD_BYTES:
                self.close()
                raise QuteBeeIoError(f"IPC response payload too large: {resp_len} bytes")
            resp_payload = _recv_exact(sock, resp_len) if resp_len > 0 else b""
        except OSError as exc:
            self.close()
            raise QuteBeeIoError(f"IPC transport error on {self.endpoint}: {exc}") from exc
        finally:
            if timeout is not None and self._sock is not None:
                try:
                    sock.settimeout(prev_timeout)
                except OSError:
                    pass

        if status != 0:
            msg = resp_payload.decode("utf-8", errors="replace")
            raise status_to_exception(status, msg)
        return resp_payload

    def close(self) -> None:
        sock = self._sock
        if sock is not None:
            self._sock = None
            try:
                sock.close()
            except OSError:
                pass


def _open_socket(endpoint: str, timeout: float) -> socket.socket:
    ep = endpoint.strip()
    if ep.startswith("unix://") or ep.startswith("/"):
        if not hasattr(socket, "AF_UNIX"):
            raise QuteBeeInvalidArgError(
                f"Unix domain sockets are not supported on this platform: {ep}"
            )
        sock_path = ep[len("unix://") :] if ep.startswith("unix://") else ep
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(timeout)
        try:
            sock.connect(sock_path)
        except OSError as exc:
            sock.close()
            raise QuteBeeIoError(f"Failed to connect to Unix socket {sock_path}: {exc}") from exc
        return sock

    host_port = ep[len("tcp://") :] if ep.startswith("tcp://") else ep
    if ":" not in host_port:
        raise QuteBeeInvalidArgError(
            f"Invalid IPC endpoint {endpoint!r} (expected tcp://127.0.0.1:<port> or unix://<path>)"
        )
    host, port_s = host_port.rsplit(":", 1)
    try:
        port = int(port_s)
    except ValueError as exc:
        raise QuteBeeInvalidArgError(f"Invalid port in endpoint {endpoint!r}") from exc

    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.settimeout(timeout)
    try:
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        sock.connect((host, port))
    except OSError as exc:
        sock.close()
        raise QuteBeeIoError(f"Failed to connect to {host}:{port}: {exc}") from exc
    return sock


def _recv_exact(sock: socket.socket, n: int) -> bytes:
    buf = bytearray(n)
    view = memoryview(buf)
    received = 0
    while received < n:
        chunk = sock.recv_into(view[received:])
        if chunk == 0:
            raise QuteBeeIoError("IPC connection closed unexpectedly by peer")
        received += chunk
    return bytes(buf)