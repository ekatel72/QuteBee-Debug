// SPDX-License-Identifier: GPL-2.0-or-later
//
// P25 release integration regression suite covering core end-user and fork scenarios:
//   1. MS-DOS 5.0 boot on 80286 + extended memory (skipped cleanly if ROM/disk absent)
//   2. FDD raw preset creation, mount, write-protect toggle, and eject
//   3. SASI & IDE HDD creation, geometry verification, mount, and C-Bus snapshot
//   4. 80286 + 14.6MB extended RAM + Sound86 + MPU-PC98II GM/GS/XG coexistence
//   5. Bus mouse deterministic input injection via `EmuCore`
//   6. End-to-end diagnostic capture (instant + profiled `DiagnosticCapture`)

use super::make_p22_emu_core;
use crate::{
    emu_api::{
        create_raw_disk_image, CpuModel, DiskImageKind, DiskInitFill, EmuCore, FrameCaptureOptions,
        HddImage, HddInterface, MidiMode, RtcClockSource, RtcDateTime, CBUS_KIND_MPU98II,
        CBUS_KIND_SOUND86, CPU_MODEL_I286, SNAPSHOT_ABI_VERSION,
    },
    machine::{MachineConfig, Pc98Config, Pc98FddImage},
    types::{
        generate_temp_path_in, PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_EXT_MEM_MAX_KB,
        PC98_ITF_ROM_SIZE, PC98_MPU98II_DEFAULT_IRQ, PC98_MPU98II_DEFAULT_PORT,
    },
};
use std::collections::VecDeque;
use std::path::Path;

#[test]
fn pc98_p25_msdos50_i286_extmem_boots_if_present() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let rom_dir = root.join("roms98/mixed");
    let bios_path = rom_dir.join("bios_ux.rom");
    let itf_path = rom_dir.join("itf_ux.rom");
    let font_path = rom_dir.join("font_ux.rom");
    let fdd_path = root.join("bin98/msdos50/dos5_1.fdi");
    if !bios_path.exists() || !itf_path.exists() || !font_path.exists() || !fdd_path.exists() {
        return;
    }

    let config = MachineConfig {
        clock_mhz: 20.0,
        pc98: Pc98Config {
            cpu: CpuModel::I286,
            ext_mem_kb: 4096,
            bios_data: Some(std::fs::read(&bios_path).expect("read bios_ux.rom")),
            itf_data: Some(std::fs::read(&itf_path).expect("read itf_ux.rom")),
            font_data: Some(std::fs::read(&font_path).expect("read font_ux.rom")),
            fd0_data: Some(Pc98FddImage {
                data: std::fs::read(&fdd_path).expect("read dos5_1.fdi"),
                write_protected: true,
                path: None,
            }),
            ..Pc98Config::default()
        },
    };

    let mut core = EmuCore::new();
    core.init_machine(config).expect("init_machine");

    let mut events = VecDeque::new();
    let mut left_itf = false;
    let mut ipl_loaded = false;
    for _ in 0..480 {
        let _ = core.run_frame(&mut events);
        let snap = core.snapshot();
        if snap.sys_io.itf_bank == 0 {
            left_itf = true;
            let mut oem = [0u8; 8];
            core.peek_phys(0x1FC03, &mut oem);
            if oem.starts_with(b"NEC") || oem.starts_with(b"MSDOS") || oem.starts_with(b"IPL") {
                ipl_loaded = true;
                break;
            }
        }
    }

    assert!(left_itf, "PC-9801UX 80286 ITF did not hand off to BIOS");
    assert!(
        ipl_loaded,
        "BIOS did not load MS-DOS 5.0 IPL to 1FC0:0000 (CS:IP={:04X}:{:04X})",
        core.snapshot().cpu.cs,
        core.snapshot().cpu.ip
    );
}

