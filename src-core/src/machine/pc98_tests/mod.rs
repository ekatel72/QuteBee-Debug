// SPDX-License-Identifier: GPL-2.0-or-later

mod audio_cbus;
mod boot_chipset;
mod disk;
mod i286_extmem;
mod observer_snapshot;
mod release_regression;
mod timing_accuracy;
mod video;

use crate::{
    machine::{cpu::REG_CS, Machine, MachineConfig, Pc98Config, Pc98FddImage},
    types::{PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_ITF_ROM_SIZE},
};
use std::collections::VecDeque;
use std::path::Path;

pub(super) fn make_pc98_machine(bios: Vec<u8>, itf: Vec<u8>) -> Machine {
    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(bios),
            itf_data: Some(itf),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);
    m
}

pub(super) fn verify_pc98_bios_reads_ipl_from_image(image_rel: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let rom_dir = root.join("roms98/mixed");
    let bios_path = rom_dir.join("bios_ux.rom");
    let itf_path = rom_dir.join("itf_ux.rom");
    let font_path = rom_dir.join("font_ux.rom");
    let fdd_path = root.join(image_rel);
    if !bios_path.exists() || !itf_path.exists() || !font_path.exists() || !fdd_path.exists() {
        return;
    }

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(std::fs::read(&bios_path).expect("read bios_ux.rom")),
            itf_data: Some(std::fs::read(&itf_path).expect("read itf_ux.rom")),
            font_data: Some(std::fs::read(&font_path).expect("read font_ux.rom")),
            fd0_data: Some(Pc98FddImage {
                data: std::fs::read(&fdd_path).expect("read floppy image"),
                write_protected: false,
                path: None,
            }),
            ..Pc98Config::default()
        },
    };

    let mut m = Machine::new();
    m.init(config);

    let mut events = VecDeque::new();
    let mut ipl_loaded = false;

    for _frame in 0..360 {
        m.execute_frame(&mut events);
        let sig: [u8; 8] = std::array::from_fn(|i| m.data_bus.read8(0x1FC03 + i as u32));
        if &sig == b"NEC 2.00" {
            ipl_loaded = true;
            break;
        }
    }

    assert!(
        ipl_loaded,
        "BIOS did not load MS-DOS 3.3 IPL to 1FC0:0000 from {image_rel} (CS:IP={:04X}:{:04X}, itf={})",
        m.cpu.seg_regs(REG_CS),
        m.cpu.ip(),
        m.data_bus.is_itf_bank()
    );
}

pub(super) fn push_pc98_key_tap(
    events: &mut VecDeque<crate::sync_state::EmuInputEvent>,
    make_code: u8,
) {
    use crate::sync_state::{EmuInputEvent, EmuInputKind};
    events.push_back(EmuInputEvent {
        kind: EmuInputKind::Key,
        timestamp_ms: 0,
        fire_cycle: 0,
        scan_code: make_code,
        pressed: true,
        x_rel: 0,
        y_rel: 0,
    });
    events.push_back(EmuInputEvent {
        kind: EmuInputKind::Key,
        timestamp_ms: 0,
        fire_cycle: 0,
        scan_code: make_code | 0x80,
        pressed: false,
        x_rel: 0,
        y_rel: 0,
    });
}

pub(super) fn read_pc98_tvram_ascii(m: &mut Machine) -> String {
    let mut out = String::new();
    for row in 0..25u32 {
        let mut line = String::new();
        for col in 0..80u32 {
            let addr = 0xA0000 + (row * 80 + col) * 2;
            let lo = m.data_bus.read8(addr);
            let hi = m.data_bus.read8(addr + 1);
            if hi == 0 && (0x20..=0x7E).contains(&lo) {
                line.push(lo as char);
            } else {
                line.push(' ');
            }
        }
        let trimmed = line.trim_end();
        if !trimmed.is_empty() {
            out.push_str(trimmed);
            out.push('\n');
        }
    }
    out
}

pub(super) fn make_p20_test_config(enable_sound86: bool) -> MachineConfig {
    MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            enable_sound86,
            ..Pc98Config::default()
        },
    }
}

pub(super) fn make_p22_emu_core(itf_code: &[u8], rtc_det: bool) -> crate::emu_api::EmuCore {
    use crate::emu_api::{EmuCore, RtcClockSource, RtcDateTime};
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let mut itf = vec![0x90; PC98_ITF_ROM_SIZE];
    // Reset vector at 0xFFFF:0x0000 -> itf offset 0x7FF0: JMP FAR F800:0000
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);
    itf[..itf_code.len()].copy_from_slice(itf_code);

    let mut cfg = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(bios),
            itf_data: Some(itf),
            rtc_clock: if rtc_det {
                RtcClockSource::Deterministic {
                    base: RtcDateTime {
                        year: 1995,
                        month: 1,
                        day: 1,
                        hour: 12,
                        minute: 0,
                        second: 0,
                    },
                }
            } else {
                RtcClockSource::HostLocal
            },
            ..Pc98Config::default()
        },
    };
    cfg.pc98.enable_sound86 = true;
    let mut core = EmuCore::new();
    core.init_machine(cfg).expect("init_machine");
    core
}
