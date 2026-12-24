// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_debug::{
    wire, Breakpoint, BreakpointKind, DebugSessionOptions, DiskActivityKind, FrameCaptureOptions,
    FrameOutput, HeadlessLoadOptions, ResetKind, RtcDateTime, RunOptions, RunResult, StopReason,
    TraceDmaEntry, TraceExecEntry, TraceIntEntry, TraceIoEntry, TraceStats,
};
use std::mem::size_of;

/// Monotonic C ABI version for `qutebee-ffi`.
/// Increment whenever an existing exported symbol signature or struct layout changes incompatibly.
pub const QB_FFI_ABI_VERSION: u32 = 3;

// --- ResetKind constants ---
pub const QB_RESET_SOFT: u32 = 0;
pub const QB_RESET_HARD: u32 = 1;

// --- FrameCaptureOptions bitmask flags ---
pub const QB_CAPTURE_NONE: u32 = 0;
pub const QB_CAPTURE_SKIP_RENDER: u32 = 1 << 0;
pub const QB_CAPTURE_TVRAM: u32 = 1 << 1;
pub const QB_CAPTURE_PALETTE: u32 = 1 << 2;
pub const QB_CAPTURE_SNAPSHOT: u32 = 1 << 3;
pub const QB_CAPTURE_TEXT_UTF8: u32 = 1 << 4;

// --- StopReason constants ---
pub const QB_STOP_FRAME_COMPLETE: u32 = 0;
pub const QB_STOP_CYCLE_BUDGET: u32 = 1;
pub const QB_STOP_STEP_COMPLETE: u32 = 2;
pub const QB_STOP_OBSERVER_BREAK: u32 = 3;
pub const QB_STOP_CPU_HALTED: u32 = 4;
pub const QB_STOP_CPU_RESET: u32 = 5;

// --- DiskActivityKind constants ---
pub const QB_DISK_ACTIVITY_IDLE: u8 = 0;
pub const QB_DISK_ACTIVITY_READ: u8 = 1;
pub const QB_DISK_ACTIVITY_WRITE: u8 = 2;

// --- Snapshot constants mirrored for cbindgen (verified against qutebee-core at compile time) ---
pub const SNAPSHOT_ABI_VERSION: u32 = 1;
pub const SNAPSHOT_CBUS_MAX_SLOTS: usize = 8;
pub const SNAPSHOT_NONE_U8: u8 = 0xFF;
pub const CPU_MODEL_V30: u8 = 0;
pub const CPU_MODEL_I286: u8 = 1;
pub const CBUS_KIND_EMPTY: u8 = 0;
pub const CBUS_KIND_SOUND86: u8 = 1;
pub const CBUS_KIND_SASI: u8 = 2;
pub const CBUS_KIND_IDE: u8 = 3;
pub const CBUS_KIND_MPU98II: u8 = 4;
pub const CBUS_KIND_CUSTOM: u8 = 5;

// --- Framebuffer & audio constants (verified against qutebee-core at compile time) ---
pub const QB_FB_WIDTH: u32 = 640;
pub const QB_FB_HEIGHT: u32 = 400;
pub const QB_AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const QB_AUDIO_CHANNELS: u32 = 2;

// --- D4: CPU register patch constants (mirrored for cbindgen & verified at compile time) ---
pub const CPU_PATCH_AX: u32 = 1 << 0;
pub const CPU_PATCH_BX: u32 = 1 << 1;
pub const CPU_PATCH_CX: u32 = 1 << 2;
pub const CPU_PATCH_DX: u32 = 1 << 3;
pub const CPU_PATCH_SP: u32 = 1 << 4;
pub const CPU_PATCH_BP: u32 = 1 << 5;
pub const CPU_PATCH_SI: u32 = 1 << 6;
pub const CPU_PATCH_DI: u32 = 1 << 7;
pub const CPU_PATCH_ES: u32 = 1 << 8;
pub const CPU_PATCH_CS: u32 = 1 << 9;
pub const CPU_PATCH_SS: u32 = 1 << 10;
pub const CPU_PATCH_DS: u32 = 1 << 11;
pub const CPU_PATCH_IP: u32 = 1 << 12;
pub const CPU_PATCH_FLAGS: u32 = 1 << 13;

// --- D4: VRAM size constants ---
pub const QB_TVRAM_SIZE: usize = 0x4000;
pub const QB_GRAM_PLANE_SIZE: usize = 0x8000;

