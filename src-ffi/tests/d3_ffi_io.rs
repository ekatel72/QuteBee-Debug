// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_core::types::{PC98_BIOS_ROM_SIZE, PC98_ITF_ROM_SIZE};
use qutebee_ffi::{
    qb_archive_borrow_audio_f32, qb_archive_borrow_framebuffer, qb_archive_clear,
    qb_archive_configure, qb_archive_export_dir, qb_archive_get_meta, qb_archive_len,
    qb_archive_read_text_utf8, qb_borrow_audio_f32, qb_borrow_framebuffer, qb_clear_pending_inputs,
    qb_copy_framebuffer_rgba, qb_eject_floppy, qb_insert_floppy_bytes, qb_insert_floppy_file,
    qb_last_error_message, qb_push_key, qb_push_mouse_button, qb_push_mouse_move,
    qb_read_text_screen_utf8, qb_session_create_from_config, qb_session_destroy,
    qb_set_floppy_write_protected, qb_step_frame, QbFrameMeta, QbRtcDateTime, QbSession,
    QbSessionOptions, QbStatus, QB_AUDIO_SAMPLE_RATE, QB_CAPTURE_NONE, QB_CAPTURE_SKIP_RENDER,
    QB_CAPTURE_SNAPSHOT, QB_CAPTURE_TEXT_UTF8, QB_FB_HEIGHT, QB_FB_WIDTH,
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
        "qutebee_d3_ffi_{tag}_{}_{}",
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn make_synthetic_2hd_fdd(tag: &[u8; 4]) -> Vec<u8> {
    let mut buf = vec![0xE5u8; 77 * 2 * 8 * 1024];
    buf[0..4].copy_from_slice(tag);
    buf
}

fn last_error_str() -> String {
    unsafe { CStr::from_ptr(qb_last_error_message()) }
        .to_string_lossy()
        .into_owned()
}

/// Builds a synthetic ITF ROM that writes `"A>"` into TVRAM (`0xA000:0000`), sets visible
/// white attributes (`0xE1` at `0xA000:2000`), enables Master GDC display (`OUT 0x62, 0x0D`),
/// and loops safely (`NOP; JMP -3`).
fn make_prompt_itf_rom() -> Vec<u8> {
    let mut itf = vec![0x90u8; PC98_ITF_ROM_SIZE];
    // FFFF:0000 -> JMP FAR F800:0000
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);
    let code: &[u8] = &[
        0xB8, 0x00, 0xA0, // MOV AX, 0xA000
        0x8E, 0xC0, // MOV ES, AX
        0x26, 0xC7, 0x06, 0x00, 0x00, b'A', 0x00, // MOV WORD PTR ES:[0x0000], 'A'
        0x26, 0xC7, 0x06, 0x02, 0x00, b'>', 0x00, // MOV WORD PTR ES:[0x0002], '>'
        0x26, 0xC6, 0x06, 0x00, 0x20, 0xE1, // MOV BYTE PTR ES:[0x2000], 0xE1
        0x26, 0xC6, 0x06, 0x02, 0x20, 0xE1, // MOV BYTE PTR ES:[0x2002], 0xE1
        0xB0, 0x0D, // MOV AL, 0x0D (Master GDC START)
        0xE6, 0x62, // OUT 0x62, AL
        0x90, // NOP
        0xEB, 0xFD, // JMP -3
    ];
    itf[..code.len()].copy_from_slice(code);
    itf
}

