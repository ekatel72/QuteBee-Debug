// SPDX-License-Identifier: GPL-2.0-or-later

use super::{SettingsUiState, CLOCK_PRESETS_MHZ};
use crate::color_map::{INACTIVE_HINT_GRAY, RESTART_REQUIRED_WARNING};
use crate::config::{EditableConfig, MouseInputMode};
use crate::i18n::{
    fmt_effective_ext_ram, fmt_machine_arch, fmt_mouse_input_mode, texts, UiLanguage,
};
use eframe::egui;
use qutebee_core::emu_api::CpuModel;
use qutebee_core::types::{
    format_ext_mem_label, normalize_ext_mem_kb, PC98_CLOCK_MAX_MHZ, PC98_CLOCK_MIN_MHZ,
    PC98_EXT_MEM_14M_KB, PC98_EXT_MEM_MAX_KB, PC98_EXT_MEM_PRESETS_KB,
};

impl SettingsUiState {
    pub(super) fn draw_system_tab(ui: &mut egui::Ui, cfg: &mut EditableConfig, is_running: bool) {
        let lang = cfg.ui.language;
        let tr = texts(lang);

        ui.heading(tr.sys_cpu_heading);
        if is_running {
            ui.colored_label(RESTART_REQUIRED_WARNING, tr.sys_cpu_restart_warn);
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut cfg.machine.pc98.cpu, CpuModel::V30, tr.sys_cpu_v30);
            ui.radio_value(&mut cfg.machine.pc98.cpu, CpuModel::I286, tr.sys_cpu_i286);
        });
        ui.small(tr.sys_cpu_port_hint);

        ui.add_space(12.0);
        ui.separator();
        ui.heading(tr.sys_ext_mem_heading);
        let is_i286 = cfg.machine.pc98.cpu == CpuModel::I286;
        if is_running {
            ui.colored_label(RESTART_REQUIRED_WARNING, tr.sys_ext_mem_restart_warn);
        }
        if !is_i286 {
            ui.colored_label(INACTIVE_HINT_GRAY, tr.sys_ext_mem_i286_only);
        }
        ui.add_space(4.0);

        cfg.machine.pc98.ext_mem_kb = normalize_ext_mem_kb(cfg.machine.pc98.ext_mem_kb);
        ui.add_enabled_ui(is_i286, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr.sys_ext_mem_capacity);
                for &preset_kb in PC98_EXT_MEM_PRESETS_KB {
                    let selected = cfg.machine.pc98.ext_mem_kb == preset_kb;
                    let btn = egui::Button::new(format_ext_mem_label(preset_kb)).selected(selected);
                    if ui.add(btn).clicked() {
                        cfg.machine.pc98.ext_mem_kb = preset_kb;
                    }
                }
            });
            ui.add_space(4.0);
            ui.checkbox(&mut cfg.machine.pc98.mem_hole_15m, tr.sys_ext_mem_hole_15m);
        });
        let effective_kb = if !is_i286 {
            0
        } else if cfg.machine.pc98.mem_hole_15m {
            cfg.machine.pc98.ext_mem_kb.min(PC98_EXT_MEM_14M_KB)
        } else {
            cfg.machine.pc98.ext_mem_kb.min(PC98_EXT_MEM_MAX_KB)
        };
        ui.small(fmt_effective_ext_ram(lang, effective_kb));

        ui.add_space(12.0);
        ui.separator();
        ui.heading(tr.sys_clock_heading);
        if is_running {
            ui.small(tr.sys_clock_live_hint);
        } else {
            ui.small(tr.sys_clock_range_hint);
        }
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.label(tr.sys_clock_target);
            let mut clk = cfg
                .machine
                .clock_mhz
                .clamp(PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ);
            let slider = egui::Slider::new(&mut clk, PC98_CLOCK_MIN_MHZ..=PC98_CLOCK_MAX_MHZ)
                .logarithmic(true)
                .fixed_decimals(1)
                .suffix(" MHz");
            if ui.add(slider).changed() {
                clk = (clk * 10.0).round() / 10.0;
            }
            cfg.machine.clock_mhz = clk.clamp(PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ);
        });

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr.sys_clock_presets);
            for &preset in CLOCK_PRESETS_MHZ {
                let selected = (cfg.machine.clock_mhz - preset).abs() < 0.05;
                let btn = egui::Button::new(format!("{preset:.0} MHz")).selected(selected);
                if ui.add(btn).clicked() {
                    cfg.machine.clock_mhz = preset;
                }
            }
        });

        ui.add_space(12.0);
        ui.separator();
        ui.heading(tr.sys_timing_heading);
        ui.checkbox(
            &mut cfg.machine.pc98.io_wait_enabled,
            tr.sys_io_wait_checkbox,
        );
        ui.small(tr.sys_io_wait_hint);
        ui.add_space(4.0);
        ui.checkbox(
            &mut cfg.machine.pc98.pit_clock_8mhz,
            tr.sys_pit_8mhz_checkbox,
        );

        ui.add_space(12.0);
        ui.separator();
        ui.heading(tr.sys_ui_heading);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(tr.sys_mouse_sens_label);
            let mut sens = cfg.ui.mouse_sensitivity.clamp(0.1, 3.0);
            if ui
                .add(
                    egui::Slider::new(&mut sens, 0.1..=3.0)
                        .step_by(0.05)
                        .fixed_decimals(2),
                )
                .changed()
            {
                cfg.ui.mouse_sensitivity = (sens * 100.0).round() / 100.0;
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr.sys_mouse_mode_label);
            for mode in MouseInputMode::ALL {
                ui.selectable_value(
                    &mut cfg.ui.mouse_input_mode,
                    mode,
                    fmt_mouse_input_mode(lang, mode, false),
                );
            }
        });
        ui.small(tr.sys_mouse_mode_hint);

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr.sys_language_label);
            ui.selectable_value(
                &mut cfg.ui.language,
                UiLanguage::Eng,
                UiLanguage::Eng.display_name(),
            );
            ui.selectable_value(
                &mut cfg.ui.language,
                UiLanguage::Jpn,
                UiLanguage::Jpn.display_name(),
            );
        });
        ui.small(tr.sys_language_hint);

        ui.add_space(12.0);
        ui.separator();
        ui.small(fmt_machine_arch(lang, cfg.machine.pc98.cpu, effective_kb));
    }
}
