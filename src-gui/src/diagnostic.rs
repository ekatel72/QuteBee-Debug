// SPDX-License-Identifier: GPL-2.0-or-later
//
// End-user diagnostic report builder (Text & RFC 8259 JSON) with strict path redaction.

use crate::config::{ConfigStore, EditableConfig};
use crate::emulator::EmuStatusSnapshot;
use anyhow::{Context, Result};
use qutebee_core::emu_api::{
    AudioVolumeConfig, CbusSlotSnapshot, DiagnosticCapture, DiagnosticIoEntry, IoTarget,
    CBUS_KIND_CUSTOM, CBUS_KIND_EMPTY, CBUS_KIND_IDE, CBUS_KIND_MPU98II, CBUS_KIND_SASI,
    CBUS_KIND_SOUND86, CPU_MODEL_I286, SNAPSHOT_NONE_U8,
};
use qutebee_core::types::generate_temp_path_for;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

pub const DIAGNOSTIC_PROFILE_FRAMES: u32 = 30;

const IRQ_LABELS: [&str; 16] = [
    "IRQ0 (PIT)",
    "IRQ1 (Keyboard)",
    "IRQ2 (CRTV/VSYNC)",
    "IRQ3 (INT0)",
    "IRQ4 (RS-232C)",
    "IRQ5 (INT1)",
    "IRQ6 (INT2)",
    "IRQ7 (Slave)",
    "IRQ8 (Printer/INT3)",
    "IRQ9 (SASI)",
    "IRQ10 (FDC 640KB)",
    "IRQ11 (FDC 1MB)",
    "IRQ12 (Sound86)",
    "IRQ13 (Bus Mouse)",
    "IRQ14 (NDP)",
    "IRQ15 (Reserved)",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticFormat {
    Text,
    Json,
}

impl DiagnosticFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Json => "json",
        }
    }

    pub fn default_filename(self) -> String {
        let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
        format!("qutebee_diagnostic_{stamp}.{}", self.extension())
    }
}

/// Privacy-preserving file descriptor: never stores full paths, directories, or file names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactedPath {
    pub configured: bool,
    pub exists: bool,
    pub extension: Option<String>,
    pub size_bytes: Option<u64>,
}

