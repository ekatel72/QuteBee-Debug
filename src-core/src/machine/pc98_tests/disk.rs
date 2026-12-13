// SPDX-License-Identifier: GPL-2.0-or-later

use super::{
    make_pc98_machine, push_pc98_key_tap, read_pc98_tvram_ascii,
    verify_pc98_bios_reads_ipl_from_image,
};
use crate::{
    machine::{cpu::REG_CS, Machine, MachineConfig, Pc98Config, Pc98FddImage},
    types::{PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_ITF_ROM_SIZE},
};
use std::collections::VecDeque;
use std::path::Path;

#[test]
fn pc98_p5_bios_boots_msdos33_from_fdi() {
    verify_pc98_bios_reads_ipl_from_image("bin98/msdos33/dos33-1.fdi");
}

#[test]
fn pc98_p5_bios_boots_msdos33_from_d88() {
    verify_pc98_bios_reads_ipl_from_image("bin98/msdos33/dos33-1.D88");
}

#[test]
fn pc98_p6_msdos33_boots_to_prompt_and_executes_command() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let rom_dir = root.join("roms98/mixed");
    let bios_path = rom_dir.join("bios_ux.rom");
    let itf_path = rom_dir.join("itf_ux.rom");
    let font_path = rom_dir.join("font_ux.rom");
    let fdd_path = root.join("bin98/msdos33/dos33-1.fdi");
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
                data: std::fs::read(&fdd_path).expect("read dos33-1.fdi"),
                write_protected: false,
                path: None,
            }),
            ..Pc98Config::default()
        },
    };

    let mut m = Machine::new();
    m.init(config);

    let mut events = VecDeque::new();
    // 1. Boot through ITF -> BIOS -> MS-DOS 3.3 -> INSTDOS
    for _ in 0..360 {
        m.execute_frame(&mut events);
    }

    // 2. Press ESC (0x00) -> Enter (0x1C) to abort INSTDOS, which starts MENU v2.41
    push_pc98_key_tap(&mut events, 0x00);
    for _ in 0..30 {
        m.execute_frame(&mut events);
    }
    push_pc98_key_tap(&mut events, 0x1C);
    for _ in 0..60 {
        m.execute_frame(&mut events);
    }

    // 3. Exit MENU v2.41 via CTRL+C (CTRL=0x74, C=0x2B) to reach raw COMMAND.COM A> prompt
    use crate::sync_state::{EmuInputEvent, EmuInputKind};
    let push_key = |q: &mut VecDeque<EmuInputEvent>, code: u8, pressed: bool| {
        q.push_back(EmuInputEvent {
            kind: EmuInputKind::Key,
            timestamp_ms: 0,
            fire_cycle: 0,
            scan_code: if pressed { code } else { code | 0x80 },
            pressed,
            x_rel: 0,
            y_rel: 0,
        });
    };
    push_key(&mut events, 0x74, true); // CTRL down
    for _ in 0..3 {
        m.execute_frame(&mut events);
    }
    push_pc98_key_tap(&mut events, 0x2B); // C tap
    for _ in 0..5 {
        m.execute_frame(&mut events);
    }
    push_key(&mut events, 0x74, false); // CTRL up
    for _ in 0..60 {
        m.execute_frame(&mut events);
    }
    let prompt_screen = read_pc98_tvram_ascii(&mut m);
    assert!(
        prompt_screen.contains("A>"),
        "Expected A> prompt after exiting MENU via CTRL+C, got:\n{prompt_screen}"
    );

    // 4. Type "VER" + Enter (V=0x2C, E=0x12, R=0x13, Enter=0x1C)
    for &code in &[0x2Cu8, 0x12, 0x13, 0x1C] {
        push_pc98_key_tap(&mut events, code);
        for _ in 0..5 {
            m.execute_frame(&mut events);
        }
    }
    for _ in 0..60 {
        m.execute_frame(&mut events);
    }
    let ver_screen = read_pc98_tvram_ascii(&mut m);
    assert!(
        ver_screen.contains("MS-DOS") && ver_screen.contains("3.30"),
        "Expected MS-DOS 3.30 version output after typing VER, got:\n{ver_screen}"
    );

    // 5. Type "DIR" + Enter (D=0x1F, I=0x17, R=0x13, Enter=0x1C)
    for &code in &[0x1Fu8, 0x17, 0x13, 0x1C] {
        push_pc98_key_tap(&mut events, code);
        for _ in 0..5 {
            m.execute_frame(&mut events);
        }
    }
    for _ in 0..180 {
        m.execute_frame(&mut events);
    }
    let dir_screen = read_pc98_tvram_ascii(&mut m);
    assert!(
        dir_screen.contains("AUTOEXEC") && dir_screen.contains("README"),
        "Expected directory listing after typing DIR, got:\n{dir_screen}"
    );
}

