// SPDX-License-Identifier: GPL-2.0-or-later

use crate::cpal_audio::{AudioRingBuffer, CpalAudio};
use anyhow::{anyhow, Result};
use eframe::egui;
use qutebee_core::emu_api::{
    AudioVolumeConfig, CpuModel, DiagnosticCapture, DiskActivityKind, FddDriveStatus, FrameOutput,
    LoadedSoundFont, ResetKind, SasiDriveStatus, StopReason, PC98_DEFAULT_DIPSW,
    PC98_DEFAULT_MEMSW,
};
use qutebee_core::input_adapter::InputProcessor;
use qutebee_core::machine::MachineConfig;
use qutebee_core::speed_control::clamp_clock_mhz;
use qutebee_core::sync_state::{EmuInputEvent, EmuInputKind, FrameBuffer, FrameCaptureOptions};
use qutebee_core::types::{MAX_AUDIO_FRAMES_PER_VIDEO_FRAME, PC98_DEFAULT_SPEED, SAMPLE_RATE};
use qutebee_debug::ipc_protocol::{
    decode_step_stop_reason, dispatch_session_command, is_stepping_opcode, stop_reason_to_wire,
    IpcControlState, IpcFrame, IPC_ERR_INVALID_ARG, IPC_ERR_INVALID_STATE,
    IPC_MODE_EXTERNAL_STEPPING, IPC_MODE_FREE_RUN, IPC_MODE_PAUSED, IPC_OK, OP_PAUSE,
    OP_RELOAD_CLEAN, OP_RESET, OP_RESUME, OP_SET_PREVIEW_THROTTLE,
};
use qutebee_debug::DebugSession;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc, Condvar, Mutex, MutexGuard,
};
use std::thread;
use std::time::{Duration, Instant};

const EMU_THREAD_NAME: &str = "qutebee-emu";
const AUTO_FLUSH_DELAY: Duration = Duration::from_secs(1);
const ACTIVITY_HOLD_FRAMES: u8 = 6; // ~100ms LED hold at 60 FPS

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RunnerControlMode {
    #[default]
    FreeRun,
    Paused,
    ExternalStepping,
}

