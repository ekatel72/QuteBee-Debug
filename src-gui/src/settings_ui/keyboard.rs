// SPDX-License-Identifier: GPL-2.0-or-later

use super::{SettingsDialogTarget, SettingsUiState};
use crate::async_dialog::{
    apply_open_dialog_filters, apply_save_dialog_filters, normalize_dialog_dir,
};
use crate::color_map::{
    CAPTURE_PROMPT_AMBER, CUSTOM_BINDING_BLUE, DUPLICATE_KEYMAP_WARNING, STATUS_ERROR, STATUS_OK,
};
use crate::config::{ConfigStore, EditableConfig};
use crate::i18n::{
    fmt_key_assign_outcome, fmt_key_category, fmt_keymap_cleared, fmt_keymap_duplicates,
    fmt_keymap_reset, fmt_not_found, texts,
};
use crate::keymap::{KeyMapConfig, Pc98KeyCategory, PC98_KEY_CATALOG};
use eframe::egui;
use std::path::Path;

const KEYMAP_DIALOG_EXTENSIONS: &[&str] = &["toml", "TOML"];

impl SettingsUiState {
    pub(super) fn draw_keyboard_tab(
        &mut self,
        ui: &mut egui::Ui,
        config_path: &Path,
        cfg: &mut EditableConfig,
        is_running: bool,
    ) {
        let lang = cfg.ui.language;
        let tr = texts(lang);

        ui.heading(tr.kbd_heading);
        if is_running {
            ui.small(tr.kbd_live_hint);
        }
        ui.add_space(4.0);

        ui.checkbox(
            &mut cfg.ui.soft_keyboard_physical_input,
            tr.kbd_soft_phys_checkbox,
        )
        .on_hover_text(tr.kbd_soft_phys_hover);
        ui.add_space(6.0);
        ui.separator();

        let base_map = self.cached_base_keymap(config_path, cfg).clone();
        let default_map = KeyMapConfig::default_pc98();
        let mut effective = base_map.clone();
        effective.apply_overrides(&cfg.ui.keymap);
        let mut effective_changed = false;

        ui.horizontal_wrapped(|ui| {
            ui.label(tr.kbd_file_label);
            match cfg
                .ui
                .keymap_file
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(entry) => {
                    let resolved = ConfigStore::resolve_entry_path(config_path, entry);
                    ui.monospace(entry);
                    if resolved.is_file() {
                        ui.colored_label(STATUS_OK, tr.status_badge_ok);
                    } else {
                        ui.colored_label(STATUS_ERROR, tr.status_badge_missing)
                            .on_hover_text(fmt_not_found(lang, &resolved));
                    }
                }
                None => {
                    ui.small(tr.kbd_builtin_default);
                }
            }
        });

        ui.horizontal_wrapped(|ui| {
            let dialog_busy = self.pending_dialog.is_open();
            if ui
                .add_enabled(!dialog_busy, egui::Button::new(tr.kbd_load_btn))
                .clicked()
            {
                self.capturing_pc98_id = None;
                let mut dialog = apply_open_dialog_filters(
                    rfd::AsyncFileDialog::new().set_title(tr.kbd_load_dialog),
                    tr.filter_keymap_toml,
                    KEYMAP_DIALOG_EXTENSIONS,
                    tr.filter_all_files,
                );
                if let Some(dir) = normalize_dialog_dir(&ConfigStore::config_base_dir(config_path))
                {
                    dialog = dialog.set_directory(dir);
                }
                self.pending_dialog
                    .start_pick(ui.ctx(), SettingsDialogTarget::LoadKeymap, dialog);
            }

            if ui
                .add_enabled(!dialog_busy, egui::Button::new(tr.kbd_save_btn))
                .clicked()
            {
                self.capturing_pc98_id = None;
                let mut dialog = apply_save_dialog_filters(
                    rfd::AsyncFileDialog::new()
                        .set_title(tr.kbd_save_dialog)
                        .set_file_name("keymap.toml"),
                    tr.filter_keymap_toml,
                    KEYMAP_DIALOG_EXTENSIONS,
                    Some(tr.filter_all_files),
                );
                if let Some(dir) = normalize_dialog_dir(&ConfigStore::config_base_dir(config_path))
                {
                    dialog = dialog.set_directory(dir);
                }
                self.pending_dialog
                    .start_save(ui.ctx(), SettingsDialogTarget::SaveKeymap, dialog);
            }

            if ui
                .add_enabled(
                    cfg.ui.keymap_file.is_some(),
                    egui::Button::new(tr.kbd_detach_btn),
                )
                .on_hover_text(tr.kbd_detach_hover)
                .clicked()
            {
                self.capturing_pc98_id = None;
                cfg.ui.keymap_file = None;
                cfg.ui.keymap = effective.diff_against(&default_map);
                self.keymap_status = Some((false, tr.kbd_detached_msg.into()));
            }

            if ui.button(tr.kbd_reset_all_btn).clicked() {
                self.capturing_pc98_id = None;
                cfg.ui.keymap_file = None;
                cfg.ui.keymap.clear();
                effective = KeyMapConfig::default_pc98();
                self.keymap_status = Some((false, tr.kbd_restored_default_msg.into()));
            }
        });

