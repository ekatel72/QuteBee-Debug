// SPDX-License-Identifier: GPL-2.0-or-later

use super::make_pc98_machine;
use crate::{
    machine::{Machine, MachineConfig, Pc98Config},
    types::{PC98_BIOS_ROM_SIZE, PC98_ITF_ROM_SIZE},
};

#[test]
fn p21_pit_ch0_event_driven_zero_jitter_irq0() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Program PIT ch0 Mode 0, reload = 24576 -> exactly 100,000 CPU cycles @ 10MHz / 2.4576MHz
    m.data_bus.write_port_u8(0x77, 0x30);
    m.data_bus.write_port_u8(0x71, (24576 & 0xFF) as u8);
    m.data_bus.write_port_u8(0x71, (24576 >> 8) as u8);

    // Confirm event scheduler directly scheduled PIT ch0 at exact cycle 100,000
    // (no 48kHz polling every ~208 cycles!)
    assert!(
        m.data_bus.next_fire_cycle() >= 10_000,
        "48kHz polling must be gone; next_fire={}",
        m.data_bus.next_fire_cycle()
    );

    // Advance to 1 cycle before deadline -> no I8253 event yet
    m.data_bus.update_timing(99_999);
    let early = m.data_bus.take_callees();
    assert!(
        !early
            .iter()
            .any(|c| matches!(c, crate::types::TimerCalleeId::I8253)),
        "PIT ch0 must not fire before exact cycle 100,000"
    );

    // Advance to exact cycle 100,000 -> fires with zero jitter
    m.data_bus.update_timing(100_000);
    let exact = m.data_bus.take_callees();
    assert!(
        exact
            .iter()
            .any(|c| matches!(c, crate::types::TimerCalleeId::I8253)),
        "PIT ch0 must fire at exact cycle 100,000"
    );
    let resp = m.data_bus.pit8253_tick();
    assert_eq!(resp.i8259_irq, Some(0));
}

#[test]
fn p21_pit_8mhz_base_clock_syncs_with_port42_bit5() {
    let mut cfg = MachineConfig {
        clock_mhz: 8.0,
        pc98: Pc98Config {
            bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            pit_clock_8mhz: true,
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(cfg.clone());

    // Port 0x42 bit5 (0x20) must be set in 8MHz base clock mode
    assert_eq!(m.data_bus.read_port_u8(0x42) & 0x20, 0x20);

    // Program ch0 Mode 2, reload = 19968 -> 100 Hz @ 1.9968MHz -> 80,000 cycles @ 8MHz
    m.data_bus.write_port_u8(0x77, 0x34);
    m.data_bus.write_port_u8(0x71, (19968 & 0xFF) as u8);
    m.data_bus.write_port_u8(0x71, (19968 >> 8) as u8);

    m.data_bus.update_timing(79_999);
    assert!(!m
        .data_bus
        .take_callees()
        .iter()
        .any(|c| matches!(c, crate::types::TimerCalleeId::I8253)));
    m.data_bus.update_timing(80_000);
    assert!(m
        .data_bus
        .take_callees()
        .iter()
        .any(|c| matches!(c, crate::types::TimerCalleeId::I8253)));

    // Compare with 10MHz base mode: port 0x42 bit5 must be 0
    cfg.pc98.pit_clock_8mhz = false;
    let mut m10 = Machine::new();
    m10.init(cfg);
    assert_eq!(m10.data_bus.read_port_u8(0x42) & 0x20, 0x00);
}

#[test]
fn p21_io_wait_out_5fh_and_toggle_on_off() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];

    let measure_out5f = |clock_mhz: f64, io_wait: bool| -> u64 {
        let cfg = MachineConfig {
            clock_mhz,
            pc98: Pc98Config {
                bios_data: Some(bios.clone()),
                itf_data: Some(itf.clone()),
                io_wait_enabled: io_wait,
                ..Pc98Config::default()
            },
        };
        let mut m = Machine::new();
        m.init(cfg);
        let _ = m.data_bus.take_pending_bus_cycles();
        m.data_bus.write_port_u8(0x5F, 0x00);
        m.data_bus.take_pending_bus_cycles()
    };

    // At 10MHz: 0.6us == 6 cycles; at 20MHz: 0.6us == 12 cycles; disabled: 0 cycles
    assert_eq!(measure_out5f(10.0, true), 6);
    assert_eq!(measure_out5f(20.0, true), 12);
    assert_eq!(measure_out5f(10.0, false), 0);
}

