// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9821 / PC-9801 IDE (ATA) Hard Disk Controller emulation.
// Ports:
// - 0x0430 / 0x0432: IDE bank / channel selection
// - 0x0640: 16-bit Data Register (PIO sector transfer)
// - 0x0642: Error (R) / Features (W)
// - 0x0644: Sector Count
// - 0x0646: Sector Number / LBA[7:0]
// - 0x0648: Cylinder Low / LBA[15:8]
// - 0x064A: Cylinder High / LBA[23:16]
// - 0x064C: Drive/Head / LBA[27:24] (bit4 = Master/Slave, bit6 = LBA mode)
// - 0x064E: Status (R, clears IRQ) / Command (W)
// - 0x074C: Alternate Status (R, no IRQ clear) / Device Control (W: bit2=SRST, bit1=nIEN)
// - 0x074E: Drive Address (R)
// IRQ: IRQ 9 (INT 11h, shared with SASI).
// Referenced from NP2 (`cbus/ideio.c`, `cbus/ideio.h`).

use super::hdd::{HddGeometry, IDE_SECTOR_SIZE, MAX_HDD_SECTOR_SIZE};
use super::sasi::Pc98Sasi;
use crate::machine::snapshot::IdeStatusSnapshot;

pub const IDE_IRQ: u8 = 9;
pub const IDE_DATA_PORT: u16 = 0x0640;

const IDESTAT_ERR: u8 = 0x01;
const IDESTAT_DRQ: u8 = 0x08;
const IDESTAT_DSC: u8 = 0x10;
const IDESTAT_DRDY: u8 = 0x40;
const IDESTAT_BSY: u8 = 0x80;

const IDEERR_ABRT: u8 = 0x04;
const IDEERR_IDNF: u8 = 0x10;

const IDECTRL_NIEN: u8 = 0x02;
const IDECTRL_SRST: u8 = 0x04;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdePhase {
    Idle,
    ReadPio,
    WritePio,
}

#[derive(Debug, Clone)]
struct IdeDriveRegs {
    error: u8,
    features: u8,
    sector_count: u8,
    sector_number: u8,
    cyl_lo: u8,
    cyl_hi: u8,
    drive_head: u8,
    status: u8,
    multiple_sectors: u8,
}

impl Default for IdeDriveRegs {
    fn default() -> Self {
        Self {
            error: 0x01,
            features: 0,
            sector_count: 1,
            sector_number: 1,
            cyl_lo: 0,
            cyl_hi: 0,
            drive_head: 0xA0,
            status: IDESTAT_DRDY | IDESTAT_DSC,
            multiple_sectors: 1,
        }
    }
}

pub struct Pc98Ide {
    bank: [u8; 2],
    ctrl: u8,
    selected_drive: usize, // 0 = Master (hd0), 1 = Slave (hd1)
    regs: [IdeDriveRegs; 2],
    phase: IdePhase,
    buf: [u8; MAX_HDD_SECTOR_SIZE],
    buf_pos: usize,
    buf_len: usize,
    cur_lba: u32,
    sectors_remaining: u32,
    transfer_block_sectors: u32,
    block_sectors_left: u32,
    irq_pending: bool,
}

