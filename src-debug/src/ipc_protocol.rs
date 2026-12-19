// SPDX-License-Identifier: GPL-2.0-or-later

use crate::breakpoints::{Breakpoint, BreakpointKind, IoTargetFilter, ACCESS_READ, ACCESS_WRITE};
use crate::memory_search::MAX_PHYS_ADDR_END;
use crate::session::DebugSession;
use crate::trace::{
    TraceDmaEntry, TraceExecEntry, TraceIntEntry, TraceIoEntry, TraceStats, TRACE_ALL,
};
use qutebee_core::emu_api::{
    CpuRegPatch, DiskActivityKind, FrameBuffer, FrameCaptureOptions, FrameOutput, ResetKind,
    RunOptions, RunResult, StopReason, SystemSnapshot, PC98_GRAM_PLANE_SIZE, SNAPSHOT_ABI_VERSION,
};
use qutebee_core::types::SAMPLE_RATE;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::path::Path;

/// 4-byte framing magic for QuteBee-Debug local IPC v1.
pub const IPC_MAGIC: [u8; 4] = *b"QBIP";
/// Current wire protocol version.
pub const IPC_VERSION: u16 = 1;
/// Fixed header size in bytes: `magic[4] + version(u16) + opcode(u16) + status(i32) + payload_len(u32)`.
pub const IPC_HEADER_SIZE: usize = 16;
/// Safety upper bound for a single IPC message payload (64 MiB).
pub const IPC_MAX_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;

// --- Status codes (aligned 1:1 with `qutebee_ffi::QbStatus`) ---
pub const IPC_OK: i32 = 0;
pub const IPC_ERR_INVALID_ARG: i32 = -1;
pub const IPC_ERR_NULL_PTR: i32 = -2;
pub const IPC_ERR_IO: i32 = -3;
pub const IPC_ERR_CONFIG: i32 = -4;
pub const IPC_ERR_INVALID_STATE: i32 = -5;
pub const IPC_ERR_BUFFER_TOO_SMALL: i32 = -6;
pub const IPC_ERR_INTERNAL_PANIC: i32 = -7;
pub const IPC_ERR_UTF8: i32 = -8;
pub const IPC_ERR_UNSUPPORTED: i32 = -9;

// --- Runner control modes ---
pub const IPC_MODE_FREE_RUN: u8 = 0;
pub const IPC_MODE_PAUSED: u8 = 1;
pub const IPC_MODE_EXTERNAL_STEPPING: u8 = 2;

// --- Capture / Run / Breakpoint wire flag constants (matching `qutebee-ffi`) ---
const CAP_SKIP_RENDER: u32 = 1 << 0;
const CAP_TVRAM: u32 = 1 << 1;
const CAP_PALETTE: u32 = 1 << 2;
const CAP_SNAPSHOT: u32 = 1 << 3;
const CAP_TEXT_UTF8: u32 = 1 << 4;
const CAP_KNOWN_MASK: u32 =
    CAP_SKIP_RENDER | CAP_TVRAM | CAP_PALETTE | CAP_SNAPSHOT | CAP_TEXT_UTF8;

const RUN_STOP_ON_HALT: u32 = 1 << 0;
const RUN_STOP_ON_CPU_RESET: u32 = 1 << 1;
const RUN_KNOWN_MASK: u32 = RUN_STOP_ON_HALT | RUN_STOP_ON_CPU_RESET;

const BP_KIND_EXEC_CS_IP: u32 = 1;
const BP_KIND_EXEC_PHYS: u32 = 2;
const BP_KIND_MEMORY: u32 = 3;
const BP_KIND_IO: u32 = 4;
const BP_KIND_SOFT_INT: u32 = 5;
const BP_KIND_IRQ: u32 = 6;

const IO_TARGET_ANY: u8 = 0;
const IO_TARGET_ONBOARD: u8 = 1;
const IO_TARGET_CBUS_ANY: u8 = 2;
const IO_TARGET_CBUS_SLOT: u8 = 3;
const IO_TARGET_UNMAPPED: u8 = 4;

const INT_FILTER_AH: u8 = 1 << 0;
const INT_FILTER_AX: u8 = 1 << 1;
const IRQ_TRIGGER_RAISED: u8 = 1 << 0;
const IRQ_TRIGGER_DELIVERED: u8 = 1 << 1;

// --- Wire opcodes ---
pub const OP_HELLO: u16 = 0x0001;
pub const OP_PING: u16 = 0x0002;
pub const OP_SHUTDOWN: u16 = 0x0003;