// --- D4: RunOptions bitmask flags ---
pub const QB_RUN_NONE: u32 = 0;
pub const QB_RUN_STOP_ON_HALT: u32 = 1 << 0;
pub const QB_RUN_STOP_ON_CPU_RESET: u32 = 1 << 1;

// --- D4: Breakpoint / watchpoint constants ---
pub const QB_BP_KIND_EXEC_CS_IP: u32 = 1;
pub const QB_BP_KIND_EXEC_PHYS: u32 = 2;
pub const QB_BP_KIND_MEMORY: u32 = 3;
pub const QB_BP_KIND_IO: u32 = 4;
pub const QB_BP_KIND_SOFT_INT: u32 = 5;
pub const QB_BP_KIND_IRQ: u32 = 6;

pub const QB_ACCESS_READ: u8 = 1 << 0;
pub const QB_ACCESS_WRITE: u8 = 1 << 1;
pub const QB_ACCESS_READ_WRITE: u8 = QB_ACCESS_READ | QB_ACCESS_WRITE;

pub const QB_IO_TARGET_ANY: u8 = 0;
pub const QB_IO_TARGET_ONBOARD: u8 = 1;
pub const QB_IO_TARGET_CBUS_ANY: u8 = 2;
pub const QB_IO_TARGET_CBUS_SLOT: u8 = 3;
pub const QB_IO_TARGET_UNMAPPED: u8 = 4;

pub const QB_INT_FILTER_AH: u8 = 1 << 0;
pub const QB_INT_FILTER_AX: u8 = 1 << 1;

pub const QB_IRQ_TRIGGER_RAISED: u8 = 1 << 0;
pub const QB_IRQ_TRIGGER_DELIVERED: u8 = 1 << 1;

// --- D4: Trace constants ---
pub const QB_TRACE_NONE: u32 = 0;
pub const QB_TRACE_EXEC: u32 = 1 << 0;
pub const QB_TRACE_IO: u32 = 1 << 1;
pub const QB_TRACE_INT: u32 = 1 << 2;
pub const QB_TRACE_DMA: u32 = 1 << 3;
pub const QB_TRACE_ALL: u32 = QB_TRACE_EXEC | QB_TRACE_IO | QB_TRACE_INT | QB_TRACE_DMA;

pub const QB_TRACE_INT_SOFTWARE: u8 = 0;
pub const QB_TRACE_INT_IRQ_RAISED: u8 = 1;
pub const QB_TRACE_INT_IRQ_DELIVERED: u8 = 2;

pub const QB_TRACE_DMA_VERIFY: u8 = 0;
pub const QB_TRACE_DMA_WRITE_TO_MEM: u8 = 1;
pub const QB_TRACE_DMA_READ_FROM_MEM: u8 = 2;

const _: () = {
    assert!(SNAPSHOT_ABI_VERSION == qutebee_core::emu_api::SNAPSHOT_ABI_VERSION);
    assert!(SNAPSHOT_CBUS_MAX_SLOTS == qutebee_core::emu_api::SNAPSHOT_CBUS_MAX_SLOTS);
    assert!(SNAPSHOT_NONE_U8 == qutebee_core::emu_api::SNAPSHOT_NONE_U8);
    assert!(CPU_MODEL_V30 == qutebee_core::emu_api::CPU_MODEL_V30);
    assert!(CPU_MODEL_I286 == qutebee_core::emu_api::CPU_MODEL_I286);
    assert!(CBUS_KIND_EMPTY == qutebee_core::emu_api::CBUS_KIND_EMPTY);
    assert!(CBUS_KIND_SOUND86 == qutebee_core::emu_api::CBUS_KIND_SOUND86);
    assert!(CBUS_KIND_SASI == qutebee_core::emu_api::CBUS_KIND_SASI);
    assert!(CBUS_KIND_IDE == qutebee_core::emu_api::CBUS_KIND_IDE);
    assert!(CBUS_KIND_MPU98II == qutebee_core::emu_api::CBUS_KIND_MPU98II);
    assert!(CBUS_KIND_CUSTOM == qutebee_core::emu_api::CBUS_KIND_CUSTOM);
};

