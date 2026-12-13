// SPDX-License-Identifier: GPL-2.0-or-later

use super::make_pc98_machine;
use crate::{
    machine::{Machine, MachineConfig, Pc98Config},
    types::{PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_ITF_ROM_SIZE},
};
use std::collections::VecDeque;
use std::path::Path;

#[test]
fn pc98_p4_cg_window_and_msw_protection() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    m.data_bus.write8(0xA2000, 0xE1);
    m.data_bus.write8(0xA2001, 0x55);
    assert_eq!(m.data_bus.read8(0xA2000), 0xE1);
    assert_eq!(m.data_bus.read8(0xA2001), 0x00);

    m.data_bus.write8(0xA3FE2, 0xAB);
    assert_eq!(m.data_bus.read8(0xA3FE2), 0x48);
    m.data_bus.write_port_u8(0x68, 0x0D);
    m.data_bus.write8(0xA3FE2, 0xAB);
    assert_eq!(m.data_bus.read8(0xA3FE2), 0xAB);
    m.data_bus.write_port_u8(0x68, 0x0C);
    m.data_bus.write8(0xA3FE2, 0x11);
    assert_eq!(m.data_bus.read8(0xA3FE2), 0xAB);

    m.data_bus.write_port_u8(0xA1, 0x21);
    m.data_bus.write_port_u8(0xA3, 0x56);
    m.data_bus.write_port_u8(0xA5, 0x20);
    m.data_bus.write8(0xA4001, 0xC3); // row 0
    assert_eq!(m.data_bus.read8(0xA4001), 0xC3);
    assert_eq!(m.data_bus.read_port_u8(0xA9), 0xC3);
}

#[test]
fn pc98_p4_real_rom_renders_japanese_bios_text() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed");
    let bios_path = base.join("bios_ux.rom");
    let itf_path = base.join("itf_ux.rom");
    let font_path = base.join("font_ux.rom");
    if !bios_path.exists() || !itf_path.exists() || !font_path.exists() {
        return;
    }

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(std::fs::read(&bios_path).expect("read bios_ux.rom")),
            itf_data: Some(std::fs::read(&itf_path).expect("read itf_ux.rom")),
            font_data: Some(std::fs::read(&font_path).expect("read font_ux.rom")),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);

    let mut events = VecDeque::new();
    let mut max_nonblack_pixels = 0usize;
    let mut saw_kanji_in_tvram = false;

    for _frame in 0..240 {
        m.execute_frame(&mut events);
        m.data_bus.render_screen();
        let (fb, _stride, w, h) = m.data_bus.texture_data();
        assert_eq!((w, h), (640, 400));
        let nonblack = fb.iter().filter(|&&px| px != 0xFF00_0000).count();
        max_nonblack_pixels = max_nonblack_pixels.max(nonblack);
        if !saw_kanji_in_tvram {
            for cell in 0..2000u32 {
                let hi = m.data_bus.read8(0xA0000 + cell * 2 + 1);
                if hi != 0 {
                    saw_kanji_in_tvram = true;
                    break;
                }
            }
        }
        if !m.data_bus.is_itf_bank() && max_nonblack_pixels > 500 && saw_kanji_in_tvram {
            break;
        }
    }

    assert!(
        max_nonblack_pixels > 100,
        "Expected visible text pixels on 640x400 framebuffer, got max_nonblack={max_nonblack_pixels}"
    );
}

