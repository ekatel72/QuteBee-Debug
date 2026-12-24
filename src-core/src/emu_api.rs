// SPDX-License-Identifier: GPL-2.0-or-later

pub use crate::machine::modules::disk::creator::{
    create_raw_disk_image, DiskImageKind, DiskInitFill,
};
pub use crate::machine::modules::disk::fdc::FddDriveStatus;
pub use crate::machine::modules::disk::hdd::{
    DiskActivityKind, HddGeometry, HddImage, HddImageFormat, HddInterface, SasiDriveStatus,
    SASI_MAX_BYTES,
};
pub use crate::machine::modules::video::pc98_grcg::PC98_GRAM_PLANE_SIZE;
pub use crate::machine::{
    clear_sf2_cache, load_sf2_file, probe_sf2_file, AudioVolumeConfig, CbusSlotSnapshot,
    CbusSnapshot, CpuModel, CpuRegPatch, CpuSnapshot, DebugProbe, DescriptorTableSnapshot,
    DiagnosticCapture, DiagnosticHotspot, DiagnosticIoEntry, DiagnosticProfileSummary,
    DiagnosticSoftInt, DmaDirection, DmaTransferEvent, DmacChannelSnapshot, DmacSnapshot,
    EgcSnapshot, ExecutionLimit, ExecutionObserver, GdcSnapshot, GdcTimingParams, GdcUnitSnapshot,
    GrcgSnapshot, IdeStatusSnapshot, InstructionEvent, InstructionPostEvent, IoAccessEvent,
    IoTarget, IrqDeliveredEvent, IrqEvent, LoadedSoundFont, MemoryAccessEvent, MidiMode,
    Mpu98iiStatus, Mpu98iiStatusSnapshot, NoopObserver, ObserverControl, PicSnapshot,
    PicUnitSnapshot, PitChannelSnapshot, PitSnapshot, PpiSnapshot, ResetKind, RtcClockSource,
    RtcDateTime, RunOptions, RunResult, SasiStatusSnapshot, SegmentCacheSnapshot, Sf2Metadata,
    SoftwareIntEvent, Sound86StatusSnapshot, StopReason, SysIoSnapshot, SystemSnapshot,
    CBUS_KIND_CUSTOM, CBUS_KIND_EMPTY, CBUS_KIND_IDE, CBUS_KIND_MPU98II, CBUS_KIND_SASI,
    CBUS_KIND_SOUND86, CPU_MODEL_I286, CPU_MODEL_V30, CPU_PATCH_AX, CPU_PATCH_BP, CPU_PATCH_BX,
    CPU_PATCH_CS, CPU_PATCH_CX, CPU_PATCH_DI, CPU_PATCH_DS, CPU_PATCH_DX, CPU_PATCH_ES,
    CPU_PATCH_FLAGS, CPU_PATCH_IP, CPU_PATCH_SI, CPU_PATCH_SP, CPU_PATCH_SS, PC98_DEFAULT_DIPSW,
    PC98_DEFAULT_MEMSW, PROFILE_FRAMES, SNAPSHOT_ABI_VERSION, SNAPSHOT_CBUS_MAX_SLOTS,
    SNAPSHOT_NONE_U8,
};
pub use crate::sync_state::{
    EmuInputEvent, EmuInputKind, FrameBuffer, FrameCaptureOptions, FrameOutput, FramePalette,
};

use crate::machine::{Machine, MachineConfig};
use std::collections::VecDeque;
use std::path::PathBuf;

pub struct EmuCore {
    inner: Machine,
    pending_inputs: VecDeque<EmuInputEvent>,
}

impl EmuCore {
    pub fn new() -> Self {
        Self {
            inner: Machine::new(),
            pending_inputs: VecDeque::new(),
        }
    }

    pub fn init_machine(&mut self, config: MachineConfig) -> Result<(), String> {
        self.pending_inputs.clear();
        self.inner.init(config);
        Ok(())
    }

    pub fn reset(&mut self, kind: ResetKind) -> Result<(), String> {
        self.pending_inputs.clear();
        self.inner
            .reset(kind)
            .map_err(|e| format!("reset error: {e}"))
    }

    pub fn push_input_event(&mut self, evt: EmuInputEvent) {
        self.pending_inputs.push_back(evt);
    }

    pub fn push_key(&mut self, scan_code: u8, pressed: bool) {
        self.pending_inputs
            .push_back(EmuInputEvent::key(scan_code, pressed, 0));
    }

