// SPDX-License-Identifier: GPL-2.0-or-later

use crate::async_dialog::{
    apply_open_dialog_filters, apply_save_dialog_filters, existing_parent_dialog_dir,
    normalize_dialog_dir, PendingFileDialog,
};
use crate::cli::CliOptions;
use crate::color_map::{RESTART_REQUIRED_WARNING, STATUS_ERROR};
use crate::config::{
    ConfigStore, EditableConfig, WindowGeometry, MAX_WINDOW_COORD, MIN_WINDOW_COORD,
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
};
use crate::diagnostic::{DiagnosticFormat, DiagnosticReport, DIAGNOSTIC_PROFILE_FRAMES};
use crate::disk_creator::{CreatedDiskOutcome, DiskCreatorDialog, PostCreateMount};
use crate::egui_console::{EguiConsole, MenuAction};
use crate::emulator::{
    EmuStatusSnapshot, EmulatorRunner, LiveSettingsUpdate, RunnerControlMode, RunnerStartOptions,
};
use crate::i18n::{
    apply_ui_fonts, fmt_about_version, fmt_autostart_failed, fmt_diag_cancelled,
    fmt_diag_export_failed, fmt_diag_exported, fmt_exit_target_file, fmt_failed_read_path,
    fmt_failed_save_config, fmt_fdd_open_title, fmt_launcher_config_path, fmt_midi_sf2_error,
    fmt_missing_config_hint, fmt_save_failed, fmt_sf2_thread_error, texts, UiLanguage,
};
use crate::ipc_server::IpcServerHandle;
use crate::settings_ui::{SettingsUiState, FDD_DIALOG_EXTENSIONS};
use crate::soft_keyboard::SoftKeyboardState;
use eframe::egui;
use qutebee_core::emu_api::{
    load_sf2_file, DiagnosticCapture, FddDriveStatus, LoadedSoundFont, ResetKind,
};
use qutebee_core::speed_control::clamp_clock_mhz;
use qutebee_core::sync_state::EmuInputEvent;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