pub const OP_PAUSE: u16 = 0x0010;
pub const OP_RESUME: u16 = 0x0011;
pub const OP_GET_CONTROL_STATE: u16 = 0x0012;
pub const OP_WAIT_FOR_PAUSE: u16 = 0x0013;
pub const OP_SET_PREVIEW_THROTTLE: u16 = 0x0014;

pub const OP_STEP_FRAME: u16 = 0x0020;
pub const OP_STEP_FRAMES: u16 = 0x0021;
pub const OP_RESET: u16 = 0x0022;
pub const OP_RELOAD_CLEAN: u16 = 0x0023;
pub const OP_STEP_INSTRUCTION: u16 = 0x0024;
pub const OP_STEP_OVER: u16 = 0x0025;
pub const OP_RUN_CYCLES: u16 = 0x0026;
pub const OP_RUN_UNTIL_BREAK: u16 = 0x0027;

pub const OP_PUSH_KEY: u16 = 0x0030;
pub const OP_PUSH_MOUSE_MOVE: u16 = 0x0031;
pub const OP_PUSH_MOUSE_BUTTON: u16 = 0x0032;
pub const OP_CLEAR_PENDING_INPUTS: u16 = 0x0033;
pub const OP_INSERT_FLOPPY_BYTES: u16 = 0x0034;
pub const OP_INSERT_FLOPPY_FILE: u16 = 0x0035;
pub const OP_EJECT_FLOPPY: u16 = 0x0036;
pub const OP_SET_FLOPPY_WP: u16 = 0x0037;

pub const OP_READ_TEXT_SCREEN: u16 = 0x0040;
pub const OP_GET_FRAMEBUFFER_BGRA: u16 = 0x0041;
pub const OP_GET_FRAMEBUFFER_RGBA: u16 = 0x0042;
pub const OP_GET_AUDIO_F32: u16 = 0x0043;

pub const OP_ARCHIVE_CONFIGURE: u16 = 0x0048;
pub const OP_ARCHIVE_CLEAR: u16 = 0x0049;
pub const OP_ARCHIVE_LEN: u16 = 0x004A;
pub const OP_ARCHIVE_GET_META: u16 = 0x004B;
pub const OP_ARCHIVE_GET_BGRA: u16 = 0x004C;
pub const OP_ARCHIVE_GET_AUDIO: u16 = 0x004D;
pub const OP_ARCHIVE_GET_TEXT: u16 = 0x004E;
pub const OP_ARCHIVE_EXPORT_DIR: u16 = 0x004F;

pub const OP_SNAPSHOT: u16 = 0x0050;
pub const OP_SET_CPU_REGS: u16 = 0x0051;
pub const OP_PEEK_PHYS: u16 = 0x0052;
pub const OP_POKE_PHYS: u16 = 0x0053;
pub const OP_PEEK_SEG_OFF: u16 = 0x0054;
pub const OP_POKE_SEG_OFF: u16 = 0x0055;
pub const OP_READ_TVRAM: u16 = 0x0056;
pub const OP_READ_GRAM_PLANE: u16 = 0x0057;
pub const OP_SEARCH_MEMORY: u16 = 0x0058;
pub const OP_DISASSEMBLE: u16 = 0x0059;

pub const OP_BP_ADD: u16 = 0x0060;
pub const OP_BP_REMOVE: u16 = 0x0061;
pub const OP_BP_SET_ENABLED: u16 = 0x0062;
pub const OP_BP_CLEAR_ALL: u16 = 0x0063;
pub const OP_BP_LIST: u16 = 0x0064;

pub const OP_TRACE_CONFIGURE: u16 = 0x0070;
pub const OP_TRACE_CLEAR: u16 = 0x0071;
pub const OP_TRACE_STATS: u16 = 0x0072;
pub const OP_DRAIN_TRACE_EXEC: u16 = 0x0073;
pub const OP_DRAIN_TRACE_IO: u16 = 0x0074;
pub const OP_DRAIN_TRACE_INT: u16 = 0x0075;
pub const OP_DRAIN_TRACE_DMA: u16 = 0x0076;

/// Length-prefixed binary IPC message frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcFrame {
    pub opcode: u16,
    pub status: i32,
    pub payload: Vec<u8>,
}

impl IpcFrame {
    pub fn request(opcode: u16, payload: Vec<u8>) -> Self {
        Self {
            opcode,
            status: IPC_OK,
            payload,
        }
    }