    pub fn push_key_at_cycle(&mut self, scan_code: u8, pressed: bool, fire_cycle: u64) {
        self.pending_inputs
            .push_back(EmuInputEvent::key(scan_code, pressed, fire_cycle));
    }

    pub fn push_mouse_move(&mut self, x_rel: i32, y_rel: i32) {
        self.pending_inputs
            .push_back(EmuInputEvent::mouse_move(x_rel, y_rel));
    }

    pub fn push_mouse_button(&mut self, left: bool, pressed: bool) {
        self.pending_inputs
            .push_back(EmuInputEvent::mouse_button(left, pressed));
    }

    pub fn clear_pending_inputs(&mut self) {
        self.pending_inputs.clear();
    }

    pub fn step_instruction(&mut self) -> RunResult {
        self.inner
            .step_instruction_with_observer(&mut self.pending_inputs, &mut NoopObserver)
    }

    pub fn step_instruction_with_observer<O: ExecutionObserver>(
        &mut self,
        observer: &mut O,
    ) -> RunResult {
        self.inner
            .step_instruction_with_observer(&mut self.pending_inputs, observer)
    }

    pub fn run_cycles(&mut self, max_cycles: u64) -> RunResult {
        self.inner.run_cycles_with_observer(
            max_cycles,
            RunOptions::default(),
            &mut self.pending_inputs,
            &mut NoopObserver,
        )
    }

    pub fn run_cycles_with_observer<O: ExecutionObserver>(
        &mut self,
        max_cycles: u64,
        options: RunOptions,
        observer: &mut O,
    ) -> RunResult {
        self.inner
            .run_cycles_with_observer(max_cycles, options, &mut self.pending_inputs, observer)
    }

    pub fn run_frame(&mut self, input_events: &mut VecDeque<EmuInputEvent>) -> RunResult {
        if !self.pending_inputs.is_empty() {
            input_events.extend(self.pending_inputs.drain(..));
        }
        self.inner.run_frame(input_events)
    }

    pub fn run_frame_with_observer<O: ExecutionObserver>(
        &mut self,
        input_events: &mut VecDeque<EmuInputEvent>,
        observer: &mut O,
    ) -> RunResult {
        if !self.pending_inputs.is_empty() {
            input_events.extend(self.pending_inputs.drain(..));
        }
        self.inner.run_frame_with_observer(input_events, observer)
    }

    /// Convenience wrapper around `run_frame` that discards `RunResult`.
    pub fn execute_frame_with_events(&mut self, input_events: &mut VecDeque<EmuInputEvent>) {
        let _ = self.run_frame(input_events);
    }

    /// Executes one frame and packages all GUI/analysis outputs into a single `FrameOutput`.
    pub fn run_frame_output(
        &mut self,
        input_events: &mut VecDeque<EmuInputEvent>,
        capture: FrameCaptureOptions,
    ) -> FrameOutput {
        let run_result = self.run_frame(input_events);
        self.capture_frame_output(run_result, capture)
    }

    /// Executes one frame with an `ExecutionObserver` and packages outputs into `FrameOutput`.
    pub fn run_frame_output_with_observer<O: ExecutionObserver>(
        &mut self,
        input_events: &mut VecDeque<EmuInputEvent>,
        capture: FrameCaptureOptions,
        observer: &mut O,
    ) -> FrameOutput {
        let run_result = self.run_frame_with_observer(input_events, observer);
        self.capture_frame_output(run_result, capture)
    }

    /// Headless convenience: executes one frame consuming `EmuCore`'s internal queued inputs.
    pub fn step_frame_queued(&mut self, capture: FrameCaptureOptions) -> FrameOutput {
        let mut events = std::mem::take(&mut self.pending_inputs);
        let out = self.run_frame_output(&mut events, capture);
        self.pending_inputs = events;
        out
    }

    /// Headless convenience: executes one frame with a custom `ExecutionObserver`,
    /// consuming `EmuCore`'s internal queued inputs.
    pub fn step_frame_queued_with_observer<O: ExecutionObserver>(
        &mut self,
        capture: FrameCaptureOptions,
        observer: &mut O,
    ) -> FrameOutput {
        let mut events = std::mem::take(&mut self.pending_inputs);
        let out = self.run_frame_output_with_observer(&mut events, capture, observer);
        self.pending_inputs = events;
        out
    }

