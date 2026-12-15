// SPDX-License-Identifier: GPL-2.0-or-later

use crate::error::ffi_guard;
use crate::lifecycle::QbSession;
use crate::types::{
    capture_flags_to_options, run_flags_to_options, QbFrameMeta, QbRunResult, QbStatus,
    QB_STOP_FRAME_COMPLETE,
};

/// Executes exactly 1 video frame and optionally writes summary metadata to `out_frame_meta`.
///
/// - `capture_flags`: bitmask of `QB_CAPTURE_*` (`QB_CAPTURE_NONE = 0` renders the screen normally;
///   set `QB_CAPTURE_SKIP_RENDER` to omit GDC pixel rendering for faster headless execution).
/// - `out_frame_meta`: optional (may be NULL).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call (passing NULL returns `QB_ERR_NULL_PTR`).
/// - If `out_frame_meta` is non-NULL, it must be valid, properly aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_step_frame(
    handle: *mut QbSession,
    capture_flags: u32,
    out_frame_meta: *mut QbFrameMeta,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        let capture = capture_flags_to_options(capture_flags)?;
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        let out = session.step_frame(capture);

        if !out_frame_meta.is_null() {
            // SAFETY: caller promised `out_frame_meta` is valid for writes.
            unsafe {
                *out_frame_meta = QbFrameMeta::from_frame_output(out);
            }
        }
        Ok(())
    })
}

/// Executes up to `count` video frames in a tight Rust loop (intermediate frames skip pixel
/// rendering automatically unless a `FrameArchive` is enabled) and writes the final frame's
/// metadata to `out_frame_meta` (when non-NULL).
///
/// - If `count == 0`, does not advance the emulator; writes the last captured frame's metadata
///   (or current counters with `executed_instructions = 0` if no frame has run yet).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call (passing NULL returns `QB_ERR_NULL_PTR`).
/// - If `out_frame_meta` is non-NULL, it must be valid, properly aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_step_frames(
    handle: *mut QbSession,
    count: u32,
    capture_flags: u32,
    out_frame_meta: *mut QbFrameMeta,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        let capture = capture_flags_to_options(capture_flags)?;
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };

        let meta = if let Some(out) = session.step_frames(count, capture) {
            QbFrameMeta::from_frame_output(out)
        } else {
            // `count == 0` before any frame has been executed.
            QbFrameMeta {
                frame_number: session.core().frame_number(),
                total_cycles: session.core().total_cycles(),
                executed_instructions: 0,
                executed_cycles: 0,
                target_frame_rate_hz: session.core().target_frame_rate_hz(),
                stop_reason: QB_STOP_FRAME_COMPLETE,
                break_id: 0,
                fdd_activity: [0, 0],
                hdd_activity: [0, 0],
                _pad: [0; 4],
            }
        };

        if !out_frame_meta.is_null() {
            // SAFETY: caller promised `out_frame_meta` is valid for writes.
            unsafe {
                *out_frame_meta = meta;
            }
        }
        Ok(())
    })
}

/// Executes exactly 1 CPU instruction (stepping past any pre-instruction exec BP at the
/// current PC while still recording trace and evaluating watchpoints / I/O / INT hooks).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - If `out_result` is non-NULL, it must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_step_instruction(
    handle: *mut QbSession,
    out_result: *mut QbRunResult,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        let res = session.step_instruction();
        let total_cycles = session.core().total_cycles();
        if !out_result.is_null() {
            // SAFETY: caller promised `out_result` is valid for writes.
            unsafe {
                *out_result = QbRunResult::from_run_result(res, total_cycles);
            }
        }
        Ok(())
    })
}

/// Steps over `CALL`, `INT`, `REP*` string ops, and `LOOP*` instructions using a temporary
/// return breakpoint at `CS:next_ip` (bounded by `max_cycles`, `0` = default 10,000,000 cycles).
/// For all other instructions, executes a single instruction.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - If `out_result` is non-NULL, it must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_step_over(
    handle: *mut QbSession,
    max_cycles: u64,
    out_result: *mut QbRunResult,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        let res = session.step_over(max_cycles);
        let total_cycles = session.core().total_cycles();
        if !out_result.is_null() {
            // SAFETY: caller promised `out_result` is valid for writes.
            unsafe {
                *out_result = QbRunResult::from_run_result(res, total_cycles);
            }
        }
        Ok(())
    })
}

/// Executes up to `max_cycles` CPU cycles using the active breakpoint/trace observer tier.
///
/// - `run_flags`: bitmask of `QB_RUN_*` (`QB_RUN_STOP_ON_HALT`, `QB_RUN_STOP_ON_CPU_RESET`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - If `out_result` is non-NULL, it must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_run_cycles(
    handle: *mut QbSession,
    max_cycles: u64,
    run_flags: u32,
    out_result: *mut QbRunResult,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        let opts = run_flags_to_options(run_flags)?;
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        let res = session.run_cycles_with_options(max_cycles, opts);
        let total_cycles = session.core().total_cycles();
        if !out_result.is_null() {
            // SAFETY: caller promised `out_result` is valid for writes.
            unsafe {
                *out_result = QbRunResult::from_run_result(res, total_cycles);
            }
        }
        Ok(())
    })
}

/// Runs up to `max_frames` video frames until any registered breakpoint/watchpoint fires or
/// `max_frames` completes, writing accumulated execution stats to `out_result`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - If `out_result` is non-NULL, it must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_run_until_break(
    handle: *mut QbSession,
    max_frames: u32,
    capture_flags: u32,
    out_result: *mut QbRunResult,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        let capture = capture_flags_to_options(capture_flags)?;
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        let res = session.run_until_break(max_frames, capture);
        let total_cycles = session.core().total_cycles();
        if !out_result.is_null() {
            // SAFETY: caller promised `out_result` is valid for writes.
            unsafe {
                *out_result = QbRunResult::from_run_result(res, total_cycles);
            }
        }
        Ok(())
    })
}
