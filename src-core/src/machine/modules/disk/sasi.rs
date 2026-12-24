// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 SASI Hard Disk Controller (ports 0x80/0x82, DMA ch0, IRQ 9 / INT 11h)
// and default SASI BIOS extension ROM stub (mapped at 0xD0000 when no external sasi.rom is provided).
// Behavior and BIOS stub referenced from NP2 (`cbus/sasiio.c`, `cbus/sasibios.res`, `bios/sxsibios.c`).

use super::hdd::{
    DiskActivityKind, HddError, HddGeometry, HddImage, HddInterface, SasiDriveStatus,
    SASI_SECTOR_SIZE,
};
use crate::machine::snapshot::SasiStatusSnapshot;
use anyhow::{bail, Result};
use std::path::Path;

pub const SASI_IRQ: u8 = 9;
pub const SASI_DMACH: u8 = 0;
pub const SASI_BIOS_TRAP_PORT: u16 = 0x07EF;

/// Minimal PC-9801 SASI extension BIOS ROM stub (215 bytes, placed at `0xD0000` when no
/// external 4KB `sasi.rom` is configured). Registers ROM ID `0xD9`, hooks IRQ 9 (`INT 11h`),
/// populates `0x04B0`/`0x04B8` for `INT 1Bh` dispatch, handles SASI #0/#1 boot (`+0x15`),
/// and traps `INT 1Bh` (`+0x18`) via `OUT 0x07EF` (`"sasibios"`).
/// Referenced from NP2 (`cbus/sasibios.res`, GPL-2.0-or-later).
pub const DEFAULT_SASI_BIOS_ROM: [u8; 215] = [
    0xcb, 0x90, 0x90, 0xcb, 0x90, 0x90, 0xcb, 0x90, 0x90, 0x55, 0xaa, 0x02, 0xeb, 0x22, 0x90, 0xeb,
    0x23, 0x90, 0xcb, 0x90, 0x90, 0xeb, 0x54, 0x90, 0xeb, 0x33, 0x90, 0xcb, 0x90, 0x90, 0xcb, 0x90,
    0x90, 0xcb, 0x90, 0x90, 0xcb, 0x90, 0x90, 0xcb, 0x90, 0x90, 0xcb, 0x90, 0x90, 0xcb, 0x90, 0x90,
    0xc6, 0x07, 0xd9, 0xcb, 0x8c, 0xc8, 0xc7, 0x06, 0x44, 0x00, 0x9d, 0x00, 0xa3, 0x46, 0x00, 0x88,
    0x26, 0xb0, 0x04, 0x88, 0x26, 0xb8, 0x04, 0xb8, 0x00, 0x03, 0xcd, 0x1b, 0xcb, 0xfc, 0x8c, 0xca,
    0x8e, 0xda, 0xb9, 0x08, 0x00, 0xbe, 0xcf, 0x00, 0xba, 0xef, 0x07, 0xfa, 0xac, 0xee, 0xe2, 0xfc,
    0xfb, 0x58, 0x5b, 0x59, 0x5a, 0x5d, 0x07, 0x5f, 0x5e, 0x1f, 0xcf, 0x3c, 0x0a, 0x74, 0x05, 0x3c,
    0x0b, 0x74, 0x01, 0xcb, 0x2c, 0x09, 0x84, 0x06, 0x5d, 0x05, 0x74, 0x20, 0xfe, 0xc8, 0xb4, 0x06,
    0xb9, 0xc0, 0x1f, 0x8e, 0xc1, 0x31, 0xed, 0xbb, 0x00, 0x04, 0x31, 0xc9, 0x31, 0xd2, 0xcd, 0x1b,
    0x72, 0x0a, 0x0c, 0x80, 0xa2, 0x84, 0x05, 0x9a, 0x00, 0x00, 0xc0, 0x1f, 0xcb, 0x50, 0xe4, 0x82,
    0x24, 0xfd, 0x3c, 0xad, 0x74, 0x06, 0x24, 0xf9, 0x3c, 0xa1, 0x75, 0x0f, 0x1e, 0x31, 0xc0, 0x8e,
    0xd8, 0x80, 0x0e, 0x5f, 0x05, 0x01, 0xb0, 0xc0, 0xe6, 0x82, 0x1f, 0xb0, 0x20, 0xe6, 0x08, 0xb0,
    0x0b, 0xe6, 0x08, 0xe4, 0x08, 0x84, 0xc0, 0x75, 0x04, 0xb0, 0x20, 0xe6, 0x00, 0x58, 0xcf, 0x73,
    0x61, 0x73, 0x69, 0x62, 0x69, 0x6f, 0x73,
];

