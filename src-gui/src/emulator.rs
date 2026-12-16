// SPDX-License-Identifier: GPL-2.0-or-later

use crate::cpal_audio::{AudioRingBuffer, CpalAudio};
use anyhow::{anyhow, Result};
use eframe::egui;
use qutebee_core::emu_api::{
    AudioVolumeConfig, CpuModel, DiagnosticCapture, DiskActivityKind, FddDriveStatus,
    LoadedSoundFont, ResetKind, SasiDriveStatus, StopReason, PC98_DEFAULT_DIPSW,
    PC98_DEFAULT_MEMSW,
};
use qutebee_core::input_adapter::InputProcessor;
use qutebee_core::machine::MachineConfig;
use qutebee_core::speed_control::clamp_clock_mhz;
use qutebee_core::sync_state::{EmuInputEvent, EmuInputKind, FrameBuffer, FrameCaptureOptions};
use qutebee_core::types::{MAX_AUDIO_FRAMES_PER_VIDEO_FRAME, PC98_DEFAULT_SPEED, SAMPLE_RATE};
use qutebee_debug::ipc_protocol::{
    dispatch_session_command, stop_reason_to_wire, IpcControlState, IpcFrame, IPC_ERR_INVALID_ARG,
    IPC_ERR_INVALID_STATE, IPC_MODE_EXTERNAL_STEPPING, IPC_MODE_FREE_RUN, IPC_MODE_PAUSED,
    OP_PAUSE, OP_RESUME, OP_RUN_CYCLES, OP_RUN_UNTIL_BREAK, OP_SET_PREVIEW_THROTTLE, OP_SHUTDOWN,
    OP_STEP_FRAME, OP_STEP_FRAMES, OP_STEP_INSTRUCTION, OP_STEP_OVER,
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
    /// the emulator stops running, or `timeout` elapses.
    /// Returns `(reached_pause, latest_control_state)`.
    pub fn wait_for_pause(&self, timeout: Duration) -> (bool, IpcControlState) {
        let (lock, cv) = &*self.pause_sync;
        let deadline = Instant::now() + timeout;
        let mut guard = lock_unpoisoned(lock);
        loop {
            if guard.mode == IPC_MODE_PAUSED {
                return (true, *guard);
            }
            if !self.running.load(Ordering::Relaxed) {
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
    #[allow(dead_code)]
    pub fn start_with_config(
        machine_config: MachineConfig,
        egui_ctx: egui::Context,
    ) -> Result<EmulatorRunner> {
        Self::start_with_options(machine_config, RunnerStartOptions::default(), egui_ctx)
    }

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
            let running = running.clone();
            let remote_shutdown = remote_shutdown.clone();
            let input_events = input_events.clone();
            let latest_frame = latest_frame.clone();
            let status = status.clone();
            let pause_sync = pause_sync.clone();
            let emulated_frames = emulated_frames.clone();
            let egui_ctx = egui_ctx.clone();
            thread::Builder::new()
                .name(EMU_THREAD_NAME.to_string())
                .spawn(move || {
                    Self::emulator_thread(
                        session,
                        initial_mode,
                        running,
                        remote_shutdown,
                        cmd_rx,
                        input_events,
                        latest_frame,
                        status,
                        pause_sync,
                        emulated_frames,
                        audio_ring,
                        egui_ctx,
                    );
                })?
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
        if events.iter().any(|e| e.kind == EmuInputKind::Quit) {
            self.running.store(false, Ordering::Relaxed);
        }
        self.pending_raw_events.extend(events);

        let produced = self.emulated_frames.load(Ordering::Acquire);
        if produced <= self.last_input_frame {
            return;
        }
        let skipped = produced - self.last_input_frame;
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

    #[allow(clippy::too_many_arguments)]
    fn publish_control_state(
        session: &DebugSession,
        mode: RunnerControlMode,
        last_stop: (u32, u32),
        status: &Arc<Mutex<EmuStatusSnapshot>>,
        pause_sync: &Arc<(Mutex<IpcControlState>, Condvar)>,
        egui_ctx: &egui::Context,
    ) -> IpcControlState {
        let snap = session.core().snapshot();
        let frame_number = session.core().frame_number();
        let total_cycles = session.core().total_cycles();
        let client_connected = {
            let mut st = lock_unpoisoned(status);
            st.control_mode = mode;
            st.last_stop_reason = last_stop.0;
            st.last_break_id = last_stop.1;
            st.cpu_cs = snap.cpu.cs;
            st.cpu_ip = snap.cpu.ip;
            st.frame_number = frame_number;
            st.ipc_client_connected
        };
        let ctrl = IpcControlState {
            mode: mode.to_wire(),
            client_connected: u8::from(client_connected),
            cs: snap.cpu.cs,
            ip: snap.cpu.ip,
            last_stop_reason: last_stop.0,
            last_break_id: last_stop.1,
            frame_number,
            total_cycles,
        };
        let (lock, cv) = &**pause_sync;
        *lock_unpoisoned(lock) = ctrl;
        if mode == RunnerControlMode::Paused {
            cv.notify_all();
        }
        egui_ctx.request_repaint();
        ctrl
    }

    fn is_stepping_opcode(opcode: u16) -> bool {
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

    #[allow(clippy::too_many_arguments)]
    fn emulator_thread(
        mut session: DebugSession,
        mut control_mode: RunnerControlMode,
        running: Arc<AtomicBool>,
        remote_shutdown: Arc<AtomicBool>,
        cmd_rx: Receiver<EmuCommand>,
        input_events: Arc<Mutex<VecDeque<EmuInputEvent>>>,
        latest_frame: Arc<Mutex<Option<FrameBuffer>>>,
        status: Arc<Mutex<EmuStatusSnapshot>>,
        pause_sync: Arc<(Mutex<IpcControlState>, Condvar)>,
        emulated_frames: Arc<AtomicU64>,
        audio_ring: Arc<AudioRingBuffer>,
        egui_ctx: egui::Context,
    ) {
        let silence = vec![0.0f32; MAX_AUDIO_FRAMES_PER_VIDEO_FRAME * 2];
        let initial_pad_samples =
            ((SAMPLE_RATE / session.core().target_frame_rate_hz()).ceil() as usize * 2)
                .min(silence.len());
        audio_ring.write(&silence[..initial_pad_samples]);

        let mut next_frame_time = Instant::now();
        let mut local_events: VecDeque<EmuInputEvent> = VecDeque::new();
        let mut dirty_since: Option<Instant> = None;
        let mut last_dirty_flags = [false, false];
        let mut last_hdd_dirty_flags = [false, false];
        let mut last_dipsw = session.core().dipsw();
        let mut last_memsw = session.core().memsw();
        let mut fdd_hold: [(DiskActivityKind, u8); 2] = [(DiskActivityKind::Idle, 0); 2];
        let mut hdd_hold: [(DiskActivityKind, u8); 2] = [(DiskActivityKind::Idle, 0); 2];
        let mut last_fdd_act = [DiskActivityKind::Idle; 2];
        let mut last_hdd_act = [DiskActivityKind::Idle; 2];
        let mut pending_diag_reply: Option<Sender<DiagnosticCapture>> = None;
        let mut preview_every_n: u32 = 0; // 0 = auto ~30ms throttle
        let mut last_stop: (u32, u32) = (0, 0);

        // Publish initial screen when starting paused so the window isn't blank.
        if control_mode == RunnerControlMode::Paused {
            let fb = session.core_mut().render_screen();
            *lock_unpoisoned(&latest_frame) = Some(fb);
            Self::publish_control_state(
                &session,
                control_mode,
                last_stop,
                &status,
                &pause_sync,
                &egui_ctx,
            );
        }

        while running.load(Ordering::Relaxed) {
            let mut status_changed = false;
            let mut last_error: Option<String> = None;
            let mut clear_error = false;

            // Collect commands: block briefly when paused to avoid busy-waiting.
            let mut pending_cmds: Vec<EmuCommand> = Vec::new();
            if control_mode == RunnerControlMode::Paused {
                match cmd_rx.recv_timeout(Duration::from_millis(16)) {
                    Ok(cmd) => pending_cmds.push(cmd),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        running.store(false, Ordering::Relaxed);
                        break;
                    }
                }
            }
            while let Ok(cmd) = cmd_rx.try_recv() {
                pending_cmds.push(cmd);
            }

            for cmd in pending_cmds {
                match cmd {
                    EmuCommand::InsertFloppy {
                        drive,
                        path,
                        data,
                        write_protected,
                    } => {
                        match session.insert_floppy_bytes(
                            drive,
                            &data,
                            Some(path.clone()),
                            write_protected,
                        ) {
                            Ok(()) => {
                                log::info!("Inserted FDD{} image: {}", drive + 1, path.display());
                                dirty_since = None;
                                clear_error = true;
                            }
                            Err(e) => {
                                log::error!("Failed to insert FDD{}: {e:#}", drive + 1);
                                last_error = Some(format!("FDD{} open failed: {e:#}", drive + 1));
                            }
                        }
                        status_changed = true;
                    }
                    EmuCommand::EjectFloppy { drive } => {
                        if let Err(e) = session.eject_floppy(drive) {
                            log::error!("Failed to eject FDD{}: {e:#}", drive + 1);
                            last_error = Some(format!("FDD{} eject failed: {e:#}", drive + 1));
                        } else {
                            log::info!("Ejected FDD{}", drive + 1);
                            clear_error = true;
                        }
                        status_changed = true;
                    }
                    EmuCommand::SetFloppyWriteProtect { drive, protected } => {
                        if let Err(e) = session.set_floppy_write_protected(drive, protected) {
                            log::error!("Failed to update FDD{} write protect: {e:#}", drive + 1);
                            last_error = Some(format!("{e:#}"));
                        } else {
                            clear_error = true;
                        }
                        status_changed = true;
                    }
                    EmuCommand::FlushFloppies => {
                        if let Err(e) = session.flush_to_disk() {
                            log::error!("Failed to flush disk images: {e:#}");
                            last_error = Some(format!("{e:#}"));
                        } else {
                            dirty_since = None;
                            clear_error = true;
                        }
                        status_changed = true;
                    }
                    EmuCommand::Reset { kind, held_keys } => {
                        local_events.clear();
                        pending_diag_reply = None;
                        lock_unpoisoned(&input_events).clear();
                        if let Err(e) = session.reset(kind) {
                            log::error!("System reset ({kind:?}) failed: {e:#}");
                            last_error = Some(format!("{e:#}"));
                        } else {
                            log::info!("System reset executed ({kind:?})");
                            dirty_since = None;
                            clear_error = true;
                            last_stop = (0, 0);
                            fdd_hold = [(DiskActivityKind::Idle, 0); 2];
                            hdd_hold = [(DiskActivityKind::Idle, 0); 2];
                            for scan_code in held_keys {
                                local_events.push_back(EmuInputEvent {
                                    kind: EmuInputKind::Key,
                                    timestamp_ms: 0,
                                    fire_cycle: 0,
                                    scan_code: scan_code & 0x7F,
                                    pressed: true,
                                    x_rel: 0,
                                    y_rel: 0,
                                });
                            }
                        }
                        status_changed = true;
                    }
                    EmuCommand::ApplySettings(upd) => {
                        let core = session.core_mut();
                        core.set_clock_mhz(upd.clock_mhz);
                        core.set_dipsw(upd.dipsw);
                        core.set_memsw(upd.memsw);
                        core.set_audio_volumes(upd.volume);
                        core.set_io_wait_enabled(upd.io_wait_enabled);
                        clear_error = true;
                        status_changed = true;
                    }
                    EmuCommand::SetSoundFont { loaded } => {
                        match session.core_mut().set_midi_soundfont(loaded) {
                            Ok(()) => {
                                clear_error = true;
                            }
                            Err(e) => {
                                log::error!("Failed to apply SoundFont: {e}");
                                last_error = Some(format!("MIDI SoundFont error: {e}"));
                            }
                        }
                        status_changed = true;
                    }
                    EmuCommand::CaptureDiagnostic { frames, reply_tx } => {
                        if frames == 0 {
                            let _ = reply_tx.send(session.core().capture_instant_diagnostic());
                            egui_ctx.request_repaint();
                        } else {
                            session.core_mut().start_debug_probe(frames, false);
                            pending_diag_reply = Some(reply_tx);
                        }
                    }
                    EmuCommand::Pause => {
                        control_mode = RunnerControlMode::Paused;
                        Self::publish_control_state(
                            &session,
                            control_mode,
                            last_stop,
                            &status,
                            &pause_sync,
                            &egui_ctx,
                        );
                    }
                    EmuCommand::Resume => {
                        control_mode = RunnerControlMode::FreeRun;
                        last_stop = (0, 0);
                        next_frame_time = Instant::now();
                        Self::publish_control_state(
                            &session,
                            control_mode,
                            last_stop,
                            &status,
                            &pause_sync,
                            &egui_ctx,
                        );
                    }
                    EmuCommand::StepFrameOnce => {
                        control_mode = RunnerControlMode::Paused;
                        let out = session.step_frame(FrameCaptureOptions::default());
                        last_stop = stop_reason_to_wire(out.run_result.stop_reason);
                        if !out.framebuffer.pixels.is_empty() {
                            *lock_unpoisoned(&latest_frame) = Some(out.framebuffer.clone());
                            emulated_frames.fetch_add(1, Ordering::Release);
                        }
                        Self::publish_control_state(
                            &session,
                            control_mode,
                            last_stop,
                            &status,
                            &pause_sync,
                            &egui_ctx,
                        );
                        status_changed = true;
                    }
                    EmuCommand::StepInstructionOnce => {
                        control_mode = RunnerControlMode::Paused;
                        let res = session.step_instruction();
                        last_stop = stop_reason_to_wire(res.stop_reason);
                        Self::publish_control_state(
                            &session,
                            control_mode,
                            last_stop,
                            &status,
                            &pause_sync,
                            &egui_ctx,
                        );
                        status_changed = true;
                    }
                    EmuCommand::IpcRequest { frame, reply_tx } => {
                        let resp = match frame.opcode {
                            OP_PAUSE => {
                                control_mode = RunnerControlMode::Paused;
                                let ctrl = Self::publish_control_state(
                                    &session,
                                    control_mode,
                                    last_stop,
                                    &status,
                                    &pause_sync,
                                    &egui_ctx,
                                );
                                IpcFrame::ok(OP_PAUSE, ctrl.encode())
                            }
                            OP_RESUME => {
                                control_mode = RunnerControlMode::FreeRun;
                                last_stop = (0, 0);
                                next_frame_time = Instant::now();
                                let ctrl = Self::publish_control_state(
                                    &session,
                                    control_mode,
                                    last_stop,
                                    &status,
                                    &pause_sync,
                                    &egui_ctx,
                                );
                                IpcFrame::ok(OP_RESUME, ctrl.encode())
                            }
                            OP_SET_PREVIEW_THROTTLE => {
                                if frame.payload.len() < 4 {
                                    IpcFrame::err(
                                        OP_SET_PREVIEW_THROTTLE,
                                        IPC_ERR_INVALID_ARG,
                                        "Missing every_n_frames u32",
                                    )
                                } else {
                                    preview_every_n = u32::from_le_bytes([
                                        frame.payload[0],
                                        frame.payload[1],
                                        frame.payload[2],
                                        frame.payload[3],
                                    ]);
                                    IpcFrame::ok(OP_SET_PREVIEW_THROTTLE, Vec::new())
                                }
                            }
                            OP_SHUTDOWN => {
                                remote_shutdown.store(true, Ordering::Release);
                                running.store(false, Ordering::Release);
                                let _ = reply_tx.send(IpcFrame::ok(OP_SHUTDOWN, Vec::new()));
                                egui_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                egui_ctx.request_repaint();
                                break;
                            }
                            _ => {
                                let is_step = Self::is_stepping_opcode(frame.opcode);
                                if is_step {
                                    control_mode = RunnerControlMode::ExternalStepping;
                                    Self::publish_control_state(
                                        &session,
                                        control_mode,
                                        last_stop,
                                        &status,
                                        &pause_sync,
                                        &egui_ctx,
                                    );
                                }
                                let mut on_preview = |out: &qutebee_core::emu_api::FrameOutput| {
                                    if !out.framebuffer.pixels.is_empty() {
                                        *lock_unpoisoned(&latest_frame) =
                                            Some(out.framebuffer.clone());
                                        emulated_frames.fetch_add(1, Ordering::Release);
                                        egui_ctx.request_repaint();
                                    }
                                };
                                let resp = dispatch_session_command(
                                    &mut session,
                                    &frame,
                                    preview_every_n,
                                    &mut on_preview,
                                );
                                if is_step {
                                    if resp.status == 0 {
                                        if frame.opcode == OP_STEP_FRAME
                                            || frame.opcode == OP_STEP_FRAMES
                                        {
                                            if resp.payload.len() >= 48 {
                                                let sr = u32::from_le_bytes(
                                                    resp.payload[40..44].try_into().unwrap(),
                                                );
                                                let bid = u32::from_le_bytes(
                                                    resp.payload[44..48].try_into().unwrap(),
                                                );
                                                last_stop = (sr, bid);
                                            }
                                        } else if resp.payload.len() >= 32 {
                                            let sr = u32::from_le_bytes(
                                                resp.payload[24..28].try_into().unwrap(),
                                            );
                                            let bid = u32::from_le_bytes(
                                                resp.payload[28..32].try_into().unwrap(),
                                            );
                                            last_stop = (sr, bid);
                                        }
                                    }
                                    control_mode = RunnerControlMode::Paused;
                                }
                                Self::publish_control_state(
                                    &session,
                                    control_mode,
                                    last_stop,
                                    &status,
                                    &pause_sync,
                                    &egui_ctx,
                                );
                                status_changed = true;
                                resp
                            }
                        };
                        let _ = reply_tx.send(resp);
                    }
                    EmuCommand::Shutdown => {
                        running.store(false, Ordering::Relaxed);
                        pending_diag_reply = None;
                        break;
                    }
                }
            }

            if !running.load(Ordering::Relaxed) {
                break;
            }

            // When paused, only sync metadata if a command modified state and loop back.
            if control_mode != RunnerControlMode::FreeRun {
                if status_changed || last_error.is_some() || clear_error {
                    let core = session.core();
                    let cur_statuses = core.fdd_statuses();
                    let cur_hdd_statuses = core.hdd_statuses();
                    let mut snap = lock_unpoisoned(&status);
                    snap.fdd = cur_statuses;
                    snap.hdd = cur_hdd_statuses;
                    snap.dipsw = core.dipsw();
                    snap.memsw = core.memsw();
                    snap.clock_mhz = core.clock_mhz();
                    if let Some(err) = last_error {
                        snap.last_error = Some(err);
                    } else if clear_error {
                        snap.last_error = None;
                    }
                    egui_ctx.request_repaint();
                }
                continue;
            }

            // FreeRun: execute one video frame using DebugSession (4-tier static-dispatch observer).
            {
                let mut shared = lock_unpoisoned(&input_events);
                local_events.extend(shared.drain(..));
            }
            let frame_out = session
                .run_frame_with_events(&mut local_events, FrameCaptureOptions::default())
                .clone();

            if pending_diag_reply.is_some() {
                if let Some(capture) = session.core_mut().take_diagnostic_capture() {
                    if let Some(tx) = pending_diag_reply.take() {
                        let _ = tx.send(capture);
                        egui_ctx.request_repaint();
                    }
                }
            }

            // Auto-pause on breakpoint / watchpoint hit during FreeRun.
            if frame_out.run_result.stop_reason != StopReason::FrameComplete {
                last_stop = stop_reason_to_wire(frame_out.run_result.stop_reason);
                control_mode = RunnerControlMode::Paused;
                Self::publish_control_state(
                    &session,
                    control_mode,
                    last_stop,
                    &status,
                    &pause_sync,
                    &egui_ctx,
                );
            }

            // Debounced auto-flush (skipped in disk_readonly mode).
            if !session.is_disk_readonly() && session.core().has_dirty_disk() {
                let started = *dirty_since.get_or_insert_with(Instant::now);
                if started.elapsed() >= AUTO_FLUSH_DELAY {
                    if let Err(e) = session.flush_to_disk() {
                        log::error!("Auto-flush failed: {e:#}");
                        last_error = Some(format!("{e:#}"));
                    }
                    dirty_since = None;
                    status_changed = true;
                }
            } else {
                dirty_since = None;
            }

            let update_hold = |hold: &mut [(DiskActivityKind, u8); 2],
                               raw: [DiskActivityKind; 2]|
             -> [DiskActivityKind; 2] {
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
            };
            let cur_fdd_act = update_hold(&mut fdd_hold, frame_out.fdd_activity);
            let cur_hdd_act = update_hold(&mut hdd_hold, frame_out.hdd_activity);

            let core = session.core();
            let cur_statuses = core.fdd_statuses();
            let cur_hdd_statuses = core.hdd_statuses();
            let cur_dirty = [cur_statuses[0].dirty, cur_statuses[1].dirty];
            let cur_hdd_dirty = [cur_hdd_statuses[0].dirty, cur_hdd_statuses[1].dirty];
            let cur_dipsw = core.dipsw();
            let cur_memsw = core.memsw();
            if status_changed
                || cur_dirty != last_dirty_flags
                || cur_hdd_dirty != last_hdd_dirty_flags
                || cur_fdd_act != last_fdd_act
                || cur_hdd_act != last_hdd_act
                || cur_dipsw != last_dipsw
                || cur_memsw != last_memsw
                || last_error.is_some()
                || clear_error
            {
                last_dirty_flags = cur_dirty;
                last_hdd_dirty_flags = cur_hdd_dirty;
                last_fdd_act = cur_fdd_act;
                last_hdd_act = cur_hdd_act;
                last_dipsw = cur_dipsw;
                last_memsw = cur_memsw;
                let mut snap = lock_unpoisoned(&status);
                snap.fdd = cur_statuses;
                snap.hdd = cur_hdd_statuses;
                snap.fdd_activity = cur_fdd_act;
                snap.hdd_activity = cur_hdd_act;
                snap.dipsw = cur_dipsw;
                snap.memsw = cur_memsw;
                snap.clock_mhz = core.clock_mhz();
                snap.frame_number = core.frame_number();
                if let Some(err) = last_error {
                    snap.last_error = Some(err);
                } else if clear_error {
                    snap.last_error = None;
                }
            }

            // Keep live frame/cycle counter fresh for OP_PING / OP_GET_CONTROL_STATE during FreeRun.
            {
                let (lock, _) = &*pause_sync;
                let mut ctrl = lock_unpoisoned(lock);
                ctrl.mode = control_mode.to_wire();
                ctrl.frame_number = frame_out.frame_number;
                ctrl.total_cycles = frame_out.total_cycles;
            }

            *lock_unpoisoned(&latest_frame) = Some(frame_out.framebuffer);
            emulated_frames.fetch_add(1, Ordering::Release);
            egui_ctx.request_repaint();

            let frame_hz = frame_out.target_frame_rate_hz.clamp(20.0, 120.0);
            let min_audio_samples =
                ((SAMPLE_RATE / frame_hz).ceil() as usize * 2).min(silence.len());

            audio_ring.write(&frame_out.audio_samples);
            let current_len = audio_ring.len();
            if current_len < min_audio_samples {
                let padding = min_audio_samples - current_len;
                audio_ring.write(&silence[..padding]);
            }

            if !running.load(Ordering::Relaxed) || control_mode != RunnerControlMode::FreeRun {
                continue;
            }

            let target_frame_duration = Duration::from_secs_f64(1.0 / frame_hz);
            next_frame_time += target_frame_duration;
            let now = Instant::now();
            if let Some(remaining) = next_frame_time.checked_duration_since(now) {
                thread::sleep(remaining);
            } else {
                next_frame_time = now;
            }
        }

        let (_, cv) = &*pause_sync;
        cv.notify_all();

        if !session.is_disk_readonly() {
            if let Err(e) = session.flush_to_disk() {
                log::error!("Failed to flush disk images on shutdown: {e:#}");
            }
        }
    }
}

impl Drop for EmulatorRunner {
    fn drop(&mut self) {
        self.shutdown();
    }
}
