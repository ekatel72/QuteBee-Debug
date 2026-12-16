// SPDX-License-Identifier: GPL-2.0-or-later

use crate::breakpoints::{
    BreakpointTable, DebugEngineState, ExecIntObserver, ExecOnlyObserver, FullDebugObserver,
    ObserverTier, INTERNAL_STEP_OVER_BP_ID,
};
use crate::config_loader::{load_machine_config, HeadlessLoadOptions};
use crate::disasm::{decode_one, disassemble_from_core, DisasmInstruction};
use crate::frame_archive::FrameArchive;
use crate::memory_search::{search_memory_phys, search_memory_seg_off};
use crate::trace::TraceRecorder;
use anyhow::{anyhow, bail, Result};
use qutebee_core::emu_api::{
    CpuRegPatch, EmuCore, ExecutionObserver, FrameCaptureOptions, FrameOutput, ResetKind,
    RtcClockSource, RunOptions, RunResult, StopReason, SystemSnapshot, CPU_PATCH_CS, CPU_PATCH_IP,
    PC98_GRAM_PLANE_SIZE,
};
use qutebee_core::machine::MachineConfig;
use qutebee_core::sync_state::EmuInputEvent;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

/// Construction options for `DebugSession`.
#[derive(Debug, Clone, Default)]
pub struct DebugSessionOptions {
    pub load: HeadlessLoadOptions,
    /// Number of recent `FrameOutput` items retained in `FrameArchive` (`0` = disabled).
    pub archive_capacity: usize,
}

/// Stateful headless/controllable PC-9801 analysis session wrapping `EmuCore`.
pub struct DebugSession {
    core: EmuCore,
    initial_config: MachineConfig,
    config_path: Option<PathBuf>,
    disk_readonly: bool,
    last_frame: Option<FrameOutput>,
    archive: Option<FrameArchive>,
    debug_state: DebugEngineState,
}

impl DebugSession {
    /// Creates a new session by loading `config.toml` with headless/non-destructive options.
    pub fn from_config(config_path: &Path, opts: DebugSessionOptions) -> Result<Self> {
        let loaded = load_machine_config(config_path, &opts.load)?;
        Self::from_machine_config(
            loaded.machine,
            loaded.config_path,
            opts.load.disk_readonly,
            opts.archive_capacity,
        )
    }

    /// Creates a new session directly from a pre-built `MachineConfig`.
    /// When `disk_readonly == true`, FDD backing paths are cleared and HDD CoW overlay is forced
    /// regardless of how `machine_config` was constructed.
    pub fn from_machine_config(
        mut machine_config: MachineConfig,
        config_path: Option<PathBuf>,
        disk_readonly: bool,
        archive_capacity: usize,
    ) -> Result<Self> {
        if disk_readonly {
            if let Some(ref mut fdd) = machine_config.pc98.fd0_data {
                fdd.path = None;
            }
            if let Some(ref mut fdd) = machine_config.pc98.fd1_data {
                fdd.path = None;
            }
            machine_config.pc98.hdd_cow_overlay = true;
        }
        let mut core = EmuCore::new();
        core.init_machine(machine_config.clone())
            .map_err(|e| anyhow!(e))?;
        let archive = (archive_capacity > 0).then(|| FrameArchive::new(archive_capacity));
        Ok(Self {
            core,
            initial_config: machine_config,
            config_path,
            disk_readonly,
            last_frame: None,
            archive,
            debug_state: DebugEngineState::new(),
        })
    }

