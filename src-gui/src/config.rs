// SPDX-License-Identifier: GPL-2.0-or-later

use crate::i18n::{fmt_change_section, UiLanguage};
use crate::keymap::{normalize_host_key_list, pc98_key_def, KeyMapConfig};
use anyhow::{bail, Context, Result};
use directories::ProjectDirs;
use qutebee_core::machine::{AudioVolumeConfig, MachineConfig};
use qutebee_core::types::{generate_temp_path_for, generate_temp_path_in};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table, Value};

pub const MIN_WINDOW_WIDTH: u32 = 320;
pub const MIN_WINDOW_HEIGHT: u32 = 200;
pub const MAX_WINDOW_DIMENSION: u32 = 16_384;
pub const MIN_WINDOW_COORD: i32 = -16_000;
pub const MAX_WINDOW_COORD: i32 = 16_000;

const CONFIG_FILE_NAME: &str = "config.toml";

const BUNDLED_ROM_DIR_NAME: &str = "qb-bios";
const BUNDLED_BIOS_ROM_FILE: &str = "qb_bios.rom";
const BUNDLED_ITF_ROM_FILE: &str = "qb_itf.rom";
const BUNDLED_FONT_ROM_FILE: &str = "qb_font.rom";
const BUNDLED_SOUND_ROM_FILE: &str = "qb_sound.rom";

const APP_DIRS_QUALIFIER: &str = "";
const APP_DIRS_ORGANIZATION: &str = "";
const APP_DIRS_APPLICATION: &str = "qutebee-debug";
const CLI_HINT: &str = "Use -c/--config <PATH> to specify the config file explicitly.";
const CONFIG_HEADER_COMMENT: &str =
    "# QuteBee-Debug PC-9801VX configuration. Paths are relative to this config file.\n\n";

/// Main window outer position and inner size in logical points.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowGeometry {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl WindowGeometry {
    pub fn is_empty(self) -> bool {
        self.x.is_none() && self.y.is_none() && self.width.is_none() && self.height.is_none()
    }

    /// Normalizes position and size, dropping incomplete pairs or out-of-range coordinates
    /// (such as Windows' minimized `-32000` sentinel) and clamping dimensions to sane bounds.
    pub fn normalized(self) -> Self {
        let (x, y) = match (self.x, self.y) {
            (Some(x), Some(y))
                if (MIN_WINDOW_COORD..=MAX_WINDOW_COORD).contains(&x)
                    && (MIN_WINDOW_COORD..=MAX_WINDOW_COORD).contains(&y) =>
            {
                (Some(x), Some(y))
            }
            _ => (None, None),
        };
        let (width, height) = match (self.width, self.height) {
            (Some(w), Some(h)) => (
                Some(w.clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_DIMENSION)),
                Some(h.clamp(MIN_WINDOW_HEIGHT, MAX_WINDOW_DIMENSION)),
            ),
            _ => (None, None),
        };
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Mouse movement sampling strategy for the PC-98 bus mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MouseInputMode {
    /// Uses Raw Input on physical desktops and automatically falls back to window pointer deltas
    /// if RDP/VM absolute-coordinate spikes are detected.
    #[default]
    #[serde(rename = "auto", alias = "Auto")]
    Auto,
    /// Prefers Raw Input (`pointer.motion()`) without anomaly suppression
    /// (falls back to `pointer.delta()` when raw motion is zero).
    #[serde(rename = "raw", alias = "Raw")]
    Raw,
    /// RDP / VM compatibility mode: ignores Raw Input, uses window pointer coordinate deltas
    /// (`pointer.delta()`), and avoids OS cursor locking/confining on macOS guests (e.g. Tart)
    /// and Windows RDP sessions.
    #[serde(
        rename = "pointer_delta",
        alias = "PointerDelta",
        alias = "delta",
        alias = "rdp",
        alias = "vm"
    )]
    PointerDelta,
}

impl MouseInputMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Raw, Self::PointerDelta];

    pub const fn config_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Raw => "raw",
            Self::PointerDelta => "pointer_delta",
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct UiConfig {
    pub language: UiLanguage,
    pub mouse_sensitivity: f32,
    pub mouse_input_mode: MouseInputMode,
    /// When `true`, physical keyboard input is forwarded even while the Software Keyboard viewport has focus.
    pub soft_keyboard_physical_input: bool,
    /// Optional external keymap TOML path (relative to `config.toml` or absolute).
    pub keymap_file: Option<String>,
    /// Inline keymap overrides (`pc98_key_id = ["HostKey", ...]`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keymap: BTreeMap<String, Vec<String>>,
    /// Persisted main window outer X position in logical points.
    pub window_x: Option<i32>,
    /// Persisted main window outer Y position in logical points.
    pub window_y: Option<i32>,
    /// Persisted main window inner width in logical points.
    pub window_width: Option<u32>,
    /// Persisted main window inner height in logical points.
    pub window_height: Option<u32>,
}

impl UiConfig {
    pub fn window_geometry(&self) -> WindowGeometry {
        WindowGeometry {
            x: self.window_x,
            y: self.window_y,
            width: self.window_width,
            height: self.window_height,
        }
        .normalized()
    }

    pub fn set_window_geometry(&mut self, geometry: WindowGeometry) {
        let g = geometry.normalized();
        self.window_x = g.x;
        self.window_y = g.y;
        self.window_width = g.width;
        self.window_height = g.height;
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            language: UiLanguage::Eng,
            mouse_sensitivity: default_mouse_sensitivity(),
            mouse_input_mode: MouseInputMode::Auto,
            soft_keyboard_physical_input: false,
            keymap_file: None,
            keymap: BTreeMap::new(),
            window_x: None,
            window_y: None,
            window_width: None,
            window_height: None,
        }
    }
}

/// Logical configuration section identifiers used for localized change summaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigChangeSection {
    ExtendedMemory,
    CpuModel,
    CpuClock,
    IoWait,
    PitClock,
    RomPaths,
    Fdd1Image,
    Fdd1WriteProtect,
    Fdd2Image,
    Fdd2WriteProtect,
    Hdd1Image,
    Hdd2Image,
    DipSwitches,
    MemorySwitches,
    Sound86,
    Mpu98ii,
    MidiSf2,
    AudioVolume,
    DisplayLanguage,
    MouseSensitivity,
    MouseInputMode,
    SoftKeyboardPhysicalInput,
    KeyboardMapping,
}

impl ConfigChangeSection {
    pub const fn label(self, lang: UiLanguage) -> &'static str {
        fmt_change_section(lang, self)
    }

    pub fn requires_restart(self) -> bool {
        matches!(
            self,
            Self::ExtendedMemory
                | Self::CpuModel
                | Self::PitClock
                | Self::RomPaths
                | Self::Hdd1Image
                | Self::Hdd2Image
                | Self::Sound86
                | Self::Mpu98ii
        )
    }
}

/// Serializable, editable application configuration (`[machine]` + `[ui]`).
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct EditableConfig {
    pub machine: MachineConfig,
    pub ui: UiConfig,
}

