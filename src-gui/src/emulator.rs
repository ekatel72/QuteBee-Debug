// SPDX-License-Identifier: GPL-2.0-or-later

use crate::cpal_audio::{AudioRingBuffer, CpalAudio};
use anyhow::{anyhow, Result};
use eframe::egui;
use qutebee_core::emu_api::{
    AudioVolumeConfig, CpuModel, DiagnosticCapture, DiskActivityKind, EmuCore, FddDriveStatus,
    LoadedSoundFont, ResetKind, SasiDriveStatus, PC98_DEFAULT_DIPSW, PC98_DEFAULT_MEMSW,
};
use qutebee_core::input_adapter::InputProcessor;
use qutebee_core::machine::MachineConfig;
use qutebee_core::speed_control::clamp_clock_mhz;
use qutebee_core::sync_state::{EmuInputEvent, EmuInputKind, FrameBuffer, FrameCaptureOptions};
use qutebee_core::types::{MAX_AUDIO_FRAMES_PER_VIDEO_FRAME, PC98_DEFAULT_SPEED, SAMPLE_RATE};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc, Mutex, MutexGuard,
};
use std::thread;
use std::time::{Duration, Instant};

const EMU_THREAD_NAME: &str = "qutebee-emu";
const AUTO_FLUSH_DELAY: Duration = Duration::from_secs(1);
const ACTIVITY_HOLD_FRAMES: u8 = 6; // ~100ms LED hold at 60 FPS

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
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
        }
    }
}

pub struct EmulatorRunner {
    emu_thread: Option<thread::JoinHandle<()>>,
    running: Arc<AtomicBool>,
    cmd_tx: Sender<EmuCommand>,
    input_events: Arc<Mutex<VecDeque<EmuInputEvent>>>,
    latest_frame: Arc<Mutex<Option<FrameBuffer>>>,
    status: Arc<Mutex<EmuStatusSnapshot>>,
    emulated_frames: Arc<AtomicU64>,
    last_input_frame: u64,
    pending_raw_events: Vec<EmuInputEvent>,
    audio: Option<CpalAudio>,
    input_processor: InputProcessor,
}

impl EmulatorRunner {
    pub fn start_with_config(
        machine_config: MachineConfig,
        egui_ctx: egui::Context,
    ) -> Result<EmulatorRunner> {
        let mut machine = EmuCore::new();
        machine
            .init_machine(machine_config)
            .map_err(|e| anyhow!("machine init failed: {e}"))?;

        let initial_sf2_err = machine
            .midi_sf2_error()
            .map(|e| format!("MIDI SoundFont error: {e}"));
        let initial_status = EmuStatusSnapshot {
            fdd: machine.fdd_statuses(),
            hdd: machine.hdd_statuses(),
            fdd_activity: [DiskActivityKind::Idle; 2],
            hdd_activity: [DiskActivityKind::Idle; 2],
            dipsw: machine.dipsw(),
            memsw: machine.memsw(),
            clock_mhz: machine.clock_mhz(),
            cpu: machine.cpu_model(),
            ext_mem_kb: machine.ext_mem_kb(),
            last_error: initial_sf2_err,
        };

        let mut input_processor = InputProcessor::new();
        input_processor.set_frame_rate_hz(machine.target_frame_rate_hz());
        input_processor.set_max_cycles_per_sec(machine.max_cycles_per_sec());

        let mut audio = CpalAudio::new();
        if let Err(e) = audio.init() {
            log::warn!("Audio unavailable, continuing without sound: {e:#}");
        }
        let audio_ring = audio.ring.clone();

        let running = Arc::new(AtomicBool::new(true));
        let (cmd_tx, cmd_rx) = mpsc::channel::<EmuCommand>();
        let input_events = Arc::new(Mutex::new(VecDeque::<EmuInputEvent>::new()));
        let latest_frame = Arc::new(Mutex::new(None::<FrameBuffer>));
        let status = Arc::new(Mutex::new(initial_status));
        let emulated_frames = Arc::new(AtomicU64::new(0));

        let emu_thread = {
            let running = running.clone();
            let input_events = input_events.clone();
            let latest_frame = latest_frame.clone();
            let status = status.clone();
            let emulated_frames = emulated_frames.clone();
            let egui_ctx = egui_ctx.clone();
            thread::Builder::new()
                .name(EMU_THREAD_NAME.to_string())
                .spawn(move || {
                    Self::emulator_thread(
                        machine,
                        running,
                        cmd_rx,
                        input_events,
                        latest_frame,
                        status,
                        emulated_frames,
                        audio_ring,
                        egui_ctx,
                    );
                })?
        };

        Ok(EmulatorRunner {
            emu_thread: Some(emu_thread),
            running,
            cmd_tx,
            input_events,
            latest_frame,
            status,
            emulated_frames,
            last_input_frame: 0,
            pending_raw_events: Vec::new(),
            audio: Some(audio),
            input_processor,
        })
    }