const SASI_BIOS_TRAP_SEQ: &[u8; 8] = b"sasibios";

const SASIOCR_INTE: u8 = 0x01;
const SASIOCR_DMAE: u8 = 0x02;
const SASIOCR_RST: u8 = 0x08;
const SASIOCR_NRDSW: u8 = 0x40;

const SASIISR_INT: u8 = 0x01;
const SASIISR_IXO: u8 = 0x04;
const SASIISR_CXD: u8 = 0x08;
const SASIISR_MSG: u8 = 0x10;
const SASIISR_BSY: u8 = 0x20;
const SASIISR_REQ: u8 = 0x80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SasiPhase {
    Free,
    Cmd,
    C2,
    Sense,
    Read,
    Write,
    Stat,
    Msg,
}

pub struct Pc98Sasi {
    drives: [Option<HddImage>; 2],
    phase: SasiPhase,
    ocr: u8,
    stat: u8,
    error: u8,
    unit: usize,
    isrint: u8,
    cmd: [u8; 6],
    cmdpos: usize,
    sens: [u8; 4],
    senspos: usize,
    c2pos: usize,
    sector: u32,
    blocks: usize,
    datpos: usize,
    datsize: usize,
    dat: [u8; SASI_SECTOR_SIZE],
    irq_schedule_req: bool,
    trap_seq_pos: usize,
    bios_trap_pending: bool,
    activity: [DiskActivityKind; 2],
}

impl Pc98Sasi {
    pub const PC98_PORTS: &'static [u16] = &[0x80, 0x82];

    pub fn new() -> Self {
        Self {
            drives: [None, None],
            phase: SasiPhase::Free,
            ocr: 0,
            stat: 0,
            error: 0,
            unit: 0,
            isrint: 0,
            cmd: [0; 6],
            cmdpos: 0,
            sens: [0; 4],
            senspos: 0,
            c2pos: 0,
            sector: 0,
            blocks: 0,
            datpos: 0,
            datsize: 0,
            dat: [0; SASI_SECTOR_SIZE],
            irq_schedule_req: false,
            trap_seq_pos: 0,
            bios_trap_pending: false,
            activity: [DiskActivityKind::Idle; 2],
        }
    }

    /// Resets controller registers and phase while keeping mounted HDD images.
    pub fn reset(&mut self) {
        self.phase = SasiPhase::Free;
        self.ocr = 0;
        self.stat = 0;
        self.error = 0;
        self.unit = 0;
        self.isrint = 0;
        self.cmd = [0; 6];
        self.cmdpos = 0;
        self.sens = [0; 4];
        self.senspos = 0;
        self.c2pos = 0;
        self.sector = 0;
        self.blocks = 0;
        self.datpos = 0;
        self.datsize = 0;
        self.dat.fill(0);
        self.irq_schedule_req = false;
        self.trap_seq_pos = 0;
        self.bios_trap_pending = false;
        self.activity = [DiskActivityKind::Idle; 2];
    }

    pub fn mount_file(&mut self, unit: usize, path: &Path) -> Result<()> {
        if unit >= 2 {
            bail!("Invalid PC-98 SASI drive unit: {unit}");
        }
        let img = HddImage::open(path)?;
        if let Some(ref mut prev) = self.drives[unit] {
            prev.flush()?;
        }
        self.drives[unit] = Some(img);
        Ok(())
    }

    pub fn mount_file_cow(&mut self, unit: usize, path: &Path) -> Result<()> {
        if unit >= 2 {
            bail!("Invalid PC-98 SASI drive unit: {unit}");
        }
        let img = HddImage::open_cow(path)?;
        if let Some(ref mut prev) = self.drives[unit] {
            prev.flush()?;
        }
        self.drives[unit] = Some(img);
        Ok(())
    }

