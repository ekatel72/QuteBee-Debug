// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 SASI / IDE Hard Disk Image abstraction supporting HDI, IMG (raw), NHD, THD, and Virtual98 VHD.
// Supports both legacy SASI (256B/sector, 5..=40MB) and extended/IDE (>40MB up to 2GB, 256B or 512B/sector).
// Geometry table and container headers referenced from NP2 (`fdd/sxsihdd.c`, `fdd/sxsihdd.h`).

use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const SASI_SECTOR_SIZE: usize = 256;
pub const IDE_SECTOR_SIZE: usize = 512;
pub const MAX_HDD_SECTOR_SIZE: usize = 512;
pub const SASI_MAX_BYTES: u64 = 33 * 8 * 615 * 256; // 41,564,160 bytes (40MB SASI max)
pub const HDD_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB practical PC-98 IDE/DOS limit

const NHD_SIG: &[u8; 15] = b"T98HDDIMAGE.R0\0";
const VHD_SIG_PREFIX: &[u8; 5] = b"VHD1.";
const VHD_HEADER_SIZE: u64 = 0xDC; // 220 bytes (verified against Virtual98 .hdd)
const THD_HEADER_SIZE: u64 = 0x100; // 256 bytes

/// Per-drive disk access activity reported to the GUI status bar LEDs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DiskActivityKind {
    #[default]
    Idle,
    Read,
    Write,
}

impl DiskActivityKind {
    /// Combines two activities in the same frame, giving priority to `Write` over `Read`.
    #[inline]
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Write, _) | (_, Self::Write) => Self::Write,
            (Self::Read, _) | (_, Self::Read) => Self::Read,
            (Self::Idle, Self::Idle) => Self::Idle,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HddInterface {
    Sasi,
    Ide,
}

impl HddInterface {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sasi => "SASI",
            Self::Ide => "IDE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SasiSpec {
    pub media_type: u8, // 0..=6 reported via port 0x82 (NRDSW=0) and INT 1Bh AH=04h
    pub label: &'static str,
    pub sectors: u8,
    pub surfaces: u8,
    pub cylinders: u16,
}

impl SasiSpec {
    pub const fn total_sectors(self) -> u32 {
        (self.sectors as u32) * (self.surfaces as u32) * (self.cylinders as u32)
    }

    pub const fn body_bytes(self) -> u64 {
        (self.total_sectors() as u64) * (SASI_SECTOR_SIZE as u64)
    }
}

/// Standard NEC PC-9801 SASI HDD geometries (matching NP2 `sasihdd[7]`).
pub const SASI_SPECS: [SasiSpec; 7] = [
    SasiSpec {
        media_type: 0,
        label: "5MB",
        sectors: 33,
        surfaces: 4,
        cylinders: 153,
    },
    SasiSpec {
        media_type: 1,
        label: "10MB",
        sectors: 33,
        surfaces: 4,
        cylinders: 310,
    },
    SasiSpec {
        media_type: 2,
        label: "15MB",
        sectors: 33,
        surfaces: 6,
        cylinders: 310,
    },
    SasiSpec {
        media_type: 3,
        label: "20MB",
        sectors: 33,
        surfaces: 8,
        cylinders: 310,
    },
    SasiSpec {
        media_type: 4,
        label: "20MB (4H)",
        sectors: 33,
        surfaces: 4,
        cylinders: 615,
    },
    SasiSpec {
        media_type: 5,
        label: "30MB",
        sectors: 33,
        surfaces: 6,
        cylinders: 615,
    },
    SasiSpec {
        media_type: 6,
        label: "40MB",
        sectors: 33,
        surfaces: 8,
        cylinders: 615,
    },
];

/// Standard raw 512B/sector IDE HDD presets (16H x 32S x 512B = 256 KiB / cylinder).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdeRawSpec {
    pub label: &'static str,
    pub sectors: u8,
    pub surfaces: u8,
    pub cylinders: u16,
}

impl IdeRawSpec {
    pub const fn total_sectors(self) -> u32 {
        (self.sectors as u32) * (self.surfaces as u32) * (self.cylinders as u32)
    }

    pub const fn body_bytes(self) -> u64 {
        (self.total_sectors() as u64) * (IDE_SECTOR_SIZE as u64)
    }
}

