// SPDX-License-Identifier: GPL-2.0-or-later

use crate::color_map::{
    CAPTURE_PROMPT_AMBER, LED_IDLE_ABSENT_FILL, LED_IDLE_ABSENT_STROKE, LED_IDLE_PRESENT_FILL,
    LED_IDLE_PRESENT_STROKE, LED_READ_FILL, LED_READ_STROKE, LED_WRITE_FILL, LED_WRITE_STROKE,
    STATUS_ERROR, STATUS_OK,
};
use crate::config::MouseInputMode;
use crate::emulator::{EmuStatusSnapshot, RunnerControlMode};
use crate::i18n::{
    fmt_cpu_clock_menu, fmt_fdd_tooltip, fmt_hdd_menu_detail, fmt_hdd_tooltip,
    fmt_mouse_input_mode, texts, UiLanguage,
};
use crate::keymap::KeyMapConfig;
use crate::settings_ui::CLOCK_PRESETS_MHZ;
use eframe::egui::{
    self, Color32, ColorImage, PointerButton, Pos2, Rect, TextureHandle, TextureOptions, Vec2,
};
use qutebee_core::emu_api::{DiskActivityKind, FddDriveStatus, SasiDriveStatus};
use qutebee_core::sync_state::{EmuInputEvent, EmuInputKind, FrameBuffer};
use qutebee_core::types::{format_ext_mem_label, PC98_CLOCK_MAX_MHZ, PC98_CLOCK_MIN_MHZ};
use qutebee_debug::ipc_protocol::STOP_REASON_OBSERVER_BREAK;
use std::time::Instant;

const TOP_BAR_ID: &str = "top_bar";
const SCREEN_TEXTURE_NAME: &str = "emu_screen";
const BASE_TITLE: &str = "QuteBee-Debug";
const FPS_WINDOW: usize = 30;
const MOUSE_REL_MIN: f32 = -128.0;
const MOUSE_REL_MAX: f32 = 127.0;
const DEFAULT_MOUSE_SENSITIVITY: f32 = 0.55;
/// Per-frame `raw_motion` magnitude above this threshold is treated as an absolute-coordinate
/// artifact from RDP (`MOUSE_MOVE_ABSOLUTE`) or a VM virtual tablet.
const RAW_MOTION_ANOMALY_THRESHOLD: f32 = 250.0;
/// Minimum `raw_motion` magnitude before checking ratio mismatch against a non-zero `pointer_delta`.
const RAW_MOTION_MISMATCH_MIN: f32 = 80.0;
/// Ratio `|raw_motion| / |pointer_delta|` above which `raw_motion` is rejected as anomalous.
const RAW_MOTION_MISMATCH_RATIO: f32 = 8.0;
/// Consecutive anomalous frames in `MouseInputMode::Auto` before latching to `pointer_delta`.
const AUTO_FALLBACK_LATCH_STRIKES: u8 = 2;
/// Number of frames to ignore pointer deltas right after grabbing or changing grab mode,
/// absorbing 1-2 frame OS/RDP cursor-recenter warps.
const GRAB_TRANSITION_SKIP_FRAMES: u8 = 2;
const STATUS_BAR_ID: &str = "status_bar";

#[derive(Debug, Clone, PartialEq)]
pub enum MenuAction {
    OpenSettings,
    OpenCreateDiskDialog,
    SaveConfig,
    ResetSoft,
    ResetHard,
    SetClockMhz(f64),
    Exit,
    OpenFloppy(usize),
    EjectFloppy(usize),
    ToggleWriteProtect { drive: usize, protected: bool },
    FlushFloppies,
    ToggleSoftwareKeyboard,
    SetMouseInputMode(MouseInputMode),
    SetLanguage(UiLanguage),
    ExportDiagnosticText,
    ExportDiagnosticJson,
    OpenAbout,
    DismissError,
    DismissNotice,
    DebugPause,
    DebugResume,
    DebugStepFrame,
    DebugStepInstruction,
}

fn convert_argb_to_rgba(fb: &FrameBuffer, dst: &mut [Color32]) {
    let width = fb.width as usize;
    let stride_words = (fb.stride / 4).max(width);
    for (y, dst_row) in dst.chunks_exact_mut(width).enumerate() {
        let src_row = &fb.pixels[y * stride_words..][..width];
        for (dst_px, &argb) in dst_row.iter_mut().zip(src_row) {
            *dst_px = Color32::from_rgb(
                ((argb >> 16) & 0xFF) as u8,
                ((argb >> 8) & 0xFF) as u8,
                (argb & 0xFF) as u8,
            );
        }
    }
}

/// Returns `true` when `raw_motion` looks like an absolute-coordinate spike from RDP or a VM
/// virtual tablet rather than genuine relative mouse movement.
fn is_anomalous_raw_motion(raw: Vec2, pointer_delta: Vec2) -> bool {
    if !raw.x.is_finite() || !raw.y.is_finite() {
        return true;
    }
    let raw_max = raw.x.abs().max(raw.y.abs());
    if raw_max >= RAW_MOTION_ANOMALY_THRESHOLD {
        return true;
    }
    let delta_max = pointer_delta.x.abs().max(pointer_delta.y.abs());
    delta_max > 0.0
        && raw_max >= RAW_MOTION_MISMATCH_MIN
        && raw_max > delta_max * RAW_MOTION_MISMATCH_RATIO
}

/// Translates a single `egui` physical/logical key transition into a PC-98 `EmuInputEvent`.
/// When `allow_debug_keys` is `true`, unbound `F11` / `F12` fall back to `Debug1` / `Debug2`.
pub fn translate_physical_key_event(
    key: egui::Key,
    physical_key: Option<egui::Key>,
    pressed: bool,
    keymap: &KeyMapConfig,
    timestamp_ms: u64,
    allow_debug_keys: bool,
) -> Option<EmuInputEvent> {
    let phys_key = physical_key.unwrap_or(key);
    if let Some(make_code) = keymap.lookup_host_key(phys_key) {
        let scan_code = if pressed { make_code } else { make_code | 0x80 };
        return Some(EmuInputEvent {
            kind: EmuInputKind::Key,
            timestamp_ms,
            fire_cycle: 0,
            scan_code,
            pressed,
            x_rel: 0,
            y_rel: 0,
        });
    }

    if allow_debug_keys {
        let debug_kind = match key {
            egui::Key::F11 => Some(EmuInputKind::Debug1),
            egui::Key::F12 => Some(EmuInputKind::Debug2),
            _ => None,
        };
        if let Some(kind) = debug_kind {
            return Some(EmuInputEvent {
                kind,
                timestamp_ms,
                fire_cycle: 0,
                scan_code: 0,
                pressed,
                x_rel: 0,
                y_rel: 0,
            });
        }
    }

    None
}