#[test]
fn pc98_p12_dmac_fdc_write_sector_and_flush_on_eject() {
    use crate::types::generate_temp_path_in;

    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Prepare a synthetic formatted 2HD FDI image on disk
    let tmp_path = generate_temp_path_in(&std::env::temp_dir(), "pc98_p12_dma_write");
    let mut fdi = vec![0u8; 4096 + 77 * 2 * 8 * 1024];
    fdi[4..8].copy_from_slice(&0x90u32.to_le_bytes());
    fdi[8..12].copy_from_slice(&4096u32.to_le_bytes());
    fdi[12..16].copy_from_slice(&(77 * 2 * 8 * 1024u32).to_le_bytes());
    fdi[16..20].copy_from_slice(&1024u32.to_le_bytes());
    fdi[20..24].copy_from_slice(&8u32.to_le_bytes());
    fdi[24..28].copy_from_slice(&2u32.to_le_bytes());
    fdi[28..32].copy_from_slice(&77u32.to_le_bytes());
    std::fs::write(&tmp_path, &fdi).unwrap();

    m.insert_disk(0, fdi, Some(tmp_path.clone())).unwrap();

    // Fill source buffer in conventional RAM at 0x02000 (1024 bytes)
    for i in 0..1024u32 {
        m.data_bus.write8(0x02000 + i, ((i * 7 + 3) & 0xFF) as u8);
    }

    // Configure DMAC ch2 (1MB FDD): page=0, addr=0x2000, count=1023, mode=0x4A (read from memory)
    m.data_bus.write_port_u8(0x19, 0x00); // clear flip-flop
    m.data_bus.write_port_u8(0x23, 0x00); // ch2 page = 0
    m.data_bus.write_port_u8(0x09, 0x00); // addr lo
    m.data_bus.write_port_u8(0x09, 0x20); // addr hi -> 0x2000
    m.data_bus.write_port_u8(0x0B, 0xFF); // count lo
    m.data_bus.write_port_u8(0x0B, 0x03); // count hi -> 1024 bytes
    m.data_bus.write_port_u8(0x17, 0x4A); // single, inc, non-auto, mem->dev (0x08), ch2
    m.data_bus.write_port_u8(0x15, 0x02); // unmask ch2

    // Issue FDC Write Data (MFM, 0x45) to C=0, H=0, R=3, N=3
    m.data_bus.write_port_u8(0x94, 0x18);
    for b in [0x45u8, 0x00, 0x00, 0x00, 0x03, 0x03, 0x08, 0x35, 0xFF] {
        m.data_bus.write_port_u8(0x92, b);
    }
    assert!(m.has_dirty_disk());

    // Ejecting drive 0 must flush modified sector to tmp_path automatically
    m.eject_disk(0).unwrap();
    assert!(!m.fdd_statuses()[0].inserted);

    let saved = std::fs::read(&tmp_path).unwrap();
    let _ = std::fs::remove_file(&tmp_path);
    // Sector R=3 starts at header (4096) + 2 * 1024
    let off = 4096 + 2 * 1024;
    for i in 0..1024usize {
        assert_eq!(saved[off + i], ((i * 7 + 3) & 0xFF) as u8);
    }
}

