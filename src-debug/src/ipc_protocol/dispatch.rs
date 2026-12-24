// SPDX-License-Identifier: GPL-2.0-or-later

use super::codec::{
    decode_bp_spec, encode_audio_payload, encode_bgra_payload, encode_breakpoint_info,
    encode_empty_frame_meta, encode_frame_meta, encode_run_result, encode_trace_dma,
    encode_trace_exec, encode_trace_int, encode_trace_io, encode_trace_stats,
};
use super::framing::{IpcFrame, PayloadReader};
use super::{
    IPC_ERR_INVALID_ARG, IPC_ERR_INVALID_STATE, IPC_ERR_IO, IPC_ERR_UNSUPPORTED, IPC_ERR_UTF8,
    IPC_MAX_PAYLOAD_BYTES, OP_ARCHIVE_CLEAR, OP_ARCHIVE_CONFIGURE, OP_ARCHIVE_EXPORT_DIR,
    OP_ARCHIVE_GET_AUDIO, OP_ARCHIVE_GET_BGRA, OP_ARCHIVE_GET_META, OP_ARCHIVE_GET_TEXT,
    OP_ARCHIVE_LEN, OP_BP_ADD, OP_BP_CLEAR_ALL, OP_BP_LIST, OP_BP_REMOVE, OP_BP_SET_ENABLED,
    OP_CLEAR_PENDING_INPUTS, OP_DISASSEMBLE, OP_DRAIN_TRACE_DMA, OP_DRAIN_TRACE_EXEC,
    OP_DRAIN_TRACE_INT, OP_DRAIN_TRACE_IO, OP_EJECT_FLOPPY, OP_GET_AUDIO_F32,
    OP_GET_FRAMEBUFFER_BGRA, OP_GET_FRAMEBUFFER_RGBA, OP_INSERT_FLOPPY_BYTES,
    OP_INSERT_FLOPPY_FILE, OP_PEEK_PHYS, OP_PEEK_SEG_OFF, OP_POKE_PHYS, OP_POKE_SEG_OFF,
    OP_PUSH_KEY, OP_PUSH_MOUSE_BUTTON, OP_PUSH_MOUSE_MOVE, OP_READ_GRAM_PLANE, OP_READ_TEXT_SCREEN,
    OP_READ_TVRAM, OP_RELOAD_CLEAN, OP_RESET, OP_RUN_CYCLES, OP_RUN_UNTIL_BREAK, OP_SEARCH_MEMORY,
    OP_SET_CPU_REGS, OP_SET_FLOPPY_WP, OP_SNAPSHOT, OP_STEP_FRAME, OP_STEP_FRAMES,
    OP_STEP_INSTRUCTION, OP_STEP_OVER, OP_TRACE_CLEAR, OP_TRACE_CONFIGURE, OP_TRACE_STATS,
};
use crate::session::DebugSession;
use crate::trace::TRACE_ALL;
use crate::wire::{capture_flags_from_wire, reset_kind_from_wire, run_flags_from_wire};
use qutebee_core::emu_api::{CpuRegPatch, FrameOutput, SystemSnapshot, PC98_GRAM_PLANE_SIZE};
use std::mem::size_of;
use std::path::Path;

type DispatchResult = Result<Vec<u8>, (i32, String)>;

/// Dispatches any `DebugSession`-level IPC command (execution, I/O, archive, state, breakpoints,
/// trace, disassembly) and returns the response `IpcFrame`.
///
/// Control-plane opcodes (`OP_HELLO`, `OP_PING`, `OP_SHUTDOWN`, `OP_PAUSE`, `OP_RESUME`,
/// `OP_GET_CONTROL_STATE`, `OP_WAIT_FOR_PAUSE`, `OP_SET_PREVIEW_THROTTLE`) are handled by the
/// hosting runner / IPC server before calling this function.
pub fn dispatch_session_command(
    session: &mut DebugSession,
    req: &IpcFrame,
    preview_every_n: u32,
    on_preview: &mut dyn FnMut(&FrameOutput),
) -> IpcFrame {
    let op = req.opcode;
    match dispatch_inner(session, req, preview_every_n, on_preview) {
        Ok(payload) => IpcFrame::ok(op, payload),
        Err((status, msg)) => IpcFrame::err(op, status, msg),
    }
}