#[test]
fn pc98_p7_grcg_tdw_rmw_tcr_and_bank_switching() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Enable analog 16-color mode so E plane (0xE0000..0xE7FFF) is accessible
    m.data_bus.write_port_u8(0x6A, 0x01);

    // 1. GRCG TDW (0x80): tile = [B=0xAA, R=0x55, G=0xF0, E=0x0F]
    m.data_bus.write_port_u8(0x7C, 0x80);
    assert_eq!(m.data_bus.read_port_u8(0x7C), 0x80);
    m.data_bus.write_port_u8(0x7E, 0xAA);
    m.data_bus.write_port_u8(0x7E, 0x55);
    m.data_bus.write_port_u8(0x7E, 0xF0);
    m.data_bus.write_port_u8(0x7E, 0x0F);

    // CPU write in TDW ignores CPU data and writes tiles to all 4 unmasked planes
    m.data_bus.write8(0xA8010, 0x00);

    // TCR read (CG=1, MODE=0): all 4 planes match tiles -> 0xFF
    assert_eq!(m.data_bus.read8(0xA8010), 0xFF);

    // Disable GRCG and verify each plane directly
    m.data_bus.write_port_u8(0x7C, 0x00);
    assert_eq!(m.data_bus.read8(0xA8010), 0xAA);
    assert_eq!(m.data_bus.read8(0xB0010), 0x55);
    assert_eq!(m.data_bus.read8(0xB8010), 0xF0);
    assert_eq!(m.data_bus.read8(0xE0010), 0x0F);

    // 2. GRCG RMW (0xC0 | mask_E=0x08 -> 0xC8): tiles = [0xFF, 0x00, 0xFF, 0xFF]
    m.data_bus.write_port_u8(0x7C, 0xC8);
    m.data_bus.write_port_u8(0x7E, 0xFF);
    m.data_bus.write_port_u8(0x7E, 0x00);
    m.data_bus.write_port_u8(0x7E, 0xFF);
    m.data_bus.write_port_u8(0x7E, 0xFF);
    m.data_bus.write8(0xA8010, 0x0F); // update low nibble only, E plane masked

    m.data_bus.write_port_u8(0x7C, 0x00);
    assert_eq!(m.data_bus.read8(0xA8010), 0xAF);
    assert_eq!(m.data_bus.read8(0xB0010), 0x50);
    assert_eq!(m.data_bus.read8(0xB8010), 0xFF);
    assert_eq!(m.data_bus.read8(0xE0010), 0x0F); // unchanged (masked)

    // 3. Access bank switching (port 0xA6): bank 1 is independent of bank 0
    m.data_bus.write_port_u8(0xA6, 1);
    assert_eq!(m.data_bus.read8(0xA8010), 0x00);
    m.data_bus.write8(0xA8010, 0x3C);
    assert_eq!(m.data_bus.read8(0xA8010), 0x3C);
    m.data_bus.write_port_u8(0xA6, 0);
    assert_eq!(m.data_bus.read8(0xA8010), 0xAF);
}

