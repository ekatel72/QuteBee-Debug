// SPDX-License-Identifier: GPL-2.0-or-later

use crate::machine::{modules::disk::hdd::DiskActivityKind, RunResult, SystemSnapshot};
use std::sync::{Condvar, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmuInputKind {
    None,
    Key,
    MouseMove,
    MouseLeft,
    MouseRight,
    Quit,
    Debug1,
    Debug2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmuInputEvent {
    pub kind: EmuInputKind,
    pub timestamp_ms: u64,
    pub fire_cycle: u64,
    pub scan_code: u8,
    pub pressed: bool,
    pub x_rel: i32,
    pub y_rel: i32,
}

impl EmuInputEvent {
    /// Deterministic keyboard event (`scan_code` in PC-98 7-bit format `0x00..=0x7F`).
    pub const fn key(scan_code: u8, pressed: bool, fire_cycle: u64) -> Self {
        Self {
            kind: EmuInputKind::Key,
            timestamp_ms: 0,
            fire_cycle,
            scan_code: scan_code & 0x7F,
            pressed,
            x_rel: 0,
            y_rel: 0,
        }
    }

    /// Deterministic relative bus-mouse motion event.
    pub const fn mouse_move(x_rel: i32, y_rel: i32) -> Self {
        Self {
            kind: EmuInputKind::MouseMove,
            timestamp_ms: 0,
            fire_cycle: 0,
            scan_code: 0,
            pressed: false,
            x_rel,
            y_rel,
        }
    }

    /// Deterministic bus-mouse button event (`left == true` for left button, `false` for right).
    pub const fn mouse_button(left: bool, pressed: bool) -> Self {
        Self {
            kind: if left {
                EmuInputKind::MouseLeft
            } else {
                EmuInputKind::MouseRight
            },
            timestamp_ms: 0,
            fire_cycle: 0,
            scan_code: 0,
            pressed,
            x_rel: 0,
            y_rel: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameBuffer {
    pub pixels: Vec<u32>,
    pub stride: usize,
    pub width: u32,
    pub height: u32,
}

impl FrameBuffer {
    /// Returns an empty zero-sized framebuffer (used when `FrameCaptureOptions::skip_render` is true).
    pub fn empty() -> Self {
        Self {
            pixels: Vec::new(),
            stride: 0,
            width: 0,
            height: 0,
        }
    }
}

/// Optional extra payloads attached to `FrameOutput` for analysis / replay / diagnostics.
/// Default is all `false` so interactive GUI frames pay zero copy overhead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct FrameCaptureOptions {
    pub include_tvram: bool,
    pub include_palette: bool,
    pub include_snapshot: bool,
    pub include_text_utf8: bool,
    /// When `true`, skips GDC software pixel rendering (`render_screen()`) and returns `FrameBuffer::empty()`.
    pub skip_render: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePalette {
    pub analog_16color: bool,
    pub degpal: [u8; 4],
    /// `[index][0=G, 1=R, 2=B]` (`0..=15`).
    pub anapal_grb: [[u8; 3]; 16],
}

/// Complete package produced by one frame execution at the `EmuCore` boundary.
///
/// - End-user GUI (`src-gui`) consumes `framebuffer`, `audio_samples`, and disk activity directly.
/// - Analysis forks store `FrameOutput` into ring buffers or temporary files (PNG/WAV/JSON/dumps)
///   without real-time pacing.
#[derive(Clone, Debug)]
pub struct FrameOutput {
    pub run_result: RunResult,
    pub frame_number: u64,
    pub total_cycles: u64,
    pub target_frame_rate_hz: f64,
    pub framebuffer: FrameBuffer,
    pub audio_samples: Vec<f32>,
    pub fdd_activity: [DiskActivityKind; 2],
    pub hdd_activity: [DiskActivityKind; 2],
    pub tvram: Option<Vec<u8>>,
    pub palette: Option<FramePalette>,
    pub snapshot: Option<SystemSnapshot>,
    pub text_utf8: Option<String>,
}

pub struct FrameSyncState {
    pub main_done: bool,
}

pub struct FrameSync {
    pub cond: Condvar,
    pub state: Mutex<FrameSyncState>,
}

impl FrameSync {
    pub fn new() -> Self {
        Self {
            cond: Condvar::new(),
            state: Mutex::new(FrameSyncState { main_done: true }),
        }
    }

    pub fn wait_main_done(&self) {
        let mut st = self.state.lock().unwrap();
        while !st.main_done {
            st = self.cond.wait(st).unwrap();
        }
        st.main_done = false;
    }

    pub fn notify_main_done(&self) {
        let mut st = self.state.lock().unwrap();
        st.main_done = true;
        self.cond.notify_one();
    }
}

impl Default for FrameSync {
    fn default() -> Self {
        Self::new()
    }
}