/// Collects non-repeat physical key events from `ctx` and translates them using `keymap`.
/// Shared between the main viewport (`EguiConsole`) and auxiliary viewports (e.g. Software Keyboard).
pub fn collect_physical_key_events(
    ctx: &egui::Context,
    keymap: &KeyMapConfig,
    timestamp_ms: u64,
    allow_debug_keys: bool,
) -> Vec<EmuInputEvent> {
    let mut events = Vec::new();
    ctx.input(|i| {
        for event in &i.events {
            if let egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat: false,
                ..
            } = event
            {
                if let Some(ev) = translate_physical_key_event(
                    *key,
                    *physical_key,
                    *pressed,
                    keymap,
                    timestamp_ms,
                    allow_debug_keys,
                ) {
                    events.push(ev);
                }
            }
        }
    });
    events
}

pub struct EguiConsole {
    screen_texture: Option<TextureHandle>,
    screen_image: ColorImage,
    display_rect: Option<Rect>,
    start_instant: Instant,
    grabbed: bool,
    mouse_sensitivity: f32,
    fb_width: u32,
    fb_height: u32,
    frame_time_ms: [u64; FPS_WINDOW],
    frame_idx: usize,
    last_frame_ms: u64,
    fps: Option<f64>,
    base_title: String,
    last_title: String,
    keymap: KeyMapConfig,
    mouse_input_mode: MouseInputMode,
    auto_raw_suppressed: bool,
    raw_anomaly_strikes: u8,
    skip_mouse_delta_frames: u8,
    mouse_frac: Vec2,
    hover_guest_pos: Option<(u32, u32)>,
}

