// SPDX-License-Identifier: GPL-2.0-or-later

use super::SettingsUiState;
use crate::config::EditableConfig;
use crate::i18n::texts;
use eframe::egui;
use qutebee_core::emu_api::{PC98_DEFAULT_DIPSW, PC98_DEFAULT_MEMSW};

const MEMSW_TITLES: [&str; 8] = [
    "MSW1 (A3FE2)",
    "MSW2 (A3FE6)",
    "MSW3 (A3FEA)",
    "MSW4 (A3FEE)",
    "MSW5 (A3FF2)",
    "MSW6 (A3FF6)",
    "MSW7 (A3FFA)",
    "MSW8 (A3FFE)",
];

impl SettingsUiState {
    pub(super) fn draw_switches_tab(ui: &mut egui::Ui, cfg: &mut EditableConfig, is_running: bool) {
        let tr = texts(cfg.ui.language);

        ui.horizontal(|ui| {
            ui.heading(tr.sw_dip_heading);
            if ui.button(tr.sw_reset_vx21).clicked() {
                cfg.machine.pc98.dipsw = PC98_DEFAULT_DIPSW;
            }
        });
        if is_running {
            ui.small(tr.sw_dip_boot_note);
        }
        ui.add_space(4.0);

        let dip_groups: [(&str, usize, &[&str; 8]); 3] = [
            ("SW1", 0, &tr.dipsw1_bits),
            ("SW2", 1, &tr.dipsw2_bits),
            ("SW3", 2, &tr.dipsw3_bits),
        ];

        for (name, idx, labels) in dip_groups {
            let val = &mut cfg.machine.pc98.dipsw[idx];
            egui::CollapsingHeader::new(format!("{name}  [0x{:02X}]", *val))
                .id_salt(name)
                .default_open(idx == 0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(tr.sw_hex_value);
                        ui.add(
                            egui::DragValue::new(val)
                                .range(0..=0xFF)
                                .prefix("0x")
                                .hexadecimal(2, false, true),
                        );
                        ui.small(format!("{} {:08b}", tr.sw_binary_prefix, *val));
                    });
                    ui.add_space(2.0);
                    for (bit, desc) in labels.iter().enumerate() {
                        let mask = 1u8 << bit;
                        let mut is_set = (*val & mask) != 0;
                        if ui.checkbox(&mut is_set, *desc).changed() {
                            if is_set {
                                *val |= mask;
                            } else {
                                *val &= !mask;
                            }
                        }
                    }
                });
        }

        ui.add_space(12.0);
        ui.separator();
        ui.horizontal(|ui| {
            ui.heading(tr.sw_mem_heading);
            if ui.button(tr.sw_reset_vx21).clicked() {
                cfg.machine.pc98.memsw = PC98_DEFAULT_MEMSW;
            }
        });
        ui.small(tr.sw_mem_note);
        ui.add_space(4.0);

        {
            let msw1 = &mut cfg.machine.pc98.memsw[0];
            ui.horizontal_wrapped(|ui| {
                let mut line200 = (*msw1 & 0x02) != 0;
                if ui.checkbox(&mut line200, tr.sw_msw1_line200).changed() {
                    if line200 {
                        *msw1 |= 0x02;
                    } else {
                        *msw1 &= !0x02;
                    }
                }
                let mut smooth = (*msw1 & 0x08) != 0;
                if ui.checkbox(&mut smooth, tr.sw_msw1_smooth).changed() {
                    if smooth {
                        *msw1 |= 0x08;
                    } else {
                        *msw1 &= !0x08;
                    }
                }
            });

            let msw3 = &mut cfg.machine.pc98.memsw[2];
            ui.horizontal_wrapped(|ui| {
                let mut ndp_v30 = (*msw3 & 0x08) != 0;
                if ui
                    .checkbox(&mut ndp_v30, tr.sw_msw3_ndp_v30)
                    .on_hover_text(tr.sw_msw3_ndp_v30_hover)
                    .changed()
                {
                    if ndp_v30 {
                        *msw3 |= 0x08;
                    } else {
                        *msw3 &= !0x08;
                    }
                }
                let mut ndp_286 = (*msw3 & 0x10) != 0;
                if ui
                    .checkbox(&mut ndp_286, tr.sw_msw3_ndp_286)
                    .on_hover_text(tr.sw_msw3_ndp_286_hover)
                    .changed()
                {
                    if ndp_286 {
                        *msw3 |= 0x10;
                    } else {
                        *msw3 &= !0x10;
                    }
                }
            });

            let msw4 = &mut cfg.machine.pc98.memsw[3];
            ui.horizontal_wrapped(|ui| {
                let mut sound_rom = (*msw4 & 0x08) != 0;
                if ui
                    .checkbox(&mut sound_rom, tr.sw_msw4_sound_rom)
                    .on_hover_text(tr.sw_msw4_sound_rom_hover)
                    .changed()
                {
                    if sound_rom {
                        *msw4 |= 0x08;
                    } else {
                        *msw4 &= !0x08;
                    }
                }
            });
        }
        ui.add_space(4.0);

        egui::Grid::new("memsw_grid")
            .num_columns(3)
            .striped(true)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                for (i, (title, desc)) in MEMSW_TITLES.iter().zip(tr.memsw_descs.iter()).enumerate()
                {
                    ui.label(*title);
                    ui.add(
                        egui::DragValue::new(&mut cfg.machine.pc98.memsw[i])
                            .range(0..=0xFF)
                            .prefix("0x")
                            .hexadecimal(2, false, true),
                    );
                    ui.small(*desc);
                    ui.end_row();
                }
            });
    }
}