#[test]
fn pc98_p25_fdd_raw_formats_and_write_protect_regression() {
    let tmp_dir = std::env::temp_dir();
    let mut core = make_p22_emu_core(&[0x90, 0xEB, 0xFD], true);

    for &kind in DiskImageKind::FLOPPY_PRESETS {
        let path = generate_temp_path_in(&tmp_dir, "p25_fdd");
        create_raw_disk_image(&path, kind, DiskInitFill::FormatE5).expect("create raw fdd");
        let data = std::fs::read(&path).expect("read raw fdd");
        assert_eq!(data.len() as u64, kind.total_bytes());

        core.insert_disk_with_protect(0, &data, Some(path.clone()), true)
            .expect("insert fdd");
        let st = core.fdd_statuses()[0].clone();
        assert!(st.inserted);
        assert!(st.write_protected);

        core.set_disk_write_protected(0, false)
            .expect("clear write protect");
        assert!(!core.fdd_statuses()[0].write_protected);

        core.eject_disk(0).expect("eject fdd");
        assert!(!core.fdd_statuses()[0].inserted);
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn pc98_p25_sasi_and_ide_hdd_creation_and_mount_regression() {
    let tmp_dir = std::env::temp_dir();
    let sasi_path = generate_temp_path_in(&tmp_dir, "p25_sasi5m");
    let ide_path = generate_temp_path_in(&tmp_dir, "p25_ide64m");

    create_raw_disk_image(&sasi_path, DiskImageKind::SasiHdd5Mb, DiskInitFill::Zero)
        .expect("create SASI 5MB");
    create_raw_disk_image(&ide_path, DiskImageKind::IdeHdd64Mb, DiskInitFill::Zero)
        .expect("create IDE 64MB");

    let sasi_img = HddImage::open(&sasi_path).expect("open SASI 5MB");
    assert_eq!(sasi_img.geometry().interface, HddInterface::Sasi);
    assert_eq!(sasi_img.geometry().sector_size, 256);

    let ide_img = HddImage::open(&ide_path).expect("open IDE 64MB");
    assert_eq!(ide_img.geometry().interface, HddInterface::Ide);
    assert_eq!(ide_img.geometry().sector_size, 512);
    drop(sasi_img);
    drop(ide_img);

    let cfg = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            hd0_path: Some(sasi_path.clone()),
            hd1_path: Some(ide_path.clone()),
            ..Pc98Config::default()
        },
    };
    let mut core = EmuCore::new();
    core.init_machine(cfg).expect("init with HDDs");

    let hdds = core.hdd_statuses();
    assert!(hdds[0].mounted);
    assert_eq!(hdds[0].geometry.unwrap().interface, HddInterface::Sasi);
    assert!(hdds[1].mounted);
    assert_eq!(hdds[1].geometry.unwrap().interface, HddInterface::Ide);

    let snap = core.snapshot();
    assert_eq!(snap.cbus.sasi.drive0_mounted, 1);

    let _ = std::fs::remove_file(&sasi_path);
    let _ = std::fs::remove_file(&ide_path);
}

#[test]
fn pc98_p25_i286_14_6mb_sound86_mpu98ii_cbus_coexistence() {
    // Program at F800:0000:
    //   BA D2 E0       MOV DX, 0E0D2h (MPU-PC98II command port)
    //   B0 3F          MOV AL, 3Fh    (Enter UART mode)
    //   EE             OUT DX, AL
    //   BA D0 E0       MOV DX, 0E0D0h (MPU-PC98II data port)
    //   Send GM System On SysEx: F0 7E 7F 09 01 F7
    //   Then HLT
    let mut code: Vec<u8> = vec![
        0xBA, 0xD2, 0xE0, // MOV DX, 0E0D2h
        0xB0, 0x3F, // MOV AL, 3Fh
        0xEE, // OUT DX, AL
        0xBA, 0xD0, 0xE0, // MOV DX, 0E0D0h
    ];
    for &b in &[0xF0u8, 0x7E, 0x7F, 0x09, 0x01, 0xF7] {
        code.extend_from_slice(&[0xB0, b, 0xEE]);
    }
    // Send Roland GS Reset SysEx to verify mode transition to GS
    for &b in &[
        0xF0u8, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7,
    ] {
        code.extend_from_slice(&[0xB0, b, 0xEE]);
    }
    code.extend_from_slice(&[0xF4, 0xEB, 0xFD]); // HLT; JMP $-1

    let bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    let mut itf = vec![0x90; PC98_ITF_ROM_SIZE];
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);
    itf[..code.len()].copy_from_slice(&code);

    let cfg = MachineConfig {
        clock_mhz: 20.0,
        pc98: Pc98Config {
            cpu: CpuModel::I286,
            ext_mem_kb: PC98_EXT_MEM_MAX_KB,
            mem_hole_15m: false,
            enable_sound86: true,
            sound86_irq: 12,
            enable_mpu98ii: true,
            mpu98ii_port: PC98_MPU98II_DEFAULT_PORT,
            mpu98ii_irq: PC98_MPU98II_DEFAULT_IRQ,
            rtc_clock: RtcClockSource::Deterministic {
                base: RtcDateTime {
                    year: 1995,
                    month: 1,
                    day: 1,
                    hour: 0,
                    minute: 0,
                    second: 0,
                },
            },
            bios_data: Some(bios),
            itf_data: Some(itf),
            ..Pc98Config::default()
        },
    };

    let mut core = EmuCore::new();
    core.init_machine(cfg).expect("init_machine");

    let out = core.step_frame_queued(FrameCaptureOptions {
        include_snapshot: true,
        ..FrameCaptureOptions::default()
    });
    assert!(!out.audio_samples.is_empty());

    let snap = out.snapshot.expect("snapshot included");
    assert_eq!(snap.cpu.cpu_model, CPU_MODEL_I286);
    assert_eq!(snap.sys_io.ext_mem_kb, PC98_EXT_MEM_MAX_KB);
    assert_eq!(snap.cbus.sound86.enabled, 1);
    assert_eq!(snap.cbus.mpu98ii.enabled, 1);
    assert_eq!(snap.cbus.mpu98ii.uart_mode, 1);
    assert_eq!(core.mpu98ii_status().midi_mode, MidiMode::Gs);

    let active_kinds: Vec<u8> = snap.cbus.slots[..snap.cbus.slot_count as usize]
        .iter()
        .map(|s| s.kind)
        .collect();
    assert!(active_kinds.contains(&CBUS_KIND_SOUND86));
    assert!(active_kinds.contains(&CBUS_KIND_MPU98II));
}

#[test]
fn pc98_p25_bus_mouse_deterministic_input_via_emu_core() {
    // Poll port 0x7FD9 (buttons in high nibble, active low) into AL, store to [0x0000:0x0600]
    // F800:0000:
    //   31 C0          XOR AX, AX
    //   8E D8          MOV DS, AX
    //   BA D9 7F       MOV DX, 7FD9h
    //   EC             IN AL, DX
    //   A2 00 06       MOV [0600h], AL
    //   EB FA          JMP $-4
    let code = [
        0x31, 0xC0, 0x8E, 0xD8, 0xBA, 0xD9, 0x7F, 0xEC, 0xA2, 0x00, 0x06, 0xEB, 0xFA,
    ];
    let mut core = make_p22_emu_core(&code, true);

    // Frame 1: no button pressed -> upper nibble = 0xF0 (bit7=L, bit5=R active low)
    let _ = core.step_frame_queued(FrameCaptureOptions::default());
    let mut b = [0u8; 1];
    core.peek_phys(0x000600, &mut b);
    assert_eq!(b[0] & 0xA0, 0xA0);

    // Frame 2: press left button + move mouse -> bit7 clears (0x80 bit == 0)
    core.push_mouse_button(true, true);
    core.push_mouse_move(12, -8);
    let _ = core.step_frame_queued(FrameCaptureOptions::default());
    core.peek_phys(0x000600, &mut b);
    assert_eq!(b[0] & 0x80, 0x00, "left bus-mouse button must clear bit 7");

    // Frame 3: release left button -> bit7 returns to 1
    core.push_mouse_button(true, false);
    let _ = core.step_frame_queued(FrameCaptureOptions::default());
    core.peek_phys(0x000600, &mut b);
    assert_eq!(b[0] & 0x80, 0x80, "released left button must restore bit 7");
}

#[test]
fn pc98_p25_diagnostic_capture_profile_and_instant_snapshot() {
    // F800:0000: IN AL, 31h; OUT 5Fh, AL; JMP -6
    let code = [0xE4, 0x31, 0xE6, 0x5F, 0xEB, 0xFA];
    let mut core = make_p22_emu_core(&code, true);

    // Seed visible text in TVRAM ("DIAG98")
    for (i, ch) in b"DIAG98".iter().enumerate() {
        let off = (i as u32) * 2;
        core.poke_phys(0xA0000 + off, &[*ch, 0x00]);
        core.poke_phys(0xA2000 + off, &[0xE1, 0x00]);
    }

    // 1. Instant diagnostic capture (no profiling window)
    let instant = core.capture_instant_diagnostic();
    assert_eq!(instant.abi_version, SNAPSHOT_ABI_VERSION);
    assert!(instant.profile.is_none());
    assert!(instant
        .text_screen_all_lines
        .iter()
        .any(|l| l.contains("DIAG98")));

    // 2. Profiled diagnostic capture over 2 frames
    core.start_debug_probe(2, false);
    assert!(core.is_debug_probe_active());

    let mut events = VecDeque::new();
    let _ = core.run_frame(&mut events);
    assert!(core.take_diagnostic_capture().is_none());

    let _ = core.run_frame(&mut events);
    assert!(!core.is_debug_probe_active());
    let cap = core
        .take_diagnostic_capture()
        .expect("diagnostic capture ready after 2 frames");
    assert_eq!(cap.abi_version, SNAPSHOT_ABI_VERSION);
    let prof = cap.profile.expect("profile summary present");
    assert_eq!(prof.window_frames, 2);
    assert!(prof.executed_instructions > 0);
    assert!(prof.top_io.iter().any(|e| e.port == 0x0031 && !e.is_write));
    assert!(prof.top_io.iter().any(|e| e.port == 0x005F && e.is_write));
}
