#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
#
# pc98dos_en.py - PC-98 MS-DOS disk image file transfer tool (English messages).
#
# Works on raw disk images (*.img) as created by QuteBee (blank FDD 2HD/2DD/1.44MB
# and SASI/IDE HDD images) after they have been formatted with PC-98 MS-DOS
# (FORMAT command inside the emulator), plus Anex86 FDD images (*.fdi),
# D88 / D98 FDD images (*.d88 / *.d98), and common HDD containers
# (HDI / NHD / THD / VHD of Virtual98).
#
# Supported volumes: FAT12 / FAT16 (standard BPB at offset 0x0B written by
# PC-98 MS-DOS; 256/512/1024/2048 bytes per logical sector, 8.3 Shift-JIS names).
#
# NOT supported (by design): disks formatted by N88-BASIC(86) or game-proprietary
# formats.  Such disks have no valid FAT BPB and are rejected with a clear error.
#
# Commands:
#   info  <image>                          image / volume overview
#   ls    <image> [dir]                    list a directory
#   tree  <image> [dir]                    recursive directory structure
#   get   <image> <guest path>... -o DIR   extract files/directories
#   put   <image> <host path>... [-d DIR]  import files/directories
#
# Examples:
#   python3 tools/pc98dos_en.py info newdisk.img
#   python3 tools/pc98dos_en.py tree newdisk.img
#   python3 tools/pc98dos_en.py get  newdisk.img "AUTOEXEC.BAT" -o ./out
#   python3 tools/pc98dos_en.py put  newdisk.img ./dist/game.exe -d "\\GAME"

from __future__ import annotations

import argparse
import datetime
import os
import struct
import sys
from dataclasses import dataclass
from typing import Iterator, Optional

# ---------------------------------------------------------------------------
# Constants (PC-98 disk geometry, mirroring src-core disk/creator.rs & hdd.rs)
# ---------------------------------------------------------------------------

SASI_SECTOR_SIZE = 256
IDE_SECTOR_SIZE = 512

# (media_type, label, sectors, surfaces, cylinders) - standard NEC SASI HDDs
SASI_SPECS = [
    (0, "SASI 5MB", 33, 4, 153),
    (1, "SASI 10MB", 33, 4, 310),
    (2, "SASI 15MB", 33, 6, 310),
    (3, "SASI 20MB", 33, 8, 310),
    (4, "SASI 20MB (4H)", 33, 4, 615),
    (5, "SASI 30MB", 33, 6, 615),
    (6, "SASI 40MB (SASI Max)", 33, 8, 615),
]

# (label, cylinders, surfaces, sectors) - QuteBee IDE raw presets (512B/sector)
IDE_RAW_SPECS = [
    ("IDE 64MB", 256, 16, 32),
    ("IDE 128MB", 512, 16, 32),
    ("IDE 256MB", 1024, 16, 32),
    ("IDE 512MB", 2048, 16, 32),
    ("IDE 1GB", 4096, 16, 32),
]

# Fallback (surfaces, sectors) pairs used by the emulator for generic raw IDE
IDE_FALLBACK_HS = [(16, 32), (16, 63), (8, 32), (8, 17), (16, 17), (8, 33)]

# QuteBee floppy raw image sizes
FLOPPY_SIZES = {
    77 * 2 * 8 * 1024: "2HD 1.25MB (PC-98 Standard)",
    80 * 2 * 8 * 512: "2DD 640KB",
    80 * 2 * 18 * 512: "2HD 1.44MB",
}

DIR_ENTRY_SIZE = 32
ATTR_READ_ONLY = 0x01
ATTR_HIDDEN = 0x02
ATTR_SYSTEM = 0x04
ATTR_VOLUME = 0x08
ATTR_DIRECTORY = 0x10
ATTR_ARCHIVE = 0x20
ATTR_VFAT = 0x0F

NHD_SIG = b"T98HDDIMAGE.R0\x00"
VHD_SIG = b"VHD1."
THD_HEADER_SIZE = 0x100
FDI_SECTOR_SIZES = (128, 256, 512, 1024, 2048, 4096)
FDI_PDA_HIGH_NIBBLES = (0x10, 0x30, 0x50, 0x70, 0x90, 0xB0, 0xD0, 0xF0)
D88_HEADER_MIN = 0x2A0  # 32B header + 160 * 4B track table (standard 164 = 0x2B0)
D88_MAX_TRACKS = 164
D88_SEC_HEADER_SIZE = 16
D88_DISK_TYPES = {
    0x00: "2D",
    0x10: "2DD",
    0x20: "2HD",
    0x30: "2HD",
}
HDD_MAX_BYTES = 2 * 1024 * 1024 * 1024

ERR_NO_VOLUME = 3  # exit code: no MS-DOS volume found (e.g. N88-BASIC(86) disk)


# ---------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------


def sjis_decode(raw: bytes) -> str:
    """Decode a Shift-JIS byte string (PC-98 DOS name field) to host text."""
    try:
        return raw.decode("cp932")
    except UnicodeDecodeError:
        try:
            return raw.decode("shift_jis")
        except UnicodeDecodeError:
            return raw.decode("latin-1")


def sjis_encode(name: str) -> bytes:
    """Encode host text to Shift-JIS (cp932); unsupported chars become '_'."""
    cleaned = name.replace("\u00a5", "Y")  # yen-sign lookalike
    try:
        return cleaned.encode("cp932")
    except UnicodeEncodeError:
        out = bytearray()
        for ch in cleaned:
            try:
                out += ch.encode("cp932")
            except UnicodeEncodeError:
                out += b"_"
        return bytes(out)


def fmt_size(n: int) -> str:
    if n < 1024:
        return f"{n} B"
    for unit in ("KiB", "MiB", "GiB"):
        n /= 1024.0
        if n < 1024:
            return f"{n:.1f} {unit}"
    return f"{n:.1f} TiB"


def dos_time_to_dt(d: int, t: int) -> str:
    try:
        year = 1980 + (d >> 9)
        month = (d >> 5) & 0x0F
        day = d & 0x1F
        hour = t >> 11
        minute = (t >> 5) & 0x3F
        second = (t & 0x1F) * 2
        return f"{year:04d}-{month:02d}-{day:02d} {hour:02d}:{minute:02d}:{second:02d}"
    except Exception:
        return "????-??-?? ??:??:??"