    pub fn ok(opcode: u16, payload: Vec<u8>) -> Self {
        Self {
            opcode,
            status: IPC_OK,
            payload,
        }
    }

    pub fn err(opcode: u16, status: i32, message: impl Into<String>) -> Self {
        Self {
            opcode,
            status,
            payload: message.into().into_bytes(),
        }
    }
}

/// Control state payload returned by `OP_GET_CONTROL_STATE` / `OP_PAUSE` / `OP_RESUME` /
/// `OP_WAIT_FOR_PAUSE` (32 bytes little-endian).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IpcControlState {
    pub mode: u8,
    pub client_connected: u8,
    pub cs: u16,
    pub ip: u16,
    pub last_stop_reason: u32,
    pub last_break_id: u32,
    pub frame_number: u64,
    pub total_cycles: u64,
}

impl IpcControlState {
    pub const WIRE_SIZE: usize = 32;

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::WIRE_SIZE);
        out.push(self.mode);
        out.push(self.client_connected);
        out.extend_from_slice(&self.cs.to_le_bytes());
        out.extend_from_slice(&self.ip.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&self.last_stop_reason.to_le_bytes());
        out.extend_from_slice(&self.last_break_id.to_le_bytes());
        out.extend_from_slice(&self.frame_number.to_le_bytes());
        out.extend_from_slice(&self.total_cycles.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, (i32, String)> {
        if data.len() != Self::WIRE_SIZE {
            return Err((
                IPC_ERR_INVALID_ARG,
                format!(
                    "Expected {} bytes for IpcControlState, got {}",
                    Self::WIRE_SIZE,
                    data.len()
                ),
            ));
        }
        Ok(Self {
            mode: data[0],
            client_connected: data[1],
            cs: read_u16(data, 2)?,
            ip: read_u16(data, 4)?,
            last_stop_reason: read_u32(data, 8)?,
            last_break_id: read_u32(data, 12)?,
            frame_number: read_u64(data, 16)?,
            total_cycles: read_u64(data, 24)?,
        })
    }
}

/// Encodes the `OP_HELLO` response payload (16 bytes):
/// `ipc_version (u16), _pad (u16), snapshot_abi_version (u32), snapshot_size (u32), cpu_patch_size (u32)`.
pub fn encode_hello_response() -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&IPC_VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&SNAPSHOT_ABI_VERSION.to_le_bytes());
    out.extend_from_slice(&(size_of::<SystemSnapshot>() as u32).to_le_bytes());
    out.extend_from_slice(&(size_of::<CpuRegPatch>() as u32).to_le_bytes());
    out
}

/// Writes a framed IPC message to `writer` and flushes.
pub fn write_frame<W: Write>(writer: &mut W, frame: &IpcFrame) -> io::Result<()> {
    if frame.payload.len() > IPC_MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("IPC payload exceeds limit: {} bytes", frame.payload.len()),
        ));
    }
    let mut header = [0u8; IPC_HEADER_SIZE];
    header[0..4].copy_from_slice(&IPC_MAGIC);
    header[4..6].copy_from_slice(&IPC_VERSION.to_le_bytes());
    header[6..8].copy_from_slice(&frame.opcode.to_le_bytes());
    header[8..12].copy_from_slice(&frame.status.to_le_bytes());
    header[12..16].copy_from_slice(&(frame.payload.len() as u32).to_le_bytes());
    writer.write_all(&header)?;
    if !frame.payload.is_empty() {
        writer.write_all(&frame.payload)?;
    }
    writer.flush()
}

/// Reads a single framed IPC message from `reader`. Returns `Ok(None)` on clean EOF.
pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<IpcFrame>> {
    let mut header = [0u8; IPC_HEADER_SIZE];
    let mut read_so_far = 0usize;
    while read_so_far < IPC_HEADER_SIZE {
        let n = reader.read(&mut header[read_so_far..])?;
        if n == 0 {
            if read_so_far == 0 {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Truncated IPC frame header",
            ));
        }
        read_so_far += n;
    }

    if header[0..4] != IPC_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid IPC magic: {:?}", &header[0..4]),
        ));
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != IPC_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported IPC protocol version: {version} (expected {IPC_VERSION})"),
        ));
    }
    let opcode = u16::from_le_bytes([header[6], header[7]]);
    let status = i32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let payload_len = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as usize;
    if payload_len > IPC_MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC payload too large: {payload_len} bytes"),
        ));
    }
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader.read_exact(&mut payload)?;
    }
    Ok(Some(IpcFrame {
        opcode,
        status,
        payload,
    }))
}