impl Pc98Ide {
    pub const PC98_PORTS: &'static [u16] = &[
        0x0430, 0x0432, 0x0640, 0x0642, 0x0644, 0x0646, 0x0648, 0x064A, 0x064C, 0x064E, 0x074C,
        0x074E,
    ];

    pub fn new() -> Self {
        Self {
            bank: [0, 0],
            ctrl: 0,
            selected_drive: 0,
            regs: [IdeDriveRegs::default(), IdeDriveRegs::default()],
            phase: IdePhase::Idle,
            buf: [0; MAX_HDD_SECTOR_SIZE],
            buf_pos: 0,
            buf_len: 0,
            cur_lba: 0,
            sectors_remaining: 0,
            transfer_block_sectors: 1,
            block_sectors_left: 0,
            irq_pending: false,
        }
    }

    pub fn reset(&mut self) {
        self.bank = [0, 0];
        self.ctrl = 0;
        self.selected_drive = 0;
        self.regs = [IdeDriveRegs::default(), IdeDriveRegs::default()];
        self.phase = IdePhase::Idle;
        self.buf.fill(0);
        self.buf_pos = 0;
        self.buf_len = 0;
        self.cur_lba = 0;
        self.sectors_remaining = 0;
        self.transfer_block_sectors = 1;
        self.block_sectors_left = 0;
        self.irq_pending = false;
    }

    /// Consumes a pending IDE IRQ edge if interrupts are enabled (`nIEN == 0`).
    pub fn take_irq_request(&mut self) -> bool {
        if self.irq_pending && (self.ctrl & IDECTRL_NIEN) == 0 {
            self.irq_pending = false;
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn is_irq_asserted(&self) -> bool {
        self.irq_pending
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "phase={:?} drv={} bank={:02X}/{:02X} stat={:02X} irq={}",
            self.phase,
            self.selected_drive,
            self.bank[0],
            self.bank[1],
            self.regs[self.selected_drive].status,
            self.irq_pending
        )
    }

    pub fn read_data_u16(&mut self, sasi: &mut Pc98Sasi) -> u16 {
        if !self.primary_channel_selected() || self.phase != IdePhase::ReadPio {
            return 0xFFFF;
        }
        if self.buf_pos + 2 > self.buf_len {
            return 0xFFFF;
        }
        let val = u16::from_le_bytes([self.buf[self.buf_pos], self.buf[self.buf_pos + 1]]);
        self.buf_pos += 2;
        if self.buf_pos >= self.buf_len {
            let drv = self.selected_drive;
            self.sectors_remaining = self.sectors_remaining.saturating_sub(1);
            self.block_sectors_left = self.block_sectors_left.saturating_sub(1);
            if self.sectors_remaining == 0 {
                self.phase = IdePhase::Idle;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC;
            } else {
                self.cur_lba = self.cur_lba.wrapping_add(1);
                let raise_irq = if self.block_sectors_left == 0 {
                    self.block_sectors_left = self
                        .sectors_remaining
                        .min(self.transfer_block_sectors.max(1));
                    true
                } else {
                    false
                };
                if !self.start_read_sector(sasi, raise_irq) {
                    self.phase = IdePhase::Idle;
                    self.regs[drv].error = IDEERR_IDNF;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                    self.raise_irq();
                }
            }
        }
        val
    }

    pub fn write_data_u16(&mut self, value: u16, sasi: &mut Pc98Sasi) {
        if !self.primary_channel_selected() || self.phase != IdePhase::WritePio {
            return;
        }
        if self.buf_pos + 2 > self.buf_len {
            return;
        }
        let bytes = value.to_le_bytes();
        self.buf[self.buf_pos] = bytes[0];
        self.buf[self.buf_pos + 1] = bytes[1];
        self.buf_pos += 2;
        if self.buf_pos >= self.buf_len {
            let drv = self.selected_drive;
            let write_ok = sasi
                .write_sector_direct(drv, self.cur_lba, &self.buf[..self.buf_len])
                .is_ok();
            if !write_ok {
                self.phase = IdePhase::Idle;
                self.regs[drv].error = IDEERR_ABRT;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                self.raise_irq();
                return;
            }
            self.sectors_remaining = self.sectors_remaining.saturating_sub(1);
            self.block_sectors_left = self.block_sectors_left.saturating_sub(1);
            if self.sectors_remaining == 0 {
                self.phase = IdePhase::Idle;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC;
                self.raise_irq();
            } else {
                self.cur_lba = self.cur_lba.wrapping_add(1);
                self.buf_pos = 0;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_DRQ;
                if self.block_sectors_left == 0 {
                    self.block_sectors_left = self
                        .sectors_remaining
                        .min(self.transfer_block_sectors.max(1));
                    self.raise_irq();
                }
            }
        }
    }

    pub fn read_port_u8(&mut self, portnum: u16, sasi: &mut Pc98Sasi) -> u8 {
        match portnum {
            0x0430 => self.bank[0],
            0x0432 => self.bank[1],
            _ if !self.primary_channel_selected() => 0xFF,
            0x0640 => (self.read_data_u16(sasi) & 0xFF) as u8,
            0x0642 => self.regs[self.selected_drive].error,
            0x0644 => self.regs[self.selected_drive].sector_count,
            0x0646 => self.regs[self.selected_drive].sector_number,
            0x0648 => self.regs[self.selected_drive].cyl_lo,
            0x064A => self.regs[self.selected_drive].cyl_hi,
            0x064C => self.regs[self.selected_drive].drive_head,
            0x064E => {
                // Status read clears pending IRQ
                self.irq_pending = false;
                if sasi.drive_geometry(self.selected_drive).is_some() {
                    self.regs[self.selected_drive].status & !IDESTAT_BSY
                } else {
                    0x00
                }
            }
            0x074C => {
                // Alternate Status read does NOT clear IRQ
                if sasi.drive_geometry(self.selected_drive).is_some() {
                    self.regs[self.selected_drive].status & !IDESTAT_BSY
                } else {
                    0x00
                }
            }
            0x074E => {
                let drv_bit = if self.selected_drive == 0 { 0x01 } else { 0x02 };
                0x80 | ((!drv_bit) & 0x03)
            }
            _ => 0xFF,
        }
    }

    pub fn write_port_u8(&mut self, portnum: u16, value: u8, sasi: &mut Pc98Sasi) {
        match portnum {
            0x0430 => {
                self.bank[0] = value;
            }
            0x0432 => {
                self.bank[1] = value;
            }
            _ if !self.primary_channel_selected() => {}
            0x0640 => {
                self.write_data_u16(value as u16, sasi);
            }
            0x0642 => {
                self.regs[0].features = value;
                self.regs[1].features = value;
            }
            0x0644 => {
                self.regs[0].sector_count = value;
                self.regs[1].sector_count = value;
            }
            0x0646 => {
                self.regs[0].sector_number = value;
                self.regs[1].sector_number = value;
            }
            0x0648 => {
                self.regs[0].cyl_lo = value;
                self.regs[1].cyl_lo = value;
            }
            0x064A => {
                self.regs[0].cyl_hi = value;
                self.regs[1].cyl_hi = value;
            }
            0x064C => {
                self.selected_drive = usize::from((value & 0x10) != 0);
                self.regs[self.selected_drive].drive_head = value;
            }
            0x064E => {
                self.exec_command(value, sasi);
            }
            0x074C => {
                let was_rst = (self.ctrl & IDECTRL_SRST) != 0;
                self.ctrl = value;
                if was_rst && (value & IDECTRL_SRST) == 0 {
                    // Software reset release
                    self.regs = [IdeDriveRegs::default(), IdeDriveRegs::default()];
                    self.phase = IdePhase::Idle;
                    self.transfer_block_sectors = 1;
                    self.block_sectors_left = 0;
                    self.irq_pending = false;
                }
            }
            _ => {}
        }
    }

    pub fn status_snapshot(&self) -> IdeStatusSnapshot {
        let phase = match self.phase {
            IdePhase::Idle => 0,
            IdePhase::ReadPio => 1,
            IdePhase::WritePio => 2,
        };
        IdeStatusSnapshot {
            phase,
            selected_drive: self.selected_drive as u8,
            ctrl: self.ctrl,
            irq_pending: u8::from(self.irq_pending),
            bank: self.bank,
            status_master: self.regs[0].status,
            status_slave: self.regs[1].status,
            error_master: self.regs[0].error,
            error_slave: self.regs[1].error,
            _pad: 0,
            cur_lba: self.cur_lba,
            sectors_remaining: self.sectors_remaining,
        }
    }

    #[inline]
    fn primary_channel_selected(&self) -> bool {
        (self.bank[1] & 0x01) == 0
    }

    fn raise_irq(&mut self) {
        if (self.ctrl & IDECTRL_NIEN) == 0 {
            self.irq_pending = true;
        }
    }

    fn decode_lba(regs: &IdeDriveRegs, geom: HddGeometry) -> Option<u32> {
        let is_lba = (regs.drive_head & 0x40) != 0;
        let lba = if is_lba {
            ((regs.drive_head as u32 & 0x0F) << 24)
                | ((regs.cyl_hi as u32) << 16)
                | ((regs.cyl_lo as u32) << 8)
                | (regs.sector_number as u32)
        } else {
            let cyl = ((regs.cyl_hi as u32) << 8) | (regs.cyl_lo as u32);
            let head = (regs.drive_head & 0x0F) as u32;
            let sec = regs.sector_number as u32;
            if sec == 0 || sec > geom.sectors as u32 || head >= geom.surfaces as u32 {
                return None;
            }
            (cyl * (geom.surfaces as u32) + head) * (geom.sectors as u32) + (sec - 1)
        };
        if lba < geom.total_sectors {
            Some(lba)
        } else {
            None
        }
    }

    fn build_identify_block(geom: HddGeometry, multiple_sectors: u8) -> [u8; IDE_SECTOR_SIZE] {
        let mut id = [0u8; IDE_SECTOR_SIZE];
        let set_word = |buf: &mut [u8; IDE_SECTOR_SIZE], word_idx: usize, val: u16| {
            let off = word_idx * 2;
            buf[off] = (val & 0xFF) as u8;
            buf[off + 1] = (val >> 8) as u8;
        };
        let set_ata_str =
            |buf: &mut [u8; IDE_SECTOR_SIZE], word_start: usize, s: &[u8], words: usize| {
                for w in 0..words {
                    let b0 = s.get(w * 2).copied().unwrap_or(b' ');
                    let b1 = s.get(w * 2 + 1).copied().unwrap_or(b' ');
                    // ATA strings are byte-swapped per 16-bit word
                    buf[(word_start + w) * 2] = b1;
                    buf[(word_start + w) * 2 + 1] = b0;
                }
            };

        set_word(&mut id, 0, 0x0040); // Fixed disk
        set_word(&mut id, 1, geom.cylinders.min(16383));
        set_word(&mut id, 3, geom.surfaces as u16);
        set_word(
            &mut id,
            4,
            (geom.sectors as u16).saturating_mul(geom.sector_size),
        );
        set_word(&mut id, 5, geom.sector_size);
        set_word(&mut id, 6, geom.sectors as u16);
        set_ata_str(&mut id, 10, b"QB00000001", 10);
        set_ata_str(&mut id, 23, b"1.00", 4);
        set_ata_str(&mut id, 27, b"QUTEBEE PC-98 IDE HDD", 20);
        set_word(&mut id, 47, 0x8010); // Max 16 sectors per READ/WRITE MULTIPLE
        set_word(&mut id, 49, 0x0200); // LBA supported
        set_word(&mut id, 51, 0x0200); // PIO timing mode
        set_word(&mut id, 53, 0x0001); // Words 54..58 valid
        set_word(&mut id, 54, geom.cylinders.min(16383));
        set_word(&mut id, 55, geom.surfaces as u16);
        set_word(&mut id, 56, geom.sectors as u16);
        let cur_cap = geom.total_sectors;
        set_word(&mut id, 57, (cur_cap & 0xFFFF) as u16);
        set_word(&mut id, 58, (cur_cap >> 16) as u16);
        set_word(&mut id, 59, 0x0100 | (multiple_sectors.max(1) as u16));
        set_word(&mut id, 60, (cur_cap & 0xFFFF) as u16);
        set_word(&mut id, 61, (cur_cap >> 16) as u16);
        id
    }

    fn start_read_sector(&mut self, sasi: &mut Pc98Sasi, raise_irq: bool) -> bool {
        let drv = self.selected_drive;
        let Some(geom) = sasi.drive_geometry(drv) else {
            return false;
        };
        let sec_size = geom.sector_size as usize;
        if sasi
            .read_sector_direct(drv, self.cur_lba, &mut self.buf[..sec_size])
            .is_err()
        {
            return false;
        }
        self.buf_pos = 0;
        self.buf_len = sec_size;
        self.phase = IdePhase::ReadPio;
        self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_DRQ;
        self.regs[drv].error = 0;
        if raise_irq {
            self.raise_irq();
        }
        true
    }

    fn exec_command(&mut self, cmd: u8, sasi: &mut Pc98Sasi) {
        if !self.primary_channel_selected() {
            return;
        }
        let drv = self.selected_drive;
        let Some(geom) = sasi.drive_geometry(drv) else {
            self.regs[drv].error = IDEERR_ABRT;
            self.regs[drv].status = IDESTAT_ERR;
            return;
        };

        self.phase = IdePhase::Idle;
        self.buf_pos = 0;
        self.buf_len = 0;

        match cmd {
            // Recalibrate / Seek / Standby / Idle / Flush Cache / Init Dev Params
            0x10..=0x1F | 0x70..=0x7F | 0x91 | 0xE0 | 0xE1 | 0xE7 => {
                self.regs[drv].error = 0;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC;
                self.raise_irq();
            }
            // Execute Device Diagnostic
            0x90 => {
                self.regs[0].error = 0x01;
                self.regs[1].error = 0x01;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC;
                self.raise_irq();
            }
            // Set Multiple Mode
            0xC6 => {
                let sc = self.regs[drv].sector_count;
                if sc == 0 || sc <= 16 {
                    self.regs[drv].multiple_sectors = sc.max(1);
                    self.regs[drv].error = 0;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC;
                } else {
                    self.regs[drv].error = IDEERR_ABRT;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                }
                self.raise_irq();
            }
            // Set Features (accept silently)
            0xEF => {
                self.regs[drv].error = 0;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC;
                self.raise_irq();
            }
            // Identify Device
            0xEC => {
                self.buf = Self::build_identify_block(geom, self.regs[drv].multiple_sectors);
                self.buf_pos = 0;
                self.buf_len = IDE_SECTOR_SIZE;
                self.sectors_remaining = 1;
                self.transfer_block_sectors = 1;
                self.block_sectors_left = 1;
                self.phase = IdePhase::ReadPio;
                self.regs[drv].error = 0;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_DRQ;
                self.raise_irq();
            }
            // Read Sectors / Read Multiple
            0x20 | 0x21 | 0xC4 => {
                let Some(lba) = Self::decode_lba(&self.regs[drv], geom) else {
                    self.regs[drv].error = IDEERR_IDNF;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                    self.raise_irq();
                    return;
                };
                let count = if self.regs[drv].sector_count == 0 {
                    256u32
                } else {
                    self.regs[drv].sector_count as u32
                };
                let block_sz = if cmd == 0xC4 {
                    self.regs[drv].multiple_sectors.max(1) as u32
                } else {
                    1
                };
                self.cur_lba = lba;
                self.sectors_remaining = count;
                self.transfer_block_sectors = block_sz;
                self.block_sectors_left = count.min(block_sz);
                if !self.start_read_sector(sasi, true) {
                    self.regs[drv].error = IDEERR_IDNF;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                    self.raise_irq();
                }
            }
            // Write Sectors / Write Multiple
            0x30 | 0x31 | 0xC5 => {
                let Some(lba) = Self::decode_lba(&self.regs[drv], geom) else {
                    self.regs[drv].error = IDEERR_IDNF;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                    self.raise_irq();
                    return;
                };
                let count = if self.regs[drv].sector_count == 0 {
                    256u32
                } else {
                    self.regs[drv].sector_count as u32
                };
                let block_sz = if cmd == 0xC5 {
                    self.regs[drv].multiple_sectors.max(1) as u32
                } else {
                    1
                };
                self.cur_lba = lba;
                self.sectors_remaining = count;
                self.transfer_block_sectors = block_sz;
                self.block_sectors_left = count.min(block_sz);
                self.buf_pos = 0;
                self.buf_len = geom.sector_size as usize;
                self.phase = IdePhase::WritePio;
                self.regs[drv].error = 0;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_DRQ;
            }
            // Read Verify Sectors
            0x40 | 0x41 => {
                let Some(lba) = Self::decode_lba(&self.regs[drv], geom) else {
                    self.regs[drv].error = IDEERR_IDNF;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                    self.raise_irq();
                    return;
                };
                let count = if self.regs[drv].sector_count == 0 {
                    256u32
                } else {
                    self.regs[drv].sector_count as u32
                };
                if lba.saturating_add(count) <= geom.total_sectors {
                    self.regs[drv].error = 0;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC;
                } else {
                    self.regs[drv].error = IDEERR_IDNF;
                    self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                }
                self.raise_irq();
            }
            _ => {
                self.regs[drv].error = IDEERR_ABRT;
                self.regs[drv].status = IDESTAT_DRDY | IDESTAT_DSC | IDESTAT_ERR;
                self.raise_irq();
            }
        }
    }
}

