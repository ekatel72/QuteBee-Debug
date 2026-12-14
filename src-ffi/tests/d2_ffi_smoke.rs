// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_core::types::{PC98_BIOS_ROM_SIZE, PC98_ITF_ROM_SIZE};
use qutebee_ffi::{
    qb_last_error_message, qb_session_create_from_config, qb_session_destroy,
    qb_session_options_default, qb_session_reload_clean, qb_session_reset, qb_step_frame,
    qb_step_frames, QbFrameMeta, QbRtcDateTime, QbSession, QbSessionOptions, QbStatus,
    QB_CAPTURE_NONE, QB_CAPTURE_SKIP_RENDER, QB_RESET_HARD, QB_RESET_SOFT, QB_STOP_FRAME_COMPLETE,
};
use std::ffi::{CStr, CString};
use std::fs;
use std::path::PathBuf;
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

fn make_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "qutebee_d2_ffi_{tag}_{}_{}",
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn make_synthetic_2hd_fdd() -> Vec<u8> {
    let mut buf = vec![0xE5u8; 77 * 2 * 8 * 1024];
    buf[0..4].copy_from_slice(b"QB98");
    buf
}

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

fn last_error_str() -> String {
    unsafe { CStr::from_ptr(qb_last_error_message()) }
        .to_string_lossy()
        .into_owned()
}

