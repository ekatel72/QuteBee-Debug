// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_core::types::{PC98_BIOS_ROM_SIZE, PC98_ITF_ROM_SIZE};
use qutebee_debug::{
    CpuRegPatch, DebugSession, DebugSessionOptions, FrameCaptureOptions, HeadlessLoadOptions,
    ResetKind, RtcDateTime, StopReason,
};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn make_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("qutebee_d1_{tag}_{}_{}", std::process::id(), nanos));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Builds a synthetic 2HD raw FDD image (1,261,568 bytes = 77C * 2H * 8S * 1024B).
fn make_synthetic_2hd_fdd() -> Vec<u8> {
    let mut buf = vec![0xE5u8; 77 * 2 * 8 * 1024];
    buf[0..4].copy_from_slice(b"QB98");
    buf
}

/// Builds a minimal synthetic 5MB HDI image (4096B header + 5MB body).
fn make_synthetic_5mb_hdi() -> Vec<u8> {
    let body = 33 * 4 * 153 * 256;
    let mut buf = vec![0u8; 4096 + body];
    buf[8..12].copy_from_slice(&4096u32.to_le_bytes());
    buf[12..16].copy_from_slice(&(body as u32).to_le_bytes());
    buf[16..20].copy_from_slice(&256u32.to_le_bytes());
    buf[20..24].copy_from_slice(&33u32.to_le_bytes());
    buf[24..28].copy_from_slice(&4u32.to_le_bytes());
    buf[28..32].copy_from_slice(&153u32.to_le_bytes());
    buf[4096] = 0xEB;
    buf
}

#[test]
fn d1_headless_boot_60_frames_deterministic_and_nondestructive() {
    let dir = make_temp_dir("smoke");
    let bios_path = dir.join("bios.rom");
    let itf_path = dir.join("itf.rom");
    let fdd_path = dir.join("disk0.hdm");
    let hdd_path = dir.join("disk0.hdi");
    let cfg_path = dir.join("config.toml");

    // Synthetic BIOS + ITF ROM:
    // FFFF:0000 -> JMP FAR F800:0000
    // F800:0000 -> NOP; JMP -3 (infinite safe loop)
    let bios = vec![0x90u8; PC98_BIOS_ROM_SIZE];
    let mut itf = vec![0x90u8; PC98_ITF_ROM_SIZE];
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);
    itf[0..3].copy_from_slice(&[0x90, 0xEB, 0xFD]);

    let fdd_orig = make_synthetic_2hd_fdd();
    let hdd_orig = make_synthetic_5mb_hdi();

    fs::write(&bios_path, &bios).unwrap();
    fs::write(&itf_path, &itf).unwrap();
    fs::write(&fdd_path, &fdd_orig).unwrap();
    fs::write(&hdd_path, &hdd_orig).unwrap();

    let toml_text = r#"
[machine]
clock_mhz = 10.0

[machine.pc98]
bios_rom = "./bios.rom"
itf_rom = "./itf.rom"
fd0 = "./disk0.hdm"
hd0 = "./disk0.hdi"
cpu = "v30"
enable_sound86 = true

[ui]
language = "eng"
"#;
    fs::write(&cfg_path, toml_text).unwrap();

    let fdd_mtime_before = fs::metadata(&fdd_path).unwrap().modified().unwrap();
    let hdd_mtime_before = fs::metadata(&hdd_path).unwrap().modified().unwrap();

    let opts = DebugSessionOptions {
        load: HeadlessLoadOptions {
            deterministic_rtc: Some(RtcDateTime {
                year: 1995,
                month: 1,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0,
            }),
            disk_readonly: true,
            ..HeadlessLoadOptions::default()
        },
        archive_capacity: 8,
    };

    let mut session = DebugSession::from_config(&cfg_path, opts).expect("from_config");
    assert!(session.is_disk_readonly());

    // Execute 60 frames deterministically (all frames captured while FrameArchive is active)
    let capture = FrameCaptureOptions {
        include_snapshot: true,
        include_text_utf8: true,
        skip_render: false,
        ..FrameCaptureOptions::default()
    };
    let last = session
        .step_frames(60, capture)
        .expect("step_frames(60) returned last frame");
    assert_eq!(last.frame_number, 60);
    assert_eq!(last.run_result.stop_reason, StopReason::FrameComplete);
    assert!(last.snapshot.is_some());
    assert!(last.text_utf8.is_some());
    assert_eq!(session.archive().unwrap().len(), 8);

    // read_text_screen_utf8 / snapshot / poke_seg_off / CpuRegPatch
    let _text = session.read_text_screen_utf8();
    let snap = session.snapshot();
    assert_eq!(snap.frame_number, 60);

    session.poke_seg_off(0x0000, 0x0600, &[0xB8, 0xEF, 0xBE, 0x90]); // MOV AX, 0xBEEF; NOP
    session
        .apply_cpu_patch(
            &CpuRegPatch::empty()
                .with_cs_ip(0x0000, 0x0600)
                .with_ax(0x0000),
        )
        .expect("apply_cpu_patch");
    let step = session.step_instruction();
    assert_eq!(step.stop_reason, StopReason::StepComplete);
    assert_eq!(session.snapshot().cpu.ax, 0xBEEF);

    // flush_to_disk must be refused in disk_readonly mode
    assert!(session.flush_to_disk().is_err());

    // Reset must not touch host disk files either
    session.reset(ResetKind::Hard).expect("hard reset");

    // Verify original FDD and HDD files are byte-identical & mtime-unchanged
    assert_eq!(
        fs::metadata(&fdd_path).unwrap().modified().unwrap(),
        fdd_mtime_before
    );
    assert_eq!(
        fs::metadata(&hdd_path).unwrap().modified().unwrap(),
        hdd_mtime_before
    );
    assert_eq!(fs::read(&fdd_path).unwrap(), fdd_orig);
    assert_eq!(fs::read(&hdd_path).unwrap(), hdd_orig);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn d1_real_config_toml_boot_60_frames_if_present() {
    let cfg_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../config.toml");
    if !cfg_path.is_file() {
        return;
    }

    let opts = DebugSessionOptions {
        load: HeadlessLoadOptions {
            deterministic_rtc: Some(RtcDateTime {
                year: 1995,
                month: 1,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0,
            }),
            disk_readonly: true,
            skip_sf2: true,
            ..HeadlessLoadOptions::default()
        },
        archive_capacity: 0,
    };

    let mut session = DebugSession::from_config(&cfg_path, opts).expect("load local config.toml");
    let out = session
        .step_frames(
            60,
            FrameCaptureOptions {
                include_snapshot: true,
                include_text_utf8: true,
                skip_render: true,
                ..FrameCaptureOptions::default()
            },
        )
        .expect("60 frames");
    assert_eq!(out.frame_number, 60);
    assert_eq!(out.run_result.stop_reason, StopReason::FrameComplete);
    assert!(out.framebuffer.pixels.is_empty());
    assert!(out.snapshot.is_some());
}