#[test]
fn pc98_p7_slave_gdc_vecte_and_framebuffer_compositing() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // 400-line graphics + analog 16-color + custom palette 15 = pure magenta 0xFFFF00FF
    m.data_bus.write_port_u8(0x68, 0x08); // 400-line graphics
    m.data_bus.write_port_u8(0x6A, 0x01); // analog 16-color
    m.data_bus.write_port_u8(0xA8, 15);
    m.data_bus.write_port_u8(0xAA, 0x00); // G=0
    m.data_bus.write_port_u8(0xAC, 0x0F); // R=15
    m.data_bus.write_port_u8(0xAE, 0x0F); // B=15

    // Slave GDC: CSRFORM lr=1, START, TEXTW pattern=0xFFFF, WDAT op=replace
    m.data_bus.write_port_u8(0xA2, 0x4B);
    m.data_bus.write_port_u8(0xA0, 0x00);
    m.data_bus.write_port_u8(0xA0, 0x00);
    m.data_bus.write_port_u8(0xA0, 0x00);
    m.data_bus.write_port_u8(0xA2, 0x0D); // Slave START

    // Enable GRCG RMW with all planes tile=0xFF (color 15) so Slave GDC draws in color 15
    m.data_bus.write_port_u8(0x7C, 0xC0);
    for _ in 0..4 {
        m.data_bus.write_port_u8(0x7E, 0xFF);
    }

    // CSRW = (x=16, y=20) on B plane (csrw = (1<<14) | (20*40 + 1) = 0x4321)
    let word_addr: u16 = 20 * 40 + 1;
    let csrw: u32 = (1 << 14) | (word_addr as u32);
    m.data_bus.write_port_u8(0xA2, 0x49); // CSRW
    m.data_bus.write_port_u8(0xA0, (csrw & 0xFF) as u8);
    m.data_bus.write_port_u8(0xA0, ((csrw >> 8) & 0xFF) as u8);
    m.data_bus.write_port_u8(0xA0, ((csrw >> 16) & 0xFF) as u8);

    // TEXTW = 0xFFFF
    m.data_bus.write_port_u8(0xA2, 0x78);
    m.data_bus.write_port_u8(0xA0, 0xFF);
    m.data_bus.write_port_u8(0xA0, 0xFF);

    // WDAT op=replace (0x20), VECTW horizontal line (ope=0x08 | dir=2, dc=15 -> 16px)
    m.data_bus.write_port_u8(0xA2, 0x20);
    m.data_bus.write_port_u8(0xA2, 0x4C); // VECTW
    m.data_bus.write_port_u8(0xA0, 0x08 | 2); // line, dir=2 (+x)
    m.data_bus.write_port_u8(0xA0, 15); // dc lo
    m.data_bus.write_port_u8(0xA0, 0); // dc hi
    m.data_bus.write_port_u8(0xA0, 0); // d lo
    m.data_bus.write_port_u8(0xA0, 0); // d hi
    m.data_bus.write_port_u8(0xA0, 0); // d2 lo
    m.data_bus.write_port_u8(0xA0, 0); // d2 hi
    m.data_bus.write_port_u8(0xA0, 0); // d1 lo
    m.data_bus.write_port_u8(0xA0, 0); // d1 hi
    m.data_bus.write_port_u8(0xA0, 0); // dm lo
    m.data_bus.write_port_u8(0xA0, 0); // dm hi
    m.data_bus.write_port_u8(0xA2, 0x6C); // VECTE

    // Render framebuffer and verify pixels (16..32, 20) are magenta (color 15)
    m.data_bus.render_screen();
    let (fb, _stride, w, h) = m.data_bus.texture_data();
    assert_eq!((w, h), (640, 400));
    let row = 20 * 640;
    assert_eq!(fb[row + 15], 0xFF00_0000);
    for x in 16..32 {
        assert_eq!(fb[row + x], 0xFFFF_00FF, "pixel ({x}, 20) mismatch");
    }
    assert_eq!(fb[row + 32], 0xFF00_0000);
}