impl RunnerControlMode {
    pub const fn to_wire(self) -> u8 {
        match self {
            Self::FreeRun => IPC_MODE_FREE_RUN,
            Self::Paused => IPC_MODE_PAUSED,
            Self::ExternalStepping => IPC_MODE_EXTERNAL_STEPPING,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RunnerStartOptions {
    pub config_path: Option<PathBuf>,
    pub disk_readonly: bool,
    pub archive_capacity: usize,
    pub initial_paused: bool,
}

#[derive(Debug, Clone)]
pub struct LiveSettingsUpdate {
    pub clock_mhz: f64,
    pub dipsw: [u8; 3],
    pub memsw: [u8; 8],
    pub volume: AudioVolumeConfig,
    pub io_wait_enabled: bool,
}

pub enum EmuCommand {
    InsertFloppy {
        drive: usize,
        path: PathBuf,
        data: Vec<u8>,
        write_protected: bool,
    },
    EjectFloppy {
        drive: usize,
    },
    SetFloppyWriteProtect {
        drive: usize,
        protected: bool,
    },
    FlushFloppies,
    Reset {
        kind: ResetKind,
        held_keys: Vec<u8>,
    },
    ApplySettings(LiveSettingsUpdate),
    SetSoundFont {
        loaded: Option<LoadedSoundFont>,
    },
    CaptureDiagnostic {
        frames: u32,
        reply_tx: Sender<DiagnosticCapture>,
    },
    Pause,
    Resume,
    StepFrameOnce,
    StepInstructionOnce,
    IpcRequest {
        frame: IpcFrame,
        reply_tx: Sender<IpcFrame>,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct EmuStatusSnapshot {
    pub fdd: [FddDriveStatus; 2],
    pub hdd: [SasiDriveStatus; 2],
    pub fdd_activity: [DiskActivityKind; 2],
    pub hdd_activity: [DiskActivityKind; 2],
    pub dipsw: [u8; 3],
    pub memsw: [u8; 8],
    pub clock_mhz: f64,
    pub cpu: CpuModel,
    pub ext_mem_kb: u32,
    pub last_error: Option<String>,
    pub control_mode: RunnerControlMode,
    pub ipc_endpoint: Option<String>,
    pub ipc_client_connected: bool,
    pub last_stop_reason: u32,
    pub last_break_id: u32,
    pub cpu_cs: u16,
    pub cpu_ip: u16,
    pub frame_number: u64,
}

impl Default for EmuStatusSnapshot {
    fn default() -> Self {
        Self {
            fdd: [FddDriveStatus::default(), FddDriveStatus::default()],
            hdd: [SasiDriveStatus::default(), SasiDriveStatus::default()],
            fdd_activity: [DiskActivityKind::Idle; 2],
            hdd_activity: [DiskActivityKind::Idle; 2],
            dipsw: PC98_DEFAULT_DIPSW,
            memsw: PC98_DEFAULT_MEMSW,
            clock_mhz: PC98_DEFAULT_SPEED,
            cpu: CpuModel::V30,
            ext_mem_kb: 0,
            last_error: None,
            control_mode: RunnerControlMode::FreeRun,
            ipc_endpoint: None,
            ipc_client_connected: false,
            last_stop_reason: 0,
            last_break_id: 0,
            cpu_cs: 0,
            cpu_ip: 0,
            frame_number: 0,
        }
    }
}

/// Shared synchronization state used by `ipc_server` without holding a mutable borrow of `EmulatorRunner`.
pub struct RemoteBridge {
    cmd_tx: Sender<EmuCommand>,
    running: Arc<AtomicBool>,
    remote_shutdown: Arc<AtomicBool>,
    status: Arc<Mutex<EmuStatusSnapshot>>,
    pause_sync: Arc<(Mutex<IpcControlState>, Condvar)>,
    egui_ctx: egui::Context,
}

impl Clone for RemoteBridge {
    fn clone(&self) -> Self {
        Self {
            cmd_tx: self.cmd_tx.clone(),
            running: Arc::clone(&self.running),
            remote_shutdown: Arc::clone(&self.remote_shutdown),
            status: Arc::clone(&self.status),
            pause_sync: Arc::clone(&self.pause_sync),
            egui_ctx: self.egui_ctx.clone(),
        }
    }
}

impl RemoteBridge {
    pub fn set_ipc_endpoint(&self, endpoint: Option<String>) {
        lock_unpoisoned(&self.status).ipc_endpoint = endpoint;
        self.egui_ctx.request_repaint();
    }

    pub fn set_client_connected(&self, connected: bool) {
        lock_unpoisoned(&self.status).ipc_client_connected = connected;
        let (lock, _) = &*self.pause_sync;
        lock_unpoisoned(lock).client_connected = u8::from(connected);
        self.egui_ctx.request_repaint();
    }

    pub fn control_state(&self) -> IpcControlState {
        let (lock, _) = &*self.pause_sync;
        *lock_unpoisoned(lock)
    }

    /// Blocks until the emulator enters `Paused` mode (either manually or via BP hit),
    /// the emulator or IPC server shuts down (`cancel`), or `timeout` elapses.
    /// Returns `(reached_pause, latest_control_state)`.
    pub fn wait_for_pause(
        &self,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> (bool, IpcControlState) {
        let (lock, cv) = &*self.pause_sync;
        let deadline = Instant::now() + timeout;
        let mut guard = lock_unpoisoned(lock);
        loop {
            if guard.mode == IPC_MODE_PAUSED {
                return (true, *guard);
            }
            if !self.running.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) {
                return (false, *guard);
            }
            let now = Instant::now();
            let Some(remaining) = deadline.checked_duration_since(now) else {
                return (false, *guard);
            };
            let wait_slice = remaining.min(Duration::from_millis(50));
            let (next_guard, _) = cv
                .wait_timeout(guard, wait_slice)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
    }

    /// Sends an IPC request to the emulator thread and waits synchronously for its response.
    pub fn execute_ipc_request(&self, frame: IpcFrame) -> IpcFrame {
        let opcode = frame.opcode;
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(EmuCommand::IpcRequest { frame, reply_tx })
            .is_err()
        {
            return IpcFrame::err(
                opcode,
                IPC_ERR_INVALID_STATE,
                "Emulator thread is no longer running",
            );
        }
        reply_rx.recv().unwrap_or_else(|_| {
            IpcFrame::err(
                opcode,
                IPC_ERR_INVALID_STATE,
                "Emulator thread closed before replying",
            )
        })
    }

    pub fn request_remote_shutdown(&self) {
        self.remote_shutdown.store(true, Ordering::Release);
        self.running.store(false, Ordering::Release);
        let _ = self.cmd_tx.send(EmuCommand::Shutdown);
        let (_, cv) = &*self.pause_sync;
        cv.notify_all();
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Close);
        self.egui_ctx.request_repaint();
    }
}

pub struct EmulatorRunner {
    emu_thread: Option<thread::JoinHandle<()>>,
    running: Arc<AtomicBool>,
    remote_shutdown: Arc<AtomicBool>,
    cmd_tx: Sender<EmuCommand>,
    input_events: Arc<Mutex<VecDeque<EmuInputEvent>>>,
    latest_frame: Arc<Mutex<Option<FrameBuffer>>>,
    status: Arc<Mutex<EmuStatusSnapshot>>,
    pause_sync: Arc<(Mutex<IpcControlState>, Condvar)>,
    emulated_frames: Arc<AtomicU64>,
    last_input_frame: u64,
    pending_raw_events: Vec<EmuInputEvent>,
    audio: Option<CpalAudio>,
    input_processor: InputProcessor,
    egui_ctx: egui::Context,
}

impl EmulatorRunner {
    pub fn start_with_options(
        machine_config: MachineConfig,
        start_opts: RunnerStartOptions,
        egui_ctx: egui::Context,
    ) -> Result<EmulatorRunner> {
        let session = DebugSession::from_machine_config(
            machine_config,
            start_opts.config_path,
            start_opts.disk_readonly,
            start_opts.archive_capacity,
        )
        .map_err(|e| anyhow!("machine init failed: {e:#}"))?;

        let core = session.core();
        let initial_sf2_err = core
            .midi_sf2_error()
            .map(|e| format!("MIDI SoundFont error: {e}"));
        let initial_mode = if start_opts.initial_paused {
            RunnerControlMode::Paused
        } else {
            RunnerControlMode::FreeRun
        };
        let init_snap = core.snapshot();
        let initial_status = EmuStatusSnapshot {
            fdd: core.fdd_statuses(),
            hdd: core.hdd_statuses(),
            fdd_activity: [DiskActivityKind::Idle; 2],
            hdd_activity: [DiskActivityKind::Idle; 2],
            dipsw: core.dipsw(),
            memsw: core.memsw(),
            clock_mhz: core.clock_mhz(),
            cpu: core.cpu_model(),
            ext_mem_kb: core.ext_mem_kb(),
            last_error: initial_sf2_err,
            control_mode: initial_mode,
            ipc_endpoint: None,
            ipc_client_connected: false,
            last_stop_reason: 0,
            last_break_id: 0,
            cpu_cs: init_snap.cpu.cs,
            cpu_ip: init_snap.cpu.ip,
            frame_number: core.frame_number(),
        };
        let initial_ctrl_state = IpcControlState {
            mode: initial_mode.to_wire(),
            client_connected: 0,
            cs: init_snap.cpu.cs,
            ip: init_snap.cpu.ip,
            last_stop_reason: 0,
            last_break_id: 0,
            frame_number: core.frame_number(),
            total_cycles: core.total_cycles(),
        };

        let mut input_processor = InputProcessor::new();
        input_processor.set_frame_rate_hz(core.target_frame_rate_hz());
        input_processor.set_max_cycles_per_sec(core.max_cycles_per_sec());

        let mut audio = CpalAudio::new();
        if let Err(e) = audio.init() {
            log::warn!("Audio unavailable, continuing without sound: {e:#}");
        }
        let audio_ring = audio.ring.clone();

        let running = Arc::new(AtomicBool::new(true));
        let remote_shutdown = Arc::new(AtomicBool::new(false));
        let (cmd_tx, cmd_rx) = mpsc::channel::<EmuCommand>();
        let input_events = Arc::new(Mutex::new(VecDeque::<EmuInputEvent>::new()));
        let latest_frame = Arc::new(Mutex::new(None::<FrameBuffer>));
        let status = Arc::new(Mutex::new(initial_status));
        let pause_sync = Arc::new((Mutex::new(initial_ctrl_state), Condvar::new()));
        let emulated_frames = Arc::new(AtomicU64::new(0));

        let emu_thread = {
            let state = EmuThreadState::new(
                session,
                initial_mode,
                EmuThreadShared {
                    running: Arc::clone(&running),
                    cmd_rx,
                    input_events: Arc::clone(&input_events),
                    latest_frame: Arc::clone(&latest_frame),
                    status: Arc::clone(&status),
                    pause_sync: Arc::clone(&pause_sync),
                    emulated_frames: Arc::clone(&emulated_frames),
                    audio_ring,
                    egui_ctx: egui_ctx.clone(),
                },
            );
            thread::Builder::new()
                .name(EMU_THREAD_NAME.to_string())
                .spawn(move || state.run())?
        };

        Ok(EmulatorRunner {
            emu_thread: Some(emu_thread),
            running,
            remote_shutdown,
            cmd_tx,
            input_events,
            latest_frame,
            status,
            pause_sync,
            emulated_frames,
            last_input_frame: 0,
            pending_raw_events: Vec::new(),
            audio: Some(audio),
            input_processor,
            egui_ctx,
        })
    }

    pub fn remote_bridge(&self) -> RemoteBridge {
        RemoteBridge {
            cmd_tx: self.cmd_tx.clone(),
            running: Arc::clone(&self.running),
            remote_shutdown: Arc::clone(&self.remote_shutdown),
            status: Arc::clone(&self.status),
            pause_sync: Arc::clone(&self.pause_sync),
            egui_ctx: self.egui_ctx.clone(),
        }
    }

    pub fn remote_shutdown_requested(&self) -> bool {
        self.remote_shutdown.load(Ordering::Acquire)
    }

    pub fn send_command(&self, cmd: EmuCommand) {
        if let Err(err) = self.cmd_tx.send(cmd) {
            log::warn!("Failed to deliver command to emulator thread: {err}");
        }
    }

    pub fn pause(&self) {
        self.send_command(EmuCommand::Pause);
    }

    pub fn resume(&self) {
        self.send_command(EmuCommand::Resume);
    }

    pub fn step_frame_once(&self) {
        self.send_command(EmuCommand::StepFrameOnce);
    }

    pub fn step_instruction_once(&self) {
        self.send_command(EmuCommand::StepInstructionOnce);
    }

    pub fn insert_floppy(&self, drive: usize, path: PathBuf, data: Vec<u8>, write_protected: bool) {
        self.send_command(EmuCommand::InsertFloppy {
            drive,
            path,
            data,
            write_protected,
        });
    }

    pub fn eject_floppy(&self, drive: usize) {
        self.send_command(EmuCommand::EjectFloppy { drive });
    }

    pub fn set_floppy_write_protect(&self, drive: usize, protected: bool) {
        self.send_command(EmuCommand::SetFloppyWriteProtect { drive, protected });
    }

    pub fn flush_floppies(&self) {
        self.send_command(EmuCommand::FlushFloppies);
    }

    pub fn reset_with_held_keys(&mut self, kind: ResetKind, held_keys: Vec<u8>) {
        self.pending_raw_events.clear();
        self.input_processor.reset_cycle_counter();
        lock_unpoisoned(&self.input_events).clear();
        self.send_command(EmuCommand::Reset { kind, held_keys });
    }

    pub fn apply_live_settings(&mut self, update: LiveSettingsUpdate) {
        let clamped_mhz = clamp_clock_mhz(update.clock_mhz);
        let cycles_per_sec = (clamped_mhz * 1_000_000.0).round() as u64;
        self.input_processor.set_max_cycles_per_sec(cycles_per_sec);
        self.send_command(EmuCommand::ApplySettings(update));
    }

    pub fn set_soundfont(&self, loaded: Option<LoadedSoundFont>) {
        self.send_command(EmuCommand::SetSoundFont { loaded });
    }

    pub fn request_diagnostic_capture(&self, frames: u32) -> Receiver<DiagnosticCapture> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_command(EmuCommand::CaptureDiagnostic { frames, reply_tx });
        reply_rx
    }

    pub fn status_snapshot(&self) -> EmuStatusSnapshot {
        lock_unpoisoned(&self.status).clone()
    }

    pub fn clear_last_error(&self) {
        lock_unpoisoned(&self.status).last_error = None;
    }

    pub fn set_last_error(&self, msg: String) {
        lock_unpoisoned(&self.status).last_error = Some(msg);
    }

    pub fn push_inputs(&mut self, events: Vec<EmuInputEvent>, end_ticks_ms: u64) {
        self.push_inputs_inner(events, end_ticks_ms, false);
    }

    /// Discards queued raw input events accumulated on the UI thread (e.g. while paused).
    pub fn discard_pending_inputs(&mut self) {
        self.pending_raw_events.clear();
        self.last_input_frame = self.emulated_frames.load(Ordering::Acquire);
    }

    /// Immediately flushes input events without waiting for the next emulated frame.
    /// Used when releasing transient keys on modal entry so releases are never stuck while modal is open.
    pub fn push_inputs_immediate(&mut self, events: Vec<EmuInputEvent>, end_ticks_ms: u64) {
        self.push_inputs_inner(events, end_ticks_ms, true);
    }

    fn push_inputs_inner(
        &mut self,
        events: Vec<EmuInputEvent>,
        end_ticks_ms: u64,
        force_immediate: bool,
    ) {
        if events.iter().any(|e| e.kind == EmuInputKind::Quit) {
            self.running.store(false, Ordering::Relaxed);
        }
        self.pending_raw_events.extend(events);

        let produced = self.emulated_frames.load(Ordering::Acquire);
        if !force_immediate && produced <= self.last_input_frame {
            return;
        }
        let skipped = produced.saturating_sub(self.last_input_frame);
        self.last_input_frame = produced;

        if skipped > 1 {
            self.input_processor.set_start_ticks(end_ticks_ms);
        }

        let batch = std::mem::take(&mut self.pending_raw_events);
        self.input_processor.update_inputs(batch, end_ticks_ms);

        if self.input_processor.quit_requested() {
            self.running.store(false, Ordering::Relaxed);
        }
        if self.input_processor.debug1_pressed() {
            #[cfg(debug_assertions)]
            {
                use qutebee_core::types::LOGGING_ENABLED;
                let next = !LOGGING_ENABLED.load(Ordering::Relaxed);
                LOGGING_ENABLED.store(next, Ordering::Relaxed);
                log::debug!("[EMU] F11 toggled: LOGGING_ENABLED={next}");
            }
        }
        if self.input_processor.debug2_pressed() {
            use qutebee_core::types::DEBUG2_FIRED;
            DEBUG2_FIRED.store(true, Ordering::Relaxed);
            log::info!("[EMU] F12 probe triggered");
        }

        let new_events = self.input_processor.events();
        if !new_events.is_empty() {
            lock_unpoisoned(&self.input_events).extend(new_events);
        }
    }

    pub fn poll_latest_frame(&mut self, ticks_ms: u64) -> Option<FrameBuffer> {
        let fb = lock_unpoisoned(&self.latest_frame).take();
        if fb.is_some() {
            self.input_processor.set_start_ticks(ticks_ms);
        }
        fb
    }

    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(EmuCommand::Shutdown);
        self.running.store(false, Ordering::Relaxed);
        let (_, cv) = &*self.pause_sync;
        cv.notify_all();
        self.audio.take();
        if let Some(handle) = self.emu_thread.take() {
            if handle.join().is_err() {
                log::error!("Emulator thread panicked");
            }
        }
    }

    pub fn quit_requested(&self) -> bool {
        self.input_processor.quit_requested() || !self.running.load(Ordering::Relaxed)
    }
}

struct EmuThreadShared {
    running: Arc<AtomicBool>,
    cmd_rx: Receiver<EmuCommand>,
    input_events: Arc<Mutex<VecDeque<EmuInputEvent>>>,
    latest_frame: Arc<Mutex<Option<FrameBuffer>>>,
    status: Arc<Mutex<EmuStatusSnapshot>>,
    pause_sync: Arc<(Mutex<IpcControlState>, Condvar)>,
    emulated_frames: Arc<AtomicU64>,
    audio_ring: Arc<AudioRingBuffer>,
    egui_ctx: egui::Context,
}

#[derive(Default)]
struct CommandEffects {
    status_changed: bool,
    last_error: Option<String>,
    clear_error: bool,
}

fn update_activity_hold(
    hold: &mut [(DiskActivityKind, u8); 2],
    raw: [DiskActivityKind; 2],
) -> [DiskActivityKind; 2] {
    let mut out = [DiskActivityKind::Idle; 2];
    for i in 0..2 {
        match raw[i] {
            DiskActivityKind::Write => {
                hold[i] = (DiskActivityKind::Write, ACTIVITY_HOLD_FRAMES);
            }
            DiskActivityKind::Read => {
                if hold[i].0 == DiskActivityKind::Write && hold[i].1 > 0 {
                    hold[i].1 = hold[i].1.saturating_sub(1);
                } else {
                    hold[i] = (DiskActivityKind::Read, ACTIVITY_HOLD_FRAMES);
                }
            }
            DiskActivityKind::Idle => {
                if hold[i].1 > 0 {
                    hold[i].1 -= 1;
                    if hold[i].1 == 0 {
                        hold[i].0 = DiskActivityKind::Idle;
                    }
                } else {
                    hold[i].0 = DiskActivityKind::Idle;
                }
            }
        }
        out[i] = hold[i].0;
    }
    out
}

struct EmuThreadState {
    session: DebugSession,
    control_mode: RunnerControlMode,
    shared: EmuThreadShared,
    silence: Vec<f32>,
    next_frame_time: Instant,
    local_events: VecDeque<EmuInputEvent>,
    dirty_since: Option<Instant>,
    last_dirty_flags: [bool; 2],
    last_hdd_dirty_flags: [bool; 2],
    last_dipsw: [u8; 3],
    last_memsw: [u8; 8],
    fdd_hold: [(DiskActivityKind, u8); 2],
    hdd_hold: [(DiskActivityKind, u8); 2],
    last_fdd_act: [DiskActivityKind; 2],
    last_hdd_act: [DiskActivityKind; 2],
    pending_diag_reply: Option<Sender<DiagnosticCapture>>,
    preview_every_n: u32, // 0 = auto ~30ms throttle
    last_stop: (u32, u32),
}

impl EmuThreadState {
    fn new(
        session: DebugSession,
        control_mode: RunnerControlMode,
        shared: EmuThreadShared,
    ) -> Self {
        let last_dipsw = session.core().dipsw();
        let last_memsw = session.core().memsw();
        Self {
            session,
            control_mode,
            shared,
            silence: vec![0.0f32; MAX_AUDIO_FRAMES_PER_VIDEO_FRAME * 2],
            next_frame_time: Instant::now(),
            local_events: VecDeque::new(),
            dirty_since: None,
            last_dirty_flags: [false, false],
            last_hdd_dirty_flags: [false, false],
            last_dipsw,
            last_memsw,
            fdd_hold: [(DiskActivityKind::Idle, 0); 2],
            hdd_hold: [(DiskActivityKind::Idle, 0); 2],
            last_fdd_act: [DiskActivityKind::Idle; 2],
            last_hdd_act: [DiskActivityKind::Idle; 2],
            pending_diag_reply: None,
            preview_every_n: 0,
            last_stop: (0, 0),
        }
    }

    fn run(mut self) {
        let initial_pad_samples =
            ((SAMPLE_RATE / self.session.core().target_frame_rate_hz()).ceil() as usize * 2)
                .min(self.silence.len());
        self.shared
            .audio_ring
            .write(&self.silence[..initial_pad_samples]);

        // Publish initial screen when starting paused so the window isn't blank.
        if self.control_mode == RunnerControlMode::Paused {
            let fb = self.session.core_mut().render_screen();
            *lock_unpoisoned(&self.shared.latest_frame) = Some(fb);
            self.publish_control_state();
        }

        while self.shared.running.load(Ordering::Relaxed) {
            let mut fx = CommandEffects::default();

            let Some(pending_cmds) = self.collect_pending_commands() else {
                break;
            };
            for cmd in pending_cmds {
                if !self.handle_command(cmd, &mut fx) {
                    break;
                }
            }

            if !self.shared.running.load(Ordering::Relaxed) {
                break;
            }

            if self.control_mode != RunnerControlMode::FreeRun {
                self.sync_paused_status(fx);
                continue;
            }

            self.run_freerun_frame(fx);
        }

        let (_, cv) = &*self.shared.pause_sync;
        cv.notify_all();

        if !self.session.is_disk_readonly() {
            if let Err(e) = self.session.flush_to_disk() {
                log::error!("Failed to flush disk images on shutdown: {e:#}");
            }
        }
    }

    fn publish_control_state(&self) -> IpcControlState {
        let snap = self.session.core().snapshot();
        let frame_number = self.session.core().frame_number();
        let total_cycles = self.session.core().total_cycles();
        let client_connected = {
            let mut st = lock_unpoisoned(&self.shared.status);
            st.control_mode = self.control_mode;
            st.last_stop_reason = self.last_stop.0;
            st.last_break_id = self.last_stop.1;
            st.cpu_cs = snap.cpu.cs;
            st.cpu_ip = snap.cpu.ip;
            st.frame_number = frame_number;
            st.ipc_client_connected
        };
        let ctrl = IpcControlState {
            mode: self.control_mode.to_wire(),
            client_connected: u8::from(client_connected),
            cs: snap.cpu.cs,
            ip: snap.cpu.ip,
            last_stop_reason: self.last_stop.0,
            last_break_id: self.last_stop.1,
            frame_number,
            total_cycles,
        };
        let (lock, cv) = &*self.shared.pause_sync;
        *lock_unpoisoned(lock) = ctrl;
        if self.control_mode == RunnerControlMode::Paused {
            cv.notify_all();
        }
        self.shared.egui_ctx.request_repaint();
        ctrl
    }

    fn collect_pending_commands(&self) -> Option<Vec<EmuCommand>> {
        let mut pending = Vec::new();
        if self.control_mode == RunnerControlMode::Paused {
            match self.shared.cmd_rx.recv_timeout(Duration::from_millis(16)) {
                Ok(cmd) => pending.push(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.shared.running.store(false, Ordering::Relaxed);
                    return None;
                }
            }
        }
        while let Ok(cmd) = self.shared.cmd_rx.try_recv() {
            pending.push(cmd);
        }
        Some(pending)
    }

    fn clear_volatile_runtime_state(&mut self) {
        self.local_events.clear();
        self.pending_diag_reply = None;
        lock_unpoisoned(&self.shared.input_events).clear();
        self.dirty_since = None;
        self.last_stop = (0, 0);
        self.fdd_hold = [(DiskActivityKind::Idle, 0); 2];
        self.hdd_hold = [(DiskActivityKind::Idle, 0); 2];
        self.last_fdd_act = [DiskActivityKind::Idle; 2];
        self.last_hdd_act = [DiskActivityKind::Idle; 2];
    }

    fn poll_pending_diagnostic(&mut self) {
        if self.pending_diag_reply.is_some() {
            if let Some(capture) = self.session.core_mut().take_diagnostic_capture() {
                if let Some(tx) = self.pending_diag_reply.take() {
                    let _ = tx.send(capture);
                    self.shared.egui_ctx.request_repaint();
                }
            }
        }
    }

    fn flush_pending_diagnostic_on_pause(&mut self) {
        if let Some(tx) = self.pending_diag_reply.take() {
            let capture = self
                .session
                .core_mut()
                .take_diagnostic_capture()
                .unwrap_or_else(|| self.session.core().capture_instant_diagnostic());
            let _ = tx.send(capture);
            self.shared.egui_ctx.request_repaint();
        }
    }

    /// Processes a single `EmuCommand`. Returns `false` when `EmuCommand::Shutdown` is received.
    fn handle_command(&mut self, cmd: EmuCommand, fx: &mut CommandEffects) -> bool {
        match cmd {
            EmuCommand::InsertFloppy {
                drive,
                path,
                data,
                write_protected,
            } => {
                match self.session.insert_floppy_bytes(
                    drive,
                    &data,
                    Some(path.clone()),
                    write_protected,
                ) {
                    Ok(()) => {
                        log::info!("Inserted FDD{} image: {}", drive + 1, path.display());
                        self.dirty_since = None;
                        fx.clear_error = true;
                    }
                    Err(e) => {
                        log::error!("Failed to insert FDD{}: {e:#}", drive + 1);
                        fx.last_error = Some(format!("FDD{} open failed: {e:#}", drive + 1));
                    }
                }
                fx.status_changed = true;
            }
            EmuCommand::EjectFloppy { drive } => {
                if let Err(e) = self.session.eject_floppy(drive) {
                    log::error!("Failed to eject FDD{}: {e:#}", drive + 1);
                    fx.last_error = Some(format!("FDD{} eject failed: {e:#}", drive + 1));
                } else {
                    log::info!("Ejected FDD{}", drive + 1);
                    fx.clear_error = true;
                }
                fx.status_changed = true;
            }
            EmuCommand::SetFloppyWriteProtect { drive, protected } => {
                if let Err(e) = self.session.set_floppy_write_protected(drive, protected) {
                    log::error!("Failed to update FDD{} write protect: {e:#}", drive + 1);
                    fx.last_error = Some(format!("{e:#}"));
                } else {
                    fx.clear_error = true;
                }
                fx.status_changed = true;
            }
            EmuCommand::FlushFloppies => {
                if let Err(e) = self.session.flush_to_disk() {
                    log::error!("Failed to flush disk images: {e:#}");
                    fx.last_error = Some(format!("{e:#}"));
                } else {
                    self.dirty_since = None;
                    fx.clear_error = true;
                }
                fx.status_changed = true;
            }
            EmuCommand::Reset { kind, held_keys } => {
                self.local_events.clear();
                self.pending_diag_reply = None;
                lock_unpoisoned(&self.shared.input_events).clear();
                if let Err(e) = self.session.reset(kind) {
                    log::error!("System reset ({kind:?}) failed: {e:#}");
                    fx.last_error = Some(format!("{e:#}"));
                } else {
                    log::info!("System reset executed ({kind:?})");
                    self.clear_volatile_runtime_state();
                    fx.clear_error = true;
                    for scan_code in held_keys {
                        self.local_events.push_back(EmuInputEvent {
                            kind: EmuInputKind::Key,
                            timestamp_ms: 0,
                            fire_cycle: 0,
                            scan_code: scan_code & 0x7F,
                            pressed: true,
                            x_rel: 0,
                            y_rel: 0,
                        });
                    }
                    if self.control_mode == RunnerControlMode::Paused {
                        let fb = self.session.core_mut().render_screen();
                        *lock_unpoisoned(&self.shared.latest_frame) = Some(fb);
                        self.publish_control_state();
                    }
                }
                fx.status_changed = true;
            }
            EmuCommand::ApplySettings(upd) => {
                let core = self.session.core_mut();
                core.set_clock_mhz(upd.clock_mhz);
                core.set_dipsw(upd.dipsw);
                core.set_memsw(upd.memsw);
                core.set_audio_volumes(upd.volume);
                core.set_io_wait_enabled(upd.io_wait_enabled);
                fx.clear_error = true;
                fx.status_changed = true;
            }
            EmuCommand::SetSoundFont { loaded } => {
                match self.session.core_mut().set_midi_soundfont(loaded) {
                    Ok(()) => {
                        fx.clear_error = true;
                    }
                    Err(e) => {
                        log::error!("Failed to apply SoundFont: {e}");
                        fx.last_error = Some(format!("MIDI SoundFont error: {e}"));
                    }
                }
                fx.status_changed = true;
            }
            EmuCommand::CaptureDiagnostic { frames, reply_tx } => {
                if frames == 0 || self.control_mode != RunnerControlMode::FreeRun {
                    let _ = reply_tx.send(self.session.core().capture_instant_diagnostic());
                    self.shared.egui_ctx.request_repaint();
                } else {
                    self.session.core_mut().start_debug_probe(frames, false);
                    self.pending_diag_reply = Some(reply_tx);
                }
            }
            EmuCommand::Pause => {
                self.control_mode = RunnerControlMode::Paused;
                self.flush_pending_diagnostic_on_pause();
                self.publish_control_state();
            }
            EmuCommand::Resume => {
                self.control_mode = RunnerControlMode::FreeRun;
                self.last_stop = (0, 0);
                self.next_frame_time = Instant::now();
                self.publish_control_state();
            }
            EmuCommand::StepFrameOnce => {
                self.control_mode = RunnerControlMode::Paused;
                let out = self.session.step_frame(FrameCaptureOptions::default());
                self.last_stop = stop_reason_to_wire(out.run_result.stop_reason);
                if !out.framebuffer.pixels.is_empty() {
                    *lock_unpoisoned(&self.shared.latest_frame) = Some(out.framebuffer.clone());
                    self.shared.emulated_frames.fetch_add(1, Ordering::Release);
                }
                self.flush_pending_diagnostic_on_pause();
                self.publish_control_state();
                fx.status_changed = true;
            }
            EmuCommand::StepInstructionOnce => {
                self.control_mode = RunnerControlMode::Paused;
                let res = self.session.step_instruction();
                self.last_stop = stop_reason_to_wire(res.stop_reason);
                self.flush_pending_diagnostic_on_pause();
                self.publish_control_state();
                fx.status_changed = true;
            }
            EmuCommand::IpcRequest { frame, reply_tx } => {
                let resp = self.handle_ipc_request(frame, fx);
                let _ = reply_tx.send(resp);
            }
            EmuCommand::Shutdown => {
                self.shared.running.store(false, Ordering::Relaxed);
                self.pending_diag_reply = None;
                return false;
            }
        }
        true
    }

    fn handle_ipc_request(&mut self, frame: IpcFrame, fx: &mut CommandEffects) -> IpcFrame {
        match frame.opcode {
            OP_PAUSE => {
                self.control_mode = RunnerControlMode::Paused;
                self.flush_pending_diagnostic_on_pause();
                IpcFrame::ok(OP_PAUSE, self.publish_control_state().encode())
            }
            OP_RESUME => {
                self.control_mode = RunnerControlMode::FreeRun;
                self.last_stop = (0, 0);
                self.next_frame_time = Instant::now();
                IpcFrame::ok(OP_RESUME, self.publish_control_state().encode())
            }
            OP_SET_PREVIEW_THROTTLE => {
                if frame.payload.len() < 4 {
                    IpcFrame::err(
                        OP_SET_PREVIEW_THROTTLE,
                        IPC_ERR_INVALID_ARG,
                        "Missing every_n_frames u32",
                    )
                } else {
                    self.preview_every_n = u32::from_le_bytes([
                        frame.payload[0],
                        frame.payload[1],
                        frame.payload[2],
                        frame.payload[3],
                    ]);
                    IpcFrame::ok(OP_SET_PREVIEW_THROTTLE, Vec::new())
                }
            }
            _ => {
                let is_step = is_stepping_opcode(frame.opcode);
                if is_step {
                    self.control_mode = RunnerControlMode::ExternalStepping;
                    self.publish_control_state();
                }
                let latest_frame = &self.shared.latest_frame;
                let emulated_frames = &self.shared.emulated_frames;
                let egui_ctx = &self.shared.egui_ctx;
                let mut on_preview = |out: &FrameOutput| {
                    if !out.framebuffer.pixels.is_empty() {
                        *lock_unpoisoned(latest_frame) = Some(out.framebuffer.clone());
                        emulated_frames.fetch_add(1, Ordering::Release);
                        egui_ctx.request_repaint();
                    }
                };
                let resp = dispatch_session_command(
                    &mut self.session,
                    &frame,
                    self.preview_every_n,
                    &mut on_preview,
                );
                if is_step {
                    if let Some(stop) = decode_step_stop_reason(frame.opcode, &resp) {
                        self.last_stop = stop;
                    }
                    self.control_mode = RunnerControlMode::Paused;
                    self.flush_pending_diagnostic_on_pause();
                } else if resp.status == IPC_OK
                    && matches!(frame.opcode, OP_RESET | OP_RELOAD_CLEAN)
                {
                    self.clear_volatile_runtime_state();
                    if self.control_mode == RunnerControlMode::Paused {
                        let fb = self.session.core_mut().render_screen();
                        *lock_unpoisoned(&self.shared.latest_frame) = Some(fb);
                        self.shared.egui_ctx.request_repaint();
                    }
                }
                self.publish_control_state();
                fx.status_changed = true;
                resp
            }
        }
    }

    fn sync_paused_status(&mut self, fx: CommandEffects) {
        if !(fx.status_changed || fx.last_error.is_some() || fx.clear_error) {
            return;
        }
        let core = self.session.core();
        let cur_statuses = core.fdd_statuses();
        let cur_hdd_statuses = core.hdd_statuses();
        let mut snap = lock_unpoisoned(&self.shared.status);
        snap.fdd = cur_statuses;
        snap.hdd = cur_hdd_statuses;
        snap.fdd_activity = self.last_fdd_act;
        snap.hdd_activity = self.last_hdd_act;
        snap.dipsw = core.dipsw();
        snap.memsw = core.memsw();
        snap.clock_mhz = core.clock_mhz();
        if let Some(err) = fx.last_error {
            snap.last_error = Some(err);
        } else if fx.clear_error {
            snap.last_error = None;
        }
        self.shared.egui_ctx.request_repaint();
    }

    fn run_freerun_frame(&mut self, mut fx: CommandEffects) {
        {
            let mut shared = lock_unpoisoned(&self.shared.input_events);
            self.local_events.extend(shared.drain(..));
        }
        let frame_out = self
            .session
            .run_frame_with_events(&mut self.local_events, FrameCaptureOptions::default())
            .clone();

        self.poll_pending_diagnostic();

        // Auto-pause on breakpoint / watchpoint hit during FreeRun.
        if frame_out.run_result.stop_reason != StopReason::FrameComplete {
            self.last_stop = stop_reason_to_wire(frame_out.run_result.stop_reason);
            self.control_mode = RunnerControlMode::Paused;
            self.flush_pending_diagnostic_on_pause();
            self.publish_control_state();
        }

        // Debounced auto-flush (skipped in disk_readonly mode).
        if !self.session.is_disk_readonly() && self.session.core().has_dirty_disk() {
            let started = *self.dirty_since.get_or_insert_with(Instant::now);
            if started.elapsed() >= AUTO_FLUSH_DELAY {
                if let Err(e) = self.session.flush_to_disk() {
                    log::error!("Auto-flush failed: {e:#}");
                    fx.last_error = Some(format!("{e:#}"));
                }
                self.dirty_since = None;
                fx.status_changed = true;
            }
        } else {
            self.dirty_since = None;
        }

        self.sync_freerun_status(frame_out.fdd_activity, frame_out.hdd_activity, fx);

        // Keep live frame/cycle counter fresh for OP_PING / OP_GET_CONTROL_STATE during FreeRun.
        {
            let (lock, _) = &*self.shared.pause_sync;
            let mut ctrl = lock_unpoisoned(lock);
            ctrl.mode = self.control_mode.to_wire();
            ctrl.frame_number = frame_out.frame_number;
            ctrl.total_cycles = frame_out.total_cycles;
        }

        *lock_unpoisoned(&self.shared.latest_frame) = Some(frame_out.framebuffer);
        self.shared.emulated_frames.fetch_add(1, Ordering::Release);
        self.shared.egui_ctx.request_repaint();

        self.pace_and_write_audio(&frame_out.audio_samples, frame_out.target_frame_rate_hz);
    }

    fn sync_freerun_status(
        &mut self,
        fdd_raw: [DiskActivityKind; 2],
        hdd_raw: [DiskActivityKind; 2],
        fx: CommandEffects,
    ) {
        let cur_fdd_act = update_activity_hold(&mut self.fdd_hold, fdd_raw);
        let cur_hdd_act = update_activity_hold(&mut self.hdd_hold, hdd_raw);

        let core = self.session.core();
        let cur_statuses = core.fdd_statuses();
        let cur_hdd_statuses = core.hdd_statuses();
        let cur_dirty = [cur_statuses[0].dirty, cur_statuses[1].dirty];
        let cur_hdd_dirty = [cur_hdd_statuses[0].dirty, cur_hdd_statuses[1].dirty];
        let cur_dipsw = core.dipsw();
        let cur_memsw = core.memsw();

        if fx.status_changed
            || cur_dirty != self.last_dirty_flags
            || cur_hdd_dirty != self.last_hdd_dirty_flags
            || cur_fdd_act != self.last_fdd_act
            || cur_hdd_act != self.last_hdd_act
            || cur_dipsw != self.last_dipsw
            || cur_memsw != self.last_memsw
            || fx.last_error.is_some()
            || fx.clear_error
        {
            self.last_dirty_flags = cur_dirty;
            self.last_hdd_dirty_flags = cur_hdd_dirty;
            self.last_fdd_act = cur_fdd_act;
            self.last_hdd_act = cur_hdd_act;
            self.last_dipsw = cur_dipsw;
            self.last_memsw = cur_memsw;
            let mut snap = lock_unpoisoned(&self.shared.status);
            snap.fdd = cur_statuses;
            snap.hdd = cur_hdd_statuses;
            snap.fdd_activity = cur_fdd_act;
            snap.hdd_activity = cur_hdd_act;
            snap.dipsw = cur_dipsw;
            snap.memsw = cur_memsw;
            snap.clock_mhz = core.clock_mhz();
            snap.frame_number = core.frame_number();
            if let Some(err) = fx.last_error {
                snap.last_error = Some(err);
            } else if fx.clear_error {
                snap.last_error = None;
            }
        }
    }

    fn pace_and_write_audio(&mut self, audio_samples: &[f32], target_frame_rate_hz: f64) {
        let frame_hz = target_frame_rate_hz.clamp(20.0, 120.0);
        let min_audio_samples =
            ((SAMPLE_RATE / frame_hz).ceil() as usize * 2).min(self.silence.len());

        self.shared.audio_ring.write(audio_samples);
        let current_len = self.shared.audio_ring.len();
        if current_len < min_audio_samples {
            let padding = min_audio_samples - current_len;
            self.shared.audio_ring.write(&self.silence[..padding]);
        }

        if !self.shared.running.load(Ordering::Relaxed)
            || self.control_mode != RunnerControlMode::FreeRun
        {
            return;
        }

        let target_frame_duration = Duration::from_secs_f64(1.0 / frame_hz);
        self.next_frame_time += target_frame_duration;
        let now = Instant::now();
        if let Some(remaining) = self.next_frame_time.checked_duration_since(now) {
            thread::sleep(remaining);
        } else {
            self.next_frame_time = now;
        }
    }
}

impl Drop for EmulatorRunner {
    fn drop(&mut self) {
        self.shutdown();
    }
}
