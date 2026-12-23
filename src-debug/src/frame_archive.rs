// SPDX-License-Identifier: GPL-2.0-or-later

use anyhow::{Context, Result};
use qutebee_core::emu_api::{DiskActivityKind, FrameBuffer, FrameOutput, StopReason};
use qutebee_core::types::SAMPLE_RATE;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// Copies an ARGB8888 `FrameBuffer` into tightly packed RGBA8888 bytes (`dst.len() >= w * h * 4`).
/// Returns `None` if the framebuffer is empty or its backing pixel slice is shorter than expected.
pub fn copy_framebuffer_to_rgba(fb: &FrameBuffer, dst: &mut [u8]) -> Option<usize> {
    let w = fb.width as usize;
    let h = fb.height as usize;
    let needed = w.checked_mul(h)?.checked_mul(4)?;
    if needed == 0 || dst.len() < needed {
        return None;
    }
    let stride_words = (fb.stride / 4).max(w);
    let required_words = (h - 1).checked_mul(stride_words)?.checked_add(w)?;
    if fb.pixels.len() < required_words {
        return None;
    }
    for y in 0..h {
        let src_row = &fb.pixels[y * stride_words..y * stride_words + w];
        let dst_row = &mut dst[y * w * 4..(y + 1) * w * 4];
        for (x, &argb) in src_row.iter().enumerate() {
            let o = x * 4;
            dst_row[o] = ((argb >> 16) & 0xFF) as u8;
            dst_row[o + 1] = ((argb >> 8) & 0xFF) as u8;
            dst_row[o + 2] = (argb & 0xFF) as u8;
            dst_row[o + 3] = 0xFF;
        }
    }
    Some(needed)
}

/// Summary returned by `FrameArchive::export_to_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameArchiveExportSummary {
    pub frames_exported: usize,
    pub png_files_written: usize,
    pub text_files_written: usize,
    pub audio_samples_written: usize,
}

/// Fixed-capacity in-memory ring buffer storing recent `FrameOutput` records.
#[derive(Debug, Clone)]
pub struct FrameArchive {
    capacity: usize,
    frames: VecDeque<Arc<FrameOutput>>,
}

