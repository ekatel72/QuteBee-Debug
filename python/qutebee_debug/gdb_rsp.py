# SPDX-License-Identifier: GPL-2.0-or-later
"""GDB Remote Serial Protocol (RSP) server for QuteBee-Debug (`i8086` / PC-9801 16-bit).

Works identically with `HeadlessSession` (FFI), `GuiSession` (IPC), and `QuteBee.attach_gui()`.
Uses only Python standard library modules (`socket`, `select`, `struct`, `argparse`).

Compatible clients:
  - GNU GDB (`set architecture i8086` -> `target remote 127.0.0.1:1234`)
  - Ghidra Debugger (GDB / gdbserver connector, x86:LE:16:Real Mode)
  - IDA Pro (Remote GDB debugger)
  - Radare2 / Rizin (`r2 -a x86 -b 16 -d gdb://127.0.0.1:1234`)

CLI usage:
    PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp config.toml --port 1234
    PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp config.toml --gui --port 1234
    PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp --attach tcp://127.0.0.1:54321 --token <TOK> --port 1234
"""
from __future__ import annotations

import argparse
import select
import socket
import struct
import sys
from pathlib import Path
from typing import TYPE_CHECKING

from .errors import QuteBeeError
from .types import (
    AccessKind,
    BreakpointKind,
    CpuFlag,
    IoTargetFilter,
    ResetKind,
    StopReason,
    TraceFlags,
)
from ._utils import format_cpu_flags, parse_access_kind, parse_int

if TYPE_CHECKING:
    from .session import BaseSession

# GDB standard `org.gnu.gdb.i386.core` register order (16 x 32-bit little-endian = 64 bytes).
# On 16-bit PC-9801 (V30 / 80286), upper 16 bits are zero-extended and fs/gs are 0.
_GDB_I386_REG_NAMES: tuple[str, ...] = (
    "eax",
    "ecx",
    "edx",
    "ebx",
    "esp",
    "ebp",
    "esi",
    "edi",
    "eip",
    "eflags",
    "cs",
    "ss",
    "ds",
    "es",
    "fs",
    "gs",
)

_GDB_REG_TO_QUTEBEE: dict[int, str] = {
    0: "ax",
    1: "cx",
    2: "dx",
    3: "bx",
    4: "sp",
    5: "bp",
    6: "si",
    7: "di",
    8: "ip",
    9: "flags",
    10: "cs",
    11: "ss",
    12: "ds",
    13: "es",
}

_TARGET_XML = (
    '<?xml version="1.0"?>\n'
    '<!DOCTYPE target SYSTEM "gdb-target.dtd">\n'
    '<target version="1.0">\n'
    "  <architecture>i8086</architecture>\n"
    '  <feature name="org.gnu.gdb.i386.core">\n'
    '    <reg name="eax" bitsize="32" type="int32"/>\n'
    '    <reg name="ecx" bitsize="32" type="int32"/>\n'
    '    <reg name="edx" bitsize="32" type="int32"/>\n'
    '    <reg name="ebx" bitsize="32" type="int32"/>\n'
    '    <reg name="esp" bitsize="32" type="data_ptr"/>\n'
    '    <reg name="ebp" bitsize="32" type="data_ptr"/>\n'
    '    <reg name="esi" bitsize="32" type="int32"/>\n'
    '    <reg name="edi" bitsize="32" type="int32"/>\n'
    '    <reg name="eip" bitsize="32" type="code_ptr"/>\n'
    '    <reg name="eflags" bitsize="32" type="int32"/>\n'
    '    <reg name="cs" bitsize="32" type="int32"/>\n'
    '    <reg name="ss" bitsize="32" type="int32"/>\n'
    '    <reg name="ds" bitsize="32" type="int32"/>\n'
    '    <reg name="es" bitsize="32" type="int32"/>\n'
    '    <reg name="fs" bitsize="32" type="int32"/>\n'
    '    <reg name="gs" bitsize="32" type="int32"/>\n'
    "  </feature>\n"
    "</target>\n"
).encode("ascii")

_MAX_PACKET_SIZE = 4096


def _rsp_checksum(data: bytes) -> int:
    return sum(data) & 0xFF


