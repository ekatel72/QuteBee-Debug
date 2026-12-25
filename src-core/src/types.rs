// SPDX-License-Identifier: GPL-2.0-or-later

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PC98_DEFAULT_SPEED: f64 = 10.0;
pub const PC98_CLOCK_MIN_MHZ: f64 = 5.0;
pub const PC98_CLOCK_MAX_MHZ: f64 = 100.0;
pub const PC98_DEFAULT_FREQUENCY: u64 = 10_000_000;
pub const PC98_FB_WIDTH: u32 = 640;
pub const PC98_FB_HEIGHT: u32 = 400;
/// Standard PC-9801 24.83kHz mode vertical refresh rate (2,631,575 Hz / 106 / 440 ≈ 56.4231 Hz).
pub const PC98_VSYNC_HZ_24K: f64 = 2_631_575.0 / (106.0 * 440.0);
/// Standard PC-9801 15.98kHz mode vertical refresh rate (1,789,772.5 Hz / 112 / 260 ≈ 61.4620 Hz).
pub const PC98_VSYNC_HZ_15K: f64 = 1_789_772.5 / (112.0 * 260.0);
/// Nominal PC-9801 24.83kHz VSYNC frequency (for default pacing).
pub const PC98_VSYNC_HZ: f64 = PC98_VSYNC_HZ_24K;
pub const PC98_BIOS_ROM_SIZE: usize = 0x18000; // 96KB (0xE8000-0xFFFFF)
pub const PC98_ITF_ROM_SIZE: usize = 0x08000; // 32KB (0xF8000-0xFFFFF overlay)
pub const PC98_FONT_ROM_SIZE: usize = 0x46800; // 288,768 bytes
pub const PC98_SOUND_ROM_SIZE: usize = 0x04000; // 16KB (0xCC000-0xCFFFF)
pub const PC98_SASI_ROM_SIZE: usize = 0x01000; // 4KB (0xD0000-0xD0FFF)
pub const PC98_FDC_INT_DELAY_CYCLES: u64 = 512;
pub const PC98_SASI_INT_DELAY_CYCLES: u64 = 4000;
pub const PC98_KBD_XFER_HZ: f64 = 1920.0; // 19,200 bps / 10 bits = 1,920 bytes/sec
pub const SAMPLE_RATE: f64 = 48000.0;
pub const FPS: u64 = 60;
pub const AUDIO_FRAMES_PER_VIDEO_FRAME: usize = (SAMPLE_RATE / FPS as f64) as usize; // 800
pub const AUDIO_SAMPLES_PER_VIDEO_FRAME: usize = AUDIO_FRAMES_PER_VIDEO_FRAME * 2; // 1600
/// Upper bound of audio frames generated within one video frame (covers down to ~20 Hz VSYNC safely).
pub const MAX_AUDIO_FRAMES_PER_VIDEO_FRAME: usize = 2400;
pub const PC98_EXT_MEM_BLOCK_KB: u32 = 128;
pub const PC98_EXT_MEM_BLOCK_SIZE: usize = (PC98_EXT_MEM_BLOCK_KB as usize) * 1024; // 0x20000
pub const PC98_EXT_MEM_14M_KB: u32 = 14_336; // 14.0MB (0x100000..=0xEFFFFF, 112 * 128KB)
pub const PC98_EXT_MEM_MAX_KB: u32 = 14_976; // 14.6MB (0x100000..=0xF9FFFF, 117 * 128KB)
pub const PC98_EXT_MEM_MAX_BYTES: usize = (PC98_EXT_MEM_MAX_KB as usize) * 1024; // 0xEA0000
pub const PC98_EXT_MEM_PRESETS_KB: &[u32] = &[0, 1024, 2048, 4096, 8192, 14_336, 14_976];
pub const PC98_MPU98II_DEFAULT_PORT: u16 = 0xE0D0;
pub const PC98_MPU98II_DEFAULT_IRQ: u8 = 6;
pub const PC98_MPU98II_IRQS: &[u8] = &[3, 5, 6, 12];
pub const PC98_MPU98II_PORTS: &[u16] = &[
    0xC0D0, 0xC4D0, 0xC8D0, 0xCCD0, 0xD0D0, 0xD4D0, 0xD8D0, 0xDCD0, 0xE0D0, 0xE4D0, 0xE8D0, 0xECD0,
    0xF0D0, 0xF4D0, 0xF8D0,
];

#[cfg(debug_assertions)]
pub static LOGGING_ENABLED: AtomicBool = AtomicBool::new(false);
pub static DEBUG2_FIRED: AtomicBool = AtomicBool::new(false);