#[test]
fn pc98_p13_fdd_config_write_protect() {
    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    // Minimal 1.25MB 2HD raw image (77*2*8*1024 = 1_261_568 bytes)
    let raw_2hd = vec![0u8; 77 * 2 * 8 * 1024];
    let config = MachineConfig {
        pc98: Pc98Config {
            bios_data: Some(bios),
            itf_data: Some(itf),
            fd0_write_protect: true,
            fd1_write_protect: false,
            fd0_data: Some(Pc98FddImage {
                data: raw_2hd.clone(),
                path: None,
                write_protected: false,
            }),
            fd1_data: Some(Pc98FddImage {
                data: raw_2hd,
                path: None,
                write_protected: false,
            }),
            ..Pc98Config::default()
        },
        ..MachineConfig::default()
    };
    let mut m = Machine::new();
    m.init(config);

    let statuses = m.fdd_statuses();
    assert!(statuses[0].inserted && statuses[0].write_protected);
    assert!(statuses[1].inserted && !statuses[1].write_protected);
}

#[test]
fn pc98_sasi_dma_ch0_read_write_and_irq9() {
    use crate::machine::modules::disk::hdd::{HddImage, SASI_SPECS};
    use crate::types::PC98_SASI_INT_DELAY_CYCLES;

    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Mount synthetic 5MB SASI HDD with known pattern at LBA 2
    let mut raw = vec![0u8; SASI_SPECS[0].body_bytes() as usize];
    for i in 0..256 {
        raw[2 * 256 + i] = (i as u8).wrapping_mul(3).wrapping_add(7);
    }
    let hdd = HddImage::from_bytes_sasi(raw, None).unwrap();
    m.data_bus.pc98_sasi_mount_image(0, hdd).unwrap();

    // Default SASI BIOS ROM is now mapped at 0xD0000 with 0x55 0xAA at +0x09
    assert_eq!(m.data_bus.read8(0xD0009), 0x55);
    assert_eq!(m.data_bus.read8(0xD000A), 0xAA);

    // Program DMAC ch0 to write 256 bytes from SASI -> RAM 0x20000
    m.data_bus.write_port_u8(0x19, 0x00); // clear flip-flop
    m.data_bus.write_port_u8(0x27, 0x02); // ch0 page = 0x20000
    m.data_bus.write_port_u8(0x01, 0x00); // ch0 addr lo
    m.data_bus.write_port_u8(0x01, 0x00); // ch0 addr hi
    m.data_bus.write_port_u8(0x03, 0xFF); // ch0 count lo (255 -> 256 bytes)
    m.data_bus.write_port_u8(0x03, 0x00); // ch0 count hi
    m.data_bus.write_port_u8(0x17, 0x44); // ch0 mode: single, inc, write-to-memory
    m.data_bus.write_port_u8(0x15, 0x00); // unmask ch0

    // Issue SASI Read Data (0x08) for LBA 2, 1 block with DMAE + INTE + NRDSW
    m.data_bus.write_port_u8(0x82, 0x43); // NRDSW | DMAE | INTE
    m.data_bus.write_port_u8(0x80, 0x01); // select
    for b in [0x08u8, 0x00, 0x00, 0x02, 0x01, 0x00] {
        m.data_bus.write_port_u8(0x80, b);
    }

    // Verify RAM received all 256 bytes via DMA ch0
    for i in 0..256u32 {
        assert_eq!(
            m.data_bus.read8(0x20000 + i),
            (i as u8).wrapping_mul(3).wrapping_add(7)
        );
    }

    // Advance timing past 4000 cycles to fire SASI completion timer (IRQ 9)
    let start_cyc = m.cpu.cycles();
    m.data_bus
        .update_timing(start_cyc + PC98_SASI_INT_DELAY_CYCLES + 10);
    let callees = m.data_bus.take_callees();
    assert!(callees
        .iter()
        .any(|c| matches!(c, crate::types::TimerCalleeId::Pc98SasiInt)));
    m.data_bus.pc98_sasi_int_tick();
    assert_eq!(m.data_bus.read_port_u8(0x80), 0x00); // STAT = OK
    assert_eq!(m.data_bus.read_port_u8(0x80), 0x00); // MSG -> Free
}

