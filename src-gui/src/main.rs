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
mod ipc_server;
mod keymap;
mod settings_ui;
mod soft_keyboard;

use crate::app::QuteBeeApp;
use crate::cli::CliOptions;
use crate::config::{ConfigStore, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use eframe::egui;
#[cfg(any(target_os = "macos", test))]
use std::io::Cursor;

const APP_NAME: &str = "QuteBee-Debug";
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
#[cfg(target_os = "macos")]
const APP_ICON_ICNS: &[u8] = include_bytes!("../../assets/qutebee-debug.icns");
#[cfg(not(target_os = "macos"))]
const APP_ICON_ICO: &[u8] = include_bytes!("../../assets/qutebee-debug.ico");
#[cfg(any(target_os = "macos", test))]
const APP_ICON_PREFERRED_TYPES: &[icns::IconType] = &[
    icns::IconType::RGBA32_256x256,
    icns::IconType::RGBA32_512x512,
    icns::IconType::RGBA32_128x128,
    icns::IconType::RGBA32_32x32,
];
const EXIT_FAILURE: i32 = 1;
const EXIT_USAGE: i32 = 2;
const INITIAL_WINDOW_SIZE: [f32; 2] = [720.0, 520.0];
const MIN_WINDOW_SIZE: [f32; 2] = [MIN_WINDOW_WIDTH as f32, MIN_WINDOW_HEIGHT as f32];

#[cfg(any(target_os = "macos", test))]
fn decode_icns_icon(bytes: &[u8]) -> Option<egui::IconData> {
    let family = match icns::IconFamily::read(Cursor::new(bytes)) {
        Ok(family) => family,
        Err(e) => {
            log::warn!("Failed to parse embedded macOS icon: {e}");
            return None;
        }
    };
    for &icon_type in APP_ICON_PREFERRED_TYPES {
        // `icns` 0.3 rejects 16-bit PNGs (e.g. Apple Icon Composer wide-gamut exports);
        // decode PNG elements via `eframe::icon_data::from_png_bytes` (`image` crate) first.
        if let Some(element) = family
            .elements
            .iter()
            .find(|el| el.ostype == icon_type.ostype())
        {
            if element.data.starts_with(PNG_MAGIC) {
                match eframe::icon_data::from_png_bytes(&element.data) {
                    Ok(icon) => return Some(icon),
                    Err(e) => {
                        log::warn!("Failed to decode PNG element {icon_type:?} in ICNS: {e}");
                        continue;
                    }
                }
            }
        }
        if let Ok(image) = family.get_icon_with_type(icon_type) {
            let image = image.convert_to(icns::PixelFormat::RGBA);
            return Some(egui::IconData {
                width: image.width(),
                height: image.height(),
                rgba: image.into_data().into_vec(),
            });
        }
    }
    log::warn!("Embedded macOS icon contains no usable icon type");
    None
}

#[cfg(any(not(target_os = "macos"), test))]
fn decode_ico_bmp_dib(dib: &[u8]) -> Option<egui::IconData> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if header_size < 40 || header_size > dib.len() {
        return None;
    }
    let width = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let dib_height = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    let bpp = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    if width <= 0 || dib_height == 0 || compression != 0 || (bpp != 24 && bpp != 32) {
        return None;
    }
    let top_down = dib_height < 0;
    // ICO DIB headers double the height to account for the XOR color bitmap + AND mask.
    let height = (dib_height.unsigned_abs() / 2) as usize;
    let width = width as usize;
    if height == 0 {
        return None;
    }

    let bytes_per_pixel = usize::from(bpp / 8);
    let row_stride = (width * bytes_per_pixel).div_ceil(4) * 4;
    let xor_size = row_stride.checked_mul(height)?;
    let xor_data = dib.get(header_size..header_size.checked_add(xor_size)?)?;

    let mask_stride = width.div_ceil(32) * 4;
    let mask_offset = header_size + xor_size;
    let mask_data = dib.get(mask_offset..mask_offset.saturating_add(mask_stride * height));

    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let src_y = if top_down { y } else { height - 1 - y };
        let src_row = &xor_data[src_y * row_stride..(src_y + 1) * row_stride];
        let dst_row = &mut rgba[y * width * 4..(y + 1) * width * 4];
        for x in 0..width {
            let s = x * bytes_per_pixel;
            let d = x * 4;
            dst_row[d] = src_row[s + 2];
            dst_row[d + 1] = src_row[s + 1];
            dst_row[d + 2] = src_row[s];
            dst_row[d + 3] = if bytes_per_pixel == 4 {
                src_row[s + 3]
            } else if let Some(mask) = mask_data {
                let bit = (mask[src_y * mask_stride + (x / 8)] >> (7 - (x % 8))) & 1;
                if bit == 0 {
                    255
                } else {
                    0
                }
            } else {
                255
            };
        }
    }

    Some(egui::IconData {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

#[cfg(any(not(target_os = "macos"), test))]
fn decode_ico_icon(bytes: &[u8]) -> Option<egui::IconData> {
    if bytes.len() < 6 {
        log::warn!("Embedded ICO icon is truncated");
        return None;
    }
    let reserved = u16::from_le_bytes([bytes[0], bytes[1]]);
    let image_type = u16::from_le_bytes([bytes[2], bytes[3]]);
    let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
    if reserved != 0 || image_type != 1 || count == 0 {
        log::warn!("Embedded ICO icon has invalid header");
        return None;
    }

    let mut entries: Vec<(u32, u32, usize, usize)> = Vec::with_capacity(count);
    for i in 0..count {
        let off = 6 + i * 16;
        let Some(entry) = bytes.get(off..off + 16) else {
            break;
        };
        let w = if entry[0] == 0 {
            256
        } else {
            u32::from(entry[0])
        };
        let h = if entry[1] == 0 {
            256
        } else {
            u32::from(entry[1])
        };
        let size = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let img_offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        entries.push((w, h, img_offset, size));
    }

    // Prefer higher-resolution entries (e.g. 256x256).
    entries.sort_by_key(|&(w, h, _, _)| std::cmp::Reverse(w.saturating_mul(h)));

    for (_, _, img_offset, size) in entries {
        let Some(end) = img_offset.checked_add(size) else {
            continue;
        };
        let Some(payload) = bytes.get(img_offset..end) else {
            continue;
        };
        if payload.starts_with(PNG_MAGIC) {
            match eframe::icon_data::from_png_bytes(payload) {
                Ok(icon) => return Some(icon),
                Err(e) => {
                    log::warn!("Failed to decode PNG entry in ICO: {e}");
                }
            }
        } else if let Some(icon) = decode_ico_bmp_dib(payload) {
            return Some(icon);
        }
    }

    log::warn!("Embedded ICO icon contains no usable icon entry");
    None
}

fn load_app_icon() -> Option<egui::IconData> {
    #[cfg(target_os = "macos")]
    {
        decode_icns_icon(APP_ICON_ICNS)
    }
    #[cfg(not(target_os = "macos"))]
    {
        decode_ico_icon(APP_ICON_ICO)
    }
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

    let saved_geom = store.config.ui.window_geometry().normalized();
    let initial_size = match (saved_geom.width, saved_geom.height) {
        (Some(w), Some(h)) => [w as f32, h as f32],
        _ => INITIAL_WINDOW_SIZE,
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size(initial_size)
        .with_min_inner_size(MIN_WINDOW_SIZE);
    if let (Some(x), Some(y)) = (saved_geom.x, saved_geom.y) {
        viewport = viewport.with_position(egui::pos2(x as f32, y as f32));
    }
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        wgpu_options: build_wgpu_options(),
        persist_window: false,
        clipboard_shortcuts: false,
        ..Default::default()
    };

    if let Err(e) = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            i18n::apply_ui_fonts(&cc.egui_ctx, store.config.ui.language);
            Ok(Box::new(QuteBeeApp::new(store, cli)))
        }),
    ) {
        eprintln!("Error: {e}");
        std::process::exit(EXIT_FAILURE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_macos_icns_icon_decodes_to_rgba() {
        let icon = decode_icns_icon(include_bytes!("../../assets/qutebee-debug.icns"))
            .expect("qutebee-debug.icns should decode");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
        assert!(icon.rgba.iter().any(|&b| b != 0));
    }

    #[test]
    fn embedded_ico_icon_decodes_to_rgba() {
        let icon = decode_ico_icon(include_bytes!("../../assets/qutebee-debug.ico"))
            .expect("qutebee-debug.ico should decode");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
        assert!(icon.rgba.iter().any(|&b| b != 0));
    }

    #[test]
    fn current_platform_load_app_icon_succeeds() {
        let icon = load_app_icon().expect("load_app_icon should succeed on current platform");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
    }
}