def _encode_rsp_packet(payload: bytes) -> bytes:
    """Wraps payload into `$<escaped>#<hh>` GDB RSP wire format."""
    escaped = bytearray()
    for b in payload:
        if b in (0x23, 0x24, 0x2A, 0x7D):  # '#', '$', '*', '}'
            escaped.append(0x7D)
            escaped.append(b ^ 0x20)
        else:
            escaped.append(b)
    csum = _rsp_checksum(escaped)
    return b"$" + bytes(escaped) + f"#{csum:02x}".encode("ascii")


def _unescape_rsp_binary(data: bytes) -> bytes:
    """Decodes GDB RSP `0x7d` escape sequences (used in `X` binary memory write packets)."""
    out = bytearray()
    i = 0
    n = len(data)
    while i < n:
        b = data[i]
        if b == 0x7D and i + 1 < n:
            out.append(data[i + 1] ^ 0x20)
            i += 2
        else:
            out.append(b)
            i += 1
    return bytes(out)


def _parse_int_auto(text: str, *, default_base: int = 16) -> int:
    s = text.strip().lower()
    if s.startswith("0x"):
        return int(s, 16)
    return int(s, default_base)


class GdbRspServer:
    """Single-client TCP GDB RSP server bound to a QuteBee-Debug `BaseSession`."""

    def __init__(
        self,
        session: BaseSession,
        *,
        host: str = "127.0.0.1",
        port: int = 1234,
        render_on_run: bool = False,
        continue_chunk_frames: int = 2,
        verbose: bool = True,
    ) -> None:
        self._session = session
        self._host = host
        self._port = int(port)
        self._render_on_run = bool(render_on_run)
        self._continue_chunk_frames = max(1, int(continue_chunk_frames))
        self._verbose = bool(verbose)

        self._listener: socket.socket | None = None
        self._no_ack_mode = False
        self._stop_requested = False
        # Map (gdb_type, addr, kind) -> QuteBee breakpoint id
        self._gdb_bps: dict[tuple[int, int, int], int] = {}
        # Map QuteBee breakpoint id -> (gdb_type, addr) for stop-reply watchpoint attribution
        self._bp_id_meta: dict[int, tuple[int, int]] = {}
        self._rx_buf = bytearray()

    @property
    def bound_address(self) -> tuple[str, int]:
        if self._listener is None:
            return (self._host, self._port)
        addr = self._listener.getsockname()
        return (str(addr[0]), int(addr[1]))

    def _log(self, msg: str) -> None:
        if self._verbose:
            print(f"[gdb-rsp] {msg}", file=sys.stderr, flush=True)

    def bind(self) -> tuple[str, int]:
        """Opens and binds the TCP listening socket (call before `serve_forever` to read port 0)."""
        if self._listener is not None:
            return self.bound_address
        sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind((self._host, self._port))
        sock.listen(1)
        sock.settimeout(0.5)
        self._listener = sock
        return self.bound_address

    def stop(self) -> None:
        self._stop_requested = True

    def close(self) -> None:
        self._stop_requested = True
        if self._listener is not None:
            try:
                self._listener.close()
            except OSError:
                pass
            self._listener = None

    def serve_once(self) -> None:
        """Accepts a single GDB client connection and serves until disconnect or `k`/`D`."""
        host, port = self.bind()
        assert self._listener is not None
        self._log(f"Listening on {host}:{port} (i8086 / PC-9801). Waiting for GDB/Ghidra client...")
        while not self._stop_requested:
            try:
                conn, peer = self._listener.accept()
                break
            except socket.timeout:
                continue
        else:
            return

        self._handle_client(conn, peer)

    def serve_forever(self) -> None:
        """Accepts GDB clients sequentially until `stop()` or `KeyboardInterrupt`."""
        host, port = self.bind()
        assert self._listener is not None
        self._log(f"Listening on {host}:{port} (i8086 / PC-9801). Ctrl-C to exit.")
        try:
            while not self._stop_requested:
                try:
                    conn, peer = self._listener.accept()
                except socket.timeout:
                    continue
                self._handle_client(conn, peer)
        except KeyboardInterrupt:
            self._log("Shutting down on KeyboardInterrupt.")
        finally:
            self.close()

    # --- Wire I/O ---

    def _send_raw(self, conn: socket.socket, data: bytes) -> None:
        conn.sendall(data)

    def _send_packet(self, conn: socket.socket, payload: bytes | str) -> None:
        raw = payload.encode("ascii") if isinstance(payload, str) else payload
        self._send_raw(conn, _encode_rsp_packet(raw))

    def _recv_packet(self, conn: socket.socket) -> bytes | None:
        """Reads the next complete RSP packet payload (or `b'\\x03'` for Ctrl-C, `None` on EOF)."""
        while not self._stop_requested:
            parsed = self._try_pop_packet(conn)
            if parsed is not None:
                return parsed
            try:
                chunk = conn.recv(4096)
            except socket.timeout:
                continue
            except OSError:
                return None
            if not chunk:
                return None
            self._rx_buf.extend(chunk)
        return None

    def _try_pop_packet(self, conn: socket.socket) -> bytes | None:
        while self._rx_buf:
            head = self._rx_buf[0]
            if head in (0x2B, 0x2D):  # '+' ACK / '-' NACK
                del self._rx_buf[0]
                continue
            if head == 0x03:  # Ctrl-C interrupt
                del self._rx_buf[0]
                return b"\x03"
            if head != 0x24:  # Discard stray bytes before '$'
                del self._rx_buf[0]
                continue

            hash_idx = self._rx_buf.find(b"#", 1)
            if hash_idx == -1 or len(self._rx_buf) < hash_idx + 3:
                return None

            body = bytes(self._rx_buf[1:hash_idx])
            csum_hex = bytes(self._rx_buf[hash_idx + 1 : hash_idx + 3])
            del self._rx_buf[: hash_idx + 3]

            try:
                expected = int(csum_hex.decode("ascii"), 16)
            except (UnicodeDecodeError, ValueError):
                expected = -1

            if expected != _rsp_checksum(body):
                if not self._no_ack_mode:
                    self._send_raw(conn, b"-")
                continue

            if not self._no_ack_mode:
                self._send_raw(conn, b"+")
            return body
        return None

    def _poll_ctrl_c(self, conn: socket.socket) -> bool:
        """Non-blocking check for incoming `0x03` Ctrl-C while executing `c` / `vCont;c`."""
        if 0x03 in self._rx_buf:
            idx = self._rx_buf.index(0x03)
            del self._rx_buf[idx]
            return True
        ready, _, _ = select.select([conn], [], [], 0.0)
        if not ready:
            return False
        try:
            chunk = conn.recv(256)
        except OSError:
            return True
        if not chunk:
            return True
        self._rx_buf.extend(chunk)
        if 0x03 in self._rx_buf:
            idx = self._rx_buf.index(0x03)
            del self._rx_buf[idx]
            return True
        return False

    # --- Session lifecycle ---

    def _handle_client(self, conn: socket.socket, peer: tuple[str, int]) -> None:
        self._no_ack_mode = False
        self._rx_buf.clear()
        self._log(f"Client connected from {peer[0]}:{peer[1]}")

        # Ensure GUI session is paused before inspecting state
        if hasattr(self._session, "pause"):
            try:
                self._session.pause()  # type: ignore[attr-defined]
            except Exception:
                pass

        conn.settimeout(0.25)
        try:
            while not self._stop_requested:
                pkt = self._recv_packet(conn)
                if pkt is None:
                    break
                if pkt == b"\x03":
                    self._send_packet(conn, "S02")
                    continue
                reply, disconnect = self._dispatch_packet(conn, pkt)
                if reply is not None:
                    self._send_packet(conn, reply)
                if disconnect:
                    break
        except (BrokenPipeError, ConnectionResetError, OSError) as exc:
            self._log(f"Connection closed: {exc}")
        finally:
            self._clear_gdb_breakpoints()
            try:
                conn.close()
            except OSError:
                pass
            self._log(f"Client disconnected from {peer[0]}:{peer[1]}")

    def _clear_gdb_breakpoints(self) -> None:
        for bp_id in list(self._gdb_bps.values()):
            try:
                self._session.breakpoints.remove(bp_id)
            except Exception:
                pass
        self._gdb_bps.clear()
        self._bp_id_meta.clear()

    # --- Register & Memory helpers ---

    def _read_all_regs_hex(self) -> str:
        c = self._session.snapshot().cpu
        vals = (
            int(c.ax),
            int(c.cx),
            int(c.dx),
            int(c.bx),
            int(c.sp),
            int(c.bp),
            int(c.si),
            int(c.di),
            int(c.ip),
            int(c.flags),
            int(c.cs),
            int(c.ss),
            int(c.ds),
            int(c.es),
            0,  # fs
            0,  # gs
        )
        return struct.pack("<16I", *vals).hex()

    def _write_all_regs_hex(self, hex_data: str) -> str:
        try:
            raw = bytes.fromhex(hex_data)
        except ValueError:
            return "E01"
        n_regs = len(raw) // 4
        if n_regs == 0:
            return "E01"
        vals = struct.unpack(f"<{n_regs}I", raw[: n_regs * 4])
        patch: dict[str, int] = {}
        for idx, val in enumerate(vals):
            name = _GDB_REG_TO_QUTEBEE.get(idx)
            if name is not None:
                patch[name] = val & 0xFFFF
        if patch:
            self._session.regs.update(**patch)
        return "OK"

    def _read_one_reg_hex(self, reg_idx: int) -> str:
        if reg_idx < 0 or reg_idx >= len(_GDB_I386_REG_NAMES):
            return "E01"
        name = _GDB_REG_TO_QUTEBEE.get(reg_idx)
        if name is None:
            return struct.pack("<I", 0).hex()
        val = int(getattr(self._session.snapshot().cpu, name)) & 0xFFFF
        return struct.pack("<I", val).hex()

    def _write_one_reg_hex(self, reg_idx: int, hex_val: str) -> str:
        if reg_idx < 0 or reg_idx >= len(_GDB_I386_REG_NAMES):
            return "E01"
        try:
            raw = bytes.fromhex(hex_val)
        except ValueError:
            return "E01"
        if len(raw) not in (2, 4):
            return "E01"
        val = struct.unpack("<H" if len(raw) == 2 else "<I", raw)[0] & 0xFFFF
        name = _GDB_REG_TO_QUTEBEE.get(reg_idx)
        if name is not None:
            self._session.regs.update(**{name: val})
        return "OK"

    # --- Execution & Stop Replies ---

    def _format_stop_reply(self, stop_reason: StopReason, break_id: int) -> str:
        if stop_reason == StopReason.OBSERVER_BREAK and break_id in self._bp_id_meta:
            bp_type, addr = self._bp_id_meta[break_id]
            if bp_type == 2:
                return f"T05watch:{addr:x};thread:1;"
            if bp_type == 3:
                return f"T05rwatch:{addr:x};thread:1;"
            if bp_type == 4:
                return f"T05awatch:{addr:x};thread:1;"
        return "T05thread:1;"

    def _do_step(self) -> str:
        res = self._session.step_instruction()
        return self._format_stop_reply(res.stop_reason, res.break_id)

    def _do_continue(self, conn: socket.socket) -> str:
        while not self._stop_requested:
            if self._poll_ctrl_c(conn):
                return "T02thread:1;"
            res = self._session.run_until_break(
                max_frames=self._continue_chunk_frames,
                render=self._render_on_run,
            )
            if res.stop_reason == StopReason.OBSERVER_BREAK:
                return self._format_stop_reply(res.stop_reason, res.break_id)
            if res.stop_reason == StopReason.CPU_RESET:
                return "T05thread:1;"
        return "T02thread:1;"

    # --- Breakpoints / Watchpoints ---

    def _handle_bp_toggle(self, add: bool, body: str) -> str:
        # Format: `Z<type>,<addr>,<kind>[;...]`
        core = body.split(";", 1)[0]
        parts = core.split(",")
        if len(parts) < 3:
            return "E01"
        try:
            bp_type = int(parts[0], 16)
            addr = int(parts[1], 16)
            kind = int(parts[2], 16)
        except ValueError:
            return "E01"

        key = (bp_type, addr, kind)
        if add:
            if key in self._gdb_bps:
                return "OK"
            if bp_type in (0, 1):
                bp_id = self._session.breakpoints.add_exec_phys(addr)
            elif bp_type == 2:
                end = addr + max(1, kind) - 1
                bp_id = self._session.breakpoints.add_watchpoint(
                    addr, end, access=AccessKind.WRITE
                )
            elif bp_type == 3:
                end = addr + max(1, kind) - 1
                bp_id = self._session.breakpoints.add_watchpoint(
                    addr, end, access=AccessKind.READ
                )
            elif bp_type == 4:
                end = addr + max(1, kind) - 1
                bp_id = self._session.breakpoints.add_watchpoint(
                    addr, end, access=AccessKind.READ_WRITE
                )
            else:
                return ""  # Unsupported BP type
            self._gdb_bps[key] = bp_id
            self._bp_id_meta[bp_id] = (bp_type, addr)
            return "OK"

        bp_id = self._gdb_bps.pop(key, None)
        if bp_id is not None:
            self._bp_id_meta.pop(bp_id, None)
            try:
                self._session.breakpoints.remove(bp_id)
            except Exception:
                pass
        return "OK"

    # --- Custom `monitor` (`qRcmd`) PC-98 commands ---

    def _handle_monitor_command(self, hex_cmd: str) -> str:
        try:
            cmdline = bytes.fromhex(hex_cmd).decode("utf-8", errors="replace").strip()
        except ValueError:
            return "E01"

        out = self._run_monitor_text(cmdline)
        if not out.endswith("\n"):
            out += "\n"
        return out.encode("utf-8").hex()

    def _run_monitor_text(self, cmdline: str) -> str:
        if not cmdline or cmdline == "help":
            return (
                "QuteBee-Debug PC-9801 monitor commands:\n"
                "  regs                         Show 16-bit regs, FLAGS, and physical PC\n"
                "  disasm [count]               Disassemble V30/286 instructions at CS:IP\n"
                "  screen                       Dump PC-98 UTF-8 text screen\n"
                "  stepframe [n]                Advance N video frames (default 1)\n"
                "  stepover                     Step over CALL/INT/REP instruction\n"
                "  type <text>                  Type ASCII text into PC-98 keyboard (\\r for Enter)\n"
                "  intbp <hex_int> [ah=<hex>]   Add software INT breakpoint (e.g. intbp 21 ah=3d)\n"
                "  iobp <hex_port> [r|w|rw]     Add I/O port breakpoint (e.g. iobp 7fd9 r)\n"
                "  bp list | del <id> | clear   Manage all QuteBee breakpoints\n"
                "  trace on|off|stats|exec|io|int|dma  Control & drain Rust trace buffers\n"
                "  reset [soft|hard]            Reset PC-98 machine"
            )

        parts = cmdline.split()
        verb = parts[0].lower()

        try:
            if verb == "regs":
                snap = self._session.snapshot()
                c = snap.cpu
                return (
                    f"CS:IP={int(c.cs):04X}:{int(c.ip):04X} (phys=0x{int(c.phys_pc):06X}) "
                    f"frame={int(snap.frame_number)} cycles={int(c.cycles)}\n"
                    f"AX={int(c.ax):04X} BX={int(c.bx):04X} CX={int(c.cx):04X} DX={int(c.dx):04X}\n"
                    f"SP={int(c.sp):04X} BP={int(c.bp):04X} SI={int(c.si):04X} DI={int(c.di):04X}\n"
                    f"DS={int(c.ds):04X} ES={int(c.es):04X} SS={int(c.ss):04X} "
                    f"FLAGS={int(c.flags):04X} [{' '.join(format_cpu_flags(int(c.flags))) or '-'}]"
                )

            if verb == "disasm":
                count = max(1, min(64, int(parts[1]))) if len(parts) >= 2 else 10
                lines = self._session.disassemble(count=count)
                return "\n".join(str(line) for line in lines)

            if verb == "screen":
                return self._session.read_text_screen_utf8(include_when_display_off=True)

            if verb == "stepframe":
                n = max(1, min(600, int(parts[1]))) if len(parts) >= 2 else 1
                meta = self._session.step_frames(n, render=self._render_on_run)
                r = self._session.regs.as_dict()
                return (
                    f"Stepped {n} frame(s) -> frame={meta.frame_number}, "
                    f"CS:IP={r['cs']:04X}:{r['ip']:04X}, stop={meta.stop_reason.name}"
                )

            if verb == "stepover":
                res = self._session.step_over()
                r = self._session.regs.as_dict()
                return (
                    f"StepOver -> CS:IP={r['cs']:04X}:{r['ip']:04X} "
                    f"(stop={res.stop_reason.name}, insns={res.executed_instructions})"
                )

            if verb == "type":
                raw_text = cmdline[len(parts[0]) :].lstrip()
                text = raw_text.replace("\\r", "\r").replace("\\n", "\r")
                self._session.type_text(text, render=self._render_on_run)
                return f"Typed {text!r}"

            if verb == "intbp":
                if len(parts) < 2:
                    return "Usage: monitor intbp <vec> [ah=<hex>] [ax=<hex>]"
                int_num = parse_int(parts[1], default_base=16, field="vec") & 0xFF
                ah: int | None = None
                ax: int | None = None
                for opt in parts[2:]:
                    low = opt.lower()
                    if low.startswith("ah="):
                        ah = parse_int(low[3:], default_base=16, field="ah") & 0xFF
                    elif low.startswith("ax="):
                        ax = parse_int(low[3:], default_base=16, field="ax") & 0xFFFF
                bp_id = self._session.breakpoints.add_soft_int(int_num, ah=ah, ax=ax)
                return f"Added INT {int_num:02X}h BP #{bp_id} (ah={ah}, ax={ax})"

            if verb == "iobp":
                if len(parts) < 2:
                    return "Usage: monitor iobp <port> [r|w|rw]"
                port = parse_int(parts[1], default_base=16, field="port") & 0xFFFF
                mode = parts[2].lower() if len(parts) >= 3 else "rw"
                access = parse_access_kind(mode)
                bp_id = self._session.breakpoints.add_io(
                    port, access=access, target=IoTargetFilter.ANY
                )
                return f"Added I/O port 0x{port:04X} ({mode}) BP #{bp_id}"

            if verb == "bp":
                sub = parts[1].lower() if len(parts) >= 2 else "list"
                if sub == "list":
                    bps = self._session.breakpoints.list()
                    if not bps:
                        return "No breakpoints set."
                    rows = []
                    for bp in bps:
                        detail = (
                            f"0x{bp.addr_start:06X}..0x{bp.addr_end:06X}"
                            if bp.kind in (BreakpointKind.EXEC_PHYS, BreakpointKind.MEMORY)
                            else f"{bp.seg_or_port_start:04X}:{bp.off_or_port_end:04X}"
                            if bp.kind in (BreakpointKind.EXEC_CS_IP, BreakpointKind.IO)
                            else f"vec=0x{bp.int_or_irq:02X}"
                        )
                        rows.append(
                            f"#{bp.id} {bp.kind.name} en={bp.enabled} hits={bp.hit_count} {detail}"
                        )
                    return "\n".join(rows)
                if sub == "del" and len(parts) >= 3:
                    bp_id = int(parts[2])
                    self._session.breakpoints.remove(bp_id)
                    for key in [k for k, v in self._gdb_bps.items() if v == bp_id]:
                        del self._gdb_bps[key]
                    self._bp_id_meta.pop(bp_id, None)
                    return f"Removed BP #{bp_id}"
                if sub == "clear":
                    self._session.breakpoints.clear()
                    self._gdb_bps.clear()
                    self._bp_id_meta.clear()
                    return "Cleared all breakpoints."
                return "Usage: monitor bp list | del <id> | clear"

            if verb == "trace":
                sub = parts[1].lower() if len(parts) >= 2 else "stats"
                if sub == "on":
                    self._session.trace.configure(TraceFlags.ALL, 65_536)
                    return "Trace enabled (ALL, capacity=65536)."
                if sub == "off":
                    self._session.trace.disable()
                    return "Trace disabled."
                if sub == "stats":
                    st = self._session.trace.stats()
                    return (
                        f"flags={st.flags.name} cap={st.capacity} "
                        f"exec={st.exec_len} io={st.io_len} int={st.int_len} dma={st.dma_len}"
                    )
                if sub == "exec":
                    entries = self._session.trace.drain_exec(32)
                    return "\n".join(
                        f"{e.cs:04X}:{e.ip:04X} (0x{e.phys_pc:06X}) op={e.opcode:02X} cyc={e.total_cycles}"
                        for e in entries
                    ) or "(empty)"
                if sub == "io":
                    entries = self._session.trace.drain_io(32)
                    return "\n".join(
                        f"{'OUT' if e.is_write else 'IN '} port=0x{e.port:04X} val=0x{e.value:04X} w={e.width}"
                        for e in entries
                    ) or "(empty)"
                if sub == "int":
                    entries = self._session.trace.drain_int(32)
                    return "\n".join(
                        f"{e.kind.name} 0x{e.int_num:02X} @ {e.cs:04X}:{e.ip:04X} AX={e.ax:04X}"
                        for e in entries
                    ) or "(empty)"
                if sub == "dma":
                    entries = self._session.trace.drain_dma(32)
                    return "\n".join(
                        f"ch={e.ch} {e.dir.name} addr=0x{e.phys_addr24:06X} val=0x{e.byte_val:02X} tc={e.is_tc}"
                        for e in entries
                    ) or "(empty)"
                return "Usage: monitor trace on|off|stats|exec|io|int|dma"

            if verb == "reset":
                kind = ResetKind.SOFT if (len(parts) >= 2 and parts[1].lower() == "soft") else ResetKind.HARD
                self._session.reset(kind)
                return f"Machine reset ({kind.name})."

            return f"Unknown monitor command: {cmdline!r} (try 'monitor help')"
        except (ValueError, QuteBeeError) as exc:
            return f"Error: {exc}"

    # --- Main RSP packet dispatcher ---

    def _dispatch_packet(self, conn: socket.socket, pkt: bytes) -> tuple[bytes | str | None, bool]:
        if pkt.startswith(b"X"):
            return self._handle_binary_write(pkt), False

        try:
            text = pkt.decode("ascii")
        except UnicodeDecodeError:
            return "E01", False

        if not text:
            return "", False

        if text == "?":
            return "T05thread:1;", False

        if text == "g":
            return self._read_all_regs_hex(), False

        if text.startswith("G"):
            return self._write_all_regs_hex(text[1:]), False

        if text.startswith("p"):
            try:
                return self._read_one_reg_hex(int(text[1:], 16)), False
            except ValueError:
                return "E01", False

        if text.startswith("P"):
            if "=" not in text:
                return "E01", False
            idx_s, val_s = text[1:].split("=", 1)
            try:
                return self._write_one_reg_hex(int(idx_s, 16), val_s), False
            except ValueError:
                return "E01", False

        if text.startswith("m"):
            parts = text[1:].split(",", 1)
            if len(parts) != 2:
                return "E01", False
            try:
                addr = int(parts[0], 16)
                length = int(parts[1], 16)
                data = self._session.mem.read_phys(addr, min(length, _MAX_PACKET_SIZE // 2))
                return data.hex(), False
            except (ValueError, QuteBeeError):
                return "E01", False

        if text.startswith("M"):
            if ":" not in text:
                return "E01", False
            head, hex_bytes = text[1:].split(":", 1)
            parts = head.split(",", 1)
            if len(parts) != 2:
                return "E01", False
            try:
                addr = int(parts[0], 16)
                length = int(parts[1], 16)
                raw = bytes.fromhex(hex_bytes)[:length]
                self._session.mem.write_phys(addr, raw)
                return "OK", False
            except (ValueError, QuteBeeError):
                return "E01", False

        if text.startswith("s"):
            return self._do_step(), False

        if text.startswith("c"):
            return self._do_continue(conn), False

        if text == "vCont?":
            return "vCont;c;C;s;S", False

        if text.startswith("vCont;"):
            action = text[6:].split(":", 1)[0].split(";", 1)[0]
            if action in ("s", "S"):
                return self._do_step(), False
            if action in ("c", "C"):
                return self._do_continue(conn), False
            return "", False

        if text.startswith("Z"):
            return self._handle_bp_toggle(True, text[1:]), False

        if text.startswith("z"):
            return self._handle_bp_toggle(False, text[1:]), False

        if text.startswith("H"):
            return "OK", False

        if text == "T1":
            return "OK", False

        if text == "qC":
            return "QC1", False

        if text == "qAttached":
            return "1", False

        if text == "qfThreadInfo":
            return "m1", False

        if text == "qsThreadInfo":
            return "l", False

        if text == "QStartNoAckMode":
            self._no_ack_mode = True
            return "OK", False

        if text.startswith("qSupported"):
            return (
                f"PacketSize={_MAX_PACKET_SIZE:x};"
                "QStartNoAckMode+;"
                "qXfer:features:read+;"
                "vContSupported+;"
                "swbreak+;hwbreak+"
            ), False

        if text.startswith("qXfer:features:read:target.xml:"):
            try:
                spec = text.split(":", 4)[4]
                off_s, len_s = spec.split(",", 1)
                off = int(off_s, 16)
                length = int(len_s, 16)
                if off < 0 or length < 0:
                    return "E01", False
            except (IndexError, ValueError):
                return "E01", False
            chunk = _TARGET_XML[off : off + length]
            prefix = b"l" if (off + len(chunk) >= len(_TARGET_XML)) else b"m"
            return prefix + chunk, False

        if text.startswith("qRcmd,"):
            return self._handle_monitor_command(text[6:]), False

        if text == "D":
            return "OK", True

        if text == "k":
            return None, True

        # Unknown / optional query -> empty response per GDB RSP spec
        return "", False

    def _handle_binary_write(self, pkt: bytes) -> str:
        colon = pkt.find(b":")
        if colon == -1:
            return "E01"
        try:
            head = pkt[1:colon].decode("ascii")
            addr_s, len_s = head.split(",", 1)
            addr = int(addr_s, 16)
            length = int(len_s, 16)
            raw = _unescape_rsp_binary(pkt[colon + 1 :])[:length]
            self._session.mem.write_phys(addr, raw)
            return "OK"
        except (UnicodeDecodeError, ValueError, QuteBeeError):
            return "E01"


def serve_gdb_rsp(
    session: BaseSession,
    *,
    host: str = "127.0.0.1",
    port: int = 1234,
    render_on_run: bool = False,
    serve_once: bool = False,
    verbose: bool = True,
) -> None:
    """Convenience helper to expose an existing `HeadlessSession` or `GuiSession` over GDB RSP."""
    server = GdbRspServer(
        session,
        host=host,
        port=port,
        render_on_run=render_on_run,
        verbose=verbose,
    )
    if serve_once:
        try:
            server.serve_once()
        finally:
            server.close()
    else:
        server.serve_forever()


def _parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Expose QuteBee-Debug PC-9801 session over GDB Remote Serial Protocol (i8086)."
    )
    parser.add_argument(
        "config",
        nargs="?",
        type=Path,
        default=None,
        help="Path to config.toml (required unless --attach is used)",
    )
    parser.add_argument("--host", default="127.0.0.1", help="Bind host (default: 127.0.0.1)")
    parser.add_argument("--port", type=int, default=1234, help="TCP port (default: 1234)")
    parser.add_argument("--gui", action="store_true", help="Launch QuteBee GUI instead of headless")
    parser.add_argument(
        "--attach",
        default=None,
        help="Attach to an already-running GUI IPC endpoint (e.g. tcp://127.0.0.1:54321)",
    )
    parser.add_argument("--token", default="", help="IPC auth token for --attach")
    parser.add_argument(
        "--fast-forward",
        type=int,
        default=0,
        help="Frames to advance before accepting GDB connections (default: 0)",
    )
    parser.add_argument(
        "--disk-readonly",
        action=argparse.BooleanOptionalAction,
        default=True,
        help="Protect host disk images with in-memory CoW (default: True)",
    )
    parser.add_argument(
        "--skip-sf2",
        action=argparse.BooleanOptionalAction,
        default=True,
        help="Skip SoundFont (.sf2) loading for faster startup (default: True)",
    )
    parser.add_argument(
        "--disable-audio-synth",
        action=argparse.BooleanOptionalAction,
        default=True,
        help="Disable Sound86/MPU synthesis for faster debugging (default: True)",
    )
    parser.add_argument("--once", action="store_true", help="Exit after first client disconnects")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    from .session import QuteBee

    args = _parse_args(argv)
    if args.attach:
        ctx = QuteBee.attach_gui(args.attach, token=args.token)
        render_on_run = True
    else:
        if args.config is None:
            print("ERROR: config.toml path is required unless --attach is specified.", file=sys.stderr)
            return 2
        if args.gui:
            ctx = QuteBee.launch_gui(
                args.config,
                paused=True,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=args.disk_readonly,
                skip_sf2=args.skip_sf2,
                disable_audio_synth=args.disable_audio_synth,
            )
            render_on_run = True
        else:
            ctx = QuteBee.headless(
                args.config,
                deterministic_rtc=(1995, 1, 1, 0, 0, 0),
                disk_readonly=args.disk_readonly,
                skip_sf2=args.skip_sf2,
                disable_audio_synth=args.disable_audio_synth,
            )
            render_on_run = False

    with ctx as emu:
        if args.fast_forward > 0:
            emu.step_frames(args.fast_forward, render=render_on_run)
        serve_gdb_rsp(
            emu,
            host=args.host,
            port=args.port,
            render_on_run=render_on_run,
            serve_once=args.once,
            verbose=True,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())