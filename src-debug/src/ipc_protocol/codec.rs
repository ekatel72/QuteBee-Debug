// SPDX-License-Identifier: GPL-2.0-or-later

use super::framing::{IpcFrame, PayloadReader};
use super::{
    IPC_ERR_INVALID_ARG, IPC_OK, OP_RUN_CYCLES, OP_RUN_UNTIL_BREAK, OP_STEP_FRAME, OP_STEP_FRAMES,
    OP_STEP_INSTRUCTION, OP_STEP_OVER,
};
use crate::breakpoints::{Breakpoint, BreakpointKind};
use crate::session::DebugSession;
use crate::trace::{TraceDmaEntry, TraceExecEntry, TraceIntEntry, TraceIoEntry, TraceStats};
use crate::wire::{disk_activity_to_wire, stop_reason_to_wire, WireBreakpointFields};
use qutebee_core::emu_api::{FrameBuffer, FrameOutput, RunResult};
use qutebee_core::types::SAMPLE_RATE;

/// Returns `true` if `opcode` advances emulated CPU execution.
pub fn is_stepping_opcode(opcode: u16) -> bool {
    matches!(
        opcode,
        OP_STEP_FRAME
            | OP_STEP_FRAMES
            | OP_RUN_UNTIL_BREAK
            | OP_STEP_INSTRUCTION
            | OP_STEP_OVER
            | OP_RUN_CYCLES
    )
}

/// Extracts `(stop_reason_u32, break_id_u32)` from a successful stepping-opcode response frame.
/// Kept alongside `encode_frame_meta` / `encode_run_result` so wire layout stays in one place.
pub fn decode_step_stop_reason(opcode: u16, resp: &IpcFrame) -> Option<(u32, u32)> {
    if resp.status != IPC_OK {
        return None;
    }
    let offset = match opcode {
        OP_STEP_FRAME | OP_STEP_FRAMES => 40, // QbFrameMeta: stop_reason @ 40, break_id @ 44
        OP_RUN_UNTIL_BREAK | OP_STEP_INSTRUCTION | OP_STEP_OVER | OP_RUN_CYCLES => 24, // QbRunResult: 24, 28
        _ => return None,
    };
    let sr = u32::from_le_bytes(resp.payload.get(offset..offset + 4)?.try_into().ok()?);
    let bid = u32::from_le_bytes(resp.payload.get(offset + 4..offset + 8)?.try_into().ok()?);
    Some((sr, bid))
}

/// Encodes `FrameOutput` metadata into 56 bytes matching `CQbFrameMeta`.
pub fn encode_frame_meta(out: &FrameOutput) -> Vec<u8> {
    let (stop_reason, break_id) = stop_reason_to_wire(out.run_result.stop_reason);
    let mut buf = Vec::with_capacity(56);
    buf.extend_from_slice(&out.frame_number.to_le_bytes());
    buf.extend_from_slice(&out.total_cycles.to_le_bytes());
    buf.extend_from_slice(&out.run_result.executed_instructions.to_le_bytes());
    buf.extend_from_slice(&out.run_result.executed_cycles.to_le_bytes());
    buf.extend_from_slice(&out.target_frame_rate_hz.to_le_bytes());
    buf.extend_from_slice(&stop_reason.to_le_bytes());
    buf.extend_from_slice(&break_id.to_le_bytes());
    buf.push(disk_activity_to_wire(out.fdd_activity[0]));
    buf.push(disk_activity_to_wire(out.fdd_activity[1]));
    buf.push(disk_activity_to_wire(out.hdd_activity[0]));
    buf.push(disk_activity_to_wire(out.hdd_activity[1]));
    buf.extend_from_slice(&[0u8; 4]);
    buf
}

/// Encodes `RunResult` into 32 bytes matching `CQbRunResult`.
pub fn encode_run_result(res: RunResult, total_cycles: u64) -> Vec<u8> {
    let (stop_reason, break_id) = stop_reason_to_wire(res.stop_reason);
    let mut buf = Vec::with_capacity(32);
    buf.extend_from_slice(&res.executed_instructions.to_le_bytes());
    buf.extend_from_slice(&res.executed_cycles.to_le_bytes());
    buf.extend_from_slice(&total_cycles.to_le_bytes());
    buf.extend_from_slice(&stop_reason.to_le_bytes());
    buf.extend_from_slice(&break_id.to_le_bytes());
    buf
}

pub(crate) fn encode_empty_frame_meta(session: &DebugSession) -> Vec<u8> {
    let mut buf = Vec::with_capacity(56);
    buf.extend_from_slice(&session.core().frame_number().to_le_bytes());
    buf.extend_from_slice(&session.core().total_cycles().to_le_bytes());
    buf.extend_from_slice(&0u64.to_le_bytes());
    buf.extend_from_slice(&0u64.to_le_bytes());
    buf.extend_from_slice(&session.core().target_frame_rate_hz().to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&[0u8; 8]);
    buf
}

pub(crate) fn encode_bgra_payload(fb: &FrameBuffer) -> Vec<u8> {
    if fb.width == 0 || fb.height == 0 || fb.pixels.is_empty() {
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        return out;
    }
    let stride_bytes = fb.stride as u32;
    let total_bytes = (fb.height as usize).saturating_mul(fb.stride);
    let mut out = Vec::with_capacity(12 + total_bytes);
    out.extend_from_slice(&fb.width.to_le_bytes());
    out.extend_from_slice(&fb.height.to_le_bytes());
    out.extend_from_slice(&stride_bytes.to_le_bytes());
    // SAFETY: `u32` has no invalid bit patterns; we copy `fb.pixels` as native little-endian BGRA bytes.
    let byte_len = (fb.pixels.len() * 4).min(total_bytes);
    let raw = unsafe { std::slice::from_raw_parts(fb.pixels.as_ptr().cast::<u8>(), byte_len) };
    out.extend_from_slice(raw);
    if byte_len < total_bytes {
        out.resize(12 + total_bytes, 0);
    }
    out
}

