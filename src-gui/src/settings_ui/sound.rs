// SPDX-License-Identifier: GPL-2.0-or-later

use super::{resolve_entry_dialog_dir, SettingsDialogTarget, SettingsUiState};
use crate::async_dialog::{apply_open_dialog_filters, normalize_dialog_dir};
use crate::color_map::{INACTIVE_HINT_GRAY, RESTART_REQUIRED_WARNING, STATUS_ERROR, STATUS_OK};
use crate::config::{ConfigStore, EditableConfig};
use crate::i18n::{
    fmt_mpu_irq_label, fmt_mpu_port_label, fmt_not_found, fmt_sf2_invalid, fmt_sf2_ok,
    fmt_sound86_irq_label, texts, UiLanguage,
};
use eframe::egui;
use qutebee_core::emu_api::{probe_sf2_file, AudioVolumeConfig};
use qutebee_core::types::{
    normalize_mpu98ii_irq, normalize_mpu98ii_port, PC98_MPU98II_IRQS, PC98_MPU98II_PORTS,
};
use std::path::{Path, PathBuf};

const SOUND86_IRQS: &[u8] = &[3, 10, 12, 13];
const SF2_DIALOG_EXTENSIONS: &[&str] = &["sf2", "SF2"];

impl SettingsUiState {
    pub(super) fn draw_sound_tab(
        &mut self,
        ui: &mut egui::Ui,
        config_path: &Path,
        cfg: &mut EditableConfig,
        is_running: bool,
    ) {
        let lang = cfg.ui.language;
        let tr = texts(lang);

        ui.horizontal(|ui| {
            ui.heading(tr.snd_vol_heading);
            if ui.button(tr.snd_vol_reset).clicked() {
                cfg.machine.pc98.volume = AudioVolumeConfig::default();
            }
        });
        if is_running {
            ui.small(tr.snd_vol_live_hint);
        }
        ui.add_space(4.0);

        egui::Grid::new("volume_balance_grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                Self::draw_volume_row(ui, tr.snd_vol_master, &mut cfg.machine.pc98.volume.master);
                Self::draw_volume_row(ui, tr.snd_vol_opna, &mut cfg.machine.pc98.volume.opna);
                Self::draw_volume_row(ui, tr.snd_vol_pcm86, &mut cfg.machine.pc98.volume.pcm86);
                Self::draw_volume_row(ui, tr.snd_vol_midi, &mut cfg.machine.pc98.volume.midi);
                Self::draw_volume_row(ui, tr.snd_vol_beep, &mut cfg.machine.pc98.volume.beep);
            });

        ui.add_space(12.0);
        ui.separator();
        ui.heading(tr.snd_86_heading);
        if is_running {
            ui.colored_label(RESTART_REQUIRED_WARNING, tr.snd_86_restart_warn);
        }
        ui.add_space(4.0);

        ui.checkbox(&mut cfg.machine.pc98.enable_sound86, tr.snd_86_enable);

