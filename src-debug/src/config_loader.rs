// SPDX-License-Identifier: GPL-2.0-or-later

use anyhow::{bail, Context, Result};
use qutebee_core::emu_api::{HddImage, RtcClockSource, RtcDateTime};
use qutebee_core::machine::modules::audio::pc98_opna::RhythmGen;
use qutebee_core::machine::{MachineConfig, Pc98FddImage};
use qutebee_core::types::{
    normalize_ext_mem_kb, normalize_mpu98ii_irq, normalize_mpu98ii_port, PC98_BIOS_ROM_SIZE,
    PC98_CLOCK_MAX_MHZ, PC98_CLOCK_MIN_MHZ, PC98_FONT_ROM_SIZE, PC98_ITF_ROM_SIZE,
    PC98_SASI_ROM_SIZE, PC98_SOUND_ROM_SIZE,
};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Analysis/headless overrides applied when loading a `config.toml` into `MachineConfig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessLoadOptions {
    /// When `Some(dt)`, forces `RtcClockSource::Deterministic { base: dt }`.
    pub deterministic_rtc: Option<RtcDateTime>,
    /// Non-destructive disk mode (default: `true`).
    /// - FDD images are loaded into memory with `path = None` so host files are never modified.
    /// - HDD images are mounted with `HddImage::open_cow` (read-only backing file + RAM overlay).
    pub disk_readonly: bool,
    /// When `true`, forces FDD hardware write-protect tab ON in addition to `disk_readonly`.
    pub fdd_force_write_protect: bool,
    /// When `true`, skips loading SoundFont 2 (`.sf2`) for faster startup/execution.
    pub skip_sf2: bool,
    /// When `true`, disables Sound86 (OPNA/86PCM) and MPU-PC98II synthesis and skips rhythm WAVs/SF2.
    pub disable_audio_synth: bool,
}

impl Default for HeadlessLoadOptions {
    fn default() -> Self {
        Self {
            deterministic_rtc: None,
            disk_readonly: true,
            fdd_force_write_protect: false,
            skip_sf2: false,
            disable_audio_synth: false,
        }
    }
}

/// Result of loading and resolving all ROM/FDD/HDD/SF2 assets from a `config.toml`.
#[derive(Debug, Clone)]
pub struct LoadedMachineConfig {
    pub config_path: Option<PathBuf>,
    pub base_dir: PathBuf,
    pub machine: MachineConfig,
}

/// Minimal TOML envelope that parses `[machine]` while gracefully ignoring `[ui]` or other keys.
#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ConfigFileEnvelope {
    machine: MachineConfig,
}

pub fn config_base_dir(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn resolve_path_from_dir(base_dir: &Path, entry: &str) -> PathBuf {
    let p = Path::new(entry);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base_dir.join(p)
    }
}

/// Loads `config.toml` from `config_path`, resolves all relative ROM/disk/SF2 paths against its
/// parent directory, validates sizes/geometries, and applies `opts`.
pub fn load_machine_config(
    config_path: &Path,
    opts: &HeadlessLoadOptions,
) -> Result<LoadedMachineConfig> {
    let raw = fs::read_to_string(config_path)
        .with_context(|| format!("Failed to read config file: {}", config_path.display()))?;
    let base_dir = config_base_dir(config_path);
    let mut loaded = load_machine_config_from_str(&raw, &base_dir, opts)?;
    loaded.config_path = Some(config_path.to_path_buf());
    Ok(loaded)
}

/// Parses TOML text with `base_dir` for relative asset resolution and applies `opts`.
pub fn load_machine_config_from_str(
    toml_str: &str,
    base_dir: &Path,
    opts: &HeadlessLoadOptions,
) -> Result<LoadedMachineConfig> {
    let envelope: ConfigFileEnvelope =
        toml::from_str(toml_str).context("Failed to parse config.toml")?;
    let machine = materialize_machine_config(base_dir, envelope.machine, opts)?;
    Ok(LoadedMachineConfig {
        config_path: None,
        base_dir: base_dir.to_path_buf(),
        machine,
    })
}

fn normalize_opt_path(opt: &Option<String>) -> Option<String> {
    opt.as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Normalizes bounds, trims optional path strings, and clears transient runtime buffers
/// on `MachineConfig`. Shared by both headless (`src-debug`) and GUI (`src-gui`).
pub fn normalize_machine_config(mut cfg: MachineConfig) -> MachineConfig {
    let clk = cfg.normalized_clock();
    cfg.clock_mhz = ((clk * 10.0).round() / 10.0).clamp(PC98_CLOCK_MIN_MHZ, PC98_CLOCK_MAX_MHZ);

    let p = &mut cfg.pc98;
    p.ext_mem_kb = normalize_ext_mem_kb(p.ext_mem_kb);
    p.bios_rom = normalize_opt_path(&p.bios_rom);
    p.itf_rom = normalize_opt_path(&p.itf_rom);
    p.font_rom = normalize_opt_path(&p.font_rom);
    p.sound_rom = normalize_opt_path(&p.sound_rom);
    p.sasi_rom = normalize_opt_path(&p.sasi_rom);
    p.fd0 = normalize_opt_path(&p.fd0);
    p.fd1 = normalize_opt_path(&p.fd1);
    p.hd0 = normalize_opt_path(&p.hd0);
    p.hd1 = normalize_opt_path(&p.hd1);
    p.sound86_irq = match p.sound86_irq {
        3 | 10 | 12 | 13 => p.sound86_irq,
        _ => 12,
    };
    p.mpu98ii_port = normalize_mpu98ii_port(p.mpu98ii_port);
    p.mpu98ii_irq = normalize_mpu98ii_irq(p.mpu98ii_irq);
    p.midi_sf2 = normalize_opt_path(&p.midi_sf2);
    p.volume = p.volume.clamped();
    // Clear transient runtime buffers before loading fresh assets.
    p.bios_data = None;
    p.itf_data = None;
    p.font_data = None;
    p.sound_data = None;
    p.sasi_rom_data = None;
    p.rhythm_wavs = [None, None, None, None, None, None];
    p.fd0_data = None;
    p.fd1_data = None;
    p.hd0_path = None;
    p.hd1_path = None;
    p.hdd_cow_overlay = false;
    p.midi_sf2_path = None;
    cfg
}

/// Normalizes `machine`, applies `opts`, and loads all referenced ROM/rhythm/FDD/HDD/SF2 assets
/// relative to `base_dir`. Single source of truth used by both `src-debug` and `src-gui`.
pub fn materialize_machine_config(
    base_dir: &Path,
    machine: MachineConfig,
    opts: &HeadlessLoadOptions,
) -> Result<MachineConfig> {
    let mut machine = normalize_machine_config(machine);

    if let Some(dt) = opts.deterministic_rtc {
        machine.pc98.rtc_clock = RtcClockSource::Deterministic { base: dt };
    }
    if opts.disable_audio_synth {
        machine.pc98.enable_sound86 = false;
        machine.pc98.enable_mpu98ii = false;
    }

    load_pc98_roms(base_dir, &mut machine, opts)?;
    load_pc98_floppies(base_dir, &mut machine, opts)?;
    load_pc98_hdds(base_dir, &mut machine, opts)?;
    resolve_pc98_midi_sf2(base_dir, &mut machine, opts);
    Ok(machine)
}

fn load_pc98_roms(
    base_dir: &Path,
    machine: &mut MachineConfig,
    opts: &HeadlessLoadOptions,
) -> Result<()> {
    let load_exact = |label: &str, rel: Option<&String>, expected: usize| -> Result<Vec<u8>> {
        let filename = rel.ok_or_else(|| {
            anyhow::anyhow!("machine.pc98.{label} must be specified in config.toml")
        })?;
        let path = resolve_path_from_dir(base_dir, filename);
        if !path.exists() {
            bail!("PC-98 {label} file not found: {}", path.display());
        }
        let data = fs::read(&path)
            .with_context(|| format!("Failed to read PC-98 {label}: {}", path.display()))?;
        if data.len() != expected {
            bail!(
                "PC-98 {label} size mismatch for {}: expected {} bytes but got {}",
                path.display(),
                expected,
                data.len()
            );
        }
        Ok(data)
    };

    let bios_data = load_exact(
        "bios_rom",
        machine.pc98.bios_rom.as_ref(),
        PC98_BIOS_ROM_SIZE,
    )?;
    let itf_data = load_exact("itf_rom", machine.pc98.itf_rom.as_ref(), PC98_ITF_ROM_SIZE)?;
    let font_data = if machine.pc98.font_rom.is_some() {
        Some(load_exact(
            "font_rom",
            machine.pc98.font_rom.as_ref(),
            PC98_FONT_ROM_SIZE,
        )?)
    } else {
        log::warn!("machine.pc98.font_rom is not set; text glyphs will be blank");
        None
    };
    let sound_data = if !opts.disable_audio_synth && machine.pc98.sound_rom.is_some() {
        Some(load_exact(
            "sound_rom",
            machine.pc98.sound_rom.as_ref(),
            PC98_SOUND_ROM_SIZE,
        )?)
    } else {
        None
    };
    let sasi_rom_data = if machine.pc98.sasi_rom.is_some() {
        Some(load_exact(
            "sasi_rom",
            machine.pc98.sasi_rom.as_ref(),
            PC98_SASI_ROM_SIZE,
        )?)
    } else {
        None
    };

    let mut rhythm_wavs: [Option<Vec<u8>>; 6] = [None, None, None, None, None, None];
    if !opts.disable_audio_synth {
        let rhythm_search_dir = machine
            .pc98
            .sound_rom
            .as_ref()
            .or(machine.pc98.bios_rom.as_ref())
            .map(|rel| resolve_path_from_dir(base_dir, rel))
            .and_then(|p| p.parent().map(Path::to_path_buf));

        if let Some(dir) = rhythm_search_dir {
            let mut loaded = 0usize;
            for (slot, fname) in RhythmGen::WAV_FILENAMES.iter().enumerate() {
                let wav_path = dir.join(fname);
                if wav_path.is_file() {
                    match fs::read(&wav_path) {
                        Ok(bytes) => {
                            rhythm_wavs[slot] = Some(bytes);
                            loaded += 1;
                        }
                        Err(err) => {
                            log::warn!("Failed to read rhythm WAV {}: {err}", wav_path.display());
                        }
                    }
                }
            }
            if loaded > 0 {
                log::info!(
                    "Loaded {loaded}/6 OPNA rhythm WAV samples from {}",
                    dir.display()
                );
            }
        }
    }

    machine.pc98.bios_data = Some(bios_data);
    machine.pc98.itf_data = Some(itf_data);
    machine.pc98.font_data = font_data;
    machine.pc98.sound_data = sound_data;
    machine.pc98.sasi_rom_data = sasi_rom_data;
    machine.pc98.rhythm_wavs = rhythm_wavs;
    Ok(())
}

fn load_pc98_floppies(
    base_dir: &Path,
    machine: &mut MachineConfig,
    opts: &HeadlessLoadOptions,
) -> Result<()> {
    let load_fdd = |rel: Option<&String>, config_wp: bool| -> Result<Option<Pc98FddImage>> {
        let Some(filename) = rel else {
            return Ok(None);
        };
        let path = resolve_path_from_dir(base_dir, filename);
        if !path.exists() {
            bail!("PC-98 FDD image not found: {}", path.display());
        }
        let host_readonly = fs::metadata(&path)
            .map(|m| m.permissions().readonly())
            .unwrap_or(false);
        let data = fs::read(&path)
            .with_context(|| format!("Failed to read PC-98 FDD image: {}", path.display()))?;

        // In non-destructive mode (`disk_readonly == true`), detach the backing host path (`None`)
        // so FDC/reset flush can NEVER write back to the original image file.
        let backing_path = if opts.disk_readonly { None } else { Some(path) };
        let write_protected =
            config_wp || opts.fdd_force_write_protect || (!opts.disk_readonly && host_readonly);

        Ok(Some(Pc98FddImage {
            data,
            path: backing_path,
            write_protected,
        }))
    };

    machine.pc98.fd0_data = load_fdd(machine.pc98.fd0.as_ref(), machine.pc98.fd0_write_protect)?;
    machine.pc98.fd1_data = load_fdd(machine.pc98.fd1.as_ref(), machine.pc98.fd1_write_protect)?;
    Ok(())
}

fn load_pc98_hdds(
    base_dir: &Path,
    machine: &mut MachineConfig,
    opts: &HeadlessLoadOptions,
) -> Result<()> {
    let resolve_and_validate = |label: &str, rel: Option<&String>| -> Result<Option<PathBuf>> {
        let Some(filename) = rel else {
            return Ok(None);
        };
        let path = resolve_path_from_dir(base_dir, filename);
        if !path.is_file() {
            bail!("PC-98 {label} image not found: {}", path.display());
        }
        let geom = HddImage::probe(&path)
            .with_context(|| format!("Invalid PC-98 {label} HDD image: {}", path.display()))?;
        log::info!(
            "Validated {label}: {} ({} {} {}, C={} H={} S={} {}B/sec, cow={})",
            path.display(),
            geom.interface.label(),
            geom.format.label(),
            geom.capacity_label(),
            geom.cylinders,
            geom.surfaces,
            geom.sectors,
            geom.sector_size,
            opts.disk_readonly
        );
        Ok(Some(path))
    };

    machine.pc98.hd0_path = resolve_and_validate("hd0 (SASI #0)", machine.pc98.hd0.as_ref())?;
    machine.pc98.hd1_path = resolve_and_validate("hd1 (SASI #1)", machine.pc98.hd1.as_ref())?;
    machine.pc98.hdd_cow_overlay = opts.disk_readonly;
    Ok(())
}

fn resolve_pc98_midi_sf2(base_dir: &Path, machine: &mut MachineConfig, opts: &HeadlessLoadOptions) {
    if opts.skip_sf2 || opts.disable_audio_synth {
        machine.pc98.midi_sf2_path = None;
        return;
    }
    machine.pc98.midi_sf2_path = machine
        .pc98
        .midi_sf2
        .as_ref()
        .map(|entry| resolve_path_from_dir(base_dir, entry));
}
