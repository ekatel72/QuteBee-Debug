#!/usr/bin/env python3
"""Non-destructive NEC PC-98 MS-DOS IO.SYS machine-check bypass patcher.

Reads a user-owned PC-98 MS-DOS floppy or hard-disk image, copies it to a
separate output file (never modifying the source image in place), locates
`IO.SYS` on the FAT12/FAT16 volume, verifies a known NEC machine-check routine
pattern, and patches the exact bytes in-place within `IO.SYS`'s existing
cluster chain (preserving cluster allocation, directory entries, attributes,
and FAT tables).

Supported containers:
  - Raw FDD images (`.img`: 2HD 1.25MB, 2DD 640KB, 2HD 1.44MB)
  - Anex86 FDD images (`.fdi`: 4096-byte header + raw sectors)
  - Raw SASI / IDE HDD images (`.img`)
  - HDD containers: `.hdi` (Anex86), `.nhd` (T98-Next), `.thd` (T98), `.vhd` (Virtual98)

Exit codes:
  0: Successfully patched (or `--check` found patchable / already-patched status)
  1: Error (invalid args, unsupported image, IO.SYS missing, or no matching pattern)
  2: Already patched (no changes written)
"""

from __future__ import annotations

import argparse
import os
import shutil
import struct
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO, Optional

SASI_SECTOR_SIZE = 256
IDE_SECTOR_SIZE = 512

SASI_SPECS = [
    (0, "SASI 5MB", 33, 4, 153),
    (1, "SASI 10MB", 33, 4, 310),
    (2, "SASI 15MB", 33, 6, 310),
    (3, "SASI 20MB", 33, 8, 310),
    (4, "SASI 20MB (4H)", 33, 4, 615),
    (5, "SASI 30MB", 33, 6, 615),
    (6, "SASI 40MB (SASI Max)", 33, 8, 615),
]

IDE_RAW_SPECS = [
    ("IDE 64MB", 256, 16, 32),
    ("IDE 128MB", 512, 16, 32),
    ("IDE 256MB", 1024, 16, 32),
    ("IDE 512MB", 2048, 16, 32),
    ("IDE 1GB", 4096, 16, 32),
]

IDE_FALLBACK_HS = [(16, 32), (16, 63), (8, 32), (8, 17), (16, 17), (8, 33)]

FLOPPY_SIZES = {
    77 * 2 * 8 * 1024: "2HD 1.25MB (PC-98 Standard)",
    80 * 2 * 8 * 512: "2DD 640KB",
    80 * 2 * 18 * 512: "2HD 1.44MB",
}

NHD_SIG = b"T98HDDIMAGE.R0\x00"
VHD_SIG = b"VHD1."
THD_HEADER_SIZE = 0x100
FDI_DEFAULT_HEADER_SIZE = 0x1000
HDD_MAX_BYTES = 2 * 1024 * 1024 * 1024
DIR_ENTRY_SIZE = 32


class PatchError(Exception):
    """Fatal error during container parsing, FAT lookup, or pattern matching."""


class AlreadyPatchedError(Exception):
    """Raised when IO.SYS already has a known NEC machine-check bypass applied."""


@dataclass(frozen=True)
class Container:
    label: str
    body_offset: int
    sector_size: int
    surfaces: int = 0
    sectors: int = 0
    cylinders: int = 0
    is_floppy: bool = False

    @property
    def cylinder_bytes(self) -> int:
        return self.surfaces * self.sectors * self.sector_size


