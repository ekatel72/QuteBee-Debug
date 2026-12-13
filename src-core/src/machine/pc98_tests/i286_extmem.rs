// SPDX-License-Identifier: GPL-2.0-or-later

use crate::{
    machine::{cpu::REG_CS, Machine, MachineConfig, Pc98Config},
    types::{PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_ITF_ROM_SIZE},
};
use std::collections::VecDeque;
use std::path::Path;

#[test]
fn pc98_p17_i286_ports_and_real_itf_ux_boot() {
    let config_smoke = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: crate::machine::CpuModel::I286,
            bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            ..Pc98Config::default()
        },
    };
    let mut m_smoke = Machine::new();
    m_smoke.init(config_smoke);

    // Port 0x42 bit1 == 0 (80286)
    assert_eq!(m_smoke.data_bus.read_port_u8(0x42), 0x94);
    // Port 0xF6 A20 control
    assert_eq!(m_smoke.data_bus.read_port_u8(0xF6) & 0x01, 0x01); // A20 OFF
    m_smoke.data_bus.write_port_u8(0xF6, 0x02);
    assert_eq!(m_smoke.data_bus.read_port_u8(0xF6) & 0x01, 0x00); // A20 ON
    assert_eq!(m_smoke.data_bus.read_port_u8(0xF2), 0xFE);
    m_smoke.data_bus.write_port_u8(0xF6, 0x03);
    assert_eq!(m_smoke.data_bus.read_port_u8(0xF6) & 0x01, 0x01); // A20 OFF

    // Real PC-9801UX ROM boot test in 80286 mode (executes UX ITF protected-mode self-test!)
    let bios_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed/bios_ux.rom");
    let itf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed/itf_ux.rom");
    if !bios_path.exists() || !itf_path.exists() {
        return;
    }

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: crate::machine::CpuModel::I286,
            bios_data: Some(std::fs::read(&bios_path).expect("read bios_ux.rom")),
            itf_data: Some(std::fs::read(&itf_path).expect("read itf_ux.rom")),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);
    assert_eq!(m.cpu.seg_regs(REG_CS), 0xF000);
    assert_eq!(m.cpu.ip(), 0xFFF0);

    let mut events = VecDeque::new();
    let mut reached_bios = false;
    for _frame in 0..240 {
        m.execute_frame(&mut events);
        if !m.data_bus.is_itf_bank() {
            reached_bios = true;
            break;
        }
    }
    assert!(
        reached_bios,
        "PC-9801UX ITF did not finish 80286 POST and switch to BIOS bank (CS:IP={:04X}:{:04X}, PM={})",
        m.cpu.seg_regs(REG_CS),
        m.cpu.ip(),
        m.cpu.is_protected_mode()
    );
}