impl EditableConfig {
    /// Returns a normalized copy with clamped bounds, rounded floats, trimmed paths,
    /// and transient runtime byte buffers stripped.
    pub fn normalized(&self) -> Self {
        let mut out = self.clone();
        out.machine = qutebee_debug::config_loader::normalize_machine_config(out.machine);
        // Round volume floats to 2 decimal places so GUI sliders do not cause false dirty diffs.
        let vol = out.machine.pc98.volume;
        out.machine.pc98.volume = AudioVolumeConfig {
            master: round2_f32(vol.master),
            opna: round2_f32(vol.opna),
            pcm86: round2_f32(vol.pcm86),
            beep: round2_f32(vol.beep),
            midi: round2_f32(vol.midi),
        };

        let sens = if out.ui.mouse_sensitivity.is_finite() {
            out.ui.mouse_sensitivity.clamp(0.1, 3.0)
        } else {
            default_mouse_sensitivity()
        };
        out.ui.mouse_sensitivity = round2_f32(sens);
        out.ui.keymap_file = normalize_opt_path(&out.ui.keymap_file);
        let mut clean_keymap = BTreeMap::new();
        for (id, keys) in &out.ui.keymap {
            if pc98_key_def(id).is_some() {
                clean_keymap.insert(id.clone(), normalize_host_key_list(keys));
            }
        }
        out.ui.keymap = clean_keymap;
        let geom = out.ui.window_geometry();
        out.ui.set_window_geometry(geom);
        out
    }

    pub fn differs_from(&self, other: &Self) -> bool {
        !self.change_sections(other).is_empty()
    }

    /// Returns structured section identifiers that differ from `initial`.
    pub fn change_sections(&self, initial: &Self) -> Vec<ConfigChangeSection> {
        let a = self.normalized();
        let b = initial.normalized();
        let mut changed = Vec::new();

        if a.machine.pc98.ext_mem_kb != b.machine.pc98.ext_mem_kb
            || a.machine.pc98.mem_hole_15m != b.machine.pc98.mem_hole_15m
        {
            changed.push(ConfigChangeSection::ExtendedMemory);
        }
        if a.machine.pc98.cpu != b.machine.pc98.cpu {
            changed.push(ConfigChangeSection::CpuModel);
        }
        if !approx_eq_f64(a.machine.clock_mhz, b.machine.clock_mhz) {
            changed.push(ConfigChangeSection::CpuClock);
        }
        if a.machine.pc98.io_wait_enabled != b.machine.pc98.io_wait_enabled {
            changed.push(ConfigChangeSection::IoWait);
        }
        if a.machine.pc98.pit_clock_8mhz != b.machine.pc98.pit_clock_8mhz {
            changed.push(ConfigChangeSection::PitClock);
        }
        if a.machine.pc98.bios_rom != b.machine.pc98.bios_rom
            || a.machine.pc98.itf_rom != b.machine.pc98.itf_rom
            || a.machine.pc98.font_rom != b.machine.pc98.font_rom
            || a.machine.pc98.sound_rom != b.machine.pc98.sound_rom
            || a.machine.pc98.sasi_rom != b.machine.pc98.sasi_rom
        {
            changed.push(ConfigChangeSection::RomPaths);
        }
        if a.machine.pc98.fd0 != b.machine.pc98.fd0 {
            changed.push(ConfigChangeSection::Fdd1Image);
        }
        if a.machine.pc98.fd0_write_protect != b.machine.pc98.fd0_write_protect {
            changed.push(ConfigChangeSection::Fdd1WriteProtect);
        }
        if a.machine.pc98.fd1 != b.machine.pc98.fd1 {
            changed.push(ConfigChangeSection::Fdd2Image);
        }
        if a.machine.pc98.fd1_write_protect != b.machine.pc98.fd1_write_protect {
            changed.push(ConfigChangeSection::Fdd2WriteProtect);
        }
        if a.machine.pc98.hd0 != b.machine.pc98.hd0 {
            changed.push(ConfigChangeSection::Hdd1Image);
        }
        if a.machine.pc98.hd1 != b.machine.pc98.hd1 {
            changed.push(ConfigChangeSection::Hdd2Image);
        }
        if a.machine.pc98.dipsw != b.machine.pc98.dipsw {
            changed.push(ConfigChangeSection::DipSwitches);
        }
        if a.machine.pc98.memsw != b.machine.pc98.memsw {
            changed.push(ConfigChangeSection::MemorySwitches);
        }
        if a.machine.pc98.enable_sound86 != b.machine.pc98.enable_sound86
            || a.machine.pc98.sound86_irq != b.machine.pc98.sound86_irq
            || a.machine.pc98.sound86_adpcm != b.machine.pc98.sound86_adpcm
        {
            changed.push(ConfigChangeSection::Sound86);
        }
        if a.machine.pc98.enable_mpu98ii != b.machine.pc98.enable_mpu98ii
            || a.machine.pc98.mpu98ii_port != b.machine.pc98.mpu98ii_port
            || a.machine.pc98.mpu98ii_irq != b.machine.pc98.mpu98ii_irq
        {
            changed.push(ConfigChangeSection::Mpu98ii);
        }
        if a.machine.pc98.midi_sf2 != b.machine.pc98.midi_sf2 {
            changed.push(ConfigChangeSection::MidiSf2);
        }
        if !approx_eq_f32(a.machine.pc98.volume.master, b.machine.pc98.volume.master)
            || !approx_eq_f32(a.machine.pc98.volume.opna, b.machine.pc98.volume.opna)
            || !approx_eq_f32(a.machine.pc98.volume.pcm86, b.machine.pc98.volume.pcm86)
            || !approx_eq_f32(a.machine.pc98.volume.beep, b.machine.pc98.volume.beep)
            || !approx_eq_f32(a.machine.pc98.volume.midi, b.machine.pc98.volume.midi)
        {
            changed.push(ConfigChangeSection::AudioVolume);
        }
        if a.ui.language != b.ui.language {
            changed.push(ConfigChangeSection::DisplayLanguage);
        }
        if !approx_eq_f32(a.ui.mouse_sensitivity, b.ui.mouse_sensitivity) {
            changed.push(ConfigChangeSection::MouseSensitivity);
        }
        if a.ui.mouse_input_mode != b.ui.mouse_input_mode {
            changed.push(ConfigChangeSection::MouseInputMode);
        }
        if a.ui.soft_keyboard_physical_input != b.ui.soft_keyboard_physical_input {
            changed.push(ConfigChangeSection::SoftKeyboardPhysicalInput);
        }
        if a.ui.keymap_file != b.ui.keymap_file || a.ui.keymap != b.ui.keymap {
            changed.push(ConfigChangeSection::KeyboardMapping);
        }

        changed
    }

    /// Returns human-readable section labels in English that differ from `initial`.
    #[cfg(test)]
    pub fn change_summary(&self, initial: &Self) -> Vec<&'static str> {
        self.change_sections(initial)
            .into_iter()
            .map(|s| s.label(UiLanguage::Eng))
            .collect()
    }

    /// Returns `true` if switching from `running` to `self` requires restarting the machine.
    pub fn requires_restart_vs(&self, running: &Self) -> bool {
        self.change_sections(running)
            .into_iter()
            .any(ConfigChangeSection::requires_restart)
    }

    /// Loads the base keymap from `ui.keymap_file` (falling back to built-in default if unset/missing).
    pub fn resolve_base_keymap(&self, config_path: &Path) -> KeyMapConfig {
        if let Some(ref entry) = normalize_opt_path(&self.ui.keymap_file) {
            let path = ConfigStore::resolve_entry_path(config_path, entry);
            match KeyMapConfig::load_from_file(&path) {
                Ok(map) => return map,
                Err(err) => {
                    log::warn!(
                        "Failed to load keymap_file '{}', using default keymap: {err:#}",
                        path.display()
                    );
                }
            }
        }
        KeyMapConfig::default_pc98()
    }

    /// Returns the effective keymap (`resolve_base_keymap` + inline `ui.keymap` overrides).
    pub fn effective_keymap(&self, config_path: &Path) -> KeyMapConfig {
        let mut map = self.resolve_base_keymap(config_path);
        map.apply_overrides(&self.ui.keymap);
        map
    }
}

