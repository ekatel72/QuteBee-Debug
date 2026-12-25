// SPDX-License-Identifier: GPL-2.0-or-later
//
// Blank raw PC-9801 disk image (`*.img`) creator for FDD (2HD/2DD), SASI HDD (5MB..=40MB), and IDE HDD (64MB..=1GB).

use crate::types::generate_temp_path_for;
#[cfg(test)]
use crate::types::generate_temp_path_in;
use anyhow::{Context, Result};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

const WRITE_CHUNK_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskInitFill {
    Zero,
    FormatE5,
}

impl DiskInitFill {
    pub const fn byte(self) -> u8 {
        match self {
            Self::Zero => 0x00,
            Self::FormatE5 => 0xE5,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Zero => "0x00 (Zero-filled)",
            Self::FormatE5 => "0xE5 (Unformatted / DOS fill)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskImageKind {
    // --- FDD (*.img) ---
    Floppy2Hd125, // 1.25MB (77C x 2H x 8S x 1024B = 1,261,568 B)
    Floppy2Dd640, // 640KB  (80C x 2H x 8S x 512B  = 655,360 B)
    Floppy2Hd144, // 1.44MB (80C x 2H x 18S x 512B = 1,474,560 B)
    // --- SASI HDD (*.img, 256B/sector, up to 40MB) ---
    SasiHdd5Mb,  // 5MB  (153C x 4H x 33S x 256B = 5,170,176 B)
    SasiHdd10Mb, // 10MB (310C x 4H x 33S x 256B = 10,475,520 B)
    SasiHdd15Mb, // 15MB (310C x 6H x 33S x 256B = 15,713,280 B)
    SasiHdd20Mb, // 20MB (310C x 8H x 33S x 256B = 20,951,040 B)
    SasiHdd30Mb, // 30MB (615C x 6H x 33S x 256B = 31,173,120 B)
    SasiHdd40Mb, // 40MB (615C x 8H x 33S x 256B = 41,564,160 B)
    // --- IDE HDD (*.img, 512B/sector, >40MB) ---
    IdeHdd64Mb,  // 64MB  (256C x 16H x 32S x 512B = 67,108,864 B)
    IdeHdd128Mb, // 128MB (512C x 16H x 32S x 512B = 134,217,728 B)
    IdeHdd256Mb, // 256MB (1024C x 16H x 32S x 512B = 268,435,456 B)
    IdeHdd512Mb, // 512MB (2048C x 16H x 32S x 512B = 536,870,912 B)
    IdeHdd1Gb,   // 1GB   (4096C x 16H x 32S x 512B = 1,073,741,824 B)
}

impl DiskImageKind {
    pub const FLOPPY_PRESETS: &'static [Self] =
        &[Self::Floppy2Hd125, Self::Floppy2Dd640, Self::Floppy2Hd144];

    pub const SASI_HDD_PRESETS: &'static [Self] = &[
        Self::SasiHdd5Mb,
        Self::SasiHdd10Mb,
        Self::SasiHdd15Mb,
        Self::SasiHdd20Mb,
        Self::SasiHdd30Mb,
        Self::SasiHdd40Mb,
    ];

    pub const IDE_HDD_PRESETS: &'static [Self] = &[
        Self::IdeHdd64Mb,
        Self::IdeHdd128Mb,
        Self::IdeHdd256Mb,
        Self::IdeHdd512Mb,
        Self::IdeHdd1Gb,
    ];

    pub const fn is_floppy(self) -> bool {
        matches!(
            self,
            Self::Floppy2Hd125 | Self::Floppy2Dd640 | Self::Floppy2Hd144
        )
    }

