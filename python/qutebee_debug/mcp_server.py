# SPDX-License-Identifier: GPL-2.0-or-later
"""Model Context Protocol (MCP) stdio server for QuteBee-Debug (zero external dependencies).

Exposes PC-9801 emulation, GUI handoff, screen/text observation, 16-bit V30/286 debugging,
breakpoints/watchpoints, execution tracing, memory search, and bus-mouse discovery as MCP tools
over JSON-RPC 2.0 stdio (`2025-03-26` / `2024-11-05`).

Run directly:
    PYTHONPATH=python python3 -m qutebee_debug.mcp_server
"""
from __future__ import annotations

import atexit
import base64
import json
import sys
import traceback
import weakref
from dataclasses import dataclass
from pathlib import Path
from typing import Any, BinaryIO

from .errors import QuteBeeError, QuteBeeInvalidStateError
from .input import Key, parse_mouse_button
from .media import encode_png_rgba
from .mouse_helper import (
    click_mouse,
    find_mouse_xy_addresses,
    make_candidate_reader,
    move_mouse_relative,
    move_mouse_to,
)
from .session import BaseSession, GuiSession, QuteBee
from .types import (
    AccessKind,
    BreakpointKind,
    IoTargetFilter,
    ResetKind,
    TraceFlags,
)
from ._utils import format_cpu_flags, phys_to_seg_off, parse_access_kind, parse_int

MCP_SERVER_NAME = "qutebee-debug-mcp"
MCP_SERVER_VERSION = "0.1.0"
SUPPORTED_PROTOCOL_VERSIONS = ("2025-03-26", "2024-11-05")

_MAX_STEP_FRAMES = 3600
_MAX_MEM_READ_BYTES = 4096
_MAX_DISASM_COUNT = 128
_MAX_SEARCH_HITS = 256
_MAX_TRACE_DRAIN = 1024


def _parse_key(value: Any) -> Key | int:
    if isinstance(value, int) and not isinstance(value, bool):
        return value
    if isinstance(value, str):
        name = value.strip().upper()
        if name in Key.__members__:
            return Key[name]
        return parse_int(value, field="key")
    raise ValueError(f"Unsupported key specifier: {value!r}")


def _text_result(payload: Any) -> dict[str, Any]:
    text = payload if isinstance(payload, str) else json.dumps(payload, ensure_ascii=False, indent=2)
    return {"content": [{"type": "text", "text": text}], "isError": False}


def _error_result(message: str) -> dict[str, Any]:
    return {"content": [{"type": "text", "text": message}], "isError": True}


@dataclass
class _ManagedSession:
    session_id: str
    mode: str
    session: BaseSession
    config_path: str | None = None
    endpoint: str | None = None


class SessionManager:
    """Owns active QuteBee-Debug sessions across stateless MCP tool calls."""

    def __init__(self) -> None:
        self._sessions: dict[str, _ManagedSession] = {}
        self._next_id = 1
        self_ref = weakref.ref(self)

        def _cleanup() -> None:
            mgr = self_ref()
            if mgr is not None:
                mgr.close_all()

        self._atexit_cb = _cleanup
        atexit.register(_cleanup)

    def create(
        self,
        *,
        mode: str = "headless",
        config_path: str | None = None,
        endpoint: str | None = None,
        token: str = "",
        paused: bool = True,
        disk_readonly: bool = True,
        deterministic_rtc: list[int] | None = None,
        skip_sf2: bool = True,
        disable_audio_synth: bool = True,
        archive_capacity: int = 0,
    ) -> _ManagedSession:
        mode_l = mode.strip().lower()
        rtc_tuple = None
        if deterministic_rtc is not None:
            if len(deterministic_rtc) != 6:
                raise ValueError("deterministic_rtc must be [Y, M, D, h, m, s]")
            rtc_tuple = tuple(int(v) for v in deterministic_rtc)

        if mode_l == "attach_gui":
            if not endpoint:
                raise ValueError("endpoint is required for mode='attach_gui'")
            emu: BaseSession = QuteBee.attach_gui(endpoint, token=token)
            resolved_ep = endpoint
        elif mode_l == "gui":
            if not config_path:
                raise ValueError("config_path is required for mode='gui'")
            emu = QuteBee.launch_gui(
                config_path,
                paused=paused,
                deterministic_rtc=rtc_tuple,  # type: ignore[arg-type]
                disk_readonly=disk_readonly,
                skip_sf2=skip_sf2,
                disable_audio_synth=disable_audio_synth,
                archive_capacity=int(archive_capacity),
            )
            resolved_ep = emu.endpoint
        elif mode_l == "headless":
            if not config_path:
                raise ValueError("config_path is required for mode='headless'")
            emu = QuteBee.headless(
                config_path,
                deterministic_rtc=rtc_tuple,  # type: ignore[arg-type]
                disk_readonly=disk_readonly,
                skip_sf2=skip_sf2,
                disable_audio_synth=disable_audio_synth,
                archive_capacity=int(archive_capacity),
            )
            resolved_ep = None
        else:
            raise ValueError(f"Unsupported mode: {mode!r} (expected headless, gui, or attach_gui)")

        sid = f"qb-{self._next_id}"
        self._next_id += 1
        managed = _ManagedSession(
            session_id=sid,
            mode=mode_l,
            session=emu,
            config_path=config_path,
            endpoint=resolved_ep,
        )
        self._sessions[sid] = managed
        return managed

    def get(self, session_id: str) -> _ManagedSession:
        item = self._sessions.get(session_id)
        if item is None:
            raise KeyError(
                f"Unknown session_id: {session_id!r}. Active sessions: {list(self._sessions.keys())}"
            )
        return item

    def list_all(self) -> list[dict[str, Any]]:
        out: list[dict[str, Any]] = []
        for sid, item in self._sessions.items():
            info: dict[str, Any] = {
                "session_id": sid,
                "mode": item.mode,
                "config_path": item.config_path,
                "endpoint": item.endpoint,
                "closed": item.session.is_closed,
            }
            if not item.session.is_closed:
                try:
                    snap = item.session.snapshot()
                    info["frame_number"] = int(snap.frame_number)
                    info["cs_ip"] = f"{int(snap.cpu.cs):04X}:{int(snap.cpu.ip):04X}"
                except Exception:
                    pass
            out.append(info)
        return out

    def close(self, session_id: str, *, shutdown_gui: bool | None = None) -> None:
        item = self._sessions.pop(session_id, None)
        if item is None:
            raise KeyError(f"Unknown session_id: {session_id!r}")
        if isinstance(item.session, GuiSession):
            item.session.close(shutdown_gui=shutdown_gui)
        else:
            item.session.close()

    def close_all(self) -> None:
        for sid in list(self._sessions.keys()):
            try:
                self.close(sid)
            except Exception:
                pass


