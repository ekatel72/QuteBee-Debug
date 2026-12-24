// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/machine.c`, `machine.h`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).

use super::debug_probe::DebugProbe;
use super::{
    chipset::{pc98_sys::PC98_DEFAULT_DIPSW, upd4990::RtcClockSource},
    cpu::{Cpu, CpuModel},
    data_bus::DataBus,
    memory_map::PC98_DEFAULT_MEMSW,
};
use crate::{
    speed_control::{clamp_clock_mhz, SpeedControl},
    types::{PC98_DEFAULT_SPEED, PC98_MPU98II_DEFAULT_IRQ, PC98_MPU98II_DEFAULT_PORT},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetKind {
    Soft,
    Hard,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pc98FddImage {
    pub data: Vec<u8>,
    pub path: Option<PathBuf>,
    pub write_protected: bool,
}

/// Output volume balance (each channel in `0.0..=1.0`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(default)]
pub struct AudioVolumeConfig {
    pub master: f32,
    pub opna: f32,
    pub pcm86: f32,
    pub beep: f32,
    pub midi: f32,
}

impl AudioVolumeConfig {
    pub fn clamped(self) -> Self {
        let clamp = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        Self {
            master: clamp(self.master),
            opna: clamp(self.opna),
            pcm86: clamp(self.pcm86),
            beep: clamp(self.beep),
            midi: clamp(self.midi),
        }
    }
}

impl Default for AudioVolumeConfig {
    fn default() -> Self {
        Self {
            master: 1.0,
            opna: 1.0,
            pcm86: 1.0,
            beep: 1.0,
            midi: 1.0,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Pc98Config {
    pub bios_rom: Option<String>,
    pub itf_rom: Option<String>,
    pub font_rom: Option<String>,
    pub sound_rom: Option<String>,
    pub sasi_rom: Option<String>,
    pub fd0: Option<String>,
    pub fd0_write_protect: bool,
    pub fd1: Option<String>,
    pub fd1_write_protect: bool,
    pub hd0: Option<String>,
    pub hd1: Option<String>,
    pub cpu: CpuModel,
    /// Extended (protected) memory above 1MB in KB (128KB units, 0..=14_976 = 14.6MB).
    /// Active when `cpu == CpuModel::I286`.
    pub ext_mem_kb: u32,
    /// Initial 15MB–16MB memory hole state (`0x043B` bit2). When true, `0xF00000..=0xF9FFFF`
    /// is disconnected (capping extended RAM at 14.0MB / `0xEFFFFF`).
    pub mem_hole_15m: bool,
    pub dipsw: [u8; 3],
    /// Battery-backed Memory Switch (`0xA3FE2 + i * 4`, SW1..SW8).
    pub memsw: [u8; 8],
    pub enable_sound86: bool,
    pub sound86_irq: u8,
    pub sound86_adpcm: bool,
    /// Roland MPU-PC98II MIDI interface (C-Bus Slot 3).
    pub enable_mpu98ii: bool,
    pub mpu98ii_port: u16,
    pub mpu98ii_irq: u8,
    /// SoundFont 2 (`.sf2`) path relative to `config.toml` (or absolute).
    pub midi_sf2: Option<String>,
    /// Emulate PC-9801 hardware I/O wait states (`OUT 5Fh` ~0.6us, onboard I/O, C-Bus I/O, DMA bus hold).
    pub io_wait_enabled: bool,
    /// Select 8MHz-series PIT base clock (1.9968MHz + port 0x42 bit5=1) instead of 5/10MHz-series (2.4576MHz).
    pub pit_clock_8mhz: bool,
    /// NEC uPD4990A RTC clock source (`HostLocal` for interactive use, `Deterministic` for replay/analysis).
    pub rtc_clock: RtcClockSource,
    pub volume: AudioVolumeConfig,
    #[serde(skip)]
    pub bios_data: Option<Vec<u8>>,
    #[serde(skip)]
    pub itf_data: Option<Vec<u8>>,
    #[serde(skip)]
    pub font_data: Option<Vec<u8>>,
    #[serde(skip)]
    pub sound_data: Option<Vec<u8>>,
    #[serde(skip)]
    pub sasi_rom_data: Option<Vec<u8>>,
    #[serde(skip)]
    pub rhythm_wavs: [Option<Vec<u8>>; 6],
    #[serde(skip)]
    pub fd0_data: Option<Pc98FddImage>,
    #[serde(skip)]
    pub fd1_data: Option<Pc98FddImage>,
    #[serde(skip)]
    pub hd0_path: Option<PathBuf>,
    #[serde(skip)]
    pub hd1_path: Option<PathBuf>,
    /// When `true`, `hd0_path` / `hd1_path` are mounted via `HddImage::open_cow`
    /// so guest writes stay in memory and never modify the host HDD image files.
    #[serde(skip)]
    pub hdd_cow_overlay: bool,
    #[serde(skip)]
    pub midi_sf2_path: Option<PathBuf>,
}

impl Default for Pc98Config {
    fn default() -> Self {
        Self {
            bios_rom: None,
            itf_rom: None,
            font_rom: None,
            sound_rom: None,
            sasi_rom: None,
            fd0: None,
            fd0_write_protect: false,
            fd1: None,
            fd1_write_protect: false,
            hd0: None,
            hd1: None,
            cpu: CpuModel::V30,
            ext_mem_kb: 0,
            mem_hole_15m: false,
            dipsw: PC98_DEFAULT_DIPSW,
            memsw: PC98_DEFAULT_MEMSW,
            enable_sound86: true,
            sound86_irq: 12,
            sound86_adpcm: false,
            enable_mpu98ii: false,
            mpu98ii_port: PC98_MPU98II_DEFAULT_PORT,
            mpu98ii_irq: PC98_MPU98II_DEFAULT_IRQ,
            midi_sf2: None,
            io_wait_enabled: true,
            pit_clock_8mhz: false,
            rtc_clock: RtcClockSource::HostLocal,
            volume: AudioVolumeConfig::default(),
            bios_data: None,
            itf_data: None,
            font_data: None,
            sound_data: None,
            sasi_rom_data: None,
            rhythm_wavs: [None, None, None, None, None, None],
            fd0_data: None,
            fd1_data: None,
            hd0_path: None,
            hd1_path: None,
            hdd_cow_overlay: false,
            midi_sf2_path: None,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct MachineConfig {
    /// Emulated CPU clock in MHz, clamped to `[PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ]`.
    pub clock_mhz: f64,
    pub pc98: Pc98Config,
}

impl MachineConfig {
    /// Returns `clock_mhz` clamped into `[PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ]`.
    pub fn normalized_clock(&self) -> f64 {
        clamp_clock_mhz(self.clock_mhz)
    }
}

impl Default for MachineConfig {
    fn default() -> Self {
        MachineConfig {
            clock_mhz: PC98_DEFAULT_SPEED,
            pc98: Pc98Config::default(),
        }
    }
}

pub struct Machine {
    pub data_bus: DataBus,
    pub spd_ctrl: SpeedControl,
    pub cpu: Cpu,
    pub(super) debug_probe: DebugProbe,
    pub(super) frame_number: u64,
}

impl Machine {
    pub fn new() -> Machine {
        Machine {
            data_bus: DataBus::new(),
            spd_ctrl: SpeedControl::new(),
            cpu: Cpu::new(),
            debug_probe: DebugProbe::new(),
            frame_number: 0,
        }
    }

    pub fn init(&mut self, config: MachineConfig) {
        self.debug_probe.cancel();
        self.frame_number = 0;
        self.spd_ctrl
            .set_speed(config.clock_mhz, self.data_bus.timing_mut());
        self.cpu.set_cpu_model(config.pc98.cpu);
        self.cpu.hard_reset();
        self.data_bus.init(&config);
    }

    pub fn cpu_model(&self) -> CpuModel {
        self.cpu.cpu_model()
    }

    pub fn ext_mem_kb(&self) -> u32 {
        self.data_bus.ext_mem_kb()
    }

    pub fn effective_ext_mem_128k_blocks(&self) -> u8 {
        self.data_bus.effective_ext_mem_128k_blocks()
    }
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}