static TEMP_PATH_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerCalleeId {
    I8253,
    Pc98Vsync,
    Pc98FdcInt,
    Pc98SasiInt,
    Pc98Kbd,
    Pc98OpnaTimerA,
    Pc98OpnaTimerB,
    Pc98Pcm86Irq,
    Pc98Mouse,
    Pc98Mpu98ii,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerMode {
    /// Re-arms automatically at `interval_f64` with sub-cycle fractional accumulation.
    Periodic,
    /// Fires once when `cpu_cycles >= next_fire`, then disables itself automatically.
    OneShot,
}

#[derive(Clone, Copy, Debug)]
pub struct Timer {
    pub mode: TimerMode,
    /// Integer cycle interval (used when `hz_f64 == 0.0` or as cached floor).
    pub interval: u64,
    /// Exact floating-point cycle interval (`cpu_freq / hz_f64` or `interval as f64`).
    pub interval_f64: f64,
    /// Sub-cycle fractional accumulator to eliminate integer truncation drift.
    pub frac_cycles: f64,
    /// Cycle stamp of the last fire (or enable) for `Periodic` rescheduling.
    pub last_fire: u64,
    /// Absolute CPU cycle at which this timer will next fire.
    pub next_fire: u64,
    pub enabled: bool,
    pub callee_id: TimerCalleeId,
    /// Target frequency in Hz (`> 0.0` means auto-scaled on `Timing::set_freq`).
    pub hz_f64: f64,
}

pub fn generate_temp_path_in(dir: &Path, prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let seq = TEMP_PATH_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = format!("{}_{}_{}_{}.tmp", prefix, std::process::id(), nanos, seq);
    dir.join(file_name)
}

/// Generates a unique hidden temporary file path in `target`'s parent directory,
/// preserving `target`'s filename extension (falling back to `"tmp"` when none is present).
///
/// Preserving the extension prevents macOS `openAndSavePanelService` / FinderKit from
/// briefly observing a newly created inode under a disallowed `.tmp` UTI right before
/// `fs::rename` replaces `target`.
pub fn generate_temp_path_for(target: &Path, prefix: &str) -> PathBuf {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let seq = TEMP_PATH_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut file_name = OsString::from(format!(
        ".{}_{}_{}_{}.",
        prefix,
        std::process::id(),
        nanos,
        seq
    ));
    match target.extension().filter(|e| !e.is_empty()) {
        Some(ext) => file_name.push(ext),
        None => file_name.push("tmp"),
    }
    parent.join(file_name)
}

/// Clamps extended memory size into `[0, 14_976]` KB and aligns down to 128KB units.
#[inline]
pub const fn normalize_ext_mem_kb(kb: u32) -> u32 {
    let clamped = if kb > PC98_EXT_MEM_MAX_KB {
        PC98_EXT_MEM_MAX_KB
    } else {
        kb
    };
    (clamped / PC98_EXT_MEM_BLOCK_KB) * PC98_EXT_MEM_BLOCK_KB
}

/// Formats an extended memory size in KB for UI labels (e.g. `0 MB`, `4 MB`, `14.6 MB`).
pub fn format_ext_mem_label(kb: u32) -> String {
    let kb = normalize_ext_mem_kb(kb);
    match kb {
        0 => "0 MB".to_string(),
        PC98_EXT_MEM_MAX_KB => "14.6 MB".to_string(),
        v if v.is_multiple_of(1024) => format!("{} MB", v / 1024),
        v => format!("{:.1} MB ({v} KB)", f64::from(v) / 1024.0),
    }
}

/// Normalizes MPU-PC98II base I/O port to valid C-Bus DIP switch values (`0xC0D0..=0xF8D0`, step `0x0400`).
#[inline]
pub const fn normalize_mpu98ii_port(port: u16) -> u16 {
    if port >= 0xC0D0 && port <= 0xF8D0 && (port & 0x03FF) == 0x00D0 {
        port
    } else {
        PC98_MPU98II_DEFAULT_PORT
    }
}

/// Normalizes MPU-PC98II IRQ to valid PC-9801 C-Bus INT lines (`3, 5, 6, 12`).
#[inline]
pub const fn normalize_mpu98ii_irq(irq: u8) -> u8 {
    match irq {
        3 | 5 | 6 | 12 => irq,
        _ => PC98_MPU98II_DEFAULT_IRQ,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_temp_path_for_preserves_parent_and_extension() {
        let target = Path::new("/tmp/bin98/msdos33.img");
        let tmp = generate_temp_path_for(target, "fdd");
        assert_eq!(tmp.parent(), Some(Path::new("/tmp/bin98")));
        assert_eq!(tmp.extension().and_then(|e| e.to_str()), Some("img"));
        let name = tmp.file_name().and_then(|n| n.to_str()).unwrap();
        assert!(name.starts_with(".fdd_"));
        assert_ne!(tmp, target);
    }

    #[test]
    fn generate_temp_path_for_falls_back_to_tmp_without_extension() {
        let target = Path::new("diskimage");
        let tmp = generate_temp_path_for(target, "newimg");
        assert_eq!(tmp.parent(), Some(Path::new(".")));
        assert_eq!(tmp.extension().and_then(|e| e.to_str()), Some("tmp"));
        let name = tmp.file_name().and_then(|n| n.to_str()).unwrap();
        assert!(name.starts_with(".newimg_"));
    }
}