const _: () = {
    assert!(QB_RESET_SOFT == wire::RESET_SOFT);
    assert!(QB_RESET_HARD == wire::RESET_HARD);
    assert!(QB_CAPTURE_NONE == wire::CAP_NONE);
    assert!(QB_CAPTURE_SKIP_RENDER == wire::CAP_SKIP_RENDER);
    assert!(QB_CAPTURE_TVRAM == wire::CAP_TVRAM);
    assert!(QB_CAPTURE_PALETTE == wire::CAP_PALETTE);
    assert!(QB_CAPTURE_SNAPSHOT == wire::CAP_SNAPSHOT);
    assert!(QB_CAPTURE_TEXT_UTF8 == wire::CAP_TEXT_UTF8);
    assert!(QB_STOP_FRAME_COMPLETE == wire::STOP_FRAME_COMPLETE);
    assert!(QB_STOP_CYCLE_BUDGET == wire::STOP_CYCLE_BUDGET);
    assert!(QB_STOP_STEP_COMPLETE == wire::STOP_STEP_COMPLETE);
    assert!(QB_STOP_OBSERVER_BREAK == wire::STOP_OBSERVER_BREAK);
    assert!(QB_STOP_CPU_HALTED == wire::STOP_CPU_HALTED);
    assert!(QB_STOP_CPU_RESET == wire::STOP_CPU_RESET);
    assert!(QB_DISK_ACTIVITY_IDLE == wire::DISK_ACTIVITY_IDLE);
    assert!(QB_DISK_ACTIVITY_READ == wire::DISK_ACTIVITY_READ);
    assert!(QB_DISK_ACTIVITY_WRITE == wire::DISK_ACTIVITY_WRITE);
    assert!(QB_RUN_NONE == wire::RUN_NONE);
    assert!(QB_RUN_STOP_ON_HALT == wire::RUN_STOP_ON_HALT);
    assert!(QB_RUN_STOP_ON_CPU_RESET == wire::RUN_STOP_ON_CPU_RESET);
    assert!(QB_BP_KIND_EXEC_CS_IP == wire::BP_KIND_EXEC_CS_IP);
    assert!(QB_BP_KIND_EXEC_PHYS == wire::BP_KIND_EXEC_PHYS);
    assert!(QB_BP_KIND_MEMORY == wire::BP_KIND_MEMORY);
    assert!(QB_BP_KIND_IO == wire::BP_KIND_IO);
    assert!(QB_BP_KIND_SOFT_INT == wire::BP_KIND_SOFT_INT);
    assert!(QB_BP_KIND_IRQ == wire::BP_KIND_IRQ);
    assert!(QB_IO_TARGET_ANY == wire::IO_TARGET_ANY);
    assert!(QB_IO_TARGET_ONBOARD == wire::IO_TARGET_ONBOARD);
    assert!(QB_IO_TARGET_CBUS_ANY == wire::IO_TARGET_CBUS_ANY);
    assert!(QB_IO_TARGET_CBUS_SLOT == wire::IO_TARGET_CBUS_SLOT);
    assert!(QB_IO_TARGET_UNMAPPED == wire::IO_TARGET_UNMAPPED);
    assert!(QB_INT_FILTER_AH == wire::INT_FILTER_AH);
    assert!(QB_INT_FILTER_AX == wire::INT_FILTER_AX);
    assert!(QB_IRQ_TRIGGER_RAISED == wire::IRQ_TRIGGER_RAISED);
    assert!(QB_IRQ_TRIGGER_DELIVERED == wire::IRQ_TRIGGER_DELIVERED);
};

const _: () = {
    assert!(QB_FB_WIDTH == qutebee_core::types::PC98_FB_WIDTH);
    assert!(QB_FB_HEIGHT == qutebee_core::types::PC98_FB_HEIGHT);
    assert!(QB_AUDIO_SAMPLE_RATE == qutebee_core::types::SAMPLE_RATE as u32);
};