#[test]
fn p21_dmac_bus_hold_cycles_charged_on_sasi_transfer() {
    use crate::machine::modules::disk::hdd::{HddImage, SASI_SPECS};

    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    let raw = vec![0x5A; SASI_SPECS[0].body_bytes() as usize];
    m.data_bus
        .pc98_sasi_mount_image(0, HddImage::from_bytes_sasi(raw, None).unwrap())
        .unwrap();

    // Program DMAC ch0 for 256-byte write to 0x20000
    m.data_bus.write_port_u8(0x19, 0x00);
    m.data_bus.write_port_u8(0x27, 0x02);
    m.data_bus.write_port_u8(0x01, 0x00);
    m.data_bus.write_port_u8(0x01, 0x00);
    m.data_bus.write_port_u8(0x03, 0xFF);
    m.data_bus.write_port_u8(0x03, 0x00);
    m.data_bus.write_port_u8(0x17, 0x44); // single, write-to-mem, ch0
    m.data_bus.write_port_u8(0x15, 0x00); // unmask ch0

    // Drain setup I/O wait cycles before issuing SASI Read command
    let _ = m.data_bus.take_pending_bus_cycles();
    m.data_bus.write_port_u8(0x82, 0x43); // NRDSW | DMAE | INTE
    m.data_bus.write_port_u8(0x80, 0x01); // select
    for b in [0x08u8, 0x00, 0x00, 0x00, 0x01, 0x00] {
        m.data_bus.write_port_u8(0x80, b);
    }

    // 256 bytes * 8 cycles/byte (@10MHz) = 2048 DMA bus-hold cycles + C-Bus I/O waits
    let charged = m.data_bus.take_pending_bus_cycles();
    assert!(
        charged >= 2048,
        "Expected >= 2048 DMA bus-hold cycles for 256B transfer, got {charged}"
    );
}

#[test]
fn p21_gdc_vsync_hsync_raster_phase_and_frame_rate_sync() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // 24.83kHz default mode: target frame rate ≈ 56.42 Hz
    assert!(
        (m.target_frame_rate_hz() - 56.423).abs() < 0.05,
        "unexpected 24kHz VSYNC Hz: {}",
        m.target_frame_rate_hz()
    );

    // At cycle 0 (scanline 0, dot 0): VSYNC=1 (bit5), HSYNC=0 (bit6)
    let st0 = m.data_bus.read_port_u8(0x60);
    assert_ne!(st0 & 0x20, 0);
    assert_eq!(st0 & 0x40, 0);

    // Halfway through active display (cycle 90,000 @ 10MHz ≈ line 223): VSYNC=0
    m.data_bus.update_timing(90_000);
    let st_mid = m.data_bus.read_port_u8(0x60);
    assert_eq!(st_mid & 0x20, 0);

    // Arm VSYNC IRQ2 via port 0x64 and unmask IRQ2 on Master PIC
    m.data_bus.write_port_u8(0x02, 0x00);
    m.data_bus.write_port_u8(0x64, 0x00);

    // Advance past 1 full frame (~177,232 cycles @ 10MHz) -> Pc98Vsync fires -> IRQ2 (INT 0Ah)
    m.data_bus.update_timing(178_000);
    let callees = m.data_bus.take_callees();
    assert!(callees
        .iter()
        .any(|c| matches!(c, crate::types::TimerCalleeId::Pc98Vsync)));
    m.data_bus.pc98_vsync_tick();
    assert_eq!(m.data_bus.pic8259_nextintr(), Some(0x0A));
}

#[test]
fn p21_rtc_deterministic_mode_reproducible_across_instances() {
    use crate::machine::{RtcClockSource, RtcDateTime};

    let read_rtc = |m: &mut Machine| -> [u8; 6] {
        // Time Read (0x03) -> Register Shift (0x01) -> shift out 48 bits via port 0x33 bit0
        m.data_bus.write_port_u8(0x20, 0x03);
        m.data_bus.write_port_u8(0x20, 0x0B);
        m.data_bus.write_port_u8(0x20, 0x03);
        m.data_bus.write_port_u8(0x20, 0x01);
        m.data_bus.write_port_u8(0x20, 0x09);
        m.data_bus.write_port_u8(0x20, 0x01);

        let mut bytes = [0u8; 6];
        for byte_idx in (0..6).rev() {
            let mut b = 0u8;
            for bit in 0..8 {
                b |= (m.data_bus.read_port_u8(0x33) & 0x01) << bit;
                m.data_bus.write_port_u8(0x20, 0x11);
                m.data_bus.write_port_u8(0x20, 0x01);
            }
            bytes[byte_idx] = b;
        }
        bytes
    };

    let make_det = || {
        let cfg = MachineConfig {
            clock_mhz: 10.0,
            pc98: Pc98Config {
                bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
                itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
                rtc_clock: RtcClockSource::Deterministic {
                    base: RtcDateTime {
                        year: 1993,
                        month: 11,
                        day: 20,
                        hour: 10,
                        minute: 20,
                        second: 30,
                    },
                },
                ..Pc98Config::default()
            },
        };
        let mut m = Machine::new();
        m.init(cfg);
        m
    };

    let mut m1 = make_det();
    let mut m2 = make_det();
    m1.data_bus.update_timing(50_000_000); // +5.0 seconds
    m2.data_bus.update_timing(50_000_000);

    let t1 = read_rtc(&mut m1);
    let t2 = read_rtc(&mut m2);
    assert_eq!(t1, t2);
    assert_eq!(t1[0], 0x93);
    assert_eq!(t1[2], 0x20);
    assert_eq!(t1[3], 0x10);
    assert_eq!(t1[4], 0x20);
    assert_eq!(t1[5], 0x35); // 30s + 5s = 35s
}