    pub const fn total_bytes(self) -> u64 {
        match self {
            Self::Floppy2Hd125 => 77 * 2 * 8 * 1024,
            Self::Floppy2Dd640 => 80 * 2 * 8 * 512,
            Self::Floppy2Hd144 => 80 * 2 * 18 * 512,
            Self::SasiHdd5Mb => 153 * 4 * 33 * 256,
            Self::SasiHdd10Mb => 310 * 4 * 33 * 256,
            Self::SasiHdd15Mb => 310 * 6 * 33 * 256,
            Self::SasiHdd20Mb => 310 * 8 * 33 * 256,
            Self::SasiHdd30Mb => 615 * 6 * 33 * 256,
            Self::SasiHdd40Mb => 615 * 8 * 33 * 256,
            Self::IdeHdd64Mb => 256 * 16 * 32 * 512,
            Self::IdeHdd128Mb => 512 * 16 * 32 * 512,
            Self::IdeHdd256Mb => 1024 * 16 * 32 * 512,
            Self::IdeHdd512Mb => 2048 * 16 * 32 * 512,
            Self::IdeHdd1Gb => 4096 * 16 * 32 * 512,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Floppy2Hd125 => "2HD 1.25MB (PC-98 Standard)",
            Self::Floppy2Dd640 => "2DD 640KB",
            Self::Floppy2Hd144 => "2HD 1.44MB",
            Self::SasiHdd5Mb => "SASI 5MB",
            Self::SasiHdd10Mb => "SASI 10MB",
            Self::SasiHdd15Mb => "SASI 15MB",
            Self::SasiHdd20Mb => "SASI 20MB",
            Self::SasiHdd30Mb => "SASI 30MB",
            Self::SasiHdd40Mb => "SASI 40MB (SASI Max)",
            Self::IdeHdd64Mb => "IDE 64MB",
            Self::IdeHdd128Mb => "IDE 128MB",
            Self::IdeHdd256Mb => "IDE 256MB",
            Self::IdeHdd512Mb => "IDE 512MB",
            Self::IdeHdd1Gb => "IDE 1GB",
        }
    }

    pub const fn geometry_desc(self) -> &'static str {
        match self {
            Self::Floppy2Hd125 => "77C x 2H x 8S x 1024B (1,261,568 bytes)",
            Self::Floppy2Dd640 => "80C x 2H x 8S x 512B (655,360 bytes)",
            Self::Floppy2Hd144 => "80C x 2H x 18S x 512B (1,474,560 bytes)",
            Self::SasiHdd5Mb => "153C x 4H x 33S x 256B (5,170,176 bytes)",
            Self::SasiHdd10Mb => "310C x 4H x 33S x 256B (10,475,520 bytes)",
            Self::SasiHdd15Mb => "310C x 6H x 33S x 256B (15,713,280 bytes)",
            Self::SasiHdd20Mb => "310C x 8H x 33S x 256B (20,951,040 bytes)",
            Self::SasiHdd30Mb => "615C x 6H x 33S x 256B (31,173,120 bytes)",
            Self::SasiHdd40Mb => "615C x 8H x 33S x 256B (41,564,160 bytes)",
            Self::IdeHdd64Mb => "256C x 16H x 32S x 512B (67,108,864 bytes)",
            Self::IdeHdd128Mb => "512C x 16H x 32S x 512B (134,217,728 bytes)",
            Self::IdeHdd256Mb => "1024C x 16H x 32S x 512B (268,435,456 bytes)",
            Self::IdeHdd512Mb => "2048C x 16H x 32S x 512B (536,870,912 bytes)",
            Self::IdeHdd1Gb => "4096C x 16H x 32S x 512B (1,073,741,824 bytes)",
        }
    }

    pub const fn default_filename(self) -> &'static str {
        match self {
            Self::Floppy2Hd125 => "blank_2hd_125mb.img",
            Self::Floppy2Dd640 => "blank_2dd_640kb.img",
            Self::Floppy2Hd144 => "blank_2hd_144mb.img",
            Self::SasiHdd5Mb => "sasi_5mb.img",
            Self::SasiHdd10Mb => "sasi_10mb.img",
            Self::SasiHdd15Mb => "sasi_15mb.img",
            Self::SasiHdd20Mb => "sasi_20mb.img",
            Self::SasiHdd30Mb => "sasi_30mb.img",
            Self::SasiHdd40Mb => "sasi_40mb.img",
            Self::IdeHdd64Mb => "ide_64mb.img",
            Self::IdeHdd128Mb => "ide_128mb.img",
            Self::IdeHdd256Mb => "ide_256mb.img",
            Self::IdeHdd512Mb => "ide_512mb.img",
            Self::IdeHdd1Gb => "ide_1gb.img",
        }
    }
}