fn dispatch_inner(
    session: &mut DebugSession,
    req: &IpcFrame,
    preview_every_n: u32,
    on_preview: &mut dyn FnMut(&FrameOutput),
) -> DispatchResult {
    let p = &req.payload;
    let mut r = PayloadReader::new(p);
    match req.opcode {
        // --- Execution & lifecycle ---
        OP_STEP_FRAME => {
            let capture =
                capture_flags_from_wire(r.read_u32()?).map_err(|msg| (IPC_ERR_INVALID_ARG, msg))?;
            let out = session.step_frame(capture);
            on_preview(out);
            Ok(encode_frame_meta(out))
        }
        OP_STEP_FRAMES => {
            let count = r.read_u32()?;
            let capture =
                capture_flags_from_wire(r.read_u32()?).map_err(|msg| (IPC_ERR_INVALID_ARG, msg))?;
            let meta = if let Some(out) =
                session.step_frames_with_preview(count, capture, preview_every_n, on_preview)
            {
                encode_frame_meta(out)
            } else {
                encode_empty_frame_meta(session)
            };
            Ok(meta)
        }
        OP_RESET => {
            let kind =
                reset_kind_from_wire(r.read_u32()?).map_err(|msg| (IPC_ERR_INVALID_ARG, msg))?;
            session
                .reset(kind)
                .map_err(|e| (IPC_ERR_INVALID_STATE, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_RELOAD_CLEAN => {
            session
                .reload_clean()
                .map_err(|e| (IPC_ERR_INVALID_STATE, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_STEP_INSTRUCTION => {
            let res = session.step_instruction();
            Ok(encode_run_result(res, session.core().total_cycles()))
        }
        OP_STEP_OVER => {
            let max_cycles = r.read_u64()?;
            let res = session.step_over(max_cycles);
            Ok(encode_run_result(res, session.core().total_cycles()))
        }
        OP_RUN_CYCLES => {
            let max_cycles = r.read_u64()?;
            let opts =
                run_flags_from_wire(r.read_u32()?).map_err(|msg| (IPC_ERR_INVALID_ARG, msg))?;
            let res = session.run_cycles_with_options(max_cycles, opts);
            Ok(encode_run_result(res, session.core().total_cycles()))
        }
        OP_RUN_UNTIL_BREAK => {
            let max_frames = r.read_u32()?;
            let capture =
                capture_flags_from_wire(r.read_u32()?).map_err(|msg| (IPC_ERR_INVALID_ARG, msg))?;
            let res = session.run_until_break_with_preview(
                max_frames,
                capture,
                preview_every_n,
                on_preview,
            );
            Ok(encode_run_result(res, session.core().total_cycles()))
        }

        // --- Input & floppy ---
        OP_PUSH_KEY => {
            let scan_code = r.read_u8()?;
            let pressed = r.read_bool()?;
            r.skip(2)?; // reserved u16 alignment padding (`<BBHQ` on Python client)
            let fire_cycle = r.read_u64()?;
            if scan_code > 0x7F {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!("Invalid PC-98 scan code: 0x{scan_code:02X} (expected 0x00..=0x7F)"),
                ));
            }
            if fire_cycle == 0 {
                session.push_key(scan_code, pressed);
            } else {
                session.push_key_at_cycle(scan_code, pressed, fire_cycle);
            }
            Ok(Vec::new())
        }
        OP_PUSH_MOUSE_MOVE => {
            let dx = r.read_i32()?;
            let dy = r.read_i32()?;
            session.push_mouse_move(dx, dy);
            Ok(Vec::new())
        }
        OP_PUSH_MOUSE_BUTTON => {
            let is_left = r.read_bool()?;
            let pressed = r.read_bool()?;
            session.push_mouse_button(is_left, pressed);
            Ok(Vec::new())
        }
        OP_CLEAR_PENDING_INPUTS => {
            session.clear_pending_inputs();
            Ok(Vec::new())
        }
        OP_INSERT_FLOPPY_BYTES => {
            let drive = r.read_u32()? as usize;
            let wp = r.read_bool()?;
            session
                .insert_floppy_bytes(drive, r.rest(), None, wp)
                .map_err(|e| (IPC_ERR_INVALID_ARG, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_INSERT_FLOPPY_FILE => {
            let drive = r.read_u32()? as usize;
            let wp = r.read_bool()?;
            if drive >= 2 {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!("Invalid floppy drive index: {drive} (expected 0 or 1)"),
                ));
            }
            let path_str = std::str::from_utf8(r.rest())
                .map_err(|e| (IPC_ERR_UTF8, format!("Invalid UTF-8 path: {e}")))?;
            if path_str.trim().is_empty() {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    "Floppy image path must not be empty".to_string(),
                ));
            }
            session
                .insert_floppy_file(drive, Path::new(path_str), wp)
                .map_err(|e| {
                    (
                        classify_ipc_error(&e, IPC_ERR_INVALID_ARG),
                        format!("{e:#}"),
                    )
                })?;
            Ok(Vec::new())
        }
        OP_EJECT_FLOPPY => {
            let drive = r.read_u32()? as usize;
            session
                .eject_floppy(drive)
                .map_err(|e| (IPC_ERR_INVALID_ARG, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_SET_FLOPPY_WP => {
            let drive = r.read_u32()? as usize;
            let wp = r.read_bool()?;
            session
                .set_floppy_write_protected(drive, wp)
                .map_err(|e| (IPC_ERR_INVALID_ARG, format!("{e:#}")))?;
            Ok(Vec::new())
        }

        // --- Screen, audio & archive ---
        OP_READ_TEXT_SCREEN => {
            let include_when_off = r.read_bool()?;
            let text = if include_when_off {
                session.read_text_screen_lines(true).join("\n")
            } else {
                session.read_text_screen_utf8()
            };
            Ok(text.into_bytes())
        }
        OP_GET_FRAMEBUFFER_BGRA => {
            let Some(last) = session.last_frame() else {
                return Err((
                    IPC_ERR_INVALID_STATE,
                    "No frame has been executed yet".to_string(),
                ));
            };
            Ok(encode_bgra_payload(&last.framebuffer))
        }
        OP_GET_FRAMEBUFFER_RGBA => {
            let Some((rgba, w, h)) = session.capture_rgba_frame() else {
                return Err((
                    IPC_ERR_INVALID_STATE,
                    "No rendered framebuffer available (last frame ran with skip_render=True)"
                        .to_string(),
                ));
            };
            let mut out = Vec::with_capacity(8 + rgba.len());
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&rgba);
            Ok(out)
        }
        OP_GET_AUDIO_F32 => {
            let Some(last) = session.last_frame() else {
                return Err((
                    IPC_ERR_INVALID_STATE,
                    "No frame has been executed yet".to_string(),
                ));
            };
            Ok(encode_audio_payload(&last.audio_samples))
        }
        OP_ARCHIVE_CONFIGURE => {
            session.configure_archive(r.read_u32()? as usize);
            Ok(Vec::new())
        }
        OP_ARCHIVE_CLEAR => {
            session.clear_archive();
            Ok(Vec::new())
        }
        OP_ARCHIVE_LEN => {
            let (len, cap) = match session.archive() {
                Some(arch) => (arch.len() as u32, arch.capacity() as u32),
                None => (0, 0),
            };
            let mut out = Vec::with_capacity(8);
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&cap.to_le_bytes());
            Ok(out)
        }
        OP_ARCHIVE_GET_META => Ok(encode_frame_meta(archive_frame(session, &mut r)?)),
        OP_ARCHIVE_GET_BGRA => Ok(encode_bgra_payload(
            &archive_frame(session, &mut r)?.framebuffer,
        )),
        OP_ARCHIVE_GET_AUDIO => Ok(encode_audio_payload(
            &archive_frame(session, &mut r)?.audio_samples,
        )),
        OP_ARCHIVE_GET_TEXT => {
            let text = archive_frame(session, &mut r)?
                .text_utf8
                .as_deref()
                .unwrap_or("");
            Ok(text.as_bytes().to_vec())
        }
        OP_ARCHIVE_EXPORT_DIR => {
            let dir_str = std::str::from_utf8(p)
                .map_err(|e| (IPC_ERR_UTF8, format!("Invalid UTF-8 directory path: {e}")))?;
            if dir_str.trim().is_empty() {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    "archive export directory path must not be empty".to_string(),
                ));
            }
            let arch = session.archive().ok_or_else(|| {
                (
                    IPC_ERR_INVALID_STATE,
                    "FrameArchive is disabled (configure_archive with capacity > 0 first)"
                        .to_string(),
                )
            })?;
            arch.export_to_dir(Path::new(dir_str))
                .map_err(|e| (IPC_ERR_IO, format!("{e:#}")))?;
            Ok(Vec::new())
        }

        // --- CPU / Memory / Disassembly ---
        OP_SNAPSHOT => {
            let snap = session.snapshot();
            // SAFETY: `SystemSnapshot` is a `#[repr(C)]` POD struct with explicit zeroed padding fields.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    (&snap as *const SystemSnapshot).cast::<u8>(),
                    size_of::<SystemSnapshot>(),
                )
            };
            Ok(bytes.to_vec())
        }
        OP_SET_CPU_REGS => {
            if p.len() != size_of::<CpuRegPatch>() {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!(
                        "Expected {} bytes for CpuRegPatch, got {}",
                        size_of::<CpuRegPatch>(),
                        p.len()
                    ),
                ));
            }
            // SAFETY: `CpuRegPatch` is a `#[repr(C)]` POD struct; length verified and `read_unaligned` used.
            let patch: CpuRegPatch = unsafe { std::ptr::read_unaligned(p.as_ptr().cast()) };
            session
                .apply_cpu_patch(&patch)
                .map_err(|e| (IPC_ERR_INVALID_ARG, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_PEEK_PHYS => {
            let addr24 = r.read_u32()?;
            let len = r.read_u32()? as usize;
            if len > IPC_MAX_PAYLOAD_BYTES {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!("peek_phys length too large: {len}"),
                ));
            }
            let mut dst = vec![0u8; len];
            session.peek_phys(addr24, &mut dst);
            Ok(dst)
        }
        OP_POKE_PHYS => {
            let addr24 = r.read_u32()?;
            session.poke_phys(addr24, r.rest());
            Ok(Vec::new())
        }
        OP_PEEK_SEG_OFF => {
            let seg = r.read_u16()?;
            let off = r.read_u16()?;
            let len = r.read_u32()? as usize;
            if len > IPC_MAX_PAYLOAD_BYTES {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!("peek_seg_off length too large: {len}"),
                ));
            }
            let mut dst = vec![0u8; len];
            session.peek_seg_off(seg, off, &mut dst);
            Ok(dst)
        }
        OP_POKE_SEG_OFF => {
            let seg = r.read_u16()?;
            let off = r.read_u16()?;
            session.poke_seg_off(seg, off, r.rest());
            Ok(Vec::new())
        }
        OP_READ_TVRAM => Ok(session.read_tvram().to_vec()),
        OP_READ_GRAM_PLANE => {
            let bank = r.read_u32()? as usize;
            let plane = r.read_u32()? as usize;
            let Some(data) = session.read_gram_plane(bank, plane) else {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!(
                        "Invalid GRAM bank={bank} or plane={plane} (expected bank 0..=1, plane 0..=3)"
                    ),
                ));
            };
            debug_assert_eq!(data.len(), PC98_GRAM_PLANE_SIZE);
            Ok(data.to_vec())
        }
        OP_SEARCH_MEMORY => {
            let start_phys = r.read_u32()?;
            let end_phys = r.read_u32()?;
            let max_hits = (r.read_u32()? as usize).min((IPC_MAX_PAYLOAD_BYTES - 4) / 4);
            let pat_len = r.read_u32()? as usize;
            let has_mask = r.read_bool()?;
            let pat = r.read_bytes(pat_len, "search pattern")?;
            let mask = if has_mask {
                Some(r.read_bytes(pat_len, "search mask")?)
            } else {
                None
            };
            let hits = session
                .search_memory_phys(start_phys, end_phys, pat, mask, max_hits)
                .map_err(|e| (IPC_ERR_INVALID_ARG, format!("{e:#}")))?;
            let mut out = Vec::with_capacity(4 + hits.len() * 4);
            out.extend_from_slice(&(hits.len() as u32).to_le_bytes());
            for addr in hits {
                out.extend_from_slice(&addr.to_le_bytes());
            }
            Ok(out)
        }
        OP_DISASSEMBLE => {
            let seg = r.read_u16()?;
            let off = r.read_u16()?;
            let count = r.read_u32()? as usize;
            if count > crate::disasm::MAX_DISASM_COUNT {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!(
                        "disassemble count {count} exceeds max {}",
                        crate::disasm::MAX_DISASM_COUNT
                    ),
                ));
            }
            let lines = session.disassemble(seg, off, count);
            Ok(crate::disasm::format_disasm_tsv(&lines).into_bytes())
        }

        // --- Breakpoints ---
        OP_BP_ADD => {
            let (kind, enabled, temporary, ignore_count) = decode_bp_spec(p)?;
            let id = session
                .breakpoints_mut()
                .add(kind, enabled, temporary, ignore_count);
            Ok(id.to_le_bytes().to_vec())
        }
        OP_BP_REMOVE => {
            let id = r.read_u32()?;
            if !session.breakpoints_mut().remove(id) {
                return Err((IPC_ERR_INVALID_ARG, format!("Breakpoint ID {id} not found")));
            }
            Ok(Vec::new())
        }
        OP_BP_SET_ENABLED => {
            let id = r.read_u32()?;
            let enabled = r.read_bool()?;
            if !session.breakpoints_mut().set_enabled(id, enabled) {
                return Err((IPC_ERR_INVALID_ARG, format!("Breakpoint ID {id} not found")));
            }
            Ok(Vec::new())
        }
        OP_BP_CLEAR_ALL => {
            session.breakpoints_mut().clear_all();
            Ok(Vec::new())
        }
        OP_BP_LIST => {
            let items = session.breakpoints().list();
            let mut out = Vec::with_capacity(4 + items.len() * 56);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for bp in items {
                encode_breakpoint_info(bp, &mut out);
            }
            Ok(out)
        }

        // --- Trace ---
        OP_TRACE_CONFIGURE => {
            let flags = r.read_u32()?;
            let capacity = r.read_u32()? as usize;
            let unknown = flags & !TRACE_ALL;
            if unknown != 0 {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!("Unknown trace_flags bits set: 0x{unknown:08X}"),
                ));
            }
            session.trace_mut().configure(flags, capacity);
            Ok(Vec::new())
        }
        OP_TRACE_CLEAR => {
            session.trace_mut().clear();
            Ok(Vec::new())
        }
        OP_TRACE_STATS => Ok(encode_trace_stats(session.trace().stats())),
        OP_DRAIN_TRACE_EXEC => {
            const MAX_ITEMS: usize = (IPC_MAX_PAYLOAD_BYTES - 4) / 24;
            let max_items = (r.read_u32()? as usize).min(MAX_ITEMS);
            let items = session.trace_mut().drain_exec(max_items);
            Ok(encode_trace_exec(&items))
        }
        OP_DRAIN_TRACE_IO => {
            const MAX_ITEMS: usize = (IPC_MAX_PAYLOAD_BYTES - 4) / 16;
            let max_items = (r.read_u32()? as usize).min(MAX_ITEMS);
            let items = session.trace_mut().drain_io(max_items);
            Ok(encode_trace_io(&items))
        }
        OP_DRAIN_TRACE_INT => {
            const MAX_ITEMS: usize = (IPC_MAX_PAYLOAD_BYTES - 4) / 16;
            let max_items = (r.read_u32()? as usize).min(MAX_ITEMS);
            let items = session.trace_mut().drain_int(max_items);
            Ok(encode_trace_int(&items))
        }
        OP_DRAIN_TRACE_DMA => {
            const MAX_ITEMS: usize = (IPC_MAX_PAYLOAD_BYTES - 4) / 16;
            let max_items = (r.read_u32()? as usize).min(MAX_ITEMS);
            let items = session.trace_mut().drain_dma(max_items);
            Ok(encode_trace_dma(&items))
        }

        other => Err((
            IPC_ERR_UNSUPPORTED,
            format!("Unsupported IPC opcode: 0x{other:04X}"),
        )),
    }
}

fn archive_frame<'a>(
    session: &'a DebugSession,
    r: &mut PayloadReader<'_>,
) -> Result<&'a FrameOutput, (i32, String)> {
    let index = r.read_u32()? as usize;
    let arch = session.archive().ok_or_else(|| {
        (
            IPC_ERR_INVALID_STATE,
            "FrameArchive is disabled (configure_archive with capacity > 0 first)".to_string(),
        )
    })?;
    arch.get(index).ok_or_else(|| {
        (
            IPC_ERR_INVALID_ARG,
            format!(
                "Archive frame index {index} out of range (len={})",
                arch.len()
            ),
        )
    })
}

fn classify_ipc_error(err: &anyhow::Error, fallback: i32) -> i32 {
    for cause in err.chain() {
        if cause.is::<std::io::Error>() {
            return IPC_ERR_IO;
        }
    }
    let text = format!("{err:#}");
    if text.contains("not found") || text.contains("No such file") {
        return IPC_ERR_IO;
    }
    fallback
}