const _: () = {
    assert!(CPU_PATCH_AX == qutebee_core::emu_api::CPU_PATCH_AX);
    assert!(CPU_PATCH_BX == qutebee_core::emu_api::CPU_PATCH_BX);
    assert!(CPU_PATCH_CX == qutebee_core::emu_api::CPU_PATCH_CX);
    assert!(CPU_PATCH_DX == qutebee_core::emu_api::CPU_PATCH_DX);
    assert!(CPU_PATCH_SP == qutebee_core::emu_api::CPU_PATCH_SP);
    assert!(CPU_PATCH_BP == qutebee_core::emu_api::CPU_PATCH_BP);
    assert!(CPU_PATCH_SI == qutebee_core::emu_api::CPU_PATCH_SI);
    assert!(CPU_PATCH_DI == qutebee_core::emu_api::CPU_PATCH_DI);
    assert!(CPU_PATCH_ES == qutebee_core::emu_api::CPU_PATCH_ES);
    assert!(CPU_PATCH_CS == qutebee_core::emu_api::CPU_PATCH_CS);
    assert!(CPU_PATCH_SS == qutebee_core::emu_api::CPU_PATCH_SS);
    assert!(CPU_PATCH_DS == qutebee_core::emu_api::CPU_PATCH_DS);
    assert!(CPU_PATCH_IP == qutebee_core::emu_api::CPU_PATCH_IP);
    assert!(CPU_PATCH_FLAGS == qutebee_core::emu_api::CPU_PATCH_FLAGS);
};

const _: () = {
    assert!(QB_GRAM_PLANE_SIZE == qutebee_core::emu_api::PC98_GRAM_PLANE_SIZE);
};

/// Status code returned by `qutebee-ffi` C ABI functions.
/// `QB_OK (0)` indicates success; negative values indicate errors (details via `qb_last_error_message`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub enum QbStatus {
    QB_OK = 0,
    QB_ERR_INVALID_ARG = -1,
    QB_ERR_NULL_PTR = -2,
    QB_ERR_IO = -3,
    QB_ERR_CONFIG = -4,
    QB_ERR_INVALID_STATE = -5,
    QB_ERR_BUFFER_TOO_SMALL = -6,
    QB_ERR_INTERNAL_PANIC = -7,
    QB_ERR_UTF8 = -8,
    QB_ERR_UNSUPPORTED = -9,
}

/// Deterministic RTC base date/time (`#[repr(C)]`, 24 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QbRtcDateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl Default for QbRtcDateTime {
    fn default() -> Self {
        let dt = RtcDateTime::default();
        Self {
            year: dt.year,
            month: dt.month,
            day: dt.day,
            hour: dt.hour,
            minute: dt.minute,
            second: dt.second,
        }
    }
}

/// Session creation options (`#[repr(C)]`, 40 bytes).
/// Initialize with `qb_session_options_default()` before modifying individual fields.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QbSessionOptions {
    /// Must be `0` or `sizeof(QbSessionOptions)` for ABI layout validation.
    pub struct_size: u32,
    /// Non-zero to enable deterministic RTC starting at `rtc_datetime`.
    pub use_deterministic_rtc: u8,
    /// Non-zero for non-destructive disk mode (default: `1`).
    pub disk_readonly: u8,
    /// Non-zero to force FDD hardware write-protect tab ON (default: `0`).
    pub fdd_force_write_protect: u8,
    /// Non-zero to skip SoundFont 2 (`.sf2`) loading (default: `0`).
    pub skip_sf2: u8,
    /// Non-zero to disable Sound86/MPU-PC98II synthesis (default: `0`).
    pub disable_audio_synth: u8,
    pub _pad0: [u8; 3],
    /// Deterministic RTC base epoch (used only when `use_deterministic_rtc != 0`).
    pub rtc_datetime: QbRtcDateTime,
    /// In-memory `FrameArchive` capacity (`0` = disabled).
    pub archive_capacity: u32,
}

impl QbSessionOptions {
    pub(crate) fn to_debug_options(self) -> Result<DebugSessionOptions, (QbStatus, String)> {
        let expected = size_of::<Self>() as u32;
        if self.struct_size != 0 && self.struct_size != expected {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!(
                    "QbSessionOptions.struct_size mismatch: expected {expected} (or 0), got {}",
                    self.struct_size
                ),
            ));
        }

        let deterministic_rtc = if self.use_deterministic_rtc != 0 {
            let dt = self.rtc_datetime;
            let rtc = RtcDateTime {
                year: dt.year,
                month: dt.month,
                day: dt.day,
                hour: dt.hour,
                minute: dt.minute,
                second: dt.second,
            };
            if !rtc.is_valid() {
                return Err((
                    QbStatus::QB_ERR_INVALID_ARG,
                    format!(
                        "Invalid deterministic RTC datetime: {:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                        dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
                    ),
                ));
            }
            Some(rtc)
        } else {
            None
        };

        Ok(DebugSessionOptions {
            load: HeadlessLoadOptions {
                deterministic_rtc,
                disk_readonly: self.disk_readonly != 0,
                fdd_force_write_protect: self.fdd_force_write_protect != 0,
                skip_sf2: self.skip_sf2 != 0,
                disable_audio_synth: self.disable_audio_synth != 0,
            },
            archive_capacity: self.archive_capacity as usize,
        })
    }
}