impl EguiConsole {
    pub fn new() -> EguiConsole {
        EguiConsole {
            screen_texture: None,
            screen_image: ColorImage::filled([1, 1], Color32::BLACK),
            display_rect: None,
            start_instant: Instant::now(),
            grabbed: false,
            mouse_sensitivity: DEFAULT_MOUSE_SENSITIVITY,
            fb_width: 0,
            fb_height: 0,
            frame_time_ms: [0; FPS_WINDOW],
            frame_idx: 0,
            last_frame_ms: 0,
            fps: None,
            base_title: BASE_TITLE.to_string(),
            last_title: String::new(),
            keymap: KeyMapConfig::default_pc98(),
            mouse_input_mode: MouseInputMode::Auto,
            auto_raw_suppressed: false,
            raw_anomaly_strikes: 0,
            skip_mouse_delta_frames: 0,
            mouse_frac: Vec2::ZERO,
            hover_guest_pos: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_top_bar(
        &self,
        ui: &mut egui::Ui,
        status: &EmuStatusSnapshot,
        config_dirty: bool,
        soft_kbd_open: bool,
        diag_collecting: bool,
        notice: Option<&str>,
        lang: UiLanguage,
    ) -> Vec<MenuAction> {
        let tr = texts(lang);
        let mut actions = Vec::new();
        egui::Panel::top(TOP_BAR_ID).show(ui, |ui| {
            ui.add_enabled_ui(!self.grabbed(), |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button(tr.menu_file, |ui| {
                        let any_dirty = status.fdd.iter().any(|d| d.dirty)
                            || status.hdd.iter().any(|d| d.dirty);
                        if ui
                            .add_enabled(any_dirty, egui::Button::new(tr.menu_save_disk_changes))
                            .clicked()
                        {
                            actions.push(MenuAction::FlushFloppies);
                        }
                        if ui
                            .add_enabled(config_dirty, egui::Button::new(tr.menu_save_config))
                            .clicked()
                        {
                            actions.push(MenuAction::SaveConfig);
                        }
                        ui.separator();
                        if ui.button(tr.menu_create_disk_image).clicked() {
                            actions.push(MenuAction::OpenCreateDiskDialog);
                        }
                        ui.separator();
                        if ui.button(tr.menu_exit).clicked() {
                            actions.push(MenuAction::Exit);
                        }
                    });

                    ui.menu_button(tr.menu_emulate, |ui| {
                        let is_paused = status.control_mode == RunnerControlMode::Paused;
                        if is_paused {
                            if ui.button(tr.menu_debug_resume).clicked() {
                                actions.push(MenuAction::DebugResume);
                            }
                        } else if ui.button(tr.menu_debug_pause).clicked() {
                            actions.push(MenuAction::DebugPause);
                        }
                        if ui.button(tr.menu_debug_step_frame).clicked() {
                            actions.push(MenuAction::DebugStepFrame);
                        }
                        if ui.button(tr.menu_debug_step_instruction).clicked() {
                            actions.push(MenuAction::DebugStepInstruction);
                        }
                        ui.separator();
                        if ui.button(tr.menu_soft_reset).clicked() {
                            actions.push(MenuAction::ResetSoft);
                        }
                        if ui.button(tr.menu_hard_reset).clicked() {
                            actions.push(MenuAction::ResetHard);
                        }
                        ui.separator();
                        ui.menu_button(fmt_cpu_clock_menu(lang, status.clock_mhz), |ui| {
                            let mut clk = status
                                .clock_mhz
                                .clamp(PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ);
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut clk,
                                        PC98_CLOCK_MIN_MHZ..=PC98_CLOCK_MAX_MHZ,
                                    )
                                    .logarithmic(true)
                                    .fixed_decimals(1)
                                    .suffix(" MHz"),
                                )
                                .changed()
                            {
                                actions.push(MenuAction::SetClockMhz((clk * 10.0).round() / 10.0));
                            }
                            ui.separator();
                            for &preset in CLOCK_PRESETS_MHZ {
                                let selected = (status.clock_mhz - preset).abs() < 0.05;
                                let btn = egui::Button::new(format!("{preset:.1} MHz"))
                                    .selected(selected);
                                if ui.add(btn).clicked() {
                                    actions.push(MenuAction::SetClockMhz(preset));
                                }
                            }
                        });
                        ui.separator();
                        if ui.button(tr.menu_settings).clicked() {
                            actions.push(MenuAction::OpenSettings);
                        }
                    });

                    Self::draw_fdd_menu(ui, 0, "FDD1 (A:)", &status.fdd[0], lang, &mut actions);
                    Self::draw_fdd_menu(ui, 1, "FDD2 (B:)", &status.fdd[1], lang, &mut actions);
                    Self::draw_hdd_menu(ui, &status.hdd, lang, &mut actions);

                    ui.menu_button(tr.menu_window, |ui| {
                        let mut kbd_open = soft_kbd_open;
                        if ui
                            .checkbox(&mut kbd_open, tr.menu_software_keyboard)
                            .changed()
                        {
                            actions.push(MenuAction::ToggleSoftwareKeyboard);
                        }
                        ui.separator();
                        ui.menu_button(tr.menu_mouse_input_mode, |ui| {
                            for candidate in MouseInputMode::ALL {
                                let show_fallback =
                                    candidate == MouseInputMode::Auto && self.auto_raw_suppressed;
                                let label = fmt_mouse_input_mode(lang, candidate, show_fallback);
                                let btn = egui::Button::new(label)
                                    .selected(self.mouse_input_mode == candidate);
                                if ui.add(btn).clicked() && self.mouse_input_mode != candidate {
                                    actions.push(MenuAction::SetMouseInputMode(candidate));
                                }
                            }
                        });
                        ui.separator();
                        ui.menu_button(tr.menu_language, |ui| {
                            for candidate in [UiLanguage::Eng, UiLanguage::Jpn] {
                                let btn = egui::Button::new(candidate.display_name())
                                    .selected(lang == candidate);
                                if ui.add(btn).clicked() && lang != candidate {
                                    actions.push(MenuAction::SetLanguage(candidate));
                                }
                            }
                        });
                    });

                    ui.menu_button(tr.menu_help, |ui| {
                        let txt_resp = ui
                            .add_enabled(
                                !diag_collecting,
                                egui::Button::new(tr.menu_export_diag_text),
                            )
                            .on_disabled_hover_text(tr.menu_export_diag_busy_hover);
                        if txt_resp.clicked() {
                            actions.push(MenuAction::ExportDiagnosticText);
                        }
                        let json_resp = ui
                            .add_enabled(
                                !diag_collecting,
                                egui::Button::new(tr.menu_export_diag_json),
                            )
                            .on_disabled_hover_text(tr.menu_export_diag_busy_hover);
                        if json_resp.clicked() {
                            actions.push(MenuAction::ExportDiagnosticJson);
                        }
                        ui.separator();
                        if ui.button(tr.menu_about).clicked() {
                            actions.push(MenuAction::OpenAbout);
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mem_suffix = if status.ext_mem_kb > 0 {
                            format!(", +{}", format_ext_mem_label(status.ext_mem_kb))
                        } else {
                            String::new()
                        };
                        ui.label(format!(
                            "{} ({:.1} MHz{})",
                            status.cpu.label(),
                            status.clock_mhz,
                            mem_suffix
                        ));
                    });
                });
            });

            if status.ipc_endpoint.is_some() || status.control_mode != RunnerControlMode::FreeRun {
                ui.separator();
                ui.horizontal(|ui| {
                    let is_paused = status.control_mode == RunnerControlMode::Paused;
                    if is_paused {
                        if ui.small_button(tr.menu_debug_resume).clicked() {
                            actions.push(MenuAction::DebugResume);
                        }
                    } else if ui.small_button(tr.menu_debug_pause).clicked() {
                        actions.push(MenuAction::DebugPause);
                    }
                    if ui.small_button(tr.menu_debug_step_frame).clicked() {
                        actions.push(MenuAction::DebugStepFrame);
                    }
                    if ui.small_button(tr.menu_debug_step_instruction).clicked() {
                        actions.push(MenuAction::DebugStepInstruction);
                    }
                    ui.separator();
                    let badge = match (
                        status.ipc_client_connected,
                        status.control_mode,
                        status.last_stop_reason,
                        status.last_break_id,
                    ) {
                        (_, RunnerControlMode::Paused, STOP_REASON_OBSERVER_BREAK, id)
                            if id != 0 =>
                        {
                            format!("BP #{id} Hit @ {:04X}:{:04X}", status.cpu_cs, status.cpu_ip)
                        }
                        (true, RunnerControlMode::Paused, _, _) => {
                            format!(
                                "CLI Connected | Paused @ {:04X}:{:04X}",
                                status.cpu_cs, status.cpu_ip
                            )
                        }
                        (true, RunnerControlMode::ExternalStepping, _, _) => {
                            "CLI Connected | Stepping".to_string()
                        }
                        (true, RunnerControlMode::FreeRun, _, _) => {
                            "CLI Connected | FreeRun".to_string()
                        }
                        (false, RunnerControlMode::Paused, _, _) => {
                            format!("Paused @ {:04X}:{:04X}", status.cpu_cs, status.cpu_ip)
                        }
                        (false, _, _, _) => "IPC Ready".to_string(),
                    };
                    let color = if status.last_stop_reason == STOP_REASON_OBSERVER_BREAK
                        && status.control_mode == RunnerControlMode::Paused
                    {
                        STATUS_ERROR
                    } else if status.control_mode == RunnerControlMode::Paused {
                        CAPTURE_PROMPT_AMBER
                    } else {
                        STATUS_OK
                    };
                    ui.colored_label(color, badge);
                });
            }

            if let Some(ref err) = status.last_error {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.colored_label(STATUS_ERROR, err);
                    if ui.small_button(tr.btn_dismiss).clicked() {
                        actions.push(MenuAction::DismissError);
                    }
                });
            }
            if diag_collecting {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr.diag_collecting_notice);
                });
            } else if let Some(msg) = notice {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.colored_label(STATUS_OK, msg);
                    if ui.small_button(tr.btn_dismiss).clicked() {
                        actions.push(MenuAction::DismissNotice);
                    }
                });
            }
        });
        actions
    }

    pub fn draw_screen(&mut self, ui: &mut egui::Ui, allow_grab: bool, lang: UiLanguage) {
        let Some(texture) = self.screen_texture.as_ref() else {
            ui.centered_and_justified(|ui| {
                ui.label(texts(lang).waiting_video_signal);
            });
            return;
        };

        let available = ui.available_size().max(Vec2::ZERO);
        if available.x <= 0.0 || available.y <= 0.0 {
            return;
        }
        let tex_size = texture.size_vec2().max(Vec2::splat(1.0));
        let scale = (available.x / tex_size.x).min(available.y / tex_size.y);
        let display_size = tex_size * scale;

        let image = egui::Image::new(texture)
            .fit_to_exact_size(display_size)
            .sense(egui::Sense::click());
        let painted = ui.centered_and_justified(|ui| ui.add(image));
        self.display_rect = Some(painted.inner.rect);
        self.hover_guest_pos = if !self.grabbed && self.fb_width > 0 && self.fb_height > 0 {
            painted.inner.hover_pos().and_then(|pos| {
                let rect = painted.inner.rect;
                if rect.width() <= 0.0 || rect.height() <= 0.0 || !rect.contains(pos) {
                    return None;
                }
                let gx = (((pos.x - rect.left()) / rect.width()) * self.fb_width as f32)
                    .clamp(0.0, (self.fb_width - 1) as f32) as u32;
                let gy = (((pos.y - rect.top()) / rect.height()) * self.fb_height as f32)
                    .clamp(0.0, (self.fb_height - 1) as f32) as u32;
                Some((gx, gy))
            })
        } else {
            None
        };
        if allow_grab && !self.grabbed && painted.inner.clicked_by(PointerButton::Primary) {
            self.set_grabbed(ui.ctx(), true);
        }
    }

    pub fn update_framebuffer(&mut self, ctx: &egui::Context, fb: FrameBuffer) {
        if fb.width == 0 || fb.height == 0 {
            return;
        }

        self.fb_width = fb.width;
        self.fb_height = fb.height;
        self.measure_fps();

        let size = [fb.width as usize, fb.height as usize];
        if self.screen_image.size != size {
            self.screen_image = ColorImage::filled(size, Color32::BLACK);
        }

        convert_argb_to_rgba(&fb, &mut self.screen_image.pixels);

        match &mut self.screen_texture {
            Some(texture) if texture.size() == size => {
                texture.set(self.screen_image.clone(), TextureOptions::NEAREST);
            }
            _ => {
                self.screen_texture = Some(ctx.load_texture(
                    SCREEN_TEXTURE_NAME,
                    self.screen_image.clone(),
                    TextureOptions::NEAREST,
                ));
            }
        }
    }

    pub fn collect_events(&mut self, ctx: &egui::Context) -> Vec<EmuInputEvent> {
        if Self::is_window_unfocused_in_ui(ctx) {
            self.release_grab(ctx);
        }

        let timestamp_ms = self.ticks_ms();
        let mut events = collect_physical_key_events(ctx, self.keymap(), timestamp_ms, true);

        let mut raw_buttons: Vec<(Pos2, PointerButton, bool, egui::Modifiers)> = Vec::new();
        let mut raw_motion = Vec2::ZERO;
        let mut pointer_delta = Vec2::ZERO;
        let mut pointer_pos: Option<Pos2> = None;
        let mut hover_pos: Option<Pos2> = None;
        ctx.input(|i| {
            for event in &i.events {
                if let egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } = event
                {
                    raw_buttons.push((*pos, *button, *pressed, *modifiers));
                }
            }
            if let Some(motion) = i.pointer.motion() {
                raw_motion = motion;
            }
            pointer_delta = i.pointer.delta();
            pointer_pos = i.pointer.latest_pos();
            hover_pos = i.pointer.hover_pos();
        });

        let unconfined_grab = self.grabbed && self.current_grab_mode() == egui::CursorGrab::None;

        for (pos, button, pressed, modifiers) in raw_buttons {
            if self.grabbed {
                let ungrab = pressed
                    && ((button == PointerButton::Primary && modifiers.ctrl && modifiers.alt)
                        || button == PointerButton::Middle);
                if ungrab {
                    self.set_grabbed(ctx, false);
                    continue;
                }
                if unconfined_grab && !self.display_rect.is_some_and(|rect| rect.contains(pos)) {
                    continue;
                }
                let kind = match button {
                    PointerButton::Primary => Some(EmuInputKind::MouseLeft),
                    PointerButton::Secondary => Some(EmuInputKind::MouseRight),
                    _ => None,
                };
                if let Some(kind) = kind {
                    events.push(Self::emu_event(kind, 0, pressed, timestamp_ms));
                }
            }
        }

        if self.grabbed {
            if self.skip_mouse_delta_frames > 0 {
                self.skip_mouse_delta_frames -= 1;
                return events;
            }
            if let Some(rect) = self.display_rect {
                if rect.width() > 0.0 && rect.height() > 0.0 {
                    if unconfined_grab && !pointer_pos.is_some_and(|pos| rect.contains(pos)) {
                        return events;
                    }
                    let prev_grab = self.current_grab_mode();
                    let was_suppressed = self.auto_raw_suppressed;
                    let delta = self.resolve_mouse_delta(raw_motion, pointer_delta);
                    if !was_suppressed && self.auto_raw_suppressed {
                        log::warn!(
                            "Anomalous raw mouse motion detected (RDP/VM absolute pointer); \
                             auto-switching mouse capture to Pointer Delta fallback."
                        );
                        let next_grab = self.current_grab_mode();
                        if next_grab != prev_grab {
                            // Release `Locked` (macOS) / `Confined` (Windows RDP) grab so pointer
                            // deltas flow, and absorb the 1-2 frame OS/RDP pointer-recenter warp.
                            self.skip_mouse_delta_frames = GRAB_TRANSITION_SKIP_FRAMES;
                            self.mouse_frac = Vec2::ZERO;
                            ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(next_grab));
                        }
                    }

                    let scale_x = self.fb_width.max(1) as f32 / rect.width();
                    let scale_y = self.fb_height.max(1) as f32 / rect.height();
                    let (x_rel, y_rel) = self.accumulate_scaled_mouse(
                        delta.x * scale_x * self.mouse_sensitivity,
                        delta.y * scale_y * self.mouse_sensitivity,
                    );
                    if x_rel != 0 || y_rel != 0 {
                        let mut event =
                            Self::emu_event(EmuInputKind::MouseMove, 0, false, timestamp_ms);
                        event.x_rel = x_rel;
                        event.y_rel = y_rel;
                        events.push(event);
                    }
                }
            }
        } else if hover_pos.is_some()
            && self.observe_ungrabbed_raw_motion(raw_motion, pointer_delta)
        {
            log::warn!(
                "Anomalous raw mouse motion detected before capture (RDP/VM absolute pointer); \
                 pre-selecting Pointer Delta fallback."
            );
        }
        events
    }

    pub fn ticks_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }

    pub fn release_grab(&mut self, ctx: &egui::Context) {
        if self.grabbed {
            self.set_grabbed(ctx, false);
            ctx.request_repaint();
        }
    }

    /// Returns `true` if the root viewport currently lacks focus (safe to call from
    /// `eframe::App::logic`, where only `raw.focused` and `viewport()` are updated).
    pub fn is_window_unfocused_in_logic(ctx: &egui::Context) -> bool {
        ctx.input(|i| {
            let focused = i.viewport().focused.unwrap_or(i.raw.focused);
            !focused || i.viewport().minimized == Some(true)
        })
    }

    /// Returns `true` if the root viewport is currently unfocused or received a
    /// `WindowFocused(false)` event in this UI frame.
    pub fn is_window_unfocused_in_ui(ctx: &egui::Context) -> bool {
        ctx.input(|i| {
            let focused = i.viewport().focused.unwrap_or(i.focused);
            !focused
                || i.viewport().minimized == Some(true)
                || i.events
                    .iter()
                    .any(|ev| matches!(ev, egui::Event::WindowFocused(false)))
        })
    }

    /// Passively inspects raw mouse motion while hovering over the window before capture starts.
    /// Under Windows RDP, `WM_INPUT` already delivers `MOUSE_MOVE_ABSOLUTE` spikes prior to grab;
    /// latching `auto_raw_suppressed` early ensures the very first capture uses `CursorGrab::None`
    /// instead of briefly triggering RDP's `ClipCursor` + `ShowCursor(FALSE)` center lock.
    fn observe_ungrabbed_raw_motion(&mut self, raw_motion: Vec2, pointer_delta: Vec2) -> bool {
        if self.mouse_input_mode != MouseInputMode::Auto
            || self.auto_raw_suppressed
            || raw_motion == Vec2::ZERO
        {
            return false;
        }
        if is_anomalous_raw_motion(raw_motion, pointer_delta) {
            self.raw_anomaly_strikes = self.raw_anomaly_strikes.saturating_add(1);
            if self.raw_anomaly_strikes >= AUTO_FALLBACK_LATCH_STRIKES {
                self.auto_raw_suppressed = true;
                return true;
            }
        } else {
            self.raw_anomaly_strikes = 0;
        }
        false
    }

    fn resolve_mouse_delta(&mut self, raw_motion: Vec2, pointer_delta: Vec2) -> Vec2 {
        match self.mouse_input_mode {
            MouseInputMode::PointerDelta => pointer_delta,
            MouseInputMode::Raw => {
                if raw_motion != Vec2::ZERO {
                    raw_motion
                } else {
                    pointer_delta
                }
            }
            MouseInputMode::Auto => {
                if self.auto_raw_suppressed {
                    return pointer_delta;
                }
                if raw_motion == Vec2::ZERO {
                    return pointer_delta;
                }
                if is_anomalous_raw_motion(raw_motion, pointer_delta) {
                    self.raw_anomaly_strikes = self.raw_anomaly_strikes.saturating_add(1);
                    if self.raw_anomaly_strikes >= AUTO_FALLBACK_LATCH_STRIKES {
                        self.auto_raw_suppressed = true;
                    }
                    pointer_delta
                } else {
                    self.raw_anomaly_strikes = 0;
                    raw_motion
                }
            }
        }
    }

    /// Accumulates sub-pixel scaled mouse movement and emits clamped integer relative deltas.
    fn accumulate_scaled_mouse(&mut self, scaled_x: f32, scaled_y: f32) -> (i32, i32) {
        if !scaled_x.is_finite() || !scaled_y.is_finite() {
            return (0, 0);
        }
        self.mouse_frac.x += scaled_x;
        self.mouse_frac.y += scaled_y;
        let ix = self.mouse_frac.x.trunc();
        let iy = self.mouse_frac.y.trunc();
        self.mouse_frac.x -= ix;
        self.mouse_frac.y -= iy;
        let x_rel = ix.clamp(MOUSE_REL_MIN, MOUSE_REL_MAX) as i32;
        let y_rel = iy.clamp(MOUSE_REL_MIN, MOUSE_REL_MAX) as i32;
        (x_rel, y_rel)
    }

    fn uses_pointer_delta_only(&self) -> bool {
        self.mouse_input_mode == MouseInputMode::PointerDelta
            || (self.mouse_input_mode == MouseInputMode::Auto && self.auto_raw_suppressed)
    }

    fn current_grab_mode(&self) -> egui::CursorGrab {
        Self::grab_mode(self.grabbed, self.uses_pointer_delta_only())
    }

    fn set_grabbed(&mut self, ctx: &egui::Context, grabbed: bool) {
        self.grabbed = grabbed;
        self.mouse_frac = Vec2::ZERO;
        self.skip_mouse_delta_frames = if grabbed {
            GRAB_TRANSITION_SKIP_FRAMES
        } else {
            0
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(self.current_grab_mode()));
        ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(!grabbed));
    }

    fn grab_mode(grabbed: bool, pointer_delta_only: bool) -> egui::CursorGrab {
        if !grabbed {
            return egui::CursorGrab::None;
        }
        if cfg!(target_os = "macos") {
            if pointer_delta_only {
                // macOS does not implement `Confined`, and `Locked` blocks virtual-tablet
                // absolute pointer events inside Tart/VM guests; hide cursor without locking.
                egui::CursorGrab::None
            } else {
                egui::CursorGrab::Locked
            }
        } else if cfg!(target_os = "windows") && pointer_delta_only {
            // Under Windows Remote Desktop (RDP), combining `ClipCursor` (`Confined`) with
            // `ShowCursor(FALSE)` triggers RDP's center-locked relative mouse mode, stopping
            // `WM_MOUSEMOVE` (`pointer_delta`) updates. Hide cursor without confining.
            egui::CursorGrab::None
        } else {
            egui::CursorGrab::Confined
        }
    }

    fn measure_fps(&mut self) {
        let now_ms = self.ticks_ms();
        if self.last_frame_ms != 0 {
            let dt = now_ms.saturating_sub(self.last_frame_ms);
            self.frame_time_ms[self.frame_idx] = dt;
            self.frame_idx = (self.frame_idx + 1) % FPS_WINDOW;
            if self.frame_idx == 0 {
                let (total, count) =
                    self.frame_time_ms
                        .iter()
                        .copied()
                        .fold((0u64, 0u32), |(sum, n), t| {
                            if t != 0 {
                                (sum + t, n + 1)
                            } else {
                                (sum, n)
                            }
                        });
                let avg_ms = total as f64 / count.max(1) as f64;
                self.fps = Some(1000.0 / avg_ms.max(1.0));
            }
        }
        self.last_frame_ms = now_ms;
    }

    pub fn fps_text(&self) -> Option<String> {
        self.fps.map(|fps| format!("{fps:.2} FPS"))
    }

    /// Mouse capture status text shown in the window title bar.
    pub fn status_text(&self, lang: UiLanguage) -> &'static str {
        let tr = texts(lang);
        if self.grabbed {
            tr.title_mouse_captured
        } else {
            tr.title_mouse_free
        }
    }

    pub fn set_launcher_title(
        &mut self,
        ctx: &egui::Context,
        config_dirty: bool,
        lang: UiLanguage,
    ) {
        let prefix = if config_dirty {
            format!("{}*", self.base_title)
        } else {
            self.base_title.clone()
        };
        let title = format!("{prefix} - {}", texts(lang).title_settings_suffix);
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    pub fn update_title(&mut self, ctx: &egui::Context, config_dirty: bool, lang: UiLanguage) {
        let prefix = if config_dirty {
            format!("{}*", self.base_title)
        } else {
            self.base_title.clone()
        };
        let size = self.size_text();
        let mouse = self.status_text(lang);
        let title = match self.fps_text() {
            Some(fps_text) => format!("{prefix} - {size} - {mouse} - {fps_text}"),
            None => format!("{prefix} - {size} - {mouse}"),
        };
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    pub fn draw_status_bar(&self, ui: &mut egui::Ui, status: &EmuStatusSnapshot, lang: UiLanguage) {
        let tr = texts(lang);
        egui::Panel::bottom(STATUS_BAR_ID)
            .resizable(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    Self::draw_drive_led(
                        ui,
                        "FDD1",
                        status.fdd[0].inserted,
                        status.fdd_activity[0],
                        fmt_fdd_tooltip(lang, "FDD1 (A:)", &status.fdd[0], status.fdd_activity[0]),
                    );
                    Self::draw_drive_led(
                        ui,
                        "FDD2",
                        status.fdd[1].inserted,
                        status.fdd_activity[1],
                        fmt_fdd_tooltip(lang, "FDD2 (B:)", &status.fdd[1], status.fdd_activity[1]),
                    );
                    ui.separator();
                    Self::draw_drive_led(
                        ui,
                        "HDD1",
                        status.hdd[0].mounted,
                        status.hdd_activity[0],
                        fmt_hdd_tooltip(lang, "HDD1 (#0)", &status.hdd[0], status.hdd_activity[0]),
                    );
                    Self::draw_drive_led(
                        ui,
                        "HDD2",
                        status.hdd[1].mounted,
                        status.hdd_activity[1],
                        fmt_hdd_tooltip(lang, "HDD2 (#1)", &status.hdd[1], status.hdd_activity[1]),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hint = if self.grabbed {
                            tr.status_mouse_captured
                        } else {
                            tr.status_mouse_free
                        };
                        ui.small(hint);
                        if let Some((gx, gy)) = self.hover_guest_pos {
                            ui.separator();
                            ui.small(format!("({gx}, {gy})"));
                        }
                        if status.ipc_endpoint.is_some()
                            || status.control_mode != RunnerControlMode::FreeRun
                        {
                            ui.separator();
                            let short = if status.control_mode == RunnerControlMode::Paused
                                && status.last_stop_reason == STOP_REASON_OBSERVER_BREAK
                                && status.last_break_id != 0
                            {
                                format!(
                                    "BP #{} @ {:04X}:{:04X}",
                                    status.last_break_id, status.cpu_cs, status.cpu_ip
                                )
                            } else if status.ipc_client_connected {
                                match status.control_mode {
                                    RunnerControlMode::Paused => {
                                        "CLI Connected (Paused)".to_string()
                                    }
                                    RunnerControlMode::ExternalStepping => {
                                        "CLI Connected (Stepping)".to_string()
                                    }
                                    RunnerControlMode::FreeRun => "CLI Connected".to_string(),
                                }
                            } else if status.control_mode == RunnerControlMode::Paused {
                                "Paused".to_string()
                            } else {
                                "IPC Ready".to_string()
                            };
                            ui.small(short);
                        }
                    });
                });
            });
    }

    pub fn grabbed(&self) -> bool {
        self.grabbed
    }

    pub fn set_mouse_sensitivity(&mut self, sensitivity: f32) {
        self.mouse_sensitivity = sensitivity;
    }

    pub fn set_mouse_input_mode(&mut self, ctx: Option<&egui::Context>, mode: MouseInputMode) {
        let prev_grab = self.current_grab_mode();
        self.mouse_input_mode = mode;
        self.auto_raw_suppressed = false;
        self.raw_anomaly_strikes = 0;
        self.mouse_frac = Vec2::ZERO;
        if self.grabbed {
            let next_grab = self.current_grab_mode();
            if next_grab != prev_grab {
                self.skip_mouse_delta_frames = GRAB_TRANSITION_SKIP_FRAMES;
                if let Some(ctx) = ctx {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(next_grab));
                }
            }
        }
    }

    pub fn set_keymap(&mut self, keymap: KeyMapConfig) {
        self.keymap = keymap;
    }

    pub fn keymap(&self) -> &KeyMapConfig {
        &self.keymap
    }

    fn size_text(&self) -> String {
        if self.fb_width > 0 && self.fb_height > 0 {
            format!("{}x{}", self.fb_width, self.fb_height)
        } else {
            "--x--".to_string()
        }
    }

    fn emu_event(
        kind: EmuInputKind,
        scan_code: u8,
        pressed: bool,
        timestamp_ms: u64,
    ) -> EmuInputEvent {
        EmuInputEvent {
            kind,
            timestamp_ms,
            fire_cycle: 0,
            scan_code,
            pressed,
            x_rel: 0,
            y_rel: 0,
        }
    }

    fn draw_fdd_menu(
        ui: &mut egui::Ui,
        drive: usize,
        label: &str,
        info: &FddDriveStatus,
        lang: UiLanguage,
        actions: &mut Vec<MenuAction>,
    ) {
        let tr = texts(lang);
        ui.menu_button(label, |ui| {
            let file_label = match info.path.as_ref() {
                Some(path) => {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("(unnamed)");
                    if info.dirty {
                        format!("{name} *")
                    } else {
                        name.to_string()
                    }
                }
                None if info.inserted => tr.menu_fdd_in_memory.to_string(),
                None => tr.menu_fdd_empty.to_string(),
            };
            let lbl = ui.add(egui::Label::new(egui::RichText::new(file_label).italics()));
            if let Some(ref path) = info.path {
                lbl.on_hover_text(path.display().to_string());
            }
            ui.separator();

            if ui.button(tr.menu_fdd_open).clicked() {
                actions.push(MenuAction::OpenFloppy(drive));
            }
            if ui
                .add_enabled(info.inserted, egui::Button::new(tr.menu_fdd_eject))
                .clicked()
            {
                actions.push(MenuAction::EjectFloppy(drive));
            }
            ui.separator();

            let mut wp = info.write_protected;
            let resp = ui.add_enabled(
                info.inserted,
                egui::Checkbox::new(&mut wp, tr.menu_fdd_write_protect),
            );
            if resp.changed() {
                actions.push(MenuAction::ToggleWriteProtect {
                    drive,
                    protected: wp,
                });
            }
        });
    }

    fn draw_hdd_menu(
        ui: &mut egui::Ui,
        hdd: &[SasiDriveStatus; 2],
        lang: UiLanguage,
        actions: &mut Vec<MenuAction>,
    ) {
        let tr = texts(lang);
        ui.menu_button(tr.menu_hdd, |ui| {
            for (unit, info) in hdd.iter().enumerate() {
                let detail = fmt_hdd_menu_detail(lang, unit, info);
                let lbl = ui.add(egui::Label::new(egui::RichText::new(detail).italics()));
                if let Some(ref path) = info.path {
                    lbl.on_hover_text(path.display().to_string());
                }
            }
            ui.separator();
            let any_hdd_dirty = hdd.iter().any(|d| d.dirty);
            if ui
                .add_enabled(any_hdd_dirty, egui::Button::new(tr.menu_hdd_flush_changes))
                .clicked()
            {
                actions.push(MenuAction::FlushFloppies);
            }
            if ui.button(tr.menu_hdd_create_blank).clicked() {
                actions.push(MenuAction::OpenCreateDiskDialog);
            }
            if ui.button(tr.menu_hdd_configure).clicked() {
                actions.push(MenuAction::OpenSettings);
            }
        });
    }

    fn draw_drive_led(
        ui: &mut egui::Ui,
        label: &str,
        present: bool,
        activity: DiskActivityKind,
        tooltip: String,
    ) {
        let resp = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.small(format!("{label}:"));
                let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), egui::Sense::hover());
                let (fill, stroke) = match (present, activity) {
                    (_, DiskActivityKind::Write) => (LED_WRITE_FILL, LED_WRITE_STROKE),
                    (_, DiskActivityKind::Read) => (LED_READ_FILL, LED_READ_STROKE),
                    (true, DiskActivityKind::Idle) => {
                        (LED_IDLE_PRESENT_FILL, LED_IDLE_PRESENT_STROKE)
                    }
                    (false, DiskActivityKind::Idle) => {
                        (LED_IDLE_ABSENT_FILL, LED_IDLE_ABSENT_STROKE)
                    }
                };
                ui.painter().rect(
                    rect,
                    2.0,
                    fill,
                    egui::Stroke::new(1.0, stroke),
                    egui::StrokeKind::Inside,
                );
            })
            .response;
        resp.on_hover_text(tooltip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_physical_key_maps_make_break_and_debug_fallback() {
        let map = KeyMapConfig::default_pc98();

        // 'A' -> PC-98 make 0x1D, break 0x9D
        let make =
            translate_physical_key_event(egui::Key::A, Some(egui::Key::A), true, &map, 123, true)
                .unwrap();
        assert_eq!(make.kind, EmuInputKind::Key);
        assert_eq!(make.scan_code, 0x1D);
        assert!(make.pressed);
        assert_eq!(make.timestamp_ms, 123);

        let brk =
            translate_physical_key_event(egui::Key::A, Some(egui::Key::A), false, &map, 125, true)
                .unwrap();
        assert_eq!(brk.kind, EmuInputKind::Key);
        assert_eq!(brk.scan_code, 0x9D);
        assert!(!brk.pressed);

        // Unbound F12 -> Debug2 only when allow_debug_keys == true
        let dbg_on =
            translate_physical_key_event(egui::Key::F12, None, true, &map, 200, true).unwrap();
        assert_eq!(dbg_on.kind, EmuInputKind::Debug2);
        assert!(
            translate_physical_key_event(egui::Key::F12, None, true, &map, 200, false).is_none()
        );
    }

    #[test]
    fn custom_f12_binding_overrides_debug_fallback() {
        let mut map = KeyMapConfig::default_pc98();
        let _ = map.assign_primary("help", egui::Key::F12, false);

        let ev = translate_physical_key_event(egui::Key::F12, None, true, &map, 50, true).unwrap();
        assert_eq!(ev.kind, EmuInputKind::Key);
        assert_eq!(ev.scan_code, 0x3F);
    }

    #[test]
    fn auto_mouse_mode_guards_rdp_absolute_spikes_and_latches_to_delta() {
        let mut console = EguiConsole::new();
        assert_eq!(console.mouse_input_mode, MouseInputMode::Auto);

        // Normal relative raw motion passes through untouched
        let ok = console.resolve_mouse_delta(Vec2::new(6.0, -4.0), Vec2::new(6.0, -4.0));
        assert_eq!(ok, Vec2::new(6.0, -4.0));
        assert!(!console.auto_raw_suppressed);

        // First RDP absolute-coordinate spike falls back immediately to pointer_delta
        let d1 = console.resolve_mouse_delta(Vec2::new(32768.0, 24000.0), Vec2::new(2.0, -1.0));
        assert_eq!(d1, Vec2::new(2.0, -1.0));
        assert!(!console.auto_raw_suppressed);

        // Second consecutive spike latches auto_raw_suppressed so subsequent frames use delta
        let d2 = console.resolve_mouse_delta(Vec2::new(32800.0, 24010.0), Vec2::new(3.0, 1.0));
        assert_eq!(d2, Vec2::new(3.0, 1.0));
        assert!(console.auto_raw_suppressed);

        // Even smaller raw_motion values are ignored once latched until mode is reset
        let d3 = console.resolve_mouse_delta(Vec2::new(50.0, 50.0), Vec2::new(-2.0, 4.0));
        assert_eq!(d3, Vec2::new(-2.0, 4.0));
    }

    #[test]
    fn pointer_delta_and_raw_mouse_modes_behave_distinctly() {
        let mut console = EguiConsole::new();

        console.set_mouse_input_mode(None, MouseInputMode::PointerDelta);
        assert_eq!(
            console.resolve_mouse_delta(Vec2::new(10.0, 10.0), Vec2::new(-3.0, 2.0)),
            Vec2::new(-3.0, 2.0)
        );
        if cfg!(target_os = "macos") {
            assert_eq!(EguiConsole::grab_mode(true, true), egui::CursorGrab::None);
            assert_eq!(
                EguiConsole::grab_mode(true, false),
                egui::CursorGrab::Locked
            );
        } else if cfg!(target_os = "windows") {
            assert_eq!(EguiConsole::grab_mode(true, true), egui::CursorGrab::None);
            assert_eq!(
                EguiConsole::grab_mode(true, false),
                egui::CursorGrab::Confined
            );
        } else {
            assert_eq!(
                EguiConsole::grab_mode(true, true),
                egui::CursorGrab::Confined
            );
            assert_eq!(
                EguiConsole::grab_mode(true, false),
                egui::CursorGrab::Confined
            );
        }

        console.set_mouse_input_mode(None, MouseInputMode::Raw);
        assert_eq!(
            console.resolve_mouse_delta(Vec2::new(400.0, -300.0), Vec2::new(1.0, 1.0)),
            Vec2::new(400.0, -300.0)
        );
    }

    #[test]
    fn subpixel_mouse_accumulator_preserves_fractional_motion() {
        let mut console = EguiConsole::new();
        assert_eq!(console.accumulate_scaled_mouse(0.55, -0.55), (0, 0));
        assert_eq!(console.accumulate_scaled_mouse(0.55, -0.55), (1, -1));
        assert_eq!(console.accumulate_scaled_mouse(0.55, -0.55), (0, 0));
        assert_eq!(console.accumulate_scaled_mouse(0.55, -0.55), (1, -1));
    }

    #[test]
    fn ungrabbed_rdp_spikes_preselect_pointer_delta_before_capture() {
        let mut console = EguiConsole::new();
        assert_eq!(console.mouse_input_mode, MouseInputMode::Auto);
        assert!(!console.auto_raw_suppressed);

        // Normal hover raw motion on a physical desktop does not latch fallback
        assert!(!console.observe_ungrabbed_raw_motion(Vec2::new(8.0, -5.0), Vec2::new(8.0, -5.0)));
        assert!(!console.auto_raw_suppressed);
        assert_eq!(console.raw_anomaly_strikes, 0);

        // Two consecutive RDP MOUSE_MOVE_ABSOLUTE spikes while hovering pre-latch fallback
        assert!(
            !console.observe_ungrabbed_raw_motion(Vec2::new(24388.0, 36985.0), Vec2::new(0.0, 0.0))
        );
        assert!(!console.auto_raw_suppressed);
        assert!(
            console.observe_ungrabbed_raw_motion(Vec2::new(48776.0, 73848.0), Vec2::new(0.0, -1.0))
        );
        assert!(console.auto_raw_suppressed);
        assert!(console.uses_pointer_delta_only());

        // Raw mode does not latch fallback during ungrabbed observation
        console.set_mouse_input_mode(None, MouseInputMode::Raw);
        assert!(
            !console.observe_ungrabbed_raw_motion(Vec2::new(32000.0, 32000.0), Vec2::new(1.0, 0.0))
        );
        assert!(!console.auto_raw_suppressed);
    }

    #[test]
    fn losing_window_focus_releases_mouse_grab_and_restores_cursor() {
        let ctx = egui::Context::default();
        let mut console = EguiConsole::new();

        // Simulate grabbing while window is focused.
        let focused_input = egui::RawInput {
            focused: true,
            ..Default::default()
        };
        let mut first = ctx.run_ui(focused_input, |ui| {
            console.set_grabbed(ui.ctx(), true);
        });
        first.textures_delta.clear();
        assert!(console.grabbed());

        // Next frame: window loses focus (`focused = false` + `WindowFocused(false)`).
        let unfocused_input = egui::RawInput {
            focused: false,
            events: vec![egui::Event::WindowFocused(false)],
            ..Default::default()
        };
        let mut output = ctx.run_ui(unfocused_input, |ui| {
            assert!(EguiConsole::is_window_unfocused_in_ui(ui.ctx()));
            let events = console.collect_events(ui.ctx());
            assert!(events.is_empty());
        });

        assert!(!console.grabbed());
        let cmds = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(cmds.contains(&egui::ViewportCommand::CursorGrab(egui::CursorGrab::None)));
        assert!(cmds.contains(&egui::ViewportCommand::CursorVisible(true)));
        output.textures_delta.clear();
    }
}