    pub fn mount_image(&mut self, unit: usize, image: HddImage) -> Result<()> {
        if unit >= 2 {
            bail!("Invalid PC-98 SASI drive unit: {unit}");
        }
        if let Some(ref mut prev) = self.drives[unit] {
            prev.flush()?;
        }
        self.drives[unit] = Some(image);
        Ok(())
    }

    pub fn unmount(&mut self, unit: usize) -> Result<()> {
        if unit >= 2 {
            bail!("Invalid PC-98 SASI drive unit: {unit}");
        }
        if let Some(ref mut prev) = self.drives[unit] {
            prev.flush()?;
        }
        self.drives[unit] = None;
        Ok(())
    }

    pub fn has_any_drive(&self) -> bool {
        self.drives.iter().any(Option::is_some)
    }

    pub fn drive_geometry(&self, unit: usize) -> Option<HddGeometry> {
        self.drives.get(unit)?.as_ref().map(HddImage::geometry)
    }

    pub fn drive_status(&self, unit: usize) -> SasiDriveStatus {
        match self.drives.get(unit).and_then(|d| d.as_ref()) {
            Some(hdd) => SasiDriveStatus {
                mounted: true,
                path: hdd.path().map(|p| p.to_path_buf()),
                write_protected: hdd.is_write_protected(),
                dirty: hdd.is_dirty(),
                geometry: Some(hdd.geometry()),
            },
            None => SasiDriveStatus::default(),
        }
    }

    pub fn drive_statuses(&self) -> [SasiDriveStatus; 2] {
        [self.drive_status(0), self.drive_status(1)]
    }

    pub fn has_dirty_disk(&self) -> bool {
        self.drives.iter().flatten().any(HddImage::is_dirty)
    }

    pub fn flush_to_disk(&mut self) -> Result<()> {
        for hdd in self.drives.iter_mut().flatten() {
            hdd.flush()?;
        }
        Ok(())
    }

    /// Returns `MEMW_DISK_EQUIP` (`0x055C..0x055D`) high-byte SASI equip bits (`0x0100` / `0x0200`).
    pub fn bios_disk_equip_bits(&self) -> u16 {
        let mut bits = 0u16;
        if self.drives[0].is_some() {
            bits |= 0x0100;
        }
        if self.drives[1].is_some() {
            bits |= 0x0200;
        }
        bits
    }

    pub fn read_sector_direct(
        &mut self,
        unit: usize,
        lba: u32,
        out: &mut [u8],
    ) -> std::result::Result<(), HddError> {
        let Some(hdd) = self.drives.get_mut(unit).and_then(|d| d.as_mut()) else {
            return Err(HddError::NotReady);
        };
        let result = hdd.read_sector(lba, out);
        if result.is_ok() {
            self.note_activity(unit, DiskActivityKind::Read);
        }
        result
    }

    pub fn write_sector_direct(
        &mut self,
        unit: usize,
        lba: u32,
        src: &[u8],
    ) -> std::result::Result<(), HddError> {
        let Some(hdd) = self.drives.get_mut(unit).and_then(|d| d.as_mut()) else {
            return Err(HddError::NotReady);
        };
        let result = hdd.write_sector(lba, src);
        if result.is_ok() {
            self.note_activity(unit, DiskActivityKind::Write);
        }
        result
    }

    pub fn format_track_direct(
        &mut self,
        unit: usize,
        lba: u32,
    ) -> std::result::Result<(), HddError> {
        let Some(hdd) = self.drives.get_mut(unit).and_then(|d| d.as_mut()) else {
            return Err(HddError::NotReady);
        };
        let result = hdd.format_track(lba);
        if result.is_ok() {
            self.note_activity(unit, DiskActivityKind::Write);
        }
        result
    }

