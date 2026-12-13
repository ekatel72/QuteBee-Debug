// SPDX-License-Identifier: GPL-2.0-or-later

use super::make_pc98_machine;
use crate::{
    machine::{cpu::REG_CS, Machine, MachineConfig, Pc98Config},
    types::{PC98_BIOS_ROM_SIZE, PC98_ITF_ROM_SIZE},
};
use std::collections::VecDeque;
use std::path::Path;

#[test]
fn pc98_memory_map_rom_protection_itf_bank_and_plane_e() {
    let mut bios = vec![0xBB; PC98_BIOS_ROM_SIZE];
    bios[0x00000] = 0xB1; // 0xE8000
    bios[0x10000] = 0xB2; // 0xF8000 (BIOS)

    let mut itf = vec![0xAA; PC98_ITF_ROM_SIZE];
    itf[0x0000] = 0x1F; // 0xF8000 (ITF)
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);

    let mut m = make_pc98_machine(bios, itf);

    m.data_bus.write8(0x00000, 0x5A);
    m.data_bus.write8(0x9FFFF, 0xA5);
    assert_eq!(m.data_bus.read8(0x00000), 0x5A);
    assert_eq!(m.data_bus.read8(0x9FFFF), 0xA5);

    m.data_bus.write8(0xA0000, 0x41);
    m.data_bus.write8(0xA8000, 0x11);
    m.data_bus.write8(0xB8000, 0x22);
    assert_eq!(m.data_bus.read8(0xA0000), 0x41);
    assert_eq!(m.data_bus.read8(0xA8000), 0x11);
    assert_eq!(m.data_bus.read8(0xB8000), 0x22);

    m.data_bus.write8(0xE0000, 0x77);
    assert_eq!(m.data_bus.read8(0xE0000), 0xFF);
    m.data_bus.write_port_u8(0x6A, 0x01);
    m.data_bus.write8(0xE0000, 0x77);
    assert_eq!(m.data_bus.read8(0xE0000), 0x77);
    m.data_bus.write_port_u8(0x6A, 0x00);
    assert_eq!(m.data_bus.read8(0xE0000), 0xFF);

    assert!(m.data_bus.is_itf_bank());
    assert_eq!(m.data_bus.read8(0xE8000), 0xB1);
    assert_eq!(m.data_bus.read8(0xF8000), 0x1F);
    assert_eq!(m.data_bus.read8(0xFFFF0), 0xEA);
    m.data_bus.write8(0xF8000, 0x00);
    assert_eq!(m.data_bus.read8(0xF8000), 0x1F);

    m.data_bus.write_port_u8(0x043D, 0x12);
    assert!(!m.data_bus.is_itf_bank());
    assert_eq!(m.data_bus.read8(0xF8000), 0xB2);

    m.data_bus.write_port_u8(0x043D, 0x10);
    assert!(m.data_bus.is_itf_bank());
    assert_eq!(m.data_bus.read8(0xF8000), 0x1F);
}

#[test]
fn pc98_chipset_wiring_smoke_test() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    assert_eq!(m.data_bus.read_port_u8(0x42), 0x96);
    assert_eq!(m.data_bus.read_port_u8(0x31), 0xE3);
    assert_eq!(m.data_bus.read_port_u8(0x35), 0xF9);
    assert_eq!(m.data_bus.read_port_u8(0xF2), 0xFF);
    m.data_bus.write_port_u8(0xF2, 0x00);
    assert_eq!(m.data_bus.read_port_u8(0xF2), 0xFE);
    assert_eq!(m.data_bus.read_port_u8(0x90), 0x80);
    assert_eq!(m.data_bus.read_port_u8(0x94), 0x44);
    assert_eq!(m.data_bus.read_port_u8(0xBE), 0xFB);
    assert_eq!(m.data_bus.read_port_u8(0x43), 0x85);
}

#[test]
fn pc98_real_itf_ux_post_advances() {
    let bios_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed/bios_ux.rom");
    let itf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed/itf_ux.rom");
    if !bios_path.exists() || !itf_path.exists() {
        // Skip if the ROM environment is not configured
        return;
    }

    let bios = std::fs::read(&bios_path).expect("read bios_ux.rom");
    let itf = std::fs::read(&itf_path).expect("read itf_ux.rom");
    let mut m = make_pc98_machine(bios, itf);

    assert_eq!(m.cpu.seg_regs(REG_CS), 0xFFFF);
    assert_eq!(m.cpu.ip(), 0x0000);
    assert!(m.data_bus.is_itf_bank());

    let mut events = VecDeque::new();
    let mut saw_bios_bank = false;
    let mut saw_tvram_write = false;

    for _frame in 0..180 {
        m.execute_frame(&mut events);
        if !m.data_bus.is_itf_bank() {
            saw_bios_bank = true;
            break;
        }
        if !saw_tvram_write {
            for off in (0..0x1000u32).step_by(2) {
                let ch = m.data_bus.read8(0xA0000 + off);
                if ch != 0x00 && ch != 0x20 {
                    saw_tvram_write = true;
                    break;
                }
            }
        }
    }

    let mem_count_b = m.data_bus.read8(0x00401);
    assert!(
        saw_bios_bank || saw_tvram_write || mem_count_b > 0,
        "ITF POST did not advance: CS:IP={:04X}:{:04X}, itf_bank={}, [0:0401h]={:#04X}",
        m.cpu.seg_regs(REG_CS),
        m.cpu.ip(),
        m.data_bus.is_itf_bank(),
        mem_count_b
    );
}

