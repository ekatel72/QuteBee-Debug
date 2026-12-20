// SPDX-License-Identifier: GPL-2.0-or-later

mod codec;
mod dispatch;
mod framing;

pub use crate::wire::stop_reason_to_wire;
pub use codec::{
    decode_step_stop_reason, encode_frame_meta, encode_run_result, is_stepping_opcode,
};
pub use dispatch::dispatch_session_command;
pub use framing::{encode_hello_response, read_frame, write_frame, IpcControlState, IpcFrame};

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

/// Wire value for `StopReason::ObserverBreak` (matches `QB_STOP_OBSERVER_BREAK` in `qutebee-ffi`).
pub const STOP_REASON_OBSERVER_BREAK: u32 = crate::wire::STOP_OBSERVER_BREAK;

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