#[test]
fn pc98_p8_egc_mode2_gating_shifted_blit_and_render() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // 400-line graphics + analog 16-color + Slave GDC START (lr=1)
    m.data_bus.write_port_u8(0x68, 0x08);
    m.data_bus.write_port_u8(0x6A, 0x01);
    m.data_bus.write_port_u8(0xA2, 0x4B);
    m.data_bus.write_port_u8(0xA0, 0x00);
    m.data_bus.write_port_u8(0xA0, 0x00);
    m.data_bus.write_port_u8(0xA0, 0x00);
    m.data_bus.write_port_u8(0xA2, 0x0D);

    // Set palette 9 (B=1, E=1) to pure blue 0xFF0000FF, palette 12 (G=1, E=1) to pure green 0xFF00FF00
    m.data_bus.write_port_u8(0xA8, 9);
    m.data_bus.write_port_u8(0xAA, 0x00);
    m.data_bus.write_port_u8(0xAC, 0x00);
    m.data_bus.write_port_u8(0xAE, 0x0F);

    m.data_bus.write_port_u8(0xA8, 12);
    m.data_bus.write_port_u8(0xAA, 0x0F);
    m.data_bus.write_port_u8(0xAC, 0x00);
    m.data_bus.write_port_u8(0xAE, 0x00);

    // Paint 8 pixels at (x=0..8, y=0) with color 9 (B=0xFF, E=0xFF) via direct VRAM
    m.data_bus.write8(0xA8000, 0xFF);
    m.data_bus.write8(0xE0000, 0xFF);

    // Enable EGC mode via standard 0x6A sequence: 0x07 (unlock) -> 0x05 (EGC ON) -> 0x06 (lock)
    m.data_bus.write_port_u8(0x6A, 0x07);
    m.data_bus.write_port_u8(0x6A, 0x05);
    m.data_bus.write_port_u8(0x6A, 0x06);

    // Configure EGC registers (16-bit writes to 0x04A0..0x04AE) while 0x7C CG=0
    m.data_bus.write_port_u16(0x04A0, 0xFFF0); // enable all 4 planes
    m.data_bus.write_port_u16(0x04A2, 0x00FF); // patreg/src
    m.data_bus.write_port_u16(0x04A4, 0x08F0); // ROP=0xF0 (copy src), VRAM->shifter
    m.data_bus.write_port_u16(0x04A8, 0xFFFF); // mask all bits
    m.data_bus.write_port_u16(0x04AC, 0x0030); // asc, dstbit=3, srcbit=0 (shift right 3px)
    m.data_bus.write_port_u16(0x04AE, 7); // 8 bits

    // While 0x7C bit7 (CG) = 0, VRAM access must remain direct (not EGC)
    m.data_bus.write8(0xA8000 + 80 * 10, 0x5A);
    assert_eq!(m.data_bus.read8(0xA8000 + 80 * 10), 0x5A);
    assert_eq!(m.data_bus.read8(0xE0000 + 80 * 10), 0x00);

    // Activate EGC by setting GRCG CG=1 (0x7C <- 0x80)
    m.data_bus.write_port_u8(0x7C, 0x80);

    // VRAM-to-VRAM 16-bit shifted blit from row 0 (x=0..8) to row 5 (x=3..11)
    let _ = m.data_bus.read16(0xA8000);
    m.data_bus.write16(0xA8000 + 80 * 5, 0);

    // Next: EGC CPU-to-VRAM ROP transparent sprite blit at row 6 (x=0..16) in color 12 (green)
    // Pre-fill row 6 with color 9 via EGC FG fill
    m.data_bus.write_port_u16(0x04A2, 0x40FF); // FG color source
    m.data_bus.write_port_u16(0x04A4, 0x1000); // direct FG fill
    m.data_bus.write_port_u16(0x04A6, 9); // color 9 (blue)
    m.data_bus.write16(0xA8000 + 80 * 6, 0);

    // Overlay CPU mask 0x0FF0 (byte0=0xF0 -> x=0..4, byte1=0x0F -> x=12..16) in color 12 (green)
    m.data_bus.write_port_u16(0x04A4, 0x0CAC); // ROP 0xAC ((src & pat) | (!src & dst)), CPU->shifter
    m.data_bus.write_port_u16(0x04A6, 12); // color 12 (green)
    m.data_bus.write_port_u16(0x04AC, 0x0000);
    m.data_bus.write_port_u16(0x04AE, 15);
    m.data_bus.write16(0xA8000 + 80 * 6, 0x0FF0);

    // Turn off GRCG/EGC CG bit and render framebuffer
    m.data_bus.write_port_u8(0x7C, 0x00);
    m.data_bus.render_screen();
    let (fb, _stride, w, h) = m.data_bus.texture_data();
    assert_eq!((w, h), (640, 400));

    // Row 5: shifted 8px blue bar at x=3..11
    let row5 = 5 * 640;
    assert_eq!(fb[row5 + 2], 0xFF00_0000);
    for x in 3..11 {
        assert_eq!(fb[row5 + x], 0xFF00_00FF, "row5 pixel ({x}, 5) mismatch");
    }
    assert_eq!(fb[row5 + 11], 0xFF00_0000);

    // Row 6: x=0..4 green, x=4..12 blue, x=12..16 green
    let row6 = 6 * 640;
    for x in 0..4 {
        assert_eq!(fb[row6 + x], 0xFF00_FF00, "row6 green left ({x})");
    }
    for x in 4..12 {
        assert_eq!(fb[row6 + x], 0xFF00_00FF, "row6 blue middle ({x})");
    }
    for x in 12..16 {
        assert_eq!(fb[row6 + x], 0xFF00_FF00, "row6 green right ({x})");
    }
}

