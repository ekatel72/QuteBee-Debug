// SPDX-License-Identifier: GPL-2.0-or-later

use crate::types::QbStatus;
use std::cell::RefCell;
use std::ffi::CString;
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};

thread_local! {
    static LAST_ERROR: RefCell<Option<CString>> = const { RefCell::new(None) };
}

/// Returns a pointer to the thread-local UTF-8 NUL-terminated error message from the last
/// failed FFI call on the calling thread (or `""` if the last call succeeded).
///
/// The returned pointer remains valid until the next `qutebee-ffi` call on the same thread.
#[no_mangle]
pub extern "C" fn qb_last_error_message() -> *const c_char {
    LAST_ERROR
        .try_with(|cell| cell.borrow().as_ref().map_or(c"".as_ptr(), |s| s.as_ptr()))
        .unwrap_or(c"".as_ptr())
}

/// Clears the thread-local error message on the calling thread.
#[no_mangle]
pub extern "C" fn qb_clear_last_error() {
    clear_last_error();
}

/// Copies the thread-local error message (UTF-8 + NUL terminator) into a caller-supplied buffer.
///
/// - If `out_len` is non-NULL, writes the UTF-8 byte length excluding the trailing NUL.
/// - If `dst` is NULL and `dst_cap == 0`, acts as a length query and returns `QB_OK` (requires non-NULL `out_len`).
/// - If `dst_cap < len + 1`, writes `len` (UTF-8 byte length excluding the trailing NUL; allocate
///   at least `len + 1` bytes) to `out_len` (if non-NULL) and returns `QB_ERR_BUFFER_TOO_SMALL`
///   without clearing the stored error message.
///
/// # Safety
/// - If `dst` is non-NULL, it must point to writable memory of at least `dst_cap` bytes.
/// - If `out_len` is non-NULL, it must be valid, properly aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_last_error_copy(
    dst: *mut u8,
    dst_cap: u32,
    out_len: *mut u32,
) -> QbStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let bytes: Vec<u8> = LAST_ERROR
            .try_with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|s| s.as_bytes().to_vec())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let len_u32 = u32::try_from(bytes.len()).unwrap_or(u32::MAX);

        if !out_len.is_null() {
            // SAFETY: caller promised `out_len` is valid for writes.
            unsafe {
                *out_len = len_u32;
            }
        }

        if dst.is_null() {
            if dst_cap == 0 && !out_len.is_null() {
                return QbStatus::QB_OK;
            }
            return QbStatus::QB_ERR_NULL_PTR;
        }

        let needed = bytes.len().saturating_add(1);
        if (dst_cap as usize) < needed {
            return QbStatus::QB_ERR_BUFFER_TOO_SMALL;
        }

        // SAFETY: caller promised `dst` is valid for writes of `dst_cap` bytes and `dst_cap >= needed`.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            *dst.add(bytes.len()) = 0;
        }
        QbStatus::QB_OK
    }));

    match result {
        Ok(status) => status,
        Err(payload) => {
            let msg = extract_panic_message(payload);
            set_last_error(format!("Rust panic across FFI boundary: {msg}"));
            QbStatus::QB_ERR_INTERNAL_PANIC
        }
    }
}

/// Executes an FFI body inside a panic-safe boundary, mapping Rust errors and panics
/// into `QbStatus` + thread-local `qb_last_error_message()`.
pub(crate) fn ffi_guard<F>(f: F) -> QbStatus
where
    F: FnOnce() -> Result<(), (QbStatus, String)>,
{
    clear_last_error();
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => QbStatus::QB_OK,
        Ok(Err((code, msg))) => {
            set_last_error(msg);
            code
        }
        Err(payload) => {
            let msg = extract_panic_message(payload);
            set_last_error(format!("Rust panic across FFI boundary: {msg}"));
            QbStatus::QB_ERR_INTERNAL_PANIC
        }
    }
}

/// Classifies an `anyhow::Error` chain into `QB_ERR_IO` vs a fallback status (e.g. `QB_ERR_CONFIG`).
pub(crate) fn classify_anyhow_error(err: &anyhow::Error, fallback: QbStatus) -> QbStatus {
    for cause in err.chain() {
        if cause.is::<std::io::Error>() {
            return QbStatus::QB_ERR_IO;
        }
    }
    let text = format!("{err:#}");
    if text.contains("not found") || text.contains("No such file") {
        return QbStatus::QB_ERR_IO;
    }
    fallback
}

pub(crate) fn clear_last_error() {
    let _ = LAST_ERROR.try_with(|cell| {
        if cell.borrow().is_some() {
            *cell.borrow_mut() = None;
        }
    });
}

pub(crate) fn set_last_error(msg: impl AsRef<str>) {
    // Strip interior NUL bytes so CString::new never fails.
    let sanitized = msg.as_ref().replace('\0', " ");
    let cstr = CString::new(sanitized).unwrap_or_else(|_| CString::new("FFI error").unwrap());
    let _ = LAST_ERROR.try_with(|cell| {
        *cell.borrow_mut() = Some(cstr);
    });
}

fn extract_panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}