/// Handles `config.toml` discovery, atomic persistence, path resolution, and ROM/disk loading.
pub struct ConfigStore {
    pub config_path: PathBuf,
    pub config_existed: bool,
    pub config: EditableConfig,
}

impl ConfigStore {
    /// Loads `config.toml` into `EditableConfig` without loading ROM/FDD binaries yet,
    /// so the pre-launch settings window can open and let the user fix missing paths.
    pub fn load(cli_config_path: Option<&Path>) -> Result<ConfigStore> {
        if let Some(path) = cli_config_path {
            if !path.is_file() {
                bail!("Config file not found: {}\n{}", path.display(), CLI_HINT);
            }
            let config = Self::read_editable(path)?;
            log::info!("Using config file: {}", path.display());
            return Ok(ConfigStore {
                config_path: path.to_path_buf(),
                config_existed: true,
                config,
            });
        }

        let candidates = Self::config_search_paths();
        for path in &candidates {
            if path.is_file() {
                let config = Self::read_editable(path)?;
                log::info!("Using config file: {}", path.display());
                return Ok(ConfigStore {
                    config_path: path.clone(),
                    config_existed: true,
                    config,
                });
            }
        }

        let default_path = Self::default_save_config_path();
        let mut config = EditableConfig::default().normalized();
        let cwd = std::env::current_dir().ok();
        let exe = std::env::current_exe().ok();
        let rom_dirs = bundled_rom_search_dirs(&default_path, cwd.as_deref(), exe.as_deref());
        if let Some(dir) = populate_bundled_default_roms(&default_path, &mut config, &rom_dirs) {
            log::info!(
                "Pre-populated default ROM paths from bundled {} set: {}",
                BUNDLED_ROM_DIR_NAME,
                dir.display()
            );
        }
        log::warn!(
            "No existing {} found; starting launcher with default settings (save target: {})",
            CONFIG_FILE_NAME,
            default_path.display()
        );
        Ok(ConfigStore {
            config_path: default_path,
            config_existed: false,
            config,
        })
    }

    pub fn read_editable(config_path: &Path) -> Result<EditableConfig> {
        let toml_str = fs::read_to_string(config_path)
            .with_context(|| format!("Failed to read config: {}", config_path.display()))?;
        let parsed: EditableConfig = toml::from_str(&toml_str)
            .with_context(|| format!("Failed to parse config: {}", config_path.display()))?;
        Ok(parsed.normalized())
    }

    /// Atomically serializes `editable` to `config_path` via a temp file + rename.
    /// Preserves existing key order, blank lines, comments, and hex array formatting via `toml_edit`.
    pub fn save_atomic(config_path: &Path, editable: &EditableConfig) -> Result<()> {
        let normalized = editable.normalized();
        let mut doc = match fs::read_to_string(config_path) {
            Ok(existing) => match existing.parse::<DocumentMut>() {
                Ok(parsed) => parsed,
                Err(err) => {
                    log::warn!(
                        "Existing {} could not be parsed for in-place edit ({err}); regenerating",
                        config_path.display()
                    );
                    CONFIG_HEADER_COMMENT
                        .parse::<DocumentMut>()
                        .expect("valid header comment")
                }
            },
            Err(_) => CONFIG_HEADER_COMMENT
                .parse::<DocumentMut>()
                .expect("valid header comment"),
        };

        apply_editable_to_doc(&mut doc, &normalized);
        Self::write_content_atomic(config_path, &doc.to_string())?;
        log::info!("Saved configuration to {}", config_path.display());
        Ok(())
    }

    /// Atomically updates only `[ui]` window geometry keys (`window_x`, `window_y`,
    /// `window_width`, `window_height`) in an existing `config.toml` without touching
    /// any other unsaved configuration entries, comments, or formatting.
    pub fn save_window_geometry_atomic(config_path: &Path, geometry: WindowGeometry) -> Result<()> {
        let normalized = geometry.normalized();
        let existing = fs::read_to_string(config_path)
            .with_context(|| format!("Failed to read config: {}", config_path.display()))?;
        let mut doc = existing.parse::<DocumentMut>().with_context(|| {
            format!(
                "Failed to parse config for update: {}",
                config_path.display()
            )
        })?;

        let ui_tbl = ensure_subtable(doc.as_table_mut(), "ui");
        apply_window_geometry_to_ui_table(ui_tbl, normalized);

        Self::write_content_atomic(config_path, &doc.to_string())?;
        log::info!(
            "Saved window geometry ({normalized:?}) to {}",
            config_path.display()
        );
        Ok(())
    }

    /// Loads ROM binaries, rhythm WAVs, initial FDD/HDD images, and SF2 path referenced by `editable`.
    pub fn materialize_machine_config(
        config_path: &Path,
        editable: &EditableConfig,
        opts: &qutebee_debug::HeadlessLoadOptions,
    ) -> Result<MachineConfig> {
        let base_dir = Self::config_base_dir(config_path);
        qutebee_debug::config_loader::materialize_machine_config(
            &base_dir,
            editable.normalized().machine,
            opts,
        )
    }

    pub fn config_base_dir(config_path: &Path) -> PathBuf {
        qutebee_debug::config_loader::config_base_dir(config_path)
    }

    /// Resolves a config path entry (`bios_rom`, `fd0`, etc.) relative to `config_path`.
    pub fn resolve_entry_path(config_path: &Path, entry: &str) -> PathBuf {
        qutebee_debug::config_loader::resolve_path_from_dir(
            &Self::config_base_dir(config_path),
            entry,
        )
    }

    /// Formats a picked host file path for storage in `config.toml`:
    /// uses `./relative/path` if inside `config_path`'s directory, otherwise stores the full path.
    pub fn path_to_config_string(config_path: &Path, picked: &Path) -> String {
        let base_raw = Self::config_base_dir(config_path);
        let base_canon = fs::canonicalize(&base_raw).unwrap_or(base_raw);
        let picked_canon = fs::canonicalize(picked).unwrap_or_else(|_| picked.to_path_buf());
        if let Ok(rel) = picked_canon.strip_prefix(&base_canon) {
            let joined = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if joined.is_empty() {
                ".".to_string()
            } else {
                format!("./{joined}")
            }
        } else {
            picked.to_string_lossy().into_owned()
        }
    }

