# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import array
import ctypes
import struct
import wave
import zlib
from pathlib import Path
from typing import TYPE_CHECKING, Iterable

from .errors import QuteBeeInvalidStateError
from .types import FrameMeta

if TYPE_CHECKING:
    from .session import HeadlessSession


def _png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type)
    crc = zlib.crc32(data, crc) & 0xFFFF_FFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def encode_png_rgba(width: int, height: int, rgba_bytes: bytes | bytearray | memoryview) -> bytes:
    """Encodes tightly packed RGBA8888 bytes into a standard PNG byte string using stdlib `zlib`."""
    expected = width * height * 4
    mv = memoryview(rgba_bytes)
    if len(mv) != expected:
        raise ValueError(f"RGBA buffer length mismatch: expected {expected}, got {len(mv)}")
    row_bytes = width * 4
    raw = bytearray(height * (1 + row_bytes))
    dst = 0
    for y in range(height):
        raw[dst] = 0  # Filter type 0 (None)
        dst += 1
        src = y * row_bytes
        raw[dst : dst + row_bytes] = mv[src : src + row_bytes]
        dst += row_bytes

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)  # 8-bit RGBA
    idat = zlib.compress(bytes(raw), level=6)
    return (
        b"\x89PNG\r\n\x1a\n"
        + _png_chunk(b"IHDR", ihdr)
        + _png_chunk(b"IDAT", idat)
        + _png_chunk(b"IEND", b"")
    )


def write_png_rgba(
    path: str | Path,
    width: int,
    height: int,
    rgba_bytes: bytes | bytearray | memoryview,
) -> Path:
    """Writes RGBA8888 pixels to a PNG file (uses Pillow if installed, otherwise stdlib zlib)."""
    out_path = Path(path)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        from PIL import Image  # type: ignore[import-not-found]

        img = Image.frombytes("RGBA", (width, height), bytes(rgba_bytes))
        img.save(out_path, format="PNG")
    except ImportError:
        out_path.write_bytes(encode_png_rgba(width, height, rgba_bytes))
    return out_path


def write_ppm_rgba(
    path: str | Path,
    width: int,
    height: int,
    rgba_bytes: bytes | bytearray | memoryview,
) -> Path:
    """Writes RGBA8888 pixels as a binary PPM (P6) image with zero external dependencies."""
    out_path = Path(path)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    mv = memoryview(rgba_bytes)
    rgb = bytearray(width * height * 3)
    rgb[0::3] = mv[0::4]
    rgb[1::3] = mv[1::4]
    rgb[2::3] = mv[2::4]
    header = f"P6\n{width} {height}\n255\n".encode("ascii")
    out_path.write_bytes(header + bytes(rgb))
    return out_path


def f32_samples_to_pcm16_bytes(samples: Iterable[float] | memoryview) -> bytes:
    """Converts interleaved float32 samples (`-1.0..=1.0`) into little-endian signed 16-bit PCM."""
    try:
        import numpy as np  # type: ignore[import-not-found]

        arr = np.asarray(samples, dtype=np.float32).reshape(-1)
        pcm = np.rint(np.clip(arr, -1.0, 1.0) * 32767.0).astype("<i2")
        return pcm.tobytes()
    except ImportError:
        pcm_arr = array.array("h")
        for s in samples:
            val = float(s)
            if val > 1.0:
                val = 1.0
            elif val < -1.0:
                val = -1.0
            pcm_arr.append(int(round(val * 32767.0)))
        if pcm_arr.itemsize != 2:
            return struct.pack(f"<{len(pcm_arr)}h", *pcm_arr)
        return pcm_arr.tobytes()


def write_wav_f32_stereo(
    path: str | Path,
    samples: Iterable[float] | memoryview,
    *,
    sample_rate: int = 48_000,
    channels: int = 2,
) -> Path:
    """Writes interleaved float32 audio samples to a 16-bit PCM WAV file using stdlib `wave`."""
    out_path = Path(path)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    pcm_bytes = f32_samples_to_pcm16_bytes(samples)
    with wave.open(str(out_path), "wb") as wf:
        wf.setnchannels(channels)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(pcm_bytes)
    return out_path