#[test]
fn pc98_p8_egc_slave_gdc_draw_and_odd_word_access() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Enable analog 16-color + EGC mode + CG=1
    m.data_bus.write_port_u8(0x6A, 0x01);
    m.data_bus.write_port_u8(0x6A, 0x07);
    m.data_bus.write_port_u8(0x6A, 0x05);
    m.data_bus.write_port_u8(0x6A, 0x06);
    m.data_bus.write_port_u8(0x7C, 0x80);

    // Configure EGC for Slave GDC drawing in color 11 (B=1, R=1, G=0, E=1) via ROP 0xAC (CPU/GDC bitmask)
    m.data_bus.write_port_u16(0x04A0, 0xFFF0);
    m.data_bus.write_port_u16(0x04A2, 0x40FF); // FG color
    m.data_bus.write_port_u16(0x04A4, 0x0CAC); // ROP 0xAC, CPU/GDC -> shifter
    m.data_bus.write_port_u16(0x04A6, 11); // color 11 (B, R, E)
    m.data_bus.write_port_u16(0x04AC, 0x0000);
    m.data_bus.write_port_u16(0x04AE, 15);

    // Slave GDC: plot single pixel at (x=0, y=0) via VECTE (dc=0)
    let csrw: u32 = 1 << 14; // word_addr=0, B plane
    m.data_bus.write_port_u8(0xA2, 0x49);
    m.data_bus.write_port_u8(0xA0, (csrw & 0xFF) as u8);
    m.data_bus.write_port_u8(0xA0, ((csrw >> 8) & 0xFF) as u8);
    m.data_bus.write_port_u8(0xA0, ((csrw >> 16) & 0xFF) as u8);
    m.data_bus.write_port_u8(0xA2, 0x78);
    m.data_bus.write_port_u8(0xA0, 0xFF);
    m.data_bus.write_port_u8(0xA0, 0xFF);
    m.data_bus.write_port_u8(0xA2, 0x20);
    m.data_bus.write_port_u8(0xA2, 0x4C);
    m.data_bus.write_port_u8(0xA0, 0x08 | 2); // line, dc=0 -> 1 pixel
    for _ in 0..10 {
        m.data_bus.write_port_u8(0xA0, 0);
    }
    m.data_bus.write_port_u8(0xA2, 0x6C); // VECTE

    // Also test odd-address 16-bit write via EGC FG fill (color 5 = B+G at 0xA8021..0xA8023)
    m.data_bus.write_port_u16(0x04A4, 0x1000);
    m.data_bus.write_port_u16(0x04A6, 5);
    m.data_bus.write16(0xA8021, 0x0000);

    // Disable CG and verify planes directly
    m.data_bus.write_port_u8(0x7C, 0x00);
    assert_eq!(m.data_bus.read8(0xA8000), 0x80); // B
    assert_eq!(m.data_bus.read8(0xB0000), 0x80); // R
    assert_eq!(m.data_bus.read8(0xB8000), 0x00); // G
    assert_eq!(m.data_bus.read8(0xE0000), 0x80); // E

    assert_eq!(m.data_bus.read16(0xA8021), 0xFFFF); // B
    assert_eq!(m.data_bus.read16(0xB0021), 0x0000); // R
    assert_eq!(m.data_bus.read16(0xB8021), 0xFFFF); // G
    assert_eq!(m.data_bus.read16(0xE0021), 0x0000); // E
}