impl Default for QbSessionOptions {
    fn default() -> Self {
        let defaults = DebugSessionOptions::default();
        Self {
            struct_size: size_of::<Self>() as u32,
            use_deterministic_rtc: 0,
            disk_readonly: u8::from(defaults.load.disk_readonly),
            fdd_force_write_protect: u8::from(defaults.load.fdd_force_write_protect),
            skip_sf2: u8::from(defaults.load.skip_sf2),
            disable_audio_synth: u8::from(defaults.load.disable_audio_synth),
            _pad0: [0; 3],
            rtc_datetime: QbRtcDateTime::default(),
            archive_capacity: defaults.archive_capacity as u32,
        }
    }
}

/// Summary metadata returned by `qb_step_frame` / `qb_step_frames` (`#[repr(C)]`, 56 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct QbFrameMeta {
    pub frame_number: u64,
    pub total_cycles: u64,
    pub executed_instructions: u64,
    pub executed_cycles: u64,
    pub target_frame_rate_hz: f64,
    /// One of `QB_STOP_*`.
    pub stop_reason: u32,
    /// Breakpoint ID when `stop_reason == QB_STOP_OBSERVER_BREAK`, otherwise `0`.
    pub break_id: u32,
    /// Per-drive FDD activity (`QB_DISK_ACTIVITY_*`).
    pub fdd_activity: [u8; 2],
    /// Per-drive HDD activity (`QB_DISK_ACTIVITY_*`).
    pub hdd_activity: [u8; 2],
    pub _pad: [u8; 4],
}

impl QbFrameMeta {
    pub(crate) fn from_frame_output(out: &FrameOutput) -> Self {
        let (stop_reason, break_id) = stop_reason_to_c(out.run_result.stop_reason);
        Self {
            frame_number: out.frame_number,
            total_cycles: out.total_cycles,
            executed_instructions: out.run_result.executed_instructions,
            executed_cycles: out.run_result.executed_cycles,
            target_frame_rate_hz: out.target_frame_rate_hz,
            stop_reason,
            break_id,
            fdd_activity: [
                disk_activity_to_c(out.fdd_activity[0]),
                disk_activity_to_c(out.fdd_activity[1]),
            ],
            hdd_activity: [
                disk_activity_to_c(out.hdd_activity[0]),
                disk_activity_to_c(out.hdd_activity[1]),
            ],
            _pad: [0; 4],
        }
    }
}

/// Summary returned by fine-grained execution calls (`qb_step_instruction`, `qb_step_over`,
/// `qb_run_cycles`, `qb_run_until_break`) (`#[repr(C)]`, 32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QbRunResult {
    pub executed_instructions: u64,
    pub executed_cycles: u64,
    pub total_cycles: u64,
    /// One of `QB_STOP_*`.
    pub stop_reason: u32,
    /// Breakpoint ID when `stop_reason == QB_STOP_OBSERVER_BREAK`, otherwise `0`.
    pub break_id: u32,
}

impl QbRunResult {
    pub(crate) fn from_run_result(res: RunResult, total_cycles: u64) -> Self {
        let (stop_reason, break_id) = stop_reason_to_c(res.stop_reason);
        Self {
            executed_instructions: res.executed_instructions,
            executed_cycles: res.executed_cycles,
            total_cycles,
            stop_reason,
            break_id,
        }
    }
}

