// SPDX-License-Identifier: GPL-2.0-or-later

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod async_dialog;
mod cli;
mod color_map;
mod config;
mod cpal_audio;
mod diagnostic;
mod disk_creator;
mod egui_console;
mod emulator;
mod i18n;
mod keymap;
mod settings_ui;
mod soft_keyboard;

use crate::app::QuteBeeApp;
use crate::cli::CliOptions;
use crate::config::ConfigStore;
use eframe::egui;
use std::io::Cursor;

const APP_NAME: &str = "QuteBee-Debug";
const APP_ICON_ICNS: &[u8] = include_bytes!("../../assets/qutebee.icns");
const APP_ICON_PREFERRED_TYPES: &[icns::IconType] = &[
    icns::IconType::RGBA32_256x256,
    icns::IconType::RGBA32_512x512,
    icns::IconType::RGBA32_128x128,
    icns::IconType::RGBA32_32x32,
];
const EXIT_FAILURE: i32 = 1;
const EXIT_USAGE: i32 = 2;
const INITIAL_WINDOW_SIZE: [f32; 2] = [720.0, 520.0];
const MIN_WINDOW_SIZE: [f32; 2] = [320.0, 200.0];

fn load_app_icon() -> Option<egui::IconData> {
    let family = match icns::IconFamily::read(Cursor::new(APP_ICON_ICNS)) {
        Ok(family) => family,
        Err(e) => {
            log::warn!("Failed to parse embedded app icon: {e}");
            return None;
        }
    };
    let Some(image) = APP_ICON_PREFERRED_TYPES
        .iter()
        .find_map(|icon_type| family.get_icon_with_type(*icon_type).ok())
        .map(|image| image.convert_to(icns::PixelFormat::RGBA))
    else {
        log::warn!("Embedded app icon contains no usable icon type");
        return None;
    };
    Some(egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_data().into_vec(),
    })
}

fn build_wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    let mut cfg = eframe::egui_wgpu::WgpuConfiguration::default();
    if cfg!(target_os = "windows") {
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut setup) = cfg.wgpu_setup {
            use eframe::wgpu::Backends;
            // Prefer DX12/GL on Windows to avoid Intel Vulkan ICD (`igvk64.dll`) crashes
            // on older iGPUs and RDP sessions, while still honoring `WGPU_BACKEND`.
            setup.instance_descriptor.backends =
                Backends::from_env().unwrap_or(Backends::DX12 | Backends::GL);
        }
    }
    cfg
}

fn main() {
    env_logger::init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    if CliOptions::wants_help(&args) {
        println!("{}", CliOptions::usage());
        return;
    }
    let cli = match CliOptions::parse(&args) {
        Ok(opts) => opts,
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(EXIT_USAGE);
        }
    };

    let store = match ConfigStore::load(cli.config_path.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(EXIT_FAILURE);
        }
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size(INITIAL_WINDOW_SIZE)
        .with_min_inner_size(MIN_WINDOW_SIZE);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        wgpu_options: build_wgpu_options(),
        clipboard_shortcuts: false,
        ..Default::default()
    };

    let autostart = cli.autostart;
    if let Err(e) = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            i18n::apply_ui_fonts(&cc.egui_ctx, store.config.ui.language);
            Ok(Box::new(QuteBeeApp::new(store, autostart)))
        }),
    ) {
        eprintln!("Error: {e}");
        std::process::exit(EXIT_FAILURE);
    }
}
