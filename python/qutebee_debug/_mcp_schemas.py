# SPDX-License-Identifier: GPL-2.0-or-later
"""JSON Schema definitions for all QuteBee-Debug MCP tools."""
from __future__ import annotations

from typing import Any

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
                "mode": {
                    "type": "string",
                    "enum": ["headless", "gui", "attach_gui"],
                    "default": "headless",
                },
                "config_path": {
                    "type": "string",
                    "description": "Path to config.toml (for headless/gui)",
                },
                "endpoint": {
                    "type": "string",
                    "description": "GUI IPC endpoint (for attach_gui)",
                },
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
                "action": {
                    "type": "string",
                    "enum": ["pause", "resume", "status", "wait_for_pause"],
                },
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
                "modifiers": {
                    "type": "array",
                    "items": {"type": ["string", "integer"]},
                    "default": [],
                },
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
                "action": {
                    "type": "string",
                    "enum": ["insert", "eject", "set_write_protect"],
                },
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
                "format": {
                    "type": "string",
                    "enum": ["hexdump", "hex", "cstr", "dos_str"],
                    "default": "hexdump",
                },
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
                    "enum": [
                        "configure",
                        "stats",
                        "clear",
                        "drain_exec",
                        "drain_io",
                        "drain_int",
                        "drain_dma",
                    ],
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
                "action": {
                    "type": "string",
                    "enum": ["move_relative", "click", "find_xy_addresses", "move_to"],
                },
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

TOOL_NAMES: frozenset[str] = frozenset(tool["name"] for tool in TOOL_DEFINITIONS)