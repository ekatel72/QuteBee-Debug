// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC uPD765A Floppy Disk Controller emulation for PC-9801.
// Behavior and command parameter table referenced from NP2 (`io/fdc.c`, `io/fdc.h`).

use super::fdi::{DiskMediaType, FddError, FloppyDiskImage, SectorId};
use super::hdd::DiskActivityKind;
use anyhow::Result;
use std::path::PathBuf;

pub const FDC_DMACH_2HD: u8 = 2;
pub const FDC_DMACH_2DD: u8 = 3;
pub const FDC_IRQ_1MB: u8 = 11;
pub const FDC_IRQ_640K: u8 = 10;

const FDCSTAT_CB: u8 = 0x10; // FDC Busy
const FDCSTAT_NDM: u8 = 0x20; // Execution Phase (Non-DMA)
const FDCSTAT_DIO: u8 = 0x40; // Data I/O Direction (1=FDC->CPU, 0=CPU->FDC)
const FDCSTAT_RQM: u8 = 0x80; // Request for Master

const FDCRLT_NR: u32 = 0x0000_0008; // ST0: Not Ready
const FDCRLT_SE: u32 = 0x0000_0020; // ST0: Seek End
const FDCRLT_IC0: u32 = 0x0000_0040; // ST0: Abnormal Termination
const FDCRLT_IC1: u32 = 0x0000_0080; // ST0: Invalid Command
const FDCRLT_MA: u32 = 0x0000_0100; // ST1: Missing Address Mark
const FDCRLT_NW: u32 = 0x0000_0200; // ST1: Not Writable
const FDCRLT_ND: u32 = 0x0000_0400; // ST1: No Data
const FDCRLT_EN: u32 = 0x0000_8000; // ST1: End of Cylinder