type PendingFddSwap = (usize, Option<PathBuf>, Option<Vec<u8>>, bool);
type Sf2LoadResult = Result<(PathBuf, LoadedSoundFont), String>;
type PendingDiagCapture = (PathBuf, DiagnosticFormat, mpsc::Receiver<DiagnosticCapture>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppMode {
    Launcher,
    Running,
}

pub(crate) struct QuteBeeApp {
    mode: AppMode,
    console: EguiConsole,
    runner: Option<EmulatorRunner>,
    config_path: PathBuf,
    config_existed: bool,
    show_missing_config_hint: bool,
    initial_config: EditableConfig,
    current_config: EditableConfig,
    running_config: EditableConfig,
    settings_ui: SettingsUiState,
    settings_open: bool,
    settings_draft: EditableConfig,
    settings_error: Option<String>,
    launcher_error: Option<String>,
    show_exit_confirm: bool,
    exit_save_error: Option<String>,
    allow_close: bool,
    pending_autostart: bool,
    cli: CliOptions,
    ipc_server: Option<IpcServerHandle>,
    was_modal_active: bool,
    applied_font_lang: Option<UiLanguage>,
    last_synced_fdd_paths: [Option<PathBuf>; 2],
    last_synced_fdd_wp: [bool; 2],
    last_synced_dipsw: [u8; 3],
    last_synced_memsw: [u8; 8],
    soft_keyboard: SoftKeyboardState,
    pending_soft_events: Vec<EmuInputEvent>,
    pending_fdd_dialog: PendingFileDialog<usize>,
    pending_sf2_load: Option<mpsc::Receiver<Sf2LoadResult>>,
    disk_creator: DiskCreatorDialog,
    pending_diag_dialog: PendingFileDialog<DiagnosticFormat>,
    pending_diag_capture: Option<PendingDiagCapture>,
    status_notice: Option<String>,
    about_open: bool,
    last_window_geometry: WindowGeometry,
    saved_window_geometry: WindowGeometry,
}

impl QuteBeeApp {
    pub(crate) fn new(store: ConfigStore, cli: CliOptions) -> Self {
        let normalized = store.config.normalized();
        let saved_window_geometry = normalized.ui.window_geometry();
        let mut console = EguiConsole::new();
        console.set_mouse_sensitivity(normalized.ui.mouse_sensitivity);
        console.set_mouse_input_mode(None, normalized.ui.mouse_input_mode);
        console.set_keymap(normalized.effective_keymap(&store.config_path));

        let mut soft_keyboard = SoftKeyboardState::new();
        let _ =
            soft_keyboard.set_physical_input_mode(normalized.ui.soft_keyboard_physical_input, 0);

        Self {
            mode: AppMode::Launcher,
            console,
            runner: None,
            config_path: store.config_path,
            config_existed: store.config_existed,
            show_missing_config_hint: !store.config_existed,
            initial_config: normalized.clone(),
            current_config: normalized.clone(),
            running_config: normalized.clone(),
            settings_ui: SettingsUiState::default(),
            settings_open: false,
            settings_draft: normalized.clone(),
            settings_error: None,
            launcher_error: None,
            show_exit_confirm: false,
            exit_save_error: None,
            allow_close: false,
            pending_autostart: cli.autostart,
            cli,
            ipc_server: None,
            was_modal_active: false,
            applied_font_lang: Some(normalized.ui.language),
            last_synced_fdd_paths: [None, None],
            last_synced_fdd_wp: [
                normalized.machine.pc98.fd0_write_protect,
                normalized.machine.pc98.fd1_write_protect,
            ],
            last_synced_dipsw: normalized.machine.pc98.dipsw,
            last_synced_memsw: normalized.machine.pc98.memsw,
            soft_keyboard,
            pending_soft_events: Vec::new(),
            pending_fdd_dialog: PendingFileDialog::new(),
            pending_sf2_load: None,
            disk_creator: DiskCreatorDialog::new(),
            pending_diag_dialog: PendingFileDialog::new(),
            pending_diag_capture: None,
            status_notice: None,
            about_open: false,
            last_window_geometry: saved_window_geometry,
            saved_window_geometry,
        }
    }

    fn lang(&self) -> UiLanguage {
        self.current_config.ui.language
    }

    fn effective_font_lang(&self) -> UiLanguage {
        if self.settings_open && self.settings_draft.ui.language == UiLanguage::Jpn {
            UiLanguage::Jpn
        } else {
            self.lang()
        }
    }

    fn sync_ui_fonts(&mut self, ctx: &egui::Context) {
        let desired = self.effective_font_lang();
        if self.applied_font_lang != Some(desired) {
            apply_ui_fonts(ctx, desired);
            self.applied_font_lang = Some(desired);
        }
    }

    fn is_config_dirty(&self) -> bool {
        self.current_config.differs_from(&self.initial_config)
    }

    fn save_config_now(&mut self) -> Result<(), String> {
        self.current_config
            .ui
            .set_window_geometry(self.last_window_geometry);
        let normalized = self.current_config.normalized();
        ConfigStore::save_atomic(&self.config_path, &normalized).map_err(|e| format!("{e:#}"))?;
        self.saved_window_geometry = normalized.ui.window_geometry();
        self.current_config = normalized.clone();
        self.initial_config = normalized;
        self.config_existed = true;
        self.show_missing_config_hint = false;
        Ok(())
    }

    fn track_window_geometry(&mut self, ctx: &egui::Context) {
        let vp = ctx.input(|i| i.viewport().clone());
        if vp.minimized == Some(true) || vp.maximized == Some(true) || vp.fullscreen == Some(true) {
            return;
        }

        let inner_size = vp
            .inner_rect
            .map(|r| r.size())
            .unwrap_or_else(|| ctx.content_rect().size());
        if inner_size.x.is_finite()
            && inner_size.y.is_finite()
            && inner_size.x >= MIN_WINDOW_WIDTH as f32
            && inner_size.y >= MIN_WINDOW_HEIGHT as f32
        {
            self.last_window_geometry.width = Some(inner_size.x.round() as u32);
            self.last_window_geometry.height = Some(inner_size.y.round() as u32);
        }

        if let Some(outer) = vp.outer_rect {
            if outer.min.x.is_finite() && outer.min.y.is_finite() {
                let x = outer.min.x.round() as i32;
                let y = outer.min.y.round() as i32;
                if (MIN_WINDOW_COORD..=MAX_WINDOW_COORD).contains(&x)
                    && (MIN_WINDOW_COORD..=MAX_WINDOW_COORD).contains(&y)
                {
                    self.last_window_geometry.x = Some(x);
                    self.last_window_geometry.y = Some(y);
                }
            }
        }
    }

    fn persist_window_geometry_on_exit(&mut self) {
        if !self.config_existed {
            return;
        }
        let geom = self.last_window_geometry.normalized();
        if geom.is_empty() || geom == self.saved_window_geometry {
            return;
        }
        if let Err(err) = ConfigStore::save_window_geometry_atomic(&self.config_path, geom) {
            log::warn!(
                "Failed to save window geometry to {}: {err:#}",
                self.config_path.display()
            );
        } else {
            self.saved_window_geometry = geom;
        }
    }

    fn start_emulator(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let next = self.current_config.clone();
        self.start_emulator_with_config(ctx, next, false)
    }

    fn restart_emulator_with_config(
        &mut self,
        ctx: &egui::Context,
        next_config: EditableConfig,
    ) -> Result<(), String> {
        self.start_emulator_with_config(ctx, next_config, true)
    }

    fn start_emulator_with_config(
        &mut self,
        ctx: &egui::Context,
        next_config: EditableConfig,
        stop_existing: bool,
    ) -> Result<(), String> {
        // 1. Validate and materialize config BEFORE touching the running emulator, IPC server, or current_config.
        let normalized = next_config.normalized();
        let load_opts = self.cli.to_load_options();
        let machine_config =
            ConfigStore::materialize_machine_config(&self.config_path, &normalized, &load_opts)
                .map_err(|e| format!("{e:#}"))?;

        // 2. Shut down the existing runner & IPC server only after the new config is verified.
        if stop_existing {
            self.console.release_grab(ctx);
            self.pending_fdd_dialog.clear();
            self.pending_sf2_load = None;
            self.pending_diag_dialog.clear();
            self.pending_diag_capture = None;
            self.status_notice = None;
            let ticks = self.console.ticks_ms();
            let _ = self.soft_keyboard.release_all(ticks, false);
            self.stop_emulator_and_ipc();
        }

        // 3. Start the new runner. If startup still fails after shutdown, fall back to Launcher
        //    instead of leaving a frozen AppMode::Running with runner == None.
        let start_opts = RunnerStartOptions {
            config_path: Some(self.config_path.clone()),
            disk_readonly: self.cli.disk_readonly,
            archive_capacity: self.cli.archive_capacity,
            initial_paused: self.cli.paused,
        };
        let mut runner =
            match EmulatorRunner::start_with_options(machine_config, start_opts, ctx.clone()) {
                Ok(r) => r,
                Err(e) => {
                    let msg = format!("{e:#}");
                    if stop_existing {
                        self.mode = AppMode::Launcher;
                        self.settings_open = false;
                        self.launcher_error = Some(msg.clone());
                    }
                    return Err(msg);
                }
            };

        if let Some(mut old_ipc) = self.ipc_server.take() {
            old_ipc.shutdown();
        }
        if let Some(ref endpoint) = self.cli.control {
            match IpcServerHandle::start(
                endpoint.clone(),
                self.cli.control_token.clone(),
                runner.remote_bridge(),
            ) {
                Ok(server) => {
                    log::info!("Started IPC control server at {}", server.endpoint_url);
                    self.ipc_server = Some(server);
                }
                Err(e) => {
                    runner.shutdown();
                    let msg = format!("Failed to start IPC server: {e:#}");
                    if stop_existing {
                        self.mode = AppMode::Launcher;
                        self.settings_open = false;
                        self.launcher_error = Some(msg.clone());
                    }
                    return Err(msg);
                }
            }
        }

        let status = runner.status_snapshot();
        self.last_synced_fdd_paths = [status.fdd[0].path.clone(), status.fdd[1].path.clone()];
        self.last_synced_fdd_wp = [status.fdd[0].write_protected, status.fdd[1].write_protected];
        self.last_synced_dipsw = status.dipsw;
        self.last_synced_memsw = status.memsw;

        self.current_config = normalized.clone();
        self.running_config = normalized;
        self.console
            .set_mouse_sensitivity(self.current_config.ui.mouse_sensitivity);
        self.console
            .set_mouse_input_mode(Some(ctx), self.current_config.ui.mouse_input_mode);
        self.console
            .set_keymap(self.current_config.effective_keymap(&self.config_path));
        let ticks = self.console.ticks_ms();
        let _ = self
            .soft_keyboard
            .set_physical_input_mode(self.current_config.ui.soft_keyboard_physical_input, ticks);
        self.pending_soft_events.clear();
        self.was_modal_active = false;
        self.runner = Some(runner);
        self.mode = AppMode::Running;
        self.settings_open = false;
        self.launcher_error = None;
        self.show_missing_config_hint = false;
        self.settings_error = None;
        Ok(())
    }

    fn sync_runtime_status(&mut self, status: &EmuStatusSnapshot) {
        for drive in 0..2 {
            let preserve_readonly_path = self.cli.disk_readonly
                && status.fdd[drive].inserted
                && status.fdd[drive].path.is_none();
            if !preserve_readonly_path
                && status.fdd[drive].path != self.last_synced_fdd_paths[drive]
            {
                self.last_synced_fdd_paths[drive] = status.fdd[drive].path.clone();
                let entry = status.fdd[drive]
                    .path
                    .as_deref()
                    .map(|p| ConfigStore::path_to_config_string(&self.config_path, p));
                if drive == 0 {
                    self.current_config.machine.pc98.fd0 = entry;
                } else {
                    self.current_config.machine.pc98.fd1 = entry;
                }
            }
            if status.fdd[drive].write_protected != self.last_synced_fdd_wp[drive] {
                self.last_synced_fdd_wp[drive] = status.fdd[drive].write_protected;
                if drive == 0 {
                    self.current_config.machine.pc98.fd0_write_protect =
                        status.fdd[drive].write_protected;
                } else {
                    self.current_config.machine.pc98.fd1_write_protect =
                        status.fdd[drive].write_protected;
                }
            }
        }

        // Sync guest-side software DIPSW / Memory Switch modifications (e.g. End/HELP BIOS menu).
        if status.dipsw != self.last_synced_dipsw {
            self.last_synced_dipsw = status.dipsw;
            self.current_config.machine.pc98.dipsw = status.dipsw;
        }
        if status.memsw != self.last_synced_memsw {
            self.last_synced_memsw = status.memsw;
            self.current_config.machine.pc98.memsw = status.memsw;
        }
    }

    fn apply_draft_live(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let draft = self.settings_draft.normalized();
        let lang = draft.ui.language;
        let prev_fd = [
            (
                self.current_config.machine.pc98.fd0.clone(),
                self.current_config.machine.pc98.fd0_write_protect,
            ),
            (
                self.current_config.machine.pc98.fd1.clone(),
                self.current_config.machine.pc98.fd1_write_protect,
            ),
        ];
        let next_fd = [
            (
                draft.machine.pc98.fd0.clone(),
                draft.machine.pc98.fd0_write_protect,
            ),
            (
                draft.machine.pc98.fd1.clone(),
                draft.machine.pc98.fd1_write_protect,
            ),
        ];

        let mut pending_swaps: Vec<PendingFddSwap> = Vec::new();
        let mut pending_wp: Vec<(usize, bool)> = Vec::new();
        for drive in 0..2 {
            let (prev_path, prev_wp) = &prev_fd[drive];
            let (next_path, next_wp) = &next_fd[drive];
            if prev_path != next_path {
                match next_path {
                    Some(entry) => {
                        let path = ConfigStore::resolve_entry_path(&self.config_path, entry);
                        let data =
                            fs::read(&path).map_err(|e| fmt_failed_read_path(lang, &path, &e))?;
                        let readonly = fs::metadata(&path)
                            .map(|m| m.permissions().readonly())
                            .unwrap_or(false);
                        pending_swaps.push((drive, Some(path), Some(data), *next_wp || readonly));
                    }
                    None => {
                        pending_swaps.push((drive, None, None, false));
                    }
                }
            } else if next_path.is_some() && prev_wp != next_wp {
                pending_wp.push((drive, *next_wp));
            }
        }

        if let Some(runner) = self.runner.as_mut() {
            for (drive, path, data, wp) in pending_swaps {
                match (path, data) {
                    (Some(p), Some(d)) => {
                        self.last_synced_fdd_paths[drive] = Some(p.clone());
                        self.last_synced_fdd_wp[drive] = wp;
                        runner.insert_floppy(drive, p, d, wp);
                    }
                    _ => {
                        self.last_synced_fdd_paths[drive] = None;
                        self.last_synced_fdd_wp[drive] = false;
                        runner.eject_floppy(drive);
                    }
                }
            }
            for (drive, wp) in pending_wp {
                self.last_synced_fdd_wp[drive] = wp;
                runner.set_floppy_write_protect(drive, wp);
            }

            self.last_synced_dipsw = draft.machine.pc98.dipsw;
            self.last_synced_memsw = draft.machine.pc98.memsw;
            runner.apply_live_settings(LiveSettingsUpdate {
                clock_mhz: draft.machine.clock_mhz,
                dipsw: draft.machine.pc98.dipsw,
                memsw: draft.machine.pc98.memsw,
                volume: draft.machine.pc98.volume,
                io_wait_enabled: draft.machine.pc98.io_wait_enabled,
            });

            if draft.machine.pc98.enable_mpu98ii
                && draft.machine.pc98.midi_sf2 != self.current_config.machine.pc98.midi_sf2
            {
                self.pending_sf2_load = None;
                match draft.machine.pc98.midi_sf2.as_deref() {
                    Some(entry) => {
                        let path = ConfigStore::resolve_entry_path(&self.config_path, entry);
                        let (tx, rx) = mpsc::channel::<Sf2LoadResult>();
                        self.pending_sf2_load = Some(rx);
                        let load_path = path.clone();
                        if let Err(err) = thread::Builder::new()
                            .name("qutebee-sf2-load".to_string())
                            .spawn(move || {
                                let res = load_sf2_file(&load_path).map(|sf| (load_path, sf));
                                let _ = tx.send(res);
                            })
                        {
                            self.pending_sf2_load = None;
                            runner.set_last_error(fmt_sf2_thread_error(lang, &err));
                        }
                    }
                    None => {
                        runner.set_soundfont(None);
                    }
                }
            }
        }

        let ticks = self.console.ticks_ms();
        let released = self
            .soft_keyboard
            .set_physical_input_mode(draft.ui.soft_keyboard_physical_input, ticks);
        self.pending_soft_events.extend(released);

        self.console
            .set_mouse_sensitivity(draft.ui.mouse_sensitivity);
        self.console
            .set_mouse_input_mode(Some(ctx), draft.ui.mouse_input_mode);
        self.console
            .set_keymap(draft.effective_keymap(&self.config_path));
        self.current_config = draft;
        Ok(())
    }

    fn handle_menu_action(&mut self, ctx: &egui::Context, action: MenuAction) {
        let lang = self.lang();
        match action {
            MenuAction::OpenSettings => {
                self.console.release_grab(ctx);
                self.settings_draft = self.current_config.clone();
                self.settings_ui.reset_transient_state();
                self.settings_error = None;
                self.settings_open = true;
            }
            MenuAction::OpenCreateDiskDialog => {
                self.console.release_grab(ctx);
                self.disk_creator.open_dialog();
            }
            MenuAction::SaveConfig => {
                if let Err(err) = self.save_config_now() {
                    if let Some(runner) = self.runner.as_ref() {
                        runner.set_last_error(fmt_failed_save_config(lang, &err));
                    }
                }
            }
            MenuAction::ResetSoft => {
                if let Some(runner) = self.runner.as_mut() {
                    self.pending_soft_events.clear();
                    let held_keys = self.soft_keyboard.locked_scan_codes_for_reset();
                    runner.reset_with_held_keys(ResetKind::Soft, held_keys);
                }
            }
            MenuAction::ResetHard => {
                if let Some(runner) = self.runner.as_mut() {
                    self.pending_soft_events.clear();
                    let held_keys = self.soft_keyboard.locked_scan_codes_for_reset();
                    runner.reset_with_held_keys(ResetKind::Hard, held_keys);
                }
            }
            MenuAction::SetClockMhz(mhz) => {
                let clamped = clamp_clock_mhz(mhz);
                self.current_config.machine.clock_mhz = clamped;
                if self.settings_open {
                    self.settings_draft.machine.clock_mhz = clamped;
                }
                if let Some(runner) = self.runner.as_mut() {
                    runner.apply_live_settings(LiveSettingsUpdate {
                        clock_mhz: clamped,
                        dipsw: self.current_config.machine.pc98.dipsw,
                        memsw: self.current_config.machine.pc98.memsw,
                        volume: self.current_config.machine.pc98.volume,
                        io_wait_enabled: self.current_config.machine.pc98.io_wait_enabled,
                    });
                }
            }
            MenuAction::Exit => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            MenuAction::OpenFloppy(drive) => self.open_floppy_dialog(ctx, drive),
            MenuAction::EjectFloppy(drive) => {
                if let Some(runner) = self.runner.as_ref() {
                    runner.eject_floppy(drive);
                }
            }
            MenuAction::ToggleWriteProtect { drive, protected } => {
                if drive == 0 {
                    self.current_config.machine.pc98.fd0_write_protect = protected;
                    if self.settings_open {
                        self.settings_draft.machine.pc98.fd0_write_protect = protected;
                    }
                } else if drive == 1 {
                    self.current_config.machine.pc98.fd1_write_protect = protected;
                    if self.settings_open {
                        self.settings_draft.machine.pc98.fd1_write_protect = protected;
                    }
                }
                if drive < 2 {
                    self.last_synced_fdd_wp[drive] = protected;
                }
                if let Some(runner) = self.runner.as_ref() {
                    runner.set_floppy_write_protect(drive, protected);
                }
            }
            MenuAction::FlushFloppies => {
                if let Some(runner) = self.runner.as_ref() {
                    runner.flush_floppies();
                }
            }
            MenuAction::DismissError => {
                if let Some(runner) = self.runner.as_ref() {
                    runner.clear_last_error();
                }
            }
            MenuAction::ToggleSoftwareKeyboard => {
                self.console.release_grab(ctx);
                let ticks = self.console.ticks_ms();
                let released = self.soft_keyboard.toggle_open(ticks);
                self.pending_soft_events.extend(released);
            }
            MenuAction::SetMouseInputMode(mode) => {
                self.current_config.ui.mouse_input_mode = mode;
                if self.settings_open {
                    self.settings_draft.ui.mouse_input_mode = mode;
                }
                self.console.set_mouse_input_mode(Some(ctx), mode);
            }
            MenuAction::SetLanguage(new_lang) => {
                self.current_config.ui.language = new_lang;
                if self.settings_open {
                    self.settings_draft.ui.language = new_lang;
                }
            }
            MenuAction::ExportDiagnosticText => {
                self.open_diagnostic_save_dialog(ctx, DiagnosticFormat::Text);
            }
            MenuAction::ExportDiagnosticJson => {
                self.open_diagnostic_save_dialog(ctx, DiagnosticFormat::Json);
            }
            MenuAction::OpenAbout => {
                self.console.release_grab(ctx);
                self.about_open = true;
            }
            MenuAction::DismissNotice => {
                self.status_notice = None;
            }
            MenuAction::DebugPause => {
                if let Some(runner) = self.runner.as_ref() {
                    runner.pause();
                }
            }
            MenuAction::DebugResume => {
                if let Some(runner) = self.runner.as_ref() {
                    runner.resume();
                }
            }
            MenuAction::DebugStepFrame => {
                if let Some(runner) = self.runner.as_ref() {
                    runner.step_frame_once();
                }
            }
            MenuAction::DebugStepInstruction => {
                if let Some(runner) = self.runner.as_ref() {
                    runner.step_instruction_once();
                }
            }
        }
    }

    fn open_floppy_dialog(&mut self, ctx: &egui::Context, drive: usize) {
        let Some(runner) = self.runner.as_ref() else {
            return;
        };
        if self.pending_fdd_dialog.is_open() {
            return;
        }
        self.console.release_grab(ctx);

        let lang = self.lang();
        let tr = texts(lang);
        let status = runner.status_snapshot();
        let initial_dir = resolve_runtime_fdd_initial_dir(&status.fdd, drive);

        let mut dialog = apply_open_dialog_filters(
            rfd::AsyncFileDialog::new().set_title(fmt_fdd_open_title(lang, drive)),
            tr.filter_pc98_floppy,
            FDD_DIALOG_EXTENSIONS,
            tr.filter_all_files,
        );
        if let Some(dir) = initial_dir {
            dialog = dialog.set_directory(dir);
        }

        self.pending_fdd_dialog.start_pick(ctx, drive, dialog);
    }

    fn open_diagnostic_save_dialog(&mut self, ctx: &egui::Context, fmt: DiagnosticFormat) {
        if self.runner.is_none()
            || self.pending_diag_dialog.is_open()
            || self.pending_diag_capture.is_some()
        {
            return;
        }
        self.console.release_grab(ctx);
        let tr = texts(self.lang());
        let (title, filter_name) = match fmt {
            DiagnosticFormat::Text => (tr.diag_save_dialog_title_text, tr.filter_text_files),
            DiagnosticFormat::Json => (tr.diag_save_dialog_title_json, tr.filter_json_files),
        };
        let mut dialog = apply_save_dialog_filters(
            rfd::AsyncFileDialog::new()
                .set_title(title)
                .set_file_name(fmt.default_filename()),
            filter_name,
            &[fmt.extension()],
            Some(tr.filter_all_files),
        );
        if let Some(dir) = normalize_dialog_dir(&ConfigStore::config_base_dir(&self.config_path)) {
            dialog = dialog.set_directory(dir);
        }
        self.pending_diag_dialog.start_save(ctx, fmt, dialog);
    }

    fn start_diagnostic_capture(&mut self, path: PathBuf, fmt: DiagnosticFormat) {
        let Some(runner) = self.runner.as_ref() else {
            return;
        };
        self.status_notice = None;
        let rx = runner.request_diagnostic_capture(DIAGNOSTIC_PROFILE_FRAMES);
        self.pending_diag_capture = Some((path, fmt, rx));
    }

    fn poll_diagnostic_export(&mut self, ctx: &egui::Context) {
        if let Some((fmt, Some(mut path))) = self.pending_diag_dialog.poll(ctx) {
            if path.extension().is_none() {
                path.set_extension(fmt.extension());
            }
            self.start_diagnostic_capture(path, fmt);
        }

        let Some((path, fmt, rx)) = self.pending_diag_capture.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(capture) => {
                let lang = self.lang();
                let status = self
                    .runner
                    .as_ref()
                    .map(EmulatorRunner::status_snapshot)
                    .unwrap_or_default();
                let report = DiagnosticReport::new(
                    &self.config_path,
                    &self.current_config,
                    &status,
                    capture,
                );
                match report.save_atomic(&path, fmt) {
                    Ok(()) => {
                        log::info!("Exported diagnostic report to {}", path.display());
                        self.status_notice = Some(fmt_diag_exported(lang, &path));
                    }
                    Err(err) => {
                        let msg = fmt_diag_export_failed(lang, &format!("{err:#}"));
                        log::error!("{msg}");
                        if let Some(runner) = self.runner.as_ref() {
                            runner.set_last_error(msg);
                        }
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.pending_diag_capture = Some((path, fmt, rx));
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                let msg = fmt_diag_cancelled(self.lang());
                log::warn!("{msg}");
                if let Some(runner) = self.runner.as_ref() {
                    runner.set_last_error(msg);
                }
            }
        }
    }

    fn finish_open_floppy(&self, drive: usize, path: PathBuf) {
        let Some(runner) = self.runner.as_ref() else {
            return;
        };
        let lang = self.lang();
        let readonly = fs::metadata(&path)
            .map(|m| m.permissions().readonly())
            .unwrap_or(false);
        match fs::read(&path) {
            Ok(data) => {
                runner.insert_floppy(drive, path, data, readonly);
            }
            Err(e) => {
                let msg = fmt_failed_read_path(lang, &path, &e);
                log::error!("{msg}");
                runner.set_last_error(msg);
            }
        }
    }

    fn apply_created_disk(&mut self, outcome: CreatedDiskOutcome) {
        log::info!(
            "Applying newly created {} image ({}) with target {:?}",
            outcome.kind.label(),
            outcome.path.display(),
            outcome.mount
        );
        let rel = ConfigStore::path_to_config_string(&self.config_path, &outcome.path);
        match outcome.mount {
            PostCreateMount::None => {}
            PostCreateMount::Fdd(drive) => {
                if self.mode == AppMode::Running {
                    self.finish_open_floppy(drive, outcome.path.clone());
                } else if drive == 0 {
                    self.current_config.machine.pc98.fd0 = Some(rel.clone());
                    self.current_config.machine.pc98.fd0_write_protect = false;
                } else if drive == 1 {
                    self.current_config.machine.pc98.fd1 = Some(rel.clone());
                    self.current_config.machine.pc98.fd1_write_protect = false;
                }
                if self.settings_open {
                    if drive == 0 {
                        self.settings_draft.machine.pc98.fd0 = Some(rel);
                        self.settings_draft.machine.pc98.fd0_write_protect = false;
                    } else if drive == 1 {
                        self.settings_draft.machine.pc98.fd1 = Some(rel);
                        self.settings_draft.machine.pc98.fd1_write_protect = false;
                    }
                }
            }
            PostCreateMount::Hdd(unit) => {
                if unit == 0 {
                    self.current_config.machine.pc98.hd0 = Some(rel.clone());
                } else if unit == 1 {
                    self.current_config.machine.pc98.hd1 = Some(rel.clone());
                }
                if self.settings_open {
                    if unit == 0 {
                        self.settings_draft.machine.pc98.hd0 = Some(rel);
                    } else if unit == 1 {
                        self.settings_draft.machine.pc98.hd1 = Some(rel);
                    }
                }
            }
        }
    }

    fn draw_launcher_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let lang = self.lang();
        let tr = texts(lang);
        let dirty = self.is_config_dirty();
        self.console.set_launcher_title(&ctx, dirty, lang);

        egui::Panel::top("launcher_header").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading(tr.launcher_heading);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.small(fmt_launcher_config_path(lang, &self.config_path));
                });
            });
            ui.add_space(4.0);
        });

        egui::Panel::bottom("launcher_footer").show(ui, |ui| {
            ui.add_space(4.0);
            if let Some(ref err) = self.launcher_error {
                ui.colored_label(STATUS_ERROR, err);
                ui.add_space(4.0);
            } else if self.show_missing_config_hint {
                ui.colored_label(
                    STATUS_ERROR,
                    fmt_missing_config_hint(lang, &self.config_path),
                );
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        dirty || !self.config_existed,
                        egui::Button::new(tr.btn_save_config),
                    )
                    .clicked()
                {
                    match self.save_config_now() {
                        Ok(()) => self.launcher_error = None,
                        Err(e) => self.launcher_error = Some(fmt_save_failed(lang, &e)),
                    }
                }
                if ui
                    .add_enabled(dirty, egui::Button::new(tr.btn_revert))
                    .clicked()
                {
                    self.current_config = self.initial_config.clone();
                    self.launcher_error = None;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let start_btn =
                        egui::Button::new(egui::RichText::new(tr.btn_start_emulator).strong());
                    if ui.add(start_btn).clicked() {
                        if let Err(e) = self.start_emulator(&ctx) {
                            self.launcher_error = Some(e);
                        }
                    }
                    if ui.button(tr.btn_exit).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ui, |ui| {
            self.settings_ui
                .show(ui, &self.config_path, &mut self.current_config, false);
        });
        if self.settings_ui.take_create_disk_request() {
            self.disk_creator.open_dialog();
        }
    }

    fn draw_running_settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let lang = self.settings_draft.ui.language;
        let tr = texts(lang);
        let mut open = self.settings_open;
        let mut do_apply = false;
        let mut do_apply_restart = false;
        let mut do_cancel = false;

        egui::Window::new(tr.settings_window_title)
            .id(egui::Id::unique("running_settings_window"))
            .open(&mut open)
            .default_size([600.0, 450.0])
            .min_size([500.0, 300.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                self.settings_ui
                    .show(ui, &self.config_path, &mut self.settings_draft, true);

                let lang_after = self.settings_draft.ui.language;
                let tr_after = texts(lang_after);

                ui.separator();
                let needs_restart = self
                    .settings_draft
                    .requires_restart_vs(&self.running_config);
                if needs_restart {
                    ui.colored_label(
                        RESTART_REQUIRED_WARNING,
                        tr_after.settings_restart_required_banner,
                    );
                }
                if let Some(ref err) = self.settings_error {
                    ui.colored_label(STATUS_ERROR, err);
                }

                ui.horizontal(|ui| {
                    let apply_resp = ui
                        .add_enabled(!needs_restart, egui::Button::new(tr_after.btn_apply))
                        .on_disabled_hover_text(tr_after.settings_apply_disabled_hover);
                    if apply_resp.clicked() {
                        do_apply = true;
                    }
                    let restart_label = if needs_restart {
                        egui::RichText::new(tr_after.btn_apply_restart).strong()
                    } else {
                        egui::RichText::new(tr_after.btn_apply_restart)
                    };
                    if ui.button(restart_label).clicked() {
                        do_apply_restart = true;
                    }
                    if ui.button(tr_after.btn_cancel).clicked() {
                        do_cancel = true;
                    }
                });
            });
        if self.settings_ui.take_create_disk_request() {
            self.disk_creator.open_dialog();
        }

        self.settings_open = open;

        if do_cancel {
            self.settings_open = false;
            self.settings_error = None;
        } else if do_apply {
            match self.apply_draft_live(ctx) {
                Ok(()) => {
                    self.settings_error = None;
                    self.settings_open = false;
                }
                Err(e) => self.settings_error = Some(e),
            }
        } else if do_apply_restart {
            let draft = self.settings_draft.clone();
            match self.restart_emulator_with_config(ctx, draft) {
                Ok(()) => {
                    self.settings_error = None;
                    self.settings_open = false;
                }
                Err(e) => self.settings_error = Some(e),
            }
        }

        if !self.settings_open {
            self.settings_ui.reset_transient_state();
        }
    }

    fn draw_about_modal(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let lang = self.lang();
        let tr = texts(lang);
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let modal = egui::Modal::new(egui::Id::unique("about_qutebee_modal")).show(ctx, |ui| {
            ui.set_min_width(380.0);
            ui.heading(tr.about_title);
            ui.add_space(4.0);
            ui.label(egui::RichText::new("QuteBee-Debug").strong().size(16.0));
            ui.label(tr.about_tagline);
            ui.label(fmt_about_version(lang, env!("CARGO_PKG_VERSION"), profile));
            ui.add_space(6.0);
            ui.small(tr.about_license_label);
            ui.small(tr.about_privacy_note);
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr.btn_close).clicked() {
                    self.about_open = false;
                }
            });
        });
        if modal.should_close() {
            self.about_open = false;
        }
    }

    fn draw_exit_confirm_modal(&mut self, ctx: &egui::Context) {
        if !self.show_exit_confirm {
            return;
        }

        let lang = self.lang();
        let tr = texts(lang);
        let sections = self.current_config.change_sections(&self.initial_config);
        let modal = egui::Modal::new(egui::Id::unique("exit_confirm_modal")).show(ctx, |ui| {
            ui.set_min_width(380.0);
            ui.heading(tr.exit_modal_heading);
            ui.add_space(6.0);
            ui.label(tr.exit_modal_body);
            ui.add_space(4.0);
            for section in &sections {
                ui.label(format!("  • {}", section.label(lang)));
            }
            ui.add_space(6.0);
            ui.small(fmt_exit_target_file(lang, &self.config_path));

            if let Some(ref err) = self.exit_save_error {
                ui.add_space(4.0);
                ui.colored_label(STATUS_ERROR, err);
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .button(egui::RichText::new(tr.btn_save_and_exit).strong())
                    .clicked()
                {
                    match self.save_config_now() {
                        Ok(()) => {
                            self.exit_save_error = None;
                            self.show_exit_confirm = false;
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => {
                            self.exit_save_error = Some(fmt_save_failed(lang, &e));
                        }
                    }
                }
                if ui.button(tr.btn_exit_without_saving).clicked() {
                    self.exit_save_error = None;
                    self.show_exit_confirm = false;
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.button(tr.btn_cancel).clicked() {
                    self.exit_save_error = None;
                    self.show_exit_confirm = false;
                }
            });
        });

        if modal.should_close() {
            self.exit_save_error = None;
            self.show_exit_confirm = false;
        }
    }

    fn stop_emulator_and_ipc(&mut self) {
        if let Some(mut ipc) = self.ipc_server.take() {
            ipc.shutdown();
        }
        if let Some(mut runner) = self.runner.take() {
            runner.shutdown();
        }
    }
}

