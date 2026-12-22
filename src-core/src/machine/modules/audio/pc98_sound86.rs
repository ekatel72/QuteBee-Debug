// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC PC-9801-86 sound board integration:
// Combines YM2608 (OPNA) + 86PCM 32KB FIFO + shared IRQ (default IRQ12 / INT 14h)
// + cycle-accurate sub-frame audio synchronization and BEEP mixing.

use super::pc98_opna::{OpnaTimerCmd, Pc98Opna};
use super::pc98_pcm86::Pc98Pcm86;
use crate::machine::snapshot::Sound86StatusSnapshot;
use crate::types::SAMPLE_RATE;

/// Upper cap for un-drained audio buffer (1 second of stereo 48kHz) so headless
/// tests running hundreds of frames without draining audio keep memory bounded.
const MAX_BUFFERED_SAMPLES: usize = (SAMPLE_RATE as usize) * 2;
const MAX_SYNC_FRAMES_PER_CALL: usize = 4800;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimerUpdate {
    #[default]
    None,
    Start(u64),
    SetInterval(u64),
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sound86Action {
    pub raise_irq: Option<u8>,
    pub clear_irq: Option<u8>,
    pub timer_a: TimerUpdate,
    pub timer_b: TimerUpdate,
    pub pcm86_timer: TimerUpdate,
}

#[derive(Debug, Clone)]
pub struct Pc98Sound86 {
    pub opna: Pc98Opna,
    pub pcm86: Pc98Pcm86,
    irq: u8,
    pending_pcm_irq: bool,
    last_audio_cycle: u64,
    sample_frac: f64,
    sample_buffer: Vec<f32>,
    mix_scratch: Vec<i32>,
    pcm86_scratch: Vec<i32>,
    opna_gain: f32,
    pcm86_gain: f32,
}

impl Default for Pc98Sound86 {
    fn default() -> Self {
        Self::new()
    }
}

impl Pc98Sound86 {
    /// Standard PC-9801-86 OPNA I/O ports (base 0x0188).
    pub const OPNA_PORTS: &'static [u16] = &[0x0188, 0x018A, 0x018C, 0x018E];

    /// Standard PC-9801-86 86PCM / Board ID I/O ports (0xA460..=0xA46E even).
    pub const PCM86_PORTS: &'static [u16] = &[
        0xA460, 0xA462, 0xA464, 0xA466, 0xA468, 0xA46A, 0xA46C, 0xA46E,
    ];

    pub fn new() -> Self {
        Self {
            opna: Pc98Opna::new(),
            pcm86: Pc98Pcm86::new(),
            irq: 12,
            pending_pcm_irq: false,
            last_audio_cycle: 0,
            sample_frac: 0.0,
            sample_buffer: Vec::with_capacity(4096),
            mix_scratch: Vec::with_capacity(4096),
            pcm86_scratch: Vec::with_capacity(4096),
            opna_gain: 1.0,
            pcm86_gain: 1.0,
        }
    }

    pub fn reset(
        &mut self,
        has_adpcm: bool,
        irq: u8,
        rhythm_wavs: &[Option<Vec<u8>>; 6],
        cpu_freq_hz: u64,
    ) {
        self.irq = match irq {
            3 | 10 | 12 | 13 => irq,
            _ => 12,
        };
        self.opna.reset(has_adpcm, self.irq);
        for (slot, maybe_wav) in rhythm_wavs.iter().enumerate() {
            if let Some(wav_bytes) = maybe_wav.as_deref() {
                if !self.opna.rhythm.load_wav(slot, wav_bytes) {
                    log::warn!("PC-9801-86: Failed to decode rhythm WAV slot {slot}");
                }
            }
        }
        self.pcm86.reset(cpu_freq_hz);
        self.last_audio_cycle = 0;
        self.sample_frac = 0.0;
        self.sample_buffer.clear();
        self.pending_pcm_irq = false;
    }

    pub fn reset_keep_samples(&mut self, has_adpcm: bool, cpu_freq_hz: u64) {
        self.opna.reset(has_adpcm, self.irq);
        self.pcm86.reset(cpu_freq_hz);
        self.last_audio_cycle = 0;
        self.sample_frac = 0.0;
        self.sample_buffer.clear();
        self.pending_pcm_irq = false;
    }

    pub fn on_reset_cycles(&mut self, cpu_cycles: u64) {
        if cpu_cycles < self.last_audio_cycle {
            self.last_audio_cycle = cpu_cycles;
            self.sample_frac = 0.0;
            self.pcm86.on_reset_cycles(cpu_cycles);
        }
    }

    pub fn irq(&self) -> u8 {
        self.irq
    }

    pub fn set_gains(&mut self, opna_gain: f32, pcm86_gain: f32) {
        self.opna_gain = opna_gain.clamp(0.0, 1.0);
        self.pcm86_gain = pcm86_gain.clamp(0.0, 1.0);
    }

    pub fn on_cpu_freq_changed(&mut self, cpu_freq_hz: u64) {
        self.pcm86.on_cpu_freq_changed(cpu_freq_hz);
    }

    pub fn take_pending_irq(&mut self) -> Option<u8> {
        if std::mem::take(&mut self.pending_pcm_irq) {
            Some(self.irq)
        } else {
            None
        }
    }

    fn render_frames(&mut self, frames: usize, cpu_cycles: u64) -> bool {
        if frames == 0 {
            return false;
        }
        let samples = frames * 2;
        self.mix_scratch.clear();
        self.mix_scratch.resize(samples, 0);

        self.opna.mix_pcm(&mut self.mix_scratch, frames);
        if (self.opna_gain - 1.0).abs() > f32::EPSILON {
            for s in &mut self.mix_scratch {
                *s = (*s as f32 * self.opna_gain).round() as i32;
            }
        }

        let pcm_act = if (self.pcm86_gain - 1.0).abs() > f32::EPSILON {
            self.pcm86_scratch.clear();
            self.pcm86_scratch.resize(samples, 0);
            let act = self
                .pcm86
                .mix_pcm(&mut self.pcm86_scratch, frames, cpu_cycles);
            for (dst, &src) in self.mix_scratch.iter_mut().zip(self.pcm86_scratch.iter()) {
                *dst = dst.saturating_add((src as f32 * self.pcm86_gain).round() as i32);
            }
            act
        } else {
            self.pcm86
                .mix_pcm(&mut self.mix_scratch, frames, cpu_cycles)
        };

        if self.sample_buffer.len() + samples > MAX_BUFFERED_SAMPLES {
            let overflow = (self.sample_buffer.len() + samples) - MAX_BUFFERED_SAMPLES;
            let drop_cnt = overflow.min(self.sample_buffer.len()) & !1;
            self.sample_buffer.drain(0..drop_cnt);
        }

        const SCALE: f32 = 1.0 / 32768.0;
        for &s in &self.mix_scratch {
            self.sample_buffer.push((s as f32 * SCALE).clamp(-1.0, 1.0));
        }
        if pcm_act.raise_irq {
            self.pending_pcm_irq = true;
        }
        pcm_act.raise_irq
    }

    /// Synchronizes OPNA + 86PCM waveform generation up to `cpu_cycles`.
    /// Returns `true` if 86PCM has an undelivered IRQ (from this or a prior sync).
    pub fn sync(&mut self, cpu_cycles: u64, cpu_freq_hz: u64) -> bool {
        if cpu_freq_hz == 0 {
            self.last_audio_cycle = cpu_cycles;
            return std::mem::take(&mut self.pending_pcm_irq);
        }
        let elapsed = cpu_cycles.saturating_sub(self.last_audio_cycle);
        self.last_audio_cycle = cpu_cycles;
        let exact = (elapsed as f64 / cpu_freq_hz as f64) * SAMPLE_RATE + self.sample_frac;
        let frames = exact.floor() as usize;
        self.sample_frac = exact - frames as f64;
        if frames > 0 {
            let capped = frames.min(MAX_SYNC_FRAMES_PER_CALL);
            let _ = self.render_frames(capped, cpu_cycles);
        }
        std::mem::take(&mut self.pending_pcm_irq)
    }

    pub fn read_port(&mut self, portnum: u16, cpu_cycles: u64, cpu_freq_hz: u64) -> u8 {
        match portnum {
            0x0188 => self.opna.read_status_lo(),
            0x018A => self.opna.read_data_lo(),
            0x018C => self.opna.read_status_hi(),
            0x018E => self.opna.read_data_hi(),
            0xA460 | 0xA462 | 0xA464 | 0xA466 | 0xA468 | 0xA46A | 0xA46C | 0xA46E => {
                if matches!(portnum, 0xA466 | 0xA468) && self.sync(cpu_cycles, cpu_freq_hz) {
                    self.pending_pcm_irq = true;
                }
                self.pcm86.read_port(portnum, cpu_cycles)
            }
            _ => 0xFF,
        }
    }

    pub fn write_port(
        &mut self,
        portnum: u16,
        value: u8,
        cpu_cycles: u64,
        cpu_freq_hz: u64,
    ) -> Sound86Action {
        let mut action = Sound86Action::default();
        match portnum {
            0x0188 => {
                self.opna.write_addr_lo(value);
            }
            0x018A => {
                if self.sync(cpu_cycles, cpu_freq_hz) {
                    action.raise_irq = Some(self.irq);
                }
                let t_act = self.opna.write_data_lo(value, cpu_freq_hz);
                action.timer_a = match t_act.timer_a {
                    OpnaTimerCmd::Start(c) => TimerUpdate::Start(c),
                    OpnaTimerCmd::Stop => TimerUpdate::Stop,
                    OpnaTimerCmd::None => TimerUpdate::None,
                };
                action.timer_b = match t_act.timer_b {
                    OpnaTimerCmd::Start(c) => TimerUpdate::Start(c),
                    OpnaTimerCmd::Stop => TimerUpdate::Stop,
                    OpnaTimerCmd::None => TimerUpdate::None,
                };
                if t_act.clear_irq && !self.pcm86.irq_flag() {
                    action.clear_irq = Some(self.irq);
                }
            }
            0x018C => {
                self.opna.write_addr_hi(value);
            }
            0x018E => {
                if self.sync(cpu_cycles, cpu_freq_hz) {
                    action.raise_irq = Some(self.irq);
                }
                self.opna.write_data_hi(value);
            }
            0xA460 | 0xA462 | 0xA464 | 0xA466 | 0xA468 | 0xA46A | 0xA46C | 0xA46E => {
                if matches!(portnum, 0xA460 | 0xA466 | 0xA468 | 0xA46A)
                    && self.sync(cpu_cycles, cpu_freq_hz)
                {
                    action.raise_irq = Some(self.irq);
                }
                let p_act = self
                    .pcm86
                    .write_port(portnum, value, cpu_cycles, cpu_freq_hz);
                if let Some(ext) = p_act.extend_changed {
                    self.opna.set_extend(ext);
                }
                if let Some(cyc) = p_act.schedule_irq_cycles {
                    action.pcm86_timer = TimerUpdate::Start(cyc);
                } else if p_act.stop_irq_timer {
                    action.pcm86_timer = TimerUpdate::Stop;
                }
                if p_act.raise_irq {
                    action.raise_irq = Some(self.irq);
                }
                if p_act.clear_irq {
                    self.pending_pcm_irq = false;
                    if !p_act.raise_irq {
                        action.raise_irq = None;
                    }
                    if (self.opna.status() & 0x03) == 0 {
                        action.clear_irq = Some(self.irq);
                    }
                }
            }
            _ => {}
        }
        action
    }

    pub fn on_timer_a(&mut self, cpu_cycles: u64, cpu_freq_hz: u64) -> Sound86Action {
        let mut action = Sound86Action::default();
        let sync_irq = self.sync(cpu_cycles, cpu_freq_hz);
        let pcm_irq = self.pcm86.intrq(cpu_cycles);
        let (timer_irq, next_cycles) = self.opna.on_timer_a(cpu_freq_hz);
        action.timer_a = TimerUpdate::SetInterval(next_cycles);
        if sync_irq || pcm_irq || timer_irq {
            action.raise_irq = Some(self.irq);
        }
        action
    }

    pub fn on_timer_b(&mut self, cpu_cycles: u64, cpu_freq_hz: u64) -> Sound86Action {
        let mut action = Sound86Action::default();
        let sync_irq = self.sync(cpu_cycles, cpu_freq_hz);
        let pcm_irq = self.pcm86.intrq(cpu_cycles);
        let (timer_irq, next_cycles) = self.opna.on_timer_b(cpu_freq_hz);
        action.timer_b = TimerUpdate::SetInterval(next_cycles);
        if sync_irq || pcm_irq || timer_irq {
            action.raise_irq = Some(self.irq);
        }
        action
    }

    pub fn on_pcm86_irq_timer(&mut self, cpu_cycles: u64, cpu_freq_hz: u64) -> Sound86Action {
        let mut action = Sound86Action::default();
        let sync_irq = self.sync(cpu_cycles, cpu_freq_hz);
        let p_act = self.pcm86.on_irq_timer(cpu_cycles);
        if let Some(cyc) = p_act.schedule_irq_cycles {
            action.pcm86_timer = TimerUpdate::Start(cyc);
        } else if p_act.stop_irq_timer {
            action.pcm86_timer = TimerUpdate::Stop;
        }
        if sync_irq || p_act.raise_irq {
            action.raise_irq = Some(self.irq);
        }
        action
    }

    /// Catches up audio to `cpu_cycles` and mixes OPNA + 86PCM with PC-98 BEEP samples.
    pub fn drain_mixed_samples(
        &mut self,
        cpu_cycles: u64,
        cpu_freq_hz: u64,
        beep_samples: Vec<f32>,
    ) -> Vec<f32> {
        if self.sync(cpu_cycles, cpu_freq_hz) {
            self.pending_pcm_irq = true;
        }
        let mut out = std::mem::take(&mut self.sample_buffer);
        if out.len() < beep_samples.len() {
            out.resize(beep_samples.len(), 0.0);
        }
        for (dst, &beep) in out.iter_mut().zip(beep_samples.iter()) {
            *dst = (*dst + beep).clamp(-1.0, 1.0);
        }
        out
    }

    pub fn status_snapshot(&self, enabled: bool) -> Sound86StatusSnapshot {
        let (opna_status, opna_reg27, ta, tb, intr_bits) = self.opna.snapshot_fields();
        let (pcm_fifo, pcm_ext, pcm_dac, pcm_irq, pcm_realbuf) = self.pcm86.snapshot_fields();
        Sound86StatusSnapshot {
            enabled: u8::from(enabled),
            irq: self.irq,
            opna_status,
            opna_reg27,
            opna_timer_a_running: u8::from(ta),
            opna_timer_b_running: u8::from(tb),
            opna_intr_bits: intr_bits,
            pcm86_fifo: pcm_fifo,
            pcm86_extfunc: pcm_ext,
            pcm86_dactrl: pcm_dac,
            pcm86_irqflag: u8::from(pcm_irq),
            _pad: 0,
            pcm86_realbuf: pcm_realbuf,
        }
    }

    pub fn debug_summary(&self) -> String {
        format!("irq={} opna({})", self.irq, self.opna.debug_summary())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound86_extend_gating_and_timer_a_b_actions() {
        let mut snd = Pc98Sound86::new();
        snd.reset(false, 12, &[None, None, None, None, None, None], 10_000_000);

        // Before 0xA460 bit0=1, extended ports 0x18C/0x18E are disabled (read 0xFF)
        assert_eq!(snd.read_port(0xA460, 0, 10_000_000), 0x40);
        assert_eq!(snd.read_port(0x018C, 0, 10_000_000), 0xFF);
        assert_eq!(snd.read_port(0x018E, 0, 10_000_000), 0xFF);

        // Enable OPNA extended mode via 0xA460 <- 0x01
        snd.write_port(0xA460, 0x01, 0, 10_000_000);
        assert_eq!(snd.read_port(0xA460, 0, 10_000_000), 0x41);
        assert_ne!(snd.read_port(0x018C, 0, 10_000_000), 0xFF);

        // Start Timer A (NA = 1020 -> 4 ticks -> ~721 CPU cycles @ 10MHz) with IRQ enable
        snd.write_port(0x0188, 0x24, 100, 10_000_000);
        snd.write_port(0x018A, 0xFF, 110, 10_000_000);
        snd.write_port(0x0188, 0x25, 120, 10_000_000);
        snd.write_port(0x018A, 0x00, 130, 10_000_000);
        snd.write_port(0x0188, 0x27, 140, 10_000_000);
        let act = snd.write_port(0x018A, 0x05, 150, 10_000_000); // load + enable A
        match act.timer_a {
            TimerUpdate::Start(c) => {
                assert!((600..=900).contains(&c), "Unexpected Timer A cycles: {c}")
            }
            other => panic!("Expected TimerUpdate::Start, got {other:?}"),
        }

        // Fire Timer A -> status bit0 set + IRQ12 raised
        let fire = snd.on_timer_a(900, 10_000_000);
        assert_eq!(fire.raise_irq, Some(12));
        assert_eq!(snd.read_port(0x0188, 900, 10_000_000) & 0x01, 0x01);

        // Clear Timer A flag via reg 0x27 bit4
        let clr = snd.write_port(0x018A, 0x10, 950, 10_000_000);
        assert_eq!(clr.clear_irq, Some(12));
        assert_eq!(snd.read_port(0x0188, 950, 10_000_000) & 0x01, 0x00);
    }

    #[test]
    fn sound86_mixes_opna_and_beep_samples() {
        let mut snd = Pc98Sound86::new();
        snd.reset(false, 12, &[None, None, None, None, None, None], 10_000_000);

        // Play SSG Ch A tone
        snd.write_port(0x0188, 0x00, 0, 10_000_000);
        snd.write_port(0x018A, 0x1C, 0, 10_000_000);
        snd.write_port(0x0188, 0x01, 0, 10_000_000);
        snd.write_port(0x018A, 0x01, 0, 10_000_000);
        snd.write_port(0x0188, 0x07, 0, 10_000_000);
        snd.write_port(0x018A, 0xFE, 0, 10_000_000);
        snd.write_port(0x0188, 0x08, 0, 10_000_000);
        snd.write_port(0x018A, 0x0F, 0, 10_000_000);

        let beep = vec![0.1f32; 1600];
        let mixed = snd.drain_mixed_samples(166_667, 10_000_000, beep);
        assert_eq!(mixed.len(), 1600);
        let max_v = mixed.iter().fold(0.0f32, |a, &v| a.max(v));
        let min_v = mixed.iter().fold(0.0f32, |a, &v| a.min(v));
        assert!(
            max_v > 0.15 && min_v < 0.05,
            "Expected SSG+BEEP modulation: min={min_v}, max={max_v}"
        );
    }

    #[test]
    fn sound86_pcm_irq_clear_cancels_stale_sync_raise() {
        let mut snd = Pc98Sound86::new();
        snd.reset(false, 12, &[None, None, None, None, None, None], 10_000_000);

        // Configure 16-bit stereo, 44.1kHz, FIFO IRQ threshold = 128 bytes
        snd.write_port(0xA468, 0x08, 0, 10_000_000);
        snd.write_port(0xA468, 0x00, 0, 10_000_000);
        snd.write_port(0xA46A, 0x30, 0, 10_000_000);
        snd.write_port(0xA468, 0x20, 0, 10_000_000);
        snd.write_port(0xA46A, 0x00, 0, 10_000_000);
        for _ in 0..256 {
            snd.write_port(0xA46C, 0x10, 0, 10_000_000);
        }
        // Start playback with IRQ enabled and bit 4 high so writing 0xA0 triggers a falling-edge ack
        snd.write_port(0xA468, 0xB0, 0, 10_000_000);

        // Advance past threshold so sync() raises PCM IRQ, while the same write clears bit 4 (1 -> 0)
        let clr = snd.write_port(0xA468, 0xA0, 15_000, 10_000_000);
        assert_eq!(clr.clear_irq, Some(12));
        assert_eq!(clr.raise_irq, None);
        assert_eq!(snd.read_port(0xA468, 15_000, 10_000_000) & 0x10, 0x00);
    }
}
