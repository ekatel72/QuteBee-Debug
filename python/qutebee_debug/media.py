# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import array
import struct
import sys
import wave
import zlib
from pathlib import Path
from typing import TYPE_CHECKING, Iterable

from .errors import QuteBeeInvalidStateError
from .types import FrameMeta

if TYPE_CHECKING:
    from .session import BaseSession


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


def _validate_rgba_buffer(
    width: int, height: int, rgba_bytes: bytes | bytearray | memoryview
) -> memoryview:
    if width <= 0 or height <= 0:
        raise ValueError(f"Invalid image dimensions: {width}x{height}")
    expected = width * height * 4
    mv = memoryview(rgba_bytes)
    if len(mv) != expected:
        raise ValueError(f"RGBA buffer length mismatch: expected {expected}, got {len(mv)}")
    return mv


def write_png_rgba(
    path: str | Path,
    width: int,
    height: int,
    rgba_bytes: bytes | bytearray | memoryview,
) -> Path:
    """Writes RGBA8888 pixels to a PNG file (uses Pillow if installed, otherwise stdlib zlib)."""
    mv = _validate_rgba_buffer(width, height, rgba_bytes)
    out_path = Path(path)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        from PIL import Image  # type: ignore[import-not-found]

        img = Image.frombytes("RGBA", (width, height), bytes(mv))
        img.save(out_path, format="PNG")
    except ImportError:
        out_path.write_bytes(encode_png_rgba(width, height, mv))
    return out_path


def write_ppm_rgba(
    path: str | Path,
    width: int,
    height: int,
    rgba_bytes: bytes | bytearray | memoryview,
) -> Path:
    """Writes RGBA8888 pixels as a binary PPM (P6) image with zero external dependencies."""
    mv = _validate_rgba_buffer(width, height, rgba_bytes)
    out_path = Path(path)
    out_path.parent.mkdir(parents=True, exist_ok=True)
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
        if sys.byteorder == "big":
            pcm_arr.byteswap()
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

    def __init__(self, session: BaseSession) -> None:
        self._session = session

    def configure(self, capacity: int) -> None:
        self._session._archive_configure(int(capacity))

    def clear(self) -> None:
        self._session._archive_clear()

    def stats(self) -> tuple[int, int]:
        """Returns `(current_len, capacity)`."""
        return self._session._archive_stats()

    def __len__(self) -> int:
        return self.stats()[0]

    @property
    def capacity(self) -> int:
        return self.stats()[1]

    def meta(self, index: int) -> FrameMeta:
        idx = self._normalize_index(index)
        return self._session._archive_meta(idx)

    def screen_bgra_view(self, index: int) -> tuple[memoryview, int, int, int]:
        idx = self._normalize_index(index)
        return self._session._archive_bgra_view(idx)

    def audio_view(self, index: int) -> tuple[memoryview, int]:
        idx = self._normalize_index(index)
        return self._session._archive_audio_view(idx)

    def text(self, index: int) -> str:
        idx = self._normalize_index(index)
        return self._session._archive_text(idx)

    def export_dir(self, dir_path: str | Path) -> Path:
        out_dir = Path(dir_path)
        self._session._archive_export_dir(out_dir)
        return out_dir

    def _normalize_index(self, index: int) -> int:
        if index < 0:
            length = len(self)
            index += length
        if index < 0:
            raise IndexError("FrameArchive index out of range")
        return index