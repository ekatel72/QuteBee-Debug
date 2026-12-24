// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/modules/audio/pcspeaker.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).

use std::collections::VecDeque;

use crate::machine::chipset::pit8253::Transition;

use crate::types::{MAX_AUDIO_FRAMES_PER_VIDEO_FRAME, SAMPLE_RATE};

#[cfg(debug_assertions)]
#[allow(unused)]
use crate::types::LOGGING_ENABLED;

#[cfg(debug_assertions)]
#[allow(unused)]
use std::sync::atomic::Ordering;

pub const PC_SPEAKER_GATE_TIMER2: u8 = 1;

pub const PC_SPEAKER_USE_TIMER2: u8 = 1;

const PC_SPEAKER_GATE_DIRECT: u8 = 0;

const POSITIVE_AMPLITUDE: f32 = 0.2f32;

const NEGATIVE_AMPLITUDE: f32 = -0.2f32;

const NEUTRAL_AMPLITUDE: f32 = 0.0f32;

const SINC_OVERSAMPLING_FACTOR: usize = 32;

const SINC_FILTER_DURATION_US: usize = 3125; // 3.125 ms

const SINC_FILTER_QUALITY: usize =
    (SAMPLE_RATE as usize * SINC_FILTER_DURATION_US).div_ceil(1_000_000); // =150

const SINC_LUT_SIZE: usize = SINC_FILTER_QUALITY * SINC_OVERSAMPLING_FACTOR; // =4800

const WAVEFORM_HEADROOM: usize = 64;

const WAVEFORM_SIZE: usize =
    MAX_AUDIO_FRAMES_PER_VIDEO_FRAME + SINC_FILTER_QUALITY + WAVEFORM_HEADROOM; // =2614

const SINC_AMPLITUDE_FADE: f32 = 0.999f32;

const REFERENCE_SAMPLE_RATE: f64 = 32000.0;

const REFERENCE_CUTOFF_MARGIN: f64 = 0.2;

const BEEP_HPF_CUTOFF_HZ: f64 = 120.0;

const BEEP_LPF_CUTOFF_HZ: f64 = 4300.0;

#[derive(Debug)]
pub struct PcSpeaker {
    gate_select: u8,
    gate: [u8; 2],
    prev_gate_direct: u8,
    prev_amplitude: f32,
    sample_buffer: Vec<f32>,
    last_cpu_cycles: u64,
    pit_clocks_accumulated: f64,
    direct_events: Vec<(u64, u8, bool)>,
    waveform: VecDeque<f32>,
    sinc_lut: Vec<f32>,
    integrator_state: f32,
    speaker_enabled: bool,
    pending_output_samples: usize,
    timer2_output_state: bool,
    pit_tick_samples_accumulated: f64,
    volume: f32,
    output_filter_enabled: bool,
    output_filter: PcSpeakerOutputFilter,
}

impl PcSpeaker {
    pub fn new() -> PcSpeaker {
        let sinc_lut = Self::build_sinc_lut();
        PcSpeaker {
            gate_select: PC_SPEAKER_GATE_DIRECT,
            gate: [0; 2],
            prev_gate_direct: 0,
            prev_amplitude: NEUTRAL_AMPLITUDE,
            sample_buffer: Vec::with_capacity(4096),
            last_cpu_cycles: 0,
            pit_clocks_accumulated: 0.0,
            direct_events: Vec::with_capacity(256),
            waveform: VecDeque::from(vec![0.0f32; WAVEFORM_SIZE]),
            sinc_lut,
            integrator_state: 0.0,
            speaker_enabled: false,
            pending_output_samples: 0,
            timer2_output_state: true,
            pit_tick_samples_accumulated: 0.0,
            volume: 1.0,
            output_filter_enabled: false,
            output_filter: PcSpeakerOutputFilter::new(SAMPLE_RATE),
        }
    }

    pub fn reset_cpu_cycles(&mut self, cpu_cycles: u64) {
        self.last_cpu_cycles = cpu_cycles;
    }

    pub fn set_gate_state(&mut self, gate: u8, value: u8) {
        if gate >= 2 {
            return;
        }
        self.gate[gate as usize] = value;
    }

