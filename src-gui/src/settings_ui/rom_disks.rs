// SPDX-License-Identifier: GPL-2.0-or-later

use super::{SettingsDialogTarget, SettingsUiState, FDD_DIALOG_EXTENSIONS, HDD_DIALOG_EXTENSIONS};
use crate::color_map::{RESTART_REQUIRED_WARNING, STATUS_ERROR, STATUS_OK};
use crate::config::{ConfigStore, EditableConfig};
use crate::i18n::{fmt_hdd_incompatible, fmt_hdd_ok, texts, UiLanguage};
use eframe::egui;
use qutebee_core::emu_api::HddImage;
use std::path::Path;

const ROM_DIALOG_EXTENSIONS: &[&str] = &["rom", "ROM", "bin", "BIN"];

impl SettingsUiState {
    pub(super) fn draw_rom_disks_tab(
        &mut self,
        ui: &mut egui::Ui,
        config_path: &Path,
        cfg: &mut EditableConfig,
        is_running: bool,
    ) {
        let lang = cfg.ui.language;
        let tr = texts(lang);

        ui.horizontal(|ui| {
            ui.heading(tr.rd_fdd_heading);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr.rd_create_blank_btn).clicked() {
                    self.create_disk_requested = true;
                }
            });
        });
        ui.small(tr.rd_fdd_formats);
        if is_running {
            ui.small(tr.rd_fdd_live_hint);
        }
        ui.add_space(4.0);

        self.draw_fdd_row(
            ui,
            config_path,
            "FDD1 (A:)",
            &mut cfg.machine.pc98.fd0,
            cfg.machine.pc98.fd1.as_deref(),
            &mut cfg.machine.pc98.fd0_write_protect,
            SettingsDialogTarget::Fd0,
            tr.rd_fdd1_dialog_title,
            lang,
        );
        self.draw_fdd_row(
            ui,
            config_path,
            "FDD2 (B:)",
            &mut cfg.machine.pc98.fd1,
            cfg.machine.pc98.fd0.as_deref(),
            &mut cfg.machine.pc98.fd1_write_protect,
            SettingsDialogTarget::Fd1,
            tr.rd_fdd2_dialog_title,
            lang,
        );

        ui.add_space(12.0);
        ui.separator();
        ui.heading(tr.rd_hdd_heading);
        ui.small(tr.rd_hdd_formats);
        if is_running {
            ui.colored_label(RESTART_REQUIRED_WARNING, tr.rd_hdd_restart_warn);
        }
        ui.add_space(4.0);

        self.draw_hdd_row(
            ui,
            config_path,
            0,
            "HDD1 (#0)",
            &mut cfg.machine.pc98.hd0,
            SettingsDialogTarget::Hd0,
            tr.rd_hdd1_dialog_title,
            lang,
        );
        self.draw_hdd_row(
            ui,
            config_path,
            1,
            "HDD2 (#1)",
            &mut cfg.machine.pc98.hd1,
            SettingsDialogTarget::Hd1,
            tr.rd_hdd2_dialog_title,
            lang,
        );

        ui.add_space(12.0);
        ui.separator();
        ui.heading(tr.rd_rom_heading);
        if is_running {
            ui.colored_label(RESTART_REQUIRED_WARNING, tr.rd_rom_restart_warn);
        }
        ui.add_space(4.0);

        self.draw_path_row(
            ui,
            config_path,
            tr.rd_bios_label,
            &mut cfg.machine.pc98.bios_rom,
            None,
            SettingsDialogTarget::BiosRom,
            tr.rd_bios_dialog,
            tr.filter_rom_files,
            ROM_DIALOG_EXTENSIONS,
            true,
            lang,
        );
        self.draw_path_row(
            ui,
            config_path,
            tr.rd_itf_label,
            &mut cfg.machine.pc98.itf_rom,
            None,
            SettingsDialogTarget::ItfRom,
            tr.rd_itf_dialog,
            tr.filter_rom_files,
            ROM_DIALOG_EXTENSIONS,
            true,
            lang,
        );
        self.draw_path_row(
            ui,
            config_path,
            tr.rd_font_label,
            &mut cfg.machine.pc98.font_rom,
            None,
            SettingsDialogTarget::FontRom,
            tr.rd_font_dialog,
            tr.filter_rom_files,
            ROM_DIALOG_EXTENSIONS,
            false,
            lang,
        );
        self.draw_path_row(
            ui,
            config_path,
            tr.rd_sound_rom_label,
            &mut cfg.machine.pc98.sound_rom,
            None,
            SettingsDialogTarget::SoundRom,
            tr.rd_sound_rom_dialog,
            tr.filter_rom_files,
            ROM_DIALOG_EXTENSIONS,
            false,
            lang,
        );
        self.draw_path_row(
            ui,
            config_path,
            tr.rd_sasi_rom_label,
            &mut cfg.machine.pc98.sasi_rom,
            None,
            SettingsDialogTarget::SasiRom,
            tr.rd_sasi_rom_dialog,
            tr.filter_rom_files,
            ROM_DIALOG_EXTENSIONS,
            false,
            lang,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_fdd_row(
        &mut self,
        ui: &mut egui::Ui,
        config_path: &Path,
        label: &str,
        slot: &mut Option<String>,
        other_fdd_slot: Option<&str>,
        write_protect: &mut bool,
        target: SettingsDialogTarget,
        dialog_title: &str,
        lang: UiLanguage,
    ) {
        let tr = texts(lang);
        self.draw_path_row(
            ui,
            config_path,
            label,
            slot,
            other_fdd_slot,
            target,
            dialog_title,
            tr.filter_pc98_floppy,
            FDD_DIALOG_EXTENSIONS,
            false,
            lang,
        );
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.checkbox(write_protect, tr.rd_fdd_wp_checkbox)
                .on_hover_text(tr.rd_fdd_wp_hover);
        });
        ui.add_space(4.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_hdd_row(
        &mut self,
        ui: &mut egui::Ui,
        config_path: &Path,
        unit: usize,
        label: &str,
        slot: &mut Option<String>,
        target: SettingsDialogTarget,
        dialog_title: &str,
        lang: UiLanguage,
    ) {
        let tr = texts(lang);
        self.draw_path_row(
            ui,
            config_path,
            label,
            slot,
            None,
            target,
            dialog_title,
            tr.filter_pc98_hdd,
            HDD_DIALOG_EXTENSIONS,
            false,
            lang,
        );
        if let Some(entry) = slot.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let resolved = ConfigStore::resolve_entry_path(config_path, entry);
            if resolved.is_file() {
                let needs_probe = self.hdd_probe_cache[unit]
                    .as_ref()
                    .is_none_or(|(cached_path, _)| cached_path != &resolved);
                if needs_probe {
                    let res = HddImage::probe(&resolved).map_err(|e| format!("{e}"));
                    self.hdd_probe_cache[unit] = Some((resolved.clone(), res));
                }
                if let Some((_, ref probe_res)) = self.hdd_probe_cache[unit] {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        match probe_res {
                            Ok(geom) => {
                                ui.colored_label(STATUS_OK, fmt_hdd_ok(lang, geom));
                            }
                            Err(err) => {
                                ui.colored_label(STATUS_ERROR, fmt_hdd_incompatible(lang, err));
                            }
                        }
                    });
                }
            } else {
                self.hdd_probe_cache[unit] = None;
            }
        } else {
            self.hdd_probe_cache[unit] = None;
        }
        ui.add_space(4.0);
    }
}
