// SPDX-License-Identifier: GPL-2.0-or-later

use crate::config_loader::{load_machine_config, HeadlessLoadOptions};
use crate::frame_archive::FrameArchive;
use anyhow::{anyhow, bail, Result};
use qutebee_core::emu_api::{
    CpuRegPatch, EmuCore, ExecutionObserver, FrameCaptureOptions, FrameOutput, ResetKind,
    RtcClockSource, RunOptions, RunResult, StopReason, SystemSnapshot, PC98_GRAM_PLANE_SIZE,
};
use qutebee_core::machine::MachineConfig;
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

    /// Soft or hard resets the machine (preserves mounted in-memory disks; never writes host files
    /// when `disk_readonly == true`).
    pub fn reset(&mut self, kind: ResetKind) -> Result<()> {
        self.core.reset(kind).map_err(|e| anyhow!(e))?;
        self.last_frame = None;
        if let Some(ref mut arch) = self.archive {
            arch.clear();
        }
        Ok(())
    }

    /// Re-initializes the entire machine from the initial `MachineConfig` (also discards any
    /// in-memory FDD/HDD CoW writes for clean deterministic replay).
    pub fn reload_clean(&mut self) -> Result<()> {
        self.core
            .init_machine(self.initial_config.clone())
            .map_err(|e| anyhow!(e))?;
        self.last_frame = None;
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

    // --- Execution ---

    /// Executes 1 video frame with `NoopObserver`, caching the resulting `FrameOutput`.
    pub fn step_frame(&mut self, capture: FrameCaptureOptions) -> &FrameOutput {
        let out = self.core.step_frame_queued(capture);
        self.record_frame(out)
    }

    /// Executes 1 video frame with a custom `ExecutionObserver`, caching the resulting `FrameOutput`.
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
            let out = self.core.step_frame_queued(cap);
            let stopped_early = out.run_result.stop_reason != StopReason::FrameComplete;
            self.record_frame(out);
            if stopped_early {
                break;
            }
        }
        self.last_frame.as_ref()
    }

    pub fn step_instruction(&mut self) -> RunResult {
        self.core.step_instruction()
    }

    pub fn step_instruction_with_observer<O: ExecutionObserver>(
        &mut self,
        observer: &mut O,
    ) -> RunResult {
        self.core.step_instruction_with_observer(observer)
    }

    pub fn run_cycles(&mut self, max_cycles: u64) -> RunResult {
        self.core.run_cycles(max_cycles)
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

    // --- State Inspection & Mutation ---

    pub fn snapshot(&self) -> SystemSnapshot {
        self.core.snapshot()
    }

    pub fn apply_cpu_patch(&mut self, patch: &CpuRegPatch) -> Result<()> {
        self.core.apply_cpu_patch(patch).map_err(|e| anyhow!(e))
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
}