impl RedactedPath {
    pub fn from_entry(config_path: &Path, entry: Option<&str>) -> Self {
        let Some(raw) = entry.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self {
                configured: false,
                exists: false,
                extension: None,
                size_bytes: None,
            };
        };
        let resolved = ConfigStore::resolve_entry_path(config_path, raw);
        Self::from_resolved_path(&resolved)
    }

    pub fn from_resolved_path(path: &Path) -> Self {
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .map(|e| format!(".{}", e.to_ascii_lowercase()));
        match fs::metadata(path) {
            Ok(meta) if meta.is_file() => Self {
                configured: true,
                exists: true,
                extension,
                size_bytes: Some(meta.len()),
            },
            _ => Self {
                configured: true,
                exists: false,
                extension,
                size_bytes: None,
            },
        }
    }

    pub fn display_text(&self) -> String {
        if !self.configured {
            return "<not configured>".to_string();
        }
        let ext = self.extension.as_deref().unwrap_or("<none>");
        match self.size_bytes {
            Some(sz) => format!("<redacted> (ext={ext}, size={sz} B, exists=true)"),
            None => format!("<redacted> (ext={ext}, exists={})", self.exists),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RedactedFddSummary {
    pub file: RedactedPath,
    pub inserted: bool,
    pub write_protected: bool,
    pub dirty: bool,
}

#[derive(Debug, Clone)]
pub struct RedactedHddSummary {
    pub file: RedactedPath,
    pub mounted: bool,
    pub write_protected: bool,
    pub dirty: bool,
    pub geometry: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RedactedConfigSummary {
    pub config_file_exists: bool,
    pub cpu_model: &'static str,
    pub clock_mhz: f64,
    pub ext_mem_kb: u32,
    pub mem_hole_15m: bool,
    pub io_wait_enabled: bool,
    pub pit_clock_8mhz: bool,
    pub config_dipsw: [u8; 3],
    pub config_memsw: [u8; 8],
    pub enable_sound86: bool,
    pub sound86_irq: u8,
    pub sound86_adpcm: bool,
    pub enable_mpu98ii: bool,
    pub mpu98ii_port: u16,
    pub mpu98ii_irq: u8,
    pub volume: AudioVolumeConfig,
    pub ui_language: &'static str,
    pub mouse_sensitivity: f32,
    pub mouse_input_mode: &'static str,
    pub soft_keyboard_physical_input: bool,
    pub custom_keymap_entries: usize,
    pub bios_rom: RedactedPath,
    pub itf_rom: RedactedPath,
    pub font_rom: RedactedPath,
    pub sound_rom: RedactedPath,
    pub sasi_rom: RedactedPath,
    pub midi_sf2: RedactedPath,
    pub keymap_file: RedactedPath,
    pub fdd: [RedactedFddSummary; 2],
    pub hdd: [RedactedHddSummary; 2],
}

impl RedactedConfigSummary {
    pub fn from_runtime(
        config_path: &Path,
        cfg: &EditableConfig,
        status: &EmuStatusSnapshot,
    ) -> Self {
        let p = &cfg.machine.pc98;
        let fdd_entries = [p.fd0.as_deref(), p.fd1.as_deref()];
        let hdd_entries = [p.hd0.as_deref(), p.hd1.as_deref()];

        let fdd = std::array::from_fn(|i| {
            let file = match status.fdd[i].path.as_deref() {
                Some(path) => RedactedPath::from_resolved_path(path),
                None => RedactedPath::from_entry(config_path, fdd_entries[i]),
            };
            RedactedFddSummary {
                file,
                inserted: status.fdd[i].inserted,
                write_protected: status.fdd[i].write_protected,
                dirty: status.fdd[i].dirty,
            }
        });

        let hdd = std::array::from_fn(|i| {
            let file = match status.hdd[i].path.as_deref() {
                Some(path) => RedactedPath::from_resolved_path(path),
                None => RedactedPath::from_entry(config_path, hdd_entries[i]),
            };
            let geometry = status.hdd[i].geometry.map(|g| {
                format!(
                    "{} {} {} ({}C x {}H x {}S x {}B)",
                    g.interface.label(),
                    g.format.label(),
                    g.capacity_label(),
                    g.cylinders,
                    g.surfaces,
                    g.sectors,
                    g.sector_size
                )
            });
            RedactedHddSummary {
                file,
                mounted: status.hdd[i].mounted,
                write_protected: status.hdd[i].write_protected,
                dirty: status.hdd[i].dirty,
                geometry,
            }
        });

        Self {
            config_file_exists: config_path.is_file(),
            cpu_model: p.cpu.label(),
            clock_mhz: status.clock_mhz,
            ext_mem_kb: p.ext_mem_kb,
            mem_hole_15m: p.mem_hole_15m,
            io_wait_enabled: p.io_wait_enabled,
            pit_clock_8mhz: p.pit_clock_8mhz,
            config_dipsw: p.dipsw,
            config_memsw: p.memsw,
            enable_sound86: p.enable_sound86,
            sound86_irq: p.sound86_irq,
            sound86_adpcm: p.sound86_adpcm,
            enable_mpu98ii: p.enable_mpu98ii,
            mpu98ii_port: p.mpu98ii_port,
            mpu98ii_irq: p.mpu98ii_irq,
            volume: p.volume,
            ui_language: cfg.ui.language.config_str(),
            mouse_sensitivity: cfg.ui.mouse_sensitivity,
            mouse_input_mode: cfg.ui.mouse_input_mode.config_str(),
            soft_keyboard_physical_input: cfg.ui.soft_keyboard_physical_input,
            custom_keymap_entries: cfg.ui.keymap.len(),
            bios_rom: RedactedPath::from_entry(config_path, p.bios_rom.as_deref()),
            itf_rom: RedactedPath::from_entry(config_path, p.itf_rom.as_deref()),
            font_rom: RedactedPath::from_entry(config_path, p.font_rom.as_deref()),
            sound_rom: RedactedPath::from_entry(config_path, p.sound_rom.as_deref()),
            sasi_rom: RedactedPath::from_entry(config_path, p.sasi_rom.as_deref()),
            midi_sf2: RedactedPath::from_entry(config_path, p.midi_sf2.as_deref()),
            keymap_file: RedactedPath::from_entry(config_path, cfg.ui.keymap_file.as_deref()),
            fdd,
            hdd,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiagnosticMetadata {
    pub app_name: &'static str,
    pub app_version: &'static str,
    pub build_profile: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub generated_at_utc: String,
}

impl DiagnosticMetadata {
    pub fn current() -> Self {
        Self {
            app_name: "QuteBee-Debug",
            app_version: env!("CARGO_PKG_VERSION"),
            build_profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            generated_at_utc: chrono::Utc::now().to_rfc3339(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiagnosticReport {
    pub meta: DiagnosticMetadata,
    pub config: RedactedConfigSummary,
    pub capture: DiagnosticCapture,
}

impl DiagnosticReport {
    pub fn new(
        config_path: &Path,
        cfg: &EditableConfig,
        status: &EmuStatusSnapshot,
        capture: DiagnosticCapture,
    ) -> Self {
        Self {
            meta: DiagnosticMetadata::current(),
            config: RedactedConfigSummary::from_runtime(config_path, cfg, status),
            capture,
        }
    }

    pub fn format(&self, fmt: DiagnosticFormat) -> String {
        match fmt {
            DiagnosticFormat::Text => self.to_text(),
            DiagnosticFormat::Json => self.to_json(),
        }
    }

    pub fn save_atomic(&self, path: &Path, fmt: DiagnosticFormat) -> Result<()> {
        let content = self.format(fmt);
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if !parent.exists() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create directory {}", parent.display()))?;
        }
        let tmp = generate_temp_path_for(path, "qutebee_diag");
        fs::write(&tmp, content.as_bytes())
            .with_context(|| format!("Failed to write temporary file {}", tmp.display()))?;
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(err).with_context(|| format!("Failed to save {}", path.display()));
        }
        Ok(())
    }

    pub fn to_text(&self) -> String {
        let mut out = String::with_capacity(8192);
        let s = &self.capture.snapshot;
        let c = &self.config;

        let _ = writeln!(
            out,
            "================================================================================"
        );
        let _ = writeln!(
            out,
            " {} v{} Diagnostic Report (ABI v{})",
            self.meta.app_name, self.meta.app_version, self.capture.abi_version
        );
        let _ = writeln!(
            out,
            "================================================================================\n"
        );

        let _ = writeln!(out, "## 1. Environment & Metadata");
        let _ = writeln!(out, "  generated_at_utc : {}", self.meta.generated_at_utc);
        let _ = writeln!(out, "  build_profile    : {}", self.meta.build_profile);
        let _ = writeln!(
            out,
            "  os / arch        : {} / {}",
            self.meta.os, self.meta.arch
        );
        let _ = writeln!(out, "  frame_number     : {}", s.frame_number);
        let _ = writeln!(out, "  total_cycles     : {}", s.total_cycles);
        let _ = writeln!(out, "  cpu_freq_hz      : {}", s.cpu_freq_hz);
        let _ = writeln!(out, "  target_fps_hz    : {:.4}\n", s.target_frame_rate_hz);

        let _ = writeln!(out, "## 2. Configuration Summary (Paths Redacted)");
        let _ = writeln!(out, "  config_file_exists : {}", c.config_file_exists);
        let _ = writeln!(out, "  cpu_model          : {}", c.cpu_model);
        let _ = writeln!(out, "  clock_mhz          : {:.1}", c.clock_mhz);
        let _ = writeln!(
            out,
            "  ext_mem_kb         : {} (mem_hole_15m={})",
            c.ext_mem_kb, c.mem_hole_15m
        );
        let _ = writeln!(
            out,
            "  timing             : io_wait={} pit_8mhz={}",
            c.io_wait_enabled, c.pit_clock_8mhz
        );
        let _ = writeln!(
            out,
            "  sound86            : enabled={} irq={} adpcm={}",
            c.enable_sound86, c.sound86_irq, c.sound86_adpcm
        );
        let _ = writeln!(
            out,
            "  mpu98ii            : enabled={} port=0x{:04X} irq={}",
            c.enable_mpu98ii, c.mpu98ii_port, c.mpu98ii_irq
        );
        let _ = writeln!(
            out,
            "  volume             : master={:.2} opna={:.2} pcm86={:.2} beep={:.2} midi={:.2}",
            c.volume.master, c.volume.opna, c.volume.pcm86, c.volume.beep, c.volume.midi
        );
        let _ = writeln!(
            out,
            "  ui                 : lang={} mouse_sens={:.2} mouse_mode={} soft_kbd_phys={} custom_keys={}",
            c.ui_language,
            c.mouse_sensitivity,
            c.mouse_input_mode,
            c.soft_keyboard_physical_input,
            c.custom_keymap_entries
        );
        let _ = writeln!(out, "  rom.bios           : {}", c.bios_rom.display_text());
        let _ = writeln!(out, "  rom.itf            : {}", c.itf_rom.display_text());
        let _ = writeln!(out, "  rom.font           : {}", c.font_rom.display_text());
        let _ = writeln!(out, "  rom.sound          : {}", c.sound_rom.display_text());
        let _ = writeln!(out, "  rom.sasi           : {}", c.sasi_rom.display_text());
        let _ = writeln!(out, "  midi.sf2           : {}", c.midi_sf2.display_text());
        let _ = writeln!(
            out,
            "  ui.keymap_file     : {}",
            c.keymap_file.display_text()
        );
        for (i, fd) in c.fdd.iter().enumerate() {
            let _ = writeln!(
                out,
                "  fdd{}               : {} [inserted={} wp={} dirty={}]",
                i + 1,
                fd.file.display_text(),
                fd.inserted,
                fd.write_protected,
                fd.dirty
            );
        }
        for (i, hd) in c.hdd.iter().enumerate() {
            let geom = hd.geometry.as_deref().unwrap_or("none");
            let _ = writeln!(
                out,
                "  hdd{}               : {} [mounted={} wp={} dirty={} geom={}]",
                i + 1,
                hd.file.display_text(),
                hd.mounted,
                hd.write_protected,
                hd.dirty,
                geom
            );
        }
        let _ = writeln!(out);

        let _ = writeln!(out, "## 3. DIP Switches & Memory Switches");
        let _ = writeln!(
            out,
            "  runtime_dipsw : [{:02X}, {:02X}, {:02X}]",
            s.sys_io.dipsw[0], s.sys_io.dipsw[1], s.sys_io.dipsw[2]
        );
        let _ = writeln!(
            out,
            "  config_dipsw  : [{:02X}, {:02X}, {:02X}]",
            c.config_dipsw[0], c.config_dipsw[1], c.config_dipsw[2]
        );
        let _ = writeln!(out, "  runtime_memsw : {:02X?}", s.sys_io.memsw);
        let _ = writeln!(out, "  config_memsw  : {:02X?}\n", c.config_memsw);

        let _ = writeln!(out, "## 4. Chipset & CPU Snapshot");
        let cpu = &s.cpu;
        let cpu_name = if cpu.cpu_model == CPU_MODEL_I286 {
            "80286"
        } else {
            "V30"
        };
        let _ = writeln!(
            out,
            "  CPU     : model={} CS:IP={:04X}:{:04X} (phys=0x{:06X}) FLAGS={:04X} PM={} HLT={} MSW={:04X}",
            cpu_name, cpu.cs, cpu.ip, cpu.phys_pc, cpu.flags, cpu.protected_mode, cpu.hlt_state, cpu.msw
        );
        let _ = writeln!(
            out,
            "            AX={:04X} BX={:04X} CX={:04X} DX={:04X} SP={:04X} BP={:04X} SI={:04X} DI={:04X}",
            cpu.ax, cpu.bx, cpu.cx, cpu.dx, cpu.sp, cpu.bp, cpu.si, cpu.di
        );
        let _ = writeln!(
            out,
            "            DS={:04X} ES={:04X} SS={:04X} GDTR={:06X}/{:04X} IDTR={:06X}/{:04X}",
            cpu.ds, cpu.es, cpu.ss, cpu.gdtr.base, cpu.gdtr.limit, cpu.idtr.base, cpu.idtr.limit
        );
        let _ = writeln!(
            out,
            "  SysIO   : itf={} a20={} nmi={} hole15m={} ext_kb={} bank80={:02X} bankA0={:02X} msw_en={}",
            s.sys_io.itf_bank,
            s.sys_io.a20_enabled,
            s.sys_io.nmi_enabled,
            s.sys_io.mem_hole_15m,
            s.sys_io.ext_mem_kb,
            s.sys_io.bank_80000,
            s.sys_io.bank_a0000,
            s.sys_io.msw_accessable
        );
        let _ = writeln!(
            out,
            "  PIC     : master(IMR={:02X} IRR={:02X} ISR={:02X}) slave(IMR={:02X} IRR={:02X} ISR={:02X})",
            s.pic.master.imr, s.pic.master.irr, s.pic.master.isr,
            s.pic.slave.imr, s.pic.slave.irr, s.pic.slave.isr
        );
        let _ = writeln!(
            out,
            "  PIT     : base={:.1}Hz is_8mhz={} ch0(m={} rel={} cnt={}) ch1(m={} rel={} out={}) ch2(m={} rel={})",
            s.pit.base_freq_hz,
            s.pit.is_8mhz,
            s.pit.channels[0].mode,
            s.pit.channels[0].reload,
            s.pit.channels[0].counter,
            s.pit.channels[1].mode,
            s.pit.channels[1].reload,
            s.pit.channels[1].output,
            s.pit.channels[2].mode,
            s.pit.channels[2].reload
        );
        let _ = writeln!(
            out,
            "  DMAC    : cmd={:02X} disabled={} 1mb_bound={} ch0(addr={:06X} cnt={:04X} msk={}) ch2(addr={:06X} cnt={:04X} msk={})",
            s.dmac.command,
            s.dmac.controller_disabled,
            s.dmac.dma_1mb_boundary,
            s.dmac.channels[0].addr,
            s.dmac.channels[0].count,
            s.dmac.channels[0].masked,
            s.dmac.channels[2].addr,
            s.dmac.channels[2].count,
            s.dmac.channels[2].masked
        );
        let _ = writeln!(
            out,
            "  GDC     : scanline={}/{} vfreq={:.2}Hz hfreq={:.1}Hz mode_ff1={:02X} mode_ff2={:02X} disp_en=(M:{} S:{}) grcg={:02X} egc_en={}",
            s.gdc.scanline,
            s.gdc.v_total,
            s.gdc.v_freq_hz,
            s.gdc.h_freq_hz,
            s.gdc.mode_ff1,
            s.gdc.mode_ff2,
            s.gdc.master.display_enabled,
            s.gdc.slave.display_enabled,
            s.gdc.grcg.modereg,
            s.gdc.egc.enabled
        );
        let _ = writeln!(out, "  C-Bus   : {} active slot(s)", s.cbus.slot_count);
        for slot in s.cbus.slots.iter().take(s.cbus.slot_count as usize) {
            let irq_str = if slot.irq == SNAPSHOT_NONE_U8 {
                "-".to_string()
            } else {
                slot.irq.to_string()
            };
            let _ = writeln!(
                out,
                "            slot#{} kind={} en={} irq={} ports=0x{:04X}..=0x{:04X} ({}) ext_rom=0x{:05X}+0x{:X}",
                slot.slot_id,
                cbus_kind_name(slot.kind),
                slot.enabled,
                irq_str,
                slot.port_first,
                slot.port_last,
                slot.port_count,
                slot.ext_rom_base,
                slot.ext_rom_size
            );
        }
        let _ = writeln!(out, "\n### Live Device Summary");
        let _ = writeln!(out, "{}\n", self.capture.devices_summary);

        let _ = writeln!(out, "## 5. Recent Execution & I/O Profile");
        if let Some(ref prof) = self.capture.profile {
            let hlt_pct = if prof.total_cycles > 0 {
                (prof.hlt_cycles as f64 / prof.total_cycles as f64) * 100.0
            } else {
                0.0
            };
            let _ = writeln!(
                out,
                "  window_frames={} total_cycles={} instructions={} hlt_cycles={} ({:.1}%, {} ticks)",
                prof.window_frames,
                prof.total_cycles,
                prof.executed_instructions,
                prof.hlt_cycles,
                hlt_pct,
                prof.hlt_loops
            );
            let _ = writeln!(out, "\n### IRQ Activity Delta");
            for (i, label) in IRQ_LABELS.iter().enumerate() {
                if prof.irq_raised_delta[i] > 0 || prof.irq_delivered_delta[i] > 0 {
                    let _ = writeln!(
                        out,
                        "  {:<20} raised={:<8} delivered={}",
                        label, prof.irq_raised_delta[i], prof.irq_delivered_delta[i]
                    );
                }
            }
            let _ = writeln!(out, "\n### Top I/O Port Accesses ({})", prof.top_io.len());
            for io in &prof.top_io {
                let dir = if io.is_write { "OUT" } else { "IN " };
                let _ = writeln!(
                    out,
                    "  0x{:04X} {} count={:<9} first=0x{:04X} last=0x{:04X} target={}",
                    io.port,
                    dir,
                    io.count,
                    io.first_val,
                    io.last_val,
                    io_target_label(io.target)
                );
            }
            let _ = writeln!(
                out,
                "\n### Unmapped I/O Port Accesses ({})",
                prof.unmapped_io.len()
            );
            for io in &prof.unmapped_io {
                let dir = if io.is_write { "OUT" } else { "IN " };
                let _ = writeln!(
                    out,
                    "  0x{:04X} {} count={} first=0x{:04X} last=0x{:04X}",
                    io.port, dir, io.count, io.first_val, io.last_val
                );
            }
            let _ = writeln!(out, "\n### Top Hotspot CS:IP ({})", prof.top_hotspots.len());
            for (idx, hs) in prof.top_hotspots.iter().take(10).enumerate() {
                let _ = writeln!(
                    out,
                    "  #{:02} {:04X}:{:04X} count={:<9} bytes=[{:02X} {:02X} {:02X}]",
                    idx + 1,
                    hs.cs,
                    hs.ip,
                    hs.count,
                    hs.bytes[0],
                    hs.bytes[1],
                    hs.bytes[2]
                );
            }
            let _ = writeln!(
                out,
                "\n### Top Software INT Calls ({})",
                prof.top_soft_ints.len()
            );
            for si in &prof.top_soft_ints {
                let _ = writeln!(
                    out,
                    "  INT {:02X}h (AH={:02X}h) count={}",
                    si.int_num, si.ah, si.count
                );
            }
        } else {
            let _ = writeln!(out, "  (instant snapshot — no profiling window captured)");
        }
        let _ = writeln!(out);

        let _ = writeln!(out, "## 6. Text Screen (UTF-8)");
        if self.capture.text_screen_utf8.is_empty() {
            let _ = writeln!(out, "  (text display disabled or empty)");
        } else {
            for line in self.capture.text_screen_utf8.lines() {
                let _ = writeln!(out, "  |{line}");
            }
        }

        out
    }

    /// Serializes the full diagnostic report as strict RFC 8259 pretty-printed JSON.
    pub fn to_json(&self) -> String {
        let mut j = JsonWriter::new();
        let s = &self.capture.snapshot;
        let c = &self.config;

        j.begin_obj();
        j.field_str("schema", "qutebee.diagnostic.v1");
        j.field_u64("snapshot_abi_version", u64::from(self.capture.abi_version));

        // metadata
        j.key("metadata");
        j.begin_obj();
        j.field_str("app_name", self.meta.app_name);
        j.field_str("app_version", self.meta.app_version);
        j.field_str("build_profile", self.meta.build_profile);
        j.field_str("os", self.meta.os);
        j.field_str("arch", self.meta.arch);
        j.field_str("generated_at_utc", &self.meta.generated_at_utc);
        j.end_obj();

        // redacted config
        j.key("config");
        j.begin_obj();
        j.field_bool("config_file_exists", c.config_file_exists);
        j.field_str("cpu_model", c.cpu_model);
        j.field_f64("clock_mhz", c.clock_mhz);
        j.field_u64("ext_mem_kb", u64::from(c.ext_mem_kb));
        j.field_bool("mem_hole_15m", c.mem_hole_15m);
        j.field_bool("io_wait_enabled", c.io_wait_enabled);
        j.field_bool("pit_clock_8mhz", c.pit_clock_8mhz);
        j.field_u8_array("dipsw", &c.config_dipsw);
        j.field_u8_array("memsw", &c.config_memsw);
        j.field_bool("enable_sound86", c.enable_sound86);
        j.field_u64("sound86_irq", u64::from(c.sound86_irq));
        j.field_bool("sound86_adpcm", c.sound86_adpcm);
        j.field_bool("enable_mpu98ii", c.enable_mpu98ii);
        j.field_u64("mpu98ii_port", u64::from(c.mpu98ii_port));
        j.field_u64("mpu98ii_irq", u64::from(c.mpu98ii_irq));
        j.key("volume");
        j.begin_obj();
        j.field_f64("master", f64::from(c.volume.master));
        j.field_f64("opna", f64::from(c.volume.opna));
        j.field_f64("pcm86", f64::from(c.volume.pcm86));
        j.field_f64("beep", f64::from(c.volume.beep));
        j.field_f64("midi", f64::from(c.volume.midi));
        j.end_obj();
        j.key("ui");
        j.begin_obj();
        j.field_str("language", c.ui_language);
        j.field_f64("mouse_sensitivity", f64::from(c.mouse_sensitivity));
        j.field_str("mouse_input_mode", c.mouse_input_mode);
        j.field_bool(
            "soft_keyboard_physical_input",
            c.soft_keyboard_physical_input,
        );
        j.field_u64("custom_keymap_entries", c.custom_keymap_entries as u64);
        j.key("keymap_file");
        write_redacted_path_json(&mut j, &c.keymap_file);
        j.end_obj();
        j.key("roms");
        j.begin_obj();
        j.key("bios");
        write_redacted_path_json(&mut j, &c.bios_rom);
        j.key("itf");
        write_redacted_path_json(&mut j, &c.itf_rom);
        j.key("font");
        write_redacted_path_json(&mut j, &c.font_rom);
        j.key("sound");
        write_redacted_path_json(&mut j, &c.sound_rom);
        j.key("sasi");
        write_redacted_path_json(&mut j, &c.sasi_rom);
        j.end_obj();
        j.key("midi_sf2");
        write_redacted_path_json(&mut j, &c.midi_sf2);
        j.key("fdd");
        j.begin_arr();
        for fd in &c.fdd {
            j.begin_obj();
            j.key("file");
            write_redacted_path_json(&mut j, &fd.file);
            j.field_bool("inserted", fd.inserted);
            j.field_bool("write_protected", fd.write_protected);
            j.field_bool("dirty", fd.dirty);
            j.end_obj();
        }
        j.end_arr();
        j.key("hdd");
        j.begin_arr();
        for hd in &c.hdd {
            j.begin_obj();
            j.key("file");
            write_redacted_path_json(&mut j, &hd.file);
            j.field_bool("mounted", hd.mounted);
            j.field_bool("write_protected", hd.write_protected);
            j.field_bool("dirty", hd.dirty);
            j.field_opt_str("geometry", hd.geometry.as_deref());
            j.end_obj();
        }
        j.end_arr();
        j.end_obj();

        // system snapshot
        j.key("snapshot");
        j.begin_obj();
        j.field_u64("frame_number", s.frame_number);
        j.field_u64("total_cycles", s.total_cycles);
        j.field_u64("cpu_freq_hz", s.cpu_freq_hz);
        j.field_f64("target_frame_rate_hz", s.target_frame_rate_hz);
        j.field_bool("io_wait_enabled", s.io_wait_enabled != 0);

        j.key("cpu");
        j.begin_obj();
        j.field_str(
            "model",
            if s.cpu.cpu_model == CPU_MODEL_I286 {
                "80286"
            } else {
                "V30"
            },
        );
        j.field_u64("ax", u64::from(s.cpu.ax));
        j.field_u64("bx", u64::from(s.cpu.bx));
        j.field_u64("cx", u64::from(s.cpu.cx));
        j.field_u64("dx", u64::from(s.cpu.dx));
        j.field_u64("sp", u64::from(s.cpu.sp));
        j.field_u64("bp", u64::from(s.cpu.bp));
        j.field_u64("si", u64::from(s.cpu.si));
        j.field_u64("di", u64::from(s.cpu.di));
        j.field_u64("cs", u64::from(s.cpu.cs));
        j.field_u64("ds", u64::from(s.cpu.ds));
        j.field_u64("es", u64::from(s.cpu.es));
        j.field_u64("ss", u64::from(s.cpu.ss));
        j.field_u64("ip", u64::from(s.cpu.ip));
        j.field_u64("phys_pc", u64::from(s.cpu.phys_pc));
        j.field_u64("flags", u64::from(s.cpu.flags));
        j.field_u64("msw", u64::from(s.cpu.msw));
        j.field_bool("protected_mode", s.cpu.protected_mode != 0);
        j.field_bool("hlt_state", s.cpu.hlt_state != 0);
        j.field_u64("cycles", s.cpu.cycles);
        j.end_obj();

        j.key("sys_io");
        j.begin_obj();
        j.field_u8_array("dipsw", &s.sys_io.dipsw);
        j.field_u8_array("memsw", &s.sys_io.memsw);
        j.field_bool("nmi_enabled", s.sys_io.nmi_enabled != 0);
        j.field_bool("a20_enabled", s.sys_io.a20_enabled != 0);
        j.field_bool("itf_bank", s.sys_io.itf_bank != 0);
        j.field_bool("mem_hole_15m", s.sys_io.mem_hole_15m != 0);
        j.field_u64("bank_80000", u64::from(s.sys_io.bank_80000));
        j.field_u64("bank_a0000", u64::from(s.sys_io.bank_a0000));
        j.field_u64("ext_mem_kb", u64::from(s.sys_io.ext_mem_kb));
        j.field_bool("msw_accessable", s.sys_io.msw_accessable != 0);
        j.end_obj();

        j.key("pic");
        j.begin_obj();
        j.key("master");
        j.begin_obj();
        j.field_u64("imr", u64::from(s.pic.master.imr));
        j.field_u64("irr", u64::from(s.pic.master.irr));
        j.field_u64("isr", u64::from(s.pic.master.isr));
        j.field_u64("irq_line", u64::from(s.pic.master.irq_line));
        j.end_obj();
        j.key("slave");
        j.begin_obj();
        j.field_u64("imr", u64::from(s.pic.slave.imr));
        j.field_u64("irr", u64::from(s.pic.slave.irr));
        j.field_u64("isr", u64::from(s.pic.slave.isr));
        j.field_u64("irq_line", u64::from(s.pic.slave.irq_line));
        j.end_obj();
        j.field_u64_array("irq_raised", &s.pic.irq_raised);
        j.field_u64_array("irq_delivered", &s.pic.irq_delivered);
        j.end_obj();

        j.key("pit");
        j.begin_obj();
        j.field_f64("base_freq_hz", s.pit.base_freq_hz);
        j.field_bool("is_8mhz", s.pit.is_8mhz != 0);
        j.key("channels");
        j.begin_arr();
        for ch in &s.pit.channels {
            j.begin_obj();
            j.field_u64("mode", u64::from(ch.mode));
            j.field_u64("reload", u64::from(ch.reload));
            j.field_i64("counter", i64::from(ch.counter));
            j.field_bool("output", ch.output != 0);
            j.field_bool("active", ch.active != 0);
            j.end_obj();
        }
        j.end_arr();
        j.end_obj();

        j.key("dmac");
        j.begin_obj();
        j.field_u64("command", u64::from(s.dmac.command));
        j.field_bool("controller_disabled", s.dmac.controller_disabled != 0);
        j.field_bool("dma_1mb_boundary", s.dmac.dma_1mb_boundary != 0);
        j.key("channels");
        j.begin_arr();
        for ch in &s.dmac.channels {
            j.begin_obj();
            j.field_u64("page", u64::from(ch.page));
            j.field_u64("addr", u64::from(ch.addr));
            j.field_u64("count", u64::from(ch.count));
            j.field_u64("mode", u64::from(ch.mode));
            j.field_bool("masked", ch.masked != 0);
            j.field_bool("dreq", ch.dreq != 0);
            j.end_obj();
        }
        j.end_arr();
        j.end_obj();

        j.key("gdc");
        j.begin_obj();
        j.field_u64("scanline", u64::from(s.gdc.scanline));
        j.field_u64("v_total", u64::from(s.gdc.v_total));
        j.field_f64("h_freq_hz", s.gdc.h_freq_hz);
        j.field_f64("v_freq_hz", s.gdc.v_freq_hz);
        j.field_u64("mode_ff1", u64::from(s.gdc.mode_ff1));
        j.field_u64("mode_ff2", u64::from(s.gdc.mode_ff2));
        j.field_bool("master_display_enabled", s.gdc.master.display_enabled != 0);
        j.field_bool("slave_display_enabled", s.gdc.slave.display_enabled != 0);
        j.field_u64("grcg_modereg", u64::from(s.gdc.grcg.modereg));
        j.field_bool("egc_enabled", s.gdc.egc.enabled != 0);
        j.end_obj();

        j.key("cbus");
        j.begin_obj();
        j.field_u64("slot_count", u64::from(s.cbus.slot_count));
        j.key("slots");
        j.begin_arr();
        for slot in s.cbus.slots.iter().take(s.cbus.slot_count as usize) {
            write_cbus_slot_json(&mut j, slot);
        }
        j.end_arr();
        j.key("sound86");
        j.begin_obj();
        j.field_bool("enabled", s.cbus.sound86.enabled != 0);
        j.field_u64("irq", u64::from(s.cbus.sound86.irq));
        j.field_u64("opna_status", u64::from(s.cbus.sound86.opna_status));
        j.field_i64("pcm86_realbuf", i64::from(s.cbus.sound86.pcm86_realbuf));
        j.end_obj();
        j.key("mpu98ii");
        j.begin_obj();
        j.field_bool("enabled", s.cbus.mpu98ii.enabled != 0);
        j.field_u64("base_port", u64::from(s.cbus.mpu98ii.base_port));
        j.field_u64("irq", u64::from(s.cbus.mpu98ii.irq));
        j.field_bool("uart_mode", s.cbus.mpu98ii.uart_mode != 0);
        j.field_u64("midi_mode", u64::from(s.cbus.mpu98ii.midi_mode));
        j.field_bool("sf2_loaded", s.cbus.mpu98ii.sf2_loaded != 0);
        j.end_obj();
        j.end_obj();

        j.field_str("devices_summary", &self.capture.devices_summary);
        j.end_obj();

        // profile
        j.key("profile");
        if let Some(ref prof) = self.capture.profile {
            j.begin_obj();
            j.field_u64("window_frames", u64::from(prof.window_frames));
            j.field_u64("total_cycles", prof.total_cycles);
            j.field_u64("executed_instructions", prof.executed_instructions);
            j.field_u64("hlt_cycles", prof.hlt_cycles);
            j.field_u64("hlt_loops", prof.hlt_loops);
            j.field_u64_array("irq_raised_delta", &prof.irq_raised_delta);
            j.field_u64_array("irq_delivered_delta", &prof.irq_delivered_delta);
            j.key("top_io");
            j.begin_arr();
            for io in &prof.top_io {
                write_io_entry_json(&mut j, io);
            }
            j.end_arr();
            j.key("unmapped_io");
            j.begin_arr();
            for io in &prof.unmapped_io {
                write_io_entry_json(&mut j, io);
            }
            j.end_arr();
            j.key("top_hotspots");
            j.begin_arr();
            for hs in &prof.top_hotspots {
                j.begin_obj();
                j.field_u64("cs", u64::from(hs.cs));
                j.field_u64("ip", u64::from(hs.ip));
                j.field_u64("count", hs.count);
                j.field_u8_array("bytes", &hs.bytes);
                j.end_obj();
            }
            j.end_arr();
            j.key("top_soft_ints");
            j.begin_arr();
            for si in &prof.top_soft_ints {
                j.begin_obj();
                j.field_u64("int_num", u64::from(si.int_num));
                j.field_u64("ah", u64::from(si.ah));
                j.field_u64("count", si.count);
                j.end_obj();
            }
            j.end_arr();
            j.end_obj();
        } else {
            j.val_null();
        }

        // text screen
        j.key("text_screen");
        j.begin_obj();
        j.field_str("utf8", &self.capture.text_screen_utf8);
        j.key("all_lines");
        j.begin_arr();
        for line in &self.capture.text_screen_all_lines {
            j.val_str(line);
        }
        j.end_arr();
        j.end_obj();

        j.end_obj();
        j.finish()
    }
}

/// Minimal zero-dependency RFC 8259 pretty JSON writer.
struct JsonWriter {
    buf: String,
    depth: usize,
    needs_comma: Vec<bool>,
    expecting_value: bool,
}

impl JsonWriter {
    fn new() -> Self {
        Self {
            buf: String::with_capacity(8192),
            depth: 0,
            needs_comma: Vec::new(),
            expecting_value: false,
        }
    }

    fn finish(mut self) -> String {
        self.buf.push('\n');
        self.buf
    }

    fn push_indent(&mut self) {
        for _ in 0..self.depth {
            self.buf.push_str("  ");
        }
    }

    fn before_element(&mut self) {
        if self.expecting_value {
            self.expecting_value = false;
            return;
        }
        if self.needs_comma.is_empty() {
            return;
        }
        if let Some(comma) = self.needs_comma.last_mut() {
            if *comma {
                self.buf.push(',');
            }
            self.buf.push('\n');
            *comma = true;
        }
        self.push_indent();
    }

    fn begin_obj(&mut self) {
        self.before_element();
        self.buf.push('{');
        self.depth += 1;
        self.needs_comma.push(false);
    }

    fn end_obj(&mut self) {
        let had_items = self.needs_comma.pop().unwrap_or(false);
        self.depth = self.depth.saturating_sub(1);
        if had_items {
            self.buf.push('\n');
            self.push_indent();
        }
        self.buf.push('}');
    }

    fn begin_arr(&mut self) {
        self.before_element();
        self.buf.push('[');
        self.depth += 1;
        self.needs_comma.push(false);
    }

    fn end_arr(&mut self) {
        let had_items = self.needs_comma.pop().unwrap_or(false);
        self.depth = self.depth.saturating_sub(1);
        if had_items {
            self.buf.push('\n');
            self.push_indent();
        }
        self.buf.push(']');
    }

    fn key(&mut self, k: &str) {
        self.before_element();
        write_json_escaped(&mut self.buf, k);
        self.buf.push_str(": ");
        self.expecting_value = true;
    }

    fn val_str(&mut self, v: &str) {
        self.before_element();
        write_json_escaped(&mut self.buf, v);
    }

    fn val_null(&mut self) {
        self.before_element();
        self.buf.push_str("null");
    }

    fn field_str(&mut self, k: &str, v: &str) {
        self.key(k);
        self.val_str(v);
    }

    fn field_opt_str(&mut self, k: &str, v: Option<&str>) {
        self.key(k);
        match v {
            Some(s) => self.val_str(s),
            None => self.val_null(),
        }
    }

    fn field_bool(&mut self, k: &str, v: bool) {
        self.key(k);
        self.before_element();
        self.buf.push_str(if v { "true" } else { "false" });
    }

    fn field_u64(&mut self, k: &str, v: u64) {
        self.key(k);
        self.before_element();
        let _ = write!(self.buf, "{v}");
    }

    fn field_opt_u64(&mut self, k: &str, v: Option<u64>) {
        self.key(k);
        match v {
            Some(n) => {
                self.before_element();
                let _ = write!(self.buf, "{n}");
            }
            None => self.val_null(),
        }
    }

    fn field_i64(&mut self, k: &str, v: i64) {
        self.key(k);
        self.before_element();
        let _ = write!(self.buf, "{v}");
    }

    fn field_f64(&mut self, k: &str, v: f64) {
        self.key(k);
        self.before_element();
        if v.is_finite() {
            let _ = write!(self.buf, "{v}");
        } else {
            self.buf.push_str("null");
        }
    }

    fn field_u8_array(&mut self, k: &str, slice: &[u8]) {
        self.key(k);
        self.before_element();
        self.buf.push('[');
        for (i, &v) in slice.iter().enumerate() {
            if i > 0 {
                self.buf.push_str(", ");
            }
            let _ = write!(self.buf, "{v}");
        }
        self.buf.push(']');
    }

    fn field_u64_array(&mut self, k: &str, slice: &[u64]) {
        self.key(k);
        self.before_element();
        self.buf.push('[');
        for (i, &v) in slice.iter().enumerate() {
            if i > 0 {
                self.buf.push_str(", ");
            }
            let _ = write!(self.buf, "{v}");
        }
        self.buf.push(']');
    }
}

fn cbus_kind_name(kind: u8) -> &'static str {
    match kind {
        CBUS_KIND_EMPTY => "empty",
        CBUS_KIND_SOUND86 => "sound86",
        CBUS_KIND_SASI => "sasi",
        CBUS_KIND_IDE => "ide",
        CBUS_KIND_MPU98II => "mpu98ii",
        CBUS_KIND_CUSTOM => "custom",
        _ => "unknown",
    }
}

fn io_target_label(target: IoTarget) -> String {
    match target {
        IoTarget::Onboard => "onboard".to_string(),
        IoTarget::Cbus(slot) => format!("cbus#{slot}"),
        IoTarget::Unmapped => "unmapped".to_string(),
    }
}

fn write_redacted_path_json(j: &mut JsonWriter, rp: &RedactedPath) {
    j.begin_obj();
    j.field_bool("configured", rp.configured);
    j.field_bool("exists", rp.exists);
    j.field_opt_str("extension", rp.extension.as_deref());
    j.field_opt_u64("size_bytes", rp.size_bytes);
    j.end_obj();
}

fn write_cbus_slot_json(j: &mut JsonWriter, slot: &CbusSlotSnapshot) {
    j.begin_obj();
    j.field_u64("slot_id", u64::from(slot.slot_id));
    j.field_str("kind", cbus_kind_name(slot.kind));
    j.field_bool("enabled", slot.enabled != 0);
    j.field_opt_u64(
        "irq",
        (slot.irq != SNAPSHOT_NONE_U8).then_some(u64::from(slot.irq)),
    );
    j.field_u64("port_first", u64::from(slot.port_first));
    j.field_u64("port_last", u64::from(slot.port_last));
    j.field_u64("port_count", u64::from(slot.port_count));
    j.field_u64("ext_rom_base", u64::from(slot.ext_rom_base));
    j.field_u64("ext_rom_size", u64::from(slot.ext_rom_size));
    j.end_obj();
}

fn write_io_entry_json(j: &mut JsonWriter, io: &DiagnosticIoEntry) {
    j.begin_obj();
    j.field_u64("port", u64::from(io.port));
    j.field_str("dir", if io.is_write { "OUT" } else { "IN" });
    j.field_u64("count", io.count);
    j.field_u64("first_val", u64::from(io.first_val));
    j.field_u64("last_val", u64::from(io.last_val));
    j.field_str("target", &io_target_label(io.target));
    j.end_obj();
}

fn write_json_escaped(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use qutebee_core::emu_api::{
        DiagnosticHotspot, DiagnosticProfileSummary, DiagnosticSoftInt, SystemSnapshot,
        SNAPSHOT_ABI_VERSION,
    };
    use std::path::PathBuf;

    fn sample_report() -> DiagnosticReport {
        let mut cfg = EditableConfig::default();
        cfg.machine.pc98.bios_rom = Some("/Users/secret_user/private_roms/my_bios.ROM".to_string());
        cfg.machine.pc98.itf_rom = Some("/Users/secret_user/private_roms/my_itf.rom".to_string());
        cfg.machine.pc98.fd0 = Some("/Users/secret_user/secret_disk_name.fdi".to_string());
        cfg.machine.pc98.midi_sf2 = Some("/Users/secret_user/SoundFonts/Personal.sf2".to_string());
        cfg.ui.keymap_file = Some("/Users/secret_user/my_keymap.toml".to_string());

        let status = EmuStatusSnapshot::default();
        let capture = DiagnosticCapture {
            abi_version: SNAPSHOT_ABI_VERSION,
            snapshot: SystemSnapshot::default(),
            devices_summary: "  PIC     : ok\n  GDC     : ok".to_string(),
            text_screen_utf8: "A>VER\nMS-DOS \"5.0\"\t日本語".to_string(),
            text_screen_all_lines: vec!["A>VER".to_string(), "MS-DOS \"5.0\"\t日本語".to_string()],
            profile: Some(DiagnosticProfileSummary {
                window_frames: 30,
                total_cycles: 500_000,
                executed_instructions: 120_000,
                hlt_cycles: 250_000,
                hlt_loops: 30,
                irq_raised_delta: [1; 16],
                irq_delivered_delta: [1; 16],
                top_hotspots: vec![DiagnosticHotspot {
                    cs: 0xF800,
                    ip: 0x0010,
                    count: 5000,
                    bytes: [0xE4, 0x31, 0x90],
                }],
                top_io: vec![DiagnosticIoEntry {
                    port: 0x0031,
                    is_write: false,
                    count: 42,
                    first_val: 0x63,
                    last_val: 0x63,
                    target: IoTarget::Onboard,
                }],
                unmapped_io: vec![DiagnosticIoEntry {
                    port: 0x9999,
                    is_write: false,
                    count: 1,
                    first_val: 0xFF,
                    last_val: 0xFF,
                    target: IoTarget::Unmapped,
                }],
                top_soft_ints: vec![DiagnosticSoftInt {
                    int_num: 0x21,
                    ah: 0x30,
                    count: 3,
                }],
            }),
        };

        DiagnosticReport::new(
            &PathBuf::from("/Users/secret_user/qutebee/config.toml"),
            &cfg,
            &status,
            capture,
        )
    }

    #[test]
    fn diagnostic_reports_strictly_redact_paths_and_usernames() {
        let report = sample_report();
        let txt = report.to_text();
        let json = report.to_json();

        for secret in [
            "secret_user",
            "private_roms",
            "my_bios",
            "my_itf",
            "secret_disk_name",
            "Personal",
            "my_keymap",
        ] {
            assert!(
                !txt.contains(secret),
                "Text diagnostic report leaked sensitive token '{secret}'"
            );
            assert!(
                !json.contains(secret),
                "JSON diagnostic report leaked sensitive token '{secret}'"
            );
        }

        // Extensions and structured sections remain intact for troubleshooting
        assert!(txt.contains("ext=.rom"));
        assert!(txt.contains("ext=.fdi"));
        assert!(txt.contains("ext=.sf2"));
        assert!(txt.contains("0x0031"));
        assert!(txt.contains("A>VER"));

        assert!(json.contains("\"schema\": \"qutebee.diagnostic.v1\""));
        assert!(json.contains("\"extension\": \".rom\""));
        assert!(json.contains("MS-DOS \\\"5.0\\\"\\t日本語"));
    }

    #[test]
    fn json_output_has_balanced_braces_and_brackets() {
        let json = sample_report().to_json();
        let mut brace_depth = 0i32;
        let mut bracket_depth = 0i32;
        let mut in_string = false;
        let mut escaped = false;

        for ch in json.chars() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
                continue;
            }
            match ch {
                '"' => in_string = true,
                '{' => brace_depth += 1,
                '}' => {
                    brace_depth -= 1;
                    assert!(brace_depth >= 0);
                }
                '[' => bracket_depth += 1,
                ']' => {
                    bracket_depth -= 1;
                    assert!(bracket_depth >= 0);
                }
                _ => {}
            }
        }
        assert!(!in_string);
        assert_eq!(brace_depth, 0);
        assert_eq!(bracket_depth, 0);
    }
}