#[test]
fn pc98_p18_ext_ram_14_6mb_a20_hole_and_bank_windows() {
    use crate::types::{PC98_EXT_MEM_14M_KB, PC98_EXT_MEM_MAX_KB};

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: crate::machine::CpuModel::I286,
            ext_mem_kb: PC98_EXT_MEM_MAX_KB, // 14.6MB = 14,976KB (117 * 128KB)
            mem_hole_15m: false,
            bios_data: Some(vec![0xBB; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0xAA; PC98_ITF_ROM_SIZE]),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);

    assert_eq!(m.ext_mem_kb(), PC98_EXT_MEM_MAX_KB);
    assert_eq!(m.effective_ext_mem_128k_blocks(), 117); // 0x75

    // 1. A20 OFF: 0x100000 wraps to 0x000000
    m.data_bus.write8(0x00_0010, 0x11);
    assert!(!m.data_bus.a20_enabled());
    assert_eq!(m.data_bus.read8(0x10_0010), 0x11);

    // 2. A20 ON: 0x100000..=0xEFFFFF and 0xF00000..=0xF9FFFF are independent extended RAM
    m.data_bus.write_port_u8(0xF6, 0x02);
    assert!(m.data_bus.a20_enabled());
    m.data_bus.write8(0x10_0010, 0x22);
    m.data_bus.write8(0xEF_FFFF, 0x33);
    m.data_bus.write8(0xF0_0000, 0x44);
    m.data_bus.write8(0xF9_FFFF, 0x55);
    assert_eq!(m.data_bus.read8(0x00_0010), 0x11);
    assert_eq!(m.data_bus.read8(0x10_0010), 0x22);
    assert_eq!(m.data_bus.read8(0xEF_FFFF), 0x33);
    assert_eq!(m.data_bus.read8(0xF0_0000), 0x44);
    assert_eq!(m.data_bus.read8(0xF9_FFFF), 0x55);
    // 0xFA0000..0xFE7FFF is hardware reserve (open bus 0xFF)
    m.data_bus.write8(0xFA_0000, 0x99);
    assert_eq!(m.data_bus.read8(0xFA_0000), 0xFF);
    // 0xFE8000..=0xFFFFFF mirrors BIOS / ITF ROM
    assert_eq!(m.data_bus.read8(0xFF_FFF0), 0xAA); // ITF bank active

    // 3. Port 0x043B bit2 = 1 enables 15MB memory hole (disconnects 0xF00000..=0xF9FFFF)
    m.data_bus.write_port_u8(0x043B, 0x04);
    assert_eq!(m.data_bus.read_port_u8(0x043B), 0x04);
    assert_eq!(
        m.effective_ext_mem_128k_blocks(),
        (PC98_EXT_MEM_14M_KB / 128) as u8
    ); // 112 (0x70)
    assert_eq!(m.data_bus.read8(0xEF_FFFF), 0x33); // below 15MB unaffected
    assert_eq!(m.data_bus.read8(0xF0_0000), 0xFF); // inside hole -> open bus
    assert_eq!(m.data_bus.read8(0xF9_FFFF), 0xFF);
    m.data_bus.write8(0xF0_0000, 0xEE); // ignored while hole active
    m.data_bus.write_port_u8(0x043B, 0x00); // disable hole -> old RAM intact
    assert_eq!(m.data_bus.read8(0xF0_0000), 0x44);
    assert_eq!(m.effective_ext_mem_128k_blocks(), 117);

    // 4. Port 0x0461: 0x080000..=0x09FFFF (128KB) bank window into extended RAM
    m.data_bus.write8(0x08_0010, 0x77); // conventional RAM
    m.data_bus.write_port_u8(0x0461, 0x10); // map 0x100000..=0x11FFFF at 0x080000..=0x09FFFF
    assert_eq!(m.data_bus.read8(0x08_0010), 0x22); // reads 0x100010!
    m.data_bus.write8(0x08_0020, 0x66);
    assert_eq!(m.data_bus.read8(0x10_0020), 0x66);
    m.data_bus.write_port_u8(0x0461, 0x08); // restore conventional RAM
    assert_eq!(m.data_bus.read8(0x08_0010), 0x77);

    // 5. Soft reset clears ext_ram and restores A20 OFF & bank defaults
    m.reset(crate::machine::ResetKind::Soft).unwrap();
    assert!(!m.data_bus.a20_enabled());
    m.data_bus.write_port_u8(0xF2, 0x00);
    assert_eq!(m.data_bus.read8(0x10_0010), 0x00);
}

#[test]
fn pc98_p18_v30_mode_ignores_ext_mem_config() {
    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: crate::machine::CpuModel::V30,
            ext_mem_kb: 4096,
            bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);
    assert_eq!(m.ext_mem_kb(), 0);
    assert_eq!(m.effective_ext_mem_128k_blocks(), 0);
}

#[test]
fn pc98_p18_real_itf_ux_counts_1mb_extended_memory_into_0401h() {
    let bios_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed/bios_ux.rom");
    let itf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed/itf_ux.rom");
    if !bios_path.exists() || !itf_path.exists() {
        return;
    }

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: crate::machine::CpuModel::I286,
            ext_mem_kb: 1024, // 1MB = 8 * 128KB
            mem_hole_15m: false,
            bios_data: Some(std::fs::read(&bios_path).expect("read bios_ux.rom")),
            itf_data: Some(std::fs::read(&itf_path).expect("read itf_ux.rom")),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);

    let mut events = VecDeque::new();
    let mut reached_bios = false;
    // Note: itf_ux.rom temporarily switches to BIOS bank (0x043D=0x12) early on to checksum
    // bios_ux.rom before the RAM test, then switches back to ITF. Wait until ITF has written
    // conventional memory size to 0000:0501h and handed off to BIOS.
    for _frame in 0..600 {
        m.execute_frame(&mut events);
        if !m.data_bus.is_itf_bank() && m.data_bus.read8(0x00501) != 0 {
            reached_bios = true;
            break;
        }
    }
    assert!(
        reached_bios,
        "PC-9801UX ITF did not finish 1MB extended memory POST"
    );
    // Real PC-9801UX ITF writes detected 128KB block count to 0000:0401h (1MB -> 0x08).
    assert_eq!(m.data_bus.read8(0x00401), 0x08);
}