    fn write_content_atomic(config_path: &Path, content: &str) -> Result<()> {
        let parent = Self::config_base_dir(config_path);
        fs::create_dir_all(&parent)
            .with_context(|| format!("Failed to create config directory: {}", parent.display()))?;

        let tmp = generate_temp_path_for(config_path, "config");
        fs::write(&tmp, content)
            .with_context(|| format!("Failed to write temp config: {}", tmp.display()))?;
        fs::rename(&tmp, config_path).with_context(|| {
            let _ = fs::remove_file(&tmp);
            format!("Failed to replace config file: {}", config_path.display())
        })?;
        Ok(())
    }

    fn user_config_dir() -> Option<PathBuf> {
        ProjectDirs::from(
            APP_DIRS_QUALIFIER,
            APP_DIRS_ORGANIZATION,
            APP_DIRS_APPLICATION,
        )
        .map(|dir| dir.config_dir().to_path_buf())
    }

    fn default_save_config_path() -> PathBuf {
        let cwd = std::env::current_dir().ok();
        let exe = std::env::current_exe().ok();
        let user_dir = Self::user_config_dir();
        choose_default_save_path(
            cwd.as_deref(),
            exe.as_deref(),
            user_dir.as_deref(),
            is_dir_writable,
        )
    }

    fn config_search_paths() -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join(CONFIG_FILE_NAME));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join(CONFIG_FILE_NAME));
            }
        }
        if let Some(dir) = Self::user_config_dir() {
            candidates.push(dir.join(CONFIG_FILE_NAME));
        }
        candidates
    }
}

fn choose_default_save_path(
    cwd: Option<&Path>,
    exe_path: Option<&Path>,
    user_config_dir: Option<&Path>,
    cwd_writable: impl FnOnce(&Path) -> bool,
) -> PathBuf {
    let user_cfg = user_config_dir.map(|d| d.join(CONFIG_FILE_NAME));
    let in_app_bundle = exe_path.is_some_and(is_macos_app_bundle_exe);
    if !in_app_bundle {
        if let Some(dir) = cwd {
            if dir.parent().is_some() && cwd_writable(dir) {
                return dir.join(CONFIG_FILE_NAME);
            }
        }
    }
    user_cfg.unwrap_or_else(|| PathBuf::from(CONFIG_FILE_NAME))
}

fn is_macos_app_bundle_exe(exe_path: &Path) -> bool {
    let comps: Vec<_> = exe_path
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    comps.windows(3).any(|w| {
        w[0].ends_with(".app")
            && w[1].eq_ignore_ascii_case("Contents")
            && w[2].eq_ignore_ascii_case("MacOS")
    })
}

fn bundled_rom_search_dirs(
    config_path: &Path,
    cwd: Option<&Path>,
    exe_path: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    dirs.push(ConfigStore::config_base_dir(config_path).join(BUNDLED_ROM_DIR_NAME));
    if let Some(dir) = cwd {
        dirs.push(dir.join(BUNDLED_ROM_DIR_NAME));
    }
    if let Some(exe) = exe_path {
        if let Some(exe_dir) = exe.parent() {
            dirs.push(exe_dir.join(BUNDLED_ROM_DIR_NAME));
            if is_macos_app_bundle_exe(exe) {
                dirs.push(exe_dir.join("../Resources").join(BUNDLED_ROM_DIR_NAME));
            }
        }
    }
    dirs
}

fn populate_bundled_default_roms(
    config_path: &Path,
    config: &mut EditableConfig,
    search_dirs: &[PathBuf],
) -> Option<PathBuf> {
    for dir in search_dirs {
        let bios = dir.join(BUNDLED_BIOS_ROM_FILE);
        let itf = dir.join(BUNDLED_ITF_ROM_FILE);
        if bios.is_file() && itf.is_file() {
            let p = &mut config.machine.pc98;
            p.bios_rom = Some(ConfigStore::path_to_config_string(config_path, &bios));
            p.itf_rom = Some(ConfigStore::path_to_config_string(config_path, &itf));
            let font = dir.join(BUNDLED_FONT_ROM_FILE);
            if font.is_file() {
                p.font_rom = Some(ConfigStore::path_to_config_string(config_path, &font));
            }
            let sound = dir.join(BUNDLED_SOUND_ROM_FILE);
            if sound.is_file() {
                p.sound_rom = Some(ConfigStore::path_to_config_string(config_path, &sound));
            }
            return Some(dir.clone());
        }
    }
    None
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = generate_temp_path_in(dir, "qutebee_probe");
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn apply_editable_to_doc(doc: &mut DocumentMut, cfg: &EditableConfig) {
    let machine_tbl = ensure_subtable(doc.as_table_mut(), "machine");
    set_value_preserving_decor(machine_tbl, "clock_mhz", Value::from(cfg.machine.clock_mhz));

    let pc98 = &cfg.machine.pc98;
    let pc98_tbl = ensure_subtable(machine_tbl, "pc98");
    set_value_preserving_decor(pc98_tbl, "cpu", Value::from(pc98.cpu.config_str()));
    set_value_preserving_decor(
        pc98_tbl,
        "ext_mem_kb",
        Value::from(i64::from(pc98.ext_mem_kb)),
    );
    set_value_preserving_decor(pc98_tbl, "mem_hole_15m", Value::from(pc98.mem_hole_15m));
    set_value_preserving_decor(
        pc98_tbl,
        "io_wait_enabled",
        Value::from(pc98.io_wait_enabled),
    );
    set_value_preserving_decor(pc98_tbl, "pit_clock_8mhz", Value::from(pc98.pit_clock_8mhz));
    set_opt_string(pc98_tbl, "bios_rom", &pc98.bios_rom);
    set_opt_string(pc98_tbl, "itf_rom", &pc98.itf_rom);
    set_opt_string(pc98_tbl, "font_rom", &pc98.font_rom);
    set_opt_string(pc98_tbl, "sound_rom", &pc98.sound_rom);
    set_opt_string(pc98_tbl, "sasi_rom", &pc98.sasi_rom);
    set_opt_string(pc98_tbl, "fd0", &pc98.fd0);
    set_value_preserving_decor(
        pc98_tbl,
        "fd0_write_protect",
        Value::from(pc98.fd0_write_protect),
    );
    set_opt_string(pc98_tbl, "fd1", &pc98.fd1);
    set_value_preserving_decor(
        pc98_tbl,
        "fd1_write_protect",
        Value::from(pc98.fd1_write_protect),
    );
    set_opt_string(pc98_tbl, "hd0", &pc98.hd0);
    set_opt_string(pc98_tbl, "hd1", &pc98.hd1);
    set_hex_byte_array(pc98_tbl, "dipsw", &pc98.dipsw);
    set_hex_byte_array(pc98_tbl, "memsw", &pc98.memsw);
    set_value_preserving_decor(pc98_tbl, "enable_sound86", Value::from(pc98.enable_sound86));
    set_value_preserving_decor(
        pc98_tbl,
        "sound86_irq",
        Value::from(i64::from(pc98.sound86_irq)),
    );
    set_value_preserving_decor(pc98_tbl, "sound86_adpcm", Value::from(pc98.sound86_adpcm));
    set_value_preserving_decor(pc98_tbl, "enable_mpu98ii", Value::from(pc98.enable_mpu98ii));
    set_hex_u16(pc98_tbl, "mpu98ii_port", pc98.mpu98ii_port);
    set_value_preserving_decor(
        pc98_tbl,
        "mpu98ii_irq",
        Value::from(i64::from(pc98.mpu98ii_irq)),
    );
    set_opt_string(pc98_tbl, "midi_sf2", &pc98.midi_sf2);

    let vol_tbl = ensure_subtable(pc98_tbl, "volume");
    set_value_preserving_decor(
        vol_tbl,
        "master",
        Value::from(round2_f64(f64::from(pc98.volume.master))),
    );
    set_value_preserving_decor(
        vol_tbl,
        "opna",
        Value::from(round2_f64(f64::from(pc98.volume.opna))),
    );
    set_value_preserving_decor(
        vol_tbl,
        "pcm86",
        Value::from(round2_f64(f64::from(pc98.volume.pcm86))),
    );
    set_value_preserving_decor(
        vol_tbl,
        "beep",
        Value::from(round2_f64(f64::from(pc98.volume.beep))),
    );
    set_value_preserving_decor(
        vol_tbl,
        "midi",
        Value::from(round2_f64(f64::from(pc98.volume.midi))),
    );

    let ui_tbl = ensure_subtable(doc.as_table_mut(), "ui");
    set_value_preserving_decor(
        ui_tbl,
        "language",
        Value::from(cfg.ui.language.config_str()),
    );
    set_value_preserving_decor(
        ui_tbl,
        "mouse_sensitivity",
        Value::from(round2_f64(f64::from(cfg.ui.mouse_sensitivity))),
    );
    set_value_preserving_decor(
        ui_tbl,
        "mouse_input_mode",
        Value::from(cfg.ui.mouse_input_mode.config_str()),
    );
    set_value_preserving_decor(
        ui_tbl,
        "soft_keyboard_physical_input",
        Value::from(cfg.ui.soft_keyboard_physical_input),
    );
    set_opt_string(ui_tbl, "keymap_file", &cfg.ui.keymap_file);
    apply_window_geometry_to_ui_table(ui_tbl, cfg.ui.window_geometry());

    if cfg.ui.keymap.is_empty() {
        remove_key_preserving_comments(ui_tbl, "keymap");
    } else {
        let km_tbl = ensure_subtable(ui_tbl, "keymap");
        let stale_keys: Vec<String> = km_tbl
            .iter()
            .map(|(k, _)| k.to_string())
            .filter(|k| !cfg.ui.keymap.contains_key(k))
            .collect();
        for stale in stale_keys {
            remove_key_preserving_comments(km_tbl, &stale);
        }
        for (pc98_id, host_keys) in &cfg.ui.keymap {
            let mut arr = toml_edit::Array::new();
            for hk in host_keys {
                arr.push(hk.as_str());
            }
            set_value_preserving_decor(km_tbl, pc98_id, Value::Array(arr));
        }
    }
}

fn apply_window_geometry_to_ui_table(ui_tbl: &mut Table, geometry: WindowGeometry) {
    let g = geometry.normalized();
    set_opt_i32(ui_tbl, "window_x", g.x);
    set_opt_i32(ui_tbl, "window_y", g.y);
    set_opt_u32(ui_tbl, "window_width", g.width);
    set_opt_u32(ui_tbl, "window_height", g.height);
}

fn ensure_subtable<'a>(parent: &'a mut Table, key: &str) -> &'a mut Table {
    if !parent.get(key).is_some_and(Item::is_table) {
        parent.insert(key, Item::Table(Table::new()));
    }
    parent
        .get_mut(key)
        .and_then(Item::as_table_mut)
        .expect("subtable must exist")
}

