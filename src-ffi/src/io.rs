// SPDX-License-Identifier: GPL-2.0-or-later

use crate::error::{classify_anyhow_error, ffi_guard};
use crate::lifecycle::QbSession;
use crate::types::{QbStatus, QB_AUDIO_SAMPLE_RATE};
use qutebee_debug::FrameBuffer;
use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::Path;

/// Copies a Rust UTF-8 string (+ NUL terminator) into a caller-supplied C buffer using the
/// standard two-phase length query / buffer-too-small protocol.
pub(crate) unsafe fn copy_utf8_to_c_buf(
    text: &str,
    dst: *mut u8,
    dst_cap: u32,
    out_len: *mut u32,
) -> Result<(), (QbStatus, String)> {
    let bytes = text.as_bytes();
    let len_u32 = u32::try_from(bytes.len()).map_err(|_| {
        (
            QbStatus::QB_ERR_INVALID_STATE,
            "UTF-8 text exceeds u32 length".to_string(),
        )
    })?;

    if !out_len.is_null() {
        // SAFETY: caller promised `out_len` is valid for writes.
        unsafe {
            *out_len = len_u32;
        }
    }

    if dst.is_null() {
        if dst_cap == 0 && !out_len.is_null() {
            return Ok(());
        }
        return Err((
            QbStatus::QB_ERR_NULL_PTR,
            "dst must not be NULL unless dst_cap == 0 with non-NULL out_len".to_string(),
        ));
    }

    let needed = bytes.len().saturating_add(1);
    if (dst_cap as usize) < needed {
        return Err((
            QbStatus::QB_ERR_BUFFER_TOO_SMALL,
            format!("Buffer too small: need {needed} bytes (including NUL), got {dst_cap}"),
        ));
    }

    // SAFETY: caller promised `dst` is writable for `dst_cap >= needed` bytes.
    unsafe {
        if !bytes.is_empty() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        }
        *dst.add(bytes.len()) = 0;
    }
    Ok(())
}

pub(crate) unsafe fn write_borrowed_framebuffer(
    fb: &FrameBuffer,
    out_ptr: *mut *const u32,
    out_width: *mut u32,
    out_height: *mut u32,
    out_stride_bytes: *mut u32,
) -> Result<(), (QbStatus, String)> {
    if out_ptr.is_null() {
        return Err((
            QbStatus::QB_ERR_NULL_PTR,
            "out_ptr must not be NULL".to_string(),
        ));
    }

    let (ptr, w, h, stride) = if fb.pixels.is_empty() || fb.width == 0 || fb.height == 0 {
        (std::ptr::null(), 0u32, 0u32, 0u32)
    } else {
        (fb.pixels.as_ptr(), fb.width, fb.height, fb.stride as u32)
    };

    // SAFETY: caller promised non-NULL output pointers are valid for writes.
    unsafe {
        *out_ptr = ptr;
        if !out_width.is_null() {
            *out_width = w;
        }
        if !out_height.is_null() {
            *out_height = h;
        }
        if !out_stride_bytes.is_null() {
            *out_stride_bytes = stride;
        }
    }
    Ok(())
}

pub(crate) unsafe fn write_borrowed_audio(
    samples: &[f32],
    out_ptr: *mut *const f32,
    out_sample_count: *mut u32,
    out_sample_rate: *mut u32,
) -> Result<(), (QbStatus, String)> {
    if out_ptr.is_null() {
        return Err((
            QbStatus::QB_ERR_NULL_PTR,
            "out_ptr must not be NULL".to_string(),
        ));
    }
    let count = u32::try_from(samples.len()).map_err(|_| {
        (
            QbStatus::QB_ERR_INVALID_STATE,
            "Audio buffer length exceeds u32".to_string(),
        )
    })?;
    let ptr = if samples.is_empty() {
        std::ptr::null()
    } else {
        samples.as_ptr()
    };

    // SAFETY: caller promised non-NULL output pointers are valid for writes.
    unsafe {
        *out_ptr = ptr;
        if !out_sample_count.is_null() {
            *out_sample_count = count;
        }
        if !out_sample_rate.is_null() {
            *out_sample_rate = QB_AUDIO_SAMPLE_RATE;
        }
    }
    Ok(())
}

// --- Input API ---

/// Queues a deterministic PC-98 7-bit keyboard event (`scan_code_7bit` in `0x00..=0x7F`).
///
/// - `pressed`: non-zero for key down (make), `0` for key up (break).
/// - `fire_cycle`: `0` to dispatch immediately at the start of the next execution step,
///   or an absolute CPU cycle threshold for cycle-accurate injection.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call (passing NULL returns `QB_ERR_NULL_PTR`).
#[no_mangle]
pub unsafe extern "C" fn qb_push_key(
    handle: *mut QbSession,
    scan_code_7bit: u8,
    pressed: u8,
    fire_cycle: u64,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        if scan_code_7bit > 0x7F {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("scan_code_7bit must be in 0x00..=0x7F, got 0x{scan_code_7bit:02X}"),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        if fire_cycle == 0 {
            session.push_key(scan_code_7bit, pressed != 0);
        } else {
            session.push_key_at_cycle(scan_code_7bit, pressed != 0, fire_cycle);
        }
        Ok(())
    })
}