def detect_container(file_len: int, head: bytes, suffix: str) -> Container:
    suf = suffix.lower()

    # Anex86 FDI floppy container (typically 4096-byte header)
    if suf == ".fdi" and len(head) >= 32:
        dummy, _fdd_type, hs, fdd_size, ssz, sec, sur, cyl = struct.unpack_from("<8I", head, 0)
        if (
            dummy == 0
            and hs >= 32
            and hs + fdd_size <= file_len
            and ssz in (256, 512, 1024)
            and 0 < sec < 256
            and sur in (1, 2)
            and 0 < cyl <= 100
        ):
            return Container("FDI (Anex86 FDD)", hs, ssz, sur, sec, cyl, is_floppy=True)

    # NHD (T98-Next HDD)
    if head[:15] == NHD_SIG and len(head) >= 0x11E:
        hs, cyl = struct.unpack_from("<II", head, 0x110)
        sur, sec, ssz = struct.unpack_from("<HHH", head, 0x118)
        return Container("NHD (T98-Next)", hs, ssz, sur, sec, cyl)

    # VHD (Virtual98 HDD)
    if head[:5] == VHD_SIG and len(head) >= 0xDC:
        ssz = struct.unpack_from("<H", head, 0x8E)[0]
        sec, sur = head[0x90], head[0x91]
        cyl = struct.unpack_from("<H", head, 0x92)[0]
        return Container("VHD (Virtual98)", 0xDC, ssz, sur, sec, cyl)

    # HDI (Anex86 HDD)
    if len(head) >= 32 and suf != ".fdi":
        hs = struct.unpack_from("<I", head, 8)[0]
        ssz, sec, sur, cyl = struct.unpack_from("<IIII", head, 16)
        if (
            32 <= hs <= file_len
            and ssz in (SASI_SECTOR_SIZE, IDE_SECTOR_SIZE)
            and 0 < sec < 256
            and 0 < sur <= 16
            and 0 < cyl <= 0xFFFF
            and hs + cyl * sur * sec * ssz <= file_len
        ):
            return Container("HDI (Anex86)", hs, ssz, sur, sec, cyl)

    # THD (T98 HDD)
    if file_len > THD_HEADER_SIZE and len(head) >= 2:
        cyl = struct.unpack_from("<H", head, 0)[0]
        if cyl > 0 and THD_HEADER_SIZE + cyl * 8 * 33 * SASI_SECTOR_SIZE == file_len:
            return Container("THD (T98)", THD_HEADER_SIZE, SASI_SECTOR_SIZE, 8, 33, cyl)

    # Raw FDD
    if file_len in FLOPPY_SIZES:
        return Container(f"RAW FDD ({FLOPPY_SIZES[file_len]})", 0, IDE_SECTOR_SIZE, 2, 8, 0, is_floppy=True)
    if file_len < 4 * 1024 * 1024 and file_len % 128 == 0:
        return Container("RAW FDD", 0, IDE_SECTOR_SIZE, 0, 0, 0, is_floppy=True)

    # Raw SASI HDD
    for _mt, label, sec, sur, cyl in SASI_SPECS:
        if file_len == sec * sur * cyl * SASI_SECTOR_SIZE:
            return Container(f"RAW {label}", 0, SASI_SECTOR_SIZE, sur, sec, cyl)

    # Raw IDE HDD
    if 0 < file_len <= HDD_MAX_BYTES and file_len % IDE_SECTOR_SIZE == 0:
        total_sectors = file_len // IDE_SECTOR_SIZE
        for label, cyl, sur, sec in IDE_RAW_SPECS:
            if total_sectors == cyl * sur * sec:
                return Container(f"RAW {label}", 0, IDE_SECTOR_SIZE, sur, sec, cyl)
        if total_sectors * IDE_SECTOR_SIZE > 40 * 1024 * 1024:
            for sur, sec in IDE_FALLBACK_HS:
                if total_sectors % (sur * sec) == 0:
                    cyl = total_sectors // (sur * sec)
                    if 1 <= cyl <= 0xFFFF:
                        return Container("RAW IDE HDD", 0, IDE_SECTOR_SIZE, sur, sec, cyl)

    raise PatchError(f"Unsupported disk image format (size={file_len} bytes, suffix={suffix!r})")