#[test]
fn pc98_p14_bus_mouse_ports_nibbles_and_irq15h() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Default: all buttons released (active low upper nibble).
    assert_eq!(m.data_bus.read_port_u8(0x7FD9) & 0xF0, 0xF0);

    // Advance the clock, move +0x23 in X, and latch via HC (Port C bit7)
    // rising edge after calc_mousexy() has delivered the movement.
    m.data_bus.update_timing(1_000_000);
    m.data_bus.pc98_mouse_move_event(0x23, 0x00);
    m.data_bus.write_port_u8(0x7FDD, 0x00); // HC=0
    m.data_bus.update_timing(11_000_000); // +1 second: full movement delivered
    m.data_bus.write_port_u8(0x7FDD, 0x80); // HC=1 -> latch
    assert_eq!(m.data_bus.read_port_u8(0x7FD9) & 0x0F, 0x03); // lower nibble
    m.data_bus.write_port_u8(0x7FDD, 0xA0); // HC=1 + upper nibble select
    assert_eq!(m.data_bus.read_port_u8(0x7FD9) & 0x0F, 0x02); // upper nibble

    // IRQ 13 fires while unmasked; slave ICW2=0x10 -> INT 10h+5 = 15h.
    m.data_bus.write_port_u8(0x0A, 0x51); // slave IMR: unmask IRQ13 (0x71 & !0x20)
    m.data_bus.pc98_mouse_tick();
    assert_eq!(m.data_bus.pic8259_nextintr(), Some(0x15));
}

#[test]
fn pc98_p12_soft_and_hard_reset_behavior() {
    use crate::machine::ResetKind;

    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Switch off ITF bank, modify RAM and Memory Switch (MSW)
    m.data_bus.write_port_u8(0x043D, 0x12);
    assert!(!m.data_bus.is_itf_bank());
    m.data_bus.write8(0x01000, 0x77);
    m.data_bus.write_port_u8(0x68, 0x0D); // enable MSW write
    m.data_bus.write8(0xA3FE2, 0xAB);
    assert_eq!(m.data_bus.read8(0xA3FE2), 0xAB);

    // Soft reset: ITF bank returns ON, CPU resets to FFFF:0000, main RAM cleared, MSW preserved
    m.reset(ResetKind::Soft).unwrap();
    assert!(m.data_bus.is_itf_bank());
    assert_eq!(m.cpu.seg_regs(REG_CS), 0xFFFF);
    assert_eq!(m.cpu.ip(), 0x0000);
    assert_eq!(m.data_bus.read8(0x01000), 0x00);
    assert_eq!(m.data_bus.read8(0xA3FE2), 0xAB);

    // Hard reset: MSW restored to PC98_DEFAULT_MEMSW (0x48)
    m.reset(ResetKind::Hard).unwrap();
    assert!(m.data_bus.is_itf_bank());
    assert_eq!(m.data_bus.read8(0xA3FE2), 0x48);
}

#[test]
fn pc98_p13_clock_fixed_bounds_clamp_and_live_update() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let config = MachineConfig {
        clock_mhz: 200.0,
        pc98: Pc98Config {
            bios_data: Some(bios),
            itf_data: Some(itf),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);

    // Clamped to fixed upper bound (100 MHz) at init
    assert_eq!(m.clock_mhz(), 100.0);
    assert_eq!(m.spd_ctrl.max_cycles_per_sec(), 100_000_000);

    // Live update below fixed lower bound clamps to 5 MHz
    assert_eq!(m.set_clock_mhz(2.5), 5.0);
    assert_eq!(m.clock_mhz(), 5.0);
    assert_eq!(m.spd_ctrl.max_cycles_per_sec(), 5_000_000);

    // Valid mid-range clock (40 MHz) applies directly
    assert_eq!(m.set_clock_mhz(40.0), 40.0);
    assert_eq!(m.spd_ctrl.max_cycles_per_sec(), 40_000_000);
}

#[test]
fn pc98_p13_memsw_persistence_and_hard_reset() {
    use crate::machine::ResetKind;

    let custom_memsw = [0x4A, 0x05, 0x04, 0x01, 0x02, 0x00, 0x00, 0x6E];
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let config = MachineConfig {
        pc98: Pc98Config {
            memsw: custom_memsw,
            bios_data: Some(bios),
            itf_data: Some(itf),
            ..Pc98Config::default()
        },
        ..MachineConfig::default()
    };
    let mut m = Machine::new();
    m.init(config);

    // Configured memsw is loaded at 0xA3FE2 + i*4
    assert_eq!(m.memsw(), custom_memsw);
    assert_eq!(m.data_bus.read8(0xA3FE2), 0x4A);
    assert_eq!(m.data_bus.read8(0xA3FF2), 0x02);

    // Guest modifies MSW (e.g. via HELP setup screen or SWITCH.EXE)
    m.data_bus.write_port_u8(0x68, 0x0D); // enable MSW write
    m.data_bus.write8(0xA3FE2, 0x55);
    assert_eq!(m.memsw()[0], 0x55);

    // Soft reset preserves live guest MSW modification
    m.reset(ResetKind::Soft).unwrap();
    assert_eq!(m.memsw()[0], 0x55);

    // Hard reset restores configured initial_memsw
    m.reset(ResetKind::Hard).unwrap();
    assert_eq!(m.memsw(), custom_memsw);
}
