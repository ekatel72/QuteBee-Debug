// SPDX-License-Identifier: GPL-2.0-or-later
//
// Roland MPU-PC98II MIDI interface board emulation (PC-9801 C-Bus Slot 3).
// Behavior follows NP2 (`cbus/mpu98ii.c`) and the Roland MPU-401 Technical Reference:
// - Default I/O ports: 0xE0D0 (Data R/W), 0xE0D2 (Status R / Command W)
// - Configurable base port: 0xC0D0..=0xF8D0 (step 0x0400)
// - Default IRQ: IRQ 6 (INT 0Eh), configurable: 3 / 5 / 6 / 12
// - Full UART mode (0x3F) + essential Intelligent mode commands & Clock-to-Host timer (0x95)

use super::pc98_sound86::TimerUpdate;
use super::sf2_synth::{
    LoadedSoundFont, MidiEventRecord, MidiMode, MidiRawByteRecord, Sf2Metadata, Sf2Synth,
};
use crate::machine::snapshot::Mpu98iiStatusSnapshot;
use crate::types::{
    normalize_mpu98ii_irq, normalize_mpu98ii_port, PC98_MPU98II_DEFAULT_IRQ,
    PC98_MPU98II_DEFAULT_PORT,
};
use std::collections::VecDeque;
use std::path::Path;