# --- MCP Tool JSON Schemas ---

TOOL_DEFINITIONS: list[dict[str, Any]] = [
    {
        "name": "qutebee_start_session",
        "description": (
            "Start a QuteBee-Debug PC-9801 session in headless (FFI), GUI (IPC), or attach_gui mode. "
            "Defaults to non-destructive disk_readonly=true."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "mode": {"type": "string", "enum": ["headless", "gui", "attach_gui"], "default": "headless"},
                "config_path": {"type": "string", "description": "Path to config.toml (for headless/gui)"},
                "endpoint": {"type": "string", "description": "GUI IPC endpoint (for attach_gui)"},
                "token": {"type": "string", "default": ""},
                "paused": {"type": "boolean", "default": True},
                "disk_readonly": {"type": "boolean", "default": True},
                "deterministic_rtc": {
                    "type": "array",
                    "items": {"type": "integer"},
                    "minItems": 6,
                    "maxItems": 6,
                    "description": "Optional [Y, M, D, h, m, s] deterministic RTC",
                },
                "skip_sf2": {"type": "boolean", "default": True},
                "disable_audio_synth": {"type": "boolean", "default": True},
                "archive_capacity": {"type": "integer", "default": 0},
            },
        },
    },
    {
        "name": "qutebee_list_sessions",
        "description": "List all active QuteBee-Debug sessions managed by this MCP server.",
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "qutebee_close_session",
        "description": "Close an active session and release its emulator resources.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "shutdown_gui": {"type": "boolean"},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_reset",
        "description": "Reset the PC-9801 machine (hard or soft).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "kind": {"type": "string", "enum": ["hard", "soft"], "default": "hard"},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_step_frames",
        "description": "Advance emulation by N frames (1..3600). Use render=false for fast-forward.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "count": {"type": "integer", "default": 1},
                "render": {"type": "boolean", "default": False},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_step_instruction",
        "description": "Execute a single 16-bit CPU instruction and return updated registers & disassembly.",
        "inputSchema": {
            "type": "object",
            "properties": {"session_id": {"type": "string"}},
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_step_over",
        "description": "Step over a CALL / INT / REP instruction and return updated registers & disassembly.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "max_cycles": {"type": "integer", "default": 10000000},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_run_until_break",
        "description": "Run at native speed in Rust until any breakpoint/watchpoint hits or max_frames elapse.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "max_frames": {"type": "integer", "default": 300},
                "render": {"type": "boolean", "default": False},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_gui_control",
        "description": "Control GUI session mode: pause, resume (live 56.4Hz FreeRun), status, or wait_for_pause.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "action": {"type": "string", "enum": ["pause", "resume", "status", "wait_for_pause"]},
                "timeout": {"type": "number", "default": 30.0},
            },
            "required": ["session_id", "action"],
        },
    },
    {
        "name": "qutebee_type_text",
        "description": "Type an ASCII string into the PC-9801 keyboard (use '\\r' for Enter).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "text": {"type": "string"},
                "hold_frames": {"type": "integer", "default": 2},
                "interval_frames": {"type": "integer", "default": 2},
                "render": {"type": "boolean", "default": False},
            },
            "required": ["session_id", "text"],
        },
    },
    {
        "name": "qutebee_press_key",
        "description": "Press and release a PC-9801 key (e.g. 'RETURN', 'ESC', 'SPACE', 'F1', or 7-bit scan code).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "key": {"type": ["string", "integer"]},
                "modifiers": {"type": "array", "items": {"type": ["string", "integer"]}, "default": []},
                "hold_frames": {"type": "integer", "default": 2},
                "release_frames": {"type": "integer", "default": 2},
                "render": {"type": "boolean", "default": False},
            },
            "required": ["session_id", "key"],
        },
    },
    {
        "name": "qutebee_wait_for_text",
        "description": "Fast-forward until substring or regex appears on the PC-9801 UTF-8 text screen.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "pattern": {"type": "string"},
                "regex": {"type": "boolean", "default": False},
                "timeout_frames": {"type": "integer", "default": 600},
                "poll_interval": {"type": "integer", "default": 1},
                "render": {"type": "boolean", "default": False},
            },
            "required": ["session_id", "pattern"],
        },
    },
    {
        "name": "qutebee_read_text_screen",
        "description": "Read the current 80x25 PC-9801 TVRAM text screen decoded as UTF-8.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "include_when_display_off": {"type": "boolean", "default": False},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_capture_screenshot",
        "description": "Capture the current 640x400 PC-9801 framebuffer as an inline PNG image (and optional file).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "step_one_frame": {"type": "boolean", "default": False},
                "save_path": {"type": "string"},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_floppy",
        "description": "Insert, eject, or toggle write-protection on FDD1 (drive=0) or FDD2 (drive=1).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "action": {"type": "string", "enum": ["insert", "eject", "set_write_protect"]},
                "drive": {"type": "integer", "enum": [0, 1], "default": 0},
                "image_path": {"type": "string"},
                "write_protected": {"type": "boolean", "default": True},
            },
            "required": ["session_id", "action"],
        },
    },
    {
        "name": "qutebee_get_regs",
        "description": "Read all 16-bit CPU registers, decoded FLAGS, physical PC, frame count, and cycle count.",
        "inputSchema": {
            "type": "object",
            "properties": {"session_id": {"type": "string"}},
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_set_regs",
        "description": "Modify one or more 16-bit CPU registers (ax, bx, cx, dx, sp, bp, si, di, es, cs, ss, ds, ip, flags).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "regs": {"type": "object", "additionalProperties": {"type": ["integer", "string"]}},
            },
            "required": ["session_id", "regs"],
        },
    },
    {
        "name": "qutebee_read_memory",
        "description": "Read memory by physical address (phys_addr) or real-mode seg:off as hexdump, hex, cstr, or dos_str.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "phys_addr": {"type": ["integer", "string"]},
                "seg": {"type": ["integer", "string"]},
                "off": {"type": ["integer", "string"]},
                "length": {"type": "integer", "default": 64},
                "format": {"type": "string", "enum": ["hexdump", "hex", "cstr", "dos_str"], "default": "hexdump"},
                "encoding": {"type": "string", "default": "cp932"},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_write_memory",
        "description": "Write bytes (hex string) to physical address (phys_addr) or real-mode seg:off.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "phys_addr": {"type": ["integer", "string"]},
                "seg": {"type": ["integer", "string"]},
                "off": {"type": ["integer", "string"]},
                "hex_bytes": {"type": "string"},
            },
            "required": ["session_id", "hex_bytes"],
        },
    },
    {
        "name": "qutebee_search_memory",
        "description": "Search physical memory in Rust for a hex byte pattern (with optional mask) or CP932/Shift-JIS string.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "hex_pattern": {"type": "string"},
                "text": {"type": "string"},
                "hex_mask": {"type": "string"},
                "start_phys": {"type": ["integer", "string"], "default": 0},
                "end_phys": {"type": ["integer", "string"], "default": 1048576},
                "max_hits": {"type": "integer", "default": 32},
                "encoding": {"type": "string", "default": "cp932"},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_disassemble",
        "description": "Disassemble 16-bit x86/286 + NEC V30 instructions at CS:IP or a given seg:off.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "seg": {"type": ["integer", "string"]},
                "off": {"type": ["integer", "string"]},
                "count": {"type": "integer", "default": 16},
            },
            "required": ["session_id"],
        },
    },
    {
        "name": "qutebee_breakpoints",
        "description": "Manage Rust-side breakpoints and watchpoints (exec, phys, memory, io, soft_int, irq).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "action": {
                    "type": "string",
                    "enum": [
                        "list",
                        "clear",
                        "remove",
                        "set_enabled",
                        "add_exec",
                        "add_exec_phys",
                        "add_watchpoint",
                        "add_io",
                        "add_soft_int",
                        "add_irq",
                    ],
                },
                "bp_id": {"type": "integer"},
                "enabled": {"type": "boolean", "default": True},
                "temporary": {"type": "boolean", "default": False},
                "ignore_count": {"type": "integer", "default": 0},
                "cs": {"type": ["integer", "string"]},
                "ip": {"type": ["integer", "string"]},
                "phys_pc": {"type": ["integer", "string"]},
                "start_phys": {"type": ["integer", "string"]},
                "end_phys": {"type": ["integer", "string"]},
                "port_start": {"type": ["integer", "string"]},
                "port_end": {"type": ["integer", "string"]},
                "access": {"type": "string", "enum": ["read", "write", "read_write"]},
                "int_num": {"type": ["integer", "string"]},
                "ah": {"type": ["integer", "string"]},
                "ax": {"type": ["integer", "string"]},
                "irq": {"type": ["integer", "string"]},
            },
            "required": ["session_id", "action"],
        },
    },
    {
        "name": "qutebee_trace",
        "description": "Configure, inspect, clear, or drain Rust-side EXEC/IO/INT/DMA execution trace ring buffers.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "action": {
                    "type": "string",
                    "enum": ["configure", "stats", "clear", "drain_exec", "drain_io", "drain_int", "drain_dma"],
                },
                "flags": {
                    "type": "array",
                    "items": {"type": "string", "enum": ["exec", "io", "int", "dma", "all"]},
                },
                "capacity": {"type": "integer", "default": 65536},
                "max_entries": {"type": "integer", "default": 128},
            },
            "required": ["session_id", "action"],
        },
    },
    {
        "name": "qutebee_mouse",
        "description": "Control PC-9801 bus mouse: move_relative, click, find_xy_addresses (differential RAM scan), or move_to.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": {"type": "string"},
                "action": {"type": "string", "enum": ["move_relative", "click", "find_xy_addresses", "move_to"]},
                "dx": {"type": "integer", "default": 0},
                "dy": {"type": "integer", "default": 0},
                "button": {"type": "string", "enum": ["left", "right"], "default": "left"},
                "clicks": {"type": "integer", "default": 1},
                "target_x": {"type": "number"},
                "target_y": {"type": "number"},
                "x_addr": {"type": ["integer", "string"]},
                "y_addr": {"type": ["integer", "string"]},
                "width": {"type": "integer", "default": 2},
                "render": {"type": "boolean", "default": False},
            },
            "required": ["session_id", "action"],
        },
    },
]


