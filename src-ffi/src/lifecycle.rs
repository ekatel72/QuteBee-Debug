// SPDX-License-Identifier: GPL-2.0-or-later

use crate::error::{classify_anyhow_error, ffi_guard};
use crate::types::{reset_kind_from_c, QbSessionOptions, QbStatus};
use qutebee_debug::{DebugSession, DebugSessionOptions};
use std::ffi::CStr;
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

/// Opaque session handle owning a `qutebee_debug::DebugSession`.
pub struct QbSession {
    pub(crate) inner: DebugSession,
}

/// Populates `out_opts` with the default `QbSessionOptions` (including `struct_size`).
///
/// # Safety
/// - If `out_opts` is non-NULL, it must be valid, properly aligned, and writable
///   (passing NULL returns `QB_ERR_NULL_PTR`).
#[no_mangle]
pub unsafe extern "C" fn qb_session_options_default(out_opts: *mut QbSessionOptions) -> QbStatus {
    ffi_guard(|| {
        if out_opts.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "out_opts must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised `out_opts` is valid for writes.
        unsafe {
            *out_opts = QbSessionOptions::default();
        }
        Ok(())
    })
}

/// Creates a new headless `QbSession` by loading `config.toml` at `config_path_utf8`.
///
/// - `opts` may be NULL to use default options (`disk_readonly = true`, HostLocal RTC).
/// - On failure, `*out_handle` is set to NULL (when `out_handle` is non-NULL).
///
/// # Safety
/// - If `config_path_utf8` is non-NULL, it must point to a valid NUL-terminated C string.
/// - If `opts` is non-NULL, it must point to a valid, properly aligned `QbSessionOptions`.
/// - If `out_handle` is non-NULL, it must be valid, properly aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_session_create_from_config(
    config_path_utf8: *const c_char,
    opts: *const QbSessionOptions,
    out_handle: *mut *mut QbSession,
) -> QbStatus {
    ffi_guard(|| {
        if out_handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "out_handle must not be NULL".to_string(),
            ));
        }
        // Ensure output handle is deterministically NULL on any error path.
        // SAFETY: caller promised `out_handle` is valid for writes.
        unsafe {
            *out_handle = std::ptr::null_mut();
        }

        if config_path_utf8.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "config_path_utf8 must not be NULL".to_string(),
            ));
        }

        // SAFETY: caller promised `config_path_utf8` is a valid NUL-terminated C string.
        let path_str = unsafe { CStr::from_ptr(config_path_utf8) }
            .to_str()
            .map_err(|e| {
                (
                    QbStatus::QB_ERR_UTF8,
                    format!("config_path_utf8 is not valid UTF-8: {e}"),
                )
            })?;

        if path_str.trim().is_empty() {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                "config_path_utf8 must not be empty".to_string(),
            ));
        }

        let debug_opts = if opts.is_null() {
            DebugSessionOptions::default()
        } else {
            // SAFETY: caller promised `opts` is valid for reads.
            let raw_opts = unsafe { *opts };
            raw_opts.to_debug_options()?
        };

        let session = DebugSession::from_config(Path::new(path_str), debug_opts).map_err(|e| {
            let status = classify_anyhow_error(&e, QbStatus::QB_ERR_CONFIG);
            (status, format!("{e:#}"))
        })?;

        let boxed = Box::new(QbSession { inner: session });
        // SAFETY: `out_handle` was validated non-NULL above.
        unsafe {
            *out_handle = Box::into_raw(boxed);
        }
        Ok(())
    })
}

/// Resets the emulated PC-9801 machine (`QB_RESET_SOFT = 0` or `QB_RESET_HARD = 1`).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call (passing NULL returns `QB_ERR_NULL_PTR`).
#[no_mangle]
pub unsafe extern "C" fn qb_session_reset(handle: *mut QbSession, reset_kind: u32) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        let kind = reset_kind_from_c(reset_kind)?;
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session
            .reset(kind)
            .map_err(|e| (QbStatus::QB_ERR_INVALID_STATE, format!("{e:#}")))?;
        Ok(())
    })
}

/// Re-initializes the entire machine from the initial config (also discarding in-memory
/// FDD/HDD CoW writes for clean deterministic replay).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call (passing NULL returns `QB_ERR_NULL_PTR`).
#[no_mangle]
pub unsafe extern "C" fn qb_session_reload_clean(handle: *mut QbSession) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session
            .reload_clean()
            .map_err(|e| (QbStatus::QB_ERR_INVALID_STATE, format!("{e:#}")))?;
        Ok(())
    })
}

/// Destroys a `QbSession` created by `qb_session_create_from_config`.
/// Passing NULL is a safe no-op.
///
/// # Safety
/// - `handle` must be either NULL or a pointer previously returned by
///   `qb_session_create_from_config` that has not already been destroyed.
/// - `handle` must not be accessed concurrently or after this call returns.
#[no_mangle]
pub unsafe extern "C" fn qb_session_destroy(handle: *mut QbSession) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` was created via `Box::into_raw` and is not used after destroy.
        let boxed = unsafe { Box::from_raw(handle) };
        drop(boxed);
    }));
}