    pub fn send_command(&self, cmd: EmuCommand) {
        if let Err(err) = self.cmd_tx.send(cmd) {
            log::warn!("Failed to deliver command to emulator thread: {err}");
        }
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
    fn emulator_thread(
        mut machine: EmuCore,
        running: Arc<AtomicBool>,
        cmd_rx: Receiver<EmuCommand>,
        input_events: Arc<Mutex<VecDeque<EmuInputEvent>>>,
        latest_frame: Arc<Mutex<Option<FrameBuffer>>>,
        status: Arc<Mutex<EmuStatusSnapshot>>,
        emulated_frames: Arc<AtomicU64>,
        audio_ring: Arc<AudioRingBuffer>,
        egui_ctx: egui::Context,
    ) {
        let silence = vec![0.0f32; MAX_AUDIO_FRAMES_PER_VIDEO_FRAME * 2];
        let initial_pad_samples =
            ((SAMPLE_RATE / machine.target_frame_rate_hz()).ceil() as usize * 2).min(silence.len());
        audio_ring.write(&silence[..initial_pad_samples]);

        let mut next_frame_time = Instant::now();
        let mut local_events: VecDeque<EmuInputEvent> = VecDeque::new();
        let mut dirty_since: Option<Instant> = None;
        let mut last_dirty_flags = [false, false];
        let mut last_hdd_dirty_flags = [false, false];
        let mut last_dipsw = machine.dipsw();
        let mut last_memsw = machine.memsw();
        let mut fdd_hold: [(DiskActivityKind, u8); 2] = [(DiskActivityKind::Idle, 0); 2];
        let mut hdd_hold: [(DiskActivityKind, u8); 2] = [(DiskActivityKind::Idle, 0); 2];
        let mut last_fdd_act = [DiskActivityKind::Idle; 2];
        let mut last_hdd_act = [DiskActivityKind::Idle; 2];
        let mut pending_diag_reply: Option<Sender<DiagnosticCapture>> = None;

        while running.load(Ordering::Relaxed) {
            // 1. Drain control commands from GUI.
            let mut status_changed = false;
            let mut last_error: Option<String> = None;
            let mut clear_error = false;
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    EmuCommand::InsertFloppy {
                        drive,
                        path,
                        data,
                        write_protected,
                    } => {
                        match machine.insert_disk_with_protect(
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
                                log::error!("Failed to insert FDD{}: {e}", drive + 1);
                                last_error = Some(format!("FDD{} open failed: {e}", drive + 1));
                            }
                        }
                        status_changed = true;
                    }
                    EmuCommand::EjectFloppy { drive } => {
                        if let Err(e) = machine.eject_disk(drive) {
                            log::error!("Failed to eject FDD{}: {e}", drive + 1);
                            last_error = Some(format!("FDD{} eject failed: {e}", drive + 1));
                        } else {
                            log::info!("Ejected FDD{}", drive + 1);
                            clear_error = true;
                        }
                        status_changed = true;
                    }
                    EmuCommand::SetFloppyWriteProtect { drive, protected } => {
                        if let Err(e) = machine.set_disk_write_protected(drive, protected) {
                            log::error!("Failed to update FDD{} write protect: {e}", drive + 1);
                            last_error = Some(e);
                        } else {
                            clear_error = true;
                        }
                        status_changed = true;
                    }
                    EmuCommand::FlushFloppies => {
                        if let Err(e) = machine.flush_to_disk() {
                            log::error!("Failed to flush disk images: {e}");
                            last_error = Some(e);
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
                        if let Err(e) = machine.reset(kind) {
                            log::error!("System reset ({kind:?}) failed: {e}");
                            last_error = Some(e);
                        } else {
                            log::info!("System reset executed ({kind:?})");
                            dirty_since = None;
                            clear_error = true;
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
                        machine.set_clock_mhz(upd.clock_mhz);
                        machine.set_dipsw(upd.dipsw);
                        machine.set_memsw(upd.memsw);
                        machine.set_audio_volumes(upd.volume);
                        machine.set_io_wait_enabled(upd.io_wait_enabled);
                        clear_error = true;
                        status_changed = true;
                    }
                    EmuCommand::SetSoundFont { loaded } => {
                        match machine.set_midi_soundfont(loaded) {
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
                            let _ = reply_tx.send(machine.capture_instant_diagnostic());
                            egui_ctx.request_repaint();
                        } else {
                            machine.start_debug_probe(frames, false);
                            pending_diag_reply = Some(reply_tx);
                        }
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

            // 2. Execute one video frame and collect the unified `FrameOutput` package.
            {
                let mut shared = lock_unpoisoned(&input_events);
                local_events.extend(shared.drain(..));
            }
            let frame_out =
                machine.run_frame_output(&mut local_events, FrameCaptureOptions::default());
            if pending_diag_reply.is_some() {
                if let Some(capture) = machine.take_diagnostic_capture() {
                    if let Some(tx) = pending_diag_reply.take() {
                        let _ = tx.send(capture);
                        egui_ctx.request_repaint();
                    }
                }
            }

            // 3. Debounced auto-flush when guest writes to a floppy/HDD image.
            if machine.has_dirty_disk() {
                let started = *dirty_since.get_or_insert_with(Instant::now);
                if started.elapsed() >= AUTO_FLUSH_DELAY {
                    if let Err(e) = machine.flush_to_disk() {
                        log::error!("Auto-flush failed: {e}");
                        last_error = Some(e);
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

            // 4. Publish status snapshot when state, activity, or error changes.
            let cur_statuses = machine.fdd_statuses();
            let cur_hdd_statuses = machine.hdd_statuses();
            let cur_dirty = [cur_statuses[0].dirty, cur_statuses[1].dirty];
            let cur_hdd_dirty = [cur_hdd_statuses[0].dirty, cur_hdd_statuses[1].dirty];
            let cur_dipsw = machine.dipsw();
            let cur_memsw = machine.memsw();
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
                snap.clock_mhz = machine.clock_mhz();
                if let Some(err) = last_error {
                    snap.last_error = Some(err);
                } else if clear_error {
                    snap.last_error = None;
                }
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

            if !running.load(Ordering::Relaxed) {
                break;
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

        if let Err(e) = machine.flush_to_disk() {
            log::error!("Failed to flush disk images on shutdown: {e}");
        }
    }
}

impl Drop for EmulatorRunner {
    fn drop(&mut self) {
        self.shutdown();
    }
}