/// Wire value for `StopReason::ObserverBreak` (matches `QB_STOP_OBSERVER_BREAK` in `qutebee-ffi`).
pub const STOP_REASON_OBSERVER_BREAK: u32 = 3;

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

/// Converts `StopReason` into the wire `(stop_reason_u32, break_id_u32)` pair matching `qutebee-ffi`.
pub fn stop_reason_to_wire(reason: StopReason) -> (u32, u32) {
    match reason {
        StopReason::FrameComplete => (0, 0),
        StopReason::CycleBudget => (1, 0),
        StopReason::StepComplete => (2, 0),
        StopReason::ObserverBreak(id) => (3, id),
        StopReason::CpuHalted => (4, 0),
        StopReason::CpuReset => (5, 0),
    }
}

fn disk_activity_to_wire(kind: DiskActivityKind) -> u8 {
    match kind {
        DiskActivityKind::Idle => 0,
        DiskActivityKind::Read => 1,
        DiskActivityKind::Write => 2,
    }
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

fn encode_empty_frame_meta(session: &DebugSession) -> Vec<u8> {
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

fn encode_bgra_payload(fb: &FrameBuffer) -> Vec<u8> {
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

fn encode_audio_payload(samples: &[f32]) -> Vec<u8> {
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

fn encode_breakpoint_info(bp: Breakpoint, out: &mut Vec<u8>) {
    // 56 bytes matching `CQbBreakpointInfo`: id(u32), _pad(u32), hit_count(u64), spec(40B)
    out.extend_from_slice(&bp.id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&bp.hit_count.to_le_bytes());

    let kind;
    let mut access_mask = 0u8;
    let mut flags = 0u8;
    let mut addr_start = 0u32;
    let mut addr_end = 0u32;
    let mut seg_or_port_start = 0u16;
    let mut off_or_port_end = 0u16;
    let mut int_ax = 0u16;
    let mut int_or_irq = 0u8;
    let mut int_ah_or_slot = 0u8;

    match bp.kind {
        BreakpointKind::ExecCsIp { cs, ip } => {
            kind = BP_KIND_EXEC_CS_IP;
            seg_or_port_start = cs;
            off_or_port_end = ip;
        }
        BreakpointKind::ExecPhys { phys_pc } => {
            kind = BP_KIND_EXEC_PHYS;
            addr_start = phys_pc;
        }
        BreakpointKind::Memory {
            start_phys,
            end_phys,
            access_mask: am,
            include_fetch,
        } => {
            kind = BP_KIND_MEMORY;
            addr_start = start_phys;
            addr_end = end_phys;
            access_mask = am;
            flags = u8::from(include_fetch);
        }
        BreakpointKind::Io {
            port_start,
            port_end,
            access_mask: am,
            target,
        } => {
            kind = BP_KIND_IO;
            seg_or_port_start = port_start;
            off_or_port_end = port_end;
            access_mask = am;
            match target {
                IoTargetFilter::Any => flags = IO_TARGET_ANY,
                IoTargetFilter::Onboard => flags = IO_TARGET_ONBOARD,
                IoTargetFilter::CbusAny => flags = IO_TARGET_CBUS_ANY,
                IoTargetFilter::CbusSlot(slot) => {
                    flags = IO_TARGET_CBUS_SLOT;
                    int_ah_or_slot = slot;
                }
                IoTargetFilter::Unmapped => flags = IO_TARGET_UNMAPPED,
            }
        }
        BreakpointKind::SoftInt { int_num, ah, ax } => {
            kind = BP_KIND_SOFT_INT;
            int_or_irq = int_num;
            if let Some(v) = ah {
                flags |= INT_FILTER_AH;
                int_ah_or_slot = v;
            }
            if let Some(v) = ax {
                flags |= INT_FILTER_AX;
                int_ax = v;
            }
        }
        BreakpointKind::Irq {
            irq,
            on_raised,
            on_delivered,
        } => {
            kind = BP_KIND_IRQ;
            int_or_irq = irq;
            if on_raised {
                flags |= IRQ_TRIGGER_RAISED;
            }
            if on_delivered {
                flags |= IRQ_TRIGGER_DELIVERED;
            }
        }
    }

    out.extend_from_slice(&kind.to_le_bytes());
    out.push(access_mask);
    out.push(u8::from(bp.temporary));
    out.push(u8::from(bp.enabled));
    out.push(flags);
    out.extend_from_slice(&bp.ignore_count.to_le_bytes());
    out.extend_from_slice(&addr_start.to_le_bytes());
    out.extend_from_slice(&addr_end.to_le_bytes());
    out.extend_from_slice(&seg_or_port_start.to_le_bytes());
    out.extend_from_slice(&off_or_port_end.to_le_bytes());
    out.extend_from_slice(&int_ax.to_le_bytes());
    out.push(int_or_irq);
    out.push(int_ah_or_slot);
    out.extend_from_slice(&[0u8; 12]);
}

fn decode_bp_spec(data: &[u8]) -> Result<(BreakpointKind, bool, bool, u32), (i32, String)> {
    if data.len() != 40 {
        return Err((
            IPC_ERR_INVALID_ARG,
            format!("Expected 40 bytes for BreakpointSpec, got {}", data.len()),
        ));
    }
    let kind_raw = read_u32(data, 0)?;
    let access_mask = data[4];
    let temporary = data[5] != 0;
    let enabled = data[6] != 0;
    let flags = data[7];
    let ignore_count = read_u32(data, 8)?;
    let addr_start = read_u32(data, 12)?;
    let addr_end = read_u32(data, 16)?;
    let seg_or_port_start = read_u16(data, 20)?;
    let off_or_port_end = read_u16(data, 22)?;
    let int_ax = read_u16(data, 24)?;
    let int_or_irq = data[26];
    let int_ah_or_slot = data[27];

    let kind = match kind_raw {
        BP_KIND_EXEC_CS_IP => BreakpointKind::ExecCsIp {
            cs: seg_or_port_start,
            ip: off_or_port_end,
        },
        BP_KIND_EXEC_PHYS => {
            if addr_start >= MAX_PHYS_ADDR_END {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!("phys_pc out of 24-bit range: 0x{addr_start:08X}"),
                ));
            }
            BreakpointKind::ExecPhys {
                phys_pc: addr_start,
            }
        }
        BP_KIND_MEMORY => {
            if addr_start > addr_end || addr_end >= MAX_PHYS_ADDR_END {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!(
                        "Invalid memory watchpoint range [0x{addr_start:06X}..=0x{addr_end:06X}]"
                    ),
                ));
            }
            let mask = access_mask & (ACCESS_READ | ACCESS_WRITE);
            if mask == 0 {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    "Memory watchpoint access_mask must include READ or WRITE".to_string(),
                ));
            }
            BreakpointKind::Memory {
                start_phys: addr_start,
                end_phys: addr_end,
                access_mask: mask,
                include_fetch: flags != 0,
            }
        }
        BP_KIND_IO => {
            if seg_or_port_start > off_or_port_end {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!("Invalid I/O port range [0x{seg_or_port_start:04X}..=0x{off_or_port_end:04X}]"),
                ));
            }
            let mask = access_mask & (ACCESS_READ | ACCESS_WRITE);
            if mask == 0 {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    "I/O breakpoint access_mask must include READ or WRITE".to_string(),
                ));
            }
            let target = match flags {
                IO_TARGET_ANY => IoTargetFilter::Any,
                IO_TARGET_ONBOARD => IoTargetFilter::Onboard,
                IO_TARGET_CBUS_ANY => IoTargetFilter::CbusAny,
                IO_TARGET_CBUS_SLOT => {
                    if int_ah_or_slot >= 8 {
                        return Err((
                            IPC_ERR_INVALID_ARG,
                            format!("Invalid C-Bus slot: {int_ah_or_slot} (expected 0..=7)"),
                        ));
                    }
                    IoTargetFilter::CbusSlot(int_ah_or_slot)
                }
                IO_TARGET_UNMAPPED => IoTargetFilter::Unmapped,
                other => {
                    return Err((
                        IPC_ERR_INVALID_ARG,
                        format!("Invalid I/O target filter: {other}"),
                    ));
                }
            };
            BreakpointKind::Io {
                port_start: seg_or_port_start,
                port_end: off_or_port_end,
                access_mask: mask,
                target,
            }
        }
        BP_KIND_SOFT_INT => BreakpointKind::SoftInt {
            int_num: int_or_irq,
            ah: ((flags & INT_FILTER_AH) != 0).then_some(int_ah_or_slot),
            ax: ((flags & INT_FILTER_AX) != 0).then_some(int_ax),
        },
        BP_KIND_IRQ => {
            if int_or_irq > 15 && int_or_irq != 0xFF {
                return Err((
                    IPC_ERR_INVALID_ARG,
                    format!("Invalid IRQ number: {int_or_irq} (expected 0..=15 or 0xFF)"),
                ));
            }
            let trig = if flags == 0 {
                IRQ_TRIGGER_DELIVERED
            } else {
                flags
            };
            BreakpointKind::Irq {
                irq: int_or_irq,
                on_raised: (trig & IRQ_TRIGGER_RAISED) != 0,
                on_delivered: (trig & IRQ_TRIGGER_DELIVERED) != 0,
            }
        }
        other => {
            return Err((
                IPC_ERR_INVALID_ARG,
                format!("Unknown breakpoint kind: {other}"),
            ));
        }
    };

    Ok((kind, enabled, temporary, ignore_count))
}