@dataclass
class FatVolume:
    f: BinaryIO
    base: int
    bytes_per_sector: int
    sectors_per_cluster: int
    reserved_sectors: int
    fat_count: int
    root_entries: int
    total_sectors: int
    sectors_per_fat: int
    fat_type: str
    cluster_count: int
    data_start_sector: int
    fat_bytes: bytes

    @classmethod
    def try_parse(cls, f: BinaryIO, base: int, file_len: int) -> Optional[FatVolume]:
        if base < 0 or base + 512 > file_len:
            return None
        f.seek(base)
        boot = f.read(512)
        if len(boot) < 64:
            return None
        bps = struct.unpack_from("<H", boot, 0x0B)[0]
        spc = boot[0x0D]
        res = struct.unpack_from("<H", boot, 0x0E)[0]
        fats = boot[0x10]
        root_ent = struct.unpack_from("<H", boot, 0x11)[0]
        tot16 = struct.unpack_from("<H", boot, 0x13)[0]
        media = boot[0x15]
        spf = struct.unpack_from("<H", boot, 0x16)[0]
        tot32 = struct.unpack_from("<I", boot, 0x20)[0]

        if bps not in (256, 512, 1024, 2048):
            return None
        if spc == 0 or (spc & (spc - 1)) != 0:
            return None
        if res == 0 or fats not in (1, 2) or root_ent == 0 or spf == 0:
            return None
        if media < 0xE0:
            return None

        total_sectors = tot16 if tot16 != 0 else tot32
        root_sectors = (root_ent * DIR_ENTRY_SIZE + bps - 1) // bps
        data_start = res + fats * spf + root_sectors
        if total_sectors <= data_start:
            return None
        if base + total_sectors * bps > file_len:
            return None

        data_sectors = total_sectors - data_start
        cluster_count = data_sectors // spc
        if cluster_count < 2 or cluster_count >= 0xFFF5:
            return None
        fat_type = "FAT12" if cluster_count < 4085 else "FAT16"

        f.seek(base + res * bps)
        fat_bytes = f.read(spf * bps)
        if len(fat_bytes) != spf * bps:
            return None

        return cls(
            f=f,
            base=base,
            bytes_per_sector=bps,
            sectors_per_cluster=spc,
            reserved_sectors=res,
            fat_count=fats,
            root_entries=root_ent,
            total_sectors=total_sectors,
            sectors_per_fat=spf,
            fat_type=fat_type,
            cluster_count=cluster_count,
            data_start_sector=data_start,
            fat_bytes=fat_bytes,
        )

    @property
    def cluster_size(self) -> int:
        return self.sectors_per_cluster * self.bytes_per_sector

    def cluster_offset(self, cluster: int) -> int:
        return self.base + (self.data_start_sector + (cluster - 2) * self.sectors_per_cluster) * self.bytes_per_sector

    def fat_next(self, cluster: int) -> int:
        if self.fat_type == "FAT12":
            off = cluster + (cluster // 2)
            word = struct.unpack_from("<H", self.fat_bytes, off)[0]
            return (word >> 4) if (cluster & 1) else (word & 0x0FFF)
        return struct.unpack_from("<H", self.fat_bytes, cluster * 2)[0]

    def is_eof(self, val: int) -> bool:
        return val >= (0xFF8 if self.fat_type == "FAT12" else 0xFFF8)

    def cluster_chain(self, first_cluster: int) -> list[int]:
        chain: list[int] = []
        seen: set[int] = set()
        c = first_cluster
        while 2 <= c < 2 + self.cluster_count:
            if c in seen:
                raise PatchError(f"FAT cluster loop detected at cluster {c}")
            seen.add(c)
            chain.append(c)
            nxt = self.fat_next(c)
            if self.is_eof(nxt):
                break
            c = nxt
        return chain

    def find_root_file(self, name83: bytes) -> Optional[tuple[int, int]]:
        """Find exact 11-byte 8.3 filename in root dir; returns `(first_cluster, size)`."""
        root_off = self.base + (self.reserved_sectors + self.fat_count * self.sectors_per_fat) * self.bytes_per_sector
        self.f.seek(root_off)
        raw = self.f.read(self.root_entries * DIR_ENTRY_SIZE)
        for idx in range(self.root_entries):
            ent = raw[idx * DIR_ENTRY_SIZE : (idx + 1) * DIR_ENTRY_SIZE]
            if not ent or ent[0] == 0x00:
                break
            if ent[0] == 0xE5 or ent[11] == 0x0F or (ent[11] & 0x18):
                continue
            if ent[0:11].upper() == name83:
                first_cluster = struct.unpack_from("<H", ent, 26)[0]
                size = struct.unpack_from("<I", ent, 28)[0]
                return first_cluster, size
        return None

    def read_file(self, first_cluster: int, size: int) -> tuple[bytes, list[int]]:
        chain = self.cluster_chain(first_cluster)
        csz = self.cluster_size
        chunks: list[bytes] = []
        remaining = size
        for c in chain:
            self.f.seek(self.cluster_offset(c))
            take = min(csz, remaining)
            chunks.append(self.f.read(take))
            remaining -= take
            if remaining <= 0:
                break
        data = b"".join(chunks)
        if len(data) != size:
            raise PatchError(f"Short read for IO.SYS: got {len(data)} bytes, expected {size}")
        return data, chain

    def write_file_patch(self, chain: list[int], file_offset: int, patch_bytes: bytes) -> list[tuple[int, int]]:
        """Write `patch_bytes` at `file_offset` within `chain`, returning `[(img_offset, length), ...]`."""
        csz = self.cluster_size
        written: list[tuple[int, int]] = []
        pos = 0
        while pos < len(patch_bytes):
            cur = file_offset + pos
            c_idx = cur // csz
            within = cur % csz
            if c_idx >= len(chain):
                raise PatchError(f"Patch offset 0x{cur:X} exceeds cluster chain length")
            take = min(len(patch_bytes) - pos, csz - within)
            img_off = self.cluster_offset(chain[c_idx]) + within
            self.f.seek(img_off)
            self.f.write(patch_bytes[pos : pos + take])
            written.append((img_off, take))
            pos += take
        return written


def find_fat_volumes(f: BinaryIO, cont: Container, file_len: int) -> list[FatVolume]:
    volumes: list[FatVolume] = []
    seen: set[int] = set()

    def _try(off: int) -> None:
        if off in seen:
            return
        v = FatVolume.try_parse(f, off, file_len)
        if v is not None:
            seen.add(off)
            volumes.append(v)

    _try(cont.body_offset)
    if cont.is_floppy:
        return volumes

    # PC-98 partition table in physical sector 1 (16 entries x 32 bytes)
    part_off = cont.body_offset + cont.sector_size
    if part_off + 512 <= file_len:
        f.seek(part_off)
        ptab = f.read(512)
        for i in range(16):
            ent = ptab[i * 32 : (i + 1) * 32]
            mid, sid = ent[0], ent[1]
            if mid == 0 and sid == 0:
                continue
            sct = ent[8]
            head = ent[9]
            cyl = struct.unpack_from("<H", ent, 10)[0]
            if cont.sectors:
                lba = (cyl * cont.surfaces + head) * cont.sectors + max(sct, 1) - 1
                if lba > 0:
                    _try(cont.body_offset + lba * cont.sector_size)

    if cont.cylinders and cont.cylinder_bytes:
        for cyl in range(cont.cylinders):
            off = cont.body_offset + cyl * cont.cylinder_bytes
            if off < file_len:
                _try(off)

    volumes.sort(key=lambda v: v.base)
    return volumes


# ---------------------------------------------------------------------------
# NEC PC-98 MS-DOS IO.SYS machine-check pattern matcher
# ---------------------------------------------------------------------------
# Verified directly via QuteBee-Debug watchpoint trace + NDISASM on NEC MS-DOS
# 3.3D and 5.00A IO.SYS:
#
#   +0x00 (11B): 06 1E 50 53 51 52 56 57 55 9C FC   push es..pushf; cld
#   +0x0B  (2B): 0E 1F                              push cs; pop ds   <-- patch to EB 4D (jmp +0x4D -> +0x5A)
#   +0x0D (19B): B8 20 F5 8E C0 90 BE ?? ?? BF 8E 01 B9 27 00 F3 A6 75 4E
#   +0x20 (19B): B8 80 FD 8E C0 90 BE ?? ?? BF C0 17 B9 10 00 F3 A6 74 27
#   +0x33 (32B): B8 00 E8 8E C0 90 BE ?? ?? BF E2 0D B9 25 00 51 F3 A6 59 74 12
#                BE ?? ?? 90 BF D8 0D F3 A6 74 07
#   +0x53  (7B): 90 90 90 90 EB ?? 90               (unpatched fail jmp; SIP patches EB ?? -> 90 90)
#   +0x5A (10B): 9D 5D 5F 5E 5A 59 5B 58 1F 07      popf; pop bp..pop es

@dataclass(frozen=True)
class PatternRule:
    name: str
    description: str
    template: tuple[Optional[int], ...]
    patch_rel_offset: int
    expected_unpatched: bytes
    patch_bytes: bytes
    already_patched_checks: tuple[tuple[int, bytes, str], ...]
    unpatched_fail_checks: tuple[tuple[int, bytes], ...] = ()


def _parse_pattern(spec: str) -> tuple[Optional[int], ...]:
    out: list[Optional[int]] = []
    for tok in spec.split():
        out.append(None if tok == "??" else int(tok, 16))
    return tuple(out)


NEC_CHECK_RULES: tuple[PatternRule, ...] = (
    PatternRule(
        name="nec-msdos-33d-500a-rom-check",
        description=(
            "NEC MS-DOS 3.3D / 5.00A / 5.00A-H IO.SYS ROM check "
            "(F520:018E + FD80:17C0 + E800:0DE2/0DD8 -> bypass to epilogue)"
        ),
        template=_parse_pattern(
            # +0x00 prologue
            "06 1E 50 53 51 52 56 57 55 9C FC "
            # +0x0B patch site (0E 1F unpatched / EB 4D bypassed)
            "?? ?? "
            # +0x0D Check 1: F520:018E (0x27 bytes)
            "B8 20 F5 8E C0 90 BE ?? ?? BF 8E 01 B9 27 00 F3 A6 75 4E "
            # +0x20 Check 2: FD80:17C0 (0x10 bytes)
            "B8 80 FD 8E C0 90 BE ?? ?? BF C0 17 B9 10 00 F3 A6 74 27 "
            # +0x33 Check 3 & 4: E800:0DE2 & E800:0DD8 (0x25 bytes)
            "B8 00 E8 8E C0 90 BE ?? ?? BF E2 0D B9 25 00 51 F3 A6 59 74 12 "
            "BE ?? ?? 90 BF D8 0D F3 A6 74 07 "
            # +0x53 fail jump slot:
            #   3.3D / 5.00A   : 90 90 90 90 EB ?? 90
            #   5.00A-H        : 90 90 90 90 90 EB ??
            #   SIP patched    : 90 90 90 90 90 90 90
            "90 90 90 90 ?? ?? ?? "
            # +0x5A epilogue
            "9D 5D 5F 5E 5A 59 5B 58 1F 07"
        ),
        patch_rel_offset=0x0B,
        expected_unpatched=bytes([0x0E, 0x1F]),
        patch_bytes=bytes([0xEB, 0x4D]),
        already_patched_checks=(
            (0x0B, bytes([0xEB, 0x4D]), "prologue jump bypass (EB 4D)"),
            (0x57, bytes([0x90, 0x90, 0x90]), "SIP fail-jump NOP bypass (90 90 90)"),
        ),
        unpatched_fail_checks=(
            (0x57, bytes([0xEB])),  # 3.3D / 5.00A: 90*4 + EB xx + 90
            (0x58, bytes([0xEB])),  # 5.00A-H:      90*5 + EB xx
        ),
    ),
    PatternRule(
        name="nec-msdos-310-330c-rom-check",
        description=(
            "NEC MS-DOS 3.10 / 3.30A-C IO.SYS ROM check "
            "(mov ax,cs; mov ds,ax variant -> bypass to epilogue)"
        ),
        template=_parse_pattern(
            # +0x00 prologue
            "06 1E 50 53 51 52 56 57 55 9C FC "
            # +0x0B patch site (8C C8 8E D8 unpatched / EB 49 90 90 bypassed)
            "?? ?? ?? ?? "
            # +0x0F Check 1: F520:018E (0x27 bytes)
            "BE ?? ?? B8 20 F5 8E C0 BF 8E 01 B9 27 00 F3 A6 75 49 "
            # +0x21 Check 2: FD80:17C0 (0x10 bytes)
            "B8 80 FD 8E C0 BE ?? ?? BF C0 17 B9 10 00 F3 A6 74 23 "
            # +0x33 Check 3 & 4: E800:0DE2 & E800:0DD8 (0x25 bytes)
            "B8 00 E8 8E C0 BE ?? ?? BF E2 0D B9 25 00 51 56 F3 A6 5E 59 74 0D "
            "FC BF D8 0D F3 A6 74 05 "
            # +0x51 fail dispatch (B8 ?? ?? 50 C3 unpatched / 90*5 if NOP-bypassed)
            "?? ?? ?? ?? ?? "
            # +0x56 epilogue
            "9D 5D 5F 5E 5A 59 5B 58 1F 07"
        ),
        patch_rel_offset=0x0B,
        expected_unpatched=bytes([0x8C, 0xC8, 0x8E, 0xD8]),
        patch_bytes=bytes([0xEB, 0x49, 0x90, 0x90]),
        already_patched_checks=(
            (0x0B, bytes([0xEB, 0x49]), "prologue jump bypass (EB 49)"),
            (0x51, bytes([0x90, 0x90, 0x90, 0x90, 0x90]), "fail-return NOP bypass (90*5)"),
        ),
        unpatched_fail_checks=(
            (0x51, bytes([0xB8])),  # mov ax, fail_addr; push ax; ret
        ),
    ),
)


@dataclass(frozen=True)
class PatchMatch:
    rule: PatternRule
    routine_offset: int
    patch_offset: int
    status: str  # "unpatched" | "already_patched"
    detail: str


def scan_iosys(data: bytes) -> list[PatchMatch]:
    matches: list[PatchMatch] = []
    for rule in NEC_CHECK_RULES:
        tpl = rule.template
        tlen = len(tpl)
        anchor = bytes(b for b in tpl[:11] if b is not None)
        assert len(anchor) == 11
        start = 0
        while True:
            pos = data.find(anchor, start)
            if pos == -1 or pos + tlen > len(data):
                break
            start = pos + 1
            if not all(tpl[i] is None or data[pos + i] == tpl[i] for i in range(tlen)):
                continue

            patch_off = pos + rule.patch_rel_offset
            already: Optional[str] = None
            for rel, sig, desc in rule.already_patched_checks:
                if data[pos + rel : pos + rel + len(sig)] == sig:
                    already = desc
                    break

            fail_ok = not rule.unpatched_fail_checks or any(
                data[pos + rel : pos + rel + len(sig)] == sig
                for rel, sig in rule.unpatched_fail_checks
            )

            if already is not None:
                matches.append(
                    PatchMatch(
                        rule=rule,
                        routine_offset=pos,
                        patch_offset=patch_off,
                        status="already_patched",
                        detail=already,
                    )
                )
            elif (
                data[patch_off : patch_off + len(rule.expected_unpatched)] == rule.expected_unpatched
                and fail_ok
            ):
                matches.append(
                    PatchMatch(
                        rule=rule,
                        routine_offset=pos,
                        patch_offset=patch_off,
                        status="unpatched",
                        detail=(
                            f"{rule.expected_unpatched.hex().upper()} -> "
                            f"{rule.patch_bytes.hex().upper()}"
                        ),
                    )
                )
    return matches


def _select_volume(volumes: list[FatVolume], partition: Optional[int]) -> FatVolume:
    if not volumes:
        raise PatchError("No valid FAT12/FAT16 volume found in image")
    if partition is not None:
        if not (0 <= partition < len(volumes)):
            raise PatchError(f"Partition index {partition} out of range (0..{len(volumes) - 1})")
        return volumes[partition]
    if len(volumes) == 1:
        return volumes[0]
    for v in volumes:
        if v.find_root_file(b"IO      SYS") is not None:
            return v
    raise PatchError(
        f"Found {len(volumes)} FAT volumes, none containing IO.SYS; pass --partition N"
    )


def inspect_image(src: Path, *, partition: Optional[int] = None) -> tuple[Container, FatVolume, int, list[PatchMatch]]:
    if not src.is_file():
        raise PatchError(f"Input image not found: {src}")
    file_len = src.stat().st_size
    with src.open("rb") as f:
        head = f.read(4096)
        cont = detect_container(file_len, head, src.suffix)
        volumes = find_fat_volumes(f, cont, file_len)
        vol = _select_volume(volumes, partition)
        found = vol.find_root_file(b"IO      SYS")
        if found is None:
            raise PatchError("IO.SYS not found in root directory of FAT volume")
        first_cluster, size = found
        iosys_bytes, _chain = vol.read_file(first_cluster, size)
    matches = scan_iosys(iosys_bytes)
    return cont, vol, size, matches


def patch_disk_image(
    src: Path,
    dst: Path,
    *,
    partition: Optional[int] = None,
    force: bool = False,
) -> list[PatchMatch]:
    """Copy `src` to `dst` (never modifying `src`) and patch `IO.SYS` on `dst`."""
    if not src.is_file():
        raise PatchError(f"Input image not found: {src}")

    src_resolved = src.resolve()
    dst_resolved = dst.resolve()
    if src_resolved == dst_resolved:
        raise PatchError("Refusing to patch input image in-place; specify a different --output path")
    if dst.exists() and not force:
        raise PatchError(f"Output file already exists (use --force to overwrite): {dst}")

    # Inspect source read-only first so we never create dst if pattern doesn't match.
    cont, _vol_ro, iosys_size, matches = inspect_image(src, partition=partition)
    if not matches:
        raise PatchError(
            "No recognized NEC machine-check pattern found in IO.SYS; image was NOT modified"
        )
    unpatched = [m for m in matches if m.status == "unpatched"]
    if not unpatched:
        details = ", ".join(f"0x{m.routine_offset:05X} ({m.detail})" for m in matches)
        raise AlreadyPatchedError(f"IO.SYS is already patched: {details}")

    dst.parent.mkdir(parents=True, exist_ok=True)
    tmp_dst = dst.with_name(f".{dst.name}.tmp.{os.getpid()}")
    try:
        shutil.copy2(src, tmp_dst)
        file_len = tmp_dst.stat().st_size
        with tmp_dst.open("r+b") as f:
            volumes = find_fat_volumes(f, cont, file_len)
            vol = _select_volume(volumes, partition)
            found = vol.find_root_file(b"IO      SYS")
            if found is None:
                raise PatchError("IO.SYS disappeared on copied image")
            first_cluster, size = found
            assert size == iosys_size
            iosys_bytes, chain = vol.read_file(first_cluster, size)
            for m in unpatched:
                cur = iosys_bytes[m.patch_offset : m.patch_offset + len(m.rule.expected_unpatched)]
                if cur != m.rule.expected_unpatched:
                    raise PatchError(f"Verification mismatch at IO.SYS+0x{m.patch_offset:05X}")
                vol.write_file_patch(chain, m.patch_offset, m.rule.patch_bytes)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp_dst, dst)
    except Exception:
        if tmp_dst.exists():
            tmp_dst.unlink()
        raise

    return unpatched


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "Create a non-destructive copy of a PC-98 MS-DOS disk image with the "
            "IO.SYS NEC machine-check safely bypassed."
        )
    )
    parser.add_argument("input", type=Path, help="Source MS-DOS FDD/HDD disk image (read-only)")
    parser.add_argument(
        "-o",
        "--output",
        type=Path,
        default=None,
        help="Destination path for patched copy (required unless --check is set)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Inspect IO.SYS only without writing an output image",
    )
    parser.add_argument(
        "--partition",
        type=int,
        default=None,
        help="FAT volume index for multi-partition HDD images (0-based)",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Overwrite --output if it already exists (still refuses to overwrite input)",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        if args.check:
            cont, vol, size, matches = inspect_image(args.input, partition=args.partition)
            print(f"Image    : {args.input}")
            print(f"Container: {cont.label} (volume {vol.fat_type} @ 0x{vol.base:X})")
            print(f"IO.SYS   : {size} bytes")
            if not matches:
                print("Status   : NO MATCH (unrecognized or check-free MS-DOS version)")
                return 1
            for m in matches:
                print(
                    f"Match    : [{m.status}] rule={m.rule.name} "
                    f"routine=0x{m.routine_offset:05X} patch=0x{m.patch_offset:05X} ({m.detail})"
                )
            return 0 if any(m.status == "unpatched" for m in matches) else 2

        if args.output is None:
            print("ERROR: --output <PATH> is required (or use --check).", file=sys.stderr)
            return 1

        applied = patch_disk_image(
            args.input,
            args.output,
            partition=args.partition,
            force=args.force,
        )
        print(f"Patched copy created: {args.output} (source untouched: {args.input})")
        for m in applied:
            print(
                f"  Applied {m.rule.name} at IO.SYS+0x{m.patch_offset:05X} ({m.detail})"
            )
        return 0
    except AlreadyPatchedError as exc:
        print(f"ALREADY PATCHED: {exc}")
        return 2
    except PatchError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