    pub fn record_direct_event(&mut self, _cycles: u64, value: u8, enabled: bool) {
        self.gate[PC_SPEAKER_GATE_DIRECT as usize] = value;
        self.speaker_enabled = enabled;
        if value != self.prev_gate_direct {
            let amp = self.compute_target_amplitude();
            self.add_impulse(self.pit_tick_samples_accumulated, amp);
            self.prev_gate_direct = value;
        }
    }

    pub fn select_gate(&mut self, value: u8) {
        self.gate_select = value;
    }

    pub fn tick(&mut self, cpu_cycles: u64, cpu_freq_hz: u64) {
        let elapsed_cpu = cpu_cycles.saturating_sub(self.last_cpu_cycles);
        self.last_cpu_cycles = cpu_cycles;
        let elapsed_samples_f = if cpu_freq_hz == 0 {
            0.0
        } else {
            elapsed_cpu as f64 / cpu_freq_hz as f64 * SAMPLE_RATE
        };
        let total_samples_f = elapsed_samples_f + self.pit_clocks_accumulated;
        let output_samples = total_samples_f.floor() as usize;
        self.pit_clocks_accumulated = total_samples_f - output_samples as f64;
        self.direct_events.clear();
        self.pending_output_samples += output_samples;
        self.flush_samples();
        self.pit_tick_samples_accumulated = self.pit_clocks_accumulated;
    }

    pub fn flush_samples(&mut self) {
        if self.pending_output_samples > 0 {
            self.generate_samples(self.pending_output_samples);
            self.pending_output_samples = 0;
        }
    }