#[test]
fn d1_from_machine_config_enforces_disk_readonly_invariant() {
    use qutebee_core::machine::{MachineConfig, Pc98Config, Pc98FddImage};

    let dir = make_temp_dir("readonly_invariant");
    let fdd_path = dir.join("disk0.hdm");
    let hdd_path = dir.join("disk0.hdi");

    let fdd_orig = make_synthetic_2hd_fdd();
    let hdd_orig = make_synthetic_5mb_hdi();
    fs::write(&fdd_path, &fdd_orig).unwrap();
    fs::write(&hdd_path, &hdd_orig).unwrap();

    let bios = vec![0x90u8; PC98_BIOS_ROM_SIZE];
    let mut itf = vec![0x90u8; PC98_ITF_ROM_SIZE];
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);
    itf[0..3].copy_from_slice(&[0x90, 0xEB, 0xFD]);

    // Caller intentionally supplies a writable-looking MachineConfig (FDD with Some(path), HDD CoW = false)
    let cfg = MachineConfig {
        pc98: Pc98Config {
            bios_data: Some(bios),
            itf_data: Some(itf),
            fd0_data: Some(Pc98FddImage {
                data: fdd_orig.clone(),
                path: Some(fdd_path.clone()),
                write_protected: false,
            }),
            hd0_path: Some(hdd_path.clone()),
            hdd_cow_overlay: false,
            ..Pc98Config::default()
        },
        ..MachineConfig::default()
    };

    let mut session = DebugSession::from_machine_config(cfg, None, true, 0)
        .expect("from_machine_config with disk_readonly=true");
    // FDD backing path must have been detached by from_machine_config
    assert_eq!(session.core().fdd_statuses()[0].path, None);
    // Reset and flush guard must never modify host files
    assert!(session.flush_to_disk().is_err());
    session.reset(ResetKind::Hard).expect("hard reset");
    assert_eq!(fs::read(&fdd_path).unwrap(), fdd_orig);
    assert_eq!(fs::read(&hdd_path).unwrap(), hdd_orig);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn d1_early_break_mid_frame_populates_requested_final_capture() {
    let dir = make_temp_dir("d01_early_break");
    let bios_path = dir.join("bios.rom");
    let itf_path = dir.join("itf.rom");
    let cfg_path = dir.join("config.toml");

    let bios = vec![0x90u8; PC98_BIOS_ROM_SIZE];
    let mut itf = vec![0x90u8; PC98_ITF_ROM_SIZE];
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);
    itf[0..3].copy_from_slice(&[0x90, 0xEB, 0xFD]);
    fs::write(&bios_path, &bios).unwrap();
    fs::write(&itf_path, &itf).unwrap();
    fs::write(
        &cfg_path,
        r#"
[machine]
clock_mhz = 10.0

[machine.pc98]
bios_rom = "./bios.rom"
itf_rom = "./itf.rom"
cpu = "v30"
enable_sound86 = false
"#,
    )
    .unwrap();

    // archive_capacity = 0 forces fast_capture (skip_render = true) on non-final frames.
    let opts = DebugSessionOptions {
        load: HeadlessLoadOptions {
            disk_readonly: true,
            ..HeadlessLoadOptions::default()
        },
        archive_capacity: 0,
    };
    let mut session = DebugSession::from_config(&cfg_path, opts).expect("from_config");
    let bp_id = session.breakpoints_mut().add(
        qutebee_debug::BreakpointKind::ExecCsIp {
            cs: 0xF800,
            ip: 0x0000,
        },
        true,
        false,
        0,
    );

    let capture = FrameCaptureOptions {
        skip_render: false,
        include_tvram: true,
        include_palette: true,
        include_snapshot: true,
        include_text_utf8: true,
    };
    let mut preview_non_empty = false;
    let res = session.run_until_break_with_preview(10, capture, 0, |frame| {
        if !frame.framebuffer.pixels.is_empty() {
            preview_non_empty = true;
        }
    });

    assert_eq!(res.stop_reason, StopReason::ObserverBreak(bp_id));
    assert!(
        preview_non_empty,
        "preview callback must receive rendered framebuffer"
    );
    assert!(
        session.capture_rgba_frame().is_some(),
        "capture_rgba_frame() must succeed after early mid-frame break"
    );
    let last = session.last_frame().expect("last_frame");
    assert!(last.tvram.is_some());
    assert!(last.palette.is_some());
    assert!(last.snapshot.is_some());
    assert!(last.text_utf8.is_some());

    let _ = fs::remove_dir_all(&dir);
}
