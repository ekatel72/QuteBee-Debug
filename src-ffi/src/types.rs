// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_debug::{
    DebugSessionOptions, DiskActivityKind, FrameCaptureOptions, FrameOutput, HeadlessLoadOptions,
    ResetKind, RtcDateTime, StopReason,
};
use std::mem::size_of;

/// Monotonic C ABI version for `qutebee-ffi`.
/// Increment whenever an existing exported symbol signature or struct layout changes incompatibly.
pub const QB_FFI_ABI_VERSION: u32 = 2;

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

pub(crate) const QB_CAPTURE_KNOWN_MASK: u32 = QB_CAPTURE_SKIP_RENDER
    | QB_CAPTURE_TVRAM
    | QB_CAPTURE_PALETTE
    | QB_CAPTURE_SNAPSHOT
    | QB_CAPTURE_TEXT_UTF8;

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

// --- Framebuffer & audio constants (verified against qutebee-core at compile time) ---
pub const QB_FB_WIDTH: u32 = 640;
pub const QB_FB_HEIGHT: u32 = 400;
pub const QB_AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const QB_AUDIO_CHANNELS: u32 = 2;

const _: () = {
    assert!(QB_FB_WIDTH == qutebee_core::types::PC98_FB_WIDTH);
    assert!(QB_FB_HEIGHT == qutebee_core::types::PC98_FB_HEIGHT);
    assert!(QB_AUDIO_SAMPLE_RATE == qutebee_core::types::SAMPLE_RATE as u32);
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
            if !(1..=12).contains(&dt.month)
                || !(1..=31).contains(&dt.day)
                || dt.hour > 23
                || dt.minute > 59
                || dt.second > 59
            {
                return Err((
                    QbStatus::QB_ERR_INVALID_ARG,
                    format!(
                        "Invalid deterministic RTC datetime: {:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                        dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
                    ),
                ));
            }
            Some(RtcDateTime {
                year: dt.year,
                month: dt.month,
                day: dt.day,
                hour: dt.hour,
                minute: dt.minute,
                second: dt.second,
            })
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

pub(crate) fn stop_reason_to_c(reason: StopReason) -> (u32, u32) {
    match reason {
        StopReason::FrameComplete => (QB_STOP_FRAME_COMPLETE, 0),
        StopReason::CycleBudget => (QB_STOP_CYCLE_BUDGET, 0),
        StopReason::StepComplete => (QB_STOP_STEP_COMPLETE, 0),
        StopReason::ObserverBreak(id) => (QB_STOP_OBSERVER_BREAK, id),
        StopReason::CpuHalted => (QB_STOP_CPU_HALTED, 0),
        StopReason::CpuReset => (QB_STOP_CPU_RESET, 0),
    }
}

pub(crate) fn disk_activity_to_c(kind: DiskActivityKind) -> u8 {
    match kind {
        DiskActivityKind::Idle => QB_DISK_ACTIVITY_IDLE,
        DiskActivityKind::Read => QB_DISK_ACTIVITY_READ,
        DiskActivityKind::Write => QB_DISK_ACTIVITY_WRITE,
    }
}

pub(crate) fn capture_flags_to_options(
    flags: u32,
) -> Result<FrameCaptureOptions, (QbStatus, String)> {
    let unknown = flags & !QB_CAPTURE_KNOWN_MASK;
    if unknown != 0 {
        return Err((
            QbStatus::QB_ERR_INVALID_ARG,
            format!("Unknown capture_flags bits set: 0x{unknown:08X}"),
        ));
    }
    Ok(FrameCaptureOptions {
        skip_render: (flags & QB_CAPTURE_SKIP_RENDER) != 0,
        include_tvram: (flags & QB_CAPTURE_TVRAM) != 0,
        include_palette: (flags & QB_CAPTURE_PALETTE) != 0,
        include_snapshot: (flags & QB_CAPTURE_SNAPSHOT) != 0,
        include_text_utf8: (flags & QB_CAPTURE_TEXT_UTF8) != 0,
    })
}

pub(crate) fn reset_kind_from_c(kind: u32) -> Result<ResetKind, (QbStatus, String)> {
    match kind {
        QB_RESET_SOFT => Ok(ResetKind::Soft),
        QB_RESET_HARD => Ok(ResetKind::Hard),
        other => Err((
            QbStatus::QB_ERR_INVALID_ARG,
            format!("Invalid reset_kind: {other} (expected QB_RESET_SOFT=0 or QB_RESET_HARD=1)"),
        )),
    }
}
