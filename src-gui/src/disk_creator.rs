// SPDX-License-Identifier: GPL-2.0-or-later

use crate::async_dialog::{apply_save_dialog_filters, normalize_dialog_dir, PendingFileDialog};
use crate::color_map::{RESTART_REQUIRED_WARNING, STATUS_ERROR, STATUS_OK};
use crate::i18n::{
    fmt_disk_create_failed, fmt_disk_created, fmt_disk_fill_label, fmt_disk_geometry,
    fmt_disk_kind_label, fmt_disk_save_dialog_title, texts, UiLanguage,
};
use eframe::egui;
use qutebee_core::emu_api::{create_raw_disk_image, DiskImageKind, DiskInitFill};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiskMediaCategory {
    Floppy,
    SasiHdd,
    IdeHdd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostCreateMount {
    None,
    Fdd(usize), // 0 = FDD1 (A:), 1 = FDD2 (B:)
    Hdd(usize), // 0 = HDD1 (#0), 1 = HDD2 (#1)
}

#[derive(Debug, Clone)]
pub struct CreatedDiskOutcome {
    pub path: PathBuf,
    pub kind: DiskImageKind,
    pub mount: PostCreateMount,
}

pub struct DiskCreatorDialog {
    open: bool,
    category: DiskMediaCategory,
    selected_fdd: DiskImageKind,
    selected_hdd: DiskImageKind,
    selected_ide_hdd: DiskImageKind,
    fill: DiskInitFill,
    mount_fdd: Option<usize>,
    mount_hdd: Option<usize>,
    status_msg: Option<(bool, String)>, // (is_error, text)
    pending_save: PendingFileDialog<(DiskImageKind, DiskInitFill, PostCreateMount)>,
}

impl DiskCreatorDialog {
    pub fn new() -> Self {
        Self {
            open: false,
            category: DiskMediaCategory::Floppy,
            selected_fdd: DiskImageKind::Floppy2Hd125,
            selected_hdd: DiskImageKind::SasiHdd40Mb,
            selected_ide_hdd: DiskImageKind::IdeHdd128Mb,
            fill: DiskInitFill::FormatE5,
            mount_fdd: Some(0),
            mount_hdd: Some(0),
            status_msg: None,
            pending_save: PendingFileDialog::new(),
        }
    }

    pub fn open_dialog(&mut self) {
        self.open = true;
        self.status_msg = None;
    }

    pub fn is_open(&self) -> bool {
        self.open || self.pending_save.is_open()
    }

    pub fn clear_pending(&mut self) {
        self.pending_save.clear();
    }

    /// Draws the disk creation window and returns `Some(CreatedDiskOutcome)` when a new
    /// image has been created on disk.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        default_dir: &Path,
        is_running: bool,
        lang: UiLanguage,
    ) -> Option<CreatedDiskOutcome> {
        let tr = texts(lang);
        let mut outcome = None;
        if let Some(((kind, fill, mount), Some(raw_path))) = self.pending_save.poll(ctx) {
            let final_path = Self::ensure_img_extension(raw_path);
            match create_raw_disk_image(&final_path, kind, fill) {
                Ok(()) => {
                    log::info!(
                        "Created blank {} raw image: {}",
                        kind.label(),
                        final_path.display()
                    );
                    self.status_msg = Some((false, fmt_disk_created(lang, &final_path)));
                    self.open = false;
                    outcome = Some(CreatedDiskOutcome {
                        path: final_path,
                        kind,
                        mount,
                    });
                }
                Err(err) => {
                    log::error!("Failed to create disk image: {err:#}");
                    self.status_msg = Some((true, fmt_disk_create_failed(lang, &err)));
                }
            }
        }

        if !self.open {
            return outcome;
        }

        let mut window_open = self.open;
        let mut close_clicked = false;

        egui::Window::new(tr.dc_window_title)
            .id(egui::Id::unique("disk_creator_window"))
            .open(&mut window_open)
            .resizable(false)
            .collapsible(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                ui.label(tr.dc_intro);
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.category,
                        DiskMediaCategory::Floppy,
                        tr.dc_tab_fdd,
                    );
                    ui.selectable_value(
                        &mut self.category,
                        DiskMediaCategory::SasiHdd,
                        tr.dc_tab_sasi,
                    );
                    ui.selectable_value(
                        &mut self.category,
                        DiskMediaCategory::IdeHdd,
                        tr.dc_tab_ide,
                    );
                });
                ui.separator();

                match self.category {
                    DiskMediaCategory::Floppy => {
                        ui.label(tr.dc_fdd_preset_label);
                        for &preset in DiskImageKind::FLOPPY_PRESETS {
                            ui.radio_value(
                                &mut self.selected_fdd,
                                preset,
                                fmt_disk_kind_label(lang, preset),
                            );
                        }
                        ui.add_space(4.0);
                        ui.small(fmt_disk_geometry(lang, self.selected_fdd));
                        ui.add_space(8.0);
                        ui.label(tr.dc_after_creation);
                        ui.horizontal_wrapped(|ui| {
                            ui.radio_value(&mut self.mount_fdd, None, tr.dc_do_not_mount);
                            ui.radio_value(&mut self.mount_fdd, Some(0), tr.dc_mount_fdd1);
                            ui.radio_value(&mut self.mount_fdd, Some(1), tr.dc_mount_fdd2);
                        });
                    }
                    DiskMediaCategory::SasiHdd => {
                        ui.label(tr.dc_sasi_preset_label);
                        for &preset in DiskImageKind::SASI_HDD_PRESETS {
                            ui.radio_value(
                                &mut self.selected_hdd,
                                preset,
                                fmt_disk_kind_label(lang, preset),
                            );
                        }
                        ui.add_space(4.0);
                        ui.small(fmt_disk_geometry(lang, self.selected_hdd));
                        ui.small(tr.dc_sasi_over40_note);
                        ui.add_space(8.0);
                        ui.label(tr.dc_after_creation);
                        ui.horizontal_wrapped(|ui| {
                            ui.radio_value(&mut self.mount_hdd, None, tr.dc_do_not_assign);
                            ui.radio_value(&mut self.mount_hdd, Some(0), tr.dc_assign_hdd1);
                            ui.radio_value(&mut self.mount_hdd, Some(1), tr.dc_assign_hdd2);
                        });
                        if is_running && self.mount_hdd.is_some() {
                            ui.colored_label(RESTART_REQUIRED_WARNING, tr.dc_hdd_restart_warn);
                        }
                    }
                    DiskMediaCategory::IdeHdd => {
                        ui.label(tr.dc_ide_preset_label);
                        for &preset in DiskImageKind::IDE_HDD_PRESETS {
                            ui.radio_value(
                                &mut self.selected_ide_hdd,
                                preset,
                                fmt_disk_kind_label(lang, preset),
                            );
                        }
                        ui.add_space(4.0);
                        ui.small(fmt_disk_geometry(lang, self.selected_ide_hdd));
                        ui.small(tr.dc_ide_zero_tip);
                        ui.add_space(8.0);
                        ui.label(tr.dc_after_creation);
                        ui.horizontal_wrapped(|ui| {
                            ui.radio_value(&mut self.mount_hdd, None, tr.dc_do_not_assign);
                            ui.radio_value(&mut self.mount_hdd, Some(0), tr.dc_assign_hdd1);
                            ui.radio_value(&mut self.mount_hdd, Some(1), tr.dc_assign_hdd2);
                        });
                        if is_running && self.mount_hdd.is_some() {
                            ui.colored_label(RESTART_REQUIRED_WARNING, tr.dc_hdd_restart_warn);
                        }
                    }
                }

                ui.add_space(8.0);
                ui.separator();
                ui.label(tr.dc_initial_fill_label);
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(
                        &mut self.fill,
                        DiskInitFill::FormatE5,
                        fmt_disk_fill_label(lang, DiskInitFill::FormatE5),
                    );
                    ui.radio_value(
                        &mut self.fill,
                        DiskInitFill::Zero,
                        fmt_disk_fill_label(lang, DiskInitFill::Zero),
                    );
                });

                if let Some((is_err, ref msg)) = self.status_msg {
                    ui.add_space(6.0);
                    let color = if is_err { STATUS_ERROR } else { STATUS_OK };
                    ui.colored_label(color, msg);
                }

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let create_btn =
                        egui::Button::new(egui::RichText::new(tr.dc_btn_create_save).strong());
                    if ui
                        .add_enabled(!self.pending_save.is_open(), create_btn)
                        .clicked()
                    {
                        let kind = self.current_kind();
                        let mount = self.current_mount();
                        let mut dialog = apply_save_dialog_filters(
                            rfd::AsyncFileDialog::new()
                                .set_title(fmt_disk_save_dialog_title(lang, kind))
                                .set_file_name(kind.default_filename()),
                            tr.filter_raw_disk_img,
                            &["img", "IMG"],
                            None,
                        );
                        if let Some(dir) = normalize_dialog_dir(default_dir) {
                            dialog = dialog.set_directory(dir);
                        }
                        self.pending_save
                            .start_save(ctx, (kind, self.fill, mount), dialog);
                    }
                    if ui.button(tr.btn_cancel).clicked() {
                        close_clicked = true;
                    }
                });
            });

        self.open = window_open && !close_clicked;
        outcome
    }

    fn current_kind(&self) -> DiskImageKind {
        match self.category {
            DiskMediaCategory::Floppy => self.selected_fdd,
            DiskMediaCategory::SasiHdd => self.selected_hdd,
            DiskMediaCategory::IdeHdd => self.selected_ide_hdd,
        }
    }

    fn current_mount(&self) -> PostCreateMount {
        match self.category {
            DiskMediaCategory::Floppy => self
                .mount_fdd
                .map(PostCreateMount::Fdd)
                .unwrap_or(PostCreateMount::None),
            DiskMediaCategory::SasiHdd | DiskMediaCategory::IdeHdd => self
                .mount_hdd
                .map(PostCreateMount::Hdd)
                .unwrap_or(PostCreateMount::None),
        }
    }

    fn ensure_img_extension(path: PathBuf) -> PathBuf {
        let has_img_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("img"));
        if has_img_ext {
            path
        } else {
            let mut os = path.into_os_string();
            os.push(".img");
            PathBuf::from(os)
        }
    }
}

impl Default for DiskCreatorDialog {
    fn default() -> Self {
        Self::new()
    }
}