#[test]
fn d3_ffi_io_screen_audio_text_fdd_and_archive() {
    let dir = make_temp_dir("io_archive");
    let bios_path = dir.join("bios.rom");
    let itf_path = dir.join("itf.rom");
    let fdd_path = dir.join("disk0.hdm");
    let cfg_path = dir.join("config.toml");

    fs::write(&bios_path, vec![0x90u8; PC98_BIOS_ROM_SIZE]).unwrap();
    fs::write(&itf_path, make_prompt_itf_rom()).unwrap();
    let fdd_orig = make_synthetic_2hd_fdd(b"D3F0");
    fs::write(&fdd_path, &fdd_orig).unwrap();

    fs::write(
        &cfg_path,
        r#"
[machine]
clock_mhz = 10.0

[machine.pc98]
bios_rom = "./bios.rom"
itf_rom = "./itf.rom"
cpu = "v30"
enable_sound86 = true
"#,
    )
    .unwrap();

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
        archive_capacity: 4,
        ..QbSessionOptions::default()
    };

    let mut handle: *mut QbSession = ptr::null_mut();
    assert_eq!(
        unsafe { qb_session_create_from_config(c_cfg.as_ptr(), &opts, &mut handle) },
        QbStatus::QB_OK,
        "create failed: {}",
        last_error_str()
    );

    // Borrowing before any frame must return QB_ERR_INVALID_STATE
    let mut fb_ptr: *const u32 = ptr::null();
    assert_eq!(
        unsafe {
            qb_borrow_framebuffer(
                handle,
                &mut fb_ptr,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        },
        QbStatus::QB_ERR_INVALID_STATE
    );

    // Queue inputs & validate bounds
    assert_eq!(
        unsafe { qb_push_key(handle, 0x80, 1, 0) },
        QbStatus::QB_ERR_INVALID_ARG
    );
    assert_eq!(unsafe { qb_push_key(handle, 0x1C, 1, 0) }, QbStatus::QB_OK);
    assert_eq!(
        unsafe { qb_push_mouse_move(handle, 4, -2) },
        QbStatus::QB_OK
    );
    assert_eq!(
        unsafe { qb_push_mouse_button(handle, 1, 1) },
        QbStatus::QB_OK
    );
    assert_eq!(unsafe { qb_clear_pending_inputs(handle) }, QbStatus::QB_OK);

    // Dynamic FDD insert (file & bytes), write-protect, eject
    let c_fdd = CString::new(fdd_path.to_str().unwrap()).unwrap();
    assert_eq!(
        unsafe { qb_insert_floppy_file(handle, 0, c_fdd.as_ptr(), 0) },
        QbStatus::QB_OK,
        "insert_floppy_file: {}",
        last_error_str()
    );
    assert_eq!(
        unsafe { qb_set_floppy_write_protected(handle, 0, 1) },
        QbStatus::QB_OK
    );
    let fdd_mem = make_synthetic_2hd_fdd(b"D3F1");
    assert_eq!(
        unsafe { qb_insert_floppy_bytes(handle, 1, fdd_mem.as_ptr(), fdd_mem.len(), 1) },
        QbStatus::QB_OK
    );
    assert_eq!(unsafe { qb_eject_floppy(handle, 1) }, QbStatus::QB_OK);

    // Execute 3 frames with render + text + snapshot
    let flags = QB_CAPTURE_NONE | QB_CAPTURE_TEXT_UTF8 | QB_CAPTURE_SNAPSHOT;
    let mut meta = QbFrameMeta::default();
    for _ in 0..3 {
        assert_eq!(
            unsafe { qb_step_frame(handle, flags, &mut meta) },
            QbStatus::QB_OK
        );
    }
    assert_eq!(meta.frame_number, 3);

    // Zero-copy framebuffer borrow
    let (mut w, mut h, mut stride) = (0u32, 0u32, 0u32);
    assert_eq!(
        unsafe { qb_borrow_framebuffer(handle, &mut fb_ptr, &mut w, &mut h, &mut stride) },
        QbStatus::QB_OK
    );
    assert!(!fb_ptr.is_null());
    assert_eq!(w, QB_FB_WIDTH);
    assert_eq!(h, QB_FB_HEIGHT);
    assert_eq!(stride, QB_FB_WIDTH * 4);

    // RGBA8888 copy (query + exact copy)
    let mut rgba_len = 0usize;
    assert_eq!(
        unsafe { qb_copy_framebuffer_rgba(handle, ptr::null_mut(), 0, &mut rgba_len) },
        QbStatus::QB_OK
    );
    assert_eq!(rgba_len, (QB_FB_WIDTH * QB_FB_HEIGHT * 4) as usize);
    let mut rgba = vec![0u8; rgba_len];
    assert_eq!(
        unsafe { qb_copy_framebuffer_rgba(handle, rgba.as_mut_ptr(), rgba.len(), &mut rgba_len) },
        QbStatus::QB_OK
    );
    assert_eq!(rgba[3], 0xFF);

    // Zero-copy audio borrow
    let mut audio_ptr: *const f32 = ptr::null();
    let (mut sample_count, mut sample_rate) = (0u32, 0u32);
    assert_eq!(
        unsafe { qb_borrow_audio_f32(handle, &mut audio_ptr, &mut sample_count, &mut sample_rate) },
        QbStatus::QB_OK
    );
    assert_eq!(sample_rate, QB_AUDIO_SAMPLE_RATE);
    assert!(sample_count > 0);
    assert_eq!(sample_count % 2, 0);
    assert!(!audio_ptr.is_null());

    // UTF-8 text screen read ("A>" written by synthetic ITF ROM)
    let mut text_len = 0u32;
    assert_eq!(
        unsafe { qb_read_text_screen_utf8(handle, 0, ptr::null_mut(), 0, &mut text_len) },
        QbStatus::QB_OK
    );
    let mut text_buf = vec![0u8; text_len as usize + 1];
    assert_eq!(
        unsafe {
            qb_read_text_screen_utf8(
                handle,
                0,
                text_buf.as_mut_ptr(),
                text_buf.len() as u32,
                &mut text_len,
            )
        },
        QbStatus::QB_OK
    );
    let screen_text = std::str::from_utf8(&text_buf[..text_len as usize]).unwrap();
    assert!(
        screen_text.contains("A>"),
        "expected 'A>' in text screen, got: {screen_text:?}"
    );

    // FrameArchive inspection & export
    let (mut arch_len, mut arch_cap) = (0u32, 0u32);
    assert_eq!(
        unsafe { qb_archive_len(handle, &mut arch_len, &mut arch_cap) },
        QbStatus::QB_OK
    );
    assert_eq!(arch_len, 3);
    assert_eq!(arch_cap, 4);

    let mut arch_meta = QbFrameMeta::default();
    assert_eq!(
        unsafe { qb_archive_get_meta(handle, 0, &mut arch_meta) },
        QbStatus::QB_OK
    );
    assert_eq!(arch_meta.frame_number, 1);

    let mut arch_fb: *const u32 = ptr::null();
    assert_eq!(
        unsafe {
            qb_archive_borrow_framebuffer(
                handle,
                2,
                &mut arch_fb,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        },
        QbStatus::QB_OK
    );
    assert!(!arch_fb.is_null());

    let mut arch_audio: *const f32 = ptr::null();
    let mut arch_samples = 0u32;
    assert_eq!(
        unsafe {
            qb_archive_borrow_audio_f32(
                handle,
                2,
                &mut arch_audio,
                &mut arch_samples,
                ptr::null_mut(),
            )
        },
        QbStatus::QB_OK
    );
    assert!(arch_samples > 0);

    let mut arch_text_len = 0u32;
    assert_eq!(
        unsafe { qb_archive_read_text_utf8(handle, 2, ptr::null_mut(), 0, &mut arch_text_len) },
        QbStatus::QB_OK
    );
    assert!(arch_text_len >= 2);

    let export_dir = dir.join("archive_out");
    let c_export = CString::new(export_dir.to_str().unwrap()).unwrap();
    assert_eq!(
        unsafe { qb_archive_export_dir(handle, c_export.as_ptr()) },
        QbStatus::QB_OK,
        "export failed: {}",
        last_error_str()
    );
    assert!(export_dir.join("manifest.json").is_file());
    assert!(export_dir.join("audio.wav").is_file());
    assert!(export_dir.join("frames/frame_00000001.png").is_file());
    assert!(export_dir.join("frames/frame_00000003.txt").is_file());

    // Verify PNG signature & WAV signature
    let png = fs::read(export_dir.join("frames/frame_00000001.png")).unwrap();
    assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let wav = fs::read(export_dir.join("audio.wav")).unwrap();
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");

    // Archive clear & reconfigure + skip_render borrow behavior
    assert_eq!(unsafe { qb_archive_clear(handle) }, QbStatus::QB_OK);
    assert_eq!(unsafe { qb_archive_configure(handle, 0) }, QbStatus::QB_OK);
    assert_eq!(
        unsafe { qb_step_frame(handle, QB_CAPTURE_SKIP_RENDER, &mut meta) },
        QbStatus::QB_OK
    );
    assert_eq!(
        unsafe { qb_borrow_framebuffer(handle, &mut fb_ptr, &mut w, &mut h, &mut stride) },
        QbStatus::QB_OK
    );
    assert!(fb_ptr.is_null());
    assert_eq!((w, h, stride), (0, 0, 0));

    unsafe { qb_session_destroy(handle) };
    assert_eq!(fs::read(&fdd_path).unwrap(), fdd_orig);
    let _ = fs::remove_dir_all(&dir);
}