#[test]
fn pc98_sasi_bios_int1b_init_sense_read_write() {
    use crate::machine::modules::disk::hdd::{HddImage, SASI_SPECS};

    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let mut m = make_pc98_machine(bios, itf);

    // Mount only SASI #1 (unit 1) to also verify unit-0-absent INIT works properly
    let mut raw = vec![0u8; SASI_SPECS[0].body_bytes() as usize];
    raw[0] = 0xDE;
    raw[1] = 0xAD;
    m.data_bus
        .pc98_sasi_mount_image(1, HddImage::from_bytes_sasi(raw, None).unwrap())
        .unwrap();

    // Helper to invoke exec_pc98_sasi_bios with synthetic SS:BP B1BREG frame at 0x1000:0x0000
    let call_sasi =
        |m: &mut Machine, ax: u16, bx: u16, cx: u16, dx: u16, es: u16, cbp: u16| -> (u8, bool) {
            let base = 0x10000u32;
            m.data_bus.write16(base, ax);
            m.data_bus.write16(base + 0x02, bx);
            m.data_bus.write16(base + 0x04, cx);
            m.data_bus.write16(base + 0x06, dx);
            m.data_bus.write16(base + 0x08, cbp);
            m.data_bus.write16(base + 0x0A, es);
            m.data_bus.write8(base + 0x16, 0x02); // FLAGS_LO (CF=0)
            m.data_bus.exec_pc98_sasi_bios(0x1000, 0x0000);
            let out_ax = m.data_bus.read16(base);
            let out_flags = m.data_bus.read8(base + 0x16);
            ((out_ax >> 8) as u8, (out_flags & 1) != 0)
        };

    // AH=03h INIT (called with AL=00h even though only unit 1 is mounted)
    let (ah, cf) = call_sasi(&mut m, 0x0300, 0, 0, 0, 0, 0);
    assert_eq!(ah, 0x00);
    assert!(!cf);
    assert_eq!(m.data_bus.read16(0x0055C) & 0x0300, 0x0200); // bit 9 set (SASI #1)

    // AH=04h SENSE on unit 1 (5MB -> media type 0)
    let (ah, cf) = call_sasi(&mut m, 0x0401, 0, 0, 0, 0, 0);
    assert_eq!(ah, 0x00);
    assert!(!cf);

    // AH=06h READ LBA 0 (256B) from unit 1 into 0x2000:0x0000
    let (ah, cf) = call_sasi(&mut m, 0x0601, 256, 0, 0, 0x2000, 0);
    assert_eq!(ah, 0x00);
    assert!(!cf);
    assert_eq!(m.data_bus.read8(0x20000), 0xDE);
    assert_eq!(m.data_bus.read8(0x20001), 0xAD);

    // AH=05h WRITE CHS (AL=0x81, cyl=0, head=0, sec=1 -> LBA 1) from 0x2000:0x0000
    m.data_bus.write8(0x20000, 0xBE);
    m.data_bus.write8(0x20001, 0xEF);
    let (ah, cf) = call_sasi(&mut m, 0x0581, 256, 0, 0x0001, 0x2000, 0);
    assert_eq!(ah, 0x00);
    assert!(!cf);

    // Read back LBA 1 via linear mode (AL=0x01) into 0x2100:0x0000
    let (ah, cf) = call_sasi(&mut m, 0x0601, 256, 1, 0, 0x2100, 0);
    assert_eq!(ah, 0x00);
    assert!(!cf);
    assert_eq!(m.data_bus.read8(0x21000), 0xBE);
    assert_eq!(m.data_bus.read8(0x21001), 0xEF);
}

