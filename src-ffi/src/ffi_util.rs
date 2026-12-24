// SPDX-License-Identifier: GPL-2.0-or-later

use crate::lifecycle::QbSession;
use crate::types::QbStatus;
use qutebee_core::emu_api::FrameOutput;
use qutebee_debug::DebugSession;
use std::ffi::CStr;
use std::os::raw::c_char;

/// Validates `handle` is non-NULL and returns a shared reference to the inner `DebugSession`.
///
/// # Safety
/// Caller must uphold the `QbSession` lifetime and shared-access invariants.
#[inline]
pub(crate) unsafe fn session_ref<'a>(
    handle: *const QbSession,
) -> Result<&'a DebugSession, (QbStatus, String)> {
    if handle.is_null() {
        return Err((
            QbStatus::QB_ERR_NULL_PTR,
            "handle must not be NULL".to_string(),
        ));
    }
    Ok(unsafe { &(*handle).inner })
}

/// Validates `handle` is non-NULL and returns an exclusive reference to the inner `DebugSession`.
///
/// # Safety
/// Caller must uphold the `QbSession` lifetime and exclusive-access invariants.
#[inline]
pub(crate) unsafe fn session_mut<'a>(
    handle: *mut QbSession,
) -> Result<&'a mut DebugSession, (QbStatus, String)> {
    if handle.is_null() {
        return Err((
            QbStatus::QB_ERR_NULL_PTR,
            "handle must not be NULL".to_string(),
        ));
    }
    Ok(unsafe { &mut (*handle).inner })
}

/// Converts a required non-NULL, non-empty UTF-8 C string pointer into `&str`.
///
/// # Safety
/// `ptr`, when non-NULL, must point to a valid NUL-terminated C string.
pub(crate) unsafe fn c_str_non_empty<'a>(
    ptr: *const c_char,
    label: &str,
) -> Result<&'a str, (QbStatus, String)> {
    if ptr.is_null() {
        return Err((
            QbStatus::QB_ERR_NULL_PTR,
            format!("{label} must not be NULL"),
        ));
    }
    let s = unsafe { CStr::from_ptr(ptr) }.to_str().map_err(|e| {
        (
            QbStatus::QB_ERR_UTF8,
            format!("{label} is not valid UTF-8: {e}"),
        )
    })?;
    if s.trim().is_empty() {
        return Err((
            QbStatus::QB_ERR_INVALID_ARG,
            format!("{label} must not be empty"),
        ));
    }
    Ok(s)
}

/// Looks up an archived frame by index, distinguishing disabled archive (`QB_ERR_INVALID_STATE`)
/// from out-of-range index (`QB_ERR_INVALID_ARG`).
pub(crate) fn archived_frame(
    session: &DebugSession,
    index: u32,
) -> Result<&FrameOutput, (QbStatus, String)> {
    let arch = session.archive().ok_or_else(|| {
        (
            QbStatus::QB_ERR_INVALID_STATE,
            "FrameArchive is disabled".to_string(),
        )
    })?;
    arch.get(index as usize).ok_or_else(|| {
        (
            QbStatus::QB_ERR_INVALID_ARG,
            format!("Archive index {index} out of range (len={})", arch.len()),
        )
    })
}
