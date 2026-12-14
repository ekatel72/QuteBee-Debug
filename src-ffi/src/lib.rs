// SPDX-License-Identifier: GPL-2.0-or-later

pub mod archive;
pub mod error;
pub mod execution;
pub mod io;
pub mod lifecycle;
pub mod types;

pub use archive::{
    qb_archive_borrow_audio_f32, qb_archive_borrow_framebuffer, qb_archive_clear,
    qb_archive_configure, qb_archive_export_dir, qb_archive_get_meta, qb_archive_len,
    qb_archive_read_text_utf8,
};
pub use error::{qb_clear_last_error, qb_last_error_copy, qb_last_error_message};
pub use execution::{qb_step_frame, qb_step_frames};
pub use io::{
    qb_borrow_audio_f32, qb_borrow_framebuffer, qb_clear_pending_inputs, qb_copy_framebuffer_rgba,
    qb_eject_floppy, qb_insert_floppy_bytes, qb_insert_floppy_file, qb_push_key,
    qb_push_mouse_button, qb_push_mouse_move, qb_read_text_screen_utf8,
    qb_set_floppy_write_protected,
};
pub use lifecycle::{
    qb_session_create_from_config, qb_session_destroy, qb_session_options_default,
    qb_session_reload_clean, qb_session_reset, QbSession,
};
pub use qutebee_core::emu_api::SystemSnapshot;
pub use types::{
    QbFrameMeta, QbRtcDateTime, QbSessionOptions, QbStatus, CBUS_KIND_CUSTOM, CBUS_KIND_EMPTY,
    CBUS_KIND_IDE, CBUS_KIND_MPU98II, CBUS_KIND_SASI, CBUS_KIND_SOUND86, CPU_MODEL_I286,
    CPU_MODEL_V30, QB_AUDIO_CHANNELS, QB_AUDIO_SAMPLE_RATE, QB_CAPTURE_NONE, QB_CAPTURE_PALETTE,
    QB_CAPTURE_SKIP_RENDER, QB_CAPTURE_SNAPSHOT, QB_CAPTURE_TEXT_UTF8, QB_CAPTURE_TVRAM,
    QB_DISK_ACTIVITY_IDLE, QB_DISK_ACTIVITY_READ, QB_DISK_ACTIVITY_WRITE, QB_FB_HEIGHT,
    QB_FB_WIDTH, QB_FFI_ABI_VERSION, QB_RESET_HARD, QB_RESET_SOFT, QB_STOP_CPU_HALTED,
    QB_STOP_CPU_RESET, QB_STOP_CYCLE_BUDGET, QB_STOP_FRAME_COMPLETE, QB_STOP_OBSERVER_BREAK,
    QB_STOP_STEP_COMPLETE, SNAPSHOT_ABI_VERSION, SNAPSHOT_CBUS_MAX_SLOTS, SNAPSHOT_NONE_U8,
};

use std::mem::size_of;

/// Returns the C ABI version of `qutebee-ffi`.
#[no_mangle]
pub extern "C" fn qb_abi_version() -> u32 {
    QB_FFI_ABI_VERSION
}

/// Returns `qutebee_core::emu_api::SNAPSHOT_ABI_VERSION` for `SystemSnapshot` layout verification.
#[no_mangle]
pub extern "C" fn qb_snapshot_abi_version() -> u32 {
    SNAPSHOT_ABI_VERSION
}

/// Returns `sizeof(QbSessionOptions)` in bytes.
#[no_mangle]
pub extern "C" fn qb_session_options_struct_size() -> usize {
    size_of::<QbSessionOptions>()
}

/// Returns `sizeof(QbFrameMeta)` in bytes.
#[no_mangle]
pub extern "C" fn qb_frame_meta_struct_size() -> usize {
    size_of::<QbFrameMeta>()
}