        if let Some((is_err, ref msg)) = self.keymap_status {
            let color = if is_err { STATUS_ERROR } else { STATUS_OK };
            ui.colored_label(color, msg);
        }

        let conflicts = effective.find_conflicts();
        if !conflicts.is_empty() {
            ui.add_space(4.0);
            let details = conflicts
                .iter()
                .map(|(hk, owners)| format!("{hk} -> [{}]", owners.join(", ")))
                .collect::<Vec<_>>()
                .join("; ");
            ui.colored_label(
                DUPLICATE_KEYMAP_WARNING,
                fmt_keymap_duplicates(lang, &details),
            );
        }

        if let Some(target_id) = self.capturing_pc98_id {
            let captured_key = ui.ctx().input(|i| {
                i.events.iter().find_map(|ev| match ev {
                    egui::Event::Key {
                        key,
                        physical_key,
                        pressed: true,
                        repeat: false,
                        ..
                    } => Some(physical_key.unwrap_or(*key)),
                    _ => None,
                })
            });
            if let Some(host_key) = captured_key {
                let outcome =
                    effective.assign_primary_outcome(target_id, host_key, self.swap_on_conflict);
                self.capturing_pc98_id = None;
                self.keymap_status = Some((false, fmt_key_assign_outcome(lang, &outcome)));
                effective_changed = true;
            }
        }

        ui.add_space(6.0);
        ui.separator();

        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.keymap_category, None, tr.kbd_cat_all);
            for cat in [
                Pc98KeyCategory::Main,
                Pc98KeyCategory::Function,
                Pc98KeyCategory::EditCursor,
                Pc98KeyCategory::Tenkey,
                Pc98KeyCategory::Modifier,
            ] {
                ui.selectable_value(
                    &mut self.keymap_category,
                    Some(cat),
                    fmt_key_category(lang, cat),
                );
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.label(tr.kbd_search_label);
            ui.add(
                egui::TextEdit::singleline(&mut self.keymap_filter)
                    .hint_text(tr.kbd_search_hint)
                    .desired_width(180.0),
            );
            ui.checkbox(&mut self.swap_on_conflict, tr.kbd_swap_on_conflict)
                .on_hover_text(tr.kbd_swap_on_conflict_hover);
        });
        ui.add_space(4.0);

        let filter_lc = self.keymap_filter.trim().to_ascii_lowercase();

        egui::Grid::new("keymap_editor_grid")
            .num_columns(4)
            .striped(true)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.strong(tr.kbd_col_pc98_key);
                ui.strong(tr.kbd_col_scan);
                ui.strong(tr.kbd_col_host_keys);
                ui.strong(tr.kbd_col_actions);
                ui.end_row();

                for def in PC98_KEY_CATALOG {
                    if let Some(cat) = self.keymap_category {
                        if def.category != cat {
                            continue;
                        }
                    }

                    let bound = effective.host_keys_for(def.id);
                    let has_binding = !bound.is_empty();
                    let bound_text = if !has_binding {
                        tr.kbd_unassigned.to_string()
                    } else {
                        bound.join(", ")
                    };

                    if !filter_lc.is_empty() {
                        let matches = def.label.to_ascii_lowercase().contains(&filter_lc)
                            || def.id.to_ascii_lowercase().contains(&filter_lc)
                            || bound_text.to_ascii_lowercase().contains(&filter_lc);
                        if !matches {
                            continue;
                        }
                    }

                    let is_custom = bound != default_map.host_keys_for(def.id);
                    let is_capturing = self.capturing_pc98_id == Some(def.id);

                    if is_custom {
                        ui.colored_label(CUSTOM_BINDING_BLUE, def.label);
                    } else {
                        ui.label(def.label);
                    }
                    ui.monospace(format!("0x{:02X}", def.scan_code));

                    if is_capturing {
                        ui.colored_label(CAPTURE_PROMPT_AMBER, tr.kbd_press_any_key);
                    } else if has_binding {
                        ui.monospace(&bound_text);
                    } else {
                        ui.small(&bound_text);
                    }

                    ui.horizontal(|ui| {
                        if is_capturing {
                            if ui.small_button(tr.btn_cancel).clicked() {
                                self.capturing_pc98_id = None;
                            }
                        } else if ui.small_button(tr.kbd_btn_assign).clicked() {
                            self.capturing_pc98_id = Some(def.id);
                        }
                        if ui
                            .add_enabled(has_binding, egui::Button::new(tr.btn_clear).small())
                            .clicked()
                        {
                            self.capturing_pc98_id = None;
                            effective.clear_binding(def.id);
                            self.keymap_status = Some((false, fmt_keymap_cleared(lang, def.label)));
                            effective_changed = true;
                        }
                        if ui
                            .add_enabled(is_custom, egui::Button::new(tr.btn_reset).small())
                            .clicked()
                        {
                            self.capturing_pc98_id = None;
                            effective.reset_key(def.id);
                            self.keymap_status = Some((false, fmt_keymap_reset(lang, def.label)));
                            effective_changed = true;
                        }
                    });
                    ui.end_row();
                }
            });

        if effective_changed {
            cfg.ui.keymap = effective.diff_against(&base_map);
        }
    }
}