    pub fn drain_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.sample_buffer)
    }

    pub fn add_transitions(&mut self, transitions: &Vec<Transition>) {
        for t in transitions {
            self.timer2_output_state = t.state;

            let offset_samples =
                t.offset_ms as f64 / 1000.0 * SAMPLE_RATE + self.pit_tick_samples_accumulated;

            let amp = self.output_amplitude(self.timer2_output_state);
            self.add_impulse(offset_samples, amp);
        }
    }

    pub fn accumulate_pit_tick_samples(&mut self, samples: f64) {
        self.pit_tick_samples_accumulated += samples;
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
    }

    pub fn set_output_filter_enabled(&mut self, enabled: bool) {
        if self.output_filter_enabled != enabled {
            self.output_filter_enabled = enabled;
            self.output_filter.reset();
        }
    }

    pub fn reset_muted(&mut self) {
        self.speaker_enabled = false;
        self.gate[PC_SPEAKER_GATE_DIRECT as usize] = 0;
        self.prev_gate_direct = 0;
        self.prev_amplitude = NEGATIVE_AMPLITUDE * self.volume;
        self.output_filter.reset();
    }

    fn output_amplitude(&self, output_state: bool) -> f32 {
        if !self.speaker_enabled {
            return NEGATIVE_AMPLITUDE * self.volume;
        }
        if output_state {
            POSITIVE_AMPLITUDE * self.volume
        } else {
            NEGATIVE_AMPLITUDE * self.volume
        }
    }

    fn compute_target_amplitude(&self) -> f32 {
        let speaker_data_en = self.gate[PC_SPEAKER_GATE_DIRECT as usize] != 0;
        if !speaker_data_en {
            return NEGATIVE_AMPLITUDE * self.volume;
        }
        let timer2_gate_active = self.gate[PC_SPEAKER_GATE_TIMER2 as usize] != 0;
        if self.gate_select == PC_SPEAKER_USE_TIMER2 {
            let state = self.timer2_output_state && timer2_gate_active && speaker_data_en;
            self.output_amplitude(state)
        } else {
            self.output_amplitude(speaker_data_en)
        }
    }

    fn generate_samples(&mut self, count: usize) {
        let available = self.waveform.len();
        for i in 0..count {
            let val = if i < available {
                self.waveform.pop_front().unwrap()
            } else {
                0.0f32
            };
            if i < available {
                self.waveform.push_back(0.0f32);
            }
            self.integrator_state += val;
            let raw = self.integrator_state;
            let out = if self.output_filter_enabled {
                self.output_filter.process(raw)
            } else {
                raw
            };
            self.sample_buffer.push(out);
            self.sample_buffer.push(out);
            self.integrator_state *= SINC_AMPLITUDE_FADE;
        }
        if count > available {
            self.prev_amplitude = NEUTRAL_AMPLITUDE;
        }
    }

    fn build_sinc_lut() -> Vec<f32> {
        let fs = SAMPLE_RATE;
        let q = SINC_FILTER_QUALITY as f64;
        let gain = REFERENCE_SAMPLE_RATE / fs;
        let fc = fs / (2.0 + Self::cutoff_margin());

        let sample_step = 1.0 / (fs * SINC_OVERSAMPLING_FACTOR as f64);
        let mut lut_f64 = vec![0.0f64; SINC_LUT_SIZE];

        let mut sample_time = 0.0f64;
        for item in lut_f64.iter_mut().take(SINC_LUT_SIZE) {
            *item = Self::calc_impulse(sample_time, fs, fc, q, gain);
            sample_time += sample_step;
        }

        // Normalize each sub-sample phase to exact unity DC gain (sum == 1.0)
        // so opposite step impulses cancel cleanly without DC drift.
        for phase in 0..SINC_OVERSAMPLING_FACTOR {
            let mut sum = 0.0f64;
            for k in 0..SINC_FILTER_QUALITY {
                sum += lut_f64[phase + k * SINC_OVERSAMPLING_FACTOR];
            }
            if sum.abs() > 1e-12 {
                let inv = 1.0 / sum;
                for k in 0..SINC_FILTER_QUALITY {
                    lut_f64[phase + k * SINC_OVERSAMPLING_FACTOR] *= inv;
                }
            }
        }

        lut_f64.into_iter().map(|v| v as f32).collect()
    }

    fn calc_impulse(t: f64, fs: f64, fc: f64, q: f64, gain: f64) -> f64 {
        if t <= 0.0 || t * fs >= q {
            return 0.0;
        }
        let midpoint = q / (2.0 * fs);
        let window = 1.0 + (2.0 * fs * std::f64::consts::PI * (midpoint - t) / q).cos();
        gain * window * Self::sinc(2.0 * fc * std::f64::consts::PI * (t - midpoint)) / 2.0
    }

    fn cutoff_margin() -> f64 {
        (SAMPLE_RATE / REFERENCE_SAMPLE_RATE) * (2.0 + REFERENCE_CUTOFF_MARGIN) - 2.0
    }

    fn sinc(x: f64) -> f64 {
        if x == 0.0 {
            1.0
        } else {
            x.sin() / x
        }
    }

    fn add_impulse(&mut self, offset: f64, amplitude: f32) {
        let delta = amplitude - self.prev_amplitude;
        if delta.abs() < 1e-9 {
            return;
        }
        self.prev_amplitude = amplitude;

        let base = offset.max(0.0);
        let oversample = SINC_OVERSAMPLING_FACTOR as i64;

        // `lut[phase + k * ov]` peaks at `k = Q/2 - phase / ov`.
        // To place the peak monotonically at `base + Q/2`:
        //   rem == 0 -> offset_i = floor(base),     phase = 0
        //   rem >  0 -> offset_i = floor(base) + 1, phase = ov - rem
        let q_pos = (base * oversample as f64).round() as i64;
        let rem = (q_pos % oversample) as usize;
        let (offset_i, phase) = if rem == 0 {
            ((q_pos / oversample) as usize, 0usize)
        } else {
            (
                (q_pos / oversample + 1) as usize,
                SINC_OVERSAMPLING_FACTOR - rem,
            )
        };

        let waveform_len = self.waveform.len();
        if offset_i >= waveform_len {
            return;
        }
        let k_start = if phase == 0 { 1 } else { 0 };
        let k_end = SINC_FILTER_QUALITY.min(waveform_len - offset_i);
        if k_end <= k_start {
            return;
        }

        for k in k_start..k_end {
            let lut_idx = phase + k * SINC_OVERSAMPLING_FACTOR;
            let w_idx = offset_i + k;
            self.waveform[w_idx] += delta * self.sinc_lut[lut_idx];
        }
    }
}

impl Default for PcSpeaker {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy)]
struct MonoFirstOrderFilter {
    b0: f32,
    b1: f32,
    a1: f32,
    x1: f32,
    y1: f32,
}