    /// Tracks `OUT 0x07EF` writes from `DEFAULT_SASI_BIOS_ROM` (`"sasibios"`).
    pub fn write_bios_trap_port(&mut self, value: u8) {
        if value == SASI_BIOS_TRAP_SEQ[self.trap_seq_pos] {
            self.trap_seq_pos += 1;
            if self.trap_seq_pos == SASI_BIOS_TRAP_SEQ.len() {
                self.trap_seq_pos = 0;
                self.bios_trap_pending = true;
            }
        } else {
            self.trap_seq_pos = usize::from(value == SASI_BIOS_TRAP_SEQ[0]);
        }
    }

    pub fn take_bios_trap(&mut self) -> bool {
        std::mem::take(&mut self.bios_trap_pending)
    }

    #[inline]
    pub fn dma_ready(&self) -> bool {
        (self.ocr & SASIOCR_DMAE) != 0 && matches!(self.phase, SasiPhase::Read | SasiPhase::Write)
    }

    pub fn take_irq_schedule(&mut self) -> bool {
        std::mem::take(&mut self.irq_schedule_req)
    }

    /// Called when the delayed SASI completion timer fires (4000 cycles after command completion).
    /// Returns `true` if IRQ 9 should be asserted on the PIC.
    pub fn fire_delayed_irq(&mut self) -> bool {
        self.phase = SasiPhase::Stat;
        self.isrint = SASIISR_INT;
        (self.ocr & SASIOCR_INTE) != 0
    }

    pub fn dma_read_byte(&mut self) -> u8 {
        if self.phase != SasiPhase::Read {
            return 0;
        }
        let ret = self.dat[self.datpos];
        self.datpos += 1;
        if self.datpos >= self.datsize {
            self.blocks = self.blocks.saturating_sub(1);
            if self.blocks == 0 {
                self.set_stat(0x00);
                // Transition to Stat immediately to stop DMA; delayed IRQ later asserts INT
                self.datsize = 0;
                self.phase = SasiPhase::Stat;
            } else {
                self.sector = self.sector.wrapping_add(1);
                if !self.sasi_seek() {
                    self.set_stat(0x0F);
                    self.phase = SasiPhase::Stat;
                }
            }
        }
        ret
    }

    pub fn dma_write_byte(&mut self, data: u8) {
        if self.phase != SasiPhase::Write {
            return;
        }
        self.dat[self.datpos] = data;
        self.datpos += 1;
        if self.datpos >= self.datsize {
            if !self.sasi_flush_sector() {
                self.set_stat(0x0F);
                self.phase = SasiPhase::Stat;
                return;
            }
            self.blocks = self.blocks.saturating_sub(1);
            if self.blocks == 0 {
                self.set_stat(0x00);
                self.phase = SasiPhase::Stat;
            } else {
                self.sector = self.sector.wrapping_add(1);
                if !self.sasi_prepare_write_sector() {
                    self.set_stat(0x0F);
                    self.phase = SasiPhase::Stat;
                }
            }
        }
    }

    pub fn write_port(&mut self, portnum: u16, value: u8) {
        match portnum {
            0x80 => match self.phase {
                SasiPhase::Free => {
                    if value == 1 {
                        self.phase = SasiPhase::Cmd;
                        self.cmdpos = 0;
                    }
                }
                SasiPhase::Cmd => {
                    if self.cmdpos < self.cmd.len() {
                        self.cmd[self.cmdpos] = value;
                        self.cmdpos += 1;
                        if self.cmdpos >= self.cmd.len() {
                            self.check_cmd();
                        }
                    }
                }
                SasiPhase::C2 => {
                    self.c2pos += 1;
                    if self.c2pos >= 10 {
                        self.set_stat(0x00);
                    }
                }
                SasiPhase::Write => {
                    self.dma_write_byte(value);
                }
                _ => {}
            },
            0x82 => {
                let old_ocr = self.ocr;
                self.ocr = value;
                if (old_ocr & SASIOCR_RST) != 0 && (value & SASIOCR_RST) == 0 {
                    self.phase = SasiPhase::Free;
                }
            }
            _ => {}
        }
    }

