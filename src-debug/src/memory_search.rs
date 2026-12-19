// SPDX-License-Identifier: GPL-2.0-or-later

use anyhow::{bail, Result};
use qutebee_core::emu_api::EmuCore;

/// Exclusive upper bound of the 24-bit physical address space (16 MiB).
pub const MAX_PHYS_ADDR_END: u32 = 0x0100_0000;

const SEARCH_CHUNK_BYTES: usize = 64 * 1024;

/// Searches physical memory range `[start_phys, end_phys)` for `pattern`.
///
/// - When `mask` is `Some(m)`, byte `i` matches iff `(mem[i] & m[i]) == (pattern[i] & m[i])`.
///   Pass `0x00` in `mask` for wildcard bytes and `0xFF` for exact bytes.
/// - Returns at most `max_hits` matching 24-bit physical start addresses in ascending order.
pub fn search_memory_phys(
    core: &EmuCore,
    start_phys: u32,
    end_phys: u32,
    pattern: &[u8],
    mask: Option<&[u8]>,
    max_hits: usize,
) -> Result<Vec<u32>> {
    if pattern.is_empty() {
        bail!("Search pattern must not be empty");
    }
    if start_phys > end_phys || end_phys > MAX_PHYS_ADDR_END {
        bail!(
            "Invalid physical search range [0x{start_phys:06X}, 0x{end_phys:06X}) \
             (must satisfy start <= end <= 0x{MAX_PHYS_ADDR_END:06X})"
        );
    }
    if let Some(m) = mask {
        if m.len() != pattern.len() {
            bail!(
                "Search mask length ({}) must equal pattern length ({})",
                m.len(),
                pattern.len()
            );
        }
    }
    let total_len = (end_phys - start_phys) as usize;
    if max_hits == 0 || total_len < pattern.len() {
        return Ok(Vec::new());
    }

    let pat_len = pattern.len();
    let chunk_stride = SEARCH_CHUNK_BYTES.max(pat_len);
    let buf_len = total_len.min(chunk_stride.saturating_add(pat_len - 1));
    let mut buf = vec![0u8; buf_len];
    let mut hits = Vec::new();

    // Pre-mask pattern once when mask is supplied.
    let masked_pat: Vec<u8> = match mask {
        Some(m) => pattern.iter().zip(m.iter()).map(|(&p, &k)| p & k).collect(),
        None => Vec::new(),
    };

    let mut cur = start_phys;
    while cur < end_phys && hits.len() < max_hits {
        let remaining = (end_phys - cur) as usize;
        if remaining < pat_len {
            break;
        }
        let read_len = remaining.min(buf.len());
        core.peek_phys(cur, &mut buf[..read_len]);

        // Only start matches within the non-overlapping prefix of this chunk.
        let max_start = (read_len - pat_len).min(chunk_stride - 1);
        match mask {
            None => {
                let first = pattern[0];
                let slice = &buf[..read_len];
                for off in 0..=max_start {
                    if slice[off] == first && &slice[off..off + pat_len] == pattern {
                        hits.push(cur + off as u32);
                        if hits.len() >= max_hits {
                            break;
                        }
                    }
                }
            }
            Some(m) => {
                let first_mask = m[0];
                let first_val = masked_pat[0];
                let slice = &buf[..read_len];
                for off in 0..=max_start {
                    if (slice[off] & first_mask) != first_val {
                        continue;
                    }
                    let mut ok = true;
                    for i in 1..pat_len {
                        if (slice[off + i] & m[i]) != masked_pat[i] {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        hits.push(cur + off as u32);
                        if hits.len() >= max_hits {
                            break;
                        }
                    }
                }
            }
        }

        let advance = (max_start + 1) as u32;
        cur = cur.saturating_add(advance);
    }

    Ok(hits)
}

/// Convenience helper searching real-mode linear range starting at `seg:off` for `length` bytes.
pub fn search_memory_seg_off(
    core: &EmuCore,
    seg: u16,
    off: u16,
    length: u32,
    pattern: &[u8],
    mask: Option<&[u8]>,
    max_hits: usize,
) -> Result<Vec<u32>> {
    let start_phys = ((u32::from(seg) << 4) + u32::from(off)) & 0x00FF_FFFF;
    let end_phys = start_phys.saturating_add(length).min(MAX_PHYS_ADDR_END);
    search_memory_phys(core, start_phys, end_phys, pattern, mask, max_hits)
}