#[test]
fn pc98_real_bios_detects_sasi_40mb_hdi_if_present() {
    let bios_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed/bios_ux.rom");
    let itf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roms98/mixed/itf_ux.rom");
    let hdi_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin98/games/new33d_HDDs/new40.hdi");
    if !bios_path.exists() || !itf_path.exists() || !hdi_path.exists() {
        return;
    }

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(std::fs::read(&bios_path).unwrap()),
            itf_data: Some(std::fs::read(&itf_path).unwrap()),
            hd0_path: Some(hdi_path),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);

    let mut events = VecDeque::new();
    let mut sasi_detected = false;
    let mut sasi_booted = false;
    for _frame in 0..900 {
        m.execute_frame(&mut events);
        if !m.data_bus.is_itf_bank() {
            if (m.data_bus.read8(0x0055D) & 0x01) != 0 {
                sasi_detected = true;
            }
            if m.data_bus.read8(0x00584) == 0x80 {
                sasi_booted = true;
                break;
            }
        }
    }
    assert!(
        sasi_detected,
        "Expected bios_ux.rom to initialize SASI BIOS at 0xD0000 and set 0x055D bit0 \
         (CS:IP={:04X}:{:04X}, itf={}, [0x04D0]={:#04X}, [0x04B0]={:#04X}, [0x055C]={:#06X})",
        m.cpu.seg_regs(REG_CS),
        m.cpu.ip(),
        m.data_bus.is_itf_bank(),
        m.data_bus.read8(0x004D0),
        m.data_bus.read8(0x004B0),
        m.data_bus.read16(0x0055C),
    );
    assert!(
        sasi_booted,
        "Expected bios_ux.rom to boot IPL from SASI #0 (new40.hdi) and set DISK_BOOT [0x0584]=0x80 \
         (got {:#04X}, CS:IP={:04X}:{:04X})",
        m.data_bus.read8(0x00584),
        m.cpu.seg_regs(REG_CS),
        m.cpu.ip(),
    );
}

#[test]
fn pc98_real_fdd_boots_msdos33_with_blank_sasi_40mb_hdd() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let rom_dir = root.join("roms98/mixed");
    let bios_path = rom_dir.join("bios_ux.rom");
    let itf_path = rom_dir.join("itf_ux.rom");
    let font_path = rom_dir.join("font_ux.rom");
    let fdd_path = root.join("bin98/msdos33/dos33-1.fdi");
    if !bios_path.exists() || !itf_path.exists() || !font_path.exists() || !fdd_path.exists() {
        return;
    }

    let config = MachineConfig {
        clock_mhz: 16.0,
        pc98: Pc98Config {
            bios_data: Some(std::fs::read(&bios_path).unwrap()),
            itf_data: Some(std::fs::read(&itf_path).unwrap()),
            font_data: Some(std::fs::read(&font_path).unwrap()),
            fd0_data: Some(Pc98FddImage {
                data: std::fs::read(&fdd_path).unwrap(),
                write_protected: false,
                path: None,
            }),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);
    let blank_hdd = crate::machine::modules::disk::hdd::HddImage::from_bytes_sasi(
        vec![0xE5u8; crate::machine::modules::disk::hdd::SASI_SPECS[6].body_bytes() as usize],
        None,
    )
    .unwrap();
    m.data_bus.pc98_sasi_mount_image(0, blank_hdd).unwrap();

    let mut events = VecDeque::new();
    let mut saw_instdos = false;
    for frame in 0..720 {
        m.execute_frame(&mut events);
        if frame % 30 == 29 {
            let tv = read_pc98_tvram_ascii(&mut m);
            if tv.contains("NEC Corporation") {
                saw_instdos = true;
                break;
            }
        }
    }
    assert_eq!(
        m.data_bus.read8(0x00584),
        0x90,
        "Expected boot from FDD1 (0x90), not blank SASI HDD"
    );
    assert!(
        saw_instdos,
        "Expected MS-DOS 3.3 (INSTDOS) to boot from FDD1 with a blank 40MB SASI HDD attached \
         (CS:IP={:04X}:{:04X}, PIC_S_IMR={:#04X})\n{}",
        m.cpu.seg_regs(REG_CS),
        m.cpu.ip(),
        m.data_bus.read_port_u8(0x0A),
        read_pc98_tvram_ascii(&mut m),
    );
}

