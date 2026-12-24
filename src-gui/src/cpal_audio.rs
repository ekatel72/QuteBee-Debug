// SPDX-License-Identifier: GPL-2.0-or-later

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig, SupportedStreamConfig};
use qutebee_core::types::SAMPLE_RATE;
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const RING_BUFFER_SIZE: usize = 8192;

/// Lock-free audio ring buffer with single producer and single consumer.
/// The emulator thread calls write(), and the cpal audio callback thread calls read().
pub struct AudioRingBuffer {
    data: Box<[UnsafeCell<f32>]>,
    write_idx: AtomicUsize,
    read_idx: AtomicUsize,
}

impl AudioRingBuffer {
    pub fn new(capacity: usize) -> Self {
        let data: Vec<UnsafeCell<f32>> = (0..capacity).map(|_| UnsafeCell::new(0.0f32)).collect();
        Self {
            data: data.into_boxed_slice(),
            write_idx: AtomicUsize::new(0),
            read_idx: AtomicUsize::new(0),
        }
    }

    pub fn len(&self) -> usize {
        let w = self.write_idx.load(Ordering::Acquire);
        let r = self.read_idx.load(Ordering::Acquire);
        let cap = self.data.len();
        if w >= r {
            w - r
        } else {
            cap - (r - w)
        }
    }

    #[allow(unused)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn write(&self, samples: &[f32]) -> usize {
        let w = self.write_idx.load(Ordering::Relaxed);
        let r = self.read_idx.load(Ordering::Acquire);
        let cap = self.data.len();
        let available = if w >= r { cap - (w - r) - 1 } else { r - w - 1 };
        // Always write whole stereo [L, R] frames so saturation never swaps channels.
        let to_write = samples.len().min(available) & !1;
        if to_write > 0 {
            for (i, &sample) in samples.iter().enumerate().take(to_write) {
                unsafe {
                    *self.data[(w + i) % cap].get() = sample;
                }
            }
            self.write_idx
                .store((w + to_write) % cap, Ordering::Release);
        }
        to_write
    }

    pub fn read(&self, out: &mut [f32]) -> usize {
        let r = self.read_idx.load(Ordering::Relaxed);
        let w = self.write_idx.load(Ordering::Acquire);
        let cap = self.data.len();
        let available = if w >= r { w - r } else { cap - (r - w) };
        // Always read whole stereo [L, R] frames so channel alignment is preserved.
        let to_read = out.len().min(available) & !1;
        if to_read > 0 {
            for (i, dst) in out.iter_mut().enumerate().take(to_read) {
                *dst = unsafe { *self.data[(r + i) % cap].get() };
            }
            self.read_idx.store((r + to_read) % cap, Ordering::Release);
        }
        to_read
    }
}

unsafe impl Send for AudioRingBuffer {}

unsafe impl Sync for AudioRingBuffer {}

pub struct CpalAudio {
    stream: Option<Stream>,
    pub ring: Arc<AudioRingBuffer>,
}

impl CpalAudio {
    pub fn new() -> Self {
        Self {
            stream: None,
            ring: Arc::new(AudioRingBuffer::new(RING_BUFFER_SIZE)),
        }
    }

    pub fn init(&mut self) -> Result<()> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| anyhow!("No default audio output device found"))?;

        let supported_config = select_output_config(&device)?;
        let sample_format = supported_config.sample_format();
        let stream_config: StreamConfig = supported_config.into();

        log::info!(
            "Audio initialized: {} Hz, {} ch, {:?}",
            stream_config.sample_rate,
            stream_config.channels,
            sample_format
        );

        let stream = match sample_format {
            SampleFormat::F32 => build_stream::<f32>(&device, stream_config, self.ring.clone())?,
            SampleFormat::I16 => build_stream::<i16>(&device, stream_config, self.ring.clone())?,
            SampleFormat::U16 => build_stream::<u16>(&device, stream_config, self.ring.clone())?,
            other => bail!("Unsupported audio sample format: {:?}", other),
        };

        stream.play().context("Failed to start cpal audio stream")?;
        self.stream = Some(stream);
        Ok(())
    }
}

impl Default for CpalAudio {
    fn default() -> Self {
        Self::new()
    }
}