impl eframe::App for QuteBeeApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if EguiConsole::is_window_unfocused_in_logic(ctx) {
            self.console.release_grab(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.track_window_geometry(&ctx);
        self.sync_ui_fonts(&ctx);

        if self.pending_autostart {
            self.pending_autostart = false;
            if let Err(e) = self.start_emulator(&ctx) {
                self.launcher_error = Some(fmt_autostart_failed(self.lang(), &e));
            }
        }

        // Intercept window close requests when unsaved config changes exist.
        let remote_shutdown = self
            .runner
            .as_ref()
            .is_some_and(EmulatorRunner::remote_shutdown_requested);
        if remote_shutdown {
            self.allow_close = true;
        }
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested && !self.allow_close {
            if self.is_config_dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.console.release_grab(&ctx);
                self.exit_save_error = None;
                self.show_exit_confirm = true;
            } else {
                self.allow_close = true;
            }
        }

        match self.mode {
            AppMode::Launcher => {
                self.draw_launcher_ui(ui);
            }
            AppMode::Running => {
                if let Some((drive, Some(path))) = self.pending_fdd_dialog.poll(&ctx) {
                    self.finish_open_floppy(drive, path);
                }
                self.poll_diagnostic_export(&ctx);
                if let Some(rx) = self.pending_sf2_load.as_ref() {
                    match rx.try_recv() {
                        Ok(Ok((path, loaded))) => {
                            self.pending_sf2_load = None;
                            log::info!("Hot-swapped MIDI SoundFont: {}", path.display());
                            if let Some(runner) = self.runner.as_ref() {
                                runner.set_soundfont(Some(loaded));
                            }
                        }
                        Ok(Err(err)) => {
                            self.pending_sf2_load = None;
                            log::error!("MIDI SoundFont hot-swap failed: {err}");
                            let lang = self.lang();
                            if let Some(runner) = self.runner.as_ref() {
                                runner.set_last_error(fmt_midi_sf2_error(lang, &err));
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            ctx.request_repaint_after(Duration::from_millis(50));
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            self.pending_sf2_load = None;
                        }
                    }
                }

                let window_unfocused = EguiConsole::is_window_unfocused_in_ui(&ctx);
                let ui_modal_active = self.settings_open
                    || self.show_exit_confirm
                    || self.pending_fdd_dialog.is_open()
                    || self.disk_creator.is_open()
                    || self.pending_diag_dialog.is_open()
                    || self.about_open;
                let ticks_ms = self.console.ticks_ms();
                if ui_modal_active || window_unfocused {
                    self.console.release_grab(&ctx);
                }
                if ui_modal_active && !self.was_modal_active {
                    let mut released = self.soft_keyboard.release_transient_for_modal(ticks_ms);
                    released.append(&mut self.pending_soft_events);
                    if !released.is_empty() {
                        if let Some(runner) = self.runner.as_mut() {
                            runner.push_inputs_immediate(released, ticks_ms);
                        } else {
                            self.pending_soft_events.extend(released);
                        }
                    }
                }
                self.was_modal_active = ui_modal_active;

                let lang = self.lang();
                let soft_events = if !ui_modal_active {
                    self.soft_keyboard
                        .draw(&ctx, ticks_ms, self.console.keymap(), lang)
                } else {
                    self.soft_keyboard
                        .poll_pending_releases(ticks_ms, Some(&ctx))
                };
                self.pending_soft_events.extend(soft_events);

                // Sync toolbar toggle of Physical Input mode back to config.
                let phys_after = self.soft_keyboard.physical_input_mode();
                if phys_after != self.current_config.ui.soft_keyboard_physical_input {
                    self.current_config.ui.soft_keyboard_physical_input = phys_after;
                    if self.settings_open {
                        self.settings_draft.ui.soft_keyboard_physical_input = phys_after;
                    }
                }

                let mut status = EmuStatusSnapshot::default();
                let mut emu_quit = false;

                if let Some(runner) = self.runner.as_mut() {
                    if let Some(fb) = runner.poll_latest_frame(ticks_ms) {
                        self.console.update_framebuffer(&ctx, fb);
                    }
                    status = runner.status_snapshot();
                    let is_freerun = status.control_mode == RunnerControlMode::FreeRun;
                    if !is_freerun {
                        self.console.release_grab(&ctx);
                        self.pending_soft_events.clear();
                        runner.discard_pending_inputs();
                    } else if !ui_modal_active {
                        let mut events = self.console.collect_events(&ctx);
                        events.append(&mut self.pending_soft_events);
                        runner.push_inputs(events, ticks_ms);
                    } else if !self.pending_soft_events.is_empty() {
                        let events = std::mem::take(&mut self.pending_soft_events);
                        runner.push_inputs_immediate(events, ticks_ms);
                    }
                    emu_quit = runner.quit_requested();
                }

                self.sync_runtime_status(&status);

                if emu_quit {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }

                let dirty = self.is_config_dirty();
                let lang = self.lang();
                self.console.update_title(&ctx, dirty, lang);
                let actions = self.console.draw_top_bar(
                    ui,
                    &status,
                    dirty,
                    self.soft_keyboard.is_open(),
                    self.pending_diag_capture.is_some(),
                    self.status_notice.as_deref(),
                    lang,
                );
                for action in actions {
                    self.handle_menu_action(&ctx, action);
                }

                let lang = self.lang();
                self.console.draw_status_bar(ui, &status, lang);

                egui::CentralPanel::default().show(ui, |ui| {
                    self.console
                        .draw_screen(ui, !ui_modal_active && !window_unfocused, lang);
                });

                self.draw_running_settings_window(&ctx);
            }
        }
        let default_disk_dir = ConfigStore::config_base_dir(&self.config_path);
        let lang = self.lang();
        if let Some(outcome) =
            self.disk_creator
                .show(&ctx, &default_disk_dir, self.mode == AppMode::Running, lang)
        {
            self.apply_created_disk(outcome);
        }

        self.draw_about_modal(&ctx);
        self.draw_exit_confirm_modal(&ctx);
        self.sync_ui_fonts(&ctx);
    }