#[test]
fn pc98_p16_ide_int1b_extended_sense_512b_rw_and_16bit_port_pio() {
    use crate::machine::modules::disk::hdd::{DiskActivityKind, HddImage, HddInterface};

    let mut m = make_pc98_machine(
        vec![0x90; PC98_BIOS_ROM_SIZE],
        vec![0x90; PC98_ITF_ROM_SIZE],
    );

    // Synthetic 512B/sec NHD (16C x 4H x 8S x 512B = 256KB) -> HddInterface::Ide
    let body = 16 * 4 * 8 * 512;
    let mut nhd = vec![0u8; 512 + body];
    nhd[0..15].copy_from_slice(b"T98HDDIMAGE.R0\0");
    nhd[0x110..0x114].copy_from_slice(&512u32.to_le_bytes());
    nhd[0x114..0x118].copy_from_slice(&16u32.to_le_bytes());
    nhd[0x118..0x11A].copy_from_slice(&4u16.to_le_bytes());
    nhd[0x11A..0x11C].copy_from_slice(&8u16.to_le_bytes());
    nhd[0x11C..0x11E].copy_from_slice(&512u16.to_le_bytes());
    nhd[512] = 0x55;
    nhd[512 + 511] = 0xAA;

    let img = HddImage::from_bytes(nhd, None).unwrap();
    assert_eq!(img.geometry().interface, HddInterface::Ide);
    m.data_bus.pc98_sasi_mount_image(0, img).unwrap();

    // Helper invoking exec_pc98_sasi_bios with synthetic SS:BP frame at 0x1000:0x0000
    let call_int1b = |m: &mut Machine, ax: u16, bx: u16, cx: u16, dx: u16, es: u16, bp: u16| {
        let base = 0x10000u32;
        m.data_bus.write16(base, ax);
        m.data_bus.write16(base + 0x02, bx);
        m.data_bus.write16(base + 0x04, cx);
        m.data_bus.write16(base + 0x06, dx);
        m.data_bus.write16(base + 0x08, bp);
        m.data_bus.write16(base + 0x0A, es);
        m.data_bus.write8(base + 0x16, 0x00);
        m.data_bus.exec_pc98_sasi_bios(0x1000, 0x0000);
        (
            (m.data_bus.read16(base) >> 8) as u8,
            m.data_bus.read16(base + 0x02),
            m.data_bus.read16(base + 0x04),
            m.data_bus.read16(base + 0x06),
            (m.data_bus.read8(base + 0x16) & 0x01) != 0,
        )
    };

    // 1. AH=8Eh / AH=0Eh (Mode Set) returns 0x00, CF=0
    let (ah, _, _, _, cf) = call_int1b(&mut m, 0x8E80, 0, 0, 0, 0, 0);
    assert_eq!((ah, cf), (0x00, false));
    let (ah, _, _, _, cf) = call_int1b(&mut m, 0x0E80, 0, 0, 0, 0, 0);
    assert_eq!((ah, cf), (0x00, false));

    // 2. AH=84h (Extended Sense) populates BX=512, CX=16, DH=4, DL=8 and returns AH=0x0F, CF=0
    let (ah, bx, cx, dx, cf) = call_int1b(&mut m, 0x8480, 0x0100, 0, 0, 0, 0);
    assert_eq!((ah, cf), (0x0F, false));
    assert_eq!(bx, 512);
    assert_eq!(cx, 16);
    assert_eq!(dx, (4u16 << 8) | 8u16);

    // 3. AH=06h reads 512B sector 0 and lights HDD1 Read activity
    let (ah, _, _, _, cf) = call_int1b(&mut m, 0x0600, 512, 0, 0, 0x2000, 0);
    assert_eq!((ah, cf), (0x00, false));
    assert_eq!(m.data_bus.read8(0x20000), 0x55);
    assert_eq!(m.data_bus.read8(0x201FF), 0xAA);
    assert_eq!(
        m.take_hdd_activity(),
        [DiskActivityKind::Read, DiskActivityKind::Idle]
    );

    // 4. AH=05h writes 512B to CHS (C=1, H=2, S=3 => LBA = (1*4+2)*8+3 = 51)
    m.data_bus.write8(0x20000, 0xDE);
    m.data_bus.write8(0x201FF, 0xAD);
    let (ah, _, _, _, cf) = call_int1b(&mut m, 0x0580, 512, 1, (2 << 8) | 3, 0x2000, 0);
    assert_eq!((ah, cf), (0x00, false));
    assert_eq!(
        m.take_hdd_activity(),
        [DiskActivityKind::Write, DiskActivityKind::Idle]
    );

    // 5. Read back LBA 51 via PC-98 IDE 16-bit PIO port 0x0640!
    m.data_bus.write_port_u8(0x0644, 1);
    m.data_bus.write_port_u8(0x0646, 51);
    m.data_bus.write_port_u8(0x0648, 0);
    m.data_bus.write_port_u8(0x064A, 0);
    m.data_bus.write_port_u8(0x064C, 0xE0); // Master + LBA
    m.data_bus.write_port_u8(0x064E, 0x20); // READ SECTORS
    let first_word = m.data_bus.read_port_u16(0x0640);
    assert_eq!((first_word & 0xFF) as u8, 0xDE);
    let mut last_word = 0u16;
    for _ in 1..256 {
        last_word = m.data_bus.read_port_u16(0x0640);
    }
    assert_eq!((last_word >> 8) as u8, 0xAD);
    assert_eq!(
        m.take_hdd_activity(),
        [DiskActivityKind::Read, DiskActivityKind::Idle]
    );
}