fn encode_trace_stats(s: TraceStats) -> Vec<u8> {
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

fn encode_trace_exec(entries: &[TraceExecEntry]) -> Vec<u8> {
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

fn encode_trace_io(entries: &[TraceIoEntry]) -> Vec<u8> {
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

fn encode_trace_int(entries: &[TraceIntEntry]) -> Vec<u8> {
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

fn encode_trace_dma(entries: &[TraceDmaEntry]) -> Vec<u8> {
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

fn capture_flags_from_wire(flags: u32) -> Result<FrameCaptureOptions, (i32, String)> {
    let unknown = flags & !CAP_KNOWN_MASK;
    if unknown != 0 {
        return Err((
            IPC_ERR_INVALID_ARG,
            format!("Unknown capture_flags bits set: 0x{unknown:08X}"),
        ));
    }
    Ok(FrameCaptureOptions {
        skip_render: (flags & CAP_SKIP_RENDER) != 0,
        include_tvram: (flags & CAP_TVRAM) != 0,
        include_palette: (flags & CAP_PALETTE) != 0,
        include_snapshot: (flags & CAP_SNAPSHOT) != 0,
        include_text_utf8: (flags & CAP_TEXT_UTF8) != 0,
    })
}

fn run_flags_from_wire(flags: u32) -> Result<RunOptions, (i32, String)> {
    let unknown = flags & !RUN_KNOWN_MASK;
    if unknown != 0 {
        return Err((
            IPC_ERR_INVALID_ARG,
            format!("Unknown run_flags bits set: 0x{unknown:08X}"),
        ));
    }
    Ok(RunOptions {
        stop_on_halt: (flags & RUN_STOP_ON_HALT) != 0,
        stop_on_cpu_reset: (flags & RUN_STOP_ON_CPU_RESET) != 0,
    })
}

fn read_u16(buf: &[u8], off: usize) -> Result<u16, (i32, String)> {
    let s = buf.get(off..off + 2).ok_or_else(|| {
        (
            IPC_ERR_INVALID_ARG,
            "Truncated u16 field in IPC payload".to_string(),
        )
    })?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(buf: &[u8], off: usize) -> Result<u32, (i32, String)> {
    let s = buf.get(off..off + 4).ok_or_else(|| {
        (
            IPC_ERR_INVALID_ARG,
            "Truncated u32 field in IPC payload".to_string(),
        )
    })?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_i32(buf: &[u8], off: usize) -> Result<i32, (i32, String)> {
    let s = buf.get(off..off + 4).ok_or_else(|| {
        (
            IPC_ERR_INVALID_ARG,
            "Truncated i32 field in IPC payload".to_string(),
        )
    })?;
    Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64(buf: &[u8], off: usize) -> Result<u64, (i32, String)> {
    let s = buf.get(off..off + 8).ok_or_else(|| {
        (
            IPC_ERR_INVALID_ARG,
            "Truncated u64 field in IPC payload".to_string(),
        )
    })?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_u8(buf: &[u8], off: usize) -> Result<u8, (i32, String)> {
    buf.get(off).copied().ok_or_else(|| {
        (
            IPC_ERR_INVALID_ARG,
            "Truncated u8 field in IPC payload".to_string(),
        )
    })
}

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
) -> Result<Vec<u8>, (i32, String)> {
    let p = &req.payload;
    match req.opcode {
        OP_STEP_FRAME => {
            let flags = read_u32(p, 0)?;
            let capture = capture_flags_from_wire(flags)?;
            let out = session.step_frame(capture);
            on_preview(out);
            Ok(encode_frame_meta(out))
        }
        OP_STEP_FRAMES => {
            let count = read_u32(p, 0)?;
            let flags = read_u32(p, 4)?;
            let capture = capture_flags_from_wire(flags)?;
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
            let raw = read_u32(p, 0)?;
            let kind = match raw {
                0 => ResetKind::Soft,
                1 => ResetKind::Hard,
                _ => {
                    return Err((
                        IPC_ERR_INVALID_ARG,
                        format!("Unknown reset kind: {raw} (expected 0=Soft or 1=Hard)"),
                    ))
                }
            };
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
            let total = session.core().total_cycles();
            Ok(encode_run_result(res, total))
        }
        OP_STEP_OVER => {
            let max_cycles = read_u64(p, 0)?;
            let res = session.step_over(max_cycles);
            let total = session.core().total_cycles();
            Ok(encode_run_result(res, total))
        }
        OP_RUN_CYCLES => {
            let max_cycles = read_u64(p, 0)?;
            let run_flags = read_u32(p, 8)?;
            let opts = run_flags_from_wire(run_flags)?;
            let res = session.run_cycles_with_options(max_cycles, opts);
            let total = session.core().total_cycles();
            Ok(encode_run_result(res, total))
        }
        OP_RUN_UNTIL_BREAK => {
            let max_frames = read_u32(p, 0)?;
            let capture_flags = read_u32(p, 4)?;
            let capture = capture_flags_from_wire(capture_flags)?;
            let res = session.run_until_break_with_preview(
                max_frames,
                capture,
                preview_every_n,
                on_preview,
            );
            let total = session.core().total_cycles();
            Ok(encode_run_result(res, total))
        }
        OP_PUSH_KEY => {
            let scan_code = read_u8(p, 0)?;
            let pressed = read_u8(p, 1)? != 0;
            let fire_cycle = read_u64(p, 4)?;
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
            let dx = read_i32(p, 0)?;
            let dy = read_i32(p, 4)?;
            session.push_mouse_move(dx, dy);
            Ok(Vec::new())
        }
        OP_PUSH_MOUSE_BUTTON => {
            let is_left = read_u8(p, 0)? != 0;
            let pressed = read_u8(p, 1)? != 0;
            session.push_mouse_button(is_left, pressed);
            Ok(Vec::new())
        }
        OP_CLEAR_PENDING_INPUTS => {
            session.clear_pending_inputs();
            Ok(Vec::new())
        }
        OP_INSERT_FLOPPY_BYTES => {
            let drive = read_u32(p, 0)? as usize;
            let wp = read_u8(p, 4)? != 0;
            let data = p
                .get(5..)
                .ok_or_else(|| (IPC_ERR_INVALID_ARG, "Missing floppy bytes".to_string()))?;
            session
                .insert_floppy_bytes(drive, data, None, wp)
                .map_err(|e| (IPC_ERR_INVALID_ARG, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_INSERT_FLOPPY_FILE => {
            let drive = read_u32(p, 0)? as usize;
            let wp = read_u8(p, 4)? != 0;
            let raw_path = p
                .get(5..)
                .ok_or_else(|| (IPC_ERR_INVALID_ARG, "Missing floppy path".to_string()))?;
            let path_str = std::str::from_utf8(raw_path)
                .map_err(|e| (IPC_ERR_UTF8, format!("Invalid UTF-8 path: {e}")))?;
            session
                .insert_floppy_file(drive, Path::new(path_str), wp)
                .map_err(|e| (IPC_ERR_IO, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_EJECT_FLOPPY => {
            let drive = read_u32(p, 0)? as usize;
            session
                .eject_floppy(drive)
                .map_err(|e| (IPC_ERR_INVALID_ARG, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_SET_FLOPPY_WP => {
            let drive = read_u32(p, 0)? as usize;
            let wp = read_u8(p, 4)? != 0;
            session
                .set_floppy_write_protected(drive, wp)
                .map_err(|e| (IPC_ERR_INVALID_ARG, format!("{e:#}")))?;
            Ok(Vec::new())
        }
        OP_READ_TEXT_SCREEN => {
            let include_when_off = read_u8(p, 0)? != 0;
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
            let capacity = read_u32(p, 0)? as usize;
            session.configure_archive(capacity);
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
        OP_ARCHIVE_GET_META => Ok(encode_frame_meta(archive_frame(session, p)?)),
        OP_ARCHIVE_GET_BGRA => Ok(encode_bgra_payload(&archive_frame(session, p)?.framebuffer)),
        OP_ARCHIVE_GET_AUDIO => Ok(encode_audio_payload(
            &archive_frame(session, p)?.audio_samples,
        )),
        OP_ARCHIVE_GET_TEXT => {
            let text = archive_frame(session, p)?
                .text_utf8
                .as_deref()
                .unwrap_or("");
            Ok(text.as_bytes().to_vec())
        }
        OP_ARCHIVE_EXPORT_DIR => {
            let dir_str = std::str::from_utf8(p)
                .map_err(|e| (IPC_ERR_UTF8, format!("Invalid UTF-8 directory path: {e}")))?;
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
            let addr24 = read_u32(p, 0)?;
            let len = read_u32(p, 4)? as usize;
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
            let addr24 = read_u32(p, 0)?;
            let data = p
                .get(4..)
                .ok_or_else(|| (IPC_ERR_INVALID_ARG, "Missing poke_phys payload".to_string()))?;
            session.poke_phys(addr24, data);
            Ok(Vec::new())
        }
        OP_PEEK_SEG_OFF => {
            let seg = read_u16(p, 0)?;
            let off = read_u16(p, 2)?;
            let len = read_u32(p, 4)? as usize;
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
            let seg = read_u16(p, 0)?;
            let off = read_u16(p, 2)?;
            let data = p.get(4..).ok_or_else(|| {
                (
                    IPC_ERR_INVALID_ARG,
                    "Missing poke_seg_off payload".to_string(),
                )
            })?;
            session.poke_seg_off(seg, off, data);
            Ok(Vec::new())
        }
        OP_READ_TVRAM => Ok(session.read_tvram().to_vec()),
        OP_READ_GRAM_PLANE => {
            let bank = read_u32(p, 0)? as usize;
            let plane = read_u32(p, 4)? as usize;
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
            let start_phys = read_u32(p, 0)?;
            let end_phys = read_u32(p, 4)?;
            let max_hits = read_u32(p, 8)? as usize;
            let pat_len = read_u32(p, 12)? as usize;
            let has_mask = read_u8(p, 16)? != 0;
            let pat_end = 17usize.saturating_add(pat_len);
            let pat = p.get(17..pat_end).ok_or_else(|| {
                (
                    IPC_ERR_INVALID_ARG,
                    "Truncated search pattern in IPC payload".to_string(),
                )
            })?;
            let mask = if has_mask {
                let mask_end = pat_end.saturating_add(pat_len);
                let m = p.get(pat_end..mask_end).ok_or_else(|| {
                    (
                        IPC_ERR_INVALID_ARG,
                        "Truncated search mask in IPC payload".to_string(),
                    )
                })?;
                Some(m)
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
            let seg = read_u16(p, 0)?;
            let off = read_u16(p, 2)?;
            let count = read_u32(p, 4)? as usize;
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
        OP_BP_ADD => {
            let (kind, enabled, temporary, ignore_count) = decode_bp_spec(p)?;
            let id = session
                .breakpoints_mut()
                .add(kind, enabled, temporary, ignore_count);
            Ok(id.to_le_bytes().to_vec())
        }
        OP_BP_REMOVE => {
            let id = read_u32(p, 0)?;
            if !session.breakpoints_mut().remove(id) {
                return Err((IPC_ERR_INVALID_ARG, format!("Breakpoint ID {id} not found")));
            }
            Ok(Vec::new())
        }
        OP_BP_SET_ENABLED => {
            let id = read_u32(p, 0)?;
            let enabled = read_u8(p, 4)? != 0;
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
        OP_TRACE_CONFIGURE => {
            let flags = read_u32(p, 0)?;
            let capacity = read_u32(p, 4)? as usize;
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
            let max_entries = read_u32(p, 0)? as usize;
            let items = session.trace_mut().drain_exec(max_entries);
            Ok(encode_trace_exec(&items))
        }
        OP_DRAIN_TRACE_IO => {
            let max_entries = read_u32(p, 0)? as usize;
            let items = session.trace_mut().drain_io(max_entries);
            Ok(encode_trace_io(&items))
        }
        OP_DRAIN_TRACE_INT => {
            let max_entries = read_u32(p, 0)? as usize;
            let items = session.trace_mut().drain_int(max_entries);
            Ok(encode_trace_int(&items))
        }
        OP_DRAIN_TRACE_DMA => {
            let max_entries = read_u32(p, 0)? as usize;
            let items = session.trace_mut().drain_dma(max_entries);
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
    payload: &[u8],
) -> Result<&'a FrameOutput, (i32, String)> {
    let index = read_u32(payload, 0)? as usize;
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
