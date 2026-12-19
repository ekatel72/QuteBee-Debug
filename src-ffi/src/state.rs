// SPDX-License-Identifier: GPL-2.0-or-later

use crate::error::ffi_guard;
use crate::io::copy_utf8_to_c_buf;
use crate::lifecycle::QbSession;
use crate::types::{QbStatus, QB_GRAM_PLANE_SIZE, QB_TVRAM_SIZE};
use qutebee_core::emu_api::{CpuRegPatch, SystemSnapshot};

/// Copies the complete side-effect-free `SystemSnapshot` into `out_snapshot`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `out_snapshot` must be non-NULL, properly aligned, and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_snapshot(
    handle: *const QbSession,
    out_snapshot: *mut SystemSnapshot,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || out_snapshot.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and out_snapshot must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let snap = session.snapshot();
        // SAFETY: caller promised `out_snapshot` is aligned and writable.
        unsafe {
            *out_snapshot = snap;
        }
        Ok(())
    })
}

/// Applies a partial `CpuRegPatch` (masked by `CPU_PATCH_*`) to the emulated CPU, maintaining
/// 80286 hidden segment descriptor caches and flushing the prefetch queue when `CS` or `IP` changes.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - `patch` must be non-NULL, aligned, and readable.
#[no_mangle]
pub unsafe extern "C" fn qb_set_cpu_regs(
    handle: *mut QbSession,
    patch: *const CpuRegPatch,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || patch.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and patch must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised `patch` is readable and `handle` is exclusively valid.
        let patch_val = unsafe { *patch };
        let session = unsafe { &mut (*handle).inner };
        session
            .apply_cpu_patch(&patch_val)
            .map_err(|e| (QbStatus::QB_ERR_INVALID_ARG, format!("{e:#}")))?;
        Ok(())
    })
}

/// Reads `len` bytes from 24-bit physical address `addr24` into `dst` without bus side effects.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - When `len > 0`, `dst` must point to at least `len` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn qb_peek_phys(
    handle: *const QbSession,
    addr24: u32,
    dst: *mut u8,
    len: usize,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        if len == 0 {
            return Ok(());
        }
        if dst.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "dst must not be NULL when len > 0".to_string(),
            ));
        }
        // SAFETY: caller promised shared access to `handle` and `len` writable bytes at `dst`.
        let session = unsafe { &(*handle).inner };
        let out = unsafe { std::slice::from_raw_parts_mut(dst, len) };
        session.peek_phys(addr24, out);
        Ok(())
    })
}

/// Writes `len` bytes from `src` to 24-bit physical address `addr24` and flushes CPU prefetch queue.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - When `len > 0`, `src` must point to at least `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn qb_poke_phys(
    handle: *mut QbSession,
    addr24: u32,
    src: *const u8,
    len: usize,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        if len == 0 {
            return Ok(());
        }
        if src.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "src must not be NULL when len > 0".to_string(),
            ));
        }
        // SAFETY: caller promised exclusive access to `handle` and `len` readable bytes at `src`.
        let session = unsafe { &mut (*handle).inner };
        let data = unsafe { std::slice::from_raw_parts(src, len) };
        session.poke_phys(addr24, data);
        Ok(())
    })
}

/// Reads `len` bytes starting at real-mode `seg:off` into `dst` without bus side effects.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - When `len > 0`, `dst` must point to at least `len` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn qb_peek_seg_off(
    handle: *const QbSession,
    seg: u16,
    off: u16,
    dst: *mut u8,
    len: usize,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        if len == 0 {
            return Ok(());
        }
        if dst.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "dst must not be NULL when len > 0".to_string(),
            ));
        }
        // SAFETY: caller promised shared access to `handle` and `len` writable bytes at `dst`.
        let session = unsafe { &(*handle).inner };
        let out = unsafe { std::slice::from_raw_parts_mut(dst, len) };
        session.peek_seg_off(seg, off, out);
        Ok(())
    })
}

/// Writes `len` bytes from `src` starting at real-mode `seg:off` and flushes CPU prefetch queue.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`,
///   with exclusive access for the duration of this call.
/// - When `len > 0`, `src` must point to at least `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn qb_poke_seg_off(
    handle: *mut QbSession,
    seg: u16,
    off: u16,
    src: *const u8,
    len: usize,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle must not be NULL".to_string(),
            ));
        }
        if len == 0 {
            return Ok(());
        }
        if src.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "src must not be NULL when len > 0".to_string(),
            ));
        }
        // SAFETY: caller promised exclusive access to `handle` and `len` readable bytes at `src`.
        let session = unsafe { &mut (*handle).inner };
        let data = unsafe { std::slice::from_raw_parts(src, len) };
        session.poke_seg_off(seg, off, data);
        Ok(())
    })
}

/// Copies the full 16 KiB (`QB_TVRAM_SIZE = 0x4000`) PC-9801 text VRAM into `dst_16kb`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `dst_16kb` must point to at least `QB_TVRAM_SIZE` (16384) writable bytes.
#[no_mangle]
pub unsafe extern "C" fn qb_read_tvram(handle: *const QbSession, dst_16kb: *mut u8) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || dst_16kb.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and dst_16kb must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared access to `handle` and 16 KiB writable memory at `dst_16kb`.
        let session = unsafe { &(*handle).inner };
        let tvram = session.read_tvram();
        unsafe {
            std::ptr::copy_nonoverlapping(tvram.as_ptr(), dst_16kb, QB_TVRAM_SIZE);
        }
        Ok(())
    })
}