#[test]
fn pc98_p16_real_bios_boots_ide_80mb_nhd_and_128mb_thd_if_present() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let bios_path = root.join("roms98/mixed/bios_ux.rom");
    let itf_path = root.join("roms98/mixed/itf_ux.rom");
    if !bios_path.exists() || !itf_path.exists() {
        return;
    }

    for rel in [
        "bin98/new33d_HDDs/new80.nhd",
        "bin98/new33d_HDDs/new128.thd",
    ] {
        let hdd_path = root.join(rel);
        if !hdd_path.exists() {
            continue;
        }
        let config = MachineConfig {
            clock_mhz: PC98_DEFAULT_SPEED,
            pc98: Pc98Config {
                bios_data: Some(std::fs::read(&bios_path).unwrap()),
                itf_data: Some(std::fs::read(&itf_path).unwrap()),
                hd0_path: Some(hdd_path),
                ..Pc98Config::default()
            },
        };
        let mut m = Machine::new();
        m.init(config);

        let mut events = VecDeque::new();
        let mut booted = false;
        let mut saw_hdd_activity = false;
        for _frame in 0..900 {
            m.execute_frame(&mut events);
            let act = m.take_hdd_activity();
            if act[0] != crate::machine::modules::disk::hdd::DiskActivityKind::Idle {
                saw_hdd_activity = true;
            }
            if !m.data_bus.is_itf_bank() && m.data_bus.read8(0x00584) == 0x80 {
                booted = true;
                break;
            }
        }
        assert!(
            booted,
            "Expected bios_ux.rom to boot IPL from {rel} (DISK_BOOT={:#04X})",
            m.data_bus.read8(0x00584)
        );
        assert!(
            saw_hdd_activity,
            "Expected HDD1 activity LED during {rel} boot"
        );
    }
}