fn select_output_config(device: &cpal::Device) -> Result<SupportedStreamConfig> {
    let target_rate = SAMPLE_RATE as u32;

    if let Ok(ranges) = device.supported_output_configs() {
        let ranges: Vec<_> = ranges.collect();
        for preferred_fmt in [SampleFormat::F32, SampleFormat::I16, SampleFormat::U16] {
            for range in &ranges {
                if range.channels() == 2
                    && range.min_sample_rate() <= target_rate
                    && range.max_sample_rate() >= target_rate
                    && range.sample_format() == preferred_fmt
                {
                    return Ok(range.with_sample_rate(target_rate));
                }
            }
        }
    }

    device
        .default_output_config()
        .context("Failed to get default audio output config")
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    ring: Arc<AudioRingBuffer>,
) -> Result<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let out_rate = config.sample_rate as f64;
    let needs_resample = config.sample_rate != SAMPLE_RATE as u32 && config.sample_rate > 0;
    let step = if needs_resample {
        SAMPLE_RATE / out_rate
    } else {
        1.0
    };
    let mut scratch: Vec<f32> = Vec::with_capacity(RING_BUFFER_SIZE);
    let mut last_l: f32 = 0.0;
    let mut last_r: f32 = 0.0;
    // Linear resampler state (used only when device rate != SAMPLE_RATE)
    let mut rs_phase: f64 = 1.0; // >= 1.0 forces initial frame pull
    let mut rs_prev = [0.0f32; 2];
    let mut rs_curr = [0.0f32; 2];

    let stream = device
        .build_output_stream(
            config,
            move |output: &mut [T], _: &cpal::OutputCallbackInfo| {
                let frames = output.len() / channels.max(1);
                let stereo_samples = frames * 2;
                if scratch.len() < stereo_samples {
                    scratch.resize(stereo_samples, 0.0);
                }
                let buf = &mut scratch[..stereo_samples];

                if !needs_resample {
                    let read = ring.read(buf);
                    if read >= 2 {
                        last_l = buf[read - 2];
                        last_r = buf[read - 1];
                    }
                    if read < stereo_samples {
                        for chunk in buf[read..].as_chunks_mut::<2>().0 {
                            chunk[0] = last_l;
                            chunk[1] = last_r;
                        }
                    }
                } else {
                    for frame_idx in 0..frames {
                        while rs_phase >= 1.0 {
                            rs_phase -= 1.0;
                            rs_prev = rs_curr;
                            let mut next = [0.0f32; 2];
                            if ring.read(&mut next) == 2 {
                                rs_curr = next;
                            }
                        }
                        let t = rs_phase as f32;
                        buf[frame_idx * 2] = rs_prev[0] + (rs_curr[0] - rs_prev[0]) * t;
                        buf[frame_idx * 2 + 1] = rs_prev[1] + (rs_curr[1] - rs_prev[1]) * t;
                        rs_phase += step;
                    }
                }

                match channels {
                    2 => {
                        for (dst, &src) in output.iter_mut().zip(buf.iter()) {
                            *dst = T::from_sample(src);
                        }
                    }
                    1 => {
                        for (frame_idx, dst) in output.iter_mut().enumerate() {
                            let l = buf[frame_idx * 2];
                            let r = buf[frame_idx * 2 + 1];
                            *dst = T::from_sample((l + r) * 0.5);
                        }
                    }
                    ch => {
                        for (frame_idx, frame) in output.chunks_exact_mut(ch).enumerate() {
                            frame[0] = T::from_sample(buf[frame_idx * 2]);
                            frame[1] = T::from_sample(buf[frame_idx * 2 + 1]);
                            for extra in frame.iter_mut().skip(2) {
                                *extra = T::from_sample(0.0);
                            }
                        }
                    }
                }
            },
            |err| {
                log::warn!("cpal audio stream error: {:?}", err);
            },
            None,
        )
        .context("Failed to build cpal output stream")?;

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_write_and_read_wraparound_stereo_aligned() {
        let ring = AudioRingBuffer::new(6); // usable = 5 -> stereo-aligned usable = 4
        assert!(ring.is_empty());

        // Odd input length is truncated to whole stereo pair (2 samples)
        assert_eq!(ring.write(&[1.0, 2.0, 3.0]), 2);
        assert_eq!(ring.len(), 2);

        let mut out = [0.0; 2];
        assert_eq!(ring.read(&mut out), 2);
        assert_eq!(out, [1.0, 2.0]);
        assert!(ring.is_empty());

        // Saturation near capacity never splits an [L, R] frame
        assert_eq!(ring.write(&[10.0, 20.0, 30.0, 40.0, 50.0, 60.0]), 4);
        assert_eq!(ring.len(), 4);

        let mut all = [0.0; 4];
        assert_eq!(ring.read(&mut all), 4);
        assert_eq!(all, [10.0, 20.0, 30.0, 40.0]);
        assert!(ring.is_empty());
    }
}