def dt_to_dos_time(dt: datetime.datetime) -> tuple[int, int]:
    year = max(1980, min(2107, dt.year)) - 1980
    d = (year << 9) | (dt.month << 5) | dt.day
    t = (dt.hour << 11) | (dt.minute << 5) | (dt.second // 2)
    return d, t


def attr_str(a: int) -> str:
    return "".join(
        c
        for c, bit in (
            ("R", ATTR_READ_ONLY),
            ("H", ATTR_HIDDEN),
            ("S", ATTR_SYSTEM),
            ("A", ATTR_ARCHIVE),
        )
        if a & bit
    ) or "-"


# ---------------------------------------------------------------------------
# Container detection
# ---------------------------------------------------------------------------


@dataclass
class Container:
    """Physical image layout before any FAT volume content."""

    label: str
    body_offset: int  # byte offset of physical sector 0
    sector_size: int
    surfaces: int = 0
    sectors: int = 0
    cylinders: int = 0

    @property
    def cylinder_bytes(self) -> int:
        return self.surfaces * self.sectors * self.sector_size


def _looks_like_fdi_header(
    file_len: int,
    head: bytes,
    *,
    require_known_type: bool,
) -> Optional[tuple[int, int, int, int, int]]:
    """Validate an Anex86 FDI 32-byte header.

    Returns (header_size, sector_size, surfaces, sectors, cylinders) on match.
    """
    if len(head) < 32:
        return None
    dummy, fdd_type, hs, fdd_size, ssz, sec, sur, cyl = struct.unpack_from("<8I", head, 0)
    if dummy != 0:
        return None
    if not (
        32 <= hs <= file_len
        and ssz in FDI_SECTOR_SIZES
        and 0 < sec < 256
        and sur in (1, 2)
        and 0 < cyl < 128
    ):
        return None
    body_size = cyl * sur * sec * ssz
    if hs + body_size > file_len:
        return None
    if fdd_size != 0 and hs + fdd_size > file_len:
        return None
    if require_known_type:
        if fdd_type > 0xFF or (fdd_type & 0xF0) not in FDI_PDA_HIGH_NIBBLES:
            return None
        if hs + body_size != file_len:
            return None
        if fdd_size not in (0, body_size):
            return None
    return hs, ssz, sur, sec, cyl


def _looks_like_d88_header(file_len: int, head: bytes, *, strict: bool) -> Optional[str]:
    """Validate the first disk header of a D88/D98 container.

    Returns the media label ('2D' / '2DD' / '2HD') on match, or None.
    """
    min_hdr = D88_HEADER_MIN if strict else 0x20
    if file_len < min_hdr or len(head) < min_hdr:
        return None
    wp_raw = head[0x1A]
    disk_type_raw = head[0x1B]
    disk_type_hi = disk_type_raw & 0xF0
    if disk_type_hi not in D88_DISK_TYPES:
        return None
    if strict:
        if wp_raw not in (0x00, 0x10):
            return None
        if disk_type_raw not in D88_DISK_TYPES:
            return None
        if head[0x11:0x1A] != b"\x00" * 9:
            return None
    declared_size = struct.unpack_from("<I", head, 0x1C)[0]
    if declared_size < min_hdr or declared_size > file_len:
        return None

    table_limit = min(len(head), declared_size) - 0x20
    max_slots = min(D88_MAX_TRACKS, table_limit // 4)
    seen_track = False
    for i in range(max_slots):
        if i >= max_slots:
            break
        ptr = struct.unpack_from("<I", head, 0x20 + i * 4)[0]
        if ptr != 0:
            if ptr < 0x20 or ptr >= declared_size:
                return None
            limit_slots = min(D88_MAX_TRACKS, (ptr - 0x20) // 4)
            if i >= limit_slots:
                return None
            if limit_slots < max_slots:
                max_slots = limit_slots
            seen_track = True
    if strict and declared_size > D88_HEADER_MIN and not seen_track:
        return None
    return D88_DISK_TYPES[disk_type_hi]


def detect_container(file_len: int, head: bytes, suffix: str = "") -> Container:
    suf = suffix.lower()

    # --- HDD container headers with explicit magic -----------------------
    if head[:15] == NHD_SIG and len(head) >= 0x11E:
        hs, cyl = struct.unpack_from("<II", head, 0x110)
        sur, sec, ssz = struct.unpack_from("<HHH", head, 0x118)
        return Container("NHD (T98-Next)", hs, ssz, sur, sec, cyl)
    if head[:5] == VHD_SIG and len(head) >= 0xDC:
        ssz = struct.unpack_from("<H", head, 0x8E)[0]
        sec, sur = head[0x90], head[0x91]
        cyl = struct.unpack_from("<H", head, 0x92)[0]
        return Container("VHD (Virtual98)", 0xDC, ssz, sur, sec, cyl)

    # --- Anex86 FDI floppy container (must precede HDI for 256/512B FDD) --
    if suf == ".fdi":
        fdi = _looks_like_fdi_header(file_len, head, require_known_type=False)
        if fdi is not None:
            hs, ssz, sur, sec, cyl = fdi
            return Container("FDI (Anex86 FDD)", hs, ssz, sur, sec, cyl)
    elif suf not in (".hdi", ".d88", ".d98"):
        fdi = _looks_like_fdi_header(file_len, head, require_known_type=True)
        if fdi is not None:
            hs, ssz, sur, sec, cyl = fdi
            return Container("FDI (Anex86 FDD)", hs, ssz, sur, sec, cyl)

    # --- D88 / D98 floppy container --------------------------------------
    if suf in (".d88", ".d98"):
        media_label = _looks_like_d88_header(file_len, head, strict=False)
        if media_label is not None:
            return Container(f"D88/D98 ({media_label} FDD)", 0, 0, 0, 0, 0)
    elif suf != ".hdi":
        media_label = _looks_like_d88_header(file_len, head, strict=True)
        if media_label is not None:
            return Container(f"D88/D98 ({media_label} FDD)", 0, 0, 0, 0, 0)

    # --- Anex86 HDI / T98 THD HDD containers -----------------------------
    if len(head) >= 32 and suf not in (".fdi", ".d88", ".d98"):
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
    if file_len > THD_HEADER_SIZE and len(head) >= 2:
        cyl = struct.unpack_from("<H", head, 0)[0]
        if cyl > 0 and THD_HEADER_SIZE + cyl * 8 * 33 * SASI_SECTOR_SIZE == file_len:
            return Container("THD (T98)", THD_HEADER_SIZE, SASI_SECTOR_SIZE, 8, 33, cyl)

    # --- Raw floppy -------------------------------------------------------
    if file_len in FLOPPY_SIZES:
        return Container(f"RAW FDD ({FLOPPY_SIZES[file_len]})", 0, IDE_SECTOR_SIZE, 2, 8, 0)
    if file_len < 4 * 1024 * 1024 and file_len % 128 == 0:
        return Container("RAW FDD (unknown size)", 0, IDE_SECTOR_SIZE, 0, 0, 0)

    # --- Raw SASI (exact standard sizes only, like the emulator) ----------
    for media_type, label, sec, sur, cyl in SASI_SPECS:
        if file_len == sec * sur * cyl * SASI_SECTOR_SIZE:
            return Container(f"RAW {label}", 0, SASI_SECTOR_SIZE, sur, sec, cyl)

    # --- Raw IDE (512B/sector) --------------------------------------------
    if file_len <= HDD_MAX_BYTES and file_len % IDE_SECTOR_SIZE == 0 and file_len > 0:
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

    raise ToolError(
        f"Unsupported disk image format (size={fmt_size(file_len)}).\n"
        "Specify a *.img file created by QuteBee (FDD / SASI or IDE HDD), or an FDI / D88 / D98 / HDI / NHD / THD / VHD image."
    )


# ---------------------------------------------------------------------------
# D88 / D98 logical-sector view (in-place read/write over sector headers)
# ---------------------------------------------------------------------------


@dataclass
class D88Sector:
    c: int
    h: int
    r: int
    n: int
    density: int
    deleted: int
    status: int
    file_offset: int
    data_size: int


class D88DiskView:
    """File-like flat logical view of a single disk inside a D88/D98 file.

    Maps logical byte offsets directly to each sector's data payload inside
    the underlying file, preserving all D88/D98 headers, track tables, sector
    headers, interleave order, and any sibling disks in multi-disk images.
    """

    def __init__(
        self,
        raw_f,
        disk_index: int,
        disk_offset: int,
        declared_size: int,
        disk_name: str,
        media_label: str,
        write_protected: bool,
        tracks: list[list[D88Sector]],
    ):
        self.raw_f = raw_f
        self.disk_index = disk_index
        self.disk_offset = disk_offset
        self.declared_size = declared_size
        self.disk_name = disk_name
        self.media_label = media_label
        self.write_protected = write_protected
        self._pos = 0
        self.sector_size = 0
        self.sectors = 0
        self.surfaces = 0
        self.cylinders = 0
        self.lba_map: dict[int, D88Sector] = {}
        self.virtual_size = 0
        self._build_lba_map(tracks)

    @staticmethod
    def _sector_rank(s: D88Sector) -> tuple[int, int, int]:
        return (1 if s.deleted == 0 else 0, 1 if (s.density & 0x40) == 0 else 0, 1 if s.status == 0 else 0)

    def _pick_track_sectors(self, secs: list[D88Sector], expected_size: Optional[int] = None) -> dict[int, D88Sector]:
        chosen: dict[int, D88Sector] = {}
        for s in secs:
            if s.r == 0 or s.data_size == 0:
                continue
            if expected_size is not None and s.data_size != expected_size:
                continue
            prev = chosen.get(s.r)
            if prev is None or self._sector_rank(s) > self._sector_rank(prev):
                chosen[s.r] = s
        return chosen

    def _build_lba_map(self, tracks: list[list[D88Sector]]) -> None:
        t0 = self._pick_track_sectors(tracks[0]) if tracks else {}
        boot_sec = t0.get(1)
        if boot_sec is None:
            return
        ssz = boot_sec.data_size
        t0_same = self._pick_track_sectors(tracks[0], expected_size=ssz)
        if not t0_same:
            return
        spt = max(t0_same.keys())
        non_empty = [t for t, secs in enumerate(tracks) if secs]
        if not non_empty:
            return
        has_odd = any(t & 1 for t in non_empty)
        if has_odd:
            surfaces = 2
            track_step = 1
            max_t = non_empty[-1]
            cylinders = (max_t // 2) + 1
            num_logical_tracks = cylinders * 2
        elif len(non_empty) > 1:
            surfaces = 1
            track_step = 2
            max_t = non_empty[-1]
            cylinders = (max_t // 2) + 1
            num_logical_tracks = cylinders
        else:
            surfaces = 1
            track_step = 1
            cylinders = 1
            num_logical_tracks = 1

        lba_map: dict[int, D88Sector] = {}
        for lt in range(num_logical_tracks):
            pt = lt * track_step
            if pt >= len(tracks) or not tracks[pt]:
                continue
            tmap = self._pick_track_sectors(tracks[pt], expected_size=ssz)
            for r in range(1, spt + 1):
                sec = tmap.get(r)
                if sec is not None:
                    lba_map[lt * spt + (r - 1)] = sec

        self.sector_size = ssz
        self.sectors = spt
        self.surfaces = surfaces
        self.cylinders = cylinders
        self.lba_map = lba_map
        self.virtual_size = num_logical_tracks * spt * ssz

    def seek(self, offset: int, whence: int = os.SEEK_SET) -> int:
        if whence == os.SEEK_SET:
            new_pos = offset
        elif whence == os.SEEK_CUR:
            new_pos = self._pos + offset
        elif whence == os.SEEK_END:
            new_pos = self.virtual_size + offset
        else:
            raise ValueError(f"invalid whence: {whence}")
        if new_pos < 0:
            raise ValueError("negative seek position")
        self._pos = new_pos
        return self._pos

    def tell(self) -> int:
        return self._pos

    def read(self, size: int = -1) -> bytes:
        if self.sector_size == 0 or self.virtual_size == 0:
            return b""
        if size < 0:
            size = max(0, self.virtual_size - self._pos)
        if size == 0 or self._pos >= self.virtual_size:
            return b""
        end = min(self._pos + size, self.virtual_size)
        out = bytearray()
        while self._pos < end:
            lba = self._pos // self.sector_size
            intra = self._pos % self.sector_size
            take = min(end - self._pos, self.sector_size - intra)
            sec = self.lba_map.get(lba)
            if sec is not None:
                self.raw_f.seek(sec.file_offset + intra)
                chunk = self.raw_f.read(take)
                if len(chunk) < take:
                    chunk = chunk + b"\x00" * (take - len(chunk))
            else:
                chunk = b"\x00" * take
            out += chunk
            self._pos += take
        return bytes(out)

    def write(self, data) -> int:
        if not self.writable():
            raise ToolError("This D88/D98 disk is not writable (write-protected or opened read-only)")
        mv = memoryview(data).cast("B")
        total = len(mv)
        if total == 0:
            return 0
        if self.sector_size == 0 or self._pos + total > self.virtual_size:
            raise ToolError("Attempted to write past the end of D88/D98 disk image")
        first_lba = self._pos // self.sector_size
        last_lba = (self._pos + total - 1) // self.sector_size
        for lba in range(first_lba, last_lba + 1):
            if lba not in self.lba_map:
                trk = lba // self.sectors
                sec_r = (lba % self.sectors) + 1
                raise ToolError(
                    f"Cannot write to unformatted sector in D88/D98 image (track={trk}, R={sec_r})"
                )
        written = 0
        while written < total:
            lba = self._pos // self.sector_size
            intra = self._pos % self.sector_size
            take = min(total - written, self.sector_size - intra)
            sec = self.lba_map[lba]
            self.raw_f.seek(sec.file_offset + intra)
            self.raw_f.write(mv[written : written + take])
            self._pos += take
            written += take
        return total

    def writable(self) -> bool:
        return self.raw_f.writable() and not self.write_protected

    def flush(self) -> None:
        self.raw_f.flush()

    def fileno(self) -> int:
        return self.raw_f.fileno()

    def close(self) -> None:
        self.raw_f.close()


def _parse_d88_disks(f, file_len: int, suffix: str) -> list[D88DiskView]:
    """Parse one or more concatenated D88/D98 disks from an open file."""
    strict = suffix.lower() not in (".d88", ".d98")
    min_hdr = D88_HEADER_MIN if strict else 0x20
    disks: list[D88DiskView] = []
    pos = 0
    disk_idx = 0
    while pos + min_hdr <= file_len:
        f.seek(pos)
        hdr32 = f.read(0x20)
        if len(hdr32) < 0x20:
            break
        disk_name = sjis_decode(hdr32[0:17].split(b"\x00", 1)[0]).rstrip(" ")
        wp_raw = hdr32[0x1A]
        disk_type_raw = hdr32[0x1B]
        disk_type_hi = disk_type_raw & 0xF0
        if disk_type_hi not in D88_DISK_TYPES:
            break
        if strict and (
            wp_raw not in (0x00, 0x10)
            or disk_type_raw not in D88_DISK_TYPES
            or hdr32[0x11:0x1A] != b"\x00" * 9
        ):
            break
        declared_size = struct.unpack_from("<I", hdr32, 0x1C)[0]
        if declared_size < min_hdr or pos + declared_size > file_len:
            break

        table_len = min(D88_MAX_TRACKS * 4, declared_size - 0x20)
        table_bytes = f.read(table_len)
        max_slots = min(D88_MAX_TRACKS, len(table_bytes) // 4)
        track_offsets = [0] * D88_MAX_TRACKS
        valid_table = True
        for i in range(max_slots):
            if i >= max_slots:
                break
            ptr = struct.unpack_from("<I", table_bytes, i * 4)[0]
            if ptr != 0:
                if ptr < 0x20 or ptr >= declared_size:
                    valid_table = False
                    break
                limit_slots = min(D88_MAX_TRACKS, (ptr - 0x20) // 4)
                if i >= limit_slots:
                    valid_table = False
                    break
                if limit_slots < max_slots:
                    max_slots = limit_slots
            track_offsets[i] = ptr
        if not valid_table:
            break

        tracks: list[list[D88Sector]] = [[] for _ in range(D88_MAX_TRACKS)]
        non_zero = [o for o in track_offsets if o != 0]
        for t in range(D88_MAX_TRACKS):
            start = track_offsets[t]
            if start == 0:
                continue
            end = declared_size
            for other in non_zero:
                if start < other < end:
                    end = other
            cur = start
            sec_idx = 0
            while cur + D88_SEC_HEADER_SIZE <= end and sec_idx < 64:
                f.seek(pos + cur)
                sh = f.read(D88_SEC_HEADER_SIZE)
                if len(sh) < D88_SEC_HEADER_SIZE:
                    break
                c, h, r, n = sh[0], sh[1], sh[2], sh[3]
                num_sectors = struct.unpack_from("<H", sh, 4)[0]
                density, deleted, status = sh[6], sh[7], sh[8]
                data_size = struct.unpack_from("<H", sh, 14)[0]
                data_offset = cur + D88_SEC_HEADER_SIZE
                if data_offset + data_size > end:
                    break
                tracks[t].append(
                    D88Sector(c, h, r, n, density, deleted, status, pos + data_offset, data_size)
                )
                cur = data_offset + data_size
                sec_idx += 1
                if num_sectors > 0 and sec_idx >= num_sectors:
                    break

        disks.append(
            D88DiskView(
                raw_f=f,
                disk_index=disk_idx,
                disk_offset=pos,
                declared_size=declared_size,
                disk_name=disk_name,
                media_label=D88_DISK_TYPES[disk_type_hi],
                write_protected=bool(wp_raw & 0x10),
                tracks=tracks,
            )
        )
        pos += declared_size
        disk_idx += 1

    if strict and pos != file_len:
        return []
    return disks


# ---------------------------------------------------------------------------
# Partition table (PC-98 system partition table, located in physical sector 1)
# ---------------------------------------------------------------------------


@dataclass
class PartitionEntry:
    index: int
    mid: int
    sid: int
    name: str
    cyl: int
    head: int
    sct: int

    @property
    def used(self) -> bool:
        return self.mid != 0 or self.name.strip("\x00 ") != ""


def parse_partition_table(f, cont: Container) -> list[PartitionEntry]:
    """Best-effort parse of the PC-98 partition table (display hints only).

    Observed layout (written by MS-DOS 3.30/5.00 FDISK, verified against real
    images): 32-byte entries starting at physical sector 1, offset 0.
    +0 mid, +1 sid, +4 ipl CHS, +8 start sector/head, +10 start cylinder
    (16-bit little-endian in real images), +16 name (16 bytes, Shift-JIS).
    Start cylinder is cross-checked against an FAT scan later, so an
    endianness misinterpretation cannot produce a wrong volume list.
    """
    entries: list[PartitionEntry] = []
    f.seek(cont.body_offset + cont.sector_size)
    buf = f.read(cont.sector_size * 2)  # sector 1 (+2 for 256B-sector media)
    max_entries = min(16, len(buf) // DIR_ENTRY_SIZE)
    for i in range(max_entries):
        e = buf[i * 32 : (i + 1) * 32]
        if len(e) < 32:
            break
        mid, sid = e[0], e[1]
        cyl_le = struct.unpack_from("<H", e, 10)[0]
        cyl_be = struct.unpack_from(">H", e, 10)[0]
        # pick the interpretation that keeps CHS inside the disk geometry
        cyl = cyl_le
        if cont.cylinders and cyl_le >= cont.cylinders and cyl_be < cont.cylinders:
            cyl = cyl_be
        name = sjis_decode(e[16:32]).rstrip("\x00 ")
        entries.append(PartitionEntry(i, mid, sid, name, cyl, e[9], e[8]))
    return entries


# ---------------------------------------------------------------------------
# FAT volume
# ---------------------------------------------------------------------------


class ToolError(Exception):
    pass


class NoVolumeError(ToolError):
    pass


@dataclass
class DirEntry:
    name: str  # decoded "BASE.EXT" or "BASE"
    raw_name: bytes  # 11 bytes as stored
    attr: int
    cluster: int
    size: int
    mtime: str
    index: int  # entry slot index within its directory
    dir_cluster: Optional[int]  # None for root directory

    @property
    def is_dir(self) -> bool:
        return bool(self.attr & ATTR_DIRECTORY)


class Volume:
    """A single FAT12/FAT16 volume inside the image (BPB-driven)."""

    def __init__(self, f, path: str, cont: Container, base: int):
        self.f = f
        self.image_path = path
        self.cont = cont
        self.base = base
        f.seek(base)
        boot = f.read(0x40)
        if len(boot) < 0x40 or boot[0] not in (0xEB, 0xE9):
            raise NoVolumeError("no FAT boot sector")
        (self.bytes_per_sector,) = struct.unpack_from("<H", boot, 0x0B)
        self.sectors_per_cluster = boot[0x0D]
        (self.reserved_sectors,) = struct.unpack_from("<H", boot, 0x0E)
        self.fat_count = boot[0x10]
        (self.root_entries,) = struct.unpack_from("<H", boot, 0x11)
        (self.total_sectors16,) = struct.unpack_from("<H", boot, 0x13)
        self.media = boot[0x15]
        (self.sectors_per_fat,) = struct.unpack_from("<H", boot, 0x16)
        (self.total_sectors32,) = struct.unpack_from("<I", boot, 0x20)
        self.oem = boot[3:11]
        if not self._bpb_sane():
            raise NoVolumeError("invalid BPB")
        self.total_sectors = self.total_sectors16 or self.total_sectors32
        self.root_dir_sectors = (self.root_entries * DIR_ENTRY_SIZE + self.bytes_per_sector - 1) // self.bytes_per_sector
        self.first_fat_sector = self.reserved_sectors
        self.first_data_sector = self.reserved_sectors + self.fat_count * self.sectors_per_fat + self.root_dir_sectors
        data_sectors = self.total_sectors - self.first_data_sector
        self.cluster_count = data_sectors // self.sectors_per_cluster
        if self.cluster_count < 1:
            raise NoVolumeError("no data area")
        self.fat_type = "FAT12" if self.cluster_count < 4085 else "FAT16"
        self.eof_marker = 0xFFF if self.fat_type == "FAT12" else 0xFFFF
        self.fat_offset = self.base + self.first_fat_sector * self.bytes_per_sector
        self.fat = self._read_fat()
        if not self._fat_media_ok():
            raise NoVolumeError("FAT media byte mismatch")
        self.volume_end = self.base + self.total_sectors * self.bytes_per_sector

    # -- validation -------------------------------------------------------

    def _bpb_sane(self) -> bool:
        return (
            self.bytes_per_sector in (128, 256, 512, 1024, 2048, 4096)
            and self.sectors_per_cluster in (1, 2, 4, 8, 16, 32, 64, 128)
            and 1 <= self.reserved_sectors <= 64
            and self.fat_count in (1, 2)
            and self.root_entries % 16 == 0
            and self.sectors_per_fat >= 1
            and (self.total_sectors16 > 0 or self.total_sectors32 > 0)
            and self.media & 0xF0 == 0xF0
        )

    def _fat_media_ok(self) -> bool:
        # PC-98 MS-DOS quirk: the FAT[0] media byte does not always match the
        # BPB media byte (e.g. FAT[0]=0xFE with BPB media=0xF8 on MS-DOS 5.00
        # HDD partitions).  Only require both to be 0xF0-family descriptors.
        if self.fat_type == "FAT12":
            v0 = self._fat12_get(0)
        else:
            v0 = self._fat16_get(0)
        return (v0 & 0xF0) == 0xF0 and (self.media & 0xF0) == 0xF0

    # -- raw sector / FAT access ------------------------------------------

    def read_logical_sectors(self, start: int, count: int) -> bytes:
        off = self.base + start * self.bytes_per_sector
        self.f.seek(off)
        return self.f.read(count * self.bytes_per_sector)

    def write_logical_sectors(self, start: int, data: bytes) -> None:
        if len(data) % self.bytes_per_sector:
            raise ToolError("internal error: unaligned sector write")
        self.f.seek(self.base + start * self.bytes_per_sector)
        self.f.write(data)

    def _read_fat(self) -> bytearray:
        # read only the first FAT (mutable: updated on cluster allocation)
        self.f.seek(self.base + self.first_fat_sector * self.bytes_per_sector)
        return bytearray(self.f.read(self.sectors_per_fat * self.bytes_per_sector))

    def _fat12_get(self, i: int) -> int:
        off = i * 3 // 2
        if off + 1 >= len(self.fat):
            return self.eof_marker
        w = self.fat[off] | (self.fat[off + 1] << 8)
        return (w >> 4) & 0x0FFF if i & 1 else w & 0x0FFF

    def _fat16_get(self, i: int) -> int:
        off = i * 2
        if off + 1 >= len(self.fat):
            return self.eof_marker
        return self.fat[off] | (self.fat[off + 1] << 8)

    def fat_get(self, i: int) -> int:
        return self._fat12_get(i) if self.fat_type == "FAT12" else self._fat16_get(i)

    def _fat_set(self, i: int, value: int) -> None:
        """Update in-memory first FAT and schedule write of both FAT copies."""
        if self.fat_type == "FAT12":
            off = i * 3 // 2
            if off + 1 >= len(self.fat):
                raise ToolError("FAT cluster index out of range")
            if i & 1:
                self.fat[off] = (self.fat[off] & 0x0F) | ((value & 0x0F) << 4)
                self.fat[off + 1] = (value >> 4) & 0xFF
            else:
                self.fat[off] = value & 0xFF
                self.fat[off + 1] = (self.fat[off + 1] & 0xF0) | ((value >> 8) & 0x0F)
        else:
            struct.pack_into("<H", self.fat, i * 2, value)
        self._fat_dirty = True

    _fat_dirty = False

    def flush_fat(self) -> None:
        if not self._fat_dirty:
            return
        for k in range(self.fat_count):
            start = self.first_fat_sector + k * self.sectors_per_fat
            self.write_logical_sectors(start, self.fat)
        self._fat_dirty = False

    def chain(self, first_cluster: int) -> Iterator[int]:
        eof_min = 0xFF8 if self.fat_type == "FAT12" else 0xFFF8
        c = first_cluster
        seen: set[int] = set()
        while 2 <= c < 2 + self.cluster_count:
            if c in seen:
                raise ToolError("FAT cluster chain contains a loop (image may be corrupted)")
            seen.add(c)
            yield c
            c = self.fat_get(c)
        if c != 0x0000 and not (eof_min <= c <= 0xFFFF):
            raise ToolError(f"FAT cluster chain terminates with an invalid value (0x{c:03X})")

    # -- cluster / free space ----------------------------------------------

    def cluster_offset(self, cluster: int) -> int:
        """Byte offset of a cluster's first sector inside the image."""
        return self.base + (self.first_data_sector + (cluster - 2) * self.sectors_per_cluster) * self.bytes_per_sector

    def read_clusters(self, first_cluster: int, size: int) -> bytes:
        out = bytearray()
        csz = self.sectors_per_cluster * self.bytes_per_sector
        for c in self.chain(first_cluster):
            self.f.seek(self.cluster_offset(c))
            out += self.f.read(csz)
            if len(out) >= size:
                break
        return bytes(out[:size])

    def free_clusters(self) -> int:
        free = 0
        for i in range(2, 2 + self.cluster_count):
            v = self.fat_get(i)
            if v == 0:
                free += 1
        return free

    # -- directory access ---------------------------------------------------

    def _iter_root_entries(self) -> Iterator[Optional[bytes]]:
        data = self.read_logical_sectors(
            self.reserved_sectors + self.fat_count * self.sectors_per_fat,
            self.root_dir_sectors,
        )
        for i in range(self.root_entries):
            yield data[i * DIR_ENTRY_SIZE : (i + 1) * DIR_ENTRY_SIZE]

    def _iter_dir_cluster_entries(self, cluster: int) -> Iterator[Optional[bytes]]:
        csz = self.sectors_per_cluster * self.bytes_per_sector
        for c in self.chain(cluster):
            self.f.seek(self.cluster_offset(c))
            data = self.f.read(csz)
            for i in range(len(data) // DIR_ENTRY_SIZE):
                yield data[i * DIR_ENTRY_SIZE : (i + 1) * DIR_ENTRY_SIZE]

    def iter_entries(self, dir_cluster: Optional[int]) -> Iterator[DirEntry]:
        raw_iter = (
            self._iter_dir_cluster_entries(dir_cluster) if dir_cluster is not None else self._iter_root_entries()
        )
        idx = 0
        for raw in raw_iter:
            if raw is None:
                break
            idx += 1
            first = raw[0]
            if first == 0x00:
                break  # end-of-directory marker
            if first == 0x2E:
                continue  # "." / ".." dot entries
            if first == 0xE5 or raw[11] == ATTR_VFAT or raw[11] & ATTR_VOLUME:
                continue
            raw_base = (b"\xe5" + raw[1:8]) if first == 0x05 else raw[0:8]
            base = sjis_decode(raw_base).rstrip("\x00 ")
            ext = sjis_decode(raw[8:11]).rstrip("\x00 ")
            name = f"{base}.{ext}" if ext else base
            cluster = raw[26] | (raw[27] << 8)
            size = struct.unpack_from("<I", raw, 28)[0]
            date, time_ = struct.unpack_from("<H", raw, 24)[0], struct.unpack_from("<H", raw, 22)[0]
            yield DirEntry(name, bytes(raw[0:11]), raw[11], cluster, size, dos_time_to_dt(date, time_), idx - 1, dir_cluster)

    def list_dir(self, dir_cluster: Optional[int]) -> list[DirEntry]:
        return list(self.iter_entries(dir_cluster))

    def volume_label(self) -> str:
        if self.root_entries == 0:
            return ""
        data = self.read_logical_sectors(
            self.reserved_sectors + self.fat_count * self.sectors_per_fat,
            self.root_dir_sectors,
        )
        for i in range(self.root_entries):
            raw = data[i * DIR_ENTRY_SIZE : (i + 1) * DIR_ENTRY_SIZE]
            if raw[0] == 0x00:
                break
            if raw[11] & ATTR_VOLUME and raw[11] != ATTR_VFAT and raw[0] != 0xE5:
                return sjis_decode(raw[0:11]).rstrip("\x00 ")
        return ""

    def _find_component(self, entries: list[DirEntry], component: str) -> Optional[DirEntry]:
        want = self._normalize_component(component)
        for e in entries:
            if self._normalize_component(e.name) == want:
                return e
        return None

    @staticmethod
    def _normalize_component(name: str) -> str:
        return name.upper().replace("/", "\\")

    def resolve(self, guest_path: str) -> Optional[DirEntry]:
        """Case-insensitive path lookup; '' or '/' means the root directory."""
        parts = [p for p in guest_path.replace("\\", "/").split("/") if p not in ("", ".")]
        if not parts:
            return None
        current: Optional[DirEntry] = None
        entries = self.list_dir(None)
        for part in parts[:-1]:
            e = self._find_component(entries, part)
            if e is None:
                raise ToolError(f"Directory not found: {part}")
            if not e.is_dir:
                raise ToolError(f"Path component is not a directory: {part}")
            current = e
            entries = self.list_dir(e.cluster)
        e = self._find_component(entries, parts[-1])
        if e is None:
            return None
        if current is not None:
            e.dir_cluster = current.cluster
        return e

    # -- writing -------------------------------------------------------------

    def _alloc_clusters(self, count: int) -> list[int]:
        if count <= 0:
            return []
        free = self.free_clusters()
        if count > free:
            raise ToolError(
                f"Not enough free clusters (need {count}, free {free} clusters / {fmt_size(free * self.sectors_per_cluster * self.bytes_per_sector)})"
            )
        clusters: list[int] = []
        for i in range(2, 2 + self.cluster_count):
            if self.fat_get(i) == 0:
                clusters.append(i)
                if len(clusters) == count:
                    break
        return clusters

    def _write_file_data(self, clusters: list[int], data: bytes) -> None:
        csz = self.sectors_per_cluster * self.bytes_per_sector
        for i, c in enumerate(clusters):
            chunk = data[i * csz : (i + 1) * csz]
            if len(chunk) < csz:
                chunk = chunk + b"\x00" * (csz - len(chunk))
            self.f.seek(self.cluster_offset(c))
            self.f.write(chunk)

    def _link_chain(self, clusters: list[int]) -> None:
        for i, c in enumerate(clusters):
            nxt = clusters[i + 1] if i + 1 < len(clusters) else self.eof_marker
            self._fat_set(c, nxt)

    def _free_chain(self, first_cluster: int) -> None:
        for c in list(self.chain(first_cluster)):
            self._fat_set(c, 0)

    def _free_dir_slot(self, dir_cluster: Optional[int]):
        """Find a free directory slot.  Returns a writer callable."""
        if dir_cluster is None:
            start_sector = self.reserved_sectors + self.fat_count * self.sectors_per_fat
            total_entries = self.root_entries
        else:
            chain_sectors = list(self.chain(dir_cluster))
            total_entries = (
                len(chain_sectors) * self.sectors_per_cluster * self.bytes_per_sector // DIR_ENTRY_SIZE
            )

        def slot_offset(idx: int) -> int:
            if dir_cluster is None:
                return self.base + start_sector * self.bytes_per_sector + idx * DIR_ENTRY_SIZE
            csz = self.sectors_per_cluster * self.bytes_per_sector
            c = chain_sectors[idx * DIR_ENTRY_SIZE // csz]
            within = idx * DIR_ENTRY_SIZE % csz
            return self.cluster_offset(c) + within

        # prefer never-used slots (0x00), then deleted (0xE5)
        chosen: Optional[int] = None
        for scan in (0x00, 0xE5):
            for idx in range(total_entries):
                self.f.seek(slot_offset(idx))
                b = self.f.read(1)
                if b and b[0] == scan:
                    chosen = idx
                    break
            if chosen is not None:
                break
        if chosen is None:
            raise ToolError("Directory entries are full (no free slots available)")

        def writer(entry_bytes: bytes) -> None:
            self.f.seek(slot_offset(chosen))
            self.f.write(entry_bytes)

        return writer

    def _make_entry_bytes(self, name83: str, attr: int, first_cluster: int, size: int) -> bytes:
        base, _, ext = name83.partition(".")
        raw = bytearray(
            sjis_encode(base.upper())[:8].ljust(8) + sjis_encode(ext.upper())[:3].ljust(3)
        )
        if raw[0] == 0xE5:
            raw[0] = 0x05
        now = datetime.datetime.now()
        d, t = dt_to_dos_time(now)
        entry = bytearray(DIR_ENTRY_SIZE)
        entry[0:11] = raw
        entry[11] = attr
        struct.pack_into("<H", entry, 22, t)
        struct.pack_into("<H", entry, 24, d)
        entry[26] = first_cluster & 0xFF
        entry[27] = (first_cluster >> 8) & 0xFF
        struct.pack_into("<I", entry, 28, size)
        return bytes(entry)

    @staticmethod
    def sanitize_name(name: str) -> str:
        """Convert a host file name to an 8.3 upper-case DOS name."""
        name = name.replace("/", ".").replace("\\", ".")
        base, _, ext = name.rpartition(".")
        if not base:
            base, ext = ext, ""
        bad = set('\\"*+:;<=>?| \t')
        base = "".join("_" if (ord(c) < 0x20 or c in bad) else c for c in base).upper()
        ext = "".join("_" if (ord(c) < 0x20 or c in bad) else c for c in ext).upper()
        if not base:
            base = "NONAME"
        return f"{base[:8]}.{ext[:3]}" if ext else base[:8]

    def _unique_name(self, dir_cluster: Optional[int], name83: str) -> str:
        entries = {self._normalize_component(e.name) for e in self.list_dir(dir_cluster)}
        if self._normalize_component(name83) not in entries:
            return name83
        base, _, ext = name83.partition(".")
        ext_part = f".{ext}" if ext else ""
        for n in range(1, 10000):
            stem = base[: 8 - 1 - len(str(n))] + "~" + str(n)
            cand = f"{stem}{ext_part}"
            if self._normalize_component(cand) not in entries:
                return cand
        raise ToolError(f"Too many files with the same name to generate a unique rename: {name83}")

    def ensure_subdir(self, parent_cluster: Optional[int], part: str) -> tuple[DirEntry, bool]:
        """Ensure a single child directory exists under parent_cluster. Returns (entry, created)."""
        entries = self.list_dir(parent_cluster)
        sanitized = self.sanitize_name(part)
        existing = self._find_component(entries, part) or self._find_component(entries, sanitized)
        if existing:
            if not existing.is_dir:
                raise ToolError(f"Cannot create directory because a file with the same name exists: {part}")
            return existing, False

        name83 = self._unique_name(parent_cluster, sanitized)
        clusters = self._alloc_clusters(1)
        self._link_chain(clusters)
        cluster_no = clusters[0]
        parent_no = parent_cluster or 0
        now = datetime.datetime.now()
        d, t = dt_to_dos_time(now)
        dot = bytearray(DIR_ENTRY_SIZE)
        dot[0:11] = b".          "
        dot[11] = ATTR_DIRECTORY
        dot[26], dot[27] = cluster_no & 0xFF, cluster_no >> 8
        struct.pack_into("<H", dot, 22, t)
        struct.pack_into("<H", dot, 24, d)
        dotdot = bytearray(DIR_ENTRY_SIZE)
        dotdot[0:11] = b"..         "
        dotdot[11] = ATTR_DIRECTORY
        dotdot[26], dotdot[27] = parent_no & 0xFF, parent_no >> 8
        struct.pack_into("<H", dotdot, 22, t)
        struct.pack_into("<H", dotdot, 24, d)
        csize = self.sectors_per_cluster * self.bytes_per_sector
        block = bytes(dot) + bytes(dotdot) + b"\x00" * (csize - 2 * DIR_ENTRY_SIZE)
        self._write_file_data(clusters, block)
        # flush the FAT before writing the entry: an aborted run then
        # leaves at most an orphaned cluster, never a dangling entry
        self.flush_fat()
        writer = self._free_dir_slot(parent_cluster)
        writer(self._make_entry_bytes(name83, ATTR_DIRECTORY, cluster_no, 0))
        created_entry = self._find_component(self.list_dir(parent_cluster), name83)
        if created_entry is None:
            raise ToolError(f"Failed to read back created directory entry: {name83}")
        return created_entry, True

    def mkdir(self, guest_path: str, exist_ok: bool = False) -> DirEntry:
        """Create a directory (including intermediate components). Returns leaf DirEntry."""
        parts = [p for p in guest_path.replace("\\", "/").split("/") if p not in ("", ".")]
        if not parts:
            raise ToolError("Directory name is empty")
        parent_cluster: Optional[int] = None
        last_entry: Optional[DirEntry] = None
        created_any = False
        for part in parts:
            entry, created = self.ensure_subdir(parent_cluster, part)
            parent_cluster = entry.cluster
            last_entry = entry
            created_any = created_any or created
        if not created_any and not exist_ok:
            raise ToolError(f"Already exists: {guest_path}")
        assert last_entry is not None
        return last_entry


    def put_file(self, dir_cluster: Optional[int], name83: str, data: bytes, force: bool = False) -> tuple[str, bool]:
        """Write a file into dir_cluster.  Returns (final name, overwritten)."""
        existing = self._find_component(self.list_dir(dir_cluster), name83)
        if existing and existing.is_dir:
            raise ToolError(f"A directory with the same name already exists on the guest: {name83}")
        if existing and not force:
            raise ToolError(
                f"A file with the same name already exists on the guest: {name83}  (use -f to overwrite, or -n to specify another name)"
            )
        csz = self.sectors_per_cluster * self.bytes_per_sector
        need = (len(data) + csz - 1) // csz
        reclaimable = (
            sum(1 for _ in self.chain(existing.cluster))
            if (existing and existing.cluster >= 2)
            else 0
        )
        avail = self.free_clusters() + reclaimable
        if need > avail:
            raise ToolError(
                f"Not enough free clusters (need {need}, free {avail} clusters / {fmt_size(avail * csz)})"
            )
        if existing:
            self._free_chain(existing.cluster)
        clusters = self._alloc_clusters(need)
        self._link_chain(clusters)
        self._write_file_data(clusters, data)
        # flush the FAT before touching the directory entry: an aborted run
        # then leaves at most orphaned clusters, never a dangling entry
        self.flush_fat()
        if existing:
            # reuse the old directory slot for the rewritten file
            writer = self._reuse_slot(existing)
            overwritten = True
        else:
            name83 = self._unique_name(dir_cluster, name83)
            writer = self._free_dir_slot(dir_cluster)
            overwritten = False
        writer(self._make_entry_bytes(name83, ATTR_ARCHIVE, clusters[0] if clusters else 0, len(data)))
        return name83, overwritten

    def _reuse_slot(self, entry: DirEntry):
        """Return a writer that overwrites the existing entry's slot."""
        if entry.dir_cluster is None:
            start_sector = self.reserved_sectors + self.fat_count * self.sectors_per_fat

            def writer(entry_bytes: bytes) -> None:
                self.f.seek(self.base + start_sector * self.bytes_per_sector + entry.index * DIR_ENTRY_SIZE)
                self.f.write(entry_bytes)

            return writer
        csz = self.sectors_per_cluster * self.bytes_per_sector
        chain_sectors = list(self.chain(entry.dir_cluster))
        per_cluster_entries = csz // DIR_ENTRY_SIZE
        c = chain_sectors[entry.index // per_cluster_entries]
        within = entry.index % per_cluster_entries

        def writer2(entry_bytes: bytes) -> None:
            self.f.seek(self.cluster_offset(c) + within * DIR_ENTRY_SIZE)
            self.f.write(entry_bytes)

        return writer2

    # -- deleting ------------------------------------------------------------

    def delete(self, guest_path: str) -> None:
        e = self.resolve(guest_path)
        if e is None:
            raise ToolError(f"File not found: {guest_path}")
        if e.is_dir:
            if self.list_dir(e.cluster):
                raise ToolError("Directory is not empty")
        if e.cluster >= 2:
            self._free_chain(e.cluster)
            self.flush_fat()
        writer = self._reuse_slot(e)
        writer(b"\xe5" + b"\x00" * 31)


# ---------------------------------------------------------------------------
# Image level: container + volume discovery
# ---------------------------------------------------------------------------


@dataclass
class VolumeInfo:
    volume: Volume
    offset: int
    part_index: Optional[int]
    part_name: str
    part_mid: int
    disk_desc: str = ""


def open_image(path: str) -> tuple[object, Container, int, list[VolumeInfo], list[PartitionEntry]]:
    """Open image, detect container, find all valid FAT volumes."""
    try:
        file_len = os.path.getsize(path)
    except OSError as e:
        raise ToolError(f"Cannot open image: {e}")
    if file_len == 0:
        raise ToolError("Image size is 0 bytes. Please verify that it was created properly in QuteBee.")
    f = open(path, "r+b" if os.access(path, os.W_OK) else "rb")
    head = f.read(4096)
    suffix = os.path.splitext(path)[1]
    try:
        cont = detect_container(file_len, head, suffix)
    except ToolError:
        f.close()
        raise

    def try_volume(base: int, io_obj=f, max_len: int = file_len) -> Optional[Volume]:
        vol = None
        try:
            vol = Volume(io_obj, path, cont, base)
        except NoVolumeError:
            return None
        if vol.volume_end > max_len:
            return None  # volume claims more space than the image provides
        return vol

    volumes: list[VolumeInfo] = []
    parts: list[PartitionEntry] = []

    if cont.label.startswith("D88/D98"):
        disks = _parse_d88_disks(f, file_len, suffix)
        if not disks:
            f.close()
            raise ToolError("Failed to parse D88/D98 header (image may be corrupted)")
        if len(disks) == 1:
            d0 = disks[0]
            cont = Container(
                f"D88/D98 ({d0.media_label} FDD)",
                0,
                d0.sector_size,
                d0.surfaces,
                d0.sectors,
                d0.cylinders,
            )
        else:
            cont = Container(f"D88/D98 ({len(disks)} disks FDD)", 0, 0, 0, 0, 0)
        for disk in disks:
            if disk.virtual_size == 0:
                continue
            vol = try_volume(0, io_obj=disk, max_len=disk.virtual_size)
            if vol is None:
                continue
            tags = [disk.media_label]
            if disk.cylinders:
                tags.append(f"C{disk.cylinders}xH{disk.surfaces}xS{disk.sectors}x{disk.sector_size}B")
            if disk.write_protected:
                tags.append("write-protected")
            name_part = f"{disk.disk_name!r} " if disk.disk_name else ""
            if len(disks) > 1:
                disk_desc = f"Disk {disk.disk_index} {name_part}({', '.join(tags)})"
                part_label = disk.disk_name or f"Disk {disk.disk_index}"
            else:
                disk_desc = f"{name_part}({', '.join(tags)})" if (disk.disk_name or disk.write_protected) else ""
                part_label = disk.disk_name
            volumes.append(
                VolumeInfo(vol, disk.disk_offset, disk.disk_index if len(disks) > 1 else None, part_label, 0, disk_desc)
            )
        if not volumes:
            f.close()
            raise NoVolumeError(
                "No MS-DOS (FAT) volume found.\n"
                "This disk may be one of the following:\n"
                "  - A disk formatted by N88-BASIC(86) (unsupported)\n"
                "  - A disk in a game-proprietary format (unsupported)\n"
                "  - An unformatted blank image\n"
                "    (run the PC-98 MS-DOS FORMAT command inside QuteBee)"
            )
        return f, cont, file_len, volumes, parts

    is_floppy = "FDD" in cont.label

    if is_floppy:
        vol = try_volume(cont.body_offset)
        if vol is None:
            f.close()
            raise NoVolumeError(
                "No MS-DOS (FAT) volume found.\n"
                "This disk may be one of the following:\n"
                "  - A disk formatted by N88-BASIC(86) (unsupported)\n"
                "  - A disk in a game-proprietary format (unsupported)\n"
                "  - An unformatted blank image\n"
                "    (run the PC-98 MS-DOS FORMAT command inside QuteBee)"
            )
        volumes.append(VolumeInfo(vol, cont.body_offset, None, "", 0))
        return f, cont, file_len, volumes, parts

    # --- HDD: direct FAT at offset 0 (whole-disk volume) -------------------
    vol = try_volume(cont.body_offset)
    if vol is not None:
        volumes.append(VolumeInfo(vol, cont.body_offset, None, "(unpartitioned / whole disk)", 0))

    # --- PC-98 partition table ---------------------------------------------
    try:
        parts = parse_partition_table(f, cont)
    except Exception:
        parts = []

    # candidate volume offsets: partition-table CHS and every cylinder start;
    # verified by BPB validation.
    candidates: list[int] = []
    for e in parts:
        if not e.used:
            continue
        for cyl in {e.cyl}:
            for s in {max(e.sct, 1)}:
                if cont.sectors:
                    lba = (cyl * cont.surfaces + e.head) * cont.sectors + (s - 1)
                    if lba > 0:
                        candidates.append(cont.body_offset + lba * cont.sector_size)
    if cont.cylinders:
        for cyl in range(cont.cylinders):
            off = cont.body_offset + cyl * cont.cylinder_bytes
            if off < file_len:
                candidates.append(off)

    seen_offsets = {v.offset for v in volumes}
    for base in candidates:
        if base in seen_offsets:
            continue
        vol = try_volume(base)
        if vol is None:
            continue
        seen_offsets.add(base)
        pe: Optional[PartitionEntry] = None
        for e in parts:
            if e.used:
                for cyl in {e.cyl}:
                    lba = (cyl * cont.surfaces + e.head) * cont.sectors + max(e.sct, 1) - 1
                    if cont.body_offset + lba * cont.sector_size == base:
                        pe = e
        volumes.append(
            VolumeInfo(
                vol,
                base,
                pe.index if pe else None,
                pe.name if pe else "(not in table)",
                pe.mid if pe else 0,
            )
        )

    if not volumes:
        f.close()
        raise NoVolumeError(
            "No MS-DOS (FAT) volume found.\n"
            "This disk may be one of the following:\n"
            "  - A disk formatted by N88-BASIC(86) (unsupported)\n"
            "  - A blank image that has not been partitioned/formatted yet\n"
            "    (run PC-98 MS-DOS FDISK/FORMAT commands inside QuteBee)\n"
            "  - A non-FAT partition (e.g. HPFS)"
        )
    volumes.sort(key=lambda v: v.offset)
    return f, cont, file_len, volumes, parts


def pick_volume(vols: list[VolumeInfo], selector: Optional[int]) -> Volume:
    if selector is not None:
        if not (0 <= selector < len(vols)):
            raise ToolError(f"Partition number {selector} does not exist (0..{len(vols) - 1})")
        return vols[selector].volume
    if len(vols) == 1:
        return vols[0].volume
    lines = [f"Found {len(vols)} volumes. Please select one with --partition N:"]
    for i, v in enumerate(vols):
        lines.append(f"  [{i}] {v.part_name or '(unnamed)'}  {fmt_size(v.volume.total_sectors * v.volume.bytes_per_sector)}")
    raise ToolError("\n".join(lines))


# ---------------------------------------------------------------------------
# Commands
# ---------------------------------------------------------------------------


def cmd_info(args) -> int:
    f, cont, file_len, vols, parts = open_image(args.image)
    try:
        print(f"Image        : {args.image}")
        print(f"Container    : {cont.label}  ({fmt_size(file_len)})")
        if cont.cylinders:
            print(f"Geometry     : C{cont.cylinders} x H{cont.surfaces} x S{cont.sectors} x {cont.sector_size}B")
        if parts and any(e.used for e in parts):
            print("Partition Table (Sector 1):")
            for e in parts:
                if e.used:
                    print(
                        f"  [{e.index}] mid=0x{e.mid:02X} sid=0x{e.sid:02X}  start=C{e.cyl}  name={e.name!r}"
                    )
        print(f"Volumes      : {len(vols)}")
        for i, v in enumerate(vols):
            vol = v.volume
            mark = "*" if len(vols) == 1 else " "
            used_clusters = vol.cluster_count - vol.free_clusters()
            files = sum(1 for e in vol.list_dir(None) if not e.is_dir)
            dirs = sum(1 for e in vol.list_dir(None) if e.is_dir)
            print(
                f" [{i}]{mark} offset=0x{v.offset:X}  {vol.fat_type}  bps={vol.bytes_per_sector}  spc={vol.sectors_per_cluster}"
            )
            print(f"      OEM={vol.oem!r}  label={vol.volume_label()!r}  media=0x{vol.media:02X}")
            print(
                f"      size={fmt_size(vol.total_sectors * vol.bytes_per_sector)}  "
                f"used={fmt_size(used_clusters * vol.sectors_per_cluster * vol.bytes_per_sector)}  "
                f"free={fmt_size(vol.free_clusters() * vol.sectors_per_cluster * vol.bytes_per_sector)}"
            )
            print(f"      root: {files} file(s) / {dirs} dir(s)")
            if v.disk_desc:
                print(f"      disk: {v.disk_desc}")
            elif v.part_name:
                print(f"      partition name: {v.part_name!r} (mid=0x{v.part_mid:02X})")
        return 0
    finally:
        f.close()


def _volume_for(args):
    f, cont, file_len, vols, parts = open_image(args.image)
    return f, cont, vols, pick_volume(vols, args.partition)


def cmd_ls(args) -> int:
    f, cont, vols, vol = _volume_for(args)
    try:
        guest = args.path or "\\"
        target = vol.resolve(guest)
        entries: list[DirEntry]
        if target is None:
            if guest not in ("\\", "/", ""):
                raise ToolError(f"Directory not found: {guest}")
            entries = vol.list_dir(None)
        elif target.is_dir:
            entries = vol.list_dir(target.cluster)
        else:
            entries = [target]
        if args.long:
            print(f"{'Attr':<5} {'Size':>9}  {'Modified':<19}  Name")
            for e in entries:
                print(f"{attr_str(e.attr):<5} {e.size:>9}  {e.mtime}  {e.name}{'/' if e.is_dir else ''}")
        else:
            for e in entries:
                print(f"{e.name}{'/' if e.is_dir else ''}")
        return 0
    finally:
        f.close()


def cmd_tree(args) -> int:
    f, cont, vols, vol = _volume_for(args)
    try:
        rootish = (args.path or "\\") in ("\\", "/", "")
        root_entry = vol.resolve(args.path or "\\")
        if args.path and root_entry is None and not rootish:
            raise ToolError(f"Directory not found: {args.path}")
        if root_entry is not None and not root_entry.is_dir:
            raise ToolError(f"Not a directory: {args.path}")
        start_cluster = root_entry.cluster if root_entry is not None else None
        root_name = (root_entry.name if root_entry else "") or ""
        label = vol.volume_label()
        header = f"{args.image}"
        if root_name:
            header += f" :\\{root_name}"
        if label:
            header += f"  [{label}]"
        print(header)
        counts = {"files": 0, "dirs": 0, "bytes": 0}

        def walk(cluster: Optional[int], prefix: str) -> None:
            entries = vol.list_dir(cluster)
            for i, e in enumerate(entries):
                last = i == len(entries) - 1
                branch = "└─ " if last else "├─ "
                name = e.name + ("/" if e.is_dir else "")
                print(f"{prefix}{branch}{name}")
                if e.is_dir:
                    counts["dirs"] += 1
                    walk(e.cluster, prefix + ("   " if last else "│  "))
                else:
                    counts["files"] += 1
                    counts["bytes"] += e.size

        walk(start_cluster, "")
        file_word = "file" if counts["files"] == 1 else "files"
        dir_word = "directory" if counts["dirs"] == 1 else "directories"
        print(
            f"\n{counts['files']} {file_word}, {counts['dirs']} {dir_word}, total {fmt_size(counts['bytes'])}"
        )
        return 0
    finally:
        f.close()


def cmd_get(args) -> int:
    f, cont, vols, vol = _volume_for(args)
    try:
        dest = args.dest
        os.makedirs(dest, exist_ok=True)
        count = 0
        total = 0
        guests = args.paths or ["\\"]  # no guest paths: extract the whole volume
        for guest in guests:
            e = vol.resolve(guest)
            if e is None:
                if guest in ("\\", "/", ""):
                    for root_child in vol.list_dir(None):
                        fc, tb = _extract(vol, root_child, root_child.name, dest)
                        count += fc
                        total += tb
                    continue
                raise ToolError(f"Not found on guest: {guest}")

            fc, tb = _extract(vol, e, e.name, dest)
            count += fc
            total += tb
        file_word = "file" if count == 1 else "files"
        print(f"Extracted {count} {file_word} ({fmt_size(total)}) → {dest}")
        return 0
    finally:
        f.close()


def _extract(vol: Volume, entry: DirEntry, rel: str, target_base: str) -> tuple[int, int]:
    """Recursively write an entry tree to the host.  Returns (files, bytes)."""
    target = os.path.join(target_base, rel)
    if entry.is_dir:
        os.makedirs(target, exist_ok=True)
        files = bytes_total = 0
        for child in vol.list_dir(entry.cluster):
            c, b = _extract(vol, child, os.path.join(rel, child.name), target_base)
            files += c
            bytes_total += b
        return files, bytes_total
    parent = os.path.dirname(target)
    if parent:
        os.makedirs(parent, exist_ok=True)
    data = vol.read_clusters(entry.cluster, entry.size)
    with open(target, "wb") as out:
        out.write(data)
    return 1, entry.size


def _gather_files(host_path: str) -> list[tuple[str, str]]:
    """Return list of (absolute host path, relative path) to import."""
    out = []
    if os.path.isdir(host_path):
        base = host_path.rstrip(os.sep)
        for dirpath, _dirnames, filenames in os.walk(base):
            for fn in filenames:
                full = os.path.join(dirpath, fn)
                rel = os.path.relpath(full, base).replace(os.sep, "/")
                out.append((full, rel))
        if not out:
            out.append((base, ""))  # empty directory itself
    elif os.path.isfile(host_path):
        out.append((host_path, os.path.basename(host_path)))
    else:
        raise ToolError(f"Host path not found: {host_path}")
    return out


def cmd_put(args) -> int:
    f, cont, vols, vol = _volume_for(args)
    try:
        if not f.writable():
            raise ToolError(
                "Image is opened read-only (please check write permissions)"
            )
        if not vol.f.writable():
            raise ToolError(
                "This D88/D98 disk is write-protected (cannot write)"
            )
        dest_dir = args.dir or "\\"
        try:
            return _put_impl(args, f, vol, dest_dir)
        except Exception:
            # keep the on-disk FAT consistent with what was written so far
            vol.flush_fat()
            raise
    finally:
        f.close()


def _put_impl(args, f, vol: Volume, dest_dir: str) -> int:
    if args.name and (
        len(args.paths) > 1 or any(os.path.isdir(p) for p in args.paths)
    ):
        raise ToolError("-n can only be used when transferring a single file")

    dest_parts = [p for p in dest_dir.replace("\\", "/").split("/") if p not in ("", ".")]
    walk_cluster0: Optional[int] = None
    if dest_parts:
        if args.dry_run:
            cur_cluster: Optional[int] = None
            missing = False
            for part in dest_parts:
                entries = vol.list_dir(cur_cluster)
                e = vol._find_component(entries, part) or vol._find_component(
                    entries, vol.sanitize_name(part)
                )
                if e is None:
                    missing = True
                    break
                if not e.is_dir:
                    raise ToolError(f"Guest destination is not a directory: {dest_dir}")
                cur_cluster = e.cluster
            if missing:
                print(f"(dry-run) mkdir: {dest_dir}")
            else:
                walk_cluster0 = cur_cluster
        else:
            dest_entry = vol.mkdir(dest_dir, exist_ok=True)
            walk_cluster0 = dest_entry.cluster

    count = 0
    total = 0
    for host_path in args.paths:
        for full, rel in _gather_files(host_path):
            if rel == "":
                # empty source directory: create it on the guest side BEFORE open()
                dir_name = vol.sanitize_name(os.path.basename(full))
                if args.dry_run:
                    print(f"(dry-run) mkdir: {dir_name}")
                else:
                    vol.ensure_subdir(walk_cluster0, dir_name)
                count += 1
                continue
            with open(full, "rb") as fh:
                data = fh.read()
            if args.dry_run:
                name83 = (
                    vol.sanitize_name(args.name)
                    if args.name
                    else vol.sanitize_name(os.path.basename(rel))
                )
                print(f"(dry-run) {full} → {dest_dir}\\{name83}  ({fmt_size(len(data))})")
                count += 1
                total += len(data)
                continue
            # walk/create intermediate directories directly by cluster
            walk_cluster = walk_cluster0
            parts = rel.split("/")
            for comp in parts[:-1]:
                e, _ = vol.ensure_subdir(walk_cluster, comp)
                walk_cluster = e.cluster
            if args.name:
                name83 = vol.sanitize_name(args.name)
                if name83 != args.name.upper():
                    print(f"Warning: converted guest filename to 8.3 format: {args.name} → {name83}")
            else:
                name83 = vol.sanitize_name(parts[-1])
            final, overwritten = vol.put_file(walk_cluster, name83, data, force=args.force)
            note = " (overwritten)" if overwritten else ""
            print(f"{full} → {final}{note}  ({fmt_size(len(data))})")
            count += 1
            total += len(data)
    item_word = "item" if count == 1 else "items"
    if args.dry_run:
        print(f"(dry-run) Would transfer {count} {item_word} ({fmt_size(total)}) (no changes written)")
    else:
        vol.flush_fat()
        f.flush()
        os.fsync(f.fileno())
        print(
            f"Transferred {count} {item_word} ({fmt_size(total)})  "
            f"Free space remaining: {fmt_size(vol.free_clusters() * vol.sectors_per_cluster * vol.bytes_per_sector)}"
        )
    return 0


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="pc98dos_en.py",
        description="CLI file transfer tool for PC-98 MS-DOS disk images (*.img / *.fdi / *.d88 / *.d98, etc.)",
        epilog=(
            "Supported: raw FDD (2HD/2DD/1.44MB) and SASI/IDE HDD images created by QuteBee, plus FDI/D88/D98/HDI/NHD/THD/VHD.\n"
            "Disks formatted by N88-BASIC(86) or game-proprietary formats are not supported."
        ),
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    sub = p.add_subparsers(dest="command", required=True)

    def common(sp):
        sp.add_argument("image", help="disk image file (*.img / *.fdi / *.d88 / *.d98, etc.)")
        sp.add_argument("-p", "--partition", type=int, default=None, help="volume number (for multi-partition HDD or multi-disk D88/D98 images)")

    sp = sub.add_parser("info", help="show image and volume information")
    common(sp)

    sp = sub.add_parser("ls", help="list directory contents")
    common(sp)
    sp.add_argument("path", nargs="?", default="\\", help="guest path (default: root)")
    sp.add_argument("-l", "--long", action="store_true", help="long listing format")

    sp = sub.add_parser("tree", help="recursively display directory tree")
    common(sp)
    sp.add_argument("path", nargs="?", default="\\", help="starting directory (default: root)")

    sp = sub.add_parser("get", help="extract files/directories from image")
    common(sp)
    sp.add_argument("paths", nargs="*", metavar="guest", help="guest path(s) (default: entire volume)")
    sp.add_argument("-o", "--dest", default=".", help="destination directory on host")

    sp = sub.add_parser("put", help="import host files/directories into image")
    common(sp)
    sp.add_argument("paths", nargs="+", metavar="host", help="host file(s)/directory(ies) to transfer")
    sp.add_argument("-d", "--dir", default="\\", help="destination directory on guest (created if missing)")
    sp.add_argument("-n", "--name", default=None, help="target filename for single-file transfer (8.3 format)")
    sp.add_argument("-f", "--force", action="store_true", help="overwrite existing files")
    sp.add_argument("--dry-run", action="store_true", help="show planned actions without writing")
    return p


def main(argv: Optional[list[str]] = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    handlers = {
        "info": cmd_info,
        "ls": cmd_ls,
        "tree": cmd_tree,
        "get": cmd_get,
        "put": cmd_put,
    }
    try:
        return handlers[args.command](args)
    except NoVolumeError as e:
        print(f"Error: {e}", file=sys.stderr)
        return ERR_NO_VOLUME
    except ToolError as e:
        print(f"Error: {e}", file=sys.stderr)
        return 1
    except PermissionError as e:
        print(f"Error: permission denied: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("Interrupted", file=sys.stderr)
        return 130
    except BrokenPipeError:
        return 0


if __name__ == "__main__":
    sys.exit(main())