    pub fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }

    pub fn is_disk_readonly(&self) -> bool {
        self.disk_readonly
    }

    pub fn core(&self) -> &EmuCore {
        &self.core
    }

    pub fn core_mut(&mut self) -> &mut EmuCore {
        &mut self.core
    }

    pub fn last_frame(&self) -> Option<&FrameOutput> {
        self.last_frame.as_ref()
    }

    pub fn archive(&self) -> Option<&FrameArchive> {
        self.archive.as_ref()
    }

    pub fn archive_mut(&mut self) -> Option<&mut FrameArchive> {
        self.archive.as_mut()
    }

    pub fn breakpoints(&self) -> &BreakpointTable {
        &self.debug_state.breakpoints
    }

    pub fn breakpoints_mut(&mut self) -> &mut BreakpointTable {
        &mut self.debug_state.breakpoints
    }

    pub fn trace(&self) -> &TraceRecorder {
        &self.debug_state.trace
    }

    pub fn trace_mut(&mut self) -> &mut TraceRecorder {
        &mut self.debug_state.trace
    }

    /// Returns the currently selected static-dispatch observer tier (`None` == zero-cost `NoopObserver`).
    pub fn observer_tier(&self) -> ObserverTier {
        self.debug_state.observer_tier()
    }

    /// Enables, resizes, or disables (`capacity == 0`) the in-memory `FrameArchive`.
    pub fn configure_archive(&mut self, capacity: usize) {
        if capacity == 0 {
            self.archive = None;
        } else if let Some(ref mut arch) = self.archive {
            arch.set_capacity(capacity);
        } else {
            self.archive = Some(FrameArchive::new(capacity));
        }
    }

    pub fn clear_archive(&mut self) {
        if let Some(ref mut arch) = self.archive {
            arch.clear();
        }
    }

    /// Soft or hard resets the machine (preserves mounted in-memory disks and registered breakpoints;
    /// never writes host files when `disk_readonly == true`).
    pub fn reset(&mut self, kind: ResetKind) -> Result<()> {
        self.core.reset(kind).map_err(|e| anyhow!(e))?;
        self.last_frame = None;
        self.debug_state.last_exec_break_pc = None;
        if let Some(ref mut arch) = self.archive {
            arch.clear();
        }
        Ok(())
    }

    /// Re-initializes the entire machine from the initial `MachineConfig` (also discards any
    /// in-memory FDD/HDD CoW writes and clears trace buffers; registered breakpoints persist).
    pub fn reload_clean(&mut self) -> Result<()> {
        self.core
            .init_machine(self.initial_config.clone())
            .map_err(|e| anyhow!(e))?;
        self.last_frame = None;
        self.debug_state.last_exec_break_pc = None;
        self.debug_state.trace.clear();
        if let Some(ref mut arch) = self.archive {
            arch.clear();
        }
        Ok(())
    }

    /// Explicitly flushes dirty FDD/HDD buffers to disk. Refused in `disk_readonly` mode.
    pub fn flush_to_disk(&mut self) -> Result<()> {
        if self.disk_readonly {
            bail!(
                "Refusing flush_to_disk() while session is in non-destructive disk_readonly mode"
            );
        }
        self.core.flush_to_disk().map_err(|e| anyhow!(e))
    }

    // --- Execution (4-tier static-dispatch observer optimization) ---

    /// Executes 1 video frame consuming caller-provided real-time input events (`EmuInputEvent`),
    /// using the active 4-tier static-dispatch observer. Used by GUI `FreeRun` mode.
    pub fn run_frame_with_events(
        &mut self,
        input_events: &mut VecDeque<EmuInputEvent>,
        capture: FrameCaptureOptions,
    ) -> &FrameOutput {
        self.debug_state.latest_cycles = self.core.total_cycles();
        let out = match self.debug_state.observer_tier() {
            ObserverTier::None => self.core.run_frame_output(input_events, capture),
            ObserverTier::ExecOnly => {
                let mut obs = ExecOnlyObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: false,
                };
                self.core
                    .run_frame_output_with_observer(input_events, capture, &mut obs)
            }
            ObserverTier::ExecInt => {
                let mut obs = ExecIntObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: false,
                };
                self.core
                    .run_frame_output_with_observer(input_events, capture, &mut obs)
            }
            ObserverTier::Full => {
                let mut obs = FullDebugObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: false,
                };
                self.core
                    .run_frame_output_with_observer(input_events, capture, &mut obs)
            }
        };
        self.record_frame(out)
    }

    /// Executes up to `count` frames, periodically invoking `on_preview` for GUI preview throttling.
    ///
    /// - `preview_every_n == 0`: throttle by wall-clock interval (`~30ms`).
    /// - `preview_every_n >= 1`: render & emit preview every `preview_every_n` frames.
    pub fn step_frames_with_preview<F>(
        &mut self,
        count: u32,
        final_capture: FrameCaptureOptions,
        preview_every_n: u32,
        mut on_preview: F,
    ) -> Option<&FrameOutput>
    where
        F: FnMut(&FrameOutput),
    {
        if count == 0 {
            return self.last_frame.as_ref();
        }
        let has_archive = self.archive.is_some();
        let fast_capture = if has_archive {
            final_capture
        } else {
            FrameCaptureOptions {
                skip_render: true,
                ..FrameCaptureOptions::default()
            }
        };
        let preview_capture = FrameCaptureOptions {
            skip_render: false,
            ..final_capture
        };
        let mut last_preview = std::time::Instant::now();

        for idx in 0..count {
            let is_last = idx + 1 == count;
            let want_preview = !is_last
                && if preview_every_n > 0 {
                    (idx + 1) % preview_every_n == 0
                } else {
                    last_preview.elapsed() >= std::time::Duration::from_millis(30)
                };
            let cap = if is_last {
                final_capture
            } else if want_preview {
                preview_capture
            } else {
                fast_capture
            };
            let out = self.run_one_frame_internal(cap);
            let stopped_early = out.run_result.stop_reason != StopReason::FrameComplete;
            let frame_ref = self.record_frame(out);
            if want_preview || is_last || stopped_early {
                on_preview(frame_ref);
                last_preview = std::time::Instant::now();
            }
            if stopped_early {
                break;
            }
        }
        self.last_frame.as_ref()
    }

    /// Runs up to `max_frames` frames until a breakpoint/watchpoint fires or `max_frames` ends,
    /// periodically invoking `on_preview` for GUI preview throttling.
    pub fn run_until_break_with_preview<F>(
        &mut self,
        max_frames: u32,
        final_capture: FrameCaptureOptions,
        preview_every_n: u32,
        mut on_preview: F,
    ) -> RunResult
    where
        F: FnMut(&FrameOutput),
    {
        if max_frames == 0 {
            return RunResult {
                stop_reason: StopReason::FrameComplete,
                executed_instructions: 0,
                executed_cycles: 0,
            };
        }
        let has_archive = self.archive.is_some();
        let fast_capture = if has_archive {
            final_capture
        } else {
            FrameCaptureOptions {
                skip_render: true,
                ..FrameCaptureOptions::default()
            }
        };
        let preview_capture = FrameCaptureOptions {
            skip_render: false,
            ..final_capture
        };
        let mut last_preview = std::time::Instant::now();

        let mut total_instrs = 0u64;
        let mut total_cycles = 0u64;
        let mut last_reason = StopReason::FrameComplete;

        for idx in 0..max_frames {
            let is_last = idx + 1 == max_frames;
            let want_preview = !is_last
                && if preview_every_n > 0 {
                    (idx + 1) % preview_every_n == 0
                } else {
                    last_preview.elapsed() >= std::time::Duration::from_millis(30)
                };
            let cap = if is_last {
                final_capture
            } else if want_preview {
                preview_capture
            } else {
                fast_capture
            };
            let out = self.run_one_frame_internal(cap);
            total_instrs = total_instrs.saturating_add(out.run_result.executed_instructions);
            total_cycles = total_cycles.saturating_add(out.run_result.executed_cycles);
            last_reason = out.run_result.stop_reason;
            let stopped_early = last_reason != StopReason::FrameComplete;
            let frame_ref = self.record_frame(out);
            if want_preview || is_last || stopped_early {
                on_preview(frame_ref);
                last_preview = std::time::Instant::now();
            }
            if stopped_early {
                break;
            }
        }

        RunResult {
            stop_reason: last_reason,
            executed_instructions: total_instrs,
            executed_cycles: total_cycles,
        }
    }

    /// Converts the last rendered ARGB8888 framebuffer into tightly packed RGBA8888 bytes.
    pub fn capture_rgba_frame(&self) -> Option<(Vec<u8>, u32, u32)> {
        let fb = &self.last_frame.as_ref()?.framebuffer;
        if fb.width == 0 || fb.height == 0 || fb.pixels.is_empty() {
            return None;
        }
        let w = fb.width as usize;
        let h = fb.height as usize;
        let stride_words = (fb.stride / 4).max(w);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            let src_row = &fb.pixels[y * stride_words..][..w];
            let dst_row = &mut rgba[y * w * 4..][..w * 4];
            for (x, &argb) in src_row.iter().enumerate() {
                let o = x * 4;
                dst_row[o] = ((argb >> 16) & 0xFF) as u8;
                dst_row[o + 1] = ((argb >> 8) & 0xFF) as u8;
                dst_row[o + 2] = (argb & 0xFF) as u8;
                dst_row[o + 3] = 0xFF;
            }
        }
        Some((rgba, fb.width, fb.height))
    }

    fn run_one_frame_internal(&mut self, capture: FrameCaptureOptions) -> FrameOutput {
        self.debug_state.latest_cycles = self.core.total_cycles();
        match self.debug_state.observer_tier() {
            ObserverTier::None => self.core.step_frame_queued(capture),
            ObserverTier::ExecOnly => {
                let mut obs = ExecOnlyObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: false,
                };
                self.core.step_frame_queued_with_observer(capture, &mut obs)
            }
            ObserverTier::ExecInt => {
                let mut obs = ExecIntObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: false,
                };
                self.core.step_frame_queued_with_observer(capture, &mut obs)
            }
            ObserverTier::Full => {
                let mut obs = FullDebugObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: false,
                };
                self.core.step_frame_queued_with_observer(capture, &mut obs)
            }
        }
    }

    /// Executes 1 video frame using the optimal observer tier (`NoopObserver` when idle),
    /// caching the resulting `FrameOutput`.
    pub fn step_frame(&mut self, capture: FrameCaptureOptions) -> &FrameOutput {
        let out = self.run_one_frame_internal(capture);
        self.record_frame(out)
    }

    /// Executes 1 video frame with a custom external `ExecutionObserver`, caching the `FrameOutput`.
    pub fn step_frame_with_observer<O: ExecutionObserver>(
        &mut self,
        capture: FrameCaptureOptions,
        observer: &mut O,
    ) -> &FrameOutput {
        let out = self.core.step_frame_queued_with_observer(capture, observer);
        self.record_frame(out)
    }

    /// Executes up to `count` frames. Intermediate frames automatically skip pixel rendering
    /// unless an archive is active (`archive.is_some()`), while the final frame uses `final_capture`.
    /// Stops early if any breakpoint/watchpoint fires or the CPU halts/resets.
    pub fn step_frames(
        &mut self,
        count: u32,
        final_capture: FrameCaptureOptions,
    ) -> Option<&FrameOutput> {
        if count == 0 {
            return self.last_frame.as_ref();
        }
        let has_archive = self.archive.is_some();
        let fast_capture = if has_archive {
            final_capture
        } else {
            FrameCaptureOptions {
                skip_render: true,
                ..FrameCaptureOptions::default()
            }
        };

        for idx in 0..count {
            let is_last = idx + 1 == count;
            let cap = if is_last { final_capture } else { fast_capture };
            let out = self.run_one_frame_internal(cap);
            let stopped_early = out.run_result.stop_reason != StopReason::FrameComplete;
            self.record_frame(out);
            if stopped_early {
                break;
            }
        }
        self.last_frame.as_ref()
    }

    /// Runs up to `max_frames` frames until a breakpoint/watchpoint triggers (or `max_frames` ends).
    /// Returns the accumulated `RunResult` (with the stopping `StopReason`).
    pub fn run_until_break(
        &mut self,
        max_frames: u32,
        final_capture: FrameCaptureOptions,
    ) -> RunResult {
        if max_frames == 0 {
            return RunResult {
                stop_reason: StopReason::FrameComplete,
                executed_instructions: 0,
                executed_cycles: 0,
            };
        }
        let has_archive = self.archive.is_some();
        let fast_capture = if has_archive {
            final_capture
        } else {
            FrameCaptureOptions {
                skip_render: true,
                ..FrameCaptureOptions::default()
            }
        };

        let mut total_instrs = 0u64;
        let mut total_cycles = 0u64;
        let mut last_reason = StopReason::FrameComplete;

        for idx in 0..max_frames {
            let is_last = idx + 1 == max_frames;
            let cap = if is_last { final_capture } else { fast_capture };
            let out = self.run_one_frame_internal(cap);
            total_instrs = total_instrs.saturating_add(out.run_result.executed_instructions);
            total_cycles = total_cycles.saturating_add(out.run_result.executed_cycles);
            last_reason = out.run_result.stop_reason;
            let stopped_early = last_reason != StopReason::FrameComplete;
            self.record_frame(out);
            if stopped_early {
                break;
            }
        }

        RunResult {
            stop_reason: last_reason,
            executed_instructions: total_instrs,
            executed_cycles: total_cycles,
        }
    }

    /// Executes a single instruction, stepping cleanly past any pre-instruction exec BP at the
    /// starting PC while still recording trace and evaluating watchpoints / I/O / INT hooks.
    pub fn step_instruction(&mut self) -> RunResult {
        self.debug_state.latest_cycles = self.core.total_cycles();
        match self.debug_state.observer_tier() {
            ObserverTier::None => self.core.step_instruction(),
            ObserverTier::ExecOnly => {
                let mut obs = ExecOnlyObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: true,
                };
                self.core.step_instruction_with_observer(&mut obs)
            }
            ObserverTier::ExecInt => {
                let mut obs = ExecIntObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: true,
                };
                self.core.step_instruction_with_observer(&mut obs)
            }
            ObserverTier::Full => {
                let mut obs = FullDebugObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp: true,
                };
                self.core.step_instruction_with_observer(&mut obs)
            }
        }
    }

    pub fn step_instruction_with_observer<O: ExecutionObserver>(
        &mut self,
        observer: &mut O,
    ) -> RunResult {
        self.core.step_instruction_with_observer(observer)
    }

    fn run_cycles_internal(
        &mut self,
        max_cycles: u64,
        options: RunOptions,
        skip_first_exec_bp: bool,
    ) -> RunResult {
        self.debug_state.latest_cycles = self.core.total_cycles();
        match self.debug_state.observer_tier() {
            ObserverTier::None => self.core.run_cycles_with_observer(
                max_cycles,
                options,
                &mut qutebee_core::emu_api::NoopObserver,
            ),
            ObserverTier::ExecOnly => {
                let mut obs = ExecOnlyObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp,
                };
                self.core
                    .run_cycles_with_observer(max_cycles, options, &mut obs)
            }
            ObserverTier::ExecInt => {
                let mut obs = ExecIntObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp,
                };
                self.core
                    .run_cycles_with_observer(max_cycles, options, &mut obs)
            }
            ObserverTier::Full => {
                let mut obs = FullDebugObserver {
                    state: &mut self.debug_state,
                    skip_first_exec_bp,
                };
                self.core
                    .run_cycles_with_observer(max_cycles, options, &mut obs)
            }
        }
    }

    pub fn run_cycles(&mut self, max_cycles: u64) -> RunResult {
        self.run_cycles_internal(max_cycles, RunOptions::default(), false)
    }

    pub fn run_cycles_with_options(&mut self, max_cycles: u64, options: RunOptions) -> RunResult {
        self.run_cycles_internal(max_cycles, options, false)
    }

    pub fn run_cycles_with_observer<O: ExecutionObserver>(
        &mut self,
        max_cycles: u64,
        options: RunOptions,
        observer: &mut O,
    ) -> RunResult {
        self.core
            .run_cycles_with_observer(max_cycles, options, observer)
    }

    /// Steps over `CALL`, `INT`, `REP*` string instructions, and `LOOP*` instructions by placing
    /// a temporary internal breakpoint at `CS:next_ip` and running up to `max_cycles`.
    /// For all other instructions, behaves identically to `step_instruction()`.
    pub fn step_over(&mut self, max_cycles: u64) -> RunResult {
        let snap = self.core.snapshot();
        let cs = snap.cpu.cs;
        let cur_ip = if snap.cpu.rep_type != 0 {
            snap.cpu.first_ip
        } else {
            snap.cpu.ip
        };
        let mut buf = [0u8; 16];
        self.core.peek_seg_off(cs, cur_ip, &mut buf);
        let instr = decode_one(&buf, cs, cur_ip, self.core.cpu_model());

        if !instr.is_step_over_target || instr.is_empty() {
            return self.step_instruction();
        }

        let next_ip = cur_ip.wrapping_add(instr.len() as u16);
        let budget = if max_cycles == 0 {
            10_000_000
        } else {
            max_cycles
        };
        self.debug_state.breakpoints.insert_internal(
            INTERNAL_STEP_OVER_BP_ID,
            crate::breakpoints::BreakpointKind::ExecCsIp { cs, ip: next_ip },
        );
        let mut res = self.run_cycles_internal(budget, RunOptions::default(), true);
        self.debug_state
            .breakpoints
            .remove(INTERNAL_STEP_OVER_BP_ID);

        if res.stop_reason == StopReason::ObserverBreak(INTERNAL_STEP_OVER_BP_ID) {
            res.stop_reason = StopReason::StepComplete;
        }
        res
    }

    fn record_frame(&mut self, out: FrameOutput) -> &FrameOutput {
        if let Some(ref mut arch) = self.archive {
            arch.push(out.clone());
        }
        self.last_frame = Some(out);
        self.last_frame.as_ref().expect("last_frame was just set")
    }

    // --- Input ---

    pub fn push_key(&mut self, scan_code: u8, pressed: bool) {
        self.core.push_key(scan_code, pressed);
    }

    pub fn push_key_at_cycle(&mut self, scan_code: u8, pressed: bool, fire_cycle: u64) {
        self.core.push_key_at_cycle(scan_code, pressed, fire_cycle);
    }

    pub fn push_mouse_move(&mut self, dx: i32, dy: i32) {
        self.core.push_mouse_move(dx, dy);
    }

    pub fn push_mouse_button(&mut self, left: bool, pressed: bool) {
        self.core.push_mouse_button(left, pressed);
    }

    pub fn set_rtc_clock_source(&mut self, source: RtcClockSource) {
        self.core.set_rtc_clock_source(source);
    }

    pub fn clear_pending_inputs(&mut self) {
        self.core.clear_pending_inputs();
    }

    /// Inserts an in-memory floppy image into `drive` (`0` or `1`).
    /// When `disk_readonly == true`, `backing_path` is forcibly stripped (`None`) so host files
    /// can never be modified.
    pub fn insert_floppy_bytes(
        &mut self,
        drive: usize,
        data: &[u8],
        backing_path: Option<PathBuf>,
        write_protected: bool,
    ) -> Result<()> {
        if drive >= 2 {
            bail!("Invalid floppy drive index: {drive} (expected 0 or 1)");
        }
        let safe_path = if self.disk_readonly {
            None
        } else {
            backing_path
        };
        self.core
            .insert_disk_with_protect(drive, data, safe_path, write_protected)
            .map_err(|e| anyhow!(e))
    }

    /// Reads a floppy image from `path` and inserts it into `drive` (`0` or `1`).
    /// Respects `disk_readonly` (host file is never written back when `disk_readonly == true`).
    pub fn insert_floppy_file(
        &mut self,
        drive: usize,
        path: &Path,
        write_protected: bool,
    ) -> Result<()> {
        if drive >= 2 {
            bail!("Invalid floppy drive index: {drive} (expected 0 or 1)");
        }
        if !path.exists() {
            bail!("Floppy image not found: {}", path.display());
        }
        let host_readonly = fs::metadata(path)
            .map(|m| m.permissions().readonly())
            .unwrap_or(false);
        let data = fs::read(path)
            .map_err(|e| anyhow!("Failed to read floppy image {}: {e}", path.display()))?;
        let effective_wp = write_protected || (!self.disk_readonly && host_readonly);
        self.insert_floppy_bytes(drive, &data, Some(path.to_path_buf()), effective_wp)
    }

    pub fn eject_floppy(&mut self, drive: usize) -> Result<()> {
        if drive >= 2 {
            bail!("Invalid floppy drive index: {drive} (expected 0 or 1)");
        }
        self.core.eject_disk(drive).map_err(|e| anyhow!(e))
    }

    pub fn set_floppy_write_protected(&mut self, drive: usize, protected: bool) -> Result<()> {
        if drive >= 2 {
            bail!("Invalid floppy drive index: {drive} (expected 0 or 1)");
        }
        self.core
            .set_disk_write_protected(drive, protected)
            .map_err(|e| anyhow!(e))
    }

    // --- State Inspection, Mutation, Search & Disassembly ---

    pub fn snapshot(&self) -> SystemSnapshot {
        self.core.snapshot()
    }

    pub fn apply_cpu_patch(&mut self, patch: &CpuRegPatch) -> Result<()> {
        self.core.apply_cpu_patch(patch).map_err(|e| anyhow!(e))?;
        if (patch.mask & (CPU_PATCH_CS | CPU_PATCH_IP)) != 0 {
            self.debug_state.last_exec_break_pc = None;
        }
        Ok(())
    }

    pub fn peek_phys(&self, addr24: u32, dst: &mut [u8]) {
        self.core.peek_phys(addr24, dst);
    }

    pub fn poke_phys(&mut self, addr24: u32, src: &[u8]) {
        self.core.poke_phys(addr24, src);
    }

    pub fn peek_seg_off(&self, seg: u16, off: u16, dst: &mut [u8]) {
        self.core.peek_seg_off(seg, off, dst);
    }

    pub fn poke_seg_off(&mut self, seg: u16, off: u16, src: &[u8]) {
        self.core.poke_seg_off(seg, off, src);
    }

    pub fn read_tvram(&self) -> [u8; 0x4000] {
        self.core.read_tvram()
    }

    pub fn read_gram_plane(&self, bank: usize, plane: usize) -> Option<[u8; PC98_GRAM_PLANE_SIZE]> {
        self.core.read_gram_plane(bank, plane)
    }

    pub fn read_text_screen_utf8(&self) -> String {
        self.core.read_text_screen_utf8()
    }

    pub fn read_text_screen_lines(&self, include_when_display_off: bool) -> Vec<String> {
        self.core.read_text_screen_lines(include_when_display_off)
    }

    pub fn search_memory_phys(
        &self,
        start_phys: u32,
        end_phys: u32,
        pattern: &[u8],
        mask: Option<&[u8]>,
        max_hits: usize,
    ) -> Result<Vec<u32>> {
        search_memory_phys(&self.core, start_phys, end_phys, pattern, mask, max_hits)
    }

    pub fn search_memory_seg_off(
        &self,
        seg: u16,
        off: u16,
        length: u32,
        pattern: &[u8],
        mask: Option<&[u8]>,
        max_hits: usize,
    ) -> Result<Vec<u32>> {
        search_memory_seg_off(&self.core, seg, off, length, pattern, mask, max_hits)
    }

    pub fn disassemble(&self, seg: u16, off: u16, count: usize) -> Vec<DisasmInstruction> {
        disassemble_from_core(&self.core, seg, off, count)
    }
}