fn set_opt_string(table: &mut Table, key: &str, value: &Option<String>) {
    match value {
        Some(s) => set_value_preserving_decor(table, key, Value::from(s.as_str())),
        None => remove_key_preserving_comments(table, key),
    }
}

fn set_opt_i32(table: &mut Table, key: &str, value: Option<i32>) {
    match value {
        Some(v) => set_value_preserving_decor(table, key, Value::from(i64::from(v))),
        None => remove_key_preserving_comments(table, key),
    }
}

fn set_opt_u32(table: &mut Table, key: &str, value: Option<u32>) {
    match value {
        Some(v) => set_value_preserving_decor(table, key, Value::from(i64::from(v))),
        None => remove_key_preserving_comments(table, key),
    }
}

fn set_hex_byte_array(table: &mut Table, key: &str, bytes: &[u8]) {
    if let Some(existing_val) = table.get(key).and_then(Item::as_value) {
        if array_matches_bytes(existing_val, bytes) {
            return;
        }
    }
    let formatted = bytes
        .iter()
        .map(|b| format!("0x{b:02X}"))
        .collect::<Vec<_>>()
        .join(", ");
    let val: Value = format!("[{formatted}]")
        .parse()
        .expect("valid TOML hex byte array");
    set_value_preserving_decor(table, key, val);
}

fn array_matches_bytes(val: &Value, expected: &[u8]) -> bool {
    let Some(arr) = val.as_array() else {
        return false;
    };
    if arr.len() != expected.len() {
        return false;
    }
    arr.iter()
        .zip(expected.iter())
        .all(|(v, &b)| v.as_integer() == Some(i64::from(b)))
}

fn set_hex_u16(table: &mut Table, key: &str, val: u16) {
    if let Some(existing) = table.get(key).and_then(Item::as_value) {
        if existing.as_integer() == Some(i64::from(val)) {
            return;
        }
    }
    let parsed: Value = format!("0x{val:04X}").parse().expect("valid TOML hex u16");
    set_value_preserving_decor(table, key, parsed);
}

/// Updates an existing key's value in place while preserving leading/trailing comments.
fn set_value_preserving_decor(table: &mut Table, key: &str, mut new_val: Value) {
    if let Some(slot) = table.get_mut(key) {
        if let Some(existing_val) = slot.as_value() {
            *new_val.decor_mut() = existing_val.decor().clone();
        }
        *slot = Item::Value(new_val);
    } else {
        table.insert(key, Item::Value(new_val));
    }
}

/// Removes `key` from `table` while preserving any comment lines attached to its leading decor.
fn remove_key_preserving_comments(table: &mut Table, key: &str) {
    let keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    let Some(idx) = keys.iter().position(|k| k == key) else {
        return;
    };
    let prev_key = idx.checked_sub(1).and_then(|i| keys.get(i)).cloned();
    let next_key = keys.get(idx + 1).cloned();

    let Some((removed_key, _)) = table.remove_entry(key) else {
        return;
    };
    let Some(prefix) = removed_key
        .leaf_decor()
        .prefix()
        .and_then(|raw| raw.as_str())
        .map(str::to_string)
    else {
        return;
    };
    if !prefix.contains('#') {
        return;
    }

    if let Some(nk) = next_key {
        if let Some(mut next_key_mut) = table.key_mut(&nk) {
            let existing = next_key_mut
                .leaf_decor()
                .prefix()
                .and_then(|raw| raw.as_str())
                .unwrap_or("");
            let merged = format!("{prefix}{existing}");
            next_key_mut.leaf_decor_mut().set_prefix(merged);
        }
    } else if let Some(pk) = prev_key {
        if let Some(prev_val) = table.get_mut(&pk).and_then(Item::as_value_mut) {
            let existing = prev_val
                .decor()
                .suffix()
                .and_then(|raw| raw.as_str())
                .unwrap_or("");
            let trimmed = prefix.trim_end_matches('\n');
            let merged = format!("{existing}\n{trimmed}");
            prev_val.decor_mut().set_suffix(merged);
        }
    }
}