    pub fn read_port(&mut self, portnum: u16) -> u8 {
        match portnum {
            0x80 => match self.phase {
                SasiPhase::Read => self.dma_read_byte(),
                SasiPhase::Stat => {
                    let ret = if self.error == 0 { self.stat } else { 0x02 };
                    self.phase = SasiPhase::Msg;
                    ret
                }
                SasiPhase::Msg => {
                    self.phase = SasiPhase::Free;
                    0x00
                }
                SasiPhase::Sense if self.senspos < self.sens.len() => {
                    let ret = self.sens[self.senspos];
                    self.senspos += 1;
                    if self.senspos >= self.sens.len() {
                        self.set_stat(0x00);
                    }
                    ret
                }
                _ => 0x00,
            },
            0x82 => {
                if (self.ocr & SASIOCR_NRDSW) != 0 {
                    let mut ret = self.isrint;
                    self.isrint = 0;
                    if self.phase != SasiPhase::Free {
                        ret |= SASIISR_BSY | SASIISR_REQ;
                        match self.phase {
                            SasiPhase::Cmd => ret |= SASIISR_CXD,
                            SasiPhase::Sense | SasiPhase::Read => ret |= SASIISR_IXO,
                            SasiPhase::Stat => ret |= SASIISR_CXD | SASIISR_IXO,
                            SasiPhase::Msg => ret |= SASIISR_MSG | SASIISR_CXD | SASIISR_IXO,
                            _ => {}
                        }
                    }
                    ret
                } else {
                    let m0 = self.drives[0]
                        .as_ref()
                        .and_then(|d| d.geometry().sasi_media_type)
                        .map(|m| m & 7)
                        .unwrap_or(7);
                    let m1 = self.drives[1]
                        .as_ref()
                        .and_then(|d| d.geometry().sasi_media_type)
                        .map(|m| m & 7)
                        .unwrap_or(7);
                    (m0 << 3) | m1
                }
            }
            _ => 0xFF,
        }
    }

    /// Returns `true` if any mounted drive requires extended INT 1Bh / IDE (>40MB or 512B/sec).
    pub fn has_extended_or_ide_drive(&self) -> bool {
        self.drives
            .iter()
            .flatten()
            .any(|d| d.geometry().interface == HddInterface::Ide)
    }

    /// Consumes and resets per-unit HDD activity flags accumulated since the previous frame.
    pub fn take_activity(&mut self) -> [DiskActivityKind; 2] {
        std::mem::replace(&mut self.activity, [DiskActivityKind::Idle; 2])
    }

    #[inline]
    pub fn is_irq_asserted(&self) -> bool {
        self.isrint != 0
    }

