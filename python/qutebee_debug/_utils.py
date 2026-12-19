# SPDX-License-Identifier: GPL-2.0-or-later
"""Shared internal utility helpers used across `qutebee_debug` modules."""
from __future__ import annotations

from typing import Any

from .types import AccessKind, CpuFlag, DisasmLine


def parse_disasm_tsv(raw_text: str) -> list[DisasmLine]:
    """Parses newline-separated `<SEG>:<OFF>\\t<HEX>\\t<ASM>` TSV output into `DisasmLine` list."""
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


def format_cpu_flags(flags: int) -> list[str]:
    """Returns set x86/V30/286 flag names (e.g. `['CF', 'ZF', 'IF']`)."""
    return [f.name for f in CpuFlag if flags & int(f)]


def phys_to_seg_off(phys_addr: int) -> tuple[int, int]:
    """Converts a real-mode 20-bit physical address into canonical `(seg, off)`."""
    addr = int(phys_addr) & 0xF_FFFF
    return ((addr >> 4) & 0xFFFF, addr & 0x000F)


def parse_int(value: Any, *, default_base: int = 0, field: str = "value") -> int:
    """Parses an integer from `int` or decimal/`0x`/`0x..h` hex string."""
    if isinstance(value, bool):
        raise ValueError(f"{field} must be an integer, not bool")
    if isinstance(value, int):
        return value
    if isinstance(value, str):
        s = value.strip()
        if not s:
            raise ValueError(f"{field} must not be empty")
        if s.lower().endswith("h") and not s.lower().startswith("0x"):
            return int(s[:-1], 16)
        if s.lower().startswith(("0x", "-0x", "+0x")):
            return int(s, 16)
        return int(s, default_base)
    raise ValueError(f"Cannot parse {field}={value!r} as integer")


def parse_access_kind(
    value: str | AccessKind | None,
    *,
    default: AccessKind = AccessKind.READ_WRITE,
) -> AccessKind:
    """Parses `'r'`/`'read'`/`'w'`/`'write'`/`'rw'`/`'read_write'` into `AccessKind`."""
    if value is None:
        return default
    if isinstance(value, AccessKind):
        return value
    low = str(value).strip().lower()
    mapping = {
        "r": AccessKind.READ,
        "read": AccessKind.READ,
        "w": AccessKind.WRITE,
        "write": AccessKind.WRITE,
        "rw": AccessKind.READ_WRITE,
        "read_write": AccessKind.READ_WRITE,
        "readwrite": AccessKind.READ_WRITE,
    }
    if low not in mapping:
        raise ValueError(f"Invalid access mode: {value!r} (expected read/write/read_write)")
    return mapping[low]


def format_hexdump(
    data: bytes | bytearray,
    *,
    base_addr: int = 0,
    seg: int | None = None,
    width: int = 16,
) -> str:
    """Formats raw bytes as a classic 16-byte-per-line hex + ASCII dump."""
    lines: list[str] = []
    for pos in range(0, len(data), width):
        chunk = data[pos : pos + width]
        hex_part = " ".join(f"{b:02X}" for b in chunk)
        ascii_part = "".join(chr(b) if 0x20 <= b < 0x7F else "." for b in chunk)
        if seg is not None:
            addr_str = f"{seg:04X}:{(base_addr + pos) & 0xFFFF:04X}"
        else:
            addr_str = f"0x{base_addr + pos:06X}"
        lines.append(f"{addr_str}  {hex_part:<{width * 3 - 1}}  |{ascii_part}|")
    return "\n".join(lines)