fn default_mouse_sensitivity() -> f32 {
    0.55
}

fn round2_f64(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round2_f32(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

fn approx_eq_f64(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

fn approx_eq_f32(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn normalize_opt_path(opt: &Option<String>) -> Option<String> {
    opt.as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_schema_loads_defaults_and_ignores_removed_legacy_keys() {
        let tmp = generate_temp_path_in(&std::env::temp_dir(), "cfg_canonical");
        let content = r#"
[machine]
clock_mhz = 12.0

[machine.pc98]
bios_rom = "./roms/bios.rom"
itf_rom = "./roms/itf.rom"
dipsw = [0x3E, 0xE3, 0x7B]

[ui]
mouse_sensitivity = 0.80
"#;
        fs::write(&tmp, content).unwrap();
        let loaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert_eq!(loaded.machine.clock_mhz, 12.0);
        assert_eq!(loaded.ui.mouse_sensitivity, 0.80);
        assert_eq!(
            loaded.machine.pc98.memsw,
            qutebee_core::emu_api::PC98_DEFAULT_MEMSW
        );
        assert_eq!(loaded.machine.pc98.volume, AudioVolumeConfig::default());

        // Removed legacy keys (`[disk]`, `[sdl]`, `speed`) must not override canonical defaults.
        let legacy_tmp = generate_temp_path_in(&std::env::temp_dir(), "cfg_removed_legacy");
        let legacy_content = r#"
[disk]
fd0 = "./legacy.fdi"

[machine]
speed = 25.0

[sdl]
mouse_sensitivity = 1.50
"#;
        fs::write(&legacy_tmp, legacy_content).unwrap();
        let loaded_legacy = ConfigStore::read_editable(&legacy_tmp).unwrap();
        let _ = fs::remove_file(&legacy_tmp);

        assert_eq!(
            loaded_legacy.machine.clock_mhz,
            qutebee_core::types::PC98_DEFAULT_SPEED
        );
        assert!(loaded_legacy.machine.pc98.fd0.is_none());
        assert_eq!(
            loaded_legacy.ui.mouse_sensitivity,
            UiConfig::default().mouse_sensitivity
        );
    }

    #[test]
    fn resolve_entry_path_handles_relative_and_absolute_entries() {
        let cfg_path = Path::new("/tmp/qutebee/config.toml");
        assert_eq!(
            ConfigStore::resolve_entry_path(cfg_path, "./roms/bios.rom"),
            PathBuf::from("/tmp/qutebee/./roms/bios.rom")
        );
        let abs = std::env::temp_dir().join("bios.rom");
        assert_eq!(
            ConfigStore::resolve_entry_path(cfg_path, abs.to_str().unwrap()),
            abs
        );
    }

    #[test]
    fn save_atomic_and_reload_roundtrip() {
        let tmp = generate_temp_path_in(&std::env::temp_dir(), "cfg_roundtrip");
        let mut cfg = EditableConfig::default();
        cfg.machine.clock_mhz = 40.0;
        cfg.machine.pc98.fd0_write_protect = true;
        cfg.machine.pc98.bios_rom = Some("./roms/bios.rom".to_string());
        cfg.machine.pc98.dipsw = [0x3F, 0xE1, 0x7B];
        cfg.machine.pc98.memsw[0] = 0x4A;
        cfg.machine.pc98.volume.opna = 0.85;
        cfg.ui.mouse_sensitivity = 0.90;

        ConfigStore::save_atomic(&tmp, &cfg).unwrap();
        let reloaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert!(!reloaded.differs_from(&cfg));
        assert_eq!(reloaded.machine.clock_mhz, 40.0);
        assert!(reloaded.machine.pc98.fd0_write_protect);
        assert_eq!(reloaded.machine.pc98.memsw[0], 0x4A);
    }

    #[test]
    fn differs_from_and_change_summary_detects_sections() {
        let base = EditableConfig::default().normalized();
        let mut edited = base.clone();
        edited.machine.clock_mhz = 16.0;
        edited.machine.pc98.memsw[4] = 0x05;
        edited.machine.pc98.fd0 = Some("./disk_a.fdi".to_string());
        edited.machine.pc98.fd0_write_protect = true;

        let summary = edited.change_summary(&base);
        assert!(summary.contains(&"CPU Clock"));
        assert!(summary.contains(&"Memory Switches (MSW1-MSW8)"));
        assert!(summary.contains(&"FDD1 (A:) Write Protect"));
        assert!(!summary.contains(&"DIP Switches (SW1-SW3)"));
    }

    #[test]
    fn save_atomic_preserves_comments_order_and_hex_format() {
        let tmp = generate_temp_path_in(&std::env::temp_dir(), "cfg_preserve");
        let original = r#"# Top header comment

[machine]
clock_mhz = 10.0 # inline clock comment

[machine.pc98]
# ROM section comment
sound_rom = "./roms/sound.rom"
bios_rom = "./roms/bios.rom"
itf_rom = "./roms/itf.rom"

# Floppy disk images (FDI / D88)
# fd0 = "./bin98/msdos33/dos33-1.fdi"
fd0 = "./bin98/games/game_a.fdi"
fd1 = "./bin98/games/game_b.fdi"
# fd0 = "./bin98/games/alt_a.fdi"

dipsw = [0x3E, 0xE3, 0x7B]
memsw = [0x48, 0x05, 0x04, 0x00, 0x01, 0x00, 0x00, 0x6E]
enable_sound86 = true

[ui]
# UI comment
mouse_sensitivity = 0.75
"#;
        fs::write(&tmp, original).unwrap();

        let mut cfg = ConfigStore::read_editable(&tmp).unwrap();
        cfg.machine.clock_mhz = 16.0;
        cfg.machine.pc98.fd0 = None;
        cfg.machine.pc98.fd1_write_protect = true;
        cfg.machine.pc98.dipsw[0] = 0x3F;
        cfg.ui.mouse_sensitivity = 0.85;

        ConfigStore::save_atomic(&tmp, &cfg).unwrap();
        let saved = fs::read_to_string(&tmp).unwrap();
        let reloaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert!(saved.contains("# Top header comment"));
        assert!(saved.contains("# inline clock comment"));
        assert!(saved.contains("# ROM section comment"));
        assert!(saved.contains("# Floppy disk images (FDI / D88)"));
        assert!(saved.contains("# fd0 = \"./bin98/msdos33/dos33-1.fdi\""));
        assert!(saved.contains("# fd0 = \"./bin98/games/alt_a.fdi\""));
        assert!(saved.contains("# UI comment"));

        assert!(saved.find("sound_rom").unwrap() < saved.find("bios_rom").unwrap());
        assert!(saved.contains("dipsw = [0x3F, 0xE3, 0x7B]"));
        assert!(saved.contains("memsw = [0x48, 0x05, 0x04, 0x00, 0x01, 0x00, 0x00, 0x6E]"));
        assert!(saved.contains("mouse_sensitivity = 0.85"));

        assert!(!reloaded.differs_from(&cfg));
        assert!(reloaded.machine.pc98.fd0.is_none());
        assert!(reloaded.machine.pc98.fd1_write_protect);
    }

    #[test]
    fn keymap_overrides_and_file_persist_without_losing_comments() {
        let tmp = generate_temp_path_in(&std::env::temp_dir(), "cfg_keymap");
        let base_toml = "# Custom header\n\n[machine]\nclock_mhz = 10.0\n\n[ui]\n# keep me\nmouse_sensitivity = 0.75\n";
        fs::write(&tmp, base_toml).unwrap();

        let mut cfg = ConfigStore::read_editable(&tmp).unwrap();
        cfg.ui.keymap.insert("z".to_string(), vec!["X".to_string()]);
        cfg.ui.keymap.insert("x".to_string(), vec!["Z".to_string()]);
        assert!(cfg
            .change_summary(&EditableConfig::default())
            .contains(&"Keyboard Mapping"));

        ConfigStore::save_atomic(&tmp, &cfg).unwrap();
        let saved = fs::read_to_string(&tmp).unwrap();
        let reloaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert!(saved.contains("# Custom header"));
        assert!(saved.contains("# keep me"));
        assert_eq!(reloaded.ui.keymap, cfg.ui.keymap);
        let eff = reloaded.effective_keymap(&tmp);
        assert_eq!(eff.lookup_host_key(eframe::egui::Key::X), Some(0x29));
        assert_eq!(eff.lookup_host_key(eframe::egui::Key::Z), Some(0x2A));
    }

    #[test]
    fn hdd_and_sasi_rom_config_roundtrip_and_diff_detection() {
        let base = EditableConfig::default();
        let mut modified = base.clone();
        modified.machine.pc98.sasi_rom = Some("./roms98/sasi.rom".to_string());
        modified.machine.pc98.hd0 = Some("./bin98/new40.hdi".to_string());
        modified.machine.pc98.hd1 = Some("./bin98/sasi_20mb.img".to_string());

        let summary = modified.change_summary(&base);
        assert!(summary.contains(&"ROM Paths"));
        assert!(summary.contains(&"HDD1 (#0) Image"));
        assert!(summary.contains(&"HDD2 (#1) Image"));
        assert!(modified.requires_restart_vs(&base));

        let tmp =
            generate_temp_path_in(&std::env::temp_dir(), "cfg_hdd_test").with_extension("toml");
        ConfigStore::save_atomic(&tmp, &modified).unwrap();
        let loaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert_eq!(
            loaded.machine.pc98.sasi_rom.as_deref(),
            Some("./roms98/sasi.rom")
        );
        assert_eq!(
            loaded.machine.pc98.hd0.as_deref(),
            Some("./bin98/new40.hdi")
        );
        assert_eq!(
            loaded.machine.pc98.hd1.as_deref(),
            Some("./bin98/sasi_20mb.img")
        );
    }

    #[test]
    fn cpu_model_roundtrip_and_restart_detection() {
        let tmp = generate_temp_path_in(&std::env::temp_dir(), "cfg_cpu");
        let mut cfg = EditableConfig::default();
        cfg.machine.pc98.cpu = qutebee_core::emu_api::CpuModel::I286;
        ConfigStore::save_atomic(&tmp, &cfg).unwrap();
        let loaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert_eq!(
            loaded.machine.pc98.cpu,
            qutebee_core::emu_api::CpuModel::I286
        );
        assert!(loaded.requires_restart_vs(&EditableConfig::default()));
        assert!(loaded
            .change_summary(&EditableConfig::default())
            .contains(&"CPU Model (V30 / 80286)"));
    }

    #[test]
    fn ext_mem_config_normalizes_roundtrips_and_requires_restart() {
        let tmp = generate_temp_path_in(&std::env::temp_dir(), "cfg_extmem");
        let mut cfg = EditableConfig::default();
        cfg.machine.pc98.cpu = qutebee_core::emu_api::CpuModel::I286;
        cfg.machine.pc98.ext_mem_kb = 20_000;
        cfg.machine.pc98.mem_hole_15m = true;
        ConfigStore::save_atomic(&tmp, &cfg).unwrap();
        let loaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert_eq!(
            loaded.machine.pc98.ext_mem_kb,
            qutebee_core::types::PC98_EXT_MEM_MAX_KB
        );
        assert!(loaded.machine.pc98.mem_hole_15m);
        assert!(loaded.requires_restart_vs(&EditableConfig::default()));
        assert!(loaded
            .change_summary(&EditableConfig::default())
            .contains(&"Extended Memory (RAM)"));
    }

    #[test]
    fn mpu98ii_and_midi_config_roundtrip_and_diff_detection() {
        let base = EditableConfig::default();
        let mut modified = base.clone();
        modified.machine.pc98.enable_mpu98ii = true;
        modified.machine.pc98.mpu98ii_port = 0xD0D0;
        modified.machine.pc98.mpu98ii_irq = 5;
        modified.machine.pc98.midi_sf2 =
            Some("./bin98/sound_font2/Timbres of Heaven GM_GS_XG_SFX V 3.4 Final.sf2".to_string());
        modified.machine.pc98.volume.midi = 0.80;

        let summary = modified.change_summary(&base);
        assert!(summary.contains(&"MPU-PC98II MIDI Board"));
        assert!(summary.contains(&"MIDI SoundFont (.sf2)"));
        assert!(summary.contains(&"Audio Volume Balance"));
        assert!(modified.requires_restart_vs(&base));

        // Changing only midi_sf2 or volume.midi applies live without restart.
        let mut live_only = modified.clone();
        live_only.machine.pc98.midi_sf2 = Some("./bin98/sound_font2/2MBGMGSMT.sf2".to_string());
        live_only.machine.pc98.volume.midi = 0.65;
        assert!(!live_only.requires_restart_vs(&modified));

        let tmp =
            generate_temp_path_in(&std::env::temp_dir(), "cfg_mpu98ii").with_extension("toml");
        ConfigStore::save_atomic(&tmp, &modified).unwrap();
        let raw = fs::read_to_string(&tmp).unwrap();
        let loaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert!(raw.contains("mpu98ii_port = 0xD0D0"));
        assert!(loaded.machine.pc98.enable_mpu98ii);
        assert_eq!(loaded.machine.pc98.mpu98ii_port, 0xD0D0);
        assert_eq!(loaded.machine.pc98.mpu98ii_irq, 5);
        assert_eq!(
            loaded.machine.pc98.midi_sf2.as_deref(),
            Some("./bin98/sound_font2/Timbres of Heaven GM_GS_XG_SFX V 3.4 Final.sf2")
        );
        assert!((loaded.machine.pc98.volume.midi - 0.80).abs() < 1e-3);
    }

    #[test]
    fn ui_language_and_soft_kbd_physical_input_roundtrip_without_restart() {
        let base = EditableConfig::default();
        assert_eq!(base.ui.language, UiLanguage::Eng);
        assert!(!base.ui.soft_keyboard_physical_input);

        let mut modified = base.clone();
        modified.ui.language = UiLanguage::Jpn;
        modified.ui.soft_keyboard_physical_input = true;

        let sections = modified.change_sections(&base);
        assert!(sections.contains(&ConfigChangeSection::DisplayLanguage));
        assert!(sections.contains(&ConfigChangeSection::SoftKeyboardPhysicalInput));
        assert!(!modified.requires_restart_vs(&base));

        let tmp =
            generate_temp_path_in(&std::env::temp_dir(), "cfg_ui_i18n").with_extension("toml");
        ConfigStore::save_atomic(&tmp, &modified).unwrap();
        let raw = fs::read_to_string(&tmp).unwrap();
        let loaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert!(raw.contains("language = \"jpn\""));
        assert!(raw.contains("soft_keyboard_physical_input = true"));
        assert_eq!(loaded.ui.language, UiLanguage::Jpn);
        assert!(loaded.ui.soft_keyboard_physical_input);
        assert!(!loaded.differs_from(&modified));
    }

    #[test]
    fn default_save_path_prefers_user_config_dir_for_macos_app_bundle_and_unwritable_cwd() {
        let user_dir = Path::new("/Users/tester/Library/Application Support/qutebee");
        let app_exe = Path::new("/Applications/QuteBee.app/Contents/MacOS/qutebee");
        let normal_exe = Path::new("/Users/tester/dev/QuteBee/target/release/qutebee");
        let project_cwd = Path::new("/Users/tester/dev/QuteBee");

        // macOS .app bundle always saves to user config dir even if cwd were writable
        assert_eq!(
            choose_default_save_path(Some(project_cwd), Some(app_exe), Some(user_dir), |_| true),
            user_dir.join("config.toml")
        );

        // Root directory ("/") falls back to user config dir
        assert_eq!(
            choose_default_save_path(
                Some(Path::new("/")),
                Some(normal_exe),
                Some(user_dir),
                |_| { true }
            ),
            user_dir.join("config.toml")
        );

        // Read-only / unwritable cwd (e.g. Program Files) falls back to user config dir
        assert_eq!(
            choose_default_save_path(Some(project_cwd), Some(normal_exe), Some(user_dir), |_| {
                false
            }),
            user_dir.join("config.toml")
        );

        // Normal writable working directory keeps portable cwd/config.toml behavior
        assert_eq!(
            choose_default_save_path(Some(project_cwd), Some(normal_exe), Some(user_dir), |_| {
                true
            }),
            project_cwd.join("config.toml")
        );
    }

    #[test]
    fn mouse_input_mode_roundtrip_aliases_and_live_diff() {
        let base = EditableConfig::default();
        assert_eq!(base.ui.mouse_input_mode, MouseInputMode::Auto);

        let mut modified = base.clone();
        modified.ui.mouse_input_mode = MouseInputMode::PointerDelta;
        assert!(modified
            .change_sections(&base)
            .contains(&ConfigChangeSection::MouseInputMode));
        assert!(!modified.requires_restart_vs(&base));

        let tmp =
            generate_temp_path_in(&std::env::temp_dir(), "cfg_mouse_mode").with_extension("toml");
        ConfigStore::save_atomic(&tmp, &modified).unwrap();
        let raw = fs::read_to_string(&tmp).unwrap();
        let loaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert!(raw.contains("mouse_input_mode = \"pointer_delta\""));
        assert_eq!(loaded.ui.mouse_input_mode, MouseInputMode::PointerDelta);

        // Verify short aliases ("rdp" / "vm" / "raw") parse cleanly
        let rdp_cfg: EditableConfig = toml::from_str("[ui]\nmouse_input_mode = \"rdp\"\n").unwrap();
        assert_eq!(rdp_cfg.ui.mouse_input_mode, MouseInputMode::PointerDelta);
        let raw_cfg: EditableConfig = toml::from_str("[ui]\nmouse_input_mode = \"raw\"\n").unwrap();
        assert_eq!(raw_cfg.ui.mouse_input_mode, MouseInputMode::Raw);
    }

    #[test]
    fn window_geometry_roundtrip_normalization_and_selective_update() {
        let tmp =
            generate_temp_path_in(&std::env::temp_dir(), "cfg_win_geom").with_extension("toml");
        let original = r#"# Header comment

[machine]
clock_mhz = 10.0

[machine.pc98]
dipsw = [0x3E, 0xE3, 0x7B]

[ui]
# Keep UI comment
language = "jpn"
mouse_sensitivity = 0.75
"#;
        fs::write(&tmp, original).unwrap();

        let geom = WindowGeometry {
            x: Some(-240),
            y: Some(120),
            width: Some(1024),
            height: Some(768),
        };
        ConfigStore::save_window_geometry_atomic(&tmp, geom).unwrap();
        let saved = fs::read_to_string(&tmp).unwrap();
        let loaded = ConfigStore::read_editable(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        // Comments, hex format, and unrelated settings remain intact.
        assert!(saved.contains("# Header comment"));
        assert!(saved.contains("# Keep UI comment"));
        assert!(saved.contains("dipsw = [0x3E, 0xE3, 0x7B]"));
        assert_eq!(loaded.machine.clock_mhz, 10.0);
        assert_eq!(loaded.ui.language, UiLanguage::Jpn);
        assert_eq!(loaded.ui.window_geometry(), geom);

        // Window geometry changes alone do not mark config as dirty.
        let mut modified = loaded.clone();
        modified.ui.set_window_geometry(WindowGeometry {
            x: Some(50),
            y: Some(60),
            width: Some(800),
            height: Some(600),
        });
        assert!(!modified.differs_from(&loaded));

        // Out-of-range minimized sentinel coordinates are discarded and dimensions clamped.
        let bad = WindowGeometry {
            x: Some(-32000),
            y: Some(-32000),
            width: Some(100),
            height: Some(50),
        }
        .normalized();
        assert_eq!(bad.x, None);
        assert_eq!(bad.y, None);
        assert_eq!(bad.width, Some(MIN_WINDOW_WIDTH));
        assert_eq!(bad.height, Some(MIN_WINDOW_HEIGHT));
    }

    #[test]
    fn populate_bundled_default_roms_discovers_qb_bios_set() {
        let root = generate_temp_path_in(&std::env::temp_dir(), "cfg_bundled_roms");
        let rom_dir = root.join(BUNDLED_ROM_DIR_NAME);
        fs::create_dir_all(&rom_dir).unwrap();
        for name in [
            BUNDLED_BIOS_ROM_FILE,
            BUNDLED_ITF_ROM_FILE,
            BUNDLED_FONT_ROM_FILE,
            BUNDLED_SOUND_ROM_FILE,
        ] {
            fs::write(rom_dir.join(name), b"stub").unwrap();
        }

        let cfg_path = root.join("config.toml");
        let mut cfg = EditableConfig::default();
        let search_dirs = bundled_rom_search_dirs(&cfg_path, Some(&root), None);
        let found = populate_bundled_default_roms(&cfg_path, &mut cfg, &search_dirs);
        let _ = fs::remove_dir_all(&root);

        assert_eq!(found, Some(rom_dir));
        assert_eq!(
            cfg.machine.pc98.bios_rom.as_deref(),
            Some("./qb-bios/qb_bios.rom")
        );
        assert_eq!(
            cfg.machine.pc98.itf_rom.as_deref(),
            Some("./qb-bios/qb_itf.rom")
        );
        assert_eq!(
            cfg.machine.pc98.font_rom.as_deref(),
            Some("./qb-bios/qb_font.rom")
        );
        assert_eq!(
            cfg.machine.pc98.sound_rom.as_deref(),
            Some("./qb-bios/qb_sound.rom")
        );
    }
}