    /// Packages current screen, audio, disk activity, counters, and optional extras into `FrameOutput`.
    pub fn capture_frame_output(
        &mut self,
        run_result: RunResult,
        capture: FrameCaptureOptions,
    ) -> FrameOutput {
        let framebuffer = if capture.skip_render {
            FrameBuffer::empty()
        } else {
            self.render_screen()
        };
        let audio_samples = self.drain_audio_samples();
        let fdd_activity = self.take_fdd_activity();
        let hdd_activity = self.take_hdd_activity();
        let tvram = capture.include_tvram.then(|| self.read_tvram().to_vec());
        let palette = capture.include_palette.then(|| self.read_palette());
        let snapshot = capture.include_snapshot.then(|| self.snapshot());
        let text_utf8 = capture
            .include_text_utf8
            .then(|| self.read_text_screen_utf8());

        FrameOutput {
            run_result,
            frame_number: self.inner.frame_number(),
            total_cycles: self.inner.total_cycles(),
            target_frame_rate_hz: self.inner.target_frame_rate_hz(),
            framebuffer,
            audio_samples,
            fdd_activity,
            hdd_activity,
            tvram,
            palette,
            snapshot,
            text_utf8,
        }
    }

    pub fn snapshot(&self) -> SystemSnapshot {
        self.inner.snapshot()
    }

    pub fn frame_number(&self) -> u64 {
        self.inner.frame_number()
    }

    pub fn total_cycles(&self) -> u64 {
        self.inner.total_cycles()
    }

    pub fn peek_phys(&self, addr24: u32, dst: &mut [u8]) {
        self.inner.peek_phys(addr24, dst);
    }

    pub fn poke_phys(&mut self, addr24: u32, src: &[u8]) {
        self.inner.poke_phys(addr24, src);
    }

    pub fn peek_seg_off(&self, seg: u16, off: u16, dst: &mut [u8]) {
        self.inner.peek_seg_off(seg, off, dst);
    }

    pub fn read_tvram(&self) -> [u8; 0x4000] {
        self.inner.read_tvram()
    }

    pub fn read_palette(&self) -> FramePalette {
        let (analog_16color, degpal, anapal_grb) = self.inner.data_bus.palette_raw();
        FramePalette {
            analog_16color,
            degpal,
            anapal_grb,
        }
    }

    pub fn read_gram_plane(&self, bank: usize, plane: usize) -> Option<[u8; PC98_GRAM_PLANE_SIZE]> {
        self.inner.read_gram_plane(bank, plane)
    }

    /// Returns the entire currently displayed PC-9801 text screen as UTF-8 (`\n`-separated rows).
    pub fn read_text_screen_utf8(&self) -> String {
        self.inner.read_text_screen_utf8()
    }

    /// Returns PC-9801 text screen rows as UTF-8 strings (`include_when_display_off` inspects TVRAM even if GDC display is off).
    pub fn read_text_screen_lines(&self, include_when_display_off: bool) -> Vec<String> {
        self.inner.read_text_screen_lines(include_when_display_off)
    }

    pub fn start_debug_probe(&mut self, frames: u32, write_to_file: bool) {
        self.inner.start_debug_probe(frames, write_to_file);
    }

    pub fn take_debug_probe_report(&mut self) -> Option<String> {
        self.inner.take_debug_probe_report()
    }

    pub fn is_debug_probe_active(&self) -> bool {
        self.inner.is_debug_probe_active()
    }

    pub fn take_diagnostic_capture(&mut self) -> Option<DiagnosticCapture> {
        self.inner.take_diagnostic_capture()
    }

    pub fn capture_instant_diagnostic(&self) -> DiagnosticCapture {
        self.inner.capture_instant_diagnostic()
    }

    pub fn debug_devices_summary(&self) -> String {
        self.inner.debug_devices_summary()
    }

    pub fn render_screen(&mut self) -> FrameBuffer {
        self.inner.data_bus.render_screen();
        let (pixels, stride, width, height) = self.inner.data_bus.texture_data();
        FrameBuffer {
            pixels: pixels.to_vec(),
            stride,
            width,
            height,
        }
    }

    pub fn max_cycles_per_sec(&self) -> u64 {
        self.inner.spd_ctrl.max_cycles_per_sec()
    }

    pub fn flush_to_disk(&mut self) -> Result<(), String> {
        self.inner
            .flush_to_disk()
            .map_err(|e| format!("flush_to_disk error: {e}"))
    }