/// Breakpoint or watchpoint specification passed to `qb_bp_add` (`#[repr(C)]`, 40 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QbBreakpointSpec {
    /// One of `QB_BP_KIND_*`.
    pub kind: u32,
    /// Bitmask of `QB_ACCESS_READ` / `QB_ACCESS_WRITE` (used for Memory and Io).
    pub access_mask: u8,
    /// Non-zero for one-shot breakpoint (automatically removed on break).
    pub temporary: u8,
    /// Non-zero to register as enabled.
    pub enabled: u8,
    /// Kind-specific flags:
    /// - Memory: non-zero to include instruction fetch accesses (`0` = data accesses only).
    /// - Io: one of `QB_IO_TARGET_*`.
    /// - SoftInt: bitmask of `QB_INT_FILTER_AH` / `QB_INT_FILTER_AX`.
    /// - Irq: bitmask of `QB_IRQ_TRIGGER_RAISED` / `QB_IRQ_TRIGGER_DELIVERED` (`0` defaults to delivered).
    pub flags: u8,
    /// Number of matching hits to ignore before breaking (`0` = break on first hit).
    pub ignore_count: u32,
    /// Physical address (`ExecPhys`) or inclusive start physical address (`Memory`).
    pub addr_start: u32,
    /// Inclusive end physical address (`Memory`).
    pub addr_end: u32,
    /// Code segment (`ExecCsIp`) or inclusive start I/O port (`Io`).
    pub seg_or_port_start: u16,
    /// Instruction pointer (`ExecCsIp`) or inclusive end I/O port (`Io`).
    pub off_or_port_end: u16,
    /// Expected `AX` value (`SoftInt` when `QB_INT_FILTER_AX` is set).
    pub int_ax: u16,
    /// Interrupt number (`SoftInt`, `0..=255`) or IRQ line (`Irq`, `0..=15` or `0xFF` for any).
    pub int_or_irq: u8,
    /// Expected `AH` value (`SoftInt` when `QB_INT_FILTER_AH` is set), or C-Bus slot (`0..=7`) for `QB_IO_TARGET_CBUS_SLOT`.
    pub int_ah_or_slot: u8,
    /// Reserved for future expansion; must be zero.
    pub _reserved: [u32; 3],
}

impl QbBreakpointSpec {
    pub(crate) fn from_debug(bp: Breakpoint) -> Self {
        let f = wire::WireBreakpointFields::from_debug(bp);
        Self {
            kind: f.kind,
            access_mask: f.access_mask,
            temporary: u8::from(f.temporary),
            enabled: u8::from(f.enabled),
            flags: f.flags,
            ignore_count: f.ignore_count,
            addr_start: f.addr_start,
            addr_end: f.addr_end,
            seg_or_port_start: f.seg_or_port_start,
            off_or_port_end: f.off_or_port_end,
            int_ax: f.int_ax,
            int_or_irq: f.int_or_irq,
            int_ah_or_slot: f.int_ah_or_slot,
            _reserved: [0; 3],
        }
    }

    pub(crate) fn to_debug_kind(self) -> Result<BreakpointKind, (QbStatus, String)> {
        if self._reserved != [0; 3] {
            return Err((
                QbStatus::QB_ERR_INVALID_ARG,
                format!(
                    "QbBreakpointSpec._reserved must be [0, 0, 0], got {:?}",
                    self._reserved
                ),
            ));
        }
        wire::WireBreakpointFields {
            kind: self.kind,
            access_mask: self.access_mask,
            temporary: self.temporary != 0,
            enabled: self.enabled != 0,
            flags: self.flags,
            ignore_count: self.ignore_count,
            addr_start: self.addr_start,
            addr_end: self.addr_end,
            seg_or_port_start: self.seg_or_port_start,
            off_or_port_end: self.off_or_port_end,
            int_ax: self.int_ax,
            int_or_irq: self.int_or_irq,
            int_ah_or_slot: self.int_ah_or_slot,
        }
        .to_debug_kind()
        .map_err(|msg| (QbStatus::QB_ERR_INVALID_ARG, msg))
    }
}

/// Breakpoint metadata returned by `qb_bp_list` (`#[repr(C)]`, 56 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QbBreakpointInfo {
    pub id: u32,
    pub _pad: u32,
    pub hit_count: u64,
    pub spec: QbBreakpointSpec,
}

impl QbBreakpointInfo {
    pub(crate) fn from_debug(bp: Breakpoint) -> Self {
        Self {
            id: bp.id,
            _pad: 0,
            hit_count: bp.hit_count,
            spec: QbBreakpointSpec::from_debug(bp),
        }
    }
}

/// Instruction execution trace record (`#[repr(C)]`, 24 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QbTraceExecEntry {
    pub total_cycles: u64,
    pub phys_pc: u32,
    pub cs: u16,
    pub ip: u16,
    pub instr_cycles: u32,
    pub opcode: u8,
    pub _pad: [u8; 3],
}