const RX_FIFO_CAPACITY: usize = 128;
const MPU_ACK: u8 = 0xFE;
const MPU_CLOCK_TO_HOST: u8 = 0xFD;
const MPU_VERSION: u8 = 0x15;
const MPU_REVISION: u8 = 0x01;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MpuMode {
    #[default]
    Intelligent,
    Uart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackMsgState {
    AwaitStatus,
    AwaitData(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mpu98iiAction {
    pub raise_irq: Option<u8>,
    pub clear_irq: Option<u8>,
    pub timer: TimerUpdate,
}

/// Snapshot-friendly status summary for UI/diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mpu98iiStatus {
    pub enabled: bool,
    pub base_port: u16,
    pub irq: u8,
    pub uart_mode: bool,
    pub midi_mode: MidiMode,
    pub sf2_name: Option<String>,
    pub last_error: Option<String>,
}

pub struct Pc98Mpu98ii {
    base_port: u16,
    irq: u8,
    mode: MpuMode,
    rx_fifo: VecDeque<u8>,
    last_rx_byte: u8,
    irq_asserted: bool,
    // Intelligent mode state
    tempo: u8,
    timebase: u16,
    clock_to_host: bool,
    pending_cmd_param: Option<u8>,
    pending_sys_msg: bool,
    pending_track_msg: Option<TrackMsgState>,
    // Embedded SF2 synthesizer
    synth: Sf2Synth,
}

impl Pc98Mpu98ii {
    pub fn new() -> Self {
        Self {
            base_port: PC98_MPU98II_DEFAULT_PORT,
            irq: PC98_MPU98II_DEFAULT_IRQ,
            mode: MpuMode::Intelligent,
            rx_fifo: VecDeque::with_capacity(RX_FIFO_CAPACITY),
            last_rx_byte: 0x00,
            irq_asserted: false,
            tempo: 100,
            timebase: 120,
            clock_to_host: false,
            pending_cmd_param: None,
            pending_sys_msg: false,
            pending_track_msg: None,
            synth: Sf2Synth::new(),
        }
    }

    pub fn configure(&mut self, base_port: u16, irq: u8) {
        self.base_port = normalize_mpu98ii_port(base_port);
        self.irq = normalize_mpu98ii_irq(irq);
    }

    #[inline]
    pub fn base_port(&self) -> u16 {
        self.base_port
    }

    #[inline]
    pub fn io_ports(&self) -> [u16; 2] {
        [self.base_port, self.base_port.wrapping_add(2)]
    }

    #[inline]
    pub fn irq(&self) -> u8 {
        self.irq
    }

    #[inline]
    pub fn mode(&self) -> MpuMode {
        self.mode
    }

    #[inline]
    pub fn is_irq_asserted(&self) -> bool {
        self.irq_asserted
    }

    pub fn load_soundfont_path(&mut self, path: &Path) -> Result<(), String> {
        self.synth.load_soundfont_path(path)
    }

    pub fn set_loaded_soundfont(&mut self, loaded: Option<LoadedSoundFont>) -> Result<(), String> {
        self.synth.set_loaded_soundfont(loaded)
    }

    pub fn clear_soundfont(&mut self) {
        self.synth.clear_soundfont();
    }

    pub fn soundfont_metadata(&self) -> Option<&Sf2Metadata> {
        self.synth.soundfont_metadata()
    }

    pub fn last_sf2_error(&self) -> Option<&str> {
        self.synth.last_error()
    }

    pub fn midi_mode(&self) -> MidiMode {
        self.synth.midi_mode()
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.synth.set_gain(gain);
    }

    pub fn recent_raw_bytes(&self) -> &VecDeque<MidiRawByteRecord> {
        self.synth.recent_raw_bytes()
    }

    pub fn recent_events(&self) -> &VecDeque<MidiEventRecord> {
        self.synth.recent_events()
    }

    pub fn clear_trace_buffers(&mut self) {
        self.synth.clear_trace_buffers();
    }

    pub fn status(&self, enabled: bool) -> Mpu98iiStatus {
        Mpu98iiStatus {
            enabled,
            base_port: self.base_port,
            irq: self.irq,
            uart_mode: self.mode == MpuMode::Uart,
            midi_mode: self.synth.midi_mode(),
            sf2_name: self.synth.soundfont_metadata().map(|m| m.name.clone()),
            last_error: self.synth.last_error().map(str::to_string),
        }
    }

    /// Resets MPU-PC98II hardware and synth registers while preserving the loaded `Arc<SoundFont>`.
    pub fn reset_keep_soundfont(&mut self) {
        self.mode = MpuMode::Intelligent;
        self.rx_fifo.clear();
        self.last_rx_byte = 0x00;
        self.irq_asserted = false;
        self.tempo = 100;
        self.timebase = 120;
        self.clock_to_host = false;
        self.pending_cmd_param = None;
        self.pending_sys_msg = false;
        self.pending_track_msg = None;
        self.synth.reset_keep_soundfont();
    }

    pub fn on_reset_cycles(&mut self, cpu_cycles: u64) {
        self.synth.on_reset_cycles(cpu_cycles);
    }

    pub fn mix_into_samples(&mut self, cpu_cycles: u64, cpu_freq_hz: u64, out: &mut Vec<f32>) {
        self.synth.mix_into_samples(cpu_cycles, cpu_freq_hz, out);
    }

    pub fn read_port(
        &mut self,
        port: u16,
        _cpu_cycles: u64,
        _cpu_freq_hz: u64,
    ) -> (u8, Mpu98iiAction) {
        let mut action = Mpu98iiAction::default();
        if port == self.base_port {
            // Data Port (default 0xE0D0)
            let val = if let Some(b) = self.rx_fifo.pop_front() {
                self.last_rx_byte = b;
                b
            } else {
                self.last_rx_byte
            };

            if self.rx_fifo.is_empty() {
                if self.irq_asserted {
                    self.irq_asserted = false;
                    action.clear_irq = Some(self.irq);
                }
            } else {
                self.irq_asserted = true;
                action.raise_irq = Some(self.irq);
            }
            (val, action)
        } else if port == self.base_port.wrapping_add(2) {
            // Status Port (default 0xE0D2):
            //   bit7 (0x80) = DSR (0: RX data available, 1: RX empty)
            //   bit6 (0x40) = DRR (0: TX ready, 1: TX busy)
            let mut status = 0x00u8;
            if self.rx_fifo.is_empty() {
                status |= 0x80;
            }
            (status, action)
        } else {
            (0xFF, action)
        }
    }

    pub fn write_port(
        &mut self,
        port: u16,
        value: u8,
        cpu_cycles: u64,
        cpu_freq_hz: u64,
    ) -> Mpu98iiAction {
        let mut action = Mpu98iiAction::default();
        if port == self.base_port {
            // Data Port write
            match self.mode {
                MpuMode::Uart => {
                    self.synth.write_midi_byte(value, cpu_cycles, cpu_freq_hz);
                }
                MpuMode::Intelligent => {
                    self.handle_intelligent_data(value, cpu_cycles, cpu_freq_hz, &mut action);
                }
            }
        } else if port == self.base_port.wrapping_add(2) {
            // Command Port write
            self.handle_command(value, cpu_cycles, cpu_freq_hz, &mut action);
        }
        action
    }

    pub fn on_timer_tick(&mut self, _cpu_cycles: u64, cpu_freq_hz: u64) -> Mpu98iiAction {
        let mut action = Mpu98iiAction::default();
        if self.mode == MpuMode::Intelligent && self.clock_to_host {
            self.push_rx(MPU_CLOCK_TO_HOST, &mut action);
            action.timer = TimerUpdate::SetInterval(self.clock_to_host_cycles(cpu_freq_hz));
        } else {
            action.timer = TimerUpdate::Stop;
        }
        action
    }

    pub fn status_snapshot(&self, enabled: bool) -> Mpu98iiStatusSnapshot {
        let midi_mode = match self.synth.midi_mode() {
            MidiMode::Gm => 0,
            MidiMode::Gs => 1,
            MidiMode::Xg => 2,
        };
        Mpu98iiStatusSnapshot {
            enabled: u8::from(enabled),
            irq: self.irq,
            uart_mode: u8::from(self.mode == MpuMode::Uart),
            midi_mode,
            irq_asserted: u8::from(self.irq_asserted),
            clock_to_host: u8::from(self.clock_to_host),
            base_port: self.base_port,
            tempo: self.tempo,
            sf2_loaded: u8::from(self.synth.soundfont_metadata().is_some()),
            timebase: self.timebase,
            rx_fifo_len: self.rx_fifo.len().min(u16::MAX as usize) as u16,
            _pad: 0,
        }
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "port=0x{:04X} irq={} mode={:?} std={} sf2={}",
            self.base_port,
            self.irq,
            self.mode,
            self.synth.midi_mode().label(),
            self.synth
                .soundfont_metadata()
                .map(|m| m.name.as_str())
                .unwrap_or("(none)")
        )
    }

    fn push_rx(&mut self, byte: u8, action: &mut Mpu98iiAction) {
        if self.rx_fifo.len() >= RX_FIFO_CAPACITY {
            self.rx_fifo.pop_front();
        }
        self.rx_fifo.push_back(byte);
        self.irq_asserted = true;
        action.raise_irq = Some(self.irq);
    }

    /// Computes CPU cycles per Clock-to-Host tick (`tempo` BPM * 24 clocks/beat / 60s).
    fn clock_to_host_cycles(&self, cpu_freq_hz: u64) -> u64 {
        let bpm = f64::from(self.tempo.max(8));
        // Standard MPU-401 Clock-to-Host fires at 24 ticks per quarter note (or timebase/4).
        let hz = (bpm * 24.0) / 60.0;
        ((cpu_freq_hz as f64) / hz.max(1.0)).round().max(1000.0) as u64
    }

    fn handle_intelligent_data(
        &mut self,
        value: u8,
        cpu_cycles: u64,
        cpu_freq_hz: u64,
        action: &mut Mpu98iiAction,
    ) {
        if let Some(cmd) = self.pending_cmd_param.take() {
            if cmd == 0xE0 {
                self.tempo = value.clamp(8, 250);
                if self.clock_to_host {
                    action.timer = TimerUpdate::SetInterval(self.clock_to_host_cycles(cpu_freq_hz));
                }
            }
            return;
        }

        if self.pending_sys_msg {
            self.synth.write_midi_byte(value, cpu_cycles, cpu_freq_hz);
            if value == 0xF7 {
                self.pending_sys_msg = false;
            }
            return;
        }

        if let Some(state) = self.pending_track_msg {
            self.synth.write_midi_byte(value, cpu_cycles, cpu_freq_hz);
            match state {
                TrackMsgState::AwaitStatus => {
                    if (value & 0x80) != 0 && value < 0xF0 {
                        let rem = match value & 0xF0 {
                            0xC0 | 0xD0 => 1,
                            _ => 2,
                        };
                        self.pending_track_msg = Some(TrackMsgState::AwaitData(rem));
                    } else {
                        self.pending_track_msg = None;
                    }
                }
                TrackMsgState::AwaitData(rem) => {
                    if rem <= 1 {
                        self.pending_track_msg = None;
                    } else {
                        self.pending_track_msg = Some(TrackMsgState::AwaitData(rem - 1));
                    }
                }
            }
        }
    }

    fn handle_command(
        &mut self,
        cmd: u8,
        cpu_cycles: u64,
        cpu_freq_hz: u64,
        action: &mut Mpu98iiAction,
    ) {
        // 0xFF (Reset) is always accepted in both UART and Intelligent modes.
        if cmd == 0xFF {
            let was_uart = self.mode == MpuMode::Uart;
            self.mode = MpuMode::Intelligent;
            self.rx_fifo.clear();
            self.pending_cmd_param = None;
            self.pending_sys_msg = false;
            self.pending_track_msg = None;
            self.tempo = 100;
            self.timebase = 120;
            if self.clock_to_host {
                self.clock_to_host = false;
                action.timer = TimerUpdate::Stop;
            }
            self.synth.sync(cpu_cycles, cpu_freq_hz);
            self.synth.all_notes_off(true);
            if !was_uart {
                // Standard MPU-401 / NP2: 0xFF ACKs only when issued in Intelligent mode;
                // exiting UART mode via 0xFF does NOT queue 0xFE.
                self.push_rx(MPU_ACK, action);
            } else if self.irq_asserted {
                self.irq_asserted = false;
                action.clear_irq = Some(self.irq);
            }
            return;
        }

        // In UART mode, commands other than 0xFF are ignored.
        if self.mode == MpuMode::Uart {
            return;
        }

        match cmd {
            0x3F => {
                // Enter UART mode
                self.mode = MpuMode::Uart;
                self.pending_cmd_param = None;
                self.pending_sys_msg = false;
                self.pending_track_msg = None;
                if self.clock_to_host {
                    self.clock_to_host = false;
                    action.timer = TimerUpdate::Stop;
                }
                self.push_rx(MPU_ACK, action);
            }
            0xAC => {
                // Request Version
                self.push_rx(MPU_ACK, action);
                self.push_rx(MPU_VERSION, action);
            }
            0xAD => {
                // Request Revision
                self.push_rx(MPU_ACK, action);
                self.push_rx(MPU_REVISION, action);
            }
            0xA0..=0xA7 | 0xAB => {
                // Request Play / Record Counter
                self.push_rx(MPU_ACK, action);
                self.push_rx(0x00, action);
            }
            0xAF => {
                // Request Tempo
                self.push_rx(MPU_ACK, action);
                self.push_rx(self.tempo, action);
            }
            0xC2..=0xC8 => {
                // Set Timebase (48, 72, 96, 120, 144, 168, 192)
                self.timebase = (u16::from(cmd - 0xC0)) * 24;
                if self.clock_to_host {
                    action.timer = TimerUpdate::SetInterval(self.clock_to_host_cycles(cpu_freq_hz));
                }
                self.push_rx(MPU_ACK, action);
            }
            0x94 => {
                // Clock-to-Host OFF
                self.clock_to_host = false;
                action.timer = TimerUpdate::Stop;
                self.push_rx(MPU_ACK, action);
            }
            0x95 => {
                // Clock-to-Host ON
                self.clock_to_host = true;
                action.timer = TimerUpdate::Start(self.clock_to_host_cycles(cpu_freq_hz));
                self.push_rx(MPU_ACK, action);
            }
            0xD0..=0xD7 => {
                // Want to Send Data (1 channel voice message follows on Data port)
                self.pending_track_msg = Some(TrackMsgState::AwaitStatus);
                self.push_rx(MPU_ACK, action);
            }
            0xDF => {
                // Want to Send System Message (SysEx follows on Data port until 0xF7)
                self.pending_sys_msg = true;
                self.push_rx(MPU_ACK, action);
            }
            0xE0..=0xEF => {
                // 1-byte parameter commands (0xE0 Tempo, 0xE1 Rel Tempo, 0xEC Active Track, etc.)
                self.pending_cmd_param = Some(cmd);
                self.push_rx(MPU_ACK, action);
            }
            _ => {
                // Acknowledge other Intelligent-mode commands cleanly
                self.push_rx(MPU_ACK, action);
            }
        }
    }
}

impl Default for Pc98Mpu98ii {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpu98ii_reset_uart_ack_and_irq_lifecycle() {
        let mut mpu = Pc98Mpu98ii::new();
        assert_eq!(mpu.base_port(), 0xE0D0);
        assert_eq!(mpu.irq(), 6);

        // Initial status: RX empty (bit7=1), TX ready (bit6=0) -> 0x80
        let (st, _) = mpu.read_port(0xE0D2, 0, 10_000_000);
        assert_eq!(st, 0x80);

        // Cold reset (0xFF in Intelligent mode) queues 0xFE ACK + raises IRQ 6
        let act = mpu.write_port(0xE0D2, 0xFF, 100, 10_000_000);
        assert_eq!(act.raise_irq, Some(6));
        assert_eq!(mpu.read_port(0xE0D2, 110, 10_000_000).0, 0x00);

        let (ack, rd_act) = mpu.read_port(0xE0D0, 120, 10_000_000);
        assert_eq!(ack, 0xFE);
        assert_eq!(rd_act.clear_irq, Some(6));
        assert_eq!(mpu.read_port(0xE0D2, 130, 10_000_000).0, 0x80);

        // Enter UART mode (0x3F) -> 0xFE ACK + IRQ 6
        let act = mpu.write_port(0xE0D2, 0x3F, 200, 10_000_000);
        assert_eq!(act.raise_irq, Some(6));
        assert_eq!(mpu.mode(), MpuMode::Uart);
        assert_eq!(mpu.read_port(0xE0D0, 210, 10_000_000).0, 0xFE);

        // Send Note On in UART mode -> captured by Sf2Synth parser
        mpu.write_port(0xE0D0, 0x90, 300, 10_000_000);
        mpu.write_port(0xE0D0, 60, 310, 10_000_000);
        mpu.write_port(0xE0D0, 100, 320, 10_000_000);
        assert_eq!(mpu.recent_events().len(), 1);

        // 0xFF in UART mode returns to Intelligent mode WITHOUT queuing 0xFE
        let act = mpu.write_port(0xE0D2, 0xFF, 400, 10_000_000);
        assert_eq!(mpu.mode(), MpuMode::Intelligent);
        assert_eq!(act.raise_irq, None);
        assert_eq!(mpu.read_port(0xE0D2, 410, 10_000_000).0, 0x80);

        // Subsequent 0xFF in Intelligent mode DOES queue 0xFE
        let act2 = mpu.write_port(0xE0D2, 0xFF, 420, 10_000_000);
        assert_eq!(act2.raise_irq, Some(6));
        assert_eq!(mpu.read_port(0xE0D0, 430, 10_000_000).0, 0xFE);
    }

    #[test]
    fn mpu98ii_intelligent_version_tempo_and_sysex() {
        let mut mpu = Pc98Mpu98ii::new();
        mpu.configure(0xC8D0, 12);

        // Request version (0xAC) -> [0xFE, 0x15]
        mpu.write_port(0xC8D2, 0xAC, 0, 10_000_000);
        let (b1, a1) = mpu.read_port(0xC8D0, 10, 10_000_000);
        assert_eq!(b1, 0xFE);
        assert_eq!(a1.raise_irq, Some(12)); // more bytes pending
        let (b2, a2) = mpu.read_port(0xC8D0, 20, 10_000_000);
        assert_eq!(b2, 0x15);
        assert_eq!(a2.clear_irq, Some(12));

        // Set tempo (0xE0 <- 140) then Request tempo (0xAF)
        mpu.write_port(0xC8D2, 0xE0, 30, 10_000_000);
        assert_eq!(mpu.read_port(0xC8D0, 35, 10_000_000).0, 0xFE);
        mpu.write_port(0xC8D0, 140, 40, 10_000_000);
        mpu.write_port(0xC8D2, 0xAF, 50, 10_000_000);
        assert_eq!(mpu.read_port(0xC8D0, 55, 10_000_000).0, 0xFE);
        assert_eq!(mpu.read_port(0xC8D0, 60, 10_000_000).0, 140);

        // 0xDF Send System Message (GS Reset) in Intelligent mode
        mpu.write_port(0xC8D2, 0xDF, 70, 10_000_000);
        assert_eq!(mpu.read_port(0xC8D0, 75, 10_000_000).0, 0xFE);
        for b in [
            0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7,
        ] {
            mpu.write_port(0xC8D0, b, 80, 10_000_000);
        }
        assert_eq!(mpu.midi_mode(), MidiMode::Gs);
    }
}