impl MonoFirstOrderFilter {
    fn new_lowpass(cutoff_hz: f64, sample_rate_hz: f64) -> Self {
        let wc = (std::f64::consts::PI * cutoff_hz / sample_rate_hz).tan();
        let b0 = (wc / (1.0 + wc)) as f32;
        let b1 = b0;
        let a1 = ((wc - 1.0) / (1.0 + wc)) as f32;
        Self {
            b0,
            b1,
            a1,
            x1: 0.0,
            y1: 0.0,
        }
    }

    fn new_highpass(cutoff_hz: f64, sample_rate_hz: f64) -> Self {
        let wc = (std::f64::consts::PI * cutoff_hz / sample_rate_hz).tan();
        let b0 = (1.0 / (1.0 + wc)) as f32;
        let b1 = (-1.0 / (1.0 + wc)) as f32;
        let a1 = ((wc - 1.0) / (1.0 + wc)) as f32;
        Self {
            b0,
            b1,
            a1,
            x1: 0.0,
            y1: 0.0,
        }
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.y1 = 0.0;
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 - self.a1 * self.y1;
        self.x1 = x;
        self.y1 = y;
        y
    }
}

#[derive(Debug, Clone, Copy)]
struct MonoBiquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl MonoBiquad {
    fn new_lowpass(cutoff_hz: f64, sample_rate_hz: f64, q: f64) -> Self {
        let omega = 2.0 * std::f64::consts::PI * cutoff_hz / sample_rate_hz;
        let sin_o = omega.sin();
        let cos_o = omega.cos();
        let alpha = sin_o / (2.0 * q);
        let b0 = (1.0 - cos_o) / 2.0;
        let b1 = 1.0 - cos_o;
        let b2 = (1.0 - cos_o) / 2.0;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_o;
        let a2 = 1.0 - alpha;
        Self {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (a1 / a0) as f32,
            a2: (a2 / a0) as f32,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn new_highpass(cutoff_hz: f64, sample_rate_hz: f64, q: f64) -> Self {
        let omega = 2.0 * std::f64::consts::PI * cutoff_hz / sample_rate_hz;
        let sin_o = omega.sin();
        let cos_o = omega.cos();
        let alpha = sin_o / (2.0 * q);
        let b0 = (1.0 + cos_o) / 2.0;
        let b1 = -(1.0 + cos_o);
        let b2 = (1.0 + cos_o) / 2.0;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_o;
        let a2 = 1.0 - alpha;
        Self {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (a1 / a0) as f32,
            a2: (a2 / a0) as f32,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// 3rd-order Butterworth-like HPF (120 Hz) + LPF (4300 Hz) for PC-98 BEEP / BEEP PCM demodulation.
#[derive(Debug, Clone, Copy)]
struct PcSpeakerOutputFilter {
    hpf1: MonoFirstOrderFilter,
    hpf2: MonoBiquad,
    lpf1: MonoFirstOrderFilter,
    lpf2: MonoBiquad,
}

impl PcSpeakerOutputFilter {
    fn new(sample_rate_hz: f64) -> Self {
        Self {
            hpf1: MonoFirstOrderFilter::new_highpass(BEEP_HPF_CUTOFF_HZ, sample_rate_hz),
            hpf2: MonoBiquad::new_highpass(BEEP_HPF_CUTOFF_HZ, sample_rate_hz, 1.0),
            lpf1: MonoFirstOrderFilter::new_lowpass(BEEP_LPF_CUTOFF_HZ, sample_rate_hz),
            lpf2: MonoBiquad::new_lowpass(BEEP_LPF_CUTOFF_HZ, sample_rate_hz, 1.0),
        }
    }

    fn reset(&mut self) {
        self.hpf1.reset();
        self.hpf2.reset();
        self.lpf1.reset();
        self.lpf2.reset();
    }

    #[inline]
    fn process(&mut self, mut x: f32) -> f32 {
        x = self.hpf1.process(x);
        x = self.hpf2.process(x);
        x = self.lpf1.process(x);
        x = self.lpf2.process(x);
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::chipset::pit8253::PIT_PC98_FREQUENCY_10MHZ;

    #[test]
    fn impulse_add_and_integrate() {
        let mut spk = PcSpeaker::new();
        spk.add_impulse(0.0, 0.4);
        spk.generate_samples(200);
        let s = spk.drain_samples();
        assert_eq!(s.len(), 400); // stereo: 2 * 200

        let mid = s.len() / 2;
        let max_val = s[mid..].iter().cloned().fold(0.0f32, f32::max);
        assert!(
            max_val > 0.0,
            "impulse should produce positive output after group delay"
        );
    }

    #[test]
    fn impulse_deduplication() {
        let mut spk1 = PcSpeaker::new();
        spk1.add_impulse(0.0, 0.4);
        spk1.generate_samples(WAVEFORM_SIZE / 2);
        let s1 = spk1.drain_samples();

        let mut spk2 = PcSpeaker::new();
        spk2.add_impulse(0.0, 0.4);
        spk2.add_impulse(0.0, 0.4);
        spk2.generate_samples(WAVEFORM_SIZE / 2);
        let s2 = spk2.drain_samples();

        let sum1: f32 = s1.iter().sum();
        let sum2: f32 = s2.iter().sum();
        assert!(
            (sum1 - sum2).abs() < 1e-6,
            "deduplicated impulse should produce same integrated output"
        );
    }

    #[test]
    fn integrator_fade() {
        let mut spk = PcSpeaker::new();
        spk.integrator_state = 1.0;
        spk.generate_samples(10);
        assert!(spk.integrator_state < 1.0);
        assert!(spk.integrator_state > 0.95);
    }

    #[test]
    fn tick_generates_samples() {
        let mut spk = PcSpeaker::new();
        spk.last_cpu_cycles = 0;
        let cpu_freq = PIT_PC98_FREQUENCY_10MHZ as u64;
        spk.tick(
            (PIT_PC98_FREQUENCY_10MHZ / SAMPLE_RATE) as u64 + 1,
            cpu_freq,
        );
        spk.flush_samples();
        assert!(!spk.drain_samples().is_empty());
    }

    #[test]
    fn sinc_lut_dc_gain_is_unity_for_all_phases() {
        let lut = PcSpeaker::build_sinc_lut();
        for phase in 0..SINC_OVERSAMPLING_FACTOR {
            let sum: f64 = (0..SINC_FILTER_QUALITY)
                .map(|k| lut[phase + k * SINC_OVERSAMPLING_FACTOR] as f64)
                .sum();
            assert!(
                (sum - 1.0).abs() < 1e-5,
                "phase {phase} DC gain should be 1.0, got {sum}"
            );
        }
    }

    #[test]
    fn sub_sample_impulse_phase_is_monotonic_across_integer_boundary() {
        let offsets = [10.0, 10.1, 10.5, 10.9, 11.0, 11.1];
        let mut prev_centroid = 0.0f64;
        for &off in &offsets {
            let mut spk = PcSpeaker::new();
            spk.add_impulse(off, 1.0);
            let mut num = 0.0f64;
            let mut den = 0.0f64;
            for (i, &v) in spk.waveform.iter().enumerate() {
                num += i as f64 * v as f64;
                den += v as f64;
            }
            let centroid = num / den;
            let expected = off + (SINC_FILTER_QUALITY as f64 / 2.0);
            assert!(
                (centroid - expected).abs() < 0.05,
                "offset={off}: expected centroid ~{expected:.3}, got {centroid:.3}"
            );
            assert!(
                centroid > prev_centroid,
                "centroid must increase monotonically: prev={prev_centroid:.3}, cur={centroid:.3}"
            );
            prev_centroid = centroid;
        }
    }

    #[test]
    fn output_filter_attenuates_pwm_carrier_and_preserves_voice() {
        let measure = |freq_hz: f64| -> f32 {
            let mut f = PcSpeakerOutputFilter::new(SAMPLE_RATE);
            let mut peak = 0.0f32;
            for n in 0..4000 {
                let x =
                    (2.0 * std::f64::consts::PI * freq_hz * n as f64 / SAMPLE_RATE).sin() as f32;
                let y = f.process(x);
                if n >= 2000 {
                    peak = peak.max(y.abs());
                }
            }
            peak
        };
        let voice_gain = measure(1000.0);
        let carrier_gain = measure(12_000.0);
        assert!(
            voice_gain > 0.95,
            "1kHz voice should pass nearly unattenuated, got {voice_gain}"
        );
        assert!(
            carrier_gain < 0.05,
            "12kHz PWM carrier should be strongly attenuated (>26dB), got {carrier_gain}"
        );
    }
}