impl Default for Pc98Ide {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::modules::disk::hdd::{DiskActivityKind, HddImage};

    fn make_512b_nhd(cylinders: u32, surfaces: u16, sectors: u16) -> HddImage {
        let body = (cylinders as usize) * (surfaces as usize) * (sectors as usize) * 512;
        let mut buf = vec![0u8; 512 + body];
        buf[0..15].copy_from_slice(b"T98HDDIMAGE.R0\0");
        buf[0x110..0x114].copy_from_slice(&512u32.to_le_bytes());
        buf[0x114..0x118].copy_from_slice(&cylinders.to_le_bytes());
        buf[0x118..0x11A].copy_from_slice(&surfaces.to_le_bytes());
        buf[0x11A..0x11C].copy_from_slice(&sectors.to_le_bytes());
        buf[0x11C..0x11E].copy_from_slice(&512u16.to_le_bytes());
        HddImage::from_bytes(buf, None).unwrap()
    }

    #[test]
    fn ide_identify_pio_write_read_lba_chs_and_activity() {
        let mut sasi = Pc98Sasi::new();
        sasi.mount_image(0, make_512b_nhd(8, 2, 4)).unwrap();
        let mut ide = Pc98Ide::new();

        // 1. IDENTIFY DEVICE (0xEC)
        ide.write_port_u8(0x064C, 0xA0, &mut sasi); // Master
        ide.write_port_u8(0x064E, 0xEC, &mut sasi);
        assert!(ide.take_irq_request());
        assert_ne!(ide.read_port_u8(0x074C, &mut sasi) & IDESTAT_DRQ, 0);
        let mut id_words = [0u16; 256];
        for w in &mut id_words {
            *w = ide.read_data_u16(&mut sasi);
        }
        assert_eq!(id_words[1], 8); // cylinders
        assert_eq!(id_words[3], 2); // surfaces
        assert_eq!(id_words[5], 512); // sector_size
        assert_eq!(id_words[6], 4); // sectors
        assert_eq!(id_words[60] as u32 | ((id_words[61] as u32) << 16), 64);

        // 2. WRITE SECTORS (0x30) via LBA28 to LBA 5
        ide.write_port_u8(0x0644, 1, &mut sasi); // sector count = 1
        ide.write_port_u8(0x0646, 5, &mut sasi); // LBA[7:0] = 5
        ide.write_port_u8(0x0648, 0, &mut sasi);
        ide.write_port_u8(0x064A, 0, &mut sasi);
        ide.write_port_u8(0x064C, 0xE0, &mut sasi); // Master + LBA
        ide.write_port_u8(0x064E, 0x30, &mut sasi);
        for i in 0..256u16 {
            ide.write_data_u16(0xA000 | i, &mut sasi);
        }
        assert!(ide.take_irq_request());
        assert_eq!(
            sasi.take_activity(),
            [DiskActivityKind::Write, DiskActivityKind::Idle]
        );

        // 3. READ SECTORS (0x20) via CHS: LBA 5 on (2H, 4S) => C=0, H=1, S=2
        ide.write_port_u8(0x0644, 1, &mut sasi);
        ide.write_port_u8(0x0646, 2, &mut sasi); // sector 2 (1-based)
        ide.write_port_u8(0x0648, 0, &mut sasi); // cyl lo 0
        ide.write_port_u8(0x064A, 0, &mut sasi); // cyl hi 0
        ide.write_port_u8(0x064C, 0xA1, &mut sasi); // Master + CHS + head 1
        ide.write_port_u8(0x064E, 0x20, &mut sasi);
        // Alt Status (0x074C) must NOT clear IRQ, Status (0x064E) DOES clear IRQ
        let alt = ide.read_port_u8(0x074C, &mut sasi);
        assert_ne!(alt & IDESTAT_DRQ, 0);
        assert!(ide.take_irq_request());
        for i in 0..256u16 {
            assert_eq!(ide.read_data_u16(&mut sasi), 0xA000 | i);
        }
        assert_eq!(
            sasi.take_activity(),
            [DiskActivityKind::Read, DiskActivityKind::Idle]
        );

        // 4. Secondary bank select (0x0432 bit0 = 1) returns 0xFF
        ide.write_port_u8(0x0432, 0x01, &mut sasi);
        assert_eq!(ide.read_port_u8(0x064E, &mut sasi), 0xFF);
        ide.write_port_u8(0x0432, 0x00, &mut sasi);
        assert_ne!(ide.read_port_u8(0x064E, &mut sasi) & IDESTAT_DRDY, 0);
    }
}
