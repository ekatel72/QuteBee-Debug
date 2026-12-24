// SPDX-License-Identifier: GPL-2.0-or-later

pub mod archive;
pub mod debug_ctrl;
pub mod error;
pub mod execution;
pub mod io;
pub mod lifecycle;
pub mod state;
pub mod types;

pub(crate) mod ffi_util;

pub use archive::{
    qb_archive_borrow_audio_f32, qb_archive_borrow_framebuffer, qb_archive_clear,
    qb_archive_configure, qb_archive_export_dir, qb_archive_get_meta, qb_archive_len,
    qb_archive_read_text_utf8,
};
pub use debug_ctrl::{
    qb_bp_add, qb_bp_clear_all, qb_bp_list, qb_bp_remove, qb_bp_set_enabled, qb_drain_trace_dma,
    qb_drain_trace_exec, qb_drain_trace_int, qb_drain_trace_io, qb_trace_clear, qb_trace_configure,
    qb_trace_stats,
};
pub use error::{qb_clear_last_error, qb_last_error_copy, qb_last_error_message};
pub use execution::{
    qb_run_cycles, qb_run_until_break, qb_step_frame, qb_step_frames, qb_step_instruction,
    qb_step_over,
};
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
pub use qutebee_core::emu_api::{CpuRegPatch, SystemSnapshot};
pub use state::{
    qb_disassemble, qb_peek_phys, qb_peek_seg_off, qb_poke_phys, qb_poke_seg_off,
    qb_read_gram_plane, qb_read_tvram, qb_search_memory, qb_set_cpu_regs, qb_snapshot,
};
pub use types::{
    QbBreakpointInfo, QbBreakpointSpec, QbFrameMeta, QbRtcDateTime, QbRunResult, QbSessionOptions,
    QbStatus, QbTraceDmaEntry, QbTraceExecEntry, QbTraceIntEntry, QbTraceIoEntry, QbTraceStats,
    CBUS_KIND_CUSTOM, CBUS_KIND_EMPTY, CBUS_KIND_IDE, CBUS_KIND_MPU98II, CBUS_KIND_SASI,
    CBUS_KIND_SOUND86, CPU_MODEL_I286, CPU_MODEL_V30, CPU_PATCH_AX, CPU_PATCH_BP, CPU_PATCH_BX,
    CPU_PATCH_CS, CPU_PATCH_CX, CPU_PATCH_DI, CPU_PATCH_DS, CPU_PATCH_DX, CPU_PATCH_ES,
    CPU_PATCH_FLAGS, CPU_PATCH_IP, CPU_PATCH_SI, CPU_PATCH_SP, CPU_PATCH_SS, QB_ACCESS_READ,
    QB_ACCESS_READ_WRITE, QB_ACCESS_WRITE, QB_AUDIO_CHANNELS, QB_AUDIO_SAMPLE_RATE,
    QB_BP_KIND_EXEC_CS_IP, QB_BP_KIND_EXEC_PHYS, QB_BP_KIND_IO, QB_BP_KIND_IRQ, QB_BP_KIND_MEMORY,
    QB_BP_KIND_SOFT_INT, QB_CAPTURE_NONE, QB_CAPTURE_PALETTE, QB_CAPTURE_SKIP_RENDER,
    QB_CAPTURE_SNAPSHOT, QB_CAPTURE_TEXT_UTF8, QB_CAPTURE_TVRAM, QB_DISK_ACTIVITY_IDLE,
    QB_DISK_ACTIVITY_READ, QB_DISK_ACTIVITY_WRITE, QB_FB_HEIGHT, QB_FB_WIDTH, QB_FFI_ABI_VERSION,
    QB_GRAM_PLANE_SIZE, QB_INT_FILTER_AH, QB_INT_FILTER_AX, QB_IO_TARGET_ANY,
    QB_IO_TARGET_CBUS_ANY, QB_IO_TARGET_CBUS_SLOT, QB_IO_TARGET_ONBOARD, QB_IO_TARGET_UNMAPPED,
    QB_IRQ_TRIGGER_DELIVERED, QB_IRQ_TRIGGER_RAISED, QB_RESET_HARD, QB_RESET_SOFT, QB_RUN_NONE,
    QB_RUN_STOP_ON_CPU_RESET, QB_RUN_STOP_ON_HALT, QB_STOP_CPU_HALTED, QB_STOP_CPU_RESET,
    QB_STOP_CYCLE_BUDGET, QB_STOP_FRAME_COMPLETE, QB_STOP_OBSERVER_BREAK, QB_STOP_STEP_COMPLETE,
    QB_TRACE_ALL, QB_TRACE_DMA, QB_TRACE_DMA_READ_FROM_MEM, QB_TRACE_DMA_VERIFY,
    QB_TRACE_DMA_WRITE_TO_MEM, QB_TRACE_EXEC, QB_TRACE_INT, QB_TRACE_INT_IRQ_DELIVERED,
    QB_TRACE_INT_IRQ_RAISED, QB_TRACE_INT_SOFTWARE, QB_TRACE_IO, QB_TRACE_NONE, QB_TVRAM_SIZE,
    SNAPSHOT_ABI_VERSION, SNAPSHOT_CBUS_MAX_SLOTS, SNAPSHOT_NONE_U8,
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

/// Returns `sizeof(CpuRegPatch)` in bytes.
#[no_mangle]
pub extern "C" fn qb_cpu_reg_patch_struct_size() -> usize {
    size_of::<CpuRegPatch>()
}

/// Returns `sizeof(QbRunResult)` in bytes.
#[no_mangle]
pub extern "C" fn qb_run_result_struct_size() -> usize {
    size_of::<QbRunResult>()
}

/// Returns `sizeof(QbBreakpointSpec)` in bytes.
#[no_mangle]
pub extern "C" fn qb_bp_spec_struct_size() -> usize {
    size_of::<QbBreakpointSpec>()
}

/// Returns `sizeof(QbBreakpointInfo)` in bytes.
#[no_mangle]
pub extern "C" fn qb_bp_info_struct_size() -> usize {
    size_of::<QbBreakpointInfo>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;
    use std::mem::{align_of, offset_of};

    #[test]
    fn abi_versions_and_struct_layouts_are_stable() {
        assert_eq!(qb_abi_version(), 3);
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

        assert_eq!(qb_snapshot_struct_size(), size_of::<SystemSnapshot>());
        assert!(qb_snapshot_struct_size() > 0);

        // D4 POD struct layouts
        assert_eq!(size_of::<CpuRegPatch>(), 32);
        assert_eq!(qb_cpu_reg_patch_struct_size(), 32);
        assert_eq!(size_of::<QbRunResult>(), 32);
        assert_eq!(align_of::<QbRunResult>(), 8);
        assert_eq!(qb_run_result_struct_size(), 32);
        assert_eq!(size_of::<QbBreakpointSpec>(), 40);
        assert_eq!(align_of::<QbBreakpointSpec>(), 4);
        assert_eq!(qb_bp_spec_struct_size(), 40);
        assert_eq!(size_of::<QbBreakpointInfo>(), 56);
        assert_eq!(align_of::<QbBreakpointInfo>(), 8);
        assert_eq!(qb_bp_info_struct_size(), 56);
        assert_eq!(size_of::<QbTraceExecEntry>(), 24);
        assert_eq!(size_of::<QbTraceIoEntry>(), 16);
        assert_eq!(size_of::<QbTraceIntEntry>(), 16);
        assert_eq!(size_of::<QbTraceDmaEntry>(), 16);
        assert_eq!(size_of::<QbTraceStats>(), 56);
    }

    #[test]
    fn ffi_guard_catches_panics_and_records_last_error() {
        let status = error::ffi_guard(|| -> Result<(), (QbStatus, String)> {
            panic!("synthetic panic for FFI guard test");
        });
        assert_eq!(status, QbStatus::QB_ERR_INTERNAL_PANIC);

        let msg = unsafe { CStr::from_ptr(qb_last_error_message()) }
            .to_str()
            .unwrap();
        assert!(msg.contains("synthetic panic for FFI guard test"));

        let mut len: u32 = 0;
        assert_eq!(
            unsafe { qb_last_error_copy(std::ptr::null_mut(), 0, &mut len) },
            QbStatus::QB_OK
        );
        assert_eq!(len as usize, msg.len());

        let mut tiny = [0u8; 4];
        assert_eq!(
            unsafe { qb_last_error_copy(tiny.as_mut_ptr(), tiny.len() as u32, &mut len) },
            QbStatus::QB_ERR_BUFFER_TOO_SMALL
        );

        let mut full = vec![0u8; len as usize + 1];
        assert_eq!(
            unsafe { qb_last_error_copy(full.as_mut_ptr(), full.len() as u32, &mut len) },
            QbStatus::QB_OK
        );
        assert_eq!(std::str::from_utf8(&full[..len as usize]).unwrap(), msg);

        qb_clear_last_error();
        let cleared = unsafe { CStr::from_ptr(qb_last_error_message()) }
            .to_str()
            .unwrap();
        assert!(cleared.is_empty());
    }
}