class QuteBeeMcpServer:
    """JSON-RPC 2.0 MCP stdio server wrapping `SessionManager`."""

    def __init__(self, manager: SessionManager | None = None) -> None:
        self.manager = manager if manager is not None else SessionManager()

    def handle_message(self, msg: dict[str, Any]) -> dict[str, Any] | None:
        """Processes one decoded JSON-RPC 2.0 request/notification and returns a response or None."""
        method = msg.get("method")
        req_id = msg.get("id")
        raw_params = msg.get("params")
        if req_id is None:
            return None
        if raw_params is None:
            params: dict[str, Any] = {}
        elif isinstance(raw_params, dict):
            params = raw_params
        else:
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32602, "message": "Invalid params: object expected"},
            }

        try:
            if method == "initialize":
                requested = str(params.get("protocolVersion", SUPPORTED_PROTOCOL_VERSIONS[0]))
                proto = (
                    requested
                    if requested in SUPPORTED_PROTOCOL_VERSIONS
                    else SUPPORTED_PROTOCOL_VERSIONS[0]
                )
                return {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": proto,
                        "capabilities": {"tools": {"listChanged": False}},
                        "serverInfo": {"name": MCP_SERVER_NAME, "version": MCP_SERVER_VERSION},
                    },
                }

            if method == "ping":
                return {"jsonrpc": "2.0", "id": req_id, "result": {}}

            if method == "tools/list":
                return {"jsonrpc": "2.0", "id": req_id, "result": {"tools": TOOL_DEFINITIONS}}

            if method == "tools/call":
                name = str(params.get("name", ""))
                arguments = params.get("arguments") or {}
                if not isinstance(arguments, dict):
                    return {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": _error_result("Tool arguments must be a JSON object."),
                    }
                result = self._call_tool(name, arguments)
                return {"jsonrpc": "2.0", "id": req_id, "result": result}

            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32601, "message": f"Method not found: {method!r}"},
            }
        except Exception as exc:
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32603, "message": f"Internal error: {exc}"},
            }

    def _call_tool(self, name: str, args: dict[str, Any]) -> dict[str, Any]:
        try:
            handler = getattr(self, f"_tool_{name}", None)
            if handler is None:
                return _error_result(f"Unknown tool: {name!r}")
            return handler(args)
        except (KeyError, ValueError, FileNotFoundError, QuteBeeError) as exc:
            return _error_result(f"{type(exc).__name__}: {exc}")
        except Exception as exc:
            tb = traceback.format_exc(limit=4)
            return _error_result(f"Unexpected error ({type(exc).__name__}): {exc}\n{tb}")

    # --- Tool implementations ---

    def _tool_qutebee_start_session(self, args: dict[str, Any]) -> dict[str, Any]:
        managed = self.manager.create(
            mode=str(args.get("mode", "headless")),
            config_path=args.get("config_path"),
            endpoint=args.get("endpoint"),
            token=str(args.get("token", "")),
            paused=bool(args.get("paused", True)),
            disk_readonly=bool(args.get("disk_readonly", True)),
            deterministic_rtc=args.get("deterministic_rtc"),
            skip_sf2=bool(args.get("skip_sf2", True)),
            disable_audio_synth=bool(args.get("disable_audio_synth", True)),
            archive_capacity=int(args.get("archive_capacity", 0)),
        )
        r = managed.session.regs.as_dict()
        return _text_result(
            {
                "session_id": managed.session_id,
                "mode": managed.mode,
                "endpoint": managed.endpoint,
                "cs_ip": f"{r['cs']:04X}:{r['ip']:04X}",
                "phys_pc": f"0x{r['phys_pc']:06X}",
            }
        )

    def _tool_qutebee_list_sessions(self, args: dict[str, Any]) -> dict[str, Any]:
        del args
        return _text_result({"sessions": self.manager.list_all()})

    def _tool_qutebee_close_session(self, args: dict[str, Any]) -> dict[str, Any]:
        sid = str(args["session_id"])
        shutdown_gui = args.get("shutdown_gui")
        self.manager.close(sid, shutdown_gui=shutdown_gui)
        return _text_result({"closed": sid})

    def _tool_qutebee_reset(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        kind = ResetKind.SOFT if str(args.get("kind", "hard")).lower() == "soft" else ResetKind.HARD
        emu.reset(kind)
        r = emu.regs.as_dict()
        return _text_result({"reset": kind.name, "cs_ip": f"{r['cs']:04X}:{r['ip']:04X}"})

    def _tool_qutebee_step_frames(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        count = max(1, min(_MAX_STEP_FRAMES, int(args.get("count", 1))))
        render = bool(args.get("render", False))
        meta = emu.step_frames(count, render=render)
        r = emu.regs.as_dict()
        return _text_result(
            {
                "frame_number": meta.frame_number,
                "total_cycles": meta.total_cycles,
                "stop_reason": meta.stop_reason.name,
                "break_id": meta.break_id,
                "cs_ip": f"{r['cs']:04X}:{r['ip']:04X}",
            }
        )

    def _tool_qutebee_step_instruction(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        res = emu.step_instruction()
        return _text_result(self._stop_summary(emu, res))

    def _tool_qutebee_step_over(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        max_cycles = max(1, int(args.get("max_cycles", 10_000_000)))
        res = emu.step_over(max_cycles=max_cycles)
        return _text_result(self._stop_summary(emu, res))

    def _tool_qutebee_run_until_break(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        max_frames = max(1, min(_MAX_STEP_FRAMES, int(args.get("max_frames", 300))))
        render = bool(args.get("render", False))
        res = emu.run_until_break(max_frames=max_frames, render=render)
        return _text_result(self._stop_summary(emu, res))

    def _stop_summary(self, emu: BaseSession, res: Any) -> dict[str, Any]:
        r = emu.regs.as_dict()
        disasm = [str(line) for line in emu.disassemble(count=4)]
        return {
            "stop_reason": res.stop_reason.name,
            "break_id": res.break_id,
            "executed_instructions": res.executed_instructions,
            "executed_cycles": res.executed_cycles,
            "total_cycles": res.total_cycles,
            "regs": {k: f"0x{v:04X}" if k != "phys_pc" else f"0x{v:06X}" for k, v in r.items()},
            "flags": format_cpu_flags(r["flags"]),
            "disasm": disasm,
        }

    def _tool_qutebee_gui_control(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        if not isinstance(emu, GuiSession):
            return _error_result("qutebee_gui_control is only supported for GUI sessions.")
        action = str(args["action"]).lower()
        if action == "pause":
            st = emu.pause()
        elif action == "resume":
            st = emu.resume()
        elif action == "status":
            st = emu.control_state()
        elif action == "wait_for_pause":
            st = emu.wait_for_pause(timeout=float(args.get("timeout", 30.0)))
        else:
            raise ValueError(f"Unsupported gui action: {action!r}")
        return _text_result(
            {
                "mode": st.mode.name,
                "client_connected": st.client_connected,
                "cs_ip": f"{st.cs:04X}:{st.ip:04X}",
                "frame_number": st.frame_number,
                "last_stop_reason": st.last_stop_reason.name,
                "last_break_id": st.last_break_id,
            }
        )

    def _tool_qutebee_type_text(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        text = str(args["text"])
        emu.type_text(
            text,
            hold_frames=int(args.get("hold_frames", 2)),
            interval_frames=int(args.get("interval_frames", 2)),
            render=bool(args.get("render", False)),
        )
        return _text_result({"typed": text})

    def _tool_qutebee_press_key(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        key = _parse_key(args["key"])
        mods = [_parse_key(m) for m in args.get("modifiers", [])]
        meta = emu.press_key(
            key,
            hold_frames=int(args.get("hold_frames", 2)),
            release_frames=int(args.get("release_frames", 2)),
            modifiers=mods,
            render=bool(args.get("render", False)),
        )
        return _text_result({"frame_number": meta.frame_number, "key": str(key)})

    def _tool_qutebee_wait_for_text(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        screen = emu.wait_for_text(
            str(args["pattern"]),
            regex=bool(args.get("regex", False)),
            timeout_frames=max(1, min(_MAX_STEP_FRAMES, int(args.get("timeout_frames", 600)))),
            poll_interval=max(1, int(args.get("poll_interval", 1))),
            render=bool(args.get("render", False)),
        )
        return _text_result({"matched": True, "screen": screen})

    def _tool_qutebee_read_text_screen(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        text = emu.read_text_screen_utf8(
            include_when_display_off=bool(args.get("include_when_display_off", False))
        )
        return _text_result(text)

    def _session_from_args(self, args: dict[str, Any]) -> BaseSession:
        return self.manager.get(str(args["session_id"])).session

    def _tool_qutebee_capture_screenshot(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self._session_from_args(args)
        if bool(args.get("step_one_frame", False)):
            emu.step_frame(render=True)
            rgba, w, h = emu.screen_rgba_bytes()
        else:
            try:
                rgba, w, h = emu.screen_rgba_bytes()
            except QuteBeeInvalidStateError:
                emu.step_frame(render=True)
                rgba, w, h = emu.screen_rgba_bytes()
            if w == 0 or h == 0:
                emu.step_frame(render=True)
                rgba, w, h = emu.screen_rgba_bytes()
        png_bytes = encode_png_rgba(w, h, rgba)
        save_path = args.get("save_path")
        saved_str = None
        if save_path:
            out = Path(str(save_path))
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(png_bytes)
            saved_str = str(out.resolve())
        summary = {"width": w, "height": h, "bytes": len(png_bytes), "saved_path": saved_str}
        return {
            "content": [
                {"type": "text", "text": json.dumps(summary, ensure_ascii=False)},
                {
                    "type": "image",
                    "data": base64.b64encode(png_bytes).decode("ascii"),
                    "mimeType": "image/png",
                },
            ],
            "isError": False,
        }

    def _tool_qutebee_floppy(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        action = str(args["action"]).lower()
        drive = int(args.get("drive", 0))
        if action == "insert":
            img = args.get("image_path")
            if not img:
                raise ValueError("image_path is required for action='insert'")
            emu.insert_floppy(drive, Path(str(img)), write_protected=bool(args.get("write_protected", True)))
            return _text_result({"drive": drive, "inserted": str(img)})
        if action == "eject":
            emu.eject_floppy(drive)
            return _text_result({"drive": drive, "ejected": True})
        if action == "set_write_protect":
            wp = bool(args.get("write_protected", True))
            emu.set_floppy_write_protected(drive, wp)
            return _text_result({"drive": drive, "write_protected": wp})
        raise ValueError(f"Unsupported floppy action: {action!r}")

    def _tool_qutebee_get_regs(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self._session_from_args(args)
        snap = emu.snapshot()
        c = snap.cpu
        r = {
            "ax": int(c.ax), "bx": int(c.bx), "cx": int(c.cx), "dx": int(c.dx),
            "sp": int(c.sp), "bp": int(c.bp), "si": int(c.si), "di": int(c.di),
            "es": int(c.es), "cs": int(c.cs), "ss": int(c.ss), "ds": int(c.ds),
            "ip": int(c.ip), "flags": int(c.flags), "phys_pc": int(c.phys_pc),
        }
        return _text_result(
            {
                "frame_number": int(snap.frame_number),
                "total_cycles": int(c.cycles),
                "protected_mode": bool(c.protected_mode),
                "cs_ip": f"{r['cs']:04X}:{r['ip']:04X}",
                "phys_pc": f"0x{r['phys_pc']:06X}",
                "regs": {k: f"0x{v:04X}" for k, v in r.items() if k != "phys_pc"},
                "flags": format_cpu_flags(r["flags"]),
            }
        )

    def _tool_qutebee_set_regs(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self._session_from_args(args)
        raw_regs = args.get("regs")
        if not isinstance(raw_regs, dict) or not raw_regs:
            raise ValueError("regs must be a non-empty object mapping register names to values")
        parsed = {str(k): parse_int(v, field=str(k)) for k, v in raw_regs.items()}
        emu.regs.update(**parsed)
        return self._tool_qutebee_get_regs({"session_id": args["session_id"]})

    def _tool_qutebee_read_memory(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        length = max(1, min(_MAX_MEM_READ_BYTES, int(args.get("length", 64))))
        fmt = str(args.get("format", "hexdump")).lower()
        encoding = str(args.get("encoding", "cp932"))

        has_phys = args.get("phys_addr") is not None
        has_seg = args.get("seg") is not None and args.get("off") is not None
        if not has_phys and not has_seg:
            raise ValueError("Specify either phys_addr or both seg and off.")

        if has_seg:
            seg = parse_int(args["seg"], field="seg") & 0xFFFF
            off = parse_int(args["off"], field="off") & 0xFFFF
            if fmt == "cstr":
                return _text_result({"address": f"{seg:04X}:{off:04X}", "text": emu.mem.read_cstr(seg, off, encoding=encoding, max_len=length)})
            if fmt == "dos_str":
                return _text_result({"address": f"{seg:04X}:{off:04X}", "text": emu.mem.read_dos_str(seg, off, encoding=encoding, max_len=length)})
            if fmt == "hexdump":
                return _text_result(emu.mem.dump_hex(seg, off, length))
            raw = emu.mem.read_bytes(seg, off, length)
            return _text_result({"address": f"{seg:04X}:{off:04X}", "hex": raw.hex()})

        phys = parse_int(args["phys_addr"], field="phys_addr")
        raw = emu.mem.read_phys(phys, length)
        if fmt == "hex":
            return _text_result({"phys_addr": f"0x{phys:06X}", "hex": raw.hex()})
        if fmt in ("cstr", "dos_str"):
            term = b"\x00" if fmt == "cstr" else b"$"
            idx = raw.find(term)
            trimmed = raw[:idx] if idx != -1 else raw
            return _text_result({"phys_addr": f"0x{phys:06X}", "text": trimmed.decode(encoding, errors="replace")})
        lines = []
        for pos in range(0, len(raw), 16):
            chunk = raw[pos : pos + 16]
            hex_p = " ".join(f"{b:02X}" for b in chunk)
            asc_p = "".join(chr(b) if 0x20 <= b <= 0x7E else "." for b in chunk)
            lines.append(f"0x{phys + pos:06X}  {hex_p:<47}  |{asc_p}|")
        return _text_result("\n".join(lines))

    def _tool_qutebee_write_memory(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        raw = bytes.fromhex(str(args["hex_bytes"]).replace(" ", ""))
        if args.get("seg") is not None and args.get("off") is not None:
            seg = parse_int(args["seg"], field="seg") & 0xFFFF
            off = parse_int(args["off"], field="off") & 0xFFFF
            emu.mem.write_bytes(seg, off, raw)
            return _text_result({"written_bytes": len(raw), "address": f"{seg:04X}:{off:04X}"})
        if args.get("phys_addr") is not None:
            phys = parse_int(args["phys_addr"], field="phys_addr")
            emu.mem.write_phys(phys, raw)
            return _text_result({"written_bytes": len(raw), "phys_addr": f"0x{phys:06X}"})
        raise ValueError("Specify either phys_addr or both seg and off.")

    def _tool_qutebee_search_memory(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        start_phys = parse_int(args.get("start_phys", 0), field="start_phys")
        end_phys = parse_int(args.get("end_phys", 0x100000), field="end_phys")
        max_hits = max(1, min(_MAX_SEARCH_HITS, int(args.get("max_hits", 32))))
        encoding = str(args.get("encoding", "cp932"))
        mask = bytes.fromhex(str(args["hex_mask"]).replace(" ", "")) if args.get("hex_mask") else None

        if args.get("hex_pattern"):
            pattern: bytes | str = bytes.fromhex(str(args["hex_pattern"]).replace(" ", ""))
        elif args.get("text") is not None:
            pattern = str(args["text"])
        else:
            raise ValueError("Specify either hex_pattern or text.")

        hits = emu.mem.search(
            pattern,
            start_phys=start_phys,
            end_phys=end_phys,
            mask=mask,
            max_hits=max_hits,
            encoding=encoding,
        )
        return _text_result(
            {
                "count": len(hits),
                "hits": [
                    {
                        "phys": f"0x{addr:06X}",
                        "seg_off": "{:04X}:{:04X}".format(*phys_to_seg_off(addr)),
                    }
                    for addr in hits
                ],
            }
        )

    def _tool_qutebee_disassemble(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        seg = parse_int(args["seg"], field="seg") if args.get("seg") is not None else None
        off = parse_int(args["off"], field="off") if args.get("off") is not None else None
        count = max(1, min(_MAX_DISASM_COUNT, int(args.get("count", 16))))
        lines = emu.disassemble(seg, off, count=count)
        return _text_result("\n".join(str(line) for line in lines))

    def _tool_qutebee_breakpoints(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        action = str(args["action"]).lower()
        enabled = bool(args.get("enabled", True))
        temporary = bool(args.get("temporary", False))
        ignore_count = int(args.get("ignore_count", 0))

        if action == "list":
            bps = emu.breakpoints.list()
            return _text_result(
                [
                    {
                        "id": bp.id,
                        "kind": bp.kind.name,
                        "enabled": bp.enabled,
                        "temporary": bp.temporary,
                        "hit_count": bp.hit_count,
                        "addr_start": f"0x{bp.addr_start:06X}",
                        "addr_end": f"0x{bp.addr_end:06X}",
                        "seg_or_port_start": f"0x{bp.seg_or_port_start:04X}",
                        "off_or_port_end": f"0x{bp.off_or_port_end:04X}",
                        "int_or_irq": f"0x{bp.int_or_irq:02X}",
                    }
                    for bp in bps
                ]
            )
        if action == "clear":
            emu.breakpoints.clear()
            return _text_result({"cleared": True})
        if action == "remove":
            bp_id = int(args["bp_id"])
            emu.breakpoints.remove(bp_id)
            return _text_result({"removed": bp_id})
        if action == "set_enabled":
            bp_id = int(args["bp_id"])
            emu.breakpoints.set_enabled(bp_id, enabled)
            return _text_result({"bp_id": bp_id, "enabled": enabled})
        if action == "add_exec":
            bp_id = emu.breakpoints.add_exec(
                parse_int(args["cs"], field="cs"),
                parse_int(args["ip"], field="ip"),
                enabled=enabled,
                temporary=temporary,
                ignore_count=ignore_count,
            )
            return _text_result({"bp_id": bp_id, "kind": BreakpointKind.EXEC_CS_IP.name})
        if action == "add_exec_phys":
            bp_id = emu.breakpoints.add_exec_phys(
                parse_int(args["phys_pc"], field="phys_pc"),
                enabled=enabled,
                temporary=temporary,
                ignore_count=ignore_count,
            )
            return _text_result({"bp_id": bp_id, "kind": BreakpointKind.EXEC_PHYS.name})
        if action == "add_watchpoint":
            start = parse_int(args["start_phys"], field="start_phys")
            end = parse_int(args["end_phys"], field="end_phys") if args.get("end_phys") is not None else start
            bp_id = emu.breakpoints.add_watchpoint(
                start,
                end,
                access=parse_access_kind(args.get("access"), default=AccessKind.WRITE),
                enabled=enabled,
                temporary=temporary,
                ignore_count=ignore_count,
            )
            return _text_result({"bp_id": bp_id, "kind": BreakpointKind.MEMORY.name})
        if action == "add_io":
            p0 = parse_int(args["port_start"], field="port_start")
            p1 = parse_int(args["port_end"], field="port_end") if args.get("port_end") is not None else p0
            bp_id = emu.breakpoints.add_io(
                p0,
                p1,
                access=parse_access_kind(args.get("access"), default=AccessKind.READ_WRITE),
                target=IoTargetFilter.ANY,
                enabled=enabled,
                temporary=temporary,
                ignore_count=ignore_count,
            )
            return _text_result({"bp_id": bp_id, "kind": BreakpointKind.IO.name})
        if action == "add_soft_int":
            int_num = parse_int(args["int_num"], field="int_num")
            ah = parse_int(args["ah"], field="ah") if args.get("ah") is not None else None
            ax = parse_int(args["ax"], field="ax") if args.get("ax") is not None else None
            bp_id = emu.breakpoints.add_soft_int(
                int_num,
                ah=ah,
                ax=ax,
                enabled=enabled,
                temporary=temporary,
                ignore_count=ignore_count,
            )
            return _text_result({"bp_id": bp_id, "kind": BreakpointKind.SOFT_INT.name})
        if action == "add_irq":
            irq = parse_int(args.get("irq", 0xFF), field="irq")
            bp_id = emu.breakpoints.add_irq(
                irq,
                enabled=enabled,
                temporary=temporary,
                ignore_count=ignore_count,
            )
            return _text_result({"bp_id": bp_id, "kind": BreakpointKind.IRQ.name})
        raise ValueError(f"Unsupported breakpoint action: {action!r}")

    def _tool_qutebee_trace(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        action = str(args["action"]).lower()
        max_entries = max(1, min(_MAX_TRACE_DRAIN, int(args.get("max_entries", 128))))

        if action == "configure":
            names = [str(f).lower() for f in (args.get("flags") or [])]
            mask = TraceFlags.NONE
            flag_map = {
                "exec": TraceFlags.EXEC,
                "io": TraceFlags.IO,
                "int": TraceFlags.INT,
                "dma": TraceFlags.DMA,
                "all": TraceFlags.ALL,
            }
            for n in names:
                if n not in flag_map:
                    raise ValueError(f"Unknown trace flag: {n!r}")
                mask |= flag_map[n]
            cap = int(args.get("capacity", 65_536))
            emu.trace.configure(mask, cap)
            return _text_result({"flags": mask.name, "capacity": cap})
        if action == "clear":
            emu.trace.clear()
            return _text_result({"cleared": True})
        if action == "stats":
            st = emu.trace.stats()
            return _text_result(
                {
                    "flags": st.flags.name,
                    "capacity": st.capacity,
                    "exec_len": st.exec_len,
                    "io_len": st.io_len,
                    "int_len": st.int_len,
                    "dma_len": st.dma_len,
                    "dropped_exec": st.dropped_exec,
                    "dropped_io": st.dropped_io,
                    "dropped_int": st.dropped_int,
                    "dropped_dma": st.dropped_dma,
                }
            )
        if action == "drain_exec":
            return _text_result(
                [
                    {
                        "cycles": e.total_cycles,
                        "cs_ip": f"{e.cs:04X}:{e.ip:04X}",
                        "phys_pc": f"0x{e.phys_pc:06X}",
                        "opcode": f"0x{e.opcode:02X}",
                    }
                    for e in emu.trace.drain_exec(max_entries)
                ]
            )
        if action == "drain_io":
            return _text_result(
                [
                    {
                        "cycles": e.total_cycles,
                        "dir": "OUT" if e.is_write else "IN",
                        "port": f"0x{e.port:04X}",
                        "value": f"0x{e.value:04X}",
                        "width": e.width,
                    }
                    for e in emu.trace.drain_io(max_entries)
                ]
            )
        if action == "drain_int":
            return _text_result(
                [
                    {
                        "cycles": e.total_cycles,
                        "kind": e.kind.name,
                        "int_num": f"0x{e.int_num:02X}",
                        "cs_ip": f"{e.cs:04X}:{e.ip:04X}",
                        "ax": f"0x{e.ax:04X}",
                    }
                    for e in emu.trace.drain_int(max_entries)
                ]
            )
        if action == "drain_dma":
            return _text_result(
                [
                    {
                        "cycles": e.total_cycles,
                        "ch": e.ch,
                        "dir": e.dir.name,
                        "phys_addr": f"0x{e.phys_addr24:06X}",
                        "byte": f"0x{e.byte_val:02X}",
                        "is_tc": e.is_tc,
                    }
                    for e in emu.trace.drain_dma(max_entries)
                ]
            )
        raise ValueError(f"Unsupported trace action: {action!r}")

    def _tool_qutebee_mouse(self, args: dict[str, Any]) -> dict[str, Any]:
        emu = self.manager.get(str(args["session_id"])).session
        action = str(args["action"]).lower()
        render = bool(args.get("render", False))

        if action == "move_relative":
            move_mouse_relative(emu, int(args.get("dx", 0)), int(args.get("dy", 0)), render=render)
            return _text_result({"moved": [int(args.get("dx", 0)), int(args.get("dy", 0))]})
        if action == "click":
            btn = parse_mouse_button(args.get("button", "left"))
            click_mouse(emu, btn, clicks=int(args.get("clicks", 1)), render=render)
            return _text_result({"clicked": btn.name})
        if action == "find_xy_addresses":
            cands = find_mouse_xy_addresses(emu, render=render)
            return _text_result(
                [
                    {
                        "x_addr": f"0x{c.x_addr:06X}",
                        "y_addr": f"0x{c.y_addr:06X}",
                        "width": c.width,
                        "scale_x": round(c.scale_x, 3),
                        "scale_y": round(c.scale_y, 3),
                        "last_pos": [c.last_x, c.last_y],
                        "score": c.score,
                    }
                    for c in cands
                ]
            )
        if action == "move_to":
            if args.get("target_x") is None or args.get("target_y") is None:
                raise ValueError("target_x and target_y are required for action='move_to'")
            if args.get("x_addr") is not None and args.get("y_addr") is not None:
                from .mouse_helper import make_ram_coord_reader

                reader = make_ram_coord_reader(
                    parse_int(args["x_addr"], field="x_addr"),
                    parse_int(args["y_addr"], field="y_addr"),
                    width=int(args.get("width", 2)),
                )
            else:
                cands = find_mouse_xy_addresses(emu, render=render)
                if not cands:
                    return _error_result("Could not discover mouse (x, y) RAM addresses.")
                reader = make_candidate_reader(cands[0])
            res = move_mouse_to(
                emu,
                float(args["target_x"]),
                float(args["target_y"]),
                read_pos=reader,
                render=render,
            )
            return _text_result(
                {
                    "converged": res.converged,
                    "final_pos": list(res.final_pos),
                    "target_pos": list(res.target_pos),
                    "iterations": res.iterations,
                }
            )
        raise ValueError(f"Unsupported mouse action: {action!r}")

    # --- Stdio transport loop ---

    def serve_stdio(
        self,
        in_stream: BinaryIO | None = None,
        out_stream: BinaryIO | None = None,
    ) -> None:
        """Runs newline-delimited JSON-RPC 2.0 MCP server loop on stdin/stdout."""
        reader = in_stream if in_stream is not None else sys.stdin.buffer
        writer = out_stream if out_stream is not None else sys.stdout.buffer
        try:
            for raw_line in reader:
                line = raw_line.strip()
                if not line:
                    continue
                try:
                    msg = json.loads(line.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                    err = {
                        "jsonrpc": "2.0",
                        "id": None,
                        "error": {"code": -32700, "message": f"Parse error: {exc}"},
                    }
                    writer.write((json.dumps(err) + "\n").encode("utf-8"))
                    writer.flush()
                    continue

                if not isinstance(msg, dict):
                    continue
                resp = self.handle_message(msg)
                if resp is not None:
                    writer.write((json.dumps(resp, ensure_ascii=False) + "\n").encode("utf-8"))
                    writer.flush()
        finally:
            self.manager.close_all()


def main() -> int:
    server = QuteBeeMcpServer()
    server.serve_stdio()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())