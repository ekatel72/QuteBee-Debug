// SPDX-License-Identifier: GPL-2.0-or-later
//
// SoundFont 2 (.sf2) software MIDI synthesizer built on `rustysynth` (MIT),
// with full MIDI 1.0 stream parsing, GM / Roland GS / Yamaha XG mode handling,
// preset-aware bank resolution, streaming large-SF2 loading/caching, and
// analysis-friendly raw/decoded MIDI trace ring buffers.

use crate::types::SAMPLE_RATE;

use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

use std::collections::{BTreeMap, VecDeque};

use std::fmt;

use std::fs::{self, File};

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use std::path::{Path, PathBuf};

use std::sync::{Arc, Mutex, OnceLock};

use std::time::SystemTime;

/// Buffered I/O capacity for streaming large SoundFont 2 files (e.g. 395MB Timbres of Heaven).
const SF2_READ_BUF_BYTES: usize = 4 * 1024 * 1024;

/// Upper cap for un-drained audio buffer (1 second of stereo 48kHz).
const MAX_BUFFERED_SAMPLES: usize = (SAMPLE_RATE as usize) * 2;

const MAX_SYNC_FRAMES_PER_CALL: usize = 4800;

const MAX_SYSEX_LEN: usize = 4096;

const MAX_TRACE_RAW_BYTES: usize = 4096;

const MAX_TRACE_EVENTS: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MidiMode {
    #[default]
    Gm,
    Gs,
    Xg,
}

impl MidiMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Gm => "GM",
            Self::Gs => "GS",
            Self::Xg => "XG",
        }
    }
}

/// Compact lookup table of `(bank, program)` pairs present in a SoundFont 2 file.
#[derive(Debug, Clone, Default)]
pub struct Sf2PresetSet {
    /// Map from SF2 bank number (`0..=65535`) to 128-bit bitmask of available programs (`0..=127`).
    banks: BTreeMap<u16, u128>,
}

impl Sf2PresetSet {
    pub fn insert(&mut self, bank: u16, program: u8) {
        if program < 128 {
            *self.banks.entry(bank).or_insert(0) |= 1u128 << program;
        }
    }

    #[inline]
    pub fn contains(&self, bank: u16, program: u8) -> bool {
        if program >= 128 {
            return false;
        }
        self.banks
            .get(&bank)
            .is_some_and(|mask| (*mask & (1u128 << program)) != 0)
    }

    #[inline]
    pub fn has_bank(&self, bank: u16) -> bool {
        self.banks.contains_key(&bank)
    }

    pub fn preset_count(&self) -> usize {
        self.banks.values().map(|m| m.count_ones() as usize).sum()
    }

    pub fn bank_count(&self) -> usize {
        self.banks.len()
    }
}

/// Lightweight metadata extracted from an `.sf2` file without reading the `smpl` audio pool.
#[derive(Debug, Clone)]
pub struct Sf2Metadata {
    pub name: String,
    pub version_major: u16,
    pub version_minor: u16,
    pub file_size: u64,
    pub preset_count: usize,
    pub bank_count: usize,
    pub has_sm24: bool,
    pub presets: Sf2PresetSet,
}

impl Sf2Metadata {
    pub fn size_label(&self) -> String {
        let mib = self.file_size as f64 / (1024.0 * 1024.0);
        if mib >= 1.0 {
            format!("{mib:.1} MiB")
        } else {
            format!("{:.1} KiB", self.file_size as f64 / 1024.0)
        }
    }
}

/// Cloneable handle to a loaded SoundFont 2 bank. Cloning is O(1) (`Arc::clone`).
#[derive(Clone)]
pub struct LoadedSoundFont {
    inner: Arc<LoadedSoundFontInner>,
}

impl LoadedSoundFont {
    pub fn metadata(&self) -> &Sf2Metadata {
        &self.inner.metadata
    }

    pub fn path(&self) -> Option<&Path> {
        self.inner.path.as_deref()
    }

    fn sound_font(&self) -> &Arc<SoundFont> {
        &self.inner.sound_font
    }
}

impl fmt::Debug for LoadedSoundFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadedSoundFont")
            .field("name", &self.inner.metadata.name)
            .field("file_size", &self.inner.metadata.file_size)
            .field("presets", &self.inner.metadata.preset_count)
            .field("path", &self.inner.path)
            .finish()
    }
}

/// Raw MIDI byte recorded for analysis / debugging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiRawByteRecord {
    pub cpu_cycles: u64,
    pub byte: u8,
}