        ui.add_enabled_ui(cfg.machine.pc98.enable_sound86, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr.snd_86_irq);
                let current_irq = cfg.machine.pc98.sound86_irq;
                egui::ComboBox::from_id_salt("sound86_irq_combo")
                    .selected_text(fmt_sound86_irq_label(lang, current_irq))
                    .show_ui(ui, |ui| {
                        for &irq in SOUND86_IRQS {
                            ui.selectable_value(
                                &mut cfg.machine.pc98.sound86_irq,
                                irq,
                                fmt_sound86_irq_label(lang, irq),
                            );
                        }
                    });
            });

            ui.checkbox(&mut cfg.machine.pc98.sound86_adpcm, tr.snd_86_adpcm);
        });

        ui.add_space(12.0);
        ui.separator();
        ui.heading(tr.snd_mpu_heading);
        if is_running {
            ui.colored_label(RESTART_REQUIRED_WARNING, tr.snd_mpu_restart_warn);
        }
        ui.add_space(4.0);

        ui.checkbox(&mut cfg.machine.pc98.enable_mpu98ii, tr.snd_mpu_enable);

        cfg.machine.pc98.mpu98ii_port = normalize_mpu98ii_port(cfg.machine.pc98.mpu98ii_port);
        cfg.machine.pc98.mpu98ii_irq = normalize_mpu98ii_irq(cfg.machine.pc98.mpu98ii_irq);

        ui.add_enabled_ui(cfg.machine.pc98.enable_mpu98ii, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr.snd_mpu_port);
                let cur_port = cfg.machine.pc98.mpu98ii_port;
                egui::ComboBox::from_id_salt("mpu98ii_port_combo")
                    .selected_text(fmt_mpu_port_label(lang, cur_port))
                    .show_ui(ui, |ui| {
                        for &port in PC98_MPU98II_PORTS {
                            ui.selectable_value(
                                &mut cfg.machine.pc98.mpu98ii_port,
                                port,
                                fmt_mpu_port_label(lang, port),
                            );
                        }
                    });

                ui.add_space(12.0);
                ui.label(tr.snd_mpu_irq);
                let cur_irq = cfg.machine.pc98.mpu98ii_irq;
                egui::ComboBox::from_id_salt("mpu98ii_irq_combo")
                    .selected_text(fmt_mpu_irq_label(lang, cur_irq))
                    .show_ui(ui, |ui| {
                        for &irq in PC98_MPU98II_IRQS {
                            ui.selectable_value(
                                &mut cfg.machine.pc98.mpu98ii_irq,
                                irq,
                                fmt_mpu_irq_label(lang, irq),
                            );
                        }
                    });
            });

            ui.add_space(4.0);
            self.draw_sf2_row(ui, config_path, &mut cfg.machine.pc98.midi_sf2, lang);
            if cfg.machine.pc98.midi_sf2.is_none() {
                ui.colored_label(INACTIVE_HINT_GRAY, tr.snd_sf2_missing_hint);
            }
        });
    }

    fn draw_sf2_row(
        &mut self,
        ui: &mut egui::Ui,
        config_path: &Path,
        slot: &mut Option<String>,
        lang: UiLanguage,
    ) {
        let tr = texts(lang);
        ui.horizontal(|ui| {
            ui.label(tr.snd_sf2_label);
            match slot.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(entry) => {
                    let resolved = ConfigStore::resolve_entry_path(config_path, entry);
                    if resolved.is_file() {
                        ui.colored_label(STATUS_OK, tr.status_badge_ok);
                    } else {
                        ui.colored_label(STATUS_ERROR, tr.status_badge_missing)
                            .on_hover_text(fmt_not_found(lang, &resolved));
                    }
                }
                None => {
                    ui.small(tr.status_badge_none);
                }
            }
        });

        ui.horizontal(|ui| {
            let mut text = slot.clone().unwrap_or_default();
            let resp = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .desired_width((ui.available_width() - 135.0).max(160.0)),
            );
            if resp.changed() {
                *slot = if text.trim().is_empty() {
                    None
                } else {
                    Some(text.clone())
                };
                self.sf2_probe_cache = None;
            }
            if resp.lost_focus() {
                let trimmed = text.trim();
                *slot = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                };
            }

            if ui
                .add_enabled(
                    !self.pending_dialog.is_open(),
                    egui::Button::new(tr.btn_browse),
                )
                .clicked()
            {
                let mut dialog = apply_open_dialog_filters(
                    rfd::AsyncFileDialog::new().set_title(tr.snd_sf2_dialog),
                    tr.filter_sf2_files,
                    SF2_DIALOG_EXTENSIONS,
                    tr.filter_all_files,
                );
                if let Some(initial_dir) = resolve_sf2_initial_dir(config_path, slot.as_deref()) {
                    dialog = dialog.set_directory(initial_dir);
                }
                self.pending_dialog
                    .start_pick(ui.ctx(), SettingsDialogTarget::MidiSf2, dialog);
            }

            if ui
                .add_enabled(slot.is_some(), egui::Button::new(tr.btn_clear))
                .clicked()
            {
                *slot = None;
                self.sf2_probe_cache = None;
            }
        });

        // Header-only probe (<1 ms even on 400MB SF2 files)
        if let Some(entry) = slot.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let resolved = ConfigStore::resolve_entry_path(config_path, entry);
            if resolved.is_file() {
                let needs_probe = self
                    .sf2_probe_cache
                    .as_ref()
                    .is_none_or(|(cached_path, _)| cached_path != &resolved);
                if needs_probe {
                    let res = probe_sf2_file(&resolved);
                    self.sf2_probe_cache = Some((resolved.clone(), res));
                }
                if let Some((_, ref probe_res)) = self.sf2_probe_cache {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        match probe_res {
                            Ok(meta) => {
                                ui.colored_label(STATUS_OK, fmt_sf2_ok(lang, meta));
                            }
                            Err(err) => {
                                ui.colored_label(STATUS_ERROR, fmt_sf2_invalid(lang, err));
                            }
                        }
                    });
                }
            } else {
                self.sf2_probe_cache = None;
            }
        } else {
            self.sf2_probe_cache = None;
        }
        ui.add_space(4.0);
    }

    fn draw_volume_row(ui: &mut egui::Ui, label: &str, value: &mut f32) {
        ui.label(label);
        let mut pct = (*value * 100.0).round().clamp(0.0, 100.0);
        if ui
            .add(
                egui::Slider::new(&mut pct, 0.0..=100.0)
                    .step_by(1.0)
                    .fixed_decimals(0)
                    .suffix("%"),
            )
            .changed()
        {
            *value = pct / 100.0;
        }
        ui.end_row();
    }
}