#[test]
fn d2_ffi_lifecycle_step_100_frames_reset_and_destroy() {
    let dir = make_temp_dir("lifecycle");
    let bios_path = dir.join("bios.rom");
    let itf_path = dir.join("itf.rom");
    let fdd_path = dir.join("disk0.hdm");
    let hdd_path = dir.join("disk0.hdi");
    let cfg_path = dir.join("config.toml");

    // Synthetic BIOS + ITF ROM: FFFF:0000 -> JMP FAR F800:0000 -> NOP; JMP -3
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
"#;
    fs::write(&cfg_path, toml_text).unwrap();

    let c_cfg = CString::new(cfg_path.to_str().unwrap()).unwrap();
    let mut opts = QbSessionOptions::default();
    assert_eq!(
        unsafe { qb_session_options_default(&mut opts) },
        QbStatus::QB_OK
    );
    opts.use_deterministic_rtc = 1;
    opts.rtc_datetime = QbRtcDateTime {
        year: 1995,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
    };
    opts.disk_readonly = 1;

    let mut handle: *mut QbSession = ptr::null_mut();
    let st = unsafe { qb_session_create_from_config(c_cfg.as_ptr(), &opts, &mut handle) };
    assert_eq!(st, QbStatus::QB_OK, "create failed: {}", last_error_str());
    assert!(!handle.is_null());

    // 0-frame step before execution should succeed cleanly
    let mut meta = QbFrameMeta::default();
    assert_eq!(
        unsafe { qb_step_frames(handle, 0, QB_CAPTURE_NONE, &mut meta) },
        QbStatus::QB_OK
    );
    assert_eq!(meta.frame_number, 0);
    assert_eq!(meta.executed_instructions, 0);

    // Single frame step with render
    assert_eq!(
        unsafe { qb_step_frame(handle, QB_CAPTURE_NONE, &mut meta) },
        QbStatus::QB_OK
    );
    assert_eq!(meta.frame_number, 1);
    assert_eq!(meta.stop_reason, QB_STOP_FRAME_COMPLETE);
    assert!(meta.executed_instructions > 0);
    assert!(meta.executed_cycles > 0);
    assert!(meta.target_frame_rate_hz > 50.0);

    // Batch 99 frames with skip_render -> total 100 frames
    assert_eq!(
        unsafe { qb_step_frames(handle, 99, QB_CAPTURE_SKIP_RENDER, &mut meta) },
        QbStatus::QB_OK
    );
    assert_eq!(meta.frame_number, 100);
    assert_eq!(meta.stop_reason, QB_STOP_FRAME_COMPLETE);

    // Soft reset, hard reset, and reload_clean
    assert_eq!(
        unsafe { qb_session_reset(handle, QB_RESET_SOFT) },
        QbStatus::QB_OK
    );
    assert_eq!(
        unsafe { qb_session_reset(handle, QB_RESET_HARD) },
        QbStatus::QB_OK
    );
    assert_eq!(unsafe { qb_session_reload_clean(handle) }, QbStatus::QB_OK);

    assert_eq!(
        unsafe { qb_step_frame(handle, QB_CAPTURE_SKIP_RENDER, &mut meta) },
        QbStatus::QB_OK
    );
    assert_eq!(meta.frame_number, 1);

    unsafe {
        qb_session_destroy(handle);
        // NULL destroy must be a safe no-op
        qb_session_destroy(ptr::null_mut());
    }

    // Verify original FDD/HDD files remain untouched
    assert_eq!(fs::read(&fdd_path).unwrap(), fdd_orig);
    assert_eq!(fs::read(&hdd_path).unwrap(), hdd_orig);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn d2_ffi_error_paths_return_expected_codes() {
    let mut handle: *mut QbSession = ptr::null_mut();

    // NULL pointers
    assert_eq!(
        unsafe { qb_session_options_default(ptr::null_mut()) },
        QbStatus::QB_ERR_NULL_PTR
    );
    assert_eq!(
        unsafe { qb_session_create_from_config(ptr::null(), ptr::null(), &mut handle) },
        QbStatus::QB_ERR_NULL_PTR
    );
    assert_eq!(
        unsafe { qb_step_frame(ptr::null_mut(), QB_CAPTURE_NONE, ptr::null_mut()) },
        QbStatus::QB_ERR_NULL_PTR
    );
    assert_eq!(
        unsafe { qb_session_reset(ptr::null_mut(), QB_RESET_SOFT) },
        QbStatus::QB_ERR_NULL_PTR
    );

    // Missing config file -> QB_ERR_IO
    let missing = CString::new("/nonexistent/qutebee/config.toml").unwrap();
    let st = unsafe { qb_session_create_from_config(missing.as_ptr(), ptr::null(), &mut handle) };
    assert_eq!(st, QbStatus::QB_ERR_IO);
    assert!(handle.is_null());
    assert!(!last_error_str().is_empty());

    // Invalid struct_size -> QB_ERR_INVALID_ARG
    let bad_opts = QbSessionOptions {
        struct_size: 999,
        ..QbSessionOptions::default()
    };
    let st = unsafe { qb_session_create_from_config(missing.as_ptr(), &bad_opts, &mut handle) };
    assert_eq!(st, QbStatus::QB_ERR_INVALID_ARG);

    // Invalid TOML -> QB_ERR_CONFIG
    let dir = make_temp_dir("bad_toml");
    let cfg_path = dir.join("broken.toml");
    fs::write(&cfg_path, "this is = [not valid toml").unwrap();
    let c_cfg = CString::new(cfg_path.to_str().unwrap()).unwrap();
    let st = unsafe { qb_session_create_from_config(c_cfg.as_ptr(), ptr::null(), &mut handle) };
    assert_eq!(st, QbStatus::QB_ERR_CONFIG);
    assert!(handle.is_null());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn d2_ffi_real_config_toml_100_frames_if_present() {
    let cfg_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../config.toml");
    if !cfg_path.is_file() {
        return;
    }

    let c_cfg = CString::new(cfg_path.to_str().unwrap()).unwrap();
    let opts = QbSessionOptions {
        use_deterministic_rtc: 1,
        rtc_datetime: QbRtcDateTime {
            year: 1995,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        },
        disk_readonly: 1,
        skip_sf2: 1,
        ..QbSessionOptions::default()
    };

    let mut handle: *mut QbSession = ptr::null_mut();
    let st = unsafe { qb_session_create_from_config(c_cfg.as_ptr(), &opts, &mut handle) };
    assert_eq!(
        st,
        QbStatus::QB_OK,
        "real config failed: {}",
        last_error_str()
    );

    let mut meta = QbFrameMeta::default();
    let st = unsafe { qb_step_frames(handle, 100, QB_CAPTURE_SKIP_RENDER, &mut meta) };
    assert_eq!(
        st,
        QbStatus::QB_OK,
        "step_frames failed: {}",
        last_error_str()
    );
    assert_eq!(meta.frame_number, 100);
    assert_eq!(meta.stop_reason, QB_STOP_FRAME_COMPLETE);

    unsafe { qb_session_destroy(handle) };
}