/// Decoded MIDI event recorded for analysis / debugging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MidiDecodedEvent {
    NoteOff {
        ch: u8,
        key: u8,
        vel: u8,
    },
    NoteOn {
        ch: u8,
        key: u8,
        vel: u8,
    },
    PolyPressure {
        ch: u8,
        key: u8,
        val: u8,
    },
    ControlChange {
        ch: u8,
        cc: u8,
        val: u8,
    },
    ProgramChange {
        ch: u8,
        program: u8,
        resolved_bank: u16,
    },
    ChannelPressure {
        ch: u8,
        val: u8,
    },
    PitchBend {
        ch: u8,
        lsb: u8,
        msb: u8,
    },
    SysExReset(MidiMode),
    SysExRaw(Vec<u8>),
    SystemRealtime(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiEventRecord {
    pub cpu_cycles: u64,
    pub event: MidiDecodedEvent,
}

pub struct Sf2Synth {
    loaded_sf: Option<LoadedSoundFont>,
    synth: Option<Synthesizer>,
    last_error: Option<String>,
    mode: MidiMode,
    channels: [ChannelState; 16],
    // MIDI stream parser state
    running_status: u8,
    data_buf: [u8; 2],
    data_len: u8,
    expected_data: u8,
    in_sysex: bool,
    sysex_buf: Vec<u8>,
    // Audio timing & mixing buffers
    last_audio_cycle: u64,
    sample_frac: f64,
    sample_buffer: Vec<f32>,
    left_scratch: Vec<f32>,
    right_scratch: Vec<f32>,
    gain: f32,
    sysex_master_volume: f32,
    has_midi_activity: bool,
    // Analysis fork trace buffers
    raw_trace: VecDeque<MidiRawByteRecord>,
    event_trace: VecDeque<MidiEventRecord>,
}

impl Sf2Synth {
    pub fn new() -> Self {
        Self {
            loaded_sf: None,
            synth: None,
            last_error: None,
            mode: MidiMode::Gm,
            channels: Self::default_channels(),
            running_status: 0,
            data_buf: [0; 2],
            data_len: 0,
            expected_data: 0,
            in_sysex: false,
            sysex_buf: Vec::with_capacity(64),
            last_audio_cycle: 0,
            sample_frac: 0.0,
            sample_buffer: Vec::with_capacity(4096),
            left_scratch: Vec::with_capacity(1024),
            right_scratch: Vec::with_capacity(1024),
            gain: 1.0,
            sysex_master_volume: 1.0,
            has_midi_activity: false,
            raw_trace: VecDeque::new(),
            event_trace: VecDeque::new(),
        }
    }

    pub fn load_soundfont_path(&mut self, path: &Path) -> Result<(), String> {
        match load_sf2_file(path) {
            Ok(loaded) => {
                self.set_loaded_soundfont(Some(loaded))?;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                self.last_error = Some(err.clone());
                Err(err)
            }
        }
    }

    pub fn set_loaded_soundfont(&mut self, loaded: Option<LoadedSoundFont>) -> Result<(), String> {
        self.sample_buffer.clear();
        self.has_midi_activity = false;
        match loaded {
            Some(sf) => {
                let settings = SynthesizerSettings::new(SAMPLE_RATE as i32);
                let mut synth = Synthesizer::new(sf.sound_font(), &settings)
                    .map_err(|e| format!("Failed to initialize rustysynth: {e}"))?;
                synth.set_master_volume(self.sysex_master_volume);
                self.synth = Some(synth);
                self.loaded_sf = Some(sf);
                self.last_error = None;
                // Re-apply current channel programs/banks onto the newly loaded SF2
                self.reapply_channel_programs();
                Ok(())
            }
            None => {
                self.synth = None;
                self.loaded_sf = None;
                self.last_error = None;
                Ok(())
            }
        }
    }

    pub fn clear_soundfont(&mut self) {
        let _ = self.set_loaded_soundfont(None);
    }

    pub fn has_soundfont(&self) -> bool {
        self.synth.is_some()
    }

    pub fn soundfont_metadata(&self) -> Option<&Sf2Metadata> {
        self.loaded_sf.as_ref().map(LoadedSoundFont::metadata)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn midi_mode(&self) -> MidiMode {
        self.mode
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.gain = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            1.0
        };
    }

    pub fn reset_keep_soundfont(&mut self) {
        self.mode = MidiMode::Gm;
        self.channels = Self::default_channels();
        self.running_status = 0;
        self.data_len = 0;
        self.expected_data = 0;
        self.in_sysex = false;
        self.sysex_buf.clear();
        self.last_audio_cycle = 0;
        self.sample_frac = 0.0;
        self.sample_buffer.clear();
        self.sysex_master_volume = 1.0;
        self.has_midi_activity = false;
        if let Some(synth) = self.synth.as_mut() {
            synth.reset();
            synth.set_master_volume(1.0);
        }
    }

    pub fn all_notes_off(&mut self, immediate: bool) {
        if let Some(synth) = self.synth.as_mut() {
            synth.note_off_all(immediate);
        }
    }

    pub fn on_reset_cycles(&mut self, cpu_cycles: u64) {
        if cpu_cycles < self.last_audio_cycle {
            self.last_audio_cycle = cpu_cycles;
            self.sample_frac = 0.0;
        }
    }

    pub fn recent_raw_bytes(&self) -> &VecDeque<MidiRawByteRecord> {
        &self.raw_trace
    }

    pub fn recent_events(&self) -> &VecDeque<MidiEventRecord> {
        &self.event_trace
    }

    pub fn clear_trace_buffers(&mut self) {
        self.raw_trace.clear();
        self.event_trace.clear();
    }

    /// Feeds one raw MIDI byte from MPU-PC98II into the parser and synthesizer.
    pub fn write_midi_byte(&mut self, byte: u8, cpu_cycles: u64, cpu_freq_hz: u64) {
        self.push_raw_trace(cpu_cycles, byte);

        // System Real-Time messages (0xF8..=0xFF) can be interleaved anywhere without
        // disturbing Running Status or SysEx collection.
        if byte >= 0xF8 {
            self.push_event_trace(cpu_cycles, MidiDecodedEvent::SystemRealtime(byte));
            if byte == 0xFF {
                self.sync(cpu_cycles, cpu_freq_hz);
                self.reset_midi_state(MidiMode::Gm);
            }
            return;
        }

        // Status byte (bit 7 == 1)
        if (byte & 0x80) != 0 {
            if byte == 0xF0 {
                self.running_status = 0;
                self.data_len = 0;
                self.expected_data = 0;
                self.in_sysex = true;
                self.sysex_buf.clear();
                self.sysex_buf.push(0xF0);
                return;
            }
            if byte == 0xF7 {
                if self.in_sysex {
                    self.sysex_buf.push(0xF7);
                    self.in_sysex = false;
                    let sysex = std::mem::take(&mut self.sysex_buf);
                    self.sync(cpu_cycles, cpu_freq_hz);
                    self.handle_sysex(&sysex, cpu_cycles);
                }
                self.running_status = 0;
                self.data_len = 0;
                self.expected_data = 0;
                return;
            }

            // Any other non-realtime status byte implicitly terminates an unterminated SysEx.
            if self.in_sysex {
                self.in_sysex = false;
                self.sysex_buf.clear();
            }

            if byte >= 0xF0 {
                // System Common clears Running Status.
                self.running_status = 0;
                self.data_len = 0;
                self.expected_data = match byte {
                    0xF1 | 0xF3 => 1,
                    0xF2 => 2,
                    _ => 0,
                };
            } else {
                // Channel Voice (0x80..=0xEF) sets Running Status.
                self.running_status = byte;
                self.data_len = 0;
                self.expected_data = match byte & 0xF0 {
                    0xC0 | 0xD0 => 1,
                    _ => 2,
                };
            }
            return;
        }

        // Data byte (0x00..=0x7F)
        if self.in_sysex {
            if self.sysex_buf.len() < MAX_SYSEX_LEN {
                self.sysex_buf.push(byte);
            }
            return;
        }

        if self.expected_data == 0 {
            return;
        }

        self.data_buf[self.data_len as usize] = byte;
        self.data_len += 1;

        if self.data_len >= self.expected_data {
            let d1 = self.data_buf[0];
            let d2 = if self.expected_data >= 2 {
                self.data_buf[1]
            } else {
                0
            };
            self.data_len = 0;

            if self.running_status != 0 {
                self.sync(cpu_cycles, cpu_freq_hz);
                self.handle_channel_message(self.running_status, d1, d2, cpu_cycles);
            } else {
                // System Common finished
                self.expected_data = 0;
            }
        }
    }

    /// Synchronizes SF2 synthesis up to `cpu_cycles`.
    pub fn sync(&mut self, cpu_cycles: u64, cpu_freq_hz: u64) {
        if cpu_freq_hz == 0 {
            self.last_audio_cycle = cpu_cycles;
            return;
        }
        let elapsed = cpu_cycles.saturating_sub(self.last_audio_cycle);
        self.last_audio_cycle = cpu_cycles;
        let exact = (elapsed as f64 / cpu_freq_hz as f64) * SAMPLE_RATE + self.sample_frac;
        let frames = exact.floor() as usize;
        self.sample_frac = exact - frames as f64;
        if frames == 0 {
            return;
        }
        let capped = frames.min(MAX_SYNC_FRAMES_PER_CALL);
        self.render_frames(capped);
    }

    /// Catches up synthesis to `cpu_cycles` and mixes interleaved stereo `f32` samples into `out`.
    pub fn mix_into_samples(&mut self, cpu_cycles: u64, cpu_freq_hz: u64, out: &mut Vec<f32>) {
        self.sync(cpu_cycles, cpu_freq_hz);
        if self.sample_buffer.is_empty() {
            return;
        }
        let midi_samples = std::mem::take(&mut self.sample_buffer);
        if out.len() < midi_samples.len() {
            out.resize(midi_samples.len(), 0.0);
        }
        for (dst, &src) in out.iter_mut().zip(midi_samples.iter()) {
            *dst = (*dst + src).clamp(-1.0, 1.0);
        }
    }

    fn default_channels() -> [ChannelState; 16] {
        std::array::from_fn(|ch| ChannelState::new(ch == 9))
    }

    fn push_raw_trace(&mut self, cpu_cycles: u64, byte: u8) {
        if self.raw_trace.len() >= MAX_TRACE_RAW_BYTES {
            self.raw_trace.pop_front();
        }
        self.raw_trace
            .push_back(MidiRawByteRecord { cpu_cycles, byte });
    }

    fn push_event_trace(&mut self, cpu_cycles: u64, event: MidiDecodedEvent) {
        if self.event_trace.len() >= MAX_TRACE_EVENTS {
            self.event_trace.pop_front();
        }
        self.event_trace
            .push_back(MidiEventRecord { cpu_cycles, event });
    }

    fn reset_midi_state(&mut self, mode: MidiMode) {
        self.mode = mode;
        self.channels = Self::default_channels();
        self.sysex_master_volume = 1.0;
        if let Some(synth) = self.synth.as_mut() {
            synth.reset();
            synth.set_master_volume(1.0);
        }
    }

    /// Roland GS part-number to 0-based MIDI channel mapping:
    /// Part 10 (`p=0`) -> ch 9, Parts 1..9 (`p=1..9`) -> ch 0..8, Parts 11..16 (`p=10..15`) -> ch 10..15.
    #[inline]
    fn gs_part_to_channel(part: u8) -> usize {
        match part & 0x0F {
            0 => 9,
            1..=9 => (part - 1) as usize,
            x => x as usize,
        }
    }

    fn handle_sysex(&mut self, data: &[u8], cpu_cycles: u64) {
        // GM System On / GM2 System On / GM System Off: F0 7E <dev> 09 <subid> F7
        if data.len() >= 6 && data[1] == 0x7E && data[3] == 0x09 {
            if let 0x01..=0x03 = data[4] {
                self.reset_midi_state(MidiMode::Gm);
                self.push_event_trace(cpu_cycles, MidiDecodedEvent::SysExReset(MidiMode::Gm));
                return;
            }
        }

        // Universal Real-Time Master Volume: F0 7F <dev> 04 01 <lsb> <msb> F7
        if data.len() >= 8 && data[1] == 0x7F && data[3] == 0x04 && data[4] == 0x01 {
            let msb = data[6] & 0x7F;
            self.sysex_master_volume = f32::from(msb) / 127.0;
            if let Some(synth) = self.synth.as_mut() {
                synth.set_master_volume(self.sysex_master_volume);
            }
            self.push_event_trace(cpu_cycles, MidiDecodedEvent::SysExRaw(data.to_vec()));
            return;
        }

        // Roland GS DT1: F0 41 <dev> 42 12 <addr_hi> <addr_mid> <addr_lo> <val...> <cs> F7
        if data.len() >= 10 && data[1] == 0x41 && data[3] == 0x42 && data[4] == 0x12 {
            let addr_hi = data[5];
            let addr_mid = data[6];
            let addr_lo = data[7];
            let val = data[8];

            // GS Reset (40 00 7F 00) or SC-88 System Mode Set (00 00 7F 00/01)
            if (addr_hi == 0x40 || addr_hi == 0x00) && addr_mid == 0x00 && addr_lo == 0x7F {
                self.reset_midi_state(MidiMode::Gs);
                self.push_event_trace(cpu_cycles, MidiDecodedEvent::SysExReset(MidiMode::Gs));
                return;
            }
            // GS Master Volume (40 00 04 vv)
            if addr_hi == 0x40 && addr_mid == 0x00 && addr_lo == 0x04 {
                self.sysex_master_volume = f32::from(val & 0x7F) / 127.0;
                if let Some(synth) = self.synth.as_mut() {
                    synth.set_master_volume(self.sysex_master_volume);
                }
            }
            // GS USE FOR RHYTHM PART (40 1p 15 vv): vv==0 normal, vv==1/2 Drum Map 1/2
            if addr_hi == 0x40 && (addr_mid & 0xF0) == 0x10 && addr_lo == 0x15 {
                let ch = Self::gs_part_to_channel(addr_mid & 0x0F);
                self.channels[ch].is_drum = (val & 0x03) != 0;
                self.apply_program_to_synth(ch);
            }

            self.push_event_trace(cpu_cycles, MidiDecodedEvent::SysExRaw(data.to_vec()));
            return;
        }

        // Yamaha XG Parameter Change: F0 43 <dev> 4C <addr_hi> <addr_mid> <addr_lo> <val> F7
        if data.len() >= 9 && data[1] == 0x43 && data[3] == 0x4C {
            let addr_hi = data[4];
            let addr_mid = data[5];
            let addr_lo = data[6];
            let val = data[7];

            // XG System On (00 00 7E 00) or XG All Parameter Reset (00 00 7F 00)
            if addr_hi == 0x00 && addr_mid == 0x00 && (addr_lo == 0x7E || addr_lo == 0x7F) {
                self.reset_midi_state(MidiMode::Xg);
                self.push_event_trace(cpu_cycles, MidiDecodedEvent::SysExReset(MidiMode::Xg));
                return;
            }
            // XG Master Volume (00 00 04 vv)
            if addr_hi == 0x00 && addr_mid == 0x00 && addr_lo == 0x04 {
                self.sysex_master_volume = f32::from(val & 0x7F) / 127.0;
                if let Some(synth) = self.synth.as_mut() {
                    synth.set_master_volume(self.sysex_master_volume);
                }
            }
            // XG Part Mode (08 <part> 07 <mode>): 0=Normal, 1..=5=Drum/Drum S1..S4
            if addr_hi == 0x08 && addr_mid < 16 && addr_lo == 0x07 {
                let ch = addr_mid as usize;
                self.channels[ch].is_drum = val != 0;
                self.apply_program_to_synth(ch);
            }

            self.push_event_trace(cpu_cycles, MidiDecodedEvent::SysExRaw(data.to_vec()));
            return;
        }

        self.push_event_trace(cpu_cycles, MidiDecodedEvent::SysExRaw(data.to_vec()));
    }

    fn resolve_bank_and_program(&self, ch: usize) -> (u16, u8) {
        let state = self.channels[ch];
        let presets = self.loaded_sf.as_ref().map(|sf| &sf.metadata().presets);
        let has = |bank: u16, prog: u8| -> bool {
            presets.map_or(bank == 0 || bank == 128, |p| p.contains(bank, prog))
        };

        // 1. Explicit XG SFX Kit (MSB=126)
        if self.mode == MidiMode::Xg && state.bank_msb == 126 {
            if has(126, state.program) {
                return (126, state.program);
            }
            if has(128, 56) {
                return (128, 56); // GS SFX Kit fallback
            }
            return (128, 0);
        }

        // 2. Drum channels: ch 9, GS rhythm part, XG MSB=127, GM2 MSB=120
        let is_drum_req = state.is_drum
            || (self.mode == MidiMode::Xg && state.bank_msb == 127)
            || state.bank_msb == 120;
        if is_drum_req {
            if has(128, state.program) {
                return (128, state.program);
            }
            return (128, 0); // Standard GM drum kit fallback
        }

        // 3. Melodic bank selection by active MIDI standard
        match self.mode {
            MidiMode::Gm => {
                if state.bank_msb == 121 && state.bank_lsb != 0 {
                    let b = u16::from(state.bank_lsb);
                    if has(b, state.program) {
                        return (b, state.program);
                    }
                }
                (0, state.program)
            }
            MidiMode::Gs => {
                let msb = u16::from(state.bank_msb);
                if msb != 0 && has(msb, state.program) {
                    (msb, state.program)
                } else {
                    (0, state.program)
                }
            }
            MidiMode::Xg => {
                let msb = u16::from(state.bank_msb);
                let lsb = u16::from(state.bank_lsb);
                if msb == 0 {
                    // XG melodic variations use CC#32 (LSB).
                    if lsb != 0 && has(lsb, state.program) {
                        (lsb, state.program)
                    } else {
                        (0, state.program)
                    }
                } else if has(msb, state.program) {
                    // e.g. XG SFX Bank 64
                    (msb, state.program)
                } else if lsb != 0 && has(lsb, state.program) {
                    (lsb, state.program)
                } else {
                    (0, state.program)
                }
            }
        }
    }

    fn apply_program_to_synth(&mut self, ch: usize) -> u16 {
        let (effective_bank, effective_prog) = self.resolve_bank_and_program(ch);
        if let Some(synth) = self.synth.as_mut() {
            // Note on rustysynth / MeltySynth internals:
            // Channel 9 (`PERCUSSION_CHANNEL`) automatically adds +128 inside `set_bank(val)`,
            // so Bank 128 on channel 9 must be passed as `0`, whereas non-9 channels receive
            // `effective_bank` directly (including `128` for GS/XG extra drum channels).
            let synth_bank = if ch == Synthesizer::PERCUSSION_CHANNEL {
                effective_bank.saturating_sub(128) as i32
            } else {
                effective_bank as i32
            };
            synth.process_midi_message(ch as i32, 0xB0, 0x00, synth_bank);
            synth.process_midi_message(ch as i32, 0xC0, i32::from(effective_prog), 0);
        }
        effective_bank
    }

    fn reapply_channel_programs(&mut self) {
        for ch in 0..16 {
            self.apply_program_to_synth(ch);
        }
    }

    fn handle_channel_message(&mut self, status: u8, d1: u8, d2: u8, cpu_cycles: u64) {
        let cmd = status & 0xF0;
        let ch = (status & 0x0F) as usize;
        self.has_midi_activity = true;

        match cmd {
            0x80 => {
                self.push_event_trace(
                    cpu_cycles,
                    MidiDecodedEvent::NoteOff {
                        ch: ch as u8,
                        key: d1,
                        vel: d2,
                    },
                );
                if let Some(synth) = self.synth.as_mut() {
                    synth.process_midi_message(ch as i32, 0x80, i32::from(d1), i32::from(d2));
                }
            }
            0x90 => {
                self.push_event_trace(
                    cpu_cycles,
                    MidiDecodedEvent::NoteOn {
                        ch: ch as u8,
                        key: d1,
                        vel: d2,
                    },
                );
                if let Some(synth) = self.synth.as_mut() {
                    synth.process_midi_message(ch as i32, 0x90, i32::from(d1), i32::from(d2));
                }
            }
            0xA0 => {
                self.push_event_trace(
                    cpu_cycles,
                    MidiDecodedEvent::PolyPressure {
                        ch: ch as u8,
                        key: d1,
                        val: d2,
                    },
                );
            }
            0xB0 => {
                self.push_event_trace(
                    cpu_cycles,
                    MidiDecodedEvent::ControlChange {
                        ch: ch as u8,
                        cc: d1,
                        val: d2,
                    },
                );
                match d1 {
                    0x00 => {
                        // Bank Select MSB (applied upon next Program Change)
                        self.channels[ch].bank_msb = d2;
                    }
                    0x20 => {
                        // Bank Select LSB (applied upon next Program Change)
                        self.channels[ch].bank_lsb = d2;
                    }
                    _ => {
                        if let Some(synth) = self.synth.as_mut() {
                            synth.process_midi_message(
                                ch as i32,
                                0xB0,
                                i32::from(d1),
                                i32::from(d2),
                            );
                        }
                    }
                }
            }
            0xC0 => {
                self.channels[ch].program = d1;
                let resolved_bank = self.apply_program_to_synth(ch);
                self.push_event_trace(
                    cpu_cycles,
                    MidiDecodedEvent::ProgramChange {
                        ch: ch as u8,
                        program: d1,
                        resolved_bank,
                    },
                );
            }
            0xD0 => {
                self.push_event_trace(
                    cpu_cycles,
                    MidiDecodedEvent::ChannelPressure {
                        ch: ch as u8,
                        val: d1,
                    },
                );
            }
            0xE0 => {
                self.push_event_trace(
                    cpu_cycles,
                    MidiDecodedEvent::PitchBend {
                        ch: ch as u8,
                        lsb: d1,
                        msb: d2,
                    },
                );
                if let Some(synth) = self.synth.as_mut() {
                    synth.process_midi_message(ch as i32, 0xE0, i32::from(d1), i32::from(d2));
                }
            }
            _ => {}
        }
    }

    fn render_frames(&mut self, frames: usize) {
        if frames == 0 || self.synth.is_none() || !self.has_midi_activity {
            return;
        }
        let samples = frames * 2;
        if self.left_scratch.len() < frames {
            self.left_scratch.resize(frames, 0.0);
        }
        if self.right_scratch.len() < frames {
            self.right_scratch.resize(frames, 0.0);
        }

        let left = &mut self.left_scratch[..frames];
        let right = &mut self.right_scratch[..frames];
        if let Some(synth) = self.synth.as_mut() {
            synth.render(left, right);
        }

        if self.sample_buffer.len() + samples > MAX_BUFFERED_SAMPLES {
            let overflow = (self.sample_buffer.len() + samples) - MAX_BUFFERED_SAMPLES;
            let drop_cnt = overflow.min(self.sample_buffer.len()) & !1;
            self.sample_buffer.drain(0..drop_cnt);
        }

        let gain = self.gain;
        for i in 0..frames {
            self.sample_buffer.push((left[i] * gain).clamp(-1.0, 1.0));
            self.sample_buffer.push((right[i] * gain).clamp(-1.0, 1.0));
        }
    }
}

impl Default for Sf2Synth {
    fn default() -> Self {
        Self::new()
    }
}

struct LoadedSoundFontInner {
    sound_font: Arc<SoundFont>,
    metadata: Sf2Metadata,
    path: Option<PathBuf>,
}

#[derive(Clone, PartialEq, Eq)]
struct Sf2CacheKey {
    canonical_path: PathBuf,
    file_size: u64,
    modified: Option<SystemTime>,
}

struct Sf2CacheEntry {
    key: Sf2CacheKey,
    loaded: LoadedSoundFont,
}

/// Zero-copy streaming SF2 sanitizer used ONLY as a fallback if direct `SoundFont::new()`
/// rejects a quirky SoundFont (e.g. 24-bit `sm24` chunk, empty copyright presets in `phdr`,
/// ROM flag `0x8000` in `shdr`, or out-of-range loop markers).
///
/// The large `smpl` PCM payload is streamed directly from disk via `BufReader<File>`
/// without ever duplicating it into RAM.
struct SanitizingSf2Reader {
    prefix: Vec<u8>,
    prefix_pos: usize,
    smpl_reader: BufReader<File>,
    smpl_remaining: usize,
    suffix: Vec<u8>,
    suffix_pos: usize,
}

impl SanitizingSf2Reader {
    fn open(path: &Path) -> Result<Self, String> {
        let meta = fs::metadata(path).map_err(|e| format!("stat failed: {e}"))?;
        let file_size = meta.len();
        let mut file = File::open(path).map_err(|e| format!("open failed: {e}"))?;

        let riff = read_fourcc(&mut file).map_err(|e| format!("RIFF read failed: {e}"))?;
        let riff_size =
            read_exact_u32_le(&mut file).map_err(|e| format!("RIFF size failed: {e}"))?;
        let form = read_fourcc(&mut file).map_err(|e| format!("form read failed: {e}"))?;
        if &riff != b"RIFF" || &form != b"sfbk" {
            return Err("Not a RIFF/sfbk file".to_string());
        }
        let riff_end = (8u64 + u64::from(riff_size)).min(file_size);

        let mut info_body: Option<Vec<u8>> = None;
        let mut smpl_offset: Option<u64> = None;
        let mut smpl_size: u32 = 0;
        let mut pdta_subchunks: Vec<([u8; 4], Vec<u8>)> = Vec::new();

        while file.stream_position().unwrap_or(riff_end) + 8 <= riff_end {
            let cpos = file
                .stream_position()
                .map_err(|e| format!("seek error: {e}"))?;
            let ckid = read_fourcc(&mut file).map_err(|e| format!("chunk id error: {e}"))?;
            let cksz =
                read_exact_u32_le(&mut file).map_err(|e| format!("chunk size error: {e}"))?;
            let next = cpos
                .saturating_add(8)
                .saturating_add(u64::from(cksz))
                .saturating_add(u64::from(cksz & 1));

            if &ckid == b"LIST" && cksz >= 4 {
                let ltype = read_fourcc(&mut file).map_err(|e| format!("LIST type error: {e}"))?;
                let lend = (cpos + 8 + u64::from(cksz)).min(riff_end);
                match &ltype {
                    b"INFO" => {
                        let body_len = (cksz - 4) as usize;
                        let mut buf = vec![0u8; body_len];
                        file.read_exact(&mut buf)
                            .map_err(|e| format!("INFO read failed: {e}"))?;
                        info_body = Some(buf);
                    }
                    b"sdta" => {
                        while file.stream_position().unwrap_or(lend) + 8 <= lend {
                            let spos = file.stream_position().unwrap_or(lend);
                            let sid = read_fourcc(&mut file)
                                .map_err(|e| format!("sdta subchunk id error: {e}"))?;
                            let ssz = read_exact_u32_le(&mut file)
                                .map_err(|e| format!("sdta subchunk size error: {e}"))?;
                            if &sid == b"smpl" {
                                smpl_offset = Some(spos + 8);
                                smpl_size = ssz & !1; // Ensure even number of bytes for 16-bit samples
                            }
                            let snext = spos
                                .saturating_add(8)
                                .saturating_add(u64::from(ssz))
                                .saturating_add(u64::from(ssz & 1));
                            file.seek(SeekFrom::Start(snext))
                                .map_err(|e| format!("sdta seek failed: {e}"))?;
                        }
                    }
                    b"pdta" => {
                        while file.stream_position().unwrap_or(lend) + 8 <= lend {
                            let spos = file.stream_position().unwrap_or(lend);
                            let sid = read_fourcc(&mut file)
                                .map_err(|e| format!("pdta subchunk id error: {e}"))?;
                            let ssz = read_exact_u32_le(&mut file)
                                .map_err(|e| format!("pdta subchunk size error: {e}"))?;
                            let mut data = vec![0u8; ssz as usize];
                            file.read_exact(&mut data)
                                .map_err(|e| format!("pdta subchunk read failed: {e}"))?;
                            pdta_subchunks.push((sid, data));
                            let snext = spos
                                .saturating_add(8)
                                .saturating_add(u64::from(ssz))
                                .saturating_add(u64::from(ssz & 1));
                            file.seek(SeekFrom::Start(snext))
                                .map_err(|e| format!("pdta seek failed: {e}"))?;
                        }
                    }
                    _ => {}
                }
            }
            if next <= cpos {
                break;
            }
            file.seek(SeekFrom::Start(next))
                .map_err(|e| format!("top-level seek failed: {e}"))?;
        }

        let Some(smpl_off) = smpl_offset else {
            return Err("Missing 'smpl' chunk in SoundFont".to_string());
        };
        let smpl_samples = smpl_size / 2;
        let info_data = info_body.unwrap_or_default();

        // Sanitize `phdr` (drop empty presets) and `shdr` (clear ROM bits & clamp loop bounds).
        for (sid, data) in &mut pdta_subchunks {
            if sid == b"phdr" && data.len() >= 76 && data.len().is_multiple_of(38) {
                let n = data.len() / 38;
                let mut filtered = Vec::with_capacity(data.len());
                for i in 0..(n - 1) {
                    let off = i * 38;
                    let b0 = u16::from_le_bytes([data[off + 24], data[off + 25]]);
                    let b1 = u16::from_le_bytes([data[off + 38 + 24], data[off + 38 + 25]]);
                    if b1 > b0 {
                        filtered.extend_from_slice(&data[off..off + 38]);
                    }
                }
                // Keep trailing EOP sentinel record
                filtered.extend_from_slice(&data[(n - 1) * 38..]);
                *data = filtered;
            } else if sid == b"shdr" && data.len() >= 92 && data.len().is_multiple_of(46) {
                let n = data.len() / 46;
                for i in 0..(n - 1) {
                    let off = i * 46;
                    let mut st = u32::from_le_bytes([
                        data[off + 20],
                        data[off + 21],
                        data[off + 22],
                        data[off + 23],
                    ]);
                    let mut en = u32::from_le_bytes([
                        data[off + 24],
                        data[off + 25],
                        data[off + 26],
                        data[off + 27],
                    ]);
                    let mut ls = u32::from_le_bytes([
                        data[off + 28],
                        data[off + 29],
                        data[off + 30],
                        data[off + 31],
                    ]);
                    let mut le = u32::from_le_bytes([
                        data[off + 32],
                        data[off + 33],
                        data[off + 34],
                        data[off + 35],
                    ]);
                    let mut sr = u32::from_le_bytes([
                        data[off + 36],
                        data[off + 37],
                        data[off + 38],
                        data[off + 39],
                    ]);
                    let mut stype = u16::from_le_bytes([data[off + 44], data[off + 45]]);

                    if en > smpl_samples {
                        en = smpl_samples;
                    }
                    if st >= en {
                        st = en.saturating_sub(1);
                    }
                    if ls < st || ls > en {
                        ls = st;
                    }
                    if le < ls || le > en {
                        le = en;
                    }
                    if sr == 0 {
                        sr = 44100;
                    }
                    if (stype & 0x8000) != 0 {
                        stype &= 0x7FFF;
                    }
                    if stype == 0 {
                        stype = 1; // MonoSample
                    }

                    data[off + 20..off + 24].copy_from_slice(&st.to_le_bytes());
                    data[off + 24..off + 28].copy_from_slice(&en.to_le_bytes());
                    data[off + 28..off + 32].copy_from_slice(&ls.to_le_bytes());
                    data[off + 32..off + 36].copy_from_slice(&le.to_le_bytes());
                    data[off + 36..off + 40].copy_from_slice(&sr.to_le_bytes());
                    data[off + 44..off + 46].copy_from_slice(&stype.to_le_bytes());
                }
            }
        }

        // Reassemble `pdta` payload
        let mut pdta_body = Vec::new();
        for (sid, data) in &pdta_subchunks {
            pdta_body.extend_from_slice(sid);
            pdta_body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            pdta_body.extend_from_slice(data);
            if (data.len() & 1) != 0 {
                pdta_body.push(0);
            }
        }

        let info_list_size = 4u64 + info_data.len() as u64;
        let info_padded = info_list_size + (info_list_size & 1);
        let sdta_list_size = 4u64 + 8u64 + u64::from(smpl_size);
        let pdta_list_size = 4u64 + pdta_body.len() as u64;
        let pdta_padded = pdta_list_size + (pdta_list_size & 1);
        let total_riff_size = 4u64 + (8 + info_padded) + (8 + sdta_list_size) + (8 + pdta_padded);
        if total_riff_size > u64::from(u32::MAX) {
            return Err("SoundFont exceeds 4 GiB RIFF size limit".to_string());
        }

        // Build prefix: RIFF + INFO + sdta header + smpl header
        let mut prefix = Vec::with_capacity(64 + info_data.len());
        prefix.extend_from_slice(b"RIFF");
        prefix.extend_from_slice(&(total_riff_size as u32).to_le_bytes());
        prefix.extend_from_slice(b"sfbk");
        prefix.extend_from_slice(b"LIST");
        prefix.extend_from_slice(&(info_list_size as u32).to_le_bytes());
        prefix.extend_from_slice(b"INFO");
        prefix.extend_from_slice(&info_data);
        if (info_list_size & 1) != 0 {
            prefix.push(0);
        }
        prefix.extend_from_slice(b"LIST");
        prefix.extend_from_slice(&(sdta_list_size as u32).to_le_bytes());
        prefix.extend_from_slice(b"sdta");
        prefix.extend_from_slice(b"smpl");
        prefix.extend_from_slice(&smpl_size.to_le_bytes());

        // Build suffix: pdta LIST
        let mut suffix = Vec::with_capacity(16 + pdta_body.len());
        suffix.extend_from_slice(b"LIST");
        suffix.extend_from_slice(&(pdta_list_size as u32).to_le_bytes());
        suffix.extend_from_slice(b"pdta");
        suffix.extend_from_slice(&pdta_body);
        if (pdta_list_size & 1) != 0 {
            suffix.push(0);
        }

        file.seek(SeekFrom::Start(smpl_off))
            .map_err(|e| format!("Failed to seek to 'smpl' payload: {e}"))?;
        let smpl_reader = BufReader::with_capacity(SF2_READ_BUF_BYTES, file);

        Ok(Self {
            prefix,
            prefix_pos: 0,
            smpl_reader,
            smpl_remaining: smpl_size as usize,
            suffix,
            suffix_pos: 0,
        })
    }
}

impl Read for SanitizingSf2Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.prefix_pos < self.prefix.len() {
            let n = (self.prefix.len() - self.prefix_pos).min(buf.len());
            buf[..n].copy_from_slice(&self.prefix[self.prefix_pos..self.prefix_pos + n]);
            self.prefix_pos += n;
            return Ok(n);
        }
        if self.smpl_remaining > 0 {
            let max_n = self.smpl_remaining.min(buf.len());
            let n = self.smpl_reader.read(&mut buf[..max_n])?;
            self.smpl_remaining = self.smpl_remaining.saturating_sub(n);
            return Ok(n);
        }
        if self.suffix_pos < self.suffix.len() {
            let n = (self.suffix.len() - self.suffix_pos).min(buf.len());
            buf[..n].copy_from_slice(&self.suffix[self.suffix_pos..self.suffix_pos + n]);
            self.suffix_pos += n;
            return Ok(n);
        }
        Ok(0)
    }
}