    pub fn status_snapshot(&self) -> SasiStatusSnapshot {
        let phase = match self.phase {
            SasiPhase::Free => 0,
            SasiPhase::Cmd => 1,
            SasiPhase::C2 => 2,
            SasiPhase::Sense => 3,
            SasiPhase::Read => 4,
            SasiPhase::Write => 5,
            SasiPhase::Stat => 6,
            SasiPhase::Msg => 7,
        };
        SasiStatusSnapshot {
            phase,
            ocr: self.ocr,
            stat: self.stat,
            error: self.error,
            unit: self.unit as u8,
            isrint: self.isrint,
            drive0_mounted: u8::from(self.drives[0].is_some()),
            drive1_mounted: u8::from(self.drives[1].is_some()),
            sector: self.sector,
            blocks: self.blocks as u32,
        }
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "phase={:?} ocr={:02X} isrint={:02X} drv=[{},{}]",
            self.phase,
            self.ocr,
            self.isrint,
            self.drives[0].is_some(),
            self.drives[1].is_some()
        )
    }

    fn set_stat(&mut self, error_code: u8) {
        self.error = error_code;
        self.irq_schedule_req = true;
    }

    fn sasi_seek(&mut self) -> bool {
        self.datpos = 0;
        self.datsize = 0;
        let Some(hdd) = self.drives.get_mut(self.unit).and_then(|d| d.as_mut()) else {
            return false;
        };
        if hdd.geometry().sector_size as usize != SASI_SECTOR_SIZE {
            return false;
        }
        if hdd.read_sector(self.sector, &mut self.dat).is_err() {
            return false;
        }
        self.note_activity(self.unit, DiskActivityKind::Read);
        self.datsize = SASI_SECTOR_SIZE;
        true
    }

    fn sasi_prepare_write_sector(&mut self) -> bool {
        self.datpos = 0;
        self.datsize = 0;
        let Some(hdd) = self.drives.get(self.unit).and_then(|d| d.as_ref()) else {
            return false;
        };
        let geom = hdd.geometry();
        if geom.sector_size as usize != SASI_SECTOR_SIZE || self.sector >= geom.total_sectors {
            return false;
        }
        self.dat.fill(0);
        self.datsize = SASI_SECTOR_SIZE;
        true
    }

    fn sasi_flush_sector(&mut self) -> bool {
        self.datpos = 0;
        self.datsize = 0;
        let Some(hdd) = self.drives.get_mut(self.unit).and_then(|d| d.as_mut()) else {
            return false;
        };
        if hdd.geometry().sector_size as usize != SASI_SECTOR_SIZE {
            return false;
        }
        let result = hdd.write_sector(self.sector, &self.dat).is_ok();
        if result {
            self.note_activity(self.unit, DiskActivityKind::Write);
        }
        result
    }

    fn check_cmd(&mut self) {
        let unit = ((self.cmd[1] >> 5) & 1) as usize;
        self.unit = unit;
        match self.cmd[0] {
            0x00 => {
                // Test Drive Ready
                if self.drives[unit].is_some() {
                    self.stat = 0x00;
                    self.set_stat(0x00);
                } else {
                    self.stat = 0x02;
                    self.set_stat(0x7F);
                }
            }
            0x01 => {
                // Recalibrate
                if self.drives[unit].is_some() {
                    self.sector = 0;
                    self.stat = 0x00;
                    self.set_stat(0x00);
                } else {
                    self.stat = 0x02;
                    self.set_stat(0x7F);
                }
            }
            0x03 => {
                // Request Sense Status
                self.phase = SasiPhase::Sense;
                self.senspos = 0;
                self.sens[0] = self.error;
                self.sens[1] = ((self.unit as u8) << 5) | (((self.sector >> 16) as u8) & 0x1F);
                self.sens[2] = (self.sector >> 8) as u8;
                self.sens[3] = self.sector as u8;
                self.error = 0x00;
                self.stat = 0x00;
            }
            0x04 => {
                // Format Drive (unimplemented on SASI controller, returns 0x0F matching NP2)
                self.sector = 0;
                self.stat = 0x00;
                self.set_stat(0x0F);
            }
            0x06 => {
                // Format Track
                self.sector = (((self.cmd[1] & 0x1F) as u32) << 16)
                    | ((self.cmd[2] as u32) << 8)
                    | (self.cmd[3] as u32);
                self.blocks = self.cmd[4] as usize;
                self.stat = 0x00;
                if self.format_track_direct(unit, self.sector).is_ok() {
                    self.set_stat(0x00);
                } else {
                    self.set_stat(0x0F);
                }
            }
            0x08 => {
                // Read Data
                self.sector = (((self.cmd[1] & 0x1F) as u32) << 16)
                    | ((self.cmd[2] as u32) << 8)
                    | (self.cmd[3] as u32);
                self.blocks = self.cmd[4] as usize;
                self.stat = 0x00;
                if self.blocks != 0 && self.sasi_seek() {
                    self.phase = SasiPhase::Read;
                } else {
                    self.set_stat(0x0F);
                }
            }
            0x0A => {
                // Write Data
                self.sector = (((self.cmd[1] & 0x1F) as u32) << 16)
                    | ((self.cmd[2] as u32) << 8)
                    | (self.cmd[3] as u32);
                self.blocks = self.cmd[4] as usize;
                self.stat = 0x00;
                if self.blocks != 0 && self.sasi_prepare_write_sector() {
                    self.phase = SasiPhase::Write;
                } else {
                    self.set_stat(0x0F);
                }
            }
            0x0B => {
                // Seek
                self.sector = (((self.cmd[1] & 0x1F) as u32) << 16)
                    | ((self.cmd[2] as u32) << 8)
                    | (self.cmd[3] as u32);
                self.blocks = self.cmd[4] as usize;
                self.stat = 0x00;
                self.set_stat(0x00);
            }
            0xC2 => {
                // Specify (Initialize Drive Characteristics, 10 parameter bytes)
                self.phase = SasiPhase::C2;
                self.c2pos = 0;
                self.stat = 0x00;
            }
            _ => {
                self.set_stat(0x00);
            }
        }
    }

    #[inline]
    fn note_activity(&mut self, unit: usize, kind: DiskActivityKind) {
        if let Some(slot) = self.activity.get_mut(unit) {
            *slot = slot.merge(kind);
        }
    }
}