impl FrameArchive {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            frames: VecDeque::with_capacity(capacity.min(256)),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Updates ring buffer capacity, dropping oldest frames if `self.len() > new_capacity`.
    pub fn set_capacity(&mut self, new_capacity: usize) {
        self.capacity = new_capacity;
        while self.frames.len() > self.capacity {
            self.frames.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn clear(&mut self) {
        self.frames.clear();
    }

    /// Appends a frame by value (compatibility wrapper around `push_arc`).
    pub fn push(&mut self, frame: FrameOutput) {
        self.push_arc(Arc::new(frame));
    }

    /// Appends a shared `Arc<FrameOutput>` without cloning framebuffer/audio payloads.
    pub fn push_arc(&mut self, frame: Arc<FrameOutput>) {
        if self.capacity == 0 {
            return;
        }
        if self.frames.len() >= self.capacity {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    pub fn latest(&self) -> Option<&FrameOutput> {
        self.frames.back().map(Arc::as_ref)
    }

    pub fn iter(&self) -> impl Iterator<Item = &FrameOutput> {
        self.frames.iter().map(Arc::as_ref)
    }

    /// Returns the `n`-th oldest archived frame (`0` = oldest, `len() - 1` = latest).
    pub fn get(&self, index: usize) -> Option<&FrameOutput> {
        self.frames.get(index).map(Arc::as_ref)
    }

    /// Exports all archived frames into `dir`:
    /// - `manifest.json`: frame metadata & CPU register summary (when snapshots are present)
    /// - `frames/frame_<NNNNNNNN>.png`: 24-bit RGB PNG for frames with rendered framebuffers
    /// - `frames/frame_<NNNNNNNN>.txt`: UTF-8 text screen for frames with captured text
    /// - `audio.wav`: concatenated 48kHz stereo 16-bit PCM WAV across all archived frames
    pub fn export_to_dir(&self, dir: &Path) -> Result<FrameArchiveExportSummary> {
        let frames_dir = dir.join("frames");
        fs::create_dir_all(&frames_dir)
            .with_context(|| format!("Failed to create archive dir: {}", frames_dir.display()))?;

        let mut png_files_written = 0usize;
        let mut text_files_written = 0usize;
        let mut all_audio: Vec<f32> = Vec::new();
        let mut manifest = String::with_capacity(self.frames.len() * 256 + 128);
        manifest.push_str("{\n  \"sample_rate_hz\": ");
        let _ = write!(manifest, "{}", SAMPLE_RATE as u32);
        manifest.push_str(",\n  \"audio_channels\": 2,\n  \"frames\": [\n");

        for (idx, frame) in self.frames.iter().enumerate() {
            let png_rel = if !frame.framebuffer.pixels.is_empty()
                && frame.framebuffer.width > 0
                && frame.framebuffer.height > 0
            {
                let rel = format!("frames/frame_{:08}.png", frame.frame_number);
                let png_bytes = encode_framebuffer_png_rgb24(&frame.framebuffer)
                    .with_context(|| format!("Failed to encode {rel}"))?;
                fs::write(dir.join(&rel), png_bytes)
                    .with_context(|| format!("Failed to write {rel}"))?;
                png_files_written += 1;
                Some(rel)
            } else {
                None
            };

            let txt_rel = if let Some(ref text) = frame.text_utf8 {
                let rel = format!("frames/frame_{:08}.txt", frame.frame_number);
                fs::write(dir.join(&rel), text.as_bytes())
                    .with_context(|| format!("Failed to write {rel}"))?;
                text_files_written += 1;
                Some(rel)
            } else {
                None
            };

            all_audio.extend_from_slice(&frame.audio_samples);

            if idx > 0 {
                manifest.push_str(",\n");
            }
            manifest.push_str("    {\n");
            let _ = writeln!(manifest, "      \"index\": {idx},");
            let _ = writeln!(manifest, "      \"frame_number\": {},", frame.frame_number);
            let _ = writeln!(manifest, "      \"total_cycles\": {},", frame.total_cycles);
            let _ = writeln!(
                manifest,
                "      \"executed_instructions\": {},",
                frame.run_result.executed_instructions
            );
            let _ = writeln!(
                manifest,
                "      \"executed_cycles\": {},",
                frame.run_result.executed_cycles
            );
            let _ = writeln!(
                manifest,
                "      \"target_frame_rate_hz\": {:.6},",
                frame.target_frame_rate_hz
            );
            let _ = writeln!(
                manifest,
                "      \"stop_reason\": \"{}\",",
                stop_reason_label(frame.run_result.stop_reason)
            );
            let _ = writeln!(
                manifest,
                "      \"fdd_activity\": [\"{}\", \"{}\"],",
                disk_activity_label(frame.fdd_activity[0]),
                disk_activity_label(frame.fdd_activity[1])
            );
            let _ = writeln!(
                manifest,
                "      \"hdd_activity\": [\"{}\", \"{}\"],",
                disk_activity_label(frame.hdd_activity[0]),
                disk_activity_label(frame.hdd_activity[1])
            );
            let _ = writeln!(
                manifest,
                "      \"audio_sample_count\": {},",
                frame.audio_samples.len()
            );
            match png_rel {
                Some(rel) => {
                    let _ = writeln!(manifest, "      \"png\": \"{rel}\",");
                }
                None => manifest.push_str("      \"png\": null,\n"),
            }
            match txt_rel {
                Some(rel) => {
                    let _ = writeln!(manifest, "      \"text\": \"{rel}\",");
                }
                None => manifest.push_str("      \"text\": null,\n"),
            }
            if let Some(ref snap) = frame.snapshot {
                let c = &snap.cpu;
                let _ = writeln!(
                    manifest,
                    "      \"cpu\": {{\"cs\": {}, \"ip\": {}, \"ax\": {}, \"bx\": {}, \"cx\": {}, \"dx\": {}, \"sp\": {}, \"bp\": {}, \"si\": {}, \"di\": {}, \"ds\": {}, \"es\": {}, \"ss\": {}, \"flags\": {}}}",
                    c.cs, c.ip, c.ax, c.bx, c.cx, c.dx, c.sp, c.bp, c.si, c.di, c.ds, c.es, c.ss, c.flags
                );
            } else {
                manifest.push_str("      \"cpu\": null\n");
            }
            manifest.push_str("    }");
        }

        manifest.push_str("\n  ]\n}\n");
        fs::write(dir.join("manifest.json"), manifest.as_bytes())
            .with_context(|| format!("Failed to write {}", dir.join("manifest.json").display()))?;

        let wav_bytes = encode_wav_stereo_i16(&all_audio, SAMPLE_RATE as u32);
        fs::write(dir.join("audio.wav"), wav_bytes)
            .with_context(|| format!("Failed to write {}", dir.join("audio.wav").display()))?;

        Ok(FrameArchiveExportSummary {
            frames_exported: self.frames.len(),
            png_files_written,
            text_files_written,
            audio_samples_written: all_audio.len(),
        })
    }
}

fn stop_reason_label(reason: StopReason) -> &'static str {
    match reason {
        StopReason::FrameComplete => "FrameComplete",
        StopReason::CycleBudget => "CycleBudget",
        StopReason::StepComplete => "StepComplete",
        StopReason::ObserverBreak(_) => "ObserverBreak",
        StopReason::CpuHalted => "CpuHalted",
        StopReason::CpuReset => "CpuReset",
    }
}

fn disk_activity_label(kind: DiskActivityKind) -> &'static str {
    match kind {
        DiskActivityKind::Idle => "Idle",
        DiskActivityKind::Read => "Read",
        DiskActivityKind::Write => "Write",
    }
}

/// Encodes stereo interleaved `f32` (`-1.0..=1.0`) samples into a standard 16-bit PCM WAV file.
fn encode_wav_stereo_i16(samples: &[f32], sample_rate_hz: u32) -> Vec<u8> {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = sample_rate_hz * u32::from(block_align);
    let data_bytes: u32 = (samples.len() * 2).min(u32::MAX as usize) as u32;
    let riff_size: u32 = 36u32.saturating_add(data_bytes);

    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for &s in samples {
        let clamped = if s.is_finite() {
            s.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let pcm = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }
    out
}

/// Encodes a `FrameBuffer` (`0xAARRGGBB` `u32` pixels) as a valid uncompressed 24-bit RGB PNG
/// (DEFLATE stored blocks + CRC-32 + Adler-32, zero external crate dependencies).
fn encode_framebuffer_png_rgb24(fb: &FrameBuffer) -> Result<Vec<u8>> {
    let width = fb.width as usize;
    let height = fb.height as usize;
    if width == 0 || height == 0 {
        anyhow::bail!("Cannot encode empty framebuffer ({width}x{height}) as PNG");
    }
    let stride_words = (fb.stride / 4).max(width);
    let required_words = stride_words
        .checked_mul(height)
        .ok_or_else(|| anyhow::anyhow!("Framebuffer size overflow ({stride_words}x{height})"))?;
    if fb.pixels.len() < required_words {
        anyhow::bail!(
            "Truncated framebuffer: pixels.len()={} < required {} ({width}x{height}, stride_words={stride_words})",
            fb.pixels.len(),
            required_words
        );
    }

    // Raw PNG scanlines: filter byte (0 = None) + width * 3 RGB bytes per row.
    let mut raw = Vec::with_capacity(height * (1 + width * 3));
    for y in 0..height {
        raw.push(0u8);
        let row_start = y * stride_words;
        let row = &fb.pixels[row_start..row_start + width];
        for &argb in row {
            raw.push(((argb >> 16) & 0xFF) as u8);
            raw.push(((argb >> 8) & 0xFF) as u8);
            raw.push((argb & 0xFF) as u8);
        }
    }

    // Wrap `raw` in a valid zlib stream using uncompressed DEFLATE stored blocks (max 65,535 bytes each).
    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    zlib.push(0x78); // CMF: DEFLATE, 32K window
    zlib.push(0x01); // FLG: fastest, valid check bits (0x7801 % 31 == 0)

    if raw.is_empty() {
        zlib.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        let mut chunks = raw.chunks(65535).peekable();
        while let Some(chunk) = chunks.next() {
            let bfinal = u8::from(chunks.peek().is_none());
            let len = chunk.len() as u16;
            let nlen = !len;
            zlib.push(bfinal);
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&nlen.to_le_bytes());
            zlib.extend_from_slice(chunk);
        }
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&(width as u32).to_be_bytes());
    ihdr[4..8].copy_from_slice(&(height as u32).to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // color type: Truecolor (RGB)
    ihdr[10] = 0; // compression: DEFLATE
    ihdr[11] = 0; // filter: adaptive
    ihdr[12] = 0; // interlace: none
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

fn write_png_chunk(dst: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    dst.extend_from_slice(&(data.len() as u32).to_be_bytes());
    dst.extend_from_slice(chunk_type);
    dst.extend_from_slice(data);
    let crc = crc32_two(chunk_type, data);
    dst.extend_from_slice(&crc.to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

fn crc32_two(a: &[u8], b: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in a.iter().chain(b.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_png_rejects_truncated_framebuffer_without_panicking() {
        let fb = FrameBuffer {
            pixels: vec![0u32; 16],
            stride: 640 * 4,
            width: 640,
            height: 400,
        };
        assert!(encode_framebuffer_png_rgb24(&fb).is_err());
    }
}