#[derive(Debug, Clone, Copy)]
struct ChannelState {
    bank_msb: u8,
    bank_lsb: u8,
    program: u8,
    is_drum: bool,
}

impl ChannelState {
    fn new(is_drum: bool) -> Self {
        Self {
            bank_msb: 0,
            bank_lsb: 0,
            program: 0,
            is_drum,
        }
    }
}

/// Clears the process-wide SF2 cache (releasing RAM immediately if no synth holds it).
pub fn clear_sf2_cache() {
    if let Ok(mut guard) = sf2_cache().lock() {
        *guard = None;
    }
}

/// Fast RIFF/SF2 header + `phdr` probe.
/// Seeks directly past the `sdta` audio sample pool so even 400MB+ files probe in <1 ms.
pub fn probe_sf2_file(path: &Path) -> Result<Sf2Metadata, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("Failed to stat SoundFont '{}': {e}", path.display()))?;
    let file_size = meta.len();
    if file_size < 12 {
        return Err("File is too small to be a SoundFont 2 (.sf2)".to_string());
    }

    let mut file = File::open(path)
        .map_err(|e| format!("Failed to open SoundFont '{}': {e}", path.display()))?;

    let riff = read_fourcc(&mut file).map_err(|e| format!("I/O error reading RIFF: {e}"))?;
    let riff_size =
        read_exact_u32_le(&mut file).map_err(|e| format!("I/O error reading RIFF size: {e}"))?;
    let form = read_fourcc(&mut file).map_err(|e| format!("I/O error reading form type: {e}"))?;
    if &riff != b"RIFF" || &form != b"sfbk" {
        return Err("Not a valid RIFF/sfbk SoundFont 2 file".to_string());
    }

    let riff_end = (8u64 + u64::from(riff_size)).min(file_size);
    let mut name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("SoundFont")
        .to_string();
    let mut version_major = 2u16;
    let mut version_minor = 0u16;
    let mut has_smpl = false;
    let mut has_sm24 = false;
    let mut presets = Sf2PresetSet::default();

    while file.stream_position().unwrap_or(riff_end) + 8 <= riff_end {
        let chunk_start = file
            .stream_position()
            .map_err(|e| format!("Seek error: {e}"))?;
        let ckid = read_fourcc(&mut file).map_err(|e| format!("Read chunk ID failed: {e}"))?;
        let cksz =
            read_exact_u32_le(&mut file).map_err(|e| format!("Read chunk size failed: {e}"))?;
        let next_pos = chunk_start
            .saturating_add(8)
            .saturating_add(u64::from(cksz))
            .saturating_add(u64::from(cksz & 1));

        if &ckid == b"LIST" && cksz >= 4 {
            let list_type =
                read_fourcc(&mut file).map_err(|e| format!("Read LIST type failed: {e}"))?;
            let list_end = (chunk_start + 8 + u64::from(cksz)).min(riff_end);

            match &list_type {
                b"INFO" => {
                    while file.stream_position().unwrap_or(list_end) + 8 <= list_end {
                        let spos = file.stream_position().unwrap_or(list_end);
                        let sid = match read_fourcc(&mut file) {
                            Ok(v) => v,
                            Err(_) => break,
                        };
                        let ssz = match read_exact_u32_le(&mut file) {
                            Ok(v) => v,
                            Err(_) => break,
                        };
                        let snext = spos
                            .saturating_add(8)
                            .saturating_add(u64::from(ssz))
                            .saturating_add(u64::from(ssz & 1));
                        if &sid == b"ifil" && ssz >= 4 {
                            let mut v = [0u8; 4];
                            if file.read_exact(&mut v).is_ok() {
                                version_major = u16::from_le_bytes([v[0], v[1]]);
                                version_minor = u16::from_le_bytes([v[2], v[3]]);
                            }
                        } else if &sid == b"INAM" && ssz > 0 {
                            let to_read = (ssz as usize).min(256);
                            let mut buf = vec![0u8; to_read];
                            if file.read_exact(&mut buf).is_ok() {
                                let parsed = parse_c_str(&buf);
                                if !parsed.is_empty() {
                                    name = parsed;
                                }
                            }
                        }
                        if file.seek(SeekFrom::Start(snext)).is_err() {
                            break;
                        }
                    }
                }
                b"sdta" => {
                    // Only inspect subchunk headers; seek past raw PCM bytes without reading them.
                    while file.stream_position().unwrap_or(list_end) + 8 <= list_end {
                        let spos = file.stream_position().unwrap_or(list_end);
                        let sid = match read_fourcc(&mut file) {
                            Ok(v) => v,
                            Err(_) => break,
                        };
                        let ssz = match read_exact_u32_le(&mut file) {
                            Ok(v) => v,
                            Err(_) => break,
                        };
                        if &sid == b"smpl" && ssz >= 2 {
                            has_smpl = true;
                        } else if &sid == b"sm24" && ssz > 0 {
                            has_sm24 = true;
                        }
                        let snext = spos
                            .saturating_add(8)
                            .saturating_add(u64::from(ssz))
                            .saturating_add(u64::from(ssz & 1));
                        if file.seek(SeekFrom::Start(snext)).is_err() {
                            break;
                        }
                    }
                }
                b"pdta" => {
                    while file.stream_position().unwrap_or(list_end) + 8 <= list_end {
                        let spos = file.stream_position().unwrap_or(list_end);
                        let sid = match read_fourcc(&mut file) {
                            Ok(v) => v,
                            Err(_) => break,
                        };
                        let ssz = match read_exact_u32_le(&mut file) {
                            Ok(v) => v,
                            Err(_) => break,
                        };
                        let snext = spos
                            .saturating_add(8)
                            .saturating_add(u64::from(ssz))
                            .saturating_add(u64::from(ssz & 1));
                        if &sid == b"phdr" && ssz >= 76 {
                            let len = (ssz as usize).min(4 * 1024 * 1024);
                            let mut phdr = vec![0u8; len];
                            if file.read_exact(&mut phdr).is_ok() {
                                let count = phdr.len() / 38;
                                // Last record is the EOP sentinel.
                                for i in 0..count.saturating_sub(1) {
                                    let off = i * 38;
                                    let preset =
                                        u16::from_le_bytes([phdr[off + 20], phdr[off + 21]]);
                                    let bank = u16::from_le_bytes([phdr[off + 22], phdr[off + 23]]);
                                    let bag0 = u16::from_le_bytes([phdr[off + 24], phdr[off + 25]]);
                                    let bag1 = u16::from_le_bytes([
                                        phdr[off + 38 + 24],
                                        phdr[off + 38 + 25],
                                    ]);
                                    if bag1 > bag0 && preset < 128 {
                                        presets.insert(bank, preset as u8);
                                    }
                                }
                            }
                        }
                        if file.seek(SeekFrom::Start(snext)).is_err() {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }

        if next_pos <= chunk_start || file.seek(SeekFrom::Start(next_pos)).is_err() {
            break;
        }
    }

    if !has_smpl {
        return Err("SoundFont does not contain a valid 16-bit PCM 'smpl' chunk".to_string());
    }
    if presets.preset_count() == 0 {
        return Err("SoundFont contains no usable presets in 'phdr'".to_string());
    }

    let preset_count = presets.preset_count();
    let bank_count = presets.bank_count();
    Ok(Sf2Metadata {
        name,
        version_major,
        version_minor,
        file_size,
        preset_count,
        bank_count,
        has_sm24,
        presets,
    })
}

/// Loads a SoundFont 2 (`.sf2`) file using a 4 MB buffered reader, reusing the cached
/// `Arc<SoundFont>` if the same unmodified file is already loaded.
/// Automatically falls back to zero-copy `SanitizingSf2Reader` if `rustysynth` rejects
/// minor SF2 quirks (such as `sm24` chunks or ROM sample flags).
pub fn load_sf2_file(path: &Path) -> Result<LoadedSoundFont, String> {
    let fs_meta =
        fs::metadata(path).map_err(|e| format!("SoundFont not found '{}': {e}", path.display()))?;
    let canonical_path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let cache_key = Sf2CacheKey {
        canonical_path,
        file_size: fs_meta.len(),
        modified: fs_meta.modified().ok(),
    };

    if let Ok(guard) = sf2_cache().lock() {
        if let Some(entry) = guard.as_ref() {
            if entry.key == cache_key {
                log::info!(
                    "Reusing cached SoundFont '{}' ({})",
                    entry.loaded.metadata().name,
                    entry.loaded.metadata().size_label()
                );
                return Ok(entry.loaded.clone());
            }
        }
    }

    let metadata = probe_sf2_file(path)?;

    let sound_font = if metadata.has_sm24 {
        log::info!(
            "SoundFont '{}' contains 24-bit 'sm24' chunk; streaming 16-bit view",
            path.display()
        );
        let mut reader = SanitizingSf2Reader::open(path)?;
        SoundFont::new(&mut reader)
            .map_err(|e| format!("Failed to parse SoundFont '{}': {e}", path.display()))?
    } else {
        let file = File::open(path)
            .map_err(|e| format!("Failed to open SoundFont '{}': {e}", path.display()))?;
        let mut reader = BufReader::with_capacity(SF2_READ_BUF_BYTES, file);
        match SoundFont::new(&mut reader) {
            Ok(sf) => sf,
            Err(first_err) => {
                log::warn!(
                    "Direct rustysynth parse failed for '{}' ({first_err}); retrying with streaming sanitizer",
                    path.display()
                );
                let mut san = SanitizingSf2Reader::open(path)?;
                SoundFont::new(&mut san).map_err(|san_err| {
                    format!(
                        "Failed to parse SoundFont '{}': {first_err} (sanitized retry: {san_err})",
                        path.display()
                    )
                })?
            }
        }
    };

    log::info!(
        "Loaded SoundFont '{}' v{}.{} ({}, {} presets across {} banks)",
        metadata.name,
        metadata.version_major,
        metadata.version_minor,
        metadata.size_label(),
        metadata.preset_count,
        metadata.bank_count
    );

    let loaded = LoadedSoundFont {
        inner: Arc::new(LoadedSoundFontInner {
            sound_font: Arc::new(sound_font),
            metadata,
            path: Some(path.to_path_buf()),
        }),
    };

    if let Ok(mut guard) = sf2_cache().lock() {
        *guard = Some(Sf2CacheEntry {
            key: cache_key,
            loaded: loaded.clone(),
        });
    }

    Ok(loaded)
}

/// Process-wide single-slot cache so huge SF2 files (e.g. 395MB Timbres of Heaven)
/// are not re-parsed on emulator Apply & Restart when the file is unchanged.
fn sf2_cache() -> &'static Mutex<Option<Sf2CacheEntry>> {
    static CACHE: OnceLock<Mutex<Option<Sf2CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn read_exact_u32_le<R: Read>(r: &mut R) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_fourcc<R: Read>(r: &mut R) -> io::Result<[u8; 4]> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn parse_c_str(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_parser_running_status_realtime_and_sysex_modes() {
        let mut s = Sf2Synth::new();

        // Running Status Note On with interleaved Timing Clock (0xF8)
        for b in [0x90, 60, 100, 0xF8, 64, 90, 60, 0] {
            s.write_midi_byte(b, 100, 10_000_000);
        }
        let evs: Vec<_> = s.recent_events().iter().map(|r| r.event.clone()).collect();
        assert_eq!(
            evs,
            vec![
                MidiDecodedEvent::NoteOn {
                    ch: 0,
                    key: 60,
                    vel: 100
                },
                MidiDecodedEvent::SystemRealtime(0xF8),
                MidiDecodedEvent::NoteOn {
                    ch: 0,
                    key: 64,
                    vel: 90
                },
                MidiDecodedEvent::NoteOn {
                    ch: 0,
                    key: 60,
                    vel: 0
                },
            ]
        );

        // Roland GS Reset
        for b in [
            0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7,
        ] {
            s.write_midi_byte(b, 200, 10_000_000);
        }
        assert_eq!(s.midi_mode(), MidiMode::Gs);

        // GS USE FOR RHYTHM PART: Part 11 (p=0x0A -> ch 10) = Drum Map 1
        for b in [
            0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x1A, 0x15, 0x01, 0x10, 0xF7,
        ] {
            s.write_midi_byte(b, 210, 10_000_000);
        }
        assert!(s.channels[10].is_drum);

        // Yamaha XG System On
        for b in [0xF0, 0x43, 0x10, 0x4C, 0x00, 0x00, 0x7E, 0x00, 0xF7] {
            s.write_midi_byte(b, 300, 10_000_000);
        }
        assert_eq!(s.midi_mode(), MidiMode::Xg);
        assert!(!s.channels[10].is_drum);
        assert!(s.channels[9].is_drum);

        // GM System On
        for b in [0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7] {
            s.write_midi_byte(b, 400, 10_000_000);
        }
        assert_eq!(s.midi_mode(), MidiMode::Gm);
    }

    #[test]
    fn probe_workspace_soundfonts_if_present() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin98/sound_font2");
        if !dir.is_dir() {
            return;
        }
        for name in [
            "2MBGMGSMT.sf2",
            "UltimateGMGS.sf2",
            "Yamaha XG.sf2",
            "Timbres of Heaven GM_GS_XG_SFX V 3.4 Final.sf2",
        ] {
            let path = dir.join(name);
            if path.is_file() {
                let meta = probe_sf2_file(&path)
                    .unwrap_or_else(|e| panic!("probe_sf2_file failed for {name}: {e}"));
                assert!(
                    meta.preset_count > 100,
                    "{name}: presets={}",
                    meta.preset_count
                );
                assert!(meta.presets.has_bank(0), "{name}: missing bank 0");
                assert!(meta.presets.has_bank(128), "{name}: missing drum bank 128");
            }
        }
    }

    #[test]
    fn load_and_render_sf2_if_present() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin98/sound_font2/2MBGMGSMT.sf2");
        if !path.is_file() {
            return;
        }
        let mut s = Sf2Synth::new();
        s.load_soundfont_path(&path).expect("load 2MBGMGSMT.sf2");

        // Program 0 (Grand Piano), Note On C4 (60) vel 110
        for b in [0xC0, 0, 0x90, 60, 110] {
            s.write_midi_byte(b, 0, 10_000_000);
        }
        let mut out = Vec::new();
        s.mix_into_samples(500_000, 10_000_000, &mut out); // 50ms @ 10MHz = 2400 frames = 4800 samples
        assert!(!out.is_empty(), "Expected rendered MIDI audio samples");
        let peak = out.iter().fold(0.0f32, |a, &v| a.max(v.abs()));
        assert!(
            peak > 0.01,
            "Expected audible piano output, got peak={peak}"
        );
    }

    #[test]
    #[ignore = "Loads 395MB Timbres of Heaven SF2 (~400MB RAM); run with -- --ignored"]
    fn load_and_render_timbres_of_heaven_huge_sf2() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../bin98/sound_font2/Timbres of Heaven GM_GS_XG_SFX V 3.4 Final.sf2");
        if !path.is_file() {
            return;
        }
        let mut s = Sf2Synth::new();
        s.load_soundfont_path(&path)
            .expect("load Timbres of Heaven 395MB SF2");
        // XG System On + Bank 64 SFX check + Piano note
        for b in [0xF0, 0x43, 0x10, 0x4C, 0x00, 0x00, 0x7E, 0x00, 0xF7] {
            s.write_midi_byte(b, 0, 10_000_000);
        }
        for b in [0xB0, 0x00, 0x00, 0xB0, 0x20, 0x00, 0xC0, 0, 0x90, 60, 100] {
            s.write_midi_byte(b, 1000, 10_000_000);
        }
        let mut out = Vec::new();
        s.mix_into_samples(500_000, 10_000_000, &mut out);
        let peak = out.iter().fold(0.0f32, |a, &v| a.max(v.abs()));
        assert!(
            peak > 0.005,
            "Expected audible output from Timbres of Heaven, peak={peak}"
        );
    }
}