impl Default for Pc98Sasi {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::modules::disk::hdd::SASI_SPECS;

    fn make_raw_5mb_hdd() -> HddImage {
        let mut raw = vec![0u8; SASI_SPECS[0].body_bytes() as usize];
        raw[0] = 0xEB;
        raw[255] = 0x55;
        HddImage::from_bytes_sasi(raw, None).unwrap()
    }

    #[test]
    fn sasi_port82_media_type_and_pio_read_write() {
        let mut sasi = Pc98Sasi::new();
        // No drives mounted -> 7<<3 | 7 = 0x3F
        assert_eq!(sasi.read_port(0x82), 0x3F);

        sasi.mount_image(0, make_raw_5mb_hdd()).unwrap();
        // Unit 0 = 5MB (type 0), Unit 1 = absent (7) -> (0<<3) | 7 = 0x07
        assert_eq!(sasi.read_port(0x82), 0x07);

        // Select controller and send Read Data (0x08), unit 0, LBA 0, 1 block
        sasi.write_port(0x82, SASIOCR_NRDSW | SASIOCR_INTE);
        sasi.write_port(0x80, 0x01); // select
        assert_eq!(
            sasi.read_port(0x82) & (SASIISR_BSY | SASIISR_REQ | SASIISR_CXD),
            SASIISR_BSY | SASIISR_REQ | SASIISR_CXD
        );
        for b in [0x08u8, 0x00, 0x00, 0x00, 0x01, 0x00] {
            sasi.write_port(0x80, b);
        }
        assert_eq!(sasi.read_port(0x80), 0xEB);
        for _ in 1..255 {
            let _ = sasi.read_port(0x80);
        }
        assert_eq!(sasi.read_port(0x80), 0x55);
        assert!(sasi.take_irq_schedule());
        assert!(sasi.fire_delayed_irq());
        assert_eq!(sasi.read_port(0x80), 0x00); // STAT
        assert_eq!(sasi.read_port(0x80), 0x00); // MSG -> Free
        assert_eq!(sasi.read_port(0x82) & SASIISR_BSY, 0);

        // Write Data (0x0A) to LBA 1 and read back
        sasi.write_port(0x80, 0x01);
        for b in [0x0Au8, 0x00, 0x00, 0x01, 0x01, 0x00] {
            sasi.write_port(0x80, b);
        }
        for i in 0..256u16 {
            sasi.write_port(0x80, (i & 0xFF) as u8);
        }
        assert!(sasi.take_irq_schedule());
        assert!(sasi.fire_delayed_irq());
        let _ = sasi.read_port(0x80); // STAT
        let _ = sasi.read_port(0x80); // MSG

        let mut verify = [0u8; 256];
        sasi.read_sector_direct(0, 1, &mut verify).unwrap();
        assert_eq!(verify[0], 0x00);
        assert_eq!(verify[42], 42);
        assert_eq!(verify[255], 0xFF);
    }

    #[test]
    fn sasi_bios_trap_sequence_triggers_once() {
        let mut sasi = Pc98Sasi::new();
        for &b in b"noise" {
            sasi.write_bios_trap_port(b);
            assert!(!sasi.take_bios_trap());
        }
        for &b in b"sasibio" {
            sasi.write_bios_trap_port(b);
            assert!(!sasi.take_bios_trap());
        }
        sasi.write_bios_trap_port(b's');
        assert!(sasi.take_bios_trap());
        assert!(!sasi.take_bios_trap());
    }
}