fn resolve_sf2_initial_dir(config_path: &Path, slot: Option<&str>) -> Option<PathBuf> {
    let base_dir = ConfigStore::config_base_dir(config_path);
    let default_sf2_dir = base_dir.join("bin98/sound_font2");
    resolve_entry_dialog_dir(config_path, slot)
        .or_else(|| normalize_dialog_dir(&default_sf2_dir))
        .or_else(|| normalize_dialog_dir(&base_dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qutebee_core::types::generate_temp_path_in;
    use std::fs;

    #[test]
    fn sf2_initial_dir_trims_whitespace_and_prefers_slot_then_default_sf2_then_config_dir() {
        let root = generate_temp_path_in(&std::env::temp_dir(), "settings_sf2_dir");
        let custom_dir = root.join("custom_sf2");
        let default_sf2_dir = root.join("bin98/sound_font2");
        fs::create_dir_all(&custom_dir).unwrap();
        let config_path = root.join("config.toml");

        let canon_root = normalize_dialog_dir(&root).unwrap();
        let canon_custom = normalize_dialog_dir(&custom_dir).unwrap();

        // Whitespace-only slot without bin98/sound_font2 falls back to config_base_dir
        // (not config_base_dir's parent).
        assert_eq!(
            resolve_sf2_initial_dir(&config_path, Some("   ")),
            Some(canon_root)
        );

        // Once bin98/sound_font2 exists, empty/whitespace slot prefers it.
        fs::create_dir_all(&default_sf2_dir).unwrap();
        let canon_default_sf2 = normalize_dialog_dir(&default_sf2_dir).unwrap();
        assert_eq!(
            resolve_sf2_initial_dir(&config_path, Some("  ")),
            Some(canon_default_sf2.clone())
        );
        assert_eq!(
            resolve_sf2_initial_dir(&config_path, None),
            Some(canon_default_sf2)
        );

        // Valid configured SF2 slot takes highest priority.
        assert_eq!(
            resolve_sf2_initial_dir(&config_path, Some("./custom_sf2/gm.sf2")),
            Some(canon_custom)
        );

        let _ = fs::remove_dir_all(&root);
    }
}
