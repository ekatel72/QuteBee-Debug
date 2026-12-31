// SPDX-License-Identifier: GPL-2.0-or-later

mod keyboard;
mod rom_disks;
mod sound;
mod switches;
mod system;

use crate::async_dialog::{
    apply_open_dialog_filters, existing_parent_dialog_dir, normalize_dialog_dir, PendingFileDialog,
};
use crate::color_map::{STATUS_ERROR, STATUS_OK};
use crate::config::{ConfigStore, EditableConfig};
use crate::i18n::{
    fmt_keymap_load_failed, fmt_keymap_loaded, fmt_keymap_save_failed, fmt_keymap_saved,
    fmt_not_found, texts, UiLanguage,
};
use crate::keymap::{KeyMapConfig, Pc98KeyCategory};
use eframe::egui;
use qutebee_core::emu_api::{HddGeometry, Sf2Metadata};
use std::path::{Path, PathBuf};

/// PC-98 FDD image extensions.
pub const FDD_DIALOG_EXTENSIONS: &[&str] = &[
    "fdi", "FDI", "d88", "D88", "d98", "D98", "hdm", "HDM", "flp", "FLP", "bin", "BIN", "img",
    "IMG", "nfd", "NFD", "dcu", "DCU", "dcp", "DCP", "dip", "DIP", "fdd", "FDD", "fix", "FIX",
    "fim", "FIM", "tfd", "TFD", "dsk", "DSK", "2hd", "2HD", "hd5", "HD5", "hdb", "HDB",
];
/// SASI / IDE PC-98 HDD image extensions.
pub const HDD_DIALOG_EXTENSIONS: &[&str] = &[
    "hdi", "HDI", "img", "IMG", "nhd", "NHD", "thd", "THD", "vhd", "VHD", "hdd", "HDD",
];
pub const CLOCK_PRESETS_MHZ: &[f64] = &[5.0, 8.0, 10.0, 16.0, 20.0, 40.0, 100.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    System,
    RomDisks,
    Switches,
    Sound,
    Keyboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsDialogTarget {
    BiosRom,
    ItfRom,
    FontRom,
    SoundRom,
    SasiRom,
    Fd0,
    Fd1,
    Hd0,
    Hd1,
    MidiSf2,
    LoadKeymap,
    SaveKeymap,
}

pub struct SettingsUiState {
    pub active_tab: SettingsTab,
    capturing_pc98_id: Option<&'static str>,
    keymap_filter: String,
    keymap_category: Option<Pc98KeyCategory>,
    swap_on_conflict: bool,
    keymap_status: Option<(bool, String)>,
    create_disk_requested: bool,
    hdd_probe_cache: [Option<(PathBuf, std::result::Result<HddGeometry, String>)>; 2],
    sf2_probe_cache: Option<(PathBuf, std::result::Result<Sf2Metadata, String>)>,
    base_keymap_cache: Option<(Option<PathBuf>, KeyMapConfig)>,
    pending_dialog: PendingFileDialog<SettingsDialogTarget>,
}

impl SettingsUiState {
    pub fn reset_transient_state(&mut self) {
        self.capturing_pc98_id = None;
        self.keymap_status = None;
        self.create_disk_requested = false;
        self.hdd_probe_cache = [None, None];
        self.sf2_probe_cache = None;
        self.base_keymap_cache = None;
        self.pending_dialog.clear();
    }

    pub fn take_create_disk_request(&mut self) -> bool {
        std::mem::take(&mut self.create_disk_requested)
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        config_path: &Path,
        cfg: &mut EditableConfig,
        is_running: bool,
    ) {
        let lang = cfg.ui.language;
        let tr = texts(lang);
        self.poll_pending_dialog(ui.ctx(), config_path, cfg, lang);

        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut self.active_tab,
                SettingsTab::RomDisks,
                tr.tab_rom_disks,
            );
            ui.selectable_value(&mut self.active_tab, SettingsTab::System, tr.tab_system);
            ui.selectable_value(&mut self.active_tab, SettingsTab::Sound, tr.tab_sound);
            ui.selectable_value(&mut self.active_tab, SettingsTab::Keyboard, tr.tab_keyboard);
            ui.selectable_value(&mut self.active_tab, SettingsTab::Switches, tr.tab_switches);
        });
        if self.active_tab != SettingsTab::Keyboard {
            self.capturing_pc98_id = None;
        }
        ui.separator();

        let mut scroll = egui::ScrollArea::vertical().id_salt("settings_tab_scroll");
        if is_running {
            let max_h = (ui.available_height() - 80.0).max(140.0);
            scroll = scroll.max_height(max_h);
        }
        scroll.show(ui, |ui| match self.active_tab {
            SettingsTab::RomDisks => self.draw_rom_disks_tab(ui, config_path, cfg, is_running),
            SettingsTab::System => Self::draw_system_tab(ui, cfg, is_running),
            SettingsTab::Sound => self.draw_sound_tab(ui, config_path, cfg, is_running),
            SettingsTab::Keyboard => self.draw_keyboard_tab(ui, config_path, cfg, is_running),
            SettingsTab::Switches => Self::draw_switches_tab(ui, cfg, is_running),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_path_row(
        &mut self,
        ui: &mut egui::Ui,
        config_path: &Path,
        label: &str,
        slot: &mut Option<String>,
        fallback_entry: Option<&str>,
        target: SettingsDialogTarget,
        dialog_title: &str,
        filter_name: &str,
        extensions: &[&str],
        required: bool,
        lang: UiLanguage,
    ) {
        let tr = texts(lang);
        ui.horizontal(|ui| {
            ui.label(label);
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
                None if required => {
                    ui.colored_label(STATUS_ERROR, tr.status_badge_required);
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
                    rfd::AsyncFileDialog::new().set_title(dialog_title),
                    filter_name,
                    extensions,
                    tr.filter_all_files,
                );
                if let Some(initial_dir) =
                    resolve_path_row_initial_dir(config_path, slot.as_deref(), fallback_entry)
                {
                    dialog = dialog.set_directory(initial_dir);
                }
                self.pending_dialog.start_pick(ui.ctx(), target, dialog);
            }

            if ui
                .add_enabled(slot.is_some(), egui::Button::new(tr.btn_clear))
                .clicked()
            {
                *slot = None;
            }
        });
        ui.add_space(4.0);
    }

    pub(super) fn cached_base_keymap(
        &mut self,
        config_path: &Path,
        cfg: &EditableConfig,
    ) -> &KeyMapConfig {
        let resolved = cfg
            .ui
            .keymap_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|entry| ConfigStore::resolve_entry_path(config_path, entry));
        let needs_reload = self
            .base_keymap_cache
            .as_ref()
            .map(|(cached_path, _)| *cached_path != resolved)
            .unwrap_or(true);
        if needs_reload {
            let loaded = cfg.resolve_base_keymap(config_path);
            self.base_keymap_cache = Some((resolved, loaded));
        }
        &self.base_keymap_cache.as_ref().unwrap().1
    }

    fn poll_pending_dialog(
        &mut self,
        ctx: &egui::Context,
        config_path: &Path,
        cfg: &mut EditableConfig,
        lang: UiLanguage,
    ) {
        let Some((target, Some(picked))) = self.pending_dialog.poll(ctx) else {
            return;
        };
        match target {
            SettingsDialogTarget::BiosRom => {
                cfg.machine.pc98.bios_rom =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
            }
            SettingsDialogTarget::ItfRom => {
                cfg.machine.pc98.itf_rom =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
            }
            SettingsDialogTarget::FontRom => {
                cfg.machine.pc98.font_rom =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
            }
            SettingsDialogTarget::SoundRom => {
                cfg.machine.pc98.sound_rom =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
            }
            SettingsDialogTarget::MidiSf2 => {
                cfg.machine.pc98.midi_sf2 =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
                self.sf2_probe_cache = None;
            }
            SettingsDialogTarget::SasiRom => {
                cfg.machine.pc98.sasi_rom =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
            }
            SettingsDialogTarget::Fd0 => {
                cfg.machine.pc98.fd0 =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
            }
            SettingsDialogTarget::Fd1 => {
                cfg.machine.pc98.fd1 =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
            }
            SettingsDialogTarget::Hd0 => {
                cfg.machine.pc98.hd0 =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
                self.hdd_probe_cache[0] = None;
            }
            SettingsDialogTarget::Hd1 => {
                cfg.machine.pc98.hd1 =
                    Some(ConfigStore::path_to_config_string(config_path, &picked));
                self.hdd_probe_cache[1] = None;
            }
            SettingsDialogTarget::LoadKeymap => match KeyMapConfig::load_from_file(&picked) {
                Ok(loaded) => {
                    let rel = ConfigStore::path_to_config_string(config_path, &picked);
                    cfg.ui.keymap_file = Some(rel.clone());
                    cfg.ui.keymap.clear();
                    self.base_keymap_cache = Some((Some(picked), loaded));
                    self.keymap_status = Some((false, fmt_keymap_loaded(lang, &rel)));
                }
                Err(err) => {
                    self.keymap_status = Some((true, fmt_keymap_load_failed(lang, &err)));
                }
            },
            SettingsDialogTarget::SaveKeymap => {
                let effective = cfg.effective_keymap(config_path);
                match effective.save_to_file(&picked) {
                    Ok(()) => {
                        let rel = ConfigStore::path_to_config_string(config_path, &picked);
                        cfg.ui.keymap_file = Some(rel.clone());
                        cfg.ui.keymap.clear();
                        self.base_keymap_cache = Some((Some(picked), effective));
                        self.keymap_status = Some((false, fmt_keymap_saved(lang, &rel)));
                    }
                    Err(err) => {
                        self.keymap_status = Some((true, fmt_keymap_save_failed(lang, &err)));
                    }
                }
            }
        }
    }
}