/// Queues a relative PC-98 bus-mouse movement event (`dx`, `dy`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call (passing NULL returns `QB_ERR_NULL_PTR`).
#[no_mangle]
pub unsafe extern "C" fn qb_push_mouse_move(handle: *mut QbSession, dx: i32, dy: i32) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session.push_mouse_move(dx, dy);
        Ok(())
    })
}

/// Queues a PC-98 bus-mouse button event (`left != 0` for left button, `0` for right button).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call (passing NULL returns `QB_ERR_NULL_PTR`).
#[no_mangle]
pub unsafe extern "C" fn qb_push_mouse_button(
    handle: *mut QbSession,
    left: u8,
    pressed: u8,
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
        session.push_mouse_button(left != 0, pressed != 0);
        Ok(())
    })
}

/// Discards all queued keyboard/mouse input events that have not been dispatched yet.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call (passing NULL returns `QB_ERR_NULL_PTR`).
#[no_mangle]
pub unsafe extern "C" fn qb_clear_pending_inputs(handle: *mut QbSession) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session.clear_pending_inputs();
        Ok(())
    })
}

// --- Floppy Disk API ---

/// Loads a floppy disk image from `path_utf8` and inserts it into `drive` (`0` or `1`).
/// When the session was opened with `disk_readonly = true`, host files are never modified.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - `path_utf8` must be a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn qb_insert_floppy_file(
    handle: *mut QbSession,
    drive: u32,
    path_utf8: *const c_char,
    write_protected: u8,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || path_utf8.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and path_utf8 must not be NULL".to_string(),
            ));
        }
        if drive >= 2 {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("drive must be 0 or 1, got {drive}"),
            ));
        }
        // SAFETY: caller promised `path_utf8` is a valid NUL-terminated C string.
        let path_str = unsafe { CStr::from_ptr(path_utf8) }.to_str().map_err(|e| {
            (
                QbStatus::QB_ERR_UTF8,
                format!("path_utf8 is not valid UTF-8: {e}"),
            )
        })?;
        if path_str.trim().is_empty() {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                "path_utf8 must not be empty".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session
            .insert_floppy_file(drive as usize, Path::new(path_str), write_protected != 0)
            .map_err(|e| {
                let status = classify_anyhow_error(&e, QbStatus::QB_ERR_INVALID_ARG);
                (status, format!("{e:#}"))
            })?;
        Ok(())
    })
}

/// Inserts an in-memory floppy disk image byte slice into `drive` (`0` or `1`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - `data` must point to at least `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn qb_insert_floppy_bytes(
    handle: *mut QbSession,
    drive: u32,
    data: *const u8,
    len: usize,
    write_protected: u8,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || data.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and data must not be NULL".to_string(),
            ));
        }
        if drive >= 2 {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("drive must be 0 or 1, got {drive}"),
            ));
        }
        if len == 0 {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                "floppy image data length must be > 0".to_string(),
            ));
        }
        // SAFETY: caller promised `data` points to `len` readable bytes.
        let slice = unsafe { std::slice::from_raw_parts(data, len) };
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session
            .insert_floppy_bytes(drive as usize, slice, None, write_protected != 0)
            .map_err(|e| (QbStatus::QB_ERR_INVALID_ARG, format!("{e:#}")))?;
        Ok(())
    })
}

/// Ejects the floppy disk from `drive` (`0` or `1`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_eject_floppy(handle: *mut QbSession, drive: u32) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        if drive >= 2 {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("drive must be 0 or 1, got {drive}"),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session
            .eject_floppy(drive as usize)
            .map_err(|e| (QbStatus::QB_ERR_INVALID_STATE, format!("{e:#}")))?;
        Ok(())
    })
}

/// Updates the hardware write-protect tab state for floppy `drive` (`0` or `1`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_set_floppy_write_protected(
    handle: *mut QbSession,
    drive: u32,
    write_protected: u8,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        if drive >= 2 {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("drive must be 0 or 1, got {drive}"),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session
            .set_floppy_write_protected(drive as usize, write_protected != 0)
            .map_err(|e| (QbStatus::QB_ERR_INVALID_STATE, format!("{e:#}")))?;
        Ok(())
    })
}

// --- Zero-Copy Output & Text API ---