impl From<TraceExecEntry> for QbTraceExecEntry {
    fn from(e: TraceExecEntry) -> Self {
        Self {
            total_cycles: e.total_cycles,
            phys_pc: e.phys_pc,
            cs: e.cs,
            ip: e.ip,
            instr_cycles: e.instr_cycles,
            opcode: e.opcode,
            _pad: [0; 3],
        }
    }
}

/// I/O port access trace record (`#[repr(C)]`, 16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QbTraceIoEntry {
    pub total_cycles: u64,
    pub port: u16,
    pub value: u16,
    pub width: u8,
    pub is_write: u8,
    pub target_kind: u8,
    pub cbus_slot: u8,
}

impl From<TraceIoEntry> for QbTraceIoEntry {
    fn from(e: TraceIoEntry) -> Self {
        Self {
            total_cycles: e.total_cycles,
            port: e.port,
            value: e.value,
            width: e.width,
            is_write: e.is_write,
            target_kind: e.target_kind,
            cbus_slot: e.cbus_slot,
        }
    }
}

/// Software INT / hardware IRQ trace record (`#[repr(C)]`, 16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QbTraceIntEntry {
    pub total_cycles: u64,
    pub cs: u16,
    pub ip: u16,
    pub ax: u16,
    pub int_num: u8,
    /// One of `QB_TRACE_INT_*`.
    pub kind: u8,
}

impl From<TraceIntEntry> for QbTraceIntEntry {
    fn from(e: TraceIntEntry) -> Self {
        Self {
            total_cycles: e.total_cycles,
            cs: e.cs,
            ip: e.ip,
            ax: e.ax,
            int_num: e.int_num,
            kind: e.kind,
        }
    }
}

/// 8237A DMA transfer trace record (`#[repr(C)]`, 16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QbTraceDmaEntry {
    pub total_cycles: u64,
    pub phys_addr24: u32,
    pub ch: u8,
    pub byte_val: u8,
    /// One of `QB_TRACE_DMA_*`.
    pub dir: u8,
    pub is_tc: u8,
}

impl From<TraceDmaEntry> for QbTraceDmaEntry {
    fn from(e: TraceDmaEntry) -> Self {
        Self {
            total_cycles: e.total_cycles,
            phys_addr24: e.phys_addr24,
            ch: e.ch,
            byte_val: e.byte_val,
            dir: e.dir,
            is_tc: e.is_tc,
        }
    }
}

/// Trace ring-buffer status summary (`#[repr(C)]`, 56 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QbTraceStats {
    pub flags: u32,
    pub capacity: u32,
    pub exec_len: u32,
    pub io_len: u32,
    pub int_len: u32,
    pub dma_len: u32,
    pub dropped_exec: u64,
    pub dropped_io: u64,
    pub dropped_int: u64,
    pub dropped_dma: u64,
}

impl From<TraceStats> for QbTraceStats {
    fn from(s: TraceStats) -> Self {
        Self {
            flags: s.flags,
            capacity: s.capacity as u32,
            exec_len: s.exec_len as u32,
            io_len: s.io_len as u32,
            int_len: s.int_len as u32,
            dma_len: s.dma_len as u32,
            dropped_exec: s.dropped_exec,
            dropped_io: s.dropped_io,
            dropped_int: s.dropped_int,
            dropped_dma: s.dropped_dma,
        }
    }
}

pub(crate) fn stop_reason_to_c(reason: StopReason) -> (u32, u32) {
    wire::stop_reason_to_wire(reason)
}

pub(crate) fn disk_activity_to_c(kind: DiskActivityKind) -> u8 {
    wire::disk_activity_to_wire(kind)
}

pub(crate) fn capture_flags_to_options(
    flags: u32,
) -> Result<FrameCaptureOptions, (QbStatus, String)> {
    wire::capture_flags_from_wire(flags).map_err(|msg| (QbStatus::QB_ERR_INVALID_ARG, msg))
}

pub(crate) fn reset_kind_from_c(kind: u32) -> Result<ResetKind, (QbStatus, String)> {
    wire::reset_kind_from_wire(kind).map_err(|msg| (QbStatus::QB_ERR_INVALID_ARG, msg))
}

pub(crate) fn run_flags_to_options(flags: u32) -> Result<RunOptions, (QbStatus, String)> {
    wire::run_flags_from_wire(flags).map_err(|msg| (QbStatus::QB_ERR_INVALID_ARG, msg))
}