pub(crate) fn encode_audio_payload(samples: &[f32]) -> Vec<u8> {
    let rate = SAMPLE_RATE as u32;
    let count = samples.len() as u32;
    let mut out = Vec::with_capacity(8 + samples.len() * 4);
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

pub(crate) fn encode_breakpoint_info(bp: Breakpoint, out: &mut Vec<u8>) {
    // 56 bytes matching `CQbBreakpointInfo`: id(u32), _pad(u32), hit_count(u64), spec(40B)
    let f = WireBreakpointFields::from_debug(bp);
    out.extend_from_slice(&bp.id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&bp.hit_count.to_le_bytes());

    out.extend_from_slice(&f.kind.to_le_bytes());
    out.push(f.access_mask);
    out.push(u8::from(f.temporary));
    out.push(u8::from(f.enabled));
    out.push(f.flags);
    out.extend_from_slice(&f.ignore_count.to_le_bytes());
    out.extend_from_slice(&f.addr_start.to_le_bytes());
    out.extend_from_slice(&f.addr_end.to_le_bytes());
    out.extend_from_slice(&f.seg_or_port_start.to_le_bytes());
    out.extend_from_slice(&f.off_or_port_end.to_le_bytes());
    out.extend_from_slice(&f.int_ax.to_le_bytes());
    out.push(f.int_or_irq);
    out.push(f.int_ah_or_slot);
    out.extend_from_slice(&[0u8; 12]);
}

pub(crate) fn decode_bp_spec(
    data: &[u8],
) -> Result<(BreakpointKind, bool, bool, u32), (i32, String)> {
    if data.len() != 40 {
        return Err((
            IPC_ERR_INVALID_ARG,
            format!("Expected 40 bytes for BreakpointSpec, got {}", data.len()),
        ));
    }
    let mut r = PayloadReader::new(data);
    let fields = WireBreakpointFields {
        kind: r.read_u32()?,
        access_mask: r.read_u8()?,
        temporary: r.read_bool()?,
        enabled: r.read_bool()?,
        flags: r.read_u8()?,
        ignore_count: r.read_u32()?,
        addr_start: r.read_u32()?,
        addr_end: r.read_u32()?,
        seg_or_port_start: r.read_u16()?,
        off_or_port_end: r.read_u16()?,
        int_ax: r.read_u16()?,
        int_or_irq: r.read_u8()?,
        int_ah_or_slot: r.read_u8()?,
    };
    let kind = fields
        .to_debug_kind()
        .map_err(|msg| (IPC_ERR_INVALID_ARG, msg))?;
    Ok((kind, fields.enabled, fields.temporary, fields.ignore_count))
}

pub(crate) fn encode_trace_stats(s: TraceStats) -> Vec<u8> {
    let mut out = Vec::with_capacity(56);
    out.extend_from_slice(&s.flags.to_le_bytes());
    out.extend_from_slice(&(s.capacity as u32).to_le_bytes());
    out.extend_from_slice(&(s.exec_len as u32).to_le_bytes());
    out.extend_from_slice(&(s.io_len as u32).to_le_bytes());
    out.extend_from_slice(&(s.int_len as u32).to_le_bytes());
    out.extend_from_slice(&(s.dma_len as u32).to_le_bytes());
    out.extend_from_slice(&s.dropped_exec.to_le_bytes());
    out.extend_from_slice(&s.dropped_io.to_le_bytes());
    out.extend_from_slice(&s.dropped_int.to_le_bytes());
    out.extend_from_slice(&s.dropped_dma.to_le_bytes());
    out
}

pub(crate) fn encode_trace_exec(entries: &[TraceExecEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + entries.len() * 24);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.total_cycles.to_le_bytes());
        out.extend_from_slice(&e.phys_pc.to_le_bytes());
        out.extend_from_slice(&e.cs.to_le_bytes());
        out.extend_from_slice(&e.ip.to_le_bytes());
        out.extend_from_slice(&e.instr_cycles.to_le_bytes());
        out.push(e.opcode);
        out.extend_from_slice(&[0u8; 3]);
    }
    out
}

pub(crate) fn encode_trace_io(entries: &[TraceIoEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + entries.len() * 16);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.total_cycles.to_le_bytes());
        out.extend_from_slice(&e.port.to_le_bytes());
        out.extend_from_slice(&e.value.to_le_bytes());
        out.push(e.width);
        out.push(e.is_write);
        out.push(e.target_kind);
        out.push(e.cbus_slot);
    }
    out
}

pub(crate) fn encode_trace_int(entries: &[TraceIntEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + entries.len() * 16);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.total_cycles.to_le_bytes());
        out.extend_from_slice(&e.cs.to_le_bytes());
        out.extend_from_slice(&e.ip.to_le_bytes());
        out.extend_from_slice(&e.ax.to_le_bytes());
        out.push(e.int_num);
        out.push(e.kind);
    }
    out
}

pub(crate) fn encode_trace_dma(entries: &[TraceDmaEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + entries.len() * 16);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.total_cycles.to_le_bytes());
        out.extend_from_slice(&e.phys_addr24.to_le_bytes());
        out.push(e.ch);
        out.push(e.byte_val);
        out.push(e.dir);
        out.push(e.is_tc);
    }
    out
}