/// Returns `sizeof(SystemSnapshot)` in bytes.
#[no_mangle]
pub extern "C" fn qb_snapshot_struct_size() -> usize {
    size_of::<SystemSnapshot>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;
    use std::mem::{align_of, offset_of};

    #[test]
    fn abi_versions_and_struct_layouts_are_stable() {
        assert_eq!(qb_abi_version(), 2);
        assert_eq!(qb_snapshot_abi_version(), SNAPSHOT_ABI_VERSION);

        assert_eq!(size_of::<QbRtcDateTime>(), 24);
        assert_eq!(align_of::<QbRtcDateTime>(), 4);

        assert_eq!(size_of::<QbSessionOptions>(), 40);
        assert_eq!(align_of::<QbSessionOptions>(), 4);
        assert_eq!(qb_session_options_struct_size(), 40);
        assert_eq!(offset_of!(QbSessionOptions, struct_size), 0);
        assert_eq!(offset_of!(QbSessionOptions, use_deterministic_rtc), 4);
        assert_eq!(offset_of!(QbSessionOptions, disk_readonly), 5);
        assert_eq!(offset_of!(QbSessionOptions, fdd_force_write_protect), 6);
        assert_eq!(offset_of!(QbSessionOptions, skip_sf2), 7);
        assert_eq!(offset_of!(QbSessionOptions, disable_audio_synth), 8);
        assert_eq!(offset_of!(QbSessionOptions, rtc_datetime), 12);
        assert_eq!(offset_of!(QbSessionOptions, archive_capacity), 36);

        assert_eq!(size_of::<QbFrameMeta>(), 56);
        assert_eq!(align_of::<QbFrameMeta>(), 8);
        assert_eq!(qb_frame_meta_struct_size(), 56);
        assert_eq!(offset_of!(QbFrameMeta, frame_number), 0);
        assert_eq!(offset_of!(QbFrameMeta, total_cycles), 8);
        assert_eq!(offset_of!(QbFrameMeta, executed_instructions), 16);
        assert_eq!(offset_of!(QbFrameMeta, executed_cycles), 24);
        assert_eq!(offset_of!(QbFrameMeta, target_frame_rate_hz), 32);
        assert_eq!(offset_of!(QbFrameMeta, stop_reason), 40);
        assert_eq!(offset_of!(QbFrameMeta, break_id), 44);
        assert_eq!(offset_of!(QbFrameMeta, fdd_activity), 48);
        assert_eq!(offset_of!(QbFrameMeta, hdd_activity), 50);

        assert_eq!(qb_snapshot_struct_size(), size_of::<SystemSnapshot>());
        assert!(qb_snapshot_struct_size() > 0);
    }

    #[test]
    fn ffi_guard_catches_panics_and_records_last_error() {
        let status = error::ffi_guard(|| -> Result<(), (QbStatus, String)> {
            panic!("synthetic panic for FFI guard test");
        });
        assert_eq!(status, QbStatus::QB_ERR_INTERNAL_PANIC);

        let msg = unsafe { CStr::from_ptr(qb_last_error_message()) }
            .to_str()
            .expect("UTF-8");
        assert!(
            msg.contains("synthetic panic for FFI guard test"),
            "unexpected error message: {msg}"
        );

        // Verify qb_last_error_copy length query, buffer-too-small, and exact copy.
        let mut needed: u32 = 0;
        let q = unsafe { qb_last_error_copy(std::ptr::null_mut(), 0, &mut needed) };
        assert_eq!(q, QbStatus::QB_OK);
        assert_eq!(needed as usize, msg.len());

        let mut tiny = [0u8; 4];
        let small =
            unsafe { qb_last_error_copy(tiny.as_mut_ptr(), tiny.len() as u32, &mut needed) };
        assert_eq!(small, QbStatus::QB_ERR_BUFFER_TOO_SMALL);

        let mut buf = vec![0u8; (needed as usize) + 1];
        let ok = unsafe { qb_last_error_copy(buf.as_mut_ptr(), buf.len() as u32, &mut needed) };
        assert_eq!(ok, QbStatus::QB_OK);
        assert_eq!(&buf[..msg.len()], msg.as_bytes());
        assert_eq!(buf[msg.len()], 0);

        qb_clear_last_error();
        let cleared = unsafe { CStr::from_ptr(qb_last_error_message()) }
            .to_str()
            .expect("UTF-8");
        assert!(cleared.is_empty());
    }
}
