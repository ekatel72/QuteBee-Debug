// SPDX-License-Identifier: GPL-2.0-or-later

use crate::error::ffi_guard;
use crate::lifecycle::QbSession;
use crate::types::{
    QbBreakpointInfo, QbBreakpointSpec, QbStatus, QbTraceDmaEntry, QbTraceExecEntry,
    QbTraceIntEntry, QbTraceIoEntry, QbTraceStats, QB_TRACE_ALL,
};

// --- Breakpoint / Watchpoint Management API ---

/// Registers a new breakpoint or watchpoint and writes its assigned non-zero ID to `out_id`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - `spec` must be non-NULL, aligned, and readable.
/// - `out_id` must be non-NULL, aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_bp_add(
    handle: *mut QbSession,
    spec: *const QbBreakpointSpec,
    out_id: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || spec.is_null() || out_id.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle, spec, and out_id must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised readable `spec` and exclusive access to `handle`.
        let raw_spec = unsafe { *spec };
        let kind = raw_spec.to_debug_kind()?;
        let session = unsafe { &mut (*handle).inner };
        let id = session.breakpoints_mut().add(
            kind,
            raw_spec.enabled != 0,
            raw_spec.temporary != 0,
            raw_spec.ignore_count,
        );
        // SAFETY: caller promised writable `out_id`.
        unsafe {
            *out_id = id;
        }
        Ok(())
    })
}

/// Removes a registered breakpoint or watchpoint by `bp_id`.
/// Returns `QB_ERR_INVALID_ARG` if `bp_id` does not exist.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_bp_remove(handle: *mut QbSession, bp_id: u32) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        if !session.breakpoints_mut().remove(bp_id) {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("Breakpoint ID {bp_id} not found"),
            ));
        }
        Ok(())
    })
}

/// Enables (`enabled != 0`) or disables (`enabled == 0`) breakpoint `bp_id`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_bp_set_enabled(
    handle: *mut QbSession,
    bp_id: u32,
    enabled: u8,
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
        if !session.breakpoints_mut().set_enabled(bp_id, enabled != 0) {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("Breakpoint ID {bp_id} not found"),
            ));
        }
        Ok(())
    })
}

/// Removes all registered breakpoints and watchpoints.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_bp_clear_all(handle: *mut QbSession) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session.breakpoints_mut().clear_all();
        Ok(())
    })
}

/// Lists all registered user breakpoints.
///
/// - If `out_items` is NULL and `max_items == 0`, acts as a count query writing total count to `*out_count`.
/// - Otherwise copies up to `max_items` entries into `out_items` and writes the copied count to `*out_count`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - When `max_items > 0`, `out_items` must point to at least `max_items` writable `QbBreakpointInfo` slots.
/// - `out_count` must be non-NULL, aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_bp_list(
    handle: *const QbSession,
    out_items: *mut QbBreakpointInfo,
    max_items: u32,
    out_count: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || out_count.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and out_count must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let items = session.breakpoints().list();
        if out_items.is_null() {
            if max_items == 0 {
                // SAFETY: caller promised writable `out_count`.
                unsafe {
                    *out_count = items.len() as u32;
                }
                return Ok(());
            }
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "out_items must not be NULL when max_items > 0".to_string(),
            ));
        }
        let n = items.len().min(max_items as usize);
        // SAFETY: caller promised `out_items` has room for `max_items >= n` entries.
        unsafe {
            for (i, bp) in items.into_iter().take(n).enumerate() {
                *out_items.add(i) = QbBreakpointInfo::from_debug(bp);
            }
            *out_count = n as u32;
        }
        Ok(())
    })
}

// --- Ring-Buffer Trace API ---

/// Configures execution trace categories (`trace_flags` bitmask of `QB_TRACE_*`) and per-category
/// ring-buffer capacity (`0` disables tracing).
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_trace_configure(
    handle: *mut QbSession,
    trace_flags: u32,
    capacity: u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        let unknown = trace_flags & !QB_TRACE_ALL;
        if unknown != 0 {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!("Unknown trace_flags bits set: 0x{unknown:08X}"),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session
            .trace_mut()
            .configure(trace_flags, capacity as usize);
        Ok(())
    })
}

/// Clears all buffered trace entries and resets dropped counters without changing configuration.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn qb_trace_clear(handle: *mut QbSession) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller owns exclusive mutable access to valid `QbSession`.
        let session = unsafe { &mut (*handle).inner };
        session.trace_mut().clear();
        Ok(())
    })
}