class AudioRecorder:
    """Context manager that accumulates multi-frame float32 audio and writes a stereo WAV on exit."""

    def __init__(
        self,
        path: str | Path,
        *,
        sample_rate: int = 48_000,
        channels: int = 2,
    ) -> None:
        self.path = Path(path)
        self.sample_rate = sample_rate
        self.channels = channels
        self._wf: wave.Wave_write | None = None
        self.frames_written: int = 0

    def __enter__(self) -> AudioRecorder:
        self.path.parent.mkdir(parents=True, exist_ok=True)
        wf = wave.open(str(self.path), "wb")
        wf.setnchannels(self.channels)
        wf.setsampwidth(2)
        wf.setframerate(self.sample_rate)
        self._wf = wf
        return self

    def append(self, samples: Iterable[float] | memoryview) -> None:
        if self._wf is None:
            raise QuteBeeInvalidStateError("AudioRecorder is not open")
        pcm = f32_samples_to_pcm16_bytes(samples)
        self._wf.writeframes(pcm)
        self.frames_written += len(pcm) // (2 * self.channels)

    def close(self) -> None:
        if self._wf is not None:
            self._wf.close()
            self._wf = None

    def __exit__(self, exc_type, exc_val, exc_tb) -> None:
        self.close()


class FrameArchiveView:
    """High-level wrapper around the session's Rust-side `FrameArchive` ring buffer."""

    def __init__(self, session: HeadlessSession) -> None:
        self._session = session

    def configure(self, capacity: int) -> None:
        handle = self._session._require_handle()
        status = self._session.ffi.raw.qb_archive_configure(handle, int(capacity))
        self._session.ffi.check_status(status)

    def clear(self) -> None:
        handle = self._session._require_handle()
        status = self._session.ffi.raw.qb_archive_clear(handle)
        self._session.ffi.check_status(status)

    def stats(self) -> tuple[int, int]:
        """Returns `(current_len, capacity)`."""
        handle = self._session._require_handle()
        out_len = ctypes.c_uint32()
        out_cap = ctypes.c_uint32()
        status = self._session.ffi.raw.qb_archive_len(
            handle, ctypes.byref(out_len), ctypes.byref(out_cap)
        )
        self._session.ffi.check_status(status)
        return int(out_len.value), int(out_cap.value)

    def __len__(self) -> int:
        return self.stats()[0]

    @property
    def capacity(self) -> int:
        return self.stats()[1]

    def meta(self, index: int) -> FrameMeta:
        from ._ffi import CQbFrameMeta

        idx = self._normalize_index(index)
        handle = self._session._require_handle()
        c_meta = CQbFrameMeta()
        status = self._session.ffi.raw.qb_archive_get_meta(handle, idx, ctypes.byref(c_meta))
        self._session.ffi.check_status(status)
        return c_meta.to_python()

    def screen_bgra_view(self, index: int) -> tuple[memoryview, int, int, int]:
        idx = self._normalize_index(index)
        handle = self._session._require_handle()
        return self._session.ffi.borrow_archive_framebuffer(handle, idx)

    def audio_view(self, index: int) -> tuple[memoryview, int]:
        idx = self._normalize_index(index)
        handle = self._session._require_handle()
        return self._session.ffi.borrow_archive_audio(handle, idx)

    def text(self, index: int) -> str:
        idx = self._normalize_index(index)
        handle = self._session._require_handle()
        return self._session.ffi.read_archive_text_utf8(handle, idx)

    def export_dir(self, dir_path: str | Path) -> Path:
        handle = self._session._require_handle()
        out_dir = Path(dir_path)
        status = self._session.ffi.raw.qb_archive_export_dir(
            handle, str(out_dir).encode("utf-8")
        )
        self._session.ffi.check_status(status)
        return out_dir

    def _normalize_index(self, index: int) -> int:
        if index < 0:
            length = len(self)
            index += length
        if index < 0:
            raise IndexError("FrameArchive index out of range")
        return index