// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 uPD7220 GDC (Master text + Slave graphics), Mode FF1/FF2,
// and Digital/Analog Palette emulation.
// Behavior referenced from NP2 (`io/gdc.c`, `io/gdc_cmd.tbl`, `vram/palettes.c`).

use crate::machine::snapshot::{EgcSnapshot, GdcSnapshot, GdcUnitSnapshot, GrcgSnapshot};
use std::collections::VecDeque;

const GDC_FIFO_MAX: usize = 16;
const GDC_PARA_LEN: usize = 64;

pub const GDC_SYNC: usize = 0; // 8 bytes
pub const GDC_ZOOM: usize = 8; // 1 byte
pub const GDC_CSRFORM: usize = 9; // 3 bytes
pub const GDC_SCROLL: usize = 12; // 16 bytes
pub const GDC_TEXTW: usize = 28; // 8 bytes
pub const GDC_PITCH: usize = 36; // 1 byte
pub const GDC_LPEN: usize = 37; // 3 bytes
pub const GDC_VECTW: usize = 40; // 11 bytes
pub const GDC_CSRW: usize = 51; // 3 bytes
pub const GDC_MASK: usize = 54; // 2 bytes
pub const GDC_CSRR: usize = 56; // 5 bytes
pub const GDC_WRITE: usize = 61; // 1 byte
pub const GDC_CODE: usize = 62; // 2 bytes

const DEFSYNC_M24: [u8; 8] = [0x10, 0x4E, 0x07, 0x25, 0x07, 0x07, 0x90, 0x65];
const DEFSYNC_S24: [u8; 8] = [0x06, 0x26, 0x03, 0x11, 0x83, 0x07, 0x90, 0x65];
const DEFSYNC_M15: [u8; 8] = [0x10, 0x4E, 0x07, 0x25, 0x0D, 0x0F, 0xC8, 0x94];
const DEFSYNC_S15: [u8; 8] = [0x06, 0x26, 0x03, 0x11, 0x86, 0x0F, 0xC8, 0x94];

const DEF_DEGPAL: [u8; 4] = [0x04, 0x15, 0x26, 0x37];
const DEF_ANAPAL: [u16; 16] = [
    0x000, 0x007, 0x070, 0x077, 0x700, 0x707, 0x770, 0x777, 0x444, 0x00F, 0x0F0, 0x0FF, 0xF00,
    0xF0F, 0xFF0, 0xFFF,
];

/// Master GDC character clock in 24.83kHz mode (21.0526 MHz / 8).
const GDC_CHAR_CLK_24K: f64 = 2_631_575.0;
/// Master GDC character clock in 15.98kHz mode (14.31818 MHz / 8).
const GDC_CHAR_CLK_15K: f64 = 1_789_772.5;
/// Nominal uPD7220 GDC clock used to approximate Slave `DRAWING` busy duration (2.5 MHz).
const GDC_SLAVE_DRAW_CLK: f64 = 2_500_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GdcTimingParams {
    pub aw: u32,        // Active display words per line (default 80)
    pub hs: u32,        // Horizontal sync width in char clocks (default 8)
    pub hfp: u32,       // Horizontal front porch (default 10)
    pub hbp: u32,       // Horizontal back porch (default 8 @ 24k, 14 @ 15k)
    pub h_total: u32,   // aw + hs + hfp + hbp (106 @ 24k, 112 @ 15k)
    pub al: u32,        // Active display lines (400 @ 24k, 200 @ 15k)
    pub vs: u32,        // Vertical sync lines (8)
    pub vfp: u32,       // Vertical front porch (7 @ 24k, 15 @ 15k)
    pub vbp: u32,       // Vertical back porch (25 @ 24k, 37 @ 15k)
    pub v_blank: u32,   // vs + vfp + vbp (40 @ 24k, 60 @ 15k)
    pub v_total: u32,   // al + v_blank (440 @ 24k, 260 @ 15k)
    pub h_freq_hz: f64, // ~24826.2 Hz (24k) / ~15980.1 Hz (15k)
    pub v_freq_hz: f64, // ~56.4229 Hz (24k) / ~61.4620 Hz (15k)
}

impl GdcTimingParams {
    /// Decodes Master uPD7220 `SYNC` 8-byte parameter block (`para[0..8]`).
    pub fn from_sync_para(sync: &[u8; 8], is_15khz: bool) -> Self {
        let aw = (sync[1] as u32 + 2).max(2);
        let hs = ((sync[2] & 0x1F) as u32) + 1;
        let vs_raw = (((sync[2] >> 5) as u32) | (((sync[3] & 0x03) as u32) << 3)).max(1);
        let hfp = ((sync[3] >> 2) as u32) + 1;
        let hbp = ((sync[4] & 0x3F) as u32) + 1;
        let vfp = (sync[5] & 0x3F) as u32;
        let al = ((sync[6] as u32) | (((sync[7] & 0x03) as u32) << 8)).max(1);
        let vbp = (sync[7] >> 2) as u32;

        let h_total = (aw + hs + hfp + hbp).max(16);
        let v_blank = (vs_raw + vfp + vbp).max(1);
        let v_total = (al + v_blank).max(16);

        let char_clk = if is_15khz {
            GDC_CHAR_CLK_15K
        } else {
            GDC_CHAR_CLK_24K
        };
        let h_freq_hz = char_clk / h_total as f64;
        let v_freq_hz = h_freq_hz / v_total as f64;

        Self {
            aw,
            hs,
            hfp,
            hbp,
            h_total,
            al,
            vs: vs_raw,
            vfp,
            vbp,
            v_blank,
            v_total,
            h_freq_hz,
            v_freq_hz,
        }
    }
}

pub const PC98_TEXT_COLORS: [u32; 8] = [
    0xFF00_0000, // 0: Black
    0xFF00_00FF, // 1: Blue
    0xFFFF_0000, // 2: Red
    0xFFFF_00FF, // 3: Magenta
    0xFF00_FF00, // 4: Green
    0xFF00_FFFF, // 5: Cyan
    0xFFFF_FF00, // 6: Yellow
    0xFFFF_FFFF, // 7: White
];

#[derive(Debug, Clone, Copy)]
pub enum SlaveDrawOp {
    VectE {
        csrw: u32,
        vect: [u8; 11],
        textw: u16,
        write_cmd: u8,
        zoom: u8,
    },
    TextE {
        csrw: u32,
        vect: [u8; 11],
        pattern: [u8; 8],
        write_cmd: u8,
        zoom: u8,
    },
    WDat {
        csrw: u32,
        cmd: u8,
        mask: u16,
        data: u16,
        dc: u16,
    },
}

#[derive(Debug, Clone)]
pub struct GdcUnit {
    pub para: [u8; GDC_PARA_LEN],
    fifo: VecDeque<u16>,
    cmd: u8,
    ptr: usize,
    rcv: u8,
    snd: u8,
    paracb: bool,
    pub display_enabled: bool,
    /// Cycle deadline until which Slave GDC reports `DRAWING` (status bit 3 = 0x08).
    drawing_until_cycle: u64,
    /// Set to `true` whenever a `SYNC` (0x0E/0x0F) parameter block finishes updating.
    sync_dirty: bool,
}

impl Default for GdcUnit {
    fn default() -> Self {
        Self::new()
    }
}

impl GdcUnit {
    pub fn new() -> Self {
        Self {
            para: [0; GDC_PARA_LEN],
            fifo: VecDeque::with_capacity(GDC_FIFO_MAX),
            cmd: 0,
            ptr: 0,
            rcv: 0,
            snd: 0,
            paracb: false,
            display_enabled: false,
            drawing_until_cycle: 0,
            sync_dirty: false,
        }
    }

    pub fn vect_reset(&mut self) {
        self.para[GDC_VECTW + 1] = 0x00;
        self.para[GDC_VECTW + 2] = 0x00;
        self.para[GDC_VECTW + 3] = 0x08;
        self.para[GDC_VECTW + 4] = 0x00;
        self.para[GDC_VECTW + 5] = 0x08;
        self.para[GDC_VECTW + 6] = 0x00;
        self.para[GDC_VECTW + 7] = 0xFF;
        self.para[GDC_VECTW + 8] = 0xFF;
        self.para[GDC_VECTW + 9] = 0xFF;
        self.para[GDC_VECTW + 10] = 0xFF;
    }

    pub fn reset_master(&mut self, is_15khz: bool) {
        *self = Self::new();
        self.para[GDC_PITCH] = 80;
        if is_15khz {
            self.para[GDC_CSRFORM] = 0x07;
            self.para[GDC_CSRFORM + 1] = 0xC0;
            self.para[GDC_CSRFORM + 2] = 0x3B;
            self.para[GDC_SYNC..GDC_SYNC + 8].copy_from_slice(&DEFSYNC_M15);
        } else {
            self.para[GDC_CSRFORM] = 0x0F;
            self.para[GDC_CSRFORM + 1] = 0xC0;
            self.para[GDC_CSRFORM + 2] = 0x7B;
            self.para[GDC_SYNC..GDC_SYNC + 8].copy_from_slice(&DEFSYNC_M24);
        }
        self.vect_reset();
    }

    pub fn reset_slave(&mut self, is_15khz: bool) {
        *self = Self::new();
        self.para[GDC_PITCH] = 40;
        if is_15khz {
            self.para[GDC_SYNC..GDC_SYNC + 8].copy_from_slice(&DEFSYNC_S15);
        } else {
            self.para[GDC_CSRFORM] = 0x01;
            self.para[GDC_SYNC..GDC_SYNC + 8].copy_from_slice(&DEFSYNC_S24);
        }
        self.vect_reset();
    }

    pub fn write_param(&mut self, value: u8) {
        if self.fifo.len() < GDC_FIFO_MAX {
            self.fifo.push_back(value as u16);
        }
    }

    #[inline]
    fn estimate_draw_busy_cycles(op: &SlaveDrawOp, cpu_freq: u64) -> u64 {
        let gdc_clocks: u64 = match *op {
            SlaveDrawOp::VectE { vect, .. } | SlaveDrawOp::TextE { vect, .. } => {
                let dc = u16::from_le_bytes([vect[1], vect[2]]) & 0x3FFF;
                ((dc as u64) + 1).saturating_mul(4).clamp(16, 4096)
            }
            SlaveDrawOp::WDat { dc, .. } => {
                let count = (dc & 0x3FFF) as u64;
                (count + 1).saturating_mul(2).clamp(8, 2048)
            }
        };
        if cpu_freq == 0 {
            return gdc_clocks;
        }
        ((gdc_clocks as f64) * (cpu_freq as f64 / GDC_SLAVE_DRAW_CLK))
            .ceil()
            .max(1.0) as u64
    }

    pub fn write_cmd(&mut self, value: u8) {
        if self.fifo.len() < GDC_FIFO_MAX {
            self.fifo.push_back(0x0100 | value as u16);
        }
        self.process_fifo();
    }

    pub fn write_cmd_slave(
        &mut self,
        value: u8,
        cpu_cycles: u64,
        cpu_freq: u64,
        on_draw: &mut impl FnMut(SlaveDrawOp),
    ) {
        if self.fifo.len() < GDC_FIFO_MAX {
            self.fifo.push_back(0x0100 | value as u16);
        }
        self.process_fifo_with(true, cpu_cycles, cpu_freq, on_draw);
    }

    pub fn read_status(&mut self, vsync: bool, hsync: bool) -> u8 {
        self.read_status_with(vsync, hsync, false, 0, 0, &mut |_| {})
    }

    pub fn read_status_slave(
        &mut self,
        vsync: bool,
        hsync: bool,
        cpu_cycles: u64,
        cpu_freq: u64,
        on_draw: &mut impl FnMut(SlaveDrawOp),
    ) -> u8 {
        self.read_status_with(vsync, hsync, true, cpu_cycles, cpu_freq, on_draw)
    }

    fn read_status_with(
        &mut self,
        vsync: bool,
        hsync: bool,
        is_slave: bool,
        cpu_cycles: u64,
        cpu_freq: u64,
        on_draw: &mut impl FnMut(SlaveDrawOp),
    ) -> u8 {
        let mut status = 0x80u8;
        if hsync {
            status |= 0x40;
        }
        if vsync {
            status |= 0x20;
        }
        if is_slave && cpu_cycles < self.drawing_until_cycle {
            status |= 0x08; // DRAWING in progress
        }
        if self.snd > 0 {
            status |= 0x01;
        }
        if self.fifo.len() >= GDC_FIFO_MAX {
            status |= 0x02;
        }
        if self.fifo.is_empty() {
            status |= 0x04;
        } else {
            self.process_fifo_with(is_slave, cpu_cycles, cpu_freq, on_draw);
        }
        status
    }

    pub fn take_sync_dirty(&mut self) -> bool {
        std::mem::take(&mut self.sync_dirty)
    }

    pub fn read_data(&mut self) -> u8 {
        if self.snd > 0 {
            self.snd -= 1;
            let val = self.para.get(self.ptr).copied().unwrap_or(0xFF);
            self.ptr = (self.ptr + 1).min(GDC_PARA_LEN);
            return val;
        }
        0xFF
    }

    pub fn process_fifo(&mut self) {
        self.process_fifo_with(false, 0, 0, &mut |_| {});
    }

    pub fn process_fifo_with(
        &mut self,
        is_slave: bool,
        cpu_cycles: u64,
        cpu_freq: u64,
        on_draw: &mut impl FnMut(SlaveDrawOp),
    ) {
        while let Some(entry) = self.fifo.pop_front() {
            let data = (entry & 0xFF) as u8;
            if (entry & 0x0100) != 0 {
                self.cmd = data;
                self.paracb = false;
                if (data & 0xE0) == 0x20 {
                    // WDAT (0x20..=0x3F): Write Data
                    self.para[GDC_WRITE] = data;
                    self.rcv = match data & 0x18 {
                        0x00 => {
                            self.paracb = true;
                            2
                        }
                        0x10 | 0x18 => {
                            self.paracb = true;
                            1
                        }
                        _ => 0,
                    };
                    self.ptr = GDC_CODE;
                    self.snd = 0;
                    continue;
                }
                if (data & 0xE0) == 0xA0 {
                    // RDAT (0xA0..=0xBF): Read Data (takes 0 input params, returns 1 or 2 bytes)
                    self.rcv = 0;
                    self.ptr = GDC_CODE;
                    self.para[GDC_CODE] = 0;
                    self.para[GDC_CODE + 1] = 0;
                    self.snd = match data & 0x18 {
                        0x00 => 2,
                        0x10 | 0x18 => 1,
                        _ => 0,
                    };
                    continue;
                }

                match data {
                    0x00 => {
                        // CMD_RESET
                        self.display_enabled = false;
                        self.rcv = 0;
                        self.snd = 0;
                        continue;
                    }
                    0x0D | 0x0F | 0x6B => {
                        // CMD_START / CMD_SYNC_ON / CMD_START_
                        self.display_enabled = true;
                    }
                    0x05 | 0x0C | 0x0E => {
                        // CMD_STOP_ / CMD_STOP / CMD_SYNC_OFF
                        self.display_enabled = false;
                    }
                    0x6C if is_slave => {
                        // CMD_VECTE
                        let mut vect = [0u8; 11];
                        vect.copy_from_slice(&self.para[GDC_VECTW..GDC_VECTW + 11]);
                        let textw =
                            u16::from_le_bytes([self.para[GDC_TEXTW], self.para[GDC_TEXTW + 1]]);
                        let op = SlaveDrawOp::VectE {
                            csrw: self.csrw_u32(),
                            vect,
                            textw,
                            write_cmd: self.para[GDC_WRITE],
                            zoom: self.para[GDC_ZOOM],
                        };
                        let busy = Self::estimate_draw_busy_cycles(&op, cpu_freq);
                        let base = self.drawing_until_cycle.max(cpu_cycles);
                        self.drawing_until_cycle = base.saturating_add(busy);
                        on_draw(op);
                        self.vect_reset();
                    }
                    0x68 if is_slave => {
                        // CMD_TEXTE
                        let mut vect = [0u8; 11];
                        vect.copy_from_slice(&self.para[GDC_VECTW..GDC_VECTW + 11]);
                        let mut pattern = [0u8; 8];
                        pattern.copy_from_slice(&self.para[GDC_TEXTW..GDC_TEXTW + 8]);
                        let op = SlaveDrawOp::TextE {
                            csrw: self.csrw_u32(),
                            vect,
                            pattern,
                            write_cmd: self.para[GDC_WRITE],
                            zoom: self.para[GDC_ZOOM],
                        };
                        let busy = Self::estimate_draw_busy_cycles(&op, cpu_freq);
                        let base = self.drawing_until_cycle.max(cpu_cycles);
                        self.drawing_until_cycle = base.saturating_add(busy);
                        on_draw(op);
                        self.vect_reset();
                    }
                    _ => {}
                }

                let (pos, out_datas, in_datas) = Self::decode_cmd(data);
                self.ptr = pos;
                self.rcv = out_datas;
                self.snd = in_datas;

                if self.snd > 0 && self.ptr == GDC_CSRR {
                    self.para[GDC_CSRR] = self.para[GDC_CSRW];
                    self.para[GDC_CSRR + 1] = self.para[GDC_CSRW + 1];
                    self.para[GDC_CSRR + 2] = self.para[GDC_CSRW + 2] & 0x03;
                    self.para[GDC_CSRR + 3] = 0;
                    self.para[GDC_CSRR + 4] = 0;
                }
            } else if self.rcv > 0 {
                if self.ptr < GDC_PARA_LEN {
                    self.para[self.ptr] = data;
                    self.ptr += 1;
                }
                self.rcv -= 1;
                if matches!(self.cmd, 0x0E | 0x0F) && self.rcv == 0 {
                    self.sync_dirty = true;
                }
                if self.rcv == 0 && self.paracb && is_slave && (self.cmd & 0xE4) == 0x20 {
                    let mask = u16::from_le_bytes([self.para[GDC_MASK], self.para[GDC_MASK + 1]]);
                    let wdata = match self.cmd & 0x18 {
                        0x00 => u16::from_le_bytes([self.para[GDC_CODE], self.para[GDC_CODE + 1]]),
                        0x10 | 0x18 => self.para[GDC_CODE] as u16,
                        _ => 0,
                    };
                    let dc =
                        u16::from_le_bytes([self.para[GDC_VECTW + 1], self.para[GDC_VECTW + 2]]);
                    let op = SlaveDrawOp::WDat {
                        csrw: self.csrw_u32(),
                        cmd: self.cmd,
                        mask,
                        data: wdata,
                        dc,
                    };
                    let busy = Self::estimate_draw_busy_cycles(&op, cpu_freq);
                    let base = self.drawing_until_cycle.max(cpu_cycles);
                    self.drawing_until_cycle = base.saturating_add(busy);
                    on_draw(op);
                    self.paracb = false;
                }
            }
        }
    }

    fn decode_cmd(cmd: u8) -> (usize, u8, u8) {
        match cmd {
            0x0E | 0x0F => (GDC_SYNC, 8, 0),
            0x46 => (GDC_ZOOM, 1, 0),
            0x47 => (GDC_PITCH, 1, 0),
            0x49 => (GDC_CSRW, 3, 0),
            0x4A => (GDC_MASK, 2, 0),
            0x4B => (GDC_CSRFORM, 3, 0),
            0x4C => (GDC_VECTW, 11, 0),
            0x70..=0x77 => {
                let off = (cmd - 0x70) as usize;
                (GDC_SCROLL + off, (16 - off) as u8, 0)
            }
            0x78..=0x7F => {
                let off = (cmd - 0x78) as usize;
                (GDC_TEXTW + off, (8 - off) as u8, 0)
            }
            0xC0 => (GDC_LPEN, 0, 3),
            0xE0 => (GDC_CSRR, 0, 5),
            _ => (0, 0, 0),
        }
    }

    #[inline]
    pub fn pitch(&self) -> usize {
        (self.para[GDC_PITCH] & 0xFE) as usize
    }

    #[inline]
    pub fn csrw(&self) -> u16 {
        u16::from_le_bytes([self.para[GDC_CSRW], self.para[GDC_CSRW + 1]]) & 0x0FFF
    }

    #[inline]
    pub fn csrw_u32(&self) -> u32 {
        u32::from_le_bytes([
            self.para[GDC_CSRW],
            self.para[GDC_CSRW + 1],
            self.para[GDC_CSRW + 2],
            0,
        ])
    }

    #[inline]
    pub fn scroll_partition(&self, part: usize) -> (usize, usize) {
        let base = GDC_SCROLL + (part & 3) * 4;
        let start = (u16::from_le_bytes([self.para[base], self.para[base + 1]]) & 0x0FFF) as usize;
        let len_word = u16::from_le_bytes([self.para[base + 2], self.para[base + 3]]);
        let lines = ((len_word & 0x3FFF) >> 4) as usize;
        (start, lines)
    }

    #[inline]
    pub fn slave_scroll_partition(&self, part: usize) -> (usize, usize, bool) {
        let base = GDC_SCROLL + (part & 3) * 4;
        let start_word = u16::from_le_bytes([self.para[base], self.para[base + 1]]) as usize;
        let start_byte = (start_word << 1) & 0x7FFF;
        let len_word = u16::from_le_bytes([self.para[base + 2], self.para[base + 3]]);
        let lines = ((len_word & 0x3FFF) >> 4) as usize;
        let im_bit = (len_word & 0x4000) != 0;
        (start_byte, lines, im_bit)
    }

    pub fn snapshot(&self, cpu_cycles: u64) -> GdcUnitSnapshot {
        let mut sync = [0u8; 8];
        sync.copy_from_slice(&self.para[GDC_SYNC..GDC_SYNC + 8]);
        let mut scroll = [0u8; 16];
        scroll.copy_from_slice(&self.para[GDC_SCROLL..GDC_SCROLL + 16]);
        let mut csrform = [0u8; 3];
        csrform.copy_from_slice(&self.para[GDC_CSRFORM..GDC_CSRFORM + 3]);
        GdcUnitSnapshot {
            csrw: self.csrw_u32(),
            _pad0: 0,
            drawing_until_cycle: self.drawing_until_cycle,
            sync,
            scroll,
            csrform,
            pitch: self.para[GDC_PITCH],
            cmd: self.cmd,
            fifo_len: self.fifo.len().min(255) as u8,
            display_enabled: u8::from(self.display_enabled),
            drawing_busy: u8::from(cpu_cycles < self.drawing_until_cycle),
        }
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "disp={} fifo={} cmd={:02X} rcv={} snd={} paracb={} pitch={} csrw={:06X}",
            self.display_enabled,
            self.fifo.len(),
            self.cmd,
            self.rcv,
            self.snd,
            self.paracb,
            self.pitch(),
            self.csrw_u32(),
        )
    }
}

#[derive(Debug, Clone)]
pub struct Pc98Palette {
    pub pal_index: u8,
    pub degpal: [u8; 4],
    pub anapal_grb: [[u8; 3]; 16], // [index][0=G, 1=R, 2=B] (0..=15)
}

impl Default for Pc98Palette {
    fn default() -> Self {
        Self::new()
    }
}

impl Pc98Palette {
    pub fn new() -> Self {
        let mut p = Self {
            pal_index: 0,
            degpal: DEF_DEGPAL,
            anapal_grb: [[0; 3]; 16],
        };
        p.reset();
        p
    }

    pub fn reset(&mut self) {
        self.pal_index = 0;
        self.degpal = DEF_DEGPAL;
        for (i, &rgb12) in DEF_ANAPAL.iter().enumerate() {
            self.anapal_grb[i][0] = ((rgb12 >> 8) & 0x0F) as u8; // G
            self.anapal_grb[i][1] = ((rgb12 >> 4) & 0x0F) as u8; // R
            self.anapal_grb[i][2] = (rgb12 & 0x0F) as u8; // B
        }
    }

    pub fn write_port(&mut self, portnum: u16, value: u8, analog_16color: bool) {
        if analog_16color {
            match portnum {
                0xA8 => self.pal_index = value & 0x0F,
                0xAA => self.anapal_grb[(self.pal_index & 0x0F) as usize][0] = value & 0x0F, // G
                0xAC => self.anapal_grb[(self.pal_index & 0x0F) as usize][1] = value & 0x0F, // R
                0xAE => self.anapal_grb[(self.pal_index & 0x0F) as usize][2] = value & 0x0F, // B
                _ => {}
            }
        } else {
            match portnum {
                0xA8 => self.degpal[3] = value,
                0xAA => self.degpal[1] = value,
                0xAC => self.degpal[2] = value,
                0xAE => self.degpal[0] = value,
                _ => {}
            }
        }
    }

    pub fn read_port(&self, portnum: u16, analog_16color: bool) -> u8 {
        if analog_16color {
            let idx = (self.pal_index & 0x0F) as usize;
            match portnum {
                0xA8 => self.pal_index,
                0xAA => self.anapal_grb[idx][0],
                0xAC => self.anapal_grb[idx][1],
                0xAE => self.anapal_grb[idx][2],
                _ => 0xFF,
            }
        } else {
            match portnum {
                0xA8 => self.degpal[3],
                0xAA => self.degpal[1],
                0xAC => self.degpal[2],
                0xAE => self.degpal[0],
                _ => 0xFF,
            }
        }
    }

    pub fn analog_argb32(&self, idx: usize) -> u32 {
        let [g, r, b] = self.anapal_grb[idx & 0x0F];
        let r8 = ((r << 4) | r) as u32;
        let g8 = ((g << 4) | g) as u32;
        let b8 = ((b << 4) | b) as u32;
        0xFF00_0000 | (r8 << 16) | (g8 << 8) | b8
    }

    pub fn digital_argb32(&self, idx: usize) -> u32 {
        let entry = self.degpal[idx & 0x03];
        let color3 = if (idx & 0x04) == 0 {
            (entry >> 4) & 0x07
        } else {
            entry & 0x07
        };
        PC98_TEXT_COLORS[color3 as usize]
    }

    pub fn build_grph_lut(&self, analog_16color: bool) -> [u32; 16] {
        let mut lut = [0u32; 16];
        if analog_16color {
            for (i, slot) in lut.iter_mut().enumerate() {
                *slot = self.analog_argb32(i);
            }
        } else {
            for (i, slot) in lut.iter_mut().enumerate() {
                *slot = self.digital_argb32(i & 0x07);
            }
        }
        lut
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct GdcWriteEffect {
    pub analog_16color: Option<bool>,
    pub msw_accessable: Option<bool>,
    pub ank16_mode: Option<bool>,
    /// True when Master GDC `SYNC` parameters or 24kHz/15kHz scan mode changed.
    pub timing_changed: bool,
}

#[derive(Debug, Clone)]
pub struct Pc98Gdc {
    pub master: GdcUnit,
    pub slave: GdcUnit,
    pub palette: Pc98Palette,
    pub mode_ff1: u8,
    pub mode_ff2: u8,
    pub egc_enabled: bool,
    pub crt15khz: u8,
    pub disp_bank: u8,
    pub access_bank: u8,
    pub timing_params: GdcTimingParams,
    /// Absolute CPU cycle at the start of the current vertical frame (scanline 0 = VBLANK start).
    frame_start_cycle: u64,
    /// Sub-cycle fractional carry for VSYNC edge scheduling.
    frame_cycle_frac: f64,
    vsync_irq_armed: bool,
    pub vsync_count: u32,
}

impl Default for Pc98Gdc {
    fn default() -> Self {
        Self::new()
    }
}

impl Pc98Gdc {
    pub const PC98_PORTS: &'static [u16] = &[
        0x60, 0x62, 0x64, 0x68, 0x6A, 0x6C, 0x6E, 0xA0, 0xA2, 0xA4, 0xA6, 0xA8, 0xAA, 0xAC, 0xAE,
    ];

    pub fn new() -> Self {
        let mut gdc = Self {
            master: GdcUnit::new(),
            slave: GdcUnit::new(),
            palette: Pc98Palette::new(),
            mode_ff1: 0x98,
            mode_ff2: 0x00,
            egc_enabled: false,
            crt15khz: 0,
            disp_bank: 0,
            access_bank: 0,
            timing_params: GdcTimingParams::from_sync_para(&DEFSYNC_M24, false),
            frame_start_cycle: 0,
            frame_cycle_frac: 0.0,
            vsync_irq_armed: false,
            vsync_count: 0,
        };
        gdc.reset(false);
        gdc
    }

    pub fn reset(&mut self, is_15khz: bool) {
        self.master.reset_master(is_15khz);
        self.slave.reset_slave(is_15khz);
        self.palette.reset();
        self.mode_ff1 = if is_15khz { 0x80 } else { 0x98 };
        self.mode_ff2 = 0x00;
        self.egc_enabled = false;
        self.crt15khz = if is_15khz { 3 } else { 0 };
        self.disp_bank = 0;
        self.access_bank = 0;
        self.frame_start_cycle = 0;
        self.frame_cycle_frac = 0.0;
        self.vsync_irq_armed = false;
        self.vsync_count = 0;
        self.recalc_timing_params();
    }

    pub fn recalc_timing_params(&mut self) {
        let mut sync = [0u8; 8];
        sync.copy_from_slice(&self.master.para[GDC_SYNC..GDC_SYNC + 8]);
        self.timing_params = GdcTimingParams::from_sync_para(&sync, self.is_200line_mode());
    }

    #[inline]
    pub fn frame_rate_hz(&self) -> f64 {
        self.timing_params.v_freq_hz
    }

    #[inline]
    pub fn line_cycles_f64(&self, cpu_freq: u64) -> f64 {
        (cpu_freq.max(1) as f64 / self.timing_params.h_freq_hz).max(1.0)
    }

    #[inline]
    pub fn frame_cycles_f64(&self, cpu_freq: u64) -> f64 {
        self.line_cycles_f64(cpu_freq) * (self.timing_params.v_total as f64)
    }

    /// Computes `(scanline, is_vsync, is_hsync)` at `cpu_cycles` from a single unified raster counter.
    /// Scanlines `0 .. v_blank` are vertical blanking (`VSYNC = true`);
    /// scanlines `v_blank .. v_total` are active display (`VSYNC = false`).
    /// Within each scanline, `0 .. aw/h_total` is active (`HSYNC = false`) and the rest is HBLANK (`HSYNC = true`).
    pub fn scanline_state(&self, cpu_cycles: u64, cpu_freq: u64) -> (u32, bool, bool) {
        if cpu_freq == 0 {
            return (0, true, false);
        }
        let line_cyc = self.line_cycles_f64(cpu_freq);
        let elapsed = cpu_cycles.saturating_sub(self.frame_start_cycle) as f64;
        let line_pos = elapsed / line_cyc;
        let line_idx = (line_pos.floor() as u64) % (self.timing_params.v_total as u64);
        let line_frac = line_pos - line_pos.floor();
        let active_ratio = self.timing_params.aw as f64 / self.timing_params.h_total as f64;

        let line = line_idx as u32;
        let vsync = line < self.timing_params.v_blank;
        let hsync = line_frac >= active_ratio;
        (line, vsync, hsync)
    }

    /// Computes the next VSYNC rising-edge absolute CPU cycle from the current `frame_start_cycle`.
    pub fn next_vsync_cycle(&self, cpu_cycles: u64, cpu_freq: u64) -> u64 {
        let frame_cyc = self.frame_cycles_f64(cpu_freq);
        let step = (frame_cyc + self.frame_cycle_frac).floor().max(1.0) as u64;
        let target = self.frame_start_cycle.saturating_add(step);
        if target > cpu_cycles {
            target
        } else {
            cpu_cycles.saturating_add((frame_cyc.round().max(1.0)) as u64)
        }
    }

    /// Called by the event-driven `TimerCalleeId::Pc98Vsync` timer at each VSYNC start edge.
    /// Returns `(raise_irq2, next_vsync_target_cycle)`.
    pub fn on_vsync_edge(&mut self, cpu_cycles: u64, cpu_freq: u64) -> (bool, u64) {
        self.frame_start_cycle = cpu_cycles;
        self.vsync_count = self.vsync_count.wrapping_add(1);

        let exact = self.frame_cycles_f64(cpu_freq) + self.frame_cycle_frac;
        let step = (exact.floor() as u64).max(1);
        self.frame_cycle_frac = exact - step as f64;
        let next_cycle = cpu_cycles.saturating_add(step);

        let raise_irq2 = if self.vsync_irq_armed {
            self.vsync_irq_armed = false;
            true
        } else {
            false
        };
        (raise_irq2, next_cycle)
    }

    /// Preserves current raster phase across dynamic CPU clock changes (`set_clock_mhz`).
    pub fn on_cpu_freq_changed(&mut self, cpu_cycles: u64, old_freq: u64, new_freq: u64) {
        if old_freq == 0 || new_freq == 0 || old_freq == new_freq {
            return;
        }
        let elapsed_old = cpu_cycles.saturating_sub(self.frame_start_cycle) as f64;
        let old_frame = self.frame_cycles_f64(old_freq);
        let progress = (elapsed_old / old_frame).rem_euclid(1.0);
        let new_frame = self.frame_cycles_f64(new_freq);
        let scaled_elapsed = (progress * new_frame).round() as u64;
        self.frame_start_cycle = cpu_cycles.saturating_sub(scaled_elapsed);
        self.frame_cycle_frac = 0.0;
    }

    pub fn sync_frame_origin(&mut self, cpu_cycles: u64) {
        self.frame_start_cycle = cpu_cycles;
        self.frame_cycle_frac = 0.0;
    }

    #[inline]
    pub fn analog_16color(&self) -> bool {
        (self.mode_ff2 & 0x01) != 0
    }

    #[inline]
    pub fn is_egc_enabled(&self) -> bool {
        self.egc_enabled
    }

    #[inline]
    pub fn is_200line_mode(&self) -> bool {
        (self.crt15khz & 0x01) != 0
    }

    #[inline]
    pub fn is_grph_200line_interleave(&self) -> bool {
        (self.mode_ff1 & 0x10) != 0
    }

    #[inline]
    pub fn is_40col_mode(&self) -> bool {
        (self.mode_ff1 & 0x04) != 0
    }

    #[inline]
    pub fn is_ank16_mode(&self) -> bool {
        (self.mode_ff1 & 0x08) != 0
    }

    #[inline]
    pub fn is_semi_graph_mode(&self) -> bool {
        (self.mode_ff1 & 0x01) != 0
    }

    #[inline]
    pub fn is_display_enabled(&self) -> bool {
        (self.mode_ff1 & 0x80) != 0 && self.master.display_enabled
    }

    #[inline]
    pub fn is_grph_display_enabled(&self) -> bool {
        (self.mode_ff1 & 0x80) != 0 && self.slave.display_enabled
    }

    #[inline]
    pub fn bitac_mask(&self) -> u8 {
        if (self.mode_ff1 & 0x20) != 0 {
            0x00
        } else {
            0xFF
        }
    }

    pub fn read_port(&mut self, portnum: u16, cpu_cycles: u64, cpu_freq: u64) -> u8 {
        self.read_port_with(portnum, cpu_cycles, cpu_freq, &mut |_| {})
    }

    pub fn read_port_with(
        &mut self,
        portnum: u16,
        cpu_cycles: u64,
        cpu_freq: u64,
        on_draw: &mut impl FnMut(SlaveDrawOp),
    ) -> u8 {
        let (_line, vsync, hsync) = self.scanline_state(cpu_cycles, cpu_freq);
        match portnum {
            0x60 => {
                let st = self.master.read_status(vsync, hsync);
                if self.master.take_sync_dirty() {
                    self.recalc_timing_params();
                }
                st
            }
            0x62 => self.master.read_data(),
            0x68 => self.mode_ff1,
            0x6A => self.mode_ff2,
            0xA0 => self
                .slave
                .read_status_slave(vsync, hsync, cpu_cycles, cpu_freq, on_draw),
            0xA2 => self.slave.read_data(),
            0xA4 => self.disp_bank,
            0xA6 => self.access_bank,
            0xA8 | 0xAA | 0xAC | 0xAE => self.palette.read_port(portnum, self.analog_16color()),
            _ => 0xFF,
        }
    }

    pub fn write_port(&mut self, portnum: u16, value: u8) -> GdcWriteEffect {
        self.write_port_with(portnum, value, 0, 0, &mut |_| {})
    }

    pub fn write_port_with(
        &mut self,
        portnum: u16,
        value: u8,
        cpu_cycles: u64,
        cpu_freq: u64,
        on_draw: &mut impl FnMut(SlaveDrawOp),
    ) -> GdcWriteEffect {
        let mut eff = GdcWriteEffect::default();
        match portnum {
            0x60 => {
                self.master.write_param(value);
                // Only drain immediately for SYNC (0x0E/0x0F) once all 8 parameter bytes arrive,
                // preserving normal FIFO-empty status semantics for CSRW / other commands.
                if matches!(self.master.cmd, 0x0E | 0x0F)
                    && self.master.fifo.len() >= self.master.rcv as usize
                {
                    self.master.process_fifo();
                    if self.master.take_sync_dirty() {
                        self.recalc_timing_params();
                        eff.timing_changed = true;
                    }
                }
            }
            0x62 => {
                self.master.write_cmd(value);
                if self.master.take_sync_dirty() {
                    self.recalc_timing_params();
                    eff.timing_changed = true;
                }
            }
            0x64 => {
                self.vsync_irq_armed = true;
            }
            0x68 => {
                if (value & 0xF0) == 0 {
                    let bit = 1u8 << ((value >> 1) & 0x07);
                    if (value & 0x01) != 0 {
                        self.mode_ff1 |= bit;
                    } else {
                        self.mode_ff1 &= !bit;
                    }
                    if bit == 0x40 {
                        eff.msw_accessable = Some((self.mode_ff1 & 0x40) != 0);
                    } else if bit == 0x08 {
                        eff.ank16_mode = Some((self.mode_ff1 & 0x08) != 0);
                    }
                }
            }
            0x6A => {
                if (value & 0xF8) == 0 {
                    let bit_idx = (value >> 1) & 0x03;
                    let bit = 1u8 << bit_idx;
                    let on = (value & 0x01) != 0;
                    if on {
                        self.mode_ff2 |= bit;
                    } else {
                        self.mode_ff2 &= !bit;
                    }
                    match bit_idx {
                        0 => eff.analog_16color = Some(self.analog_16color()),
                        2 if (self.mode_ff2 & 0x08) != 0 => {
                            self.egc_enabled = on;
                        }
                        _ => {}
                    }
                }
            }
            0x6C => {}
            0x6E => {
                let prev = self.crt15khz;
                match value {
                    0 => self.crt15khz &= !0x01,
                    1 => self.crt15khz |= 0x01,
                    _ => {}
                }
                if self.crt15khz != prev {
                    self.recalc_timing_params();
                    eff.timing_changed = true;
                }
            }
            0xA0 => self.slave.write_param(value),
            0xA2 => self
                .slave
                .write_cmd_slave(value, cpu_cycles, cpu_freq, on_draw),
            0xA4 => self.disp_bank = value & 0x01,
            0xA6 => self.access_bank = value & 0x01,
            0xA8 | 0xAA | 0xAC | 0xAE => {
                self.palette
                    .write_port(portnum, value, self.analog_16color());
            }
            _ => {}
        }
        eff
    }

    pub fn snapshot(
        &self,
        cpu_cycles: u64,
        cpu_freq: u64,
        grcg: GrcgSnapshot,
        egc: EgcSnapshot,
        crtc: &super::pc98_crtc::Pc98Crtc,
    ) -> GdcSnapshot {
        let (scanline, in_vsync, in_hsync) = self.scanline_state(cpu_cycles, cpu_freq);
        GdcSnapshot {
            master: self.master.snapshot(cpu_cycles),
            slave: self.slave.snapshot(cpu_cycles),
            grcg,
            egc,
            scanline,
            v_total: self.timing_params.v_total,
            v_blank: self.timing_params.v_blank,
            vsync_count: self.vsync_count,
            h_freq_hz: self.timing_params.h_freq_hz,
            v_freq_hz: self.timing_params.v_freq_hz,
            in_vsync: u8::from(in_vsync),
            in_hsync: u8::from(in_hsync),
            vsync_irq_armed: u8::from(self.vsync_irq_armed),
            mode_ff1: self.mode_ff1,
            mode_ff2: self.mode_ff2,
            crt15khz: self.crt15khz,
            disp_bank: self.disp_bank,
            access_bank: self.access_bank,
            pal_index: self.palette.pal_index,
            degpal: self.palette.degpal,
            crtc_pl: crtc.pl,
            crtc_bl: crtc.bl,
            crtc_cl: crtc.cl,
            crtc_ssl: crtc.ssl,
            crtc_sur: crtc.sur,
            crtc_sdr: crtc.sdr,
            _pad0: 0,
            anapal_grb: self.palette.anapal_grb,
            _pad1: 0,
        }
    }

    pub fn debug_summary(&self) -> String {
        let pal_nonzero = self
            .palette
            .anapal_grb
            .iter()
            .filter(|c| c[0] != 0 || c[1] != 0 || c[2] != 0)
            .count();
        format!(
            "Master({}) | Slave({}) | ff1={:02X} ff2={:02X} egc={} disp_bank={} acc_bank={} \
             sync({:.2}kHz/{:.2}Hz al={} vb={} vt={}) vsync_irq_armed={} vsync_cnt={} anapal_nonzero={}/16 degpal={:02X?}",
            self.master.debug_summary(),
            self.slave.debug_summary(),
            self.mode_ff1,
            self.mode_ff2,
            self.egc_enabled,
            self.disp_bank,
            self.access_bank,
            self.timing_params.h_freq_hz / 1000.0,
            self.timing_params.v_freq_hz,
            self.timing_params.al,
            self.timing_params.v_blank,
            self.timing_params.v_total,
            self.vsync_irq_armed,
            self.vsync_count,
            pal_nonzero,
            self.palette.degpal,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdc_status_read_drains_fifo_and_updates_csrw() {
        let mut gdc = Pc98Gdc::new();
        // CSRW (0x49) + 3 bytes (addr = 0x0123)
        gdc.write_port(0x62, 0x49);
        gdc.write_port(0x60, 0x23);
        gdc.write_port(0x60, 0x01);
        gdc.write_port(0x60, 0x00);

        let st1 = gdc.read_port(0x60, 0, 10_000_000);
        assert_eq!(st1 & 0x80, 0x80);
        assert_eq!(st1 & 0x04, 0x00);
        assert_eq!(gdc.master.csrw(), 0x0123);

        let st2 = gdc.read_port(0x60, 0, 10_000_000);
        assert_eq!(st2 & 0x04, 0x04);

        gdc.write_port(0x62, 0xE0);
        assert_eq!(gdc.read_port(0x60, 0, 10_000_000) & 0x01, 0x01);
        assert_eq!(gdc.read_port(0x62, 0, 10_000_000), 0x23);
        assert_eq!(gdc.read_port(0x62, 0, 10_000_000), 0x01);
    }

    #[test]
    fn gdc_palette_analog_16color_mode() {
        let mut gdc = Pc98Gdc::new();
        let eff = gdc.write_port(0x6A, 0x01);
        assert_eq!(eff.analog_16color, Some(true));
        gdc.write_port(0xA8, 0x05); // index 5
        gdc.write_port(0xAA, 0x0A); // G=0xA
        gdc.write_port(0xAC, 0x0F); // R=0xF
        gdc.write_port(0xAE, 0x03); // B=0x3
        assert_eq!(gdc.palette.analog_argb32(5), 0xFFFF_AA33);
    }

    #[test]
    fn gdc_mode2_egc_enable_requires_extension_bit3() {
        let mut gdc = Pc98Gdc::new();
        assert!(!gdc.is_egc_enabled());

        // Writing 0x05 without unlocking bit3 (0x07) must NOT enable EGC
        gdc.write_port(0x6A, 0x05);
        assert!(!gdc.is_egc_enabled());

        // Standard unlock -> enable -> lock sequence keeps EGC enabled
        gdc.write_port(0x6A, 0x07);
        gdc.write_port(0x6A, 0x05);
        assert!(gdc.is_egc_enabled());
        gdc.write_port(0x6A, 0x06);
        assert!(gdc.is_egc_enabled());

        // Disabling while locked (0x04) is ignored
        gdc.write_port(0x6A, 0x04);
        assert!(gdc.is_egc_enabled());

        // Unlock -> disable -> lock disables EGC
        gdc.write_port(0x6A, 0x07);
        gdc.write_port(0x6A, 0x04);
        assert!(!gdc.is_egc_enabled());
        gdc.write_port(0x6A, 0x06);
        assert!(!gdc.is_egc_enabled());
    }

    #[test]
    fn gdc_scanline_timing_24khz_and_15khz_sync_parameters() {
        let mut gdc = Pc98Gdc::new();
        // Default 24.83kHz mode (DEFSYNC_M24)
        assert_eq!(gdc.timing_params.aw, 80);
        assert_eq!(gdc.timing_params.h_total, 106);
        assert_eq!(gdc.timing_params.al, 400);
        assert_eq!(gdc.timing_params.v_blank, 40);
        assert_eq!(gdc.timing_params.v_total, 440);
        assert!((gdc.timing_params.h_freq_hz - 24_826.2).abs() < 1.0);
        assert!((gdc.timing_params.v_freq_hz - 56.423).abs() < 0.01);

        let freq = 10_000_000u64;
        let line_cyc = gdc.line_cycles_f64(freq);

        // Scanline 0, dot 0 -> VSYNC=true, HSYNC=false
        let (l0, v0, h0) = gdc.scanline_state(0, freq);
        assert_eq!((l0, v0, h0), (0, true, false));

        // Scanline 0, 90% into line (> 80/106 = 75.5%) -> VSYNC=true, HSYNC=true
        let (l0b, v0b, h0b) = gdc.scanline_state((line_cyc * 0.90) as u64, freq);
        assert_eq!((l0b, v0b, h0b), (0, true, true));

        // Scanline 39 (last VBLANK line) -> VSYNC=true; Scanline 40 (first active) -> VSYNC=false
        let (l39, v39, _) = gdc.scanline_state((line_cyc * 39.2) as u64, freq);
        let (l40, v40, _) = gdc.scanline_state((line_cyc * 40.2) as u64, freq);
        assert_eq!((l39, v39), (39, true));
        assert_eq!((l40, v40), (40, false));

        // Switch to 15.98kHz mode with DEFSYNC_M15
        gdc.reset(true);
        assert_eq!(gdc.timing_params.h_total, 112);
        assert_eq!(gdc.timing_params.al, 200);
        assert_eq!(gdc.timing_params.v_blank, 60);
        assert_eq!(gdc.timing_params.v_total, 260);
        assert!((gdc.timing_params.h_freq_hz - 15_980.1).abs() < 1.0);
        assert!((gdc.timing_params.v_freq_hz - 61.462).abs() < 0.01);
    }

    #[test]
    fn gdc_slave_drawing_busy_status_clears_after_cycles() {
        let mut gdc = Pc98Gdc::new();
        let freq = 10_000_000u64;
        // Write VECTW (0x4C) with dc = 100 dots, then VECTE (0x6C) at cycle 1000
        gdc.write_port_with(0xA2, 0x4C, 1000, freq, &mut |_| {});
        let vect = [0x00, 100, 0x00, 0x08, 0, 0x08, 0, 0xFF, 0xFF, 0xFF, 0xFF];
        for b in vect {
            gdc.write_port_with(0xA0, b, 1000, freq, &mut |_| {});
        }
        gdc.write_port_with(0xA2, 0x6C, 1000, freq, &mut |_| {});

        // Immediately after VECTE, bit 3 (DRAWING = 0x08) must be set
        let st_busy = gdc.read_port(0xA0, 1010, freq);
        assert_ne!(st_busy & 0x08, 0, "Slave GDC should report DRAWING busy");

        // Well after busy duration, bit 3 must be cleared
        let st_done = gdc.read_port(0xA0, 100_000, freq);
        assert_eq!(st_done & 0x08, 0, "Slave GDC DRAWING should clear");
    }
}