/// Writes current trace buffer configuration, occupancy, and drop counters into `out_stats`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `out_stats` must be non-NULL, aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_trace_stats(
    handle: *const QbSession,
    out_stats: *mut QbTraceStats,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || out_stats.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and out_stats must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to `handle` and writable `out_stats`.
        let session = unsafe { &(*handle).inner };
        let stats = QbTraceStats::from(session.trace().stats());
        unsafe {
            *out_stats = stats;
        }
        Ok(())
    })
}

/// Drains up to `max_entries` instruction execution trace entries into `out_entries`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - When `max_entries > 0`, `out_entries` must point to at least `max_entries` writable slots.
/// - `out_count` must be non-NULL, aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_drain_trace_exec(
    handle: *mut QbSession,
    out_entries: *mut QbTraceExecEntry,
    max_entries: u32,
    out_count: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || out_count.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and out_count must not be NULL".to_string(),
            ));
        }
        if max_entries == 0 {
            unsafe {
                *out_count = 0;
            }
            return Ok(());
        }
        if out_entries.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "out_entries must not be NULL when max_entries > 0".to_string(),
            ));
        }
        let session = unsafe { &mut (*handle).inner };
        let drained = session.trace_mut().drain_exec(max_entries as usize);
        unsafe {
            for (i, item) in drained.iter().copied().enumerate() {
                *out_entries.add(i) = QbTraceExecEntry::from(item);
            }
            *out_count = drained.len() as u32;
        }
        Ok(())
    })
}

/// Drains up to `max_entries` I/O port trace entries into `out_entries`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - When `max_entries > 0`, `out_entries` must point to at least `max_entries` writable slots.
/// - `out_count` must be non-NULL, aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_drain_trace_io(
    handle: *mut QbSession,
    out_entries: *mut QbTraceIoEntry,
    max_entries: u32,
    out_count: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || out_count.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and out_count must not be NULL".to_string(),
            ));
        }
        if max_entries == 0 {
            unsafe {
                *out_count = 0;
            }
            return Ok(());
        }
        if out_entries.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "out_entries must not be NULL when max_entries > 0".to_string(),
            ));
        }
        let session = unsafe { &mut (*handle).inner };
        let drained = session.trace_mut().drain_io(max_entries as usize);
        unsafe {
            for (i, item) in drained.iter().copied().enumerate() {
                *out_entries.add(i) = QbTraceIoEntry::from(item);
            }
            *out_count = drained.len() as u32;
        }
        Ok(())
    })
}

/// Drains up to `max_entries` software INT / hardware IRQ trace entries into `out_entries`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - When `max_entries > 0`, `out_entries` must point to at least `max_entries` writable slots.
/// - `out_count` must be non-NULL, aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_drain_trace_int(
    handle: *mut QbSession,
    out_entries: *mut QbTraceIntEntry,
    max_entries: u32,
    out_count: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || out_count.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and out_count must not be NULL".to_string(),
            ));
        }
        if max_entries == 0 {
            unsafe {
                *out_count = 0;
            }
            return Ok(());
        }
        if out_entries.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "out_entries must not be NULL when max_entries > 0".to_string(),
            ));
        }
        let session = unsafe { &mut (*handle).inner };
        let drained = session.trace_mut().drain_int(max_entries as usize);
        unsafe {
            for (i, item) in drained.iter().copied().enumerate() {
                *out_entries.add(i) = QbTraceIntEntry::from(item);
            }
            *out_count = drained.len() as u32;
        }
        Ok(())
    })
}

/// Drains up to `max_entries` 8237A DMA transfer trace entries into `out_entries`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - When `max_entries > 0`, `out_entries` must point to at least `max_entries` writable slots.
/// - `out_count` must be non-NULL, aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_drain_trace_dma(
    handle: *mut QbSession,
    out_entries: *mut QbTraceDmaEntry,
    max_entries: u32,
    out_count: *mut u32,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || out_count.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and out_count must not be NULL".to_string(),
            ));
        }
        if max_entries == 0 {
            unsafe {
                *out_count = 0;
            }
            return Ok(());
        }
        if out_entries.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "out_entries must not be NULL when max_entries > 0".to_string(),
            ));
        }
        let session = unsafe { &mut (*handle).inner };
        let drained = session.trace_mut().drain_dma(max_entries as usize);
        unsafe {
            for (i, item) in drained.iter().copied().enumerate() {
                *out_entries.add(i) = QbTraceDmaEntry::from(item);
            }
            *out_count = drained.len() as u32;
        }
        Ok(())
    })
}