pub const IDE_RAW_SPECS: [IdeRawSpec; 5] = [
    IdeRawSpec {
        label: "64MB",
        sectors: 32,
        surfaces: 16,
        cylinders: 256,
    },
    IdeRawSpec {
        label: "128MB",
        sectors: 32,
        surfaces: 16,
        cylinders: 512,
    },
    IdeRawSpec {
        label: "256MB",
        sectors: 32,
        surfaces: 16,
        cylinders: 1024,
    },
    IdeRawSpec {
        label: "512MB",
        sectors: 32,
        surfaces: 16,
        cylinders: 2048,
    },
    IdeRawSpec {
        label: "1GB",
        sectors: 32,
        surfaces: 16,
        cylinders: 4096,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HddImageFormat {
    Hdi,
    Nhd,
    Thd,
    Vhd,
    RawImg,
}

impl HddImageFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Hdi => "HDI",
            Self::Nhd => "NHD",
            Self::Thd => "THD",
            Self::Vhd => "VHD",
            Self::RawImg => "IMG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HddGeometry {
    pub format: HddImageFormat,
    pub interface: HddInterface,
    pub header_size: u64,
    pub sector_size: u16,
    pub sectors: u8,
    pub surfaces: u8,
    pub cylinders: u16,
    pub total_sectors: u32,
    /// `Some(0..=6)` for standard PC-98 SASI geometries; `None` for >40MB / 512B IDE drives (`INT 1Bh` reports `0x0F`).
    pub sasi_media_type: Option<u8>,
}

impl HddGeometry {
    pub fn capacity_mb_approx(&self) -> f64 {
        (self.total_sectors as f64 * self.sector_size as f64) / (1024.0 * 1024.0)
    }

    pub fn sasi_label(&self) -> &'static str {
        match self.sasi_media_type {
            Some(m) => SASI_SPECS
                .get(m as usize)
                .map(|s| s.label)
                .unwrap_or("SASI"),
            None => "IDE",
        }
    }

    pub fn capacity_label(&self) -> String {
        if let Some(m) = self.sasi_media_type {
            if let Some(spec) = SASI_SPECS.get(m as usize) {
                return spec.label.to_string();
            }
        }
        let mb = self.capacity_mb_approx();
        if mb >= 1024.0 {
            format!("{:.2}GB", mb / 1024.0)
        } else {
            format!("{mb:.0}MB")
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SasiDriveStatus {
    pub mounted: bool,
    pub path: Option<PathBuf>,
    pub write_protected: bool,
    pub dirty: bool,
    pub geometry: Option<HddGeometry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HddError {
    NotReady,
    OutOfRange,
    WriteProtected,
    IoError,
}

enum HddStorage {
    File(File),
    /// Strictly read-only backing file with an in-memory per-LBA Copy-on-Write overlay.
    /// Guest writes succeed in memory while never touching the host image file.
    CowFile {
        file: File,
        overlay: HashMap<u32, Vec<u8>>,
    },
    Memory(Vec<u8>),
}

pub struct HddImage {
    storage: HddStorage,
    path: Option<PathBuf>,
    geometry: HddGeometry,
    write_protected: bool,
    dirty: bool,
}

fn match_sasi_media_type(
    sector_size: u32,
    sectors: u32,
    surfaces: u32,
    cylinders: u32,
) -> Option<u8> {
    if sector_size != SASI_SECTOR_SIZE as u32 {
        return None;
    }
    SASI_SPECS
        .iter()
        .find(|spec| {
            sectors == spec.sectors as u32
                && surfaces == spec.surfaces as u32
                && cylinders == spec.cylinders as u32
        })
        .map(|spec| spec.media_type)
}

fn validate_hdd_geometry(
    format: HddImageFormat,
    header_size: u64,
    sector_size: u32,
    sectors: u32,
    surfaces: u32,
    cylinders: u32,
    file_len: u64,
) -> Result<HddGeometry> {
    if sector_size != SASI_SECTOR_SIZE as u32 && sector_size != IDE_SECTOR_SIZE as u32 {
        bail!(
            "Unsupported PC-98 HDD sector size {sector_size}B \
             (supported: 256B for SASI/extended, 512B for IDE)."
        );
    }
    if cylinders == 0 || cylinders > u16::MAX as u32 {
        bail!("Invalid HDD cylinder count: {cylinders}");
    }
    if surfaces == 0 || surfaces > 16 {
        bail!("Invalid HDD head/surface count: {surfaces} (expected 1..=16)");
    }
    if sectors == 0 || sectors > 255 {
        bail!("Invalid HDD sectors-per-track: {sectors} (expected 1..=255)");
    }

    let total_sectors = cylinders
        .checked_mul(surfaces)
        .and_then(|v| v.checked_mul(sectors))
        .context("HDD geometry overflow")?;
    let body_bytes = (total_sectors as u64)
        .checked_mul(sector_size as u64)
        .context("HDD size overflow")?;
    if body_bytes > HDD_MAX_BYTES {
        bail!(
            "HDD image size ({:.1} MB) exceeds maximum supported 2GB limit.",
            body_bytes as f64 / (1024.0 * 1024.0)
        );
    }
    let required_len = header_size
        .checked_add(body_bytes)
        .context("HDD file length overflow")?;
    if file_len < required_len {
        bail!(
            "Truncated {} HDD image: expected at least {required_len} bytes, got {file_len} bytes",
            format.label()
        );
    }

    let sasi_media_type = match_sasi_media_type(sector_size, sectors, surfaces, cylinders);
    let interface = if sasi_media_type.is_some() {
        HddInterface::Sasi
    } else {
        HddInterface::Ide
    };

    Ok(HddGeometry {
        format,
        interface,
        header_size,
        sector_size: sector_size as u16,
        sectors: sectors as u8,
        surfaces: surfaces as u8,
        cylinders: cylinders as u16,
        total_sectors,
        sasi_media_type,
    })
}

fn infer_ide_raw_geometry(file_len: u64) -> Option<HddGeometry> {
    if file_len == 0 || file_len > HDD_MAX_BYTES || !file_len.is_multiple_of(IDE_SECTOR_SIZE as u64)
    {
        return None;
    }
    for spec in IDE_RAW_SPECS {
        if file_len == spec.body_bytes() {
            return Some(HddGeometry {
                format: HddImageFormat::RawImg,
                interface: HddInterface::Ide,
                header_size: 0,
                sector_size: IDE_SECTOR_SIZE as u16,
                sectors: spec.sectors,
                surfaces: spec.surfaces,
                cylinders: spec.cylinders,
                total_sectors: spec.total_sectors(),
                sasi_media_type: None,
            });
        }
    }
    // Generic 512B/sector raw image fallback for >40MB images: try common PC-98 IDE (H, S) pairs.
    if file_len <= SASI_MAX_BYTES {
        return None;
    }
    let total_sectors = file_len / (IDE_SECTOR_SIZE as u64);
    for &(h, s) in &[
        (16u64, 32u64),
        (16, 63),
        (8, 32),
        (8, 17),
        (16, 17),
        (8, 33),
    ] {
        let track_secs = h * s;
        if total_sectors.is_multiple_of(track_secs) {
            let cyls = total_sectors / track_secs;
            if (1..=u16::MAX as u64).contains(&cyls) {
                return Some(HddGeometry {
                    format: HddImageFormat::RawImg,
                    interface: HddInterface::Ide,
                    header_size: 0,
                    sector_size: IDE_SECTOR_SIZE as u16,
                    sectors: s as u8,
                    surfaces: h as u8,
                    cylinders: cyls as u16,
                    total_sectors: total_sectors as u32,
                    sasi_media_type: None,
                });
            }
        }
    }
    None
}

fn parse_header_any(header: &[u8], file_len: u64, ext_lower: Option<&str>) -> Result<HddGeometry> {
    // 1. NHD ("T98HDDIMAGE.R0\0")
    if header.len() >= 0x11E && &header[0..15] == NHD_SIG {
        let header_size = u32::from_le_bytes(header[0x110..0x114].try_into().unwrap()) as u64;
        let cylinders = u32::from_le_bytes(header[0x114..0x118].try_into().unwrap());
        let surfaces = u16::from_le_bytes(header[0x118..0x11A].try_into().unwrap()) as u32;
        let sectors = u16::from_le_bytes(header[0x11A..0x11C].try_into().unwrap()) as u32;
        let sector_size = u16::from_le_bytes(header[0x11C..0x11E].try_into().unwrap()) as u32;
        return validate_hdd_geometry(
            HddImageFormat::Nhd,
            header_size,
            sector_size,
            sectors,
            surfaces,
            cylinders,
            file_len,
        );
    }

    // 2. Virtual98 VHD ("VHD1.")
    if header.len() >= VHD_HEADER_SIZE as usize && &header[0..5] == VHD_SIG_PREFIX {
        let sector_size = u16::from_le_bytes(header[0x8E..0x90].try_into().unwrap()) as u32;
        let sectors = header[0x90] as u32;
        let surfaces = header[0x91] as u32;
        let cylinders = u16::from_le_bytes(header[0x92..0x94].try_into().unwrap()) as u32;
        return validate_hdd_geometry(
            HddImageFormat::Vhd,
            VHD_HEADER_SIZE,
            sector_size,
            sectors,
            surfaces,
            cylinders,
            file_len,
        );
    }

    // 3. Raw SASI IMG (exact match against one of the 7 standard SASI byte sizes)
    for spec in SASI_SPECS {
        if file_len == spec.body_bytes() {
            return Ok(HddGeometry {
                format: HddImageFormat::RawImg,
                interface: HddInterface::Sasi,
                header_size: 0,
                sector_size: SASI_SECTOR_SIZE as u16,
                sectors: spec.sectors,
                surfaces: spec.surfaces,
                cylinders: spec.cylinders,
                total_sectors: spec.total_sectors(),
                sasi_media_type: Some(spec.media_type),
            });
        }
    }

    // 4. Anex86 HDI (32B fields, typically 4096B header)
    if header.len() >= 32 {
        let header_size = u32::from_le_bytes(header[8..12].try_into().unwrap()) as u64;
        let sector_size = u32::from_le_bytes(header[16..20].try_into().unwrap());
        let sectors = u32::from_le_bytes(header[20..24].try_into().unwrap());
        let surfaces = u32::from_le_bytes(header[24..28].try_into().unwrap());
        let cylinders = u32::from_le_bytes(header[28..32].try_into().unwrap());

        let looks_like_hdi = header_size >= 32
            && header_size <= file_len
            && (sector_size == 256 || sector_size == 512)
            && sectors > 0
            && sectors < 256
            && surfaces > 0
            && surfaces <= 16
            && cylinders > 0
            && cylinders <= u16::MAX as u32;
        if looks_like_hdi {
            let expected_body = (cylinders as u64)
                .saturating_mul(surfaces as u64)
                .saturating_mul(sectors as u64)
                .saturating_mul(sector_size as u64);
            if header_size.saturating_add(expected_body) <= file_len {
                return validate_hdd_geometry(
                    HddImageFormat::Hdi,
                    header_size,
                    sector_size,
                    sectors,
                    surfaces,
                    cylinders,
                    file_len,
                );
            }
        }
    }

    // 5. T98 THD (256B header: u16 cylinders, fixed H=8, S=33, 256B/sector — supports >40MB e.g. 128MB C=1920)
    if header.len() >= 2 && file_len > THD_HEADER_SIZE {
        let cylinders = u16::from_le_bytes([header[0], header[1]]) as u32;
        let expected_body = (cylinders as u64) * 8 * 33 * (SASI_SECTOR_SIZE as u64);
        if cylinders > 0
            && (THD_HEADER_SIZE + expected_body == file_len || ext_lower == Some("thd"))
        {
            return validate_hdd_geometry(
                HddImageFormat::Thd,
                THD_HEADER_SIZE,
                SASI_SECTOR_SIZE as u32,
                33,
                8,
                cylinders,
                file_len,
            );
        }
    }

    // 6. Raw IDE IMG (>40MB, 512B/sector presets or exact CHS divisible size)
    if let Some(geom) = infer_ide_raw_geometry(file_len) {
        return Ok(geom);
    }

    bail!(
        "Unsupported PC-98 HDD image (size={file_len} bytes). \
         Supported formats: HDI, NHD, THD, VHD/HDD, IMG (SASI 5..=40MB 256B/sec or IDE >40MB..=2GB 256B/512B/sec)."
    );
}

impl HddImage {
    /// Inspects a host HDD file header (SASI or IDE, up to 2GB) without keeping the file open.
    pub fn probe(path: &Path) -> Result<HddGeometry> {
        let mut f = File::open(path)
            .with_context(|| format!("Failed to open HDD image: {}", path.display()))?;
        let file_len = f
            .metadata()
            .with_context(|| format!("Failed to stat HDD image: {}", path.display()))?
            .len();
        let mut hdr = vec![0u8; 512.min(file_len as usize)];
        f.read_exact(&mut hdr)
            .with_context(|| format!("Failed to read HDD header: {}", path.display()))?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        parse_header_any(&hdr, file_len, ext.as_deref())
    }

    /// Compatibility alias for `probe` (returns SASI or IDE geometry).
    pub fn probe_sasi(path: &Path) -> Result<HddGeometry> {
        Self::probe(path)
    }

    /// Opens a host HDD image file (SASI or IDE) for random-access sector I/O.
    pub fn open(path: &Path) -> Result<Self> {
        let geometry = Self::probe(path)?;
        let readonly_meta = std::fs::metadata(path)
            .map(|m| m.permissions().readonly())
            .unwrap_or(false);

        let (file, write_protected) = if readonly_meta {
            let f = File::open(path).with_context(|| {
                format!("Failed to open read-only HDD image: {}", path.display())
            })?;
            (f, true)
        } else {
            match OpenOptions::new().read(true).write(true).open(path) {
                Ok(f) => (f, false),
                Err(_) => {
                    let f = File::open(path)
                        .with_context(|| format!("Failed to open HDD image: {}", path.display()))?;
                    (f, true)
                }
            }
        };

        Ok(Self {
            storage: HddStorage::File(file),
            path: Some(path.to_path_buf()),
            geometry,
            write_protected,
            dirty: false,
        })
    }

    pub fn open_sasi(path: &Path) -> Result<Self> {
        Self::open(path)
    }

    /// Creates an in-memory HDD image from raw bytes (primarily for tests).
    pub fn from_bytes(data: Vec<u8>, path: Option<PathBuf>) -> Result<Self> {
        let ext = path
            .as_deref()
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        let hdr_len = data.len().min(512);
        let geometry = parse_header_any(&data[..hdr_len], data.len() as u64, ext.as_deref())?;
        Ok(Self {
            storage: HddStorage::Memory(data),
            path,
            geometry,
            write_protected: false,
            dirty: false,
        })
    }

    /// Opens a host HDD image file strictly read-only with an in-memory CoW write overlay.
    /// Writes remain in memory and `flush()` never modifies the backing file on disk.
    pub fn open_cow(path: &Path) -> Result<Self> {
        let geometry = Self::probe(path)?;
        let file = File::open(path).with_context(|| {
            format!(
                "Failed to open HDD image (CoW read-only): {}",
                path.display()
            )
        })?;
        Ok(Self {
            storage: HddStorage::CowFile {
                file,
                overlay: HashMap::new(),
            },
            path: Some(path.to_path_buf()),
            geometry,
            write_protected: false,
            dirty: false,
        })
    }

    pub fn is_cow(&self) -> bool {
        matches!(self.storage, HddStorage::CowFile { .. })
    }

    pub fn dirty_sector_count(&self) -> usize {
        match &self.storage {
            HddStorage::CowFile { overlay, .. } => overlay.len(),
            _ => 0,
        }
    }

    pub fn from_bytes_sasi(data: Vec<u8>, path: Option<PathBuf>) -> Result<Self> {
        Self::from_bytes(data, path)
    }

    pub fn geometry(&self) -> HddGeometry {
        self.geometry
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn is_write_protected(&self) -> bool {
        self.write_protected
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn sector_byte_offset(&self, lba: u32) -> std::result::Result<u64, HddError> {
        if lba >= self.geometry.total_sectors {
            return Err(HddError::OutOfRange);
        }
        Ok(self.geometry.header_size + (lba as u64) * (self.geometry.sector_size as u64))
    }

    pub fn read_sector(&mut self, lba: u32, out: &mut [u8]) -> std::result::Result<(), HddError> {
        let sec_len = self.geometry.sector_size as usize;
        if out.len() < sec_len {
            return Err(HddError::IoError);
        }
        let off = self.sector_byte_offset(lba)?;
        match &mut self.storage {
            HddStorage::File(file) => {
                file.seek(SeekFrom::Start(off))
                    .map_err(|_| HddError::IoError)?;
                file.read_exact(&mut out[..sec_len])
                    .map_err(|_| HddError::IoError)?;
            }
            HddStorage::CowFile { file, overlay } => {
                if let Some(patched) = overlay.get(&lba) {
                    out[..sec_len].copy_from_slice(&patched[..sec_len]);
                } else {
                    file.seek(SeekFrom::Start(off))
                        .map_err(|_| HddError::IoError)?;
                    file.read_exact(&mut out[..sec_len])
                        .map_err(|_| HddError::IoError)?;
                }
            }
            HddStorage::Memory(buf) => {
                let start = off as usize;
                let end = start + sec_len;
                if end > buf.len() {
                    return Err(HddError::IoError);
                }
                out[..sec_len].copy_from_slice(&buf[start..end]);
            }
        }
        Ok(())
    }

    pub fn write_sector(&mut self, lba: u32, src: &[u8]) -> std::result::Result<(), HddError> {
        if self.write_protected {
            return Err(HddError::WriteProtected);
        }
        let sec_len = self.geometry.sector_size as usize;
        if src.len() < sec_len {
            return Err(HddError::IoError);
        }
        let off = self.sector_byte_offset(lba)?;
        match &mut self.storage {
            HddStorage::File(file) => {
                file.seek(SeekFrom::Start(off))
                    .map_err(|_| HddError::IoError)?;
                file.write_all(&src[..sec_len])
                    .map_err(|_| HddError::IoError)?;
            }
            HddStorage::CowFile { overlay, .. } => {
                overlay.insert(lba, src[..sec_len].to_vec());
            }
            HddStorage::Memory(buf) => {
                let start = off as usize;
                let end = start + sec_len;
                if end > buf.len() {
                    return Err(HddError::IoError);
                }
                buf[start..end].copy_from_slice(&src[..sec_len]);
            }
        }
        self.dirty = true;
        Ok(())
    }

    /// Formats one track starting at `lba` (`sectors` sectors filled with `0xE5`).
    pub fn format_track(&mut self, lba: u32) -> std::result::Result<(), HddError> {
        if self.write_protected {
            return Err(HddError::WriteProtected);
        }
        if lba >= self.geometry.total_sectors {
            return Err(HddError::OutOfRange);
        }
        let sec_len = self.geometry.sector_size as usize;
        let fill = [0xE5u8; MAX_HDD_SECTOR_SIZE];
        let count = self.geometry.sectors as u32;
        for i in 0..count {
            let target = lba.saturating_add(i);
            if target >= self.geometry.total_sectors {
                break;
            }
            self.write_sector(target, &fill[..sec_len])?;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        match &mut self.storage {
            HddStorage::File(file) => {
                file.flush()
                    .with_context(|| format!("Failed to flush HDD image: {:?}", self.path))?;
                file.sync_data()
                    .with_context(|| format!("Failed to sync HDD image: {:?}", self.path))?;
                self.dirty = false;
            }
            // Non-destructive CoW / in-memory images never write back to the backing file.
            HddStorage::CowFile { .. } | HddStorage::Memory(_) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_hdi_5mb() -> Vec<u8> {
        let body = SASI_SPECS[0].body_bytes() as usize;
        let mut buf = vec![0u8; 4096 + body];
        buf[8..12].copy_from_slice(&4096u32.to_le_bytes());
        buf[12..16].copy_from_slice(&(body as u32).to_le_bytes());
        buf[16..20].copy_from_slice(&256u32.to_le_bytes());
        buf[20..24].copy_from_slice(&33u32.to_le_bytes());
        buf[24..28].copy_from_slice(&4u32.to_le_bytes());
        buf[28..32].copy_from_slice(&153u32.to_le_bytes());
        buf[4096] = 0xEB;
        buf
    }

    fn make_nhd_5mb() -> Vec<u8> {
        let body = SASI_SPECS[0].body_bytes() as usize;
        let mut buf = vec![0u8; 512 + body];
        buf[0..15].copy_from_slice(NHD_SIG);
        buf[0x110..0x114].copy_from_slice(&512u32.to_le_bytes());
        buf[0x114..0x118].copy_from_slice(&153u32.to_le_bytes());
        buf[0x118..0x11A].copy_from_slice(&4u16.to_le_bytes());
        buf[0x11A..0x11C].copy_from_slice(&33u16.to_le_bytes());
        buf[0x11C..0x11E].copy_from_slice(&256u16.to_le_bytes());
        buf[512] = 0x5A;
        buf
    }

    fn make_thd_20mb() -> Vec<u8> {
        // THD has fixed H=8, S=33, 256B -> cyl=310 matches SASI 20MB (type 3)
        let body = SASI_SPECS[3].body_bytes() as usize;
        let mut buf = vec![0u8; 256 + body];
        buf[0..2].copy_from_slice(&310u16.to_le_bytes());
        buf[256] = 0xA5;
        buf
    }

    fn make_vhd_5mb() -> Vec<u8> {
        let body = SASI_SPECS[0].body_bytes() as usize;
        let mut buf = vec![0u8; VHD_HEADER_SIZE as usize + body];
        buf[0..7].copy_from_slice(b"VHD1.00");
        buf[0x8E..0x90].copy_from_slice(&256u16.to_le_bytes());
        buf[0x90] = 33;
        buf[0x91] = 4;
        buf[0x92..0x94].copy_from_slice(&153u16.to_le_bytes());
        buf[0x94..0x98].copy_from_slice(&SASI_SPECS[0].total_sectors().to_le_bytes());
        buf[VHD_HEADER_SIZE as usize] = 0x33;
        buf
    }

    #[test]
    fn parse_hdi_nhd_thd_vhd_and_raw_img_for_sasi() {
        let mut hdi = HddImage::from_bytes_sasi(make_hdi_5mb(), None).unwrap();
        assert_eq!(hdi.geometry().format, HddImageFormat::Hdi);
        assert_eq!(hdi.geometry().sasi_media_type, Some(0));
        let mut sec = [0u8; 256];
        hdi.read_sector(0, &mut sec).unwrap();
        assert_eq!(sec[0], 0xEB);
        sec[0] = 0x99;
        hdi.write_sector(0, &sec).unwrap();
        assert!(hdi.is_dirty());
        let mut verify = [0u8; 256];
        hdi.read_sector(0, &mut verify).unwrap();
        assert_eq!(verify[0], 0x99);

        let mut nhd = HddImage::from_bytes_sasi(make_nhd_5mb(), None).unwrap();
        assert_eq!(nhd.geometry().format, HddImageFormat::Nhd);
        nhd.read_sector(0, &mut sec).unwrap();
        assert_eq!(sec[0], 0x5A);

        let mut thd =
            HddImage::from_bytes_sasi(make_thd_20mb(), Some(PathBuf::from("test.thd"))).unwrap();
        assert_eq!(thd.geometry().format, HddImageFormat::Thd);
        assert_eq!(thd.geometry().sasi_media_type, Some(3));
        thd.read_sector(0, &mut sec).unwrap();
        assert_eq!(sec[0], 0xA5);

        let mut vhd = HddImage::from_bytes_sasi(make_vhd_5mb(), None).unwrap();
        assert_eq!(vhd.geometry().format, HddImageFormat::Vhd);
        vhd.read_sector(0, &mut sec).unwrap();
        assert_eq!(sec[0], 0x33);

        let raw_5mb = vec![0x7Eu8; SASI_SPECS[0].body_bytes() as usize];
        let mut raw = HddImage::from_bytes_sasi(raw_5mb, Some(PathBuf::from("sasi5.img"))).unwrap();
        assert_eq!(raw.geometry().format, HddImageFormat::RawImg);
        raw.read_sector(0, &mut sec).unwrap();
        assert_eq!(sec[0], 0x7E);
    }

    #[test]
    fn accepts_ide_512b_and_over_40mb_and_rejects_invalid_sector_or_over_2gb() {
        // 1. 80MB 512B/sector NHD -> accepted as HddInterface::Ide
        let mut nhd_hdr = vec![0u8; 512];
        nhd_hdr[0..15].copy_from_slice(NHD_SIG);
        nhd_hdr[0x110..0x114].copy_from_slice(&512u32.to_le_bytes());
        nhd_hdr[0x114..0x118].copy_from_slice(&1200u32.to_le_bytes());
        nhd_hdr[0x118..0x11A].copy_from_slice(&8u16.to_le_bytes());
        nhd_hdr[0x11A..0x11C].copy_from_slice(&17u16.to_le_bytes());
        nhd_hdr[0x11C..0x11E].copy_from_slice(&512u16.to_le_bytes());
        let g_nhd = parse_header_any(&nhd_hdr, 512 + 1200 * 8 * 17 * 512, Some("nhd")).unwrap();
        assert_eq!(g_nhd.format, HddImageFormat::Nhd);
        assert_eq!(g_nhd.interface, HddInterface::Ide);
        assert_eq!(g_nhd.sector_size, 512);
        assert_eq!(g_nhd.cylinders, 1200);
        assert_eq!(g_nhd.surfaces, 8);
        assert_eq!(g_nhd.sectors, 17);
        assert_eq!(g_nhd.sasi_media_type, None);

        // 2. 128MB THD (cyl=1920, H=8, S=33, 256B) -> accepted as HddInterface::Ide
        let mut thd_hdr = vec![0u8; 256];
        thd_hdr[0..2].copy_from_slice(&1920u16.to_le_bytes());
        let g_thd = parse_header_any(&thd_hdr, 256 + 1920 * 8 * 33 * 256, Some("thd")).unwrap();
        assert_eq!(g_thd.format, HddImageFormat::Thd);
        assert_eq!(g_thd.interface, HddInterface::Ide);
        assert_eq!(g_thd.sector_size, 256);
        assert_eq!(g_thd.cylinders, 1920);
        assert_eq!(g_thd.sasi_media_type, None);

        // 3. 128MB VHD (cyl=2048, H=8, S=32, 256B) -> accepted as HddInterface::Ide
        let mut vhd_hdr = vec![0u8; VHD_HEADER_SIZE as usize];
        vhd_hdr[0..7].copy_from_slice(b"VHD1.00");
        vhd_hdr[0x8E..0x90].copy_from_slice(&256u16.to_le_bytes());
        vhd_hdr[0x90] = 32;
        vhd_hdr[0x91] = 8;
        vhd_hdr[0x92..0x94].copy_from_slice(&2048u16.to_le_bytes());
        let g_vhd =
            parse_header_any(&vhd_hdr, VHD_HEADER_SIZE + 2048 * 8 * 32 * 256, Some("hdd")).unwrap();
        assert_eq!(g_vhd.format, HddImageFormat::Vhd);
        assert_eq!(g_vhd.interface, HddInterface::Ide);
        assert_eq!(g_vhd.sasi_media_type, None);

        // 4. Raw 64MB / 1GB IDE IMG presets -> accepted as HddInterface::Ide
        let g_raw64 =
            parse_header_any(&[0u8; 512], IDE_RAW_SPECS[0].body_bytes(), Some("img")).unwrap();
        assert_eq!(g_raw64.format, HddImageFormat::RawImg);
        assert_eq!(g_raw64.interface, HddInterface::Ide);
        assert_eq!(g_raw64.sector_size, 512);
        assert_eq!(g_raw64.cylinders, 256);

        let g_raw1g =
            parse_header_any(&[0u8; 512], IDE_RAW_SPECS[4].body_bytes(), Some("img")).unwrap();
        assert_eq!(g_raw1g.interface, HddInterface::Ide);
        assert_eq!(g_raw1g.cylinders, 4096);

        // 5. Rejects unsupported 1024B/sector
        let mut bad_sec_hdr = nhd_hdr.clone();
        bad_sec_hdr[0x11C..0x11E].copy_from_slice(&1024u16.to_le_bytes());
        let err_sec =
            parse_header_any(&bad_sec_hdr, 512 + 1200 * 8 * 17 * 1024, Some("nhd")).unwrap_err();
        assert!(err_sec.to_string().contains("1024B"));

        // 6. Rejects >2GB image
        let mut over2g_hdr = nhd_hdr;
        over2g_hdr[0x114..0x118].copy_from_slice(&5000u32.to_le_bytes());
        over2g_hdr[0x118..0x11A].copy_from_slice(&16u16.to_le_bytes());
        over2g_hdr[0x11A..0x11C].copy_from_slice(&63u16.to_le_bytes());
        let over2g_len = 512u64 + 5000u64 * 16 * 63 * 512; // ~2.4 GiB
        let err_2g = parse_header_any(&over2g_hdr, over2g_len, Some("nhd")).unwrap_err();
        assert!(err_2g.to_string().contains("2GB"));
    }

    #[test]
    fn ide_512b_sector_read_write_and_format_track() {
        // Minimal 512B/sec in-memory NHD (4C x 2H x 4S x 512B = 16KB)
        let body = 4 * 2 * 4 * 512;
        let mut buf = vec![0u8; 512 + body];
        buf[0..15].copy_from_slice(NHD_SIG);
        buf[0x110..0x114].copy_from_slice(&512u32.to_le_bytes());
        buf[0x114..0x118].copy_from_slice(&4u32.to_le_bytes());
        buf[0x118..0x11A].copy_from_slice(&2u16.to_le_bytes());
        buf[0x11A..0x11C].copy_from_slice(&4u16.to_le_bytes());
        buf[0x11C..0x11E].copy_from_slice(&512u16.to_le_bytes());
        buf[512] = 0xEB;
        buf[512 + 511] = 0xAA;

        let mut img = HddImage::from_bytes(buf, None).unwrap();
        assert_eq!(img.geometry().interface, HddInterface::Ide);
        assert_eq!(img.geometry().sector_size, 512);

        let mut sec = [0u8; 512];
        img.read_sector(0, &mut sec).unwrap();
        assert_eq!(sec[0], 0xEB);
        assert_eq!(sec[511], 0xAA);

        img.format_track(4).unwrap();
        for lba in 4..8 {
            img.read_sector(lba, &mut sec).unwrap();
            assert!(sec.iter().all(|&b| b == 0xE5));
        }
    }

    #[test]
    fn probe_real_new33d_hdds_if_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin98");
        let dir = if root.join("new33d_HDDs").is_dir() {
            root.join("new33d_HDDs")
        } else {
            root.join("games/new33d_HDDs")
        };
        if !dir.is_dir() {
            return;
        }

        let p40 = dir.join("new40.hdi");
        if p40.exists() {
            let geom = HddImage::probe(&p40).unwrap();
            assert_eq!(geom.format, HddImageFormat::Hdi);
            assert_eq!(geom.interface, HddInterface::Sasi);
            assert_eq!(geom.sector_size, 256);
            assert_eq!(geom.sectors, 33);
            assert_eq!(geom.surfaces, 8);
            assert_eq!(geom.cylinders, 615);
            assert_eq!(geom.sasi_media_type, Some(6));
        }

        let p80 = dir.join("new80.nhd");
        if p80.exists() {
            let geom = HddImage::probe(&p80).unwrap();
            assert_eq!(geom.format, HddImageFormat::Nhd);
            assert_eq!(geom.interface, HddInterface::Ide);
            assert_eq!(geom.sector_size, 512);
            assert_eq!(geom.cylinders, 1200);
            assert_eq!(geom.surfaces, 8);
            assert_eq!(geom.sectors, 17);
            assert_eq!(geom.sasi_media_type, None);
        }

        let p128_thd = dir.join("new128.thd");
        if p128_thd.exists() {
            let geom = HddImage::probe(&p128_thd).unwrap();
            assert_eq!(geom.format, HddImageFormat::Thd);
            assert_eq!(geom.interface, HddInterface::Ide);
            assert_eq!(geom.sector_size, 256);
            assert_eq!(geom.cylinders, 1920);
            assert_eq!(geom.sasi_media_type, None);
        }

        let p128_vhd = dir.join("new128.hdd");
        if p128_vhd.exists() {
            let geom = HddImage::probe(&p128_vhd).unwrap();
            assert_eq!(geom.format, HddImageFormat::Vhd);
            assert_eq!(geom.interface, HddInterface::Ide);
            assert_eq!(geom.sector_size, 256);
            assert_eq!(geom.cylinders, 2048);
            assert_eq!(geom.sasi_media_type, None);
        }
    }
}
