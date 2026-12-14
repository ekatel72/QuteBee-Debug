// SPDX-License-Identifier: GPL-2.0-or-later

use crate::error::{classify_anyhow_error, ffi_guard};
use crate::io::{copy_utf8_to_c_buf, write_borrowed_audio, write_borrowed_framebuffer};
use crate::lifecycle::QbSession;
use crate::types::{QbFrameMeta, QbStatus};
use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::Path;

/// Configures the in-memory `FrameArchive` ring buffer capacity (`0` disables archiving).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_archive_configure(handle: *mut QbSession, capacity: u32) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session.configure_archive(capacity as usize);
        Ok(())
    })
}

/// Clears all currently archived frames without disabling the archive.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_archive_clear(handle: *mut QbSession) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session.clear_archive();
        Ok(())
    })
}

/// Queries the current number of archived frames (`out_len`) and configured capacity (`out_capacity`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - Non-NULL output pointers (`out_len`, `out_capacity`) must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_archive_len(
    handle: *const QbSession,
    out_len: *mut u32,
    out_capacity: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let (len, cap) = match session.archive() {
            Some(arch) => (arch.len() as u32, arch.capacity() as u32),
            None => (0, 0),
        };
        // SAFETY: caller promised non-NULL output pointers are valid for writes.
        unsafe {
            if !out_len.is_null() {
                *out_len = len;
            }
            if !out_capacity.is_null() {
                *out_capacity = cap;
            }
        }
        Ok(())
    })
}

/// Reads metadata for the `index`-th oldest archived frame (`0` = oldest, `len - 1` = latest).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `out_meta` must be non-NULL, aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_archive_get_meta(
    handle: *const QbSession,
    index: u32,
    out_meta: *mut QbFrameMeta,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || out_meta.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and out_meta must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let Some(arch) = session.archive() else {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "FrameArchive is disabled".to_string(),
            ));
        };
        let Some(frame) = arch.get(index as usize) else {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("Archive index {index} out of range (len={})", arch.len()),
            ));
        };
        // SAFETY: caller promised `out_meta` is valid for writes.
        unsafe {
            *out_meta = QbFrameMeta::from_frame_output(frame);
        }
        Ok(())
    })
}

/// Borrows the ARGB8888 pixel buffer of the `index`-th oldest archived frame without copying.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `out_ptr` must be non-NULL, aligned, and writable; optional outputs must be valid when non-NULL.
/// - Borrowed pointer is invalidated by any mutating call on `handle`.
#[no_mangle]
pub unsafe extern "C" fn qb_archive_borrow_framebuffer(
    handle: *const QbSession,
    index: u32,
    out_ptr: *mut *const u32,
    out_width: *mut u32,
    out_height: *mut u32,
    out_stride_bytes: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let Some(arch) = session.archive() else {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "FrameArchive is disabled".to_string(),
            ));
        };
        let Some(frame) = arch.get(index as usize) else {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("Archive index {index} out of range (len={})", arch.len()),
            ));
        };
        unsafe {
            write_borrowed_framebuffer(
                &frame.framebuffer,
                out_ptr,
                out_width,
                out_height,
                out_stride_bytes,
            )
        }
    })
}

/// Borrows the stereo interleaved `f32` audio samples of the `index`-th oldest archived frame.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `out_ptr` must be non-NULL, aligned, and writable; optional outputs must be valid when non-NULL.
/// - Borrowed pointer is invalidated by any mutating call on `handle`.
#[no_mangle]
pub unsafe extern "C" fn qb_archive_borrow_audio_f32(
    handle: *const QbSession,
    index: u32,
    out_ptr: *mut *const f32,
    out_sample_count: *mut u32,
    out_sample_rate: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let Some(arch) = session.archive() else {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "FrameArchive is disabled".to_string(),
            ));
        };
        let Some(frame) = arch.get(index as usize) else {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("Archive index {index} out of range (len={})", arch.len()),
            ));
        };
        unsafe {
            write_borrowed_audio(
                &frame.audio_samples,
                out_ptr,
                out_sample_count,
                out_sample_rate,
            )
        }
    })
}

/// Copies the captured UTF-8 text screen of the `index`-th oldest archived frame (or `""` if
/// `QB_CAPTURE_TEXT_UTF8` was not set for that frame).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - If `dst_buf` is non-NULL, it must be writable for at least `dst_cap` bytes.
/// - If `out_len` is non-NULL, it must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_archive_read_text_utf8(
    handle: *const QbSession,
    index: u32,
    dst_buf: *mut u8,
    dst_cap: u32,
    out_len: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let Some(arch) = session.archive() else {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "FrameArchive is disabled".to_string(),
            ));
        };
        let Some(frame) = arch.get(index as usize) else {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("Archive index {index} out of range (len={})", arch.len()),
            ));
        };
        let text = frame.text_utf8.as_deref().unwrap_or("");
        unsafe { copy_utf8_to_c_buf(text, dst_buf, dst_cap, out_len) }
    })
}

/// Exports all archived frames to `dir_path_utf8` (`manifest.json`, `audio.wav`, `frames/frame_<NNNNNNNN>.png`, `frames/frame_<NNNNNNNN>.txt`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `dir_path_utf8` must be a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn qb_archive_export_dir(
    handle: *const QbSession,
    dir_path_utf8: *const c_char,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || dir_path_utf8.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and dir_path_utf8 must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised `dir_path_utf8` is a valid NUL-terminated C string.
        let dir_str = unsafe { CStr::from_ptr(dir_path_utf8) }
            .to_str()
            .map_err(|e| {
                (
                    QbStatus::QB_ERR_UTF8,
                    format!("dir_path_utf8 is not valid UTF-8: {e}"),
                )
            })?;
        if dir_str.trim().is_empty() {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                "dir_path_utf8 must not be empty".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let Some(arch) = session.archive() else {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "FrameArchive is disabled".to_string(),
            ));
        };
        arch.export_to_dir(Path::new(dir_str)).map_err(|e| {
            let status = classify_anyhow_error(&e, QbStatus::QB_ERR_IO);
            (status, format!("{e:#}"))
        })?;
        Ok(())
    })
}