/// Borrows the last executed frame's ARGB8888 (`0xFF_RR_GG_BB` `u32`) pixel buffer without copying.
///
/// - The borrowed pointer remains valid until the next mutating call (`qb_step_*`, `qb_session_reset`,
///   `qb_session_reload_clean`, `qb_session_destroy`).
/// - Returns `QB_ERR_INVALID_STATE` if no frame has been executed since creation/reset.
/// - If the last frame ran with `QB_CAPTURE_SKIP_RENDER`, succeeds with `*out_ptr = NULL` and
///   `width = height = stride_bytes = 0`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `out_ptr` must be non-NULL, aligned, and writable. Optional output pointers (`out_width`,
///   `out_height`, `out_stride_bytes`) must be aligned and writable when non-NULL.
#[no_mangle]
pub unsafe extern "C" fn qb_borrow_framebuffer(
    handle: *const QbSession,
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
        let Some(frame) = session.last_frame() else {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "No frame has been executed yet".to_string(),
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

/// Converts and copies the last executed frame's pixel buffer into tightly packed RGBA8888 bytes
/// (`[R, G, B, A]`, `width * height * 4` bytes).
///
/// - If `dst_buf` is NULL and `dst_cap == 0`, acts as a byte-length query (requires non-NULL `out_len`).
/// - Returns `QB_ERR_INVALID_STATE` if no frame has been executed or the last frame skipped rendering.
/// - Returns `QB_ERR_BUFFER_TOO_SMALL` if `dst_cap < width * height * 4` (writing needed bytes to `out_len`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - If `dst_buf` is non-NULL, it must be writable for at least `dst_cap` bytes.
/// - If `out_len` is non-NULL, it must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_copy_framebuffer_rgba(
    handle: *const QbSession,
    dst_buf: *mut u8,
    dst_cap: usize,
    out_len: *mut usize,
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
        let Some(frame) = session.last_frame() else {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "No frame has been executed yet".to_string(),
            ));
        };
        let fb = &frame.framebuffer;
        if fb.pixels.is_empty() || fb.width == 0 || fb.height == 0 {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "Last frame has no rendered framebuffer (skip_render was set)".to_string(),
            ));
        }

        let width = fb.width as usize;
        let height = fb.height as usize;
        let needed = width * height * 4;
        if !out_len.is_null() {
            // SAFETY: caller promised `out_len` is valid for writes.
            unsafe {
                *out_len = needed;
            }
        }
        if dst_buf.is_null() {
            if dst_cap == 0 && !out_len.is_null() {
                return Ok(());
            }
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "dst_buf must not be NULL unless dst_cap == 0 with non-NULL out_len".to_string(),
            ));
        }
        if dst_cap < needed {
            return Err((
                QbStatus::QB_ERR_BUFFER_TOO_SMALL,
                format!(
                    "Buffer too small for RGBA framebuffer: need {needed} bytes, got {dst_cap}"
                ),
            ));
        }

        let stride_words = (fb.stride / 4).max(width);
        // SAFETY: caller promised `dst_buf` is writable for `dst_cap >= needed` bytes.
        let dst = unsafe { std::slice::from_raw_parts_mut(dst_buf, needed) };
        let mut out_off = 0usize;
        for y in 0..height {
            let row = &fb.pixels[y * stride_words..y * stride_words + width];
            for &argb in row {
                dst[out_off] = ((argb >> 16) & 0xFF) as u8;
                dst[out_off + 1] = ((argb >> 8) & 0xFF) as u8;
                dst[out_off + 2] = (argb & 0xFF) as u8;
                dst[out_off + 3] = 0xFF;
                out_off += 4;
            }
        }
        Ok(())
    })
}

/// Borrows the last executed frame's stereo interleaved `f32` audio samples (`[L0, R0, L1, R1, ...]`)
/// at `48000` Hz without copying.
///
/// - `out_sample_count`: total number of `f32` values (`stereo_frames * 2`).
/// - The borrowed pointer remains valid until the next mutating call on `handle`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `out_ptr` must be non-NULL, aligned, and writable. Optional output pointers
///   (`out_sample_count`, `out_sample_rate`) must be aligned and writable when non-NULL.
#[no_mangle]
pub unsafe extern "C" fn qb_borrow_audio_f32(
    handle: *const QbSession,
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
        let Some(frame) = session.last_frame() else {
            return Err((
                QbStatus::QB_ERR_INVALID_STATE,
                "No frame has been executed yet".to_string(),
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

/// Reads the current PC-9801 text screen as UTF-8 (`\n`-separated rows, NUL-terminated).
///
/// - `include_when_display_off`: when non-zero, decodes TVRAM even if Master GDC display is off.
/// - `dst_buf` / `dst_cap` / `out_len`: follows the standard two-phase length query /
///   `QB_ERR_BUFFER_TOO_SMALL` protocol (`*out_len` receives byte length excluding NUL).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - If `dst_buf` is non-NULL, it must be writable for at least `dst_cap` bytes.
/// - If `out_len` is non-NULL, it must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_read_text_screen_utf8(
    handle: *const QbSession,
    include_when_display_off: u8,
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
        let text = if include_when_display_off != 0 {
            session.read_text_screen_lines(true).join("\n")
        } else {
            session.read_text_screen_utf8()
        };
        unsafe { copy_utf8_to_c_buf(&text, dst_buf, dst_cap, out_len) }
    })
}