/// Copies a 32 KiB (`QB_GRAM_PLANE_SIZE = 0x8000`) PC-9801 graphics VRAM plane (`bank` 0..=1,
/// `plane` 0..=3) into `dst_32kb`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `dst_32kb` must point to at least `QB_GRAM_PLANE_SIZE` (32768) writable bytes.
#[no_mangle]
pub unsafe extern "C" fn qb_read_gram_plane(
    handle: *const QbSession,
    bank: u32,
    plane: u32,
    dst_32kb: *mut u8,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || dst_32kb.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle and dst_32kb must not be NULL".to_string(),
            ));
        }
        // SAFETY: caller promised shared access to `handle` and 32 KiB writable memory at `dst_32kb`.
        let session = unsafe { &(*handle).inner };
        let Some(data) = session.read_gram_plane(bank as usize, plane as usize) else {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!(
                    "Invalid GRAM bank={bank} or plane={plane} (expected bank 0..=1, plane 0..=3)"
                ),
            ));
        };
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst_32kb, QB_GRAM_PLANE_SIZE);
        }
        Ok(())
    })
}

/// Searches 24-bit physical memory `[start_phys, end_phys)` for `pattern` (with optional byte mask).
///
/// - `mask_opt`: optional pointer to `pattern_len` bytes (NULL for exact matching).
/// - `out_addrs`: receives up to `max_hits` matching physical start addresses.
/// - `out_hit_count`: receives the number of hits written to `out_addrs`.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - `pattern` must point to `pattern_len` readable bytes (and `mask_opt` likewise when non-NULL).
/// - When `max_hits > 0`, `out_addrs` must point to at least `max_hits` writable `uint32_t` elements.
/// - `out_hit_count` must be non-NULL, aligned, and writable.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn qb_search_memory(
    handle: *const QbSession,
    start_phys: u32,
    end_phys: u32,
    pattern: *const u8,
    mask_opt: *const u8,
    pattern_len: usize,
    out_addrs: *mut u32,
    max_hits: usize,
    out_hit_count: *mut usize,
) -> QbStatus {
    ffi_guard(|| {
        if handle.is_null() || pattern.is_null() || out_hit_count.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "handle, pattern, and out_hit_count must not be NULL".to_string(),
            ));
        }
        if pattern_len == 0 {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                "pattern_len must be > 0".to_string(),
            ));
        }
        if max_hits > 0 && out_addrs.is_null() {
            return Err((
                QbStatus::QB_ERR_NULL_PTR,
                "out_addrs must not be NULL when max_hits > 0".to_string(),
            ));
        }
        // SAFETY: caller promised readable pattern/mask slices and writable output buffers.
        let pat_slice = unsafe { std::slice::from_raw_parts(pattern, pattern_len) };
        let mask_slice = if mask_opt.is_null() {
            None
        } else {
            Some(unsafe { std::slice::from_raw_parts(mask_opt, pattern_len) })
        };
        let session = unsafe { &(*handle).inner };
        let hits = session
            .search_memory_phys(start_phys, end_phys, pat_slice, mask_slice, max_hits)
            .map_err(|e| (QbStatus::QB_ERR_INVALID_ARG, format!("{e:#}")))?;

        let written = hits.len().min(max_hits);
        unsafe {
            if written > 0 {
                std::ptr::copy_nonoverlapping(hits.as_ptr(), out_addrs, written);
            }
            *out_hit_count = written;
        }
        Ok(())
    })
}

/// Disassembles `count` 16-bit x86/286/V30 instructions starting at `seg:off` into UTF-8
/// newline-separated TSV lines (`<SEG>:<OFF>\t<HEX_BYTES>\t<TEXT>`), NUL-terminated.
///
/// Follows the standard two-phase length query / `QB_ERR_BUFFER_TOO_SMALL` protocol.
///
/// # Safety
/// - `handle` must be a valid, non-destroyed pointer returned by `qb_session_create_from_config`.
/// - If `dst_buf` is non-NULL, it must be writable for at least `dst_cap` bytes.
/// - If `out_len` is non-NULL, it must be aligned and writable.
#[no_mangle]
pub unsafe extern "C" fn qb_disassemble(
    handle: *const QbSession,
    seg: u16,
    off: u16,
    count: u32,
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
        let count_usize = count as usize;
        if count_usize > qutebee_debug::disasm::MAX_DISASM_COUNT {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!(
                    "disassemble count {count_usize} exceeds max {}",
                    qutebee_debug::disasm::MAX_DISASM_COUNT
                ),
            ));
        }
        // SAFETY: caller promised shared read access to valid `QbSession`.
        let session = unsafe { &(*handle).inner };
        let lines = session.disassemble(seg, off, count_usize);
        let text = qutebee_debug::disasm::format_disasm_tsv(&lines);
        unsafe { copy_utf8_to_c_buf(&text, dst_buf, dst_cap, out_len) }
    })
}