/// Atomically creates a blank raw disk image (`*.img`) filled with `fill.byte()`.
pub fn create_raw_disk_image(path: &Path, kind: DiskImageKind, fill: DiskInitFill) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("Failed to create directory: {}", parent.display()))?;

    let tmp = generate_temp_path_for(path, "newimg");
    let write_res = (|| -> Result<()> {
        let file = File::create(&tmp)
            .with_context(|| format!("Failed to create temp image: {}", tmp.display()))?;
        if fill == DiskInitFill::Zero {
            file.set_len(kind.total_bytes())?;
            file.sync_data()?;
            return Ok(());
        }
        let mut writer = BufWriter::new(file);
        let chunk = vec![fill.byte(); WRITE_CHUNK_SIZE];
        let mut remaining = kind.total_bytes();
        while remaining > 0 {
            let n = remaining.min(WRITE_CHUNK_SIZE as u64) as usize;
            writer.write_all(&chunk[..n])?;
            remaining -= n as u64;
        }
        writer.flush()?;
        writer.get_ref().sync_data()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("Failed while creating {}", path.display()));
    }

    fs::rename(&tmp, path).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("Failed to finalize disk image: {}", path.display())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::modules::disk::fdi::{DiskMediaType, FloppyDiskImage, SectorId};
    use crate::machine::modules::disk::hdd::{HddImage, HddImageFormat, HddInterface};

    #[test]
    fn create_blank_floppy_and_load_back() {
        let path =
            generate_temp_path_in(&std::env::temp_dir(), "create_fdd_test").with_extension("img");
        create_raw_disk_image(&path, DiskImageKind::Floppy2Hd125, DiskInitFill::FormatE5).unwrap();
        let data = fs::read(&path).unwrap();
        let _ = fs::remove_file(&path);

        assert_eq!(data.len(), 1_261_568);
        let img = FloppyDiskImage::from_bytes(data, None).unwrap();
        assert_eq!(img.media_type(), DiskMediaType::Disk2HD);
        let mut sec = [0u8; 1024];
        img.read_sector(
            0,
            0,
            SectorId {
                c: 0,
                h: 0,
                r: 1,
                n: 3,
            },
            true,
            DiskMediaType::Disk2HD,
            &mut sec,
        )
        .unwrap();
        assert!(sec.iter().all(|&b| b == 0xE5));
    }

    #[test]
    fn create_blank_sasi_5mb_and_load_back() {
        let path =
            generate_temp_path_in(&std::env::temp_dir(), "create_sasi_test").with_extension("img");
        create_raw_disk_image(&path, DiskImageKind::SasiHdd5Mb, DiskInitFill::Zero).unwrap();
        let mut hdd = HddImage::open_sasi(&path).unwrap();
        assert_eq!(hdd.geometry().format, HddImageFormat::RawImg);
        assert_eq!(hdd.geometry().sasi_media_type, Some(0));
        let mut sec = [0xFFu8; 256];
        hdd.read_sector(0, &mut sec).unwrap();
        assert!(sec.iter().all(|&b| b == 0x00));
        drop(hdd);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn create_blank_ide_64mb_and_load_back() {
        let path =
            generate_temp_path_in(&std::env::temp_dir(), "create_ide_test").with_extension("img");
        create_raw_disk_image(&path, DiskImageKind::IdeHdd64Mb, DiskInitFill::Zero).unwrap();
        let mut hdd = HddImage::open(&path).unwrap();
        let geom = hdd.geometry();
        assert_eq!(geom.format, HddImageFormat::RawImg);
        assert_eq!(geom.interface, HddInterface::Ide);
        assert_eq!(geom.sector_size, 512);
        assert_eq!(geom.cylinders, 256);
        assert_eq!(geom.surfaces, 16);
        assert_eq!(geom.sectors, 32);
        assert_eq!(geom.sasi_media_type, None);
        let mut sec = [0xFFu8; 512];
        hdd.read_sector(0, &mut sec).unwrap();
        assert!(sec.iter().all(|&b| b == 0x00));
        drop(hdd);
        let _ = fs::remove_file(&path);
    }
}