#[test]
fn pc98_p16_msdos_dir_detects_floppy_hotswap() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let rom_dir = root.join("roms98/mixed");
    let bios_path = rom_dir.join("bios_ux.rom");
    let itf_path = rom_dir.join("itf_ux.rom");
    let font_path = rom_dir.join("font_ux.rom");
    let fd0_path = root.join("bin98/msdos33/dos33-1.fdi");
    let fd1_a_path = root.join("bin98/msdos33/dos33-2.fdi");
    let fd1_b_path = root.join("bin98/msdos33/dos33-3.fdi");
    if !bios_path.exists()
        || !itf_path.exists()
        || !font_path.exists()
        || !fd0_path.exists()
        || !fd1_a_path.exists()
        || !fd1_b_path.exists()
    {
        return;
    }

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(std::fs::read(&bios_path).unwrap()),
            itf_data: Some(std::fs::read(&itf_path).unwrap()),
            font_data: Some(std::fs::read(&font_path).unwrap()),
            fd0_data: Some(Pc98FddImage {
                data: std::fs::read(&fd0_path).unwrap(),
                write_protected: false,
                path: Some(fd0_path),
            }),
            fd1_data: Some(Pc98FddImage {
                data: std::fs::read(&fd1_a_path).unwrap(),
                write_protected: false,
                path: Some(fd1_a_path),
            }),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);
    let mut events = VecDeque::new();

    // Boot MS-DOS 3.3 -> abort INSTDOS -> CTRL+C out of MENU to A>
    for _ in 0..360 {
        m.execute_frame(&mut events);
    }
    push_pc98_key_tap(&mut events, 0x00); // ESC
    for _ in 0..30 {
        m.execute_frame(&mut events);
    }
    push_pc98_key_tap(&mut events, 0x1C); // Enter
    for _ in 0..60 {
        m.execute_frame(&mut events);
    }
    use crate::sync_state::{EmuInputEvent, EmuInputKind};
    let push_key = |q: &mut VecDeque<EmuInputEvent>, code: u8, pressed: bool| {
        q.push_back(EmuInputEvent {
            kind: EmuInputKind::Key,
            timestamp_ms: 0,
            fire_cycle: 0,
            scan_code: if pressed { code } else { code | 0x80 },
            pressed,
            x_rel: 0,
            y_rel: 0,
        });
    };
    push_key(&mut events, 0x74, true); // CTRL down
    for _ in 0..3 {
        m.execute_frame(&mut events);
    }
    push_pc98_key_tap(&mut events, 0x2B); // C
    for _ in 0..5 {
        m.execute_frame(&mut events);
    }
    push_key(&mut events, 0x74, false); // CTRL up
    for _ in 0..60 {
        m.execute_frame(&mut events);
    }

    // Type "DIR B:" + Enter (D=0x1F, I=0x17, R=0x13, Space=0x34, B=0x2D, Colon=0x27, Enter=0x1C)
    let type_dir_b = |m: &mut Machine, events: &mut VecDeque<EmuInputEvent>| {
        for &code in &[0x1Fu8, 0x17, 0x13, 0x34, 0x2D, 0x27, 0x1C] {
            push_pc98_key_tap(events, code);
            for _ in 0..5 {
                m.execute_frame(events);
            }
        }
        for _ in 0..120 {
            m.execute_frame(events);
        }
    };

    type_dir_b(&mut m, &mut events);
    let before = read_pc98_tvram_ascii(&mut m);
    assert!(
        before.contains("APPEND") || before.contains("NECAI"),
        "Expected dos33-2 files in DIR B: before swap, got:\n{before}"
    );

    // Hot-swap FDD2 (drive 1) to dos33-3.fdi!
    let fd1_b_bytes = std::fs::read(&fd1_b_path).unwrap();
    m.insert_disk_with_protect(1, fd1_b_bytes, Some(fd1_b_path), false)
        .unwrap();
    for _ in 0..10 {
        m.execute_frame(&mut events);
    }

    type_dir_b(&mut m, &mut events);
    let after = read_pc98_tvram_ascii(&mut m);
    assert!(
        after.contains("COPY2") || after.contains("EMSMNT") || after.contains("FONT"),
        "Expected dos33-3 files in DIR B: after hot-swap, got:\n{after}"
    );
}