    pub fn has_dirty_disk(&self) -> bool {
        self.inner.has_dirty_disk()
    }

    pub fn fdd_statuses(&self) -> [FddDriveStatus; 2] {
        self.inner.fdd_statuses()
    }

    pub fn hdd_statuses(&self) -> [SasiDriveStatus; 2] {
        self.inner.hdd_statuses()
    }

    pub fn insert_disk(
        &mut self,
        drivenum: usize,
        data: &[u8],
        path: Option<PathBuf>,
    ) -> Result<(), String> {
        self.insert_disk_with_protect(drivenum, data, path, false)
    }

    pub fn insert_disk_with_protect(
        &mut self,
        drivenum: usize,
        data: &[u8],
        path: Option<PathBuf>,
        force_write_protect: bool,
    ) -> Result<(), String> {
        self.inner
            .insert_disk_with_protect(drivenum, data.to_vec(), path, force_write_protect)
            .map_err(|e| format!("insert_disk error: {e}"))
    }

    pub fn eject_disk(&mut self, drivenum: usize) -> Result<(), String> {
        self.inner
            .eject_disk(drivenum)
            .map_err(|e| format!("eject_disk error: {e}"))
    }

    pub fn set_disk_write_protected(
        &mut self,
        drivenum: usize,
        protected: bool,
    ) -> Result<(), String> {
        self.inner
            .set_disk_write_protected(drivenum, protected)
            .map_err(|e| format!("set_disk_write_protected error: {e}"))
    }

    pub fn drain_audio_samples(&mut self) -> Vec<f32> {
        self.inner.drain_audio_samples()
    }

    pub fn cpu_model(&self) -> CpuModel {
        self.inner.cpu_model()
    }

    pub fn ext_mem_kb(&self) -> u32 {
        self.inner.ext_mem_kb()
    }

    pub fn set_clock_mhz(&mut self, clock_mhz: f64) -> f64 {
        self.inner.set_clock_mhz(clock_mhz)
    }

    pub fn clock_mhz(&self) -> f64 {
        self.inner.clock_mhz()
    }

    pub fn dipsw(&self) -> [u8; 3] {
        self.inner.dipsw()
    }

    pub fn set_dipsw(&mut self, dipsw: [u8; 3]) {
        self.inner.set_dipsw(dipsw);
    }

    pub fn memsw(&self) -> [u8; 8] {
        self.inner.memsw()
    }

    pub fn set_memsw(&mut self, memsw: [u8; 8]) {
        self.inner.set_memsw(memsw);
    }

    pub fn set_audio_volumes(&mut self, volume: AudioVolumeConfig) {
        self.inner.set_audio_volumes(volume);
    }

    pub fn set_midi_soundfont(&mut self, loaded: Option<LoadedSoundFont>) -> Result<(), String> {
        self.inner.set_midi_soundfont(loaded)
    }

    pub fn midi_sf2_error(&self) -> Option<String> {
        self.inner.midi_sf2_error()
    }

    pub fn mpu98ii_status(&self) -> Mpu98iiStatus {
        self.inner.mpu98ii_status()
    }

    pub fn take_fdd_activity(&mut self) -> [DiskActivityKind; 2] {
        self.inner.take_fdd_activity()
    }

    pub fn take_hdd_activity(&mut self) -> [DiskActivityKind; 2] {
        self.inner.take_hdd_activity()
    }

    pub fn target_frame_rate_hz(&self) -> f64 {
        self.inner.target_frame_rate_hz()
    }

    pub fn set_io_wait_enabled(&mut self, enabled: bool) {
        self.inner.set_io_wait_enabled(enabled);
    }

    pub fn io_wait_enabled(&self) -> bool {
        self.inner.io_wait_enabled()
    }

    pub fn set_rtc_clock_source(&mut self, source: RtcClockSource) {
        self.inner.set_rtc_clock_source(source);
    }

    pub fn poke_seg_off(&mut self, seg: u16, off: u16, src: &[u8]) {
        self.inner.poke_seg_off(seg, off, src);
    }

    pub fn apply_cpu_patch(&mut self, patch: &CpuRegPatch) -> Result<(), String> {
        self.inner.apply_cpu_patch(patch)
    }
}

impl Default for EmuCore {
    fn default() -> Self {
        Self::new()
    }
}