impl Default for SettingsUiState {
    fn default() -> Self {
        Self {
            active_tab: SettingsTab::RomDisks,
            capturing_pc98_id: None,
            keymap_filter: String::new(),
            keymap_category: None,
            swap_on_conflict: true,
            keymap_status: None,
            create_disk_requested: false,
            hdd_probe_cache: [None, None],
            sf2_probe_cache: None,
            base_keymap_cache: None,
            pending_dialog: PendingFileDialog::new(),
        }
    }
}

pub(super) fn resolve_entry_dialog_dir(config_path: &Path, entry: Option<&str>) -> Option<PathBuf> {
    let trimmed = entry.map(str::trim).filter(|s| !s.is_empty())?;
    let resolved = ConfigStore::resolve_entry_path(config_path, trimmed);
    existing_parent_dialog_dir(&resolved)
}

fn resolve_path_row_initial_dir(
    config_path: &Path,
    slot: Option<&str>,
    fallback_entry: Option<&str>,
) -> Option<PathBuf> {
    resolve_entry_dialog_dir(config_path, slot)
        .or_else(|| resolve_entry_dialog_dir(config_path, fallback_entry))
        .or_else(|| normalize_dialog_dir(&ConfigStore::config_base_dir(config_path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qutebee_core::types::generate_temp_path_in;
    use std::fs;

    #[test]
    fn path_row_initial_dir_falls_back_to_other_fdd_before_config_dir() {
        let root = generate_temp_path_in(&std::env::temp_dir(), "settings_fdd_dir");
        let dir_a = root.join("disks_a");
        let dir_b = root.join("disks_b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        let config_path = root.join("config.toml");
        let fd0_rel = "./disks_a/disk1.fdi";
        let fd1_abs = dir_b.join("disk2.fdi").to_string_lossy().into_owned();

        let canon_root = normalize_dialog_dir(&root).unwrap();
        let canon_a = normalize_dialog_dir(&dir_a).unwrap();
        let canon_b = normalize_dialog_dir(&dir_b).unwrap();

        // FDD1 set, FDD2 empty -> browsing FDD2 opens FDD1's directory.
        assert_eq!(
            resolve_path_row_initial_dir(&config_path, None, Some(fd0_rel)),
            Some(canon_a.clone())
        );

        // FDD2 set, FDD1 empty/whitespace -> browsing FDD1 opens FDD2's directory.
        assert_eq!(
            resolve_path_row_initial_dir(&config_path, Some("   "), Some(&fd1_abs)),
            Some(canon_b.clone())
        );

        // Both set -> each drive keeps its own directory.
        assert_eq!(
            resolve_path_row_initial_dir(&config_path, Some(fd0_rel), Some(&fd1_abs)),
            Some(canon_a.clone())
        );
        assert_eq!(
            resolve_path_row_initial_dir(&config_path, Some(&fd1_abs), Some(fd0_rel)),
            Some(canon_b.clone())
        );

        // Own slot points to nonexistent directory -> falls back to other drive's directory.
        assert_eq!(
            resolve_path_row_initial_dir(
                &config_path,
                Some("./missing_dir/ghost.fdi"),
                Some(fd0_rel),
            ),
            Some(canon_a)
        );

        // Neither drive set -> falls back to config base directory.
        assert_eq!(
            resolve_path_row_initial_dir(&config_path, None, None),
            Some(canon_root)
        );

        let _ = fs::remove_dir_all(&root);
    }
}