const FDCCMD_TABLE: [usize; 32] = [
    0, 0, 8, 2, 1, 8, 8, 1, 0, 8, 1, 0, 8, 5, 0, 2, 0, 8, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 8, 0, 0,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FdcEvent {
    Neutral,
    CmdRecv,
    BufRecv,
    BufSend,
    BufSend2,
    NextData,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FddDriveStatus {
    pub inserted: bool,
    pub path: Option<PathBuf>,
    pub write_protected: bool,
    pub dirty: bool,
}

pub struct Pc98Fdc {
    drives: [Option<FloppyDiskImage>; 4],
    equip: u8,
    ctrl_media: DiskMediaType,

    us: usize,
    hd: u8,
    mt: u8,
    mf: u8,
    sk: u8,
    c: u8,
    h: u8,
    r: u8,
    n: u8,
    eot: u8,
    gpl: u8,
    dtl: u8,
    srt: u8,
    hut: u8,
    hlt: u8,
    nd: u8,
    ncn: u8,
    sc: u8,
    fmt_fill: u8,
    fmt_remain: u8,

    status: u8,
    intreq: bool,
    lastdata: u8,
    tc: bool,
    dma_ready: bool,
    irq_schedule_req: Option<u8>,

    crcn: [usize; 4],
    ctrlreg: u8,
    chgreg: u8,
    stat: [u32; 4],
    treg: [u8; 4],

    event: FdcEvent,
    cmd: u8,
    cmds: [u8; 16],
    cmdp: usize,
    cmdcnt: usize,
    buf: Vec<u8>,
    bufp: usize,
    bufcnt: usize,
    activity: [DiskActivityKind; 2],
}

impl Pc98Fdc {
    pub const PC98_PORTS: &'static [u16] = &[0x90, 0x92, 0x94, 0xBE, 0xC8, 0xCA, 0xCC];

    pub fn new() -> Self {
        let mut fdc = Self {
            drives: [None, None, None, None],
            equip: 0x03,
            ctrl_media: DiskMediaType::Disk2HD,
            us: 0,
            hd: 0,
            mt: 0,
            mf: 0,
            sk: 0,
            c: 0,
            h: 0,
            r: 0,
            n: 0,
            eot: 0,
            gpl: 0,
            dtl: 0,
            srt: 0,
            hut: 0,
            hlt: 0,
            nd: 0,
            ncn: 0,
            sc: 0,
            fmt_fill: 0xE5,
            fmt_remain: 0,
            status: FDCSTAT_RQM,
            intreq: false,
            lastdata: 0,
            tc: false,
            dma_ready: false,
            irq_schedule_req: None,
            crcn: [0; 4],
            ctrlreg: 0,
            chgreg: 0x03, // 1MB I/F + 2HD
            stat: [0; 4],
            treg: [0; 4],
            event: FdcEvent::Neutral,
            cmd: 0,
            cmds: [0; 16],
            cmdp: 0,
            cmdcnt: 0,
            buf: vec![0u8; 0x8000],
            bufp: 0,
            bufcnt: 0,
            activity: [DiskActivityKind::Idle; 2],
        };
        fdc.reset();
        fdc
    }

    pub fn reset(&mut self) {
        self.equip = 0x03;
        self.ctrl_media = DiskMediaType::Disk2HD;
        self.us = 0;
        self.hd = 0;
        self.mt = 0;
        self.mf = 0;
        self.sk = 0;
        self.c = 0;
        self.h = 0;
        self.r = 0;
        self.n = 0;
        self.eot = 0;
        self.gpl = 0;
        self.dtl = 0;
        self.ncn = 0;
        self.sc = 0;
        self.fmt_remain = 0;
        self.status = FDCSTAT_RQM;
        self.intreq = false;
        self.lastdata = 0;
        self.tc = false;
        self.dma_ready = false;
        self.irq_schedule_req = None;
        self.crcn = [0; 4];
        self.ctrlreg = 0;
        self.chgreg = 0x03;
        self.stat = [0; 4];
        self.treg = [0; 4];
        self.event = FdcEvent::Neutral;
        self.cmd = 0;
        self.cmdp = 0;
        self.cmdcnt = 0;
        self.bufp = 0;
        self.bufcnt = 0;
        self.activity = [DiskActivityKind::Idle; 2];
    }

    pub fn insert_disk(
        &mut self,
        drive: usize,
        data: Vec<u8>,
        path: Option<PathBuf>,
    ) -> Result<()> {
        self.insert_disk_with_protect(drive, data, path, false)
    }

    pub fn insert_disk_with_protect(
        &mut self,
        drive: usize,
        data: Vec<u8>,
        path: Option<PathBuf>,
        force_write_protect: bool,
    ) -> Result<()> {
        if drive >= 4 {
            anyhow::bail!("Invalid PC-98 FDD drive number: {drive}");
        }
        let mut img = FloppyDiskImage::from_bytes(data, path)?;
        if force_write_protect {
            img.set_write_protected(true);
        }
        if let Some(ref mut prev) = self.drives[drive] {
            prev.flush_to_disk()?;
        }
        self.drives[drive] = Some(img);
        self.crcn[drive] = 0;
        self.equip |= 1u8 << drive;
        Ok(())
    }

    pub fn eject_disk(&mut self, drive: usize) -> Result<()> {
        if drive >= 4 {
            anyhow::bail!("Invalid PC-98 FDD drive number: {drive}");
        }
        if let Some(ref mut prev) = self.drives[drive] {
            prev.flush_to_disk()?;
        }
        self.drives[drive] = None;
        self.crcn[drive] = 0;
        Ok(())
    }

    /// Signals a uPD765A Ready-line state change (`ST0 = 0xC0 | drive` when ready,
    /// `0xC8 | drive` when ejected/not ready) and schedules the active FDC IRQ
    pub fn notify_media_change(&mut self, drive: usize) {
        if drive >= 4 {
            return;
        }
        let mut st0 = FDCRLT_IC0 | FDCRLT_IC1 | (drive as u32);
        if self.drives[drive].is_none() {
            st0 |= FDCRLT_NR;
        }
        self.stat[drive] = st0;
        if self.event == FdcEvent::Neutral {
            self.schedule_irq();
        }
    }

    pub fn set_write_protected(&mut self, drive: usize, protected: bool) -> Result<()> {
        if drive >= 4 {
            anyhow::bail!("Invalid PC-98 FDD drive number: {drive}");
        }
        if let Some(ref mut disk) = self.drives[drive] {
            disk.set_write_protected(protected);
        }
        Ok(())
    }

    pub fn drive_status(&self, drive: usize) -> FddDriveStatus {
        match self.drives.get(drive).and_then(|d| d.as_ref()) {
            Some(disk) => FddDriveStatus {
                inserted: true,
                path: disk.path().map(|p| p.to_path_buf()),
                write_protected: disk.is_write_protected(),
                dirty: disk.is_dirty(),
            },
            None => FddDriveStatus::default(),
        }
    }

    pub fn drive_statuses(&self) -> [FddDriveStatus; 2] {
        [self.drive_status(0), self.drive_status(1)]
    }

    pub fn has_dirty_disk(&self) -> bool {
        self.drives.iter().flatten().any(|d| d.is_dirty())
    }

    pub fn flush_to_disk(&mut self) -> Result<()> {
        for disk in self.drives.iter_mut().flatten() {
            disk.flush_to_disk()?;
        }
        Ok(())
    }

    #[inline]
    pub fn is_1mb_if(&self) -> bool {
        (self.chgreg & 0x01) != 0
    }

    #[inline]
    pub fn active_dma_channel(&self) -> u8 {
        if self.is_1mb_if() {
            FDC_DMACH_2HD
        } else {
            FDC_DMACH_2DD
        }
    }

    #[inline]
    pub fn active_irq(&self) -> u8 {
        if self.is_1mb_if() {
            FDC_IRQ_1MB
        } else {
            FDC_IRQ_640K
        }
    }

    #[inline]
    pub fn dma_ready(&self) -> bool {
        self.dma_ready
    }

    pub fn take_irq_schedule(&mut self) -> Option<u8> {
        self.irq_schedule_req.take()
    }

    pub fn fire_delayed_irq(&mut self) -> u8 {
        self.intreq = true;
        self.active_irq()
    }

    pub fn set_tc(&mut self) {
        self.tc = true;
    }

    fn schedule_irq(&mut self) {
        self.irq_schedule_req = Some(self.active_irq());
    }

    fn status_reset(&mut self) {
        self.event = FdcEvent::Neutral;
        self.status = FDCSTAT_RQM;
        self.dma_ready = false;
        self.tc = false;
    }

    fn port_matches_active_if(&self, portnum: u16) -> bool {
        // 0x90..0x94: (port >> 4) & 1 == 1, 0xC8..0xCC: (port >> 4) & 1 == 0
        ((((portnum >> 4) as u8) ^ self.chgreg) & 1) == 0
    }

    pub fn read_port(&mut self, portnum: u16, dipsw0: u8) -> u8 {
        match portnum {
            0xBE => (self.chgreg & 0x03) | 0xF8,
            0x90 | 0xC8 => {
                if !self.port_matches_active_if(portnum) {
                    return 0xFF;
                }
                self.status
            }
            0x92 | 0xCA => {
                if !self.port_matches_active_if(portnum) {
                    return 0xFF;
                }
                if (self.status & (FDCSTAT_RQM | FDCSTAT_DIO)) == (FDCSTAT_RQM | FDCSTAT_DIO) {
                    self.dma_read_byte()
                } else {
                    self.lastdata
                }
            }
            0x94 | 0xCC => {
                if !self.port_matches_active_if(portnum) {
                    return 0xFF;
                }
                let mut ret = 0x40u8;
                if (portnum & 0x10) == 0 {
                    ret |= 0x30;
                }
                if (dipsw0 & 0x08) != 0 {
                    ret |= 0x04;
                } else {
                    ret |= 0x08;
                }
                ret
            }
            _ => 0xFF,
        }
    }

    pub fn write_port(&mut self, portnum: u16, value: u8) {
        match portnum {
            0xBE => {
                self.chgreg = value;
                self.ctrl_media = if (value & 0x02) != 0 {
                    DiskMediaType::Disk2HD
                } else {
                    DiskMediaType::Disk2DD
                };
            }
            0x92 | 0xCA => {
                if !self.port_matches_active_if(portnum) {
                    return;
                }
                if (self.status & (FDCSTAT_RQM | FDCSTAT_DIO)) == FDCSTAT_RQM {
                    self.dma_write_byte(value);
                }
            }
            0x94 | 0xCC => {
                if !self.port_matches_active_if(portnum) {
                    return;
                }
                if ((self.ctrlreg ^ value) & 0x10) != 0 || (value & 0x80) != 0 {
                    self.status_reset();
                }
                self.ctrlreg = value;
            }
            _ => {}
        }
    }

    pub fn dma_write_byte(&mut self, data: u8) {
        match self.event {
            FdcEvent::BufRecv => {
                if self.bufp < self.buf.len() {
                    self.buf[self.bufp] = data;
                    self.bufp += 1;
                }
                self.bufcnt = self.bufcnt.saturating_sub(1);
                if self.bufcnt == 0 || self.tc {
                    self.status &= !FDCSTAT_RQM;
                    self.exec_current_cmd();
                }
            }
            FdcEvent::CmdRecv => {
                if self.cmdp < self.cmds.len() {
                    self.cmds[self.cmdp] = data;
                    self.cmdp += 1;
                }
                self.cmdcnt = self.cmdcnt.saturating_sub(1);
                if self.cmdcnt == 0 {
                    self.status &= !FDCSTAT_RQM;
                    self.exec_current_cmd();
                }
            }
            _ => {
                self.cmd = data;
                self.mt = (data >> 7) & 1;
                self.mf = data & 0x40;
                self.sk = (data >> 5) & 1;
                let param_len = FDCCMD_TABLE[(data & 0x1F) as usize];
                if param_len > 0 {
                    self.event = FdcEvent::CmdRecv;
                    self.cmdp = 0;
                    self.cmdcnt = param_len;
                    self.status = FDCSTAT_RQM | FDCSTAT_CB;
                } else {
                    self.status &= !FDCSTAT_RQM;
                    self.exec_current_cmd();
                }
            }
        }
    }

    pub fn dma_read_byte(&mut self) -> u8 {
        match self.event {
            FdcEvent::BufSend => {
                if self.bufp < self.buf.len() {
                    self.lastdata = self.buf[self.bufp];
                    self.bufp += 1;
                }
                self.bufcnt = self.bufcnt.saturating_sub(1);
                if self.bufcnt == 0 {
                    self.event = FdcEvent::Neutral;
                    self.status = FDCSTAT_RQM;
                }
            }
            FdcEvent::BufSend2 => {
                if self.bufcnt > 0 && self.bufp < self.buf.len() {
                    self.lastdata = self.buf[self.bufp];
                    self.bufp += 1;
                    self.bufcnt -= 1;
                }
                if self.tc {
                    if self.bufcnt == 0 {
                        self.r = self.r.wrapping_add(1);
                        let id = self.current_sector_id();
                        let exists = self.drives[self.us].as_ref().is_some_and(|d| {
                            d.sector_exists(self.treg[self.us], self.hd, id, self.ctrl_media)
                        });
                        if self.mt != 0 && !exists {
                            self.c = self.c.wrapping_add(self.hd);
                            self.h = self.hd ^ 1;
                            self.r = 1;
                        }
                    }
                    self.send_success7();
                    return self.lastdata;
                }
                if self.bufcnt == 0 {
                    self.event = FdcEvent::NextData;
                    self.status &= !(FDCSTAT_RQM | FDCSTAT_NDM);
                    self.exec_current_cmd();
                }
            }
            _ => {}
        }
        self.lastdata
    }

    /// Consumes and resets per-drive FDD activity flags accumulated since the previous frame.
    pub fn take_activity(&mut self) -> [DiskActivityKind; 2] {
        std::mem::replace(&mut self.activity, [DiskActivityKind::Idle; 2])
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "event={:?} msr={:02X} cmd={:02X} us={} media={:?} CHRN=({:02X},{:02X},{:02X},{:02X}) \
             intreq={} tc={} dma_ready={} irq_sched={:?} ctrl={:02X} chg={:02X} \
             buf=({}/{}) stat0..1=[{:08X},{:08X}] treg0..1=[{:02X},{:02X}]",
            self.event,
            self.status,
            self.cmd,
            self.us,
            self.ctrl_media,
            self.c,
            self.h,
            self.r,
            self.n,
            self.intreq,
            self.tc,
            self.dma_ready,
            self.irq_schedule_req,
            self.ctrlreg,
            self.chgreg,
            self.bufp,
            self.bufcnt,
            self.stat[0],
            self.stat[1],
            self.treg[0],
            self.treg[1],
        )
    }

    fn current_sector_id(&self) -> SectorId {
        SectorId {
            c: self.c,
            h: self.h,
            r: self.r,
            n: self.n,
        }
    }

    fn get_hdus(&mut self) {
        self.hd = (self.cmds[0] >> 2) & 1;
        self.us = (self.cmds[0] & 3) as usize;
    }

    fn get_chrn(&mut self) {
        self.c = self.cmds[1];
        self.h = self.cmds[2];
        self.r = self.cmds[3];
        self.n = self.cmds[4];
    }

    fn get_eot_gpl_dtl(&mut self) {
        self.eot = self.cmds[5];
        self.gpl = self.cmds[6];
        self.dtl = self.cmds[7];
    }

    fn send_error7(&mut self) {
        self.tc = false;
        self.event = FdcEvent::BufSend;
        self.bufp = 0;
        self.bufcnt = 7;
        let st = self.stat[self.us];
        self.buf[0] = (st & 0xFF) as u8;
        self.buf[1] = ((st >> 8) & 0xFF) as u8;
        self.buf[2] = ((st >> 16) & 0xFF) as u8;
        self.buf[3] = self.c;
        self.buf[4] = self.h;
        self.buf[5] = self.r;
        self.buf[6] = self.n;
        self.status = FDCSTAT_RQM | FDCSTAT_CB | FDCSTAT_DIO;
        self.stat[self.us] = 0;
        self.dma_ready = false;
        self.schedule_irq();
    }

    fn send_success7(&mut self) {
        self.tc = false;
        self.event = FdcEvent::BufSend;
        self.bufp = 0;
        self.bufcnt = 7;
        self.buf[0] = (self.hd << 2) | (self.us as u8);
        self.buf[1] = 0;
        self.buf[2] = 0;
        self.buf[3] = self.c;
        self.buf[4] = self.h;
        self.buf[5] = self.r;
        self.buf[6] = self.n;
        self.status = FDCSTAT_RQM | FDCSTAT_CB | FDCSTAT_DIO;
        self.stat[self.us] = 0;
        self.dma_ready = false;
        self.schedule_irq();
    }

    fn drive_check(&mut self, protect_check: bool) -> bool {
        let Some(ref disk) = self.drives[self.us] else {
            self.stat[self.us] = FDCRLT_IC0 | FDCRLT_NR | ((self.hd as u32) << 2) | self.us as u32;
            self.send_error7();
            return false;
        };
        if protect_check && disk.is_write_protected() {
            self.stat[self.us] = FDCRLT_IC0 | FDCRLT_NW | ((self.hd as u32) << 2) | self.us as u32;
            self.send_error7();
            return false;
        }
        true
    }

    fn exec_current_cmd(&mut self) {
        match self.cmd & 0x1F {
            0x02 | 0x06 | 0x0C => self.cmd_read_data(),
            0x03 => self.cmd_specify(),
            0x04 => self.cmd_sense_device_status(),
            0x05 | 0x09 => self.cmd_write_data(),
            0x07 => self.cmd_recalibrate(),
            0x08 => self.cmd_sense_interrupt_status(),
            0x0A => self.cmd_read_id(),
            0x0D => self.cmd_write_id(),
            0x0F => self.cmd_seek(),
            _ => self.cmd_invalid(),
        }
    }

    fn cmd_invalid(&mut self) {
        self.event = FdcEvent::BufSend;
        self.bufp = 0;
        self.bufcnt = 1;
        self.buf[0] = 0x80;
        self.status = FDCSTAT_RQM | FDCSTAT_CB | FDCSTAT_DIO;
    }

    fn cmd_specify(&mut self) {
        self.srt = self.cmds[0] >> 4;
        self.hut = self.cmds[0] & 0x0F;
        self.hlt = self.cmds[1] >> 1;
        self.nd = self.cmds[1] & 1;
        self.stat[self.us] = ((self.hd as u32) << 2) | (self.us as u32);
        self.event = FdcEvent::Neutral;
        self.status = FDCSTAT_RQM;
    }

    fn cmd_sense_device_status(&mut self) {
        self.get_hdus();
        let mut st3 = (self.hd << 2) | (self.us as u8);
        self.stat[self.us] = st3 as u32;
        if (self.equip & (1u8 << self.us)) != 0 {
            st3 |= 0x08; // Two Side
            if self.treg[self.us] == 0 {
                st3 |= 0x10; // Track 0
            }
            if let Some(ref disk) = self.drives[self.us] {
                st3 |= 0x20; // Ready
                if disk.is_write_protected() {
                    st3 |= 0x40; // Write Protect
                }
            }
        } else {
            st3 |= 0x80; // Fault
        }
        self.buf[0] = st3;
        self.bufp = 0;
        self.bufcnt = 1;
        self.event = FdcEvent::BufSend;
        self.status = FDCSTAT_RQM | FDCSTAT_CB | FDCSTAT_DIO;
    }

    fn read_sector_into_buf(&mut self) {
        self.stat[self.us] = ((self.hd as u32) << 2) | (self.us as u32);
        if !self.drive_check(false) {
            return;
        }
        let id = self.current_sector_id();
        let cyl = self.treg[self.us];
        let mfm = self.mf != 0;
        let res = self.drives[self.us].as_ref().unwrap().read_sector(
            cyl,
            self.hd,
            id,
            mfm,
            self.ctrl_media,
            &mut self.buf,
        );
        match res {
            Ok(size) => {
                self.bufcnt = size;
                self.bufp = 0;
                self.event = FdcEvent::BufSend2;
                self.status = FDCSTAT_NDM | FDCSTAT_CB;
                if (self.ctrlreg & 0x10) == 0 {
                    self.status |= FDCSTAT_RQM | FDCSTAT_DIO;
                }
                self.dma_ready = true;
                self.note_activity(self.us, DiskActivityKind::Read);
            }
            Err(_) => {
                self.stat[self.us] =
                    (self.us as u32) | ((self.hd as u32) << 2) | FDCRLT_IC0 | FDCRLT_ND;
                self.send_error7();
            }
        }
    }

    fn cmd_read_data(&mut self) {
        match self.event {
            FdcEvent::CmdRecv => {
                self.get_hdus();
                self.get_chrn();
                self.get_eot_gpl_dtl();
                self.read_sector_into_buf();
            }
            FdcEvent::NextData => {
                self.bufcnt = 0;
                if self.r == self.eot {
                    if self.mt != 0 && self.hd == 0 {
                        self.hd = 1;
                        self.h = 1;
                        self.r = 1;
                    } else {
                        self.r = self.r.wrapping_add(1);
                        self.stat[self.us] =
                            (self.us as u32) | ((self.hd as u32) << 2) | FDCRLT_IC0 | FDCRLT_EN;
                        self.send_error7();
                        return;
                    }
                } else {
                    self.r = self.r.wrapping_add(1);
                }
                self.read_sector_into_buf();
            }
            _ => {
                self.event = FdcEvent::Neutral;
                self.status = FDCSTAT_RQM;
            }
        }
    }

    fn cmd_write_data(&mut self) {
        match self.event {
            FdcEvent::CmdRecv => {
                self.get_hdus();
                self.get_chrn();
                self.get_eot_gpl_dtl();
                self.stat[self.us] = ((self.hd as u32) << 2) | (self.us as u32);
                if self.drive_check(true) {
                    self.event = FdcEvent::BufRecv;
                    self.bufcnt = 128usize << (self.n.min(7));
                    self.bufp = 0;
                    self.status = FDCSTAT_NDM | FDCSTAT_CB;
                    if (self.ctrlreg & 0x10) == 0 {
                        self.status |= FDCSTAT_RQM;
                    }
                    self.dma_ready = true;
                }
            }
            FdcEvent::BufRecv => {
                if !self.drive_check(true) {
                    return;
                }
                let sector_size = 128usize << (self.n.min(7));
                if self.bufp < sector_size && sector_size <= self.buf.len() {
                    self.buf[self.bufp..sector_size].fill(0);
                }
                let id = self.current_sector_id();
                let cyl = self.treg[self.us];
                let mfm = self.mf != 0;
                let res = self.drives[self.us].as_mut().unwrap().write_sector(
                    cyl,
                    self.hd,
                    id,
                    mfm,
                    self.ctrl_media,
                    &self.buf,
                );
                if let Err(err) = res {
                    let flag = if err == FddError::WriteProtected {
                        FDCRLT_NW
                    } else {
                        FDCRLT_ND
                    };
                    self.stat[self.us] =
                        (self.us as u32) | ((self.hd as u32) << 2) | FDCRLT_IC0 | flag;
                    self.send_error7();
                    return;
                }
                self.note_activity(self.us, DiskActivityKind::Write);
                if self.tc {
                    self.send_success7();
                    return;
                }
                if self.r == self.eot {
                    if self.mt != 0 && self.hd == 0 {
                        self.hd = 1;
                        self.h = 1;
                        self.r = 1;
                    } else {
                        self.r = self.r.wrapping_add(1);
                        self.stat[self.us] =
                            (self.us as u32) | ((self.hd as u32) << 2) | FDCRLT_IC0 | FDCRLT_EN;
                        self.send_error7();
                        return;
                    }
                } else {
                    self.r = self.r.wrapping_add(1);
                }
                self.event = FdcEvent::BufRecv;
                self.bufcnt = 128usize << (self.n.min(7));
                self.bufp = 0;
                self.status = FDCSTAT_NDM | FDCSTAT_CB;
                if (self.ctrlreg & 0x10) == 0 {
                    self.status |= FDCSTAT_RQM;
                }
                self.dma_ready = true;
            }
            _ => {
                self.event = FdcEvent::Neutral;
                self.status = FDCSTAT_RQM;
            }
        }
    }

    fn cmd_recalibrate(&mut self) {
        self.get_hdus();
        self.ncn = 0;
        self.treg[self.us] = 0;
        self.crcn[self.us] = 0;
        let mut st = ((self.hd as u32) << 2) | (self.us as u32) | FDCRLT_SE;
        if (self.equip & (1u8 << self.us)) == 0 {
            st |= FDCRLT_NR | FDCRLT_IC0;
        } else if self.drives[self.us].is_none() {
            st |= FDCRLT_NR;
        }
        self.stat[self.us] = st;
        self.schedule_irq();
        self.event = FdcEvent::Neutral;
        self.status = FDCSTAT_RQM;
    }

    fn cmd_seek(&mut self) {
        self.get_hdus();
        self.ncn = self.cmds[1];
        self.treg[self.us] = self.ncn;
        self.crcn[self.us] = 0;
        let mut st = ((self.hd as u32) << 2) | (self.us as u32) | FDCRLT_SE;
        if (self.equip & (1u8 << self.us)) == 0 || self.drives[self.us].is_none() {
            st |= FDCRLT_NR | FDCRLT_IC0;
        } else if let Some(ref disk) = self.drives[self.us] {
            let _ = disk.seek_check(self.ncn, self.ctrl_media);
        }
        self.stat[self.us] = st;
        self.schedule_irq();
        self.event = FdcEvent::Neutral;
        self.status = FDCSTAT_RQM;
    }

    fn cmd_sense_interrupt_status(&mut self) {
        self.event = FdcEvent::BufSend;
        self.bufp = 0;
        self.bufcnt = 0;
        self.status = FDCSTAT_RQM | FDCSTAT_CB | FDCSTAT_DIO;

        if self.intreq {
            let found = if self.stat[self.us] != 0 {
                Some(self.us)
            } else {
                self.stat.iter().position(|&s| s != 0)
            };
            if let Some(drv) = found {
                self.buf[0] = (self.stat[drv] & 0xFF) as u8;
                self.buf[1] = self.treg[drv];
                self.bufcnt = 2;
                self.stat[drv] = 0;
            }
            if self.stat.iter().all(|&s| s == 0) {
                self.intreq = false;
            }
        }
        if self.bufcnt == 0 {
            self.buf[0] = FDCRLT_IC1 as u8;
            self.bufcnt = 1;
        }
    }

    fn cmd_read_id(&mut self) {
        self.mf = self.cmd & 0x40;
        self.get_hdus();
        let Some(ref disk) = self.drives[self.us] else {
            self.stat[self.us] =
                (self.us as u32) | ((self.hd as u32) << 2) | FDCRLT_IC0 | FDCRLT_NR;
            self.send_error7();
            return;
        };
        let idx = self.crcn[self.us];
        match disk.read_id(
            self.treg[self.us],
            self.hd,
            idx,
            self.mf != 0,
            self.ctrl_media,
        ) {
            Ok((id, total)) => {
                self.c = id.c;
                self.h = id.h;
                self.r = id.r;
                self.n = id.n;
                self.crcn[self.us] = (idx + 1) % total.max(1);
                self.send_success7();
                self.note_activity(self.us, DiskActivityKind::Read);
            }
            Err(_) => {
                self.stat[self.us] =
                    (self.us as u32) | ((self.hd as u32) << 2) | FDCRLT_IC0 | FDCRLT_MA;
                self.send_error7();
            }
        }
    }

    fn cmd_write_id(&mut self) {
        match self.event {
            FdcEvent::CmdRecv => {
                self.get_hdus();
                self.n = self.cmds[1];
                self.sc = self.cmds[2];
                self.gpl = self.cmds[3];
                self.fmt_fill = self.cmds[4];
                self.fmt_remain = self.sc;
                if self.drive_check(true) {
                    if self.fmt_remain == 0 {
                        self.send_success7();
                        return;
                    }
                    self.event = FdcEvent::BufRecv;
                    self.bufp = 0;
                    self.bufcnt = 4;
                    self.status = FDCSTAT_NDM | FDCSTAT_CB;
                    if (self.ctrlreg & 0x10) == 0 {
                        self.status |= FDCSTAT_RQM;
                    }
                    self.dma_ready = true;
                }
            }
            FdcEvent::BufRecv => {
                let id = SectorId {
                    c: self.buf[0],
                    h: self.buf[1],
                    r: self.buf[2],
                    n: self.buf[3],
                };
                self.c = id.c;
                self.h = id.h;
                self.r = id.r;
                self.n = id.n;
                if let Some(ref mut disk) = self.drives[self.us] {
                    if disk
                        .format_sector(
                            self.treg[self.us],
                            self.hd,
                            id,
                            self.fmt_fill,
                            self.mf != 0,
                            self.ctrl_media,
                        )
                        .is_ok()
                    {
                        self.note_activity(self.us, DiskActivityKind::Write);
                    }
                }
                self.fmt_remain = self.fmt_remain.saturating_sub(1);
                if self.tc || self.fmt_remain == 0 {
                    self.send_success7();
                    return;
                }
                self.event = FdcEvent::BufRecv;
                self.bufp = 0;
                self.bufcnt = 4;
                self.status = FDCSTAT_NDM | FDCSTAT_CB;
                if (self.ctrlreg & 0x10) == 0 {
                    self.status |= FDCSTAT_RQM;
                }
                self.dma_ready = true;
            }
            _ => {
                self.event = FdcEvent::Neutral;
                self.status = FDCSTAT_RQM;
            }
        }
    }

    #[inline]
    fn note_activity(&mut self, drive: usize, kind: DiskActivityKind) {
        if let Some(slot) = self.activity.get_mut(drive) {
            *slot = slot.merge(kind);
        }
    }
}

impl Default for Pc98Fdc {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_fdi_with_pattern() -> Vec<u8> {
        let mut buf = vec![0u8; 4096 + 77 * 2 * 8 * 1024];
        buf[4..8].copy_from_slice(&0x90u32.to_le_bytes());
        buf[8..12].copy_from_slice(&4096u32.to_le_bytes());
        buf[12..16].copy_from_slice(&(77 * 2 * 8 * 1024u32).to_le_bytes());
        buf[16..20].copy_from_slice(&1024u32.to_le_bytes());
        buf[20..24].copy_from_slice(&8u32.to_le_bytes());
        buf[24..28].copy_from_slice(&2u32.to_le_bytes());
        buf[28..32].copy_from_slice(&77u32.to_le_bytes());
        for i in 0..1024 {
            buf[4096 + i] = (i & 0xFF) as u8;
        }
        buf
    }

    #[test]
    fn fdc_idle_defaults_and_interface_switch() {
        let mut fdc = Pc98Fdc::new();
        assert_eq!(fdc.read_port(0x90, 0x3E), 0x80);
        assert_eq!(fdc.read_port(0x94, 0x3E), 0x44);
        assert_eq!(fdc.read_port(0xBE, 0x3E), 0xFB);
        assert_eq!(fdc.read_port(0xC8, 0x3E), 0xFF);
        fdc.write_port(0xBE, 0x00);
        assert_eq!(fdc.read_port(0xC8, 0x3E), 0x80);
        assert_eq!(fdc.read_port(0xCC, 0x3E), 0x74);
        assert_eq!(fdc.read_port(0x90, 0x3E), 0xFF);
    }

    #[test]
    fn fdc_recalibrate_sense_and_read_data_dma() {
        let mut fdc = Pc98Fdc::new();
        fdc.insert_disk(0, make_fdi_with_pattern(), None).unwrap();

        // Recalibrate drive 0 (cmd 0x07, us=0)
        fdc.write_port(0x92, 0x07);
        fdc.write_port(0x92, 0x00);
        assert_eq!(fdc.take_irq_schedule(), Some(FDC_IRQ_1MB));
        assert_eq!(fdc.fire_delayed_irq(), FDC_IRQ_1MB);

        // Sense Interrupt Status (cmd 0x08) -> ST0=0x20 (SE), PCN=0
        fdc.write_port(0x92, 0x08);
        assert_eq!(fdc.read_port(0x92, 0x3E), 0x20);
        assert_eq!(fdc.read_port(0x92, 0x3E), 0x00);

        // Read Data (MFM, cmd=0x46): C=0, H=0, R=1, N=3, EOT=8, GPL=0x35, DTL=0xFF
        fdc.write_port(0x94, 0x18); // DMA enable + Motor ON
        for b in [0x46u8, 0x00, 0x00, 0x00, 0x01, 0x03, 0x08, 0x35, 0xFF] {
            fdc.write_port(0x92, b);
        }
        assert!(fdc.dma_ready());

        let mut out = vec![0u8; 1024];
        for (i, slot) in out.iter_mut().enumerate() {
            if i == 1023 {
                fdc.set_tc();
            }
            *slot = fdc.dma_read_byte();
        }
        assert!(!fdc.dma_ready());
        assert_eq!(fdc.take_irq_schedule(), Some(FDC_IRQ_1MB));
        assert_eq!(out[0], 0x00);
        assert_eq!(out[255], 0xFF);

        // 7-byte result phase: ST0=0, ST1=0, ST2=0, C=0, H=0, R=2, N=3
        let res: Vec<u8> = (0..7).map(|_| fdc.read_port(0x92, 0x3E)).collect();
        assert_eq!(res, vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x03]);
        assert_eq!(fdc.read_port(0x90, 0x3E), 0x80);
    }

    #[test]
    fn fdc_write_data_dma_readback_and_write_protect() {
        let mut fdc = Pc98Fdc::new();
        fdc.insert_disk(0, make_fdi_with_pattern(), None).unwrap();

        // Write Data (MFM, cmd=0x45): C=0, H=0, R=2, N=3, EOT=8, GPL=0x35, DTL=0xFF
        fdc.write_port(0x94, 0x18); // DMA enable + Motor ON
        for b in [0x45u8, 0x00, 0x00, 0x00, 0x02, 0x03, 0x08, 0x35, 0xFF] {
            fdc.write_port(0x92, b);
        }
        assert!(fdc.dma_ready());

        for i in 0..1024usize {
            if i == 1023 {
                fdc.set_tc();
            }
            fdc.dma_write_byte((i ^ 0xA5) as u8);
        }
        assert!(!fdc.dma_ready());
        assert_eq!(fdc.take_irq_schedule(), Some(FDC_IRQ_1MB));
        assert!(fdc.has_dirty_disk());

        // 7-byte success result phase (ST0=0, ST1=0, ST2=0)
        let res: Vec<u8> = (0..7).map(|_| fdc.read_port(0x92, 0x3E)).collect();
        assert_eq!(&res[0..3], &[0x00, 0x00, 0x00]);

        // Read back sector R=2 and verify written payload
        for b in [0x46u8, 0x00, 0x00, 0x00, 0x02, 0x03, 0x08, 0x35, 0xFF] {
            fdc.write_port(0x92, b);
        }
        let mut readback = vec![0u8; 1024];
        for (i, slot) in readback.iter_mut().enumerate() {
            if i == 1023 {
                fdc.set_tc();
            }
            *slot = fdc.dma_read_byte();
        }
        let _ = fdc.take_irq_schedule();
        for _ in 0..7 {
            let _ = fdc.read_port(0x92, 0x3E);
        }
        for (i, &b) in readback.iter().enumerate() {
            assert_eq!(b, (i ^ 0xA5) as u8);
        }

        // Enable write protection -> ST3 bit6 set & Write Data returns ST1 NW (0x02)
        fdc.set_write_protected(0, true).unwrap();
        fdc.write_port(0x92, 0x04); // Sense Device Status
        fdc.write_port(0x92, 0x00);
        let st3 = fdc.read_port(0x92, 0x3E);
        assert_ne!(st3 & 0x40, 0);

        for b in [0x45u8, 0x00, 0x00, 0x00, 0x02, 0x03, 0x08, 0x35, 0xFF] {
            fdc.write_port(0x92, b);
        }
        assert!(!fdc.dma_ready());
        let err_res: Vec<u8> = (0..7).map(|_| fdc.read_port(0x92, 0x3E)).collect();
        assert_ne!(err_res[0] & 0x40, 0); // IC0 abnormal termination
        assert_ne!(err_res[1] & 0x02, 0); // ST1 NW (Not Writable)
    }

    #[test]
    fn fdc_notify_media_change_raises_irq_and_reports_st0_c0_and_c8() {
        let mut fdc = Pc98Fdc::new();
        fdc.insert_disk(0, make_fdi_with_pattern(), None).unwrap();
        fdc.notify_media_change(0);
        fdc.eject_disk(1).unwrap();
        fdc.notify_media_change(1);

        // Active IRQ (1MB I/F = IRQ 11) is scheduled; firing it sets intreq
        assert_eq!(fdc.take_irq_schedule(), Some(FDC_IRQ_1MB));
        assert_eq!(fdc.fire_delayed_irq(), FDC_IRQ_1MB);

        // First Sense Interrupt Status (0x08) returns drive 0 Ready Changed (ST0 = 0xC0)
        fdc.write_port(0x92, 0x08);
        assert_eq!(fdc.read_port(0x92, 0x3E), 0xC0);
        assert_eq!(fdc.read_port(0x92, 0x3E), 0x00);

        // Second Sense Interrupt Status (0x08) returns drive 1 Ejected/Not-Ready Changed (ST0 = 0xC9)
        fdc.write_port(0x92, 0x08);
        assert_eq!(fdc.read_port(0x92, 0x3E), 0xC9);
        assert_eq!(fdc.read_port(0x92, 0x3E), 0x00);

        // Third Sense Interrupt Status returns 0x80 (no more pending interrupts)
        fdc.write_port(0x92, 0x08);
        assert_eq!(fdc.read_port(0x92, 0x3E), 0x80);
    }
}