    fn on_exit(&mut self) {
        self.persist_window_geometry_on_exit();
        self.settings_ui.reset_transient_state();
        self.pending_fdd_dialog.clear();
        self.disk_creator.clear_pending();
        self.pending_diag_dialog.clear();
        self.pending_diag_capture = None;
        self.stop_emulator_and_ipc();
    }
}

fn resolve_runtime_fdd_initial_dir(fdd: &[FddDriveStatus], drive: usize) -> Option<PathBuf> {
    fdd.get(drive)
        .and_then(|d| d.path.as_deref())
        .and_then(existing_parent_dialog_dir)
        .or_else(|| {
            fdd.iter()
                .enumerate()
                .filter(|(idx, _)| *idx != drive)
                .find_map(|(_, d)| d.path.as_deref().and_then(existing_parent_dialog_dir))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use qutebee_core::types::generate_temp_path_in;

    fn fdd_with_path(path: Option<PathBuf>) -> FddDriveStatus {
        FddDriveStatus {
            inserted: path.is_some(),
            path,
            ..FddDriveStatus::default()
        }
    }

    #[test]
    fn runtime_fdd_initial_dir_uses_other_drive_when_target_is_empty_or_invalid() {
        let root = generate_temp_path_in(&std::env::temp_dir(), "runtime_fdd_dir");
        let dir_a = root.join("set_a");
        let dir_b = root.join("set_b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        let canon_a = normalize_dialog_dir(&dir_a).unwrap();
        let canon_b = normalize_dialog_dir(&dir_b).unwrap();

        // FDD1 mounted, FDD2 empty -> opening FDD2 uses FDD1's directory.
        let status = [
            fdd_with_path(Some(root.join(".").join("set_a").join("disk1.fdi"))),
            fdd_with_path(None),
        ];
        assert_eq!(
            resolve_runtime_fdd_initial_dir(&status, 1),
            Some(canon_a.clone())
        );

        // FDD2 mounted, FDD1 empty -> opening FDD1 uses FDD2's directory.
        let status = [
            fdd_with_path(None),
            fdd_with_path(Some(dir_b.join("disk2.fdi"))),
        ];
        assert_eq!(
            resolve_runtime_fdd_initial_dir(&status, 0),
            Some(canon_b.clone())
        );

        // Both mounted -> each drive uses its own directory.
        let status = [
            fdd_with_path(Some(dir_a.join("disk1.fdi"))),
            fdd_with_path(Some(dir_b.join("disk2.fdi"))),
        ];
        assert_eq!(resolve_runtime_fdd_initial_dir(&status, 0), Some(canon_a));
        assert_eq!(
            resolve_runtime_fdd_initial_dir(&status, 1),
            Some(canon_b.clone())
        );

        // Target drive has missing parent directory -> falls back to other drive's directory.
        let status = [
            fdd_with_path(Some(root.join("missing").join("ghost.fdi"))),
            fdd_with_path(Some(dir_b.join("disk2.fdi"))),
        ];
        assert_eq!(resolve_runtime_fdd_initial_dir(&status, 0), Some(canon_b));

        // Neither drive mounted -> None.
        let status = [fdd_with_path(None), fdd_with_path(None)];
        assert_eq!(resolve_runtime_fdd_initial_dir(&status, 0), None);
        assert_eq!(resolve_runtime_fdd_initial_dir(&status, 1), None);

        let _ = fs::remove_dir_all(&root);
    }
}
