// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC PC-9801 EGC (Enhanced Graphic Charger) emulation (ports 0x04A0-0x04AF).
// Behavior referenced from NP2 (`io/egc.c`, `io/egc.h`, `mem/memegc.c`, `mem/x86/memegc.x86`).

use super::pc98_grcg::{Pc98Gram, PC98_GRAM_PLANES};
use crate::machine::snapshot::EgcSnapshot;

const EGC_BUF_PAD: usize = 8;
const EGC_BUF_SPAN: usize = 528; // 4096 bits / 8 + 16 bytes margin
const EGC_BUF_LEN: usize = EGC_BUF_SPAN + EGC_BUF_PAD * 2;
const EGC_BUF_BASE: usize = EGC_BUF_PAD;
const EGC_BUF_TOP: usize = EGC_BUF_PAD + EGC_BUF_SPAN - 1;

/// Expands a 4-bit palette index (bit0=B, bit1=R, bit2=G, bit3=E) into 4 plane 16-bit masks.
const MASK_WORD: [[u16; PC98_GRAM_PLANES]; 16] = [
    [0x0000, 0x0000, 0x0000, 0x0000],
    [0xFFFF, 0x0000, 0x0000, 0x0000],
    [0x0000, 0xFFFF, 0x0000, 0x0000],
    [0xFFFF, 0xFFFF, 0x0000, 0x0000],
    [0x0000, 0x0000, 0xFFFF, 0x0000],
    [0xFFFF, 0x0000, 0xFFFF, 0x0000],
    [0x0000, 0xFFFF, 0xFFFF, 0x0000],
    [0xFFFF, 0xFFFF, 0xFFFF, 0x0000],
    [0x0000, 0x0000, 0x0000, 0xFFFF],
    [0xFFFF, 0x0000, 0x0000, 0xFFFF],
    [0x0000, 0xFFFF, 0x0000, 0xFFFF],
    [0xFFFF, 0xFFFF, 0x0000, 0xFFFF],
    [0x0000, 0x0000, 0xFFFF, 0xFFFF],
    [0xFFFF, 0x0000, 0xFFFF, 0xFFFF],
    [0x0000, 0xFFFF, 0xFFFF, 0xFFFF],
    [0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF],
];

// dir: ascending (right), indexed by startbit + (len - 1) * 8
const BYTEMASK_U0: [u8; 64] = [
    0x80, 0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x01, 0xC0, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x03, 0x01,
    0xE0, 0x70, 0x38, 0x1C, 0x0E, 0x07, 0x03, 0x01, 0xF0, 0x78, 0x3C, 0x1E, 0x0F, 0x07, 0x03, 0x01,
    0xF8, 0x7C, 0x3E, 0x1F, 0x0F, 0x07, 0x03, 0x01, 0xFC, 0x7E, 0x3F, 0x1F, 0x0F, 0x07, 0x03, 0x01,
    0xFE, 0x7F, 0x3F, 0x1F, 0x0F, 0x07, 0x03, 0x01, 0xFF, 0x7F, 0x3F, 0x1F, 0x0F, 0x07, 0x03, 0x01,
];

// dir: ascending (right), indexed by (len - 1)
const BYTEMASK_U1: [u8; 8] = [0x80, 0xC0, 0xE0, 0xF0, 0xF8, 0xFC, 0xFE, 0xFF];

// dir: descending (left), indexed by startbit + (len - 1) * 8
const BYTEMASK_D0: [u8; 64] = [
    0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x03, 0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0x80,
    0x07, 0x0E, 0x1C, 0x38, 0x70, 0xE0, 0xC0, 0x80, 0x0F, 0x1E, 0x3C, 0x78, 0xF0, 0xE0, 0xC0, 0x80,
    0x1F, 0x3E, 0x7C, 0xF8, 0xF0, 0xE0, 0xC0, 0x80, 0x3F, 0x7E, 0xFC, 0xF8, 0xF0, 0xE0, 0xC0, 0x80,
    0x7F, 0xFE, 0xFC, 0xF8, 0xF0, 0xE0, 0xC0, 0x80, 0xFF, 0xFE, 0xFC, 0xF8, 0xF0, 0xE0, 0xC0, 0x80,
];

// dir: descending (left), indexed by (len - 1)
const BYTEMASK_D1: [u8; 8] = [0x01, 0x03, 0x07, 0x0F, 0x1F, 0x3F, 0x7F, 0xFF];

type PlaneQuad = [[u8; 2]; PC98_GRAM_PLANES];

#[derive(Debug, Clone)]
pub struct Pc98Egc {
    access: u16,
    fgbg: u16,
    ope: u16,
    fg: u16,
    mask: [u8; 2],
    bg: u16,
    sft: u16,
    leng: u16,

    lastvram: PlaneQuad,
    patreg: PlaneQuad,
    fgc: PlaneQuad,
    bgc: PlaneQuad,
    src: PlaneQuad,

    func: u8,
    remain: usize,
    stack: usize,
    in_idx: usize,
    out_idx: usize,
    mask2: [u8; 2],
    srcmask: [u8; 2],
    srcbit: u8,
    dstbit: u8,
    sft8bitl: u8,
    sft8bitr: u8,

    buf: Box<[[u8; EGC_BUF_LEN]; PC98_GRAM_PLANES]>,
}

impl Pc98Egc {
    pub const PC98_PORTS: &'static [u16] = &[
        0x04A0, 0x04A1, 0x04A2, 0x04A3, 0x04A4, 0x04A5, 0x04A6, 0x04A7, 0x04A8, 0x04A9, 0x04AA,
        0x04AB, 0x04AC, 0x04AD, 0x04AE, 0x04AF,
    ];

    pub fn new() -> Self {
        let mut egc = Self {
            access: 0xFFF0,
            fgbg: 0x00FF,
            ope: 0,
            fg: 0,
            mask: [0xFF, 0xFF],
            bg: 0,
            sft: 0,
            leng: 0x000F,
            lastvram: [[0; 2]; PC98_GRAM_PLANES],
            patreg: [[0; 2]; PC98_GRAM_PLANES],
            fgc: [[0; 2]; PC98_GRAM_PLANES],
            bgc: [[0; 2]; PC98_GRAM_PLANES],
            src: [[0; 2]; PC98_GRAM_PLANES],
            func: 0,
            remain: 16,
            stack: 0,
            in_idx: EGC_BUF_BASE,
            out_idx: EGC_BUF_BASE,
            mask2: [0xFF, 0xFF],
            srcmask: [0xFF, 0xFF],
            srcbit: 0,
            dstbit: 0,
            sft8bitl: 0,
            sft8bitr: 0,
            buf: Box::new([[0u8; EGC_BUF_LEN]; PC98_GRAM_PLANES]),
        };
        egc.reset();
        egc
    }

    pub fn reset(&mut self) {
        self.access = 0xFFF0;
        self.fgbg = 0x00FF;
        self.ope = 0;
        self.fg = 0;
        self.mask = [0xFF, 0xFF];
        self.bg = 0;
        self.sft = 0;
        self.leng = 0x000F;
        self.lastvram = [[0; 2]; PC98_GRAM_PLANES];
        self.patreg = [[0; 2]; PC98_GRAM_PLANES];
        self.fgc = [[0; 2]; PC98_GRAM_PLANES];
        self.bgc = [[0; 2]; PC98_GRAM_PLANES];
        self.src = [[0; 2]; PC98_GRAM_PLANES];
        for plane in self.buf.iter_mut() {
            plane.fill(0);
        }
        self.shift_reset();
        self.srcmask = [0xFF, 0xFF];
        self.mask2 = [0xFF, 0xFF];
    }

    pub fn snapshot(&self, enabled: bool, active: bool) -> EgcSnapshot {
        EgcSnapshot {
            access: self.access,
            fgbg: self.fgbg,
            ope: self.ope,
            fg: self.fg,
            bg: self.bg,
            sft: self.sft,
            leng: self.leng,
            mask: self.mask,
            enabled: u8::from(enabled),
            active: u8::from(active),
            func: self.func,
            _pad: 0,
            remain: self.remain as u32,
        }
    }

    /// 8-bit EGC register write (`0x04A0..=0x04AF`). Ignored unless EGC mode is enabled.
    pub fn write_port_u8(&mut self, portnum: u16, value: u8, egc_enabled: bool) {
        if !egc_enabled {
            return;
        }
        match portnum & 0x000F {
            0x00 => self.access = (self.access & 0xFF00) | (value as u16),
            0x01 => self.access = (self.access & 0x00FF) | ((value as u16) << 8),
            0x02 => self.fgbg = (self.fgbg & 0xFF00) | (value as u16),
            0x03 => self.fgbg = (self.fgbg & 0x00FF) | ((value as u16) << 8),
            0x04 => self.ope = (self.ope & 0xFF00) | (value as u16),
            0x05 => self.ope = (self.ope & 0x00FF) | ((value as u16) << 8),
            0x06 => {
                self.fg = (self.fg & 0xFF00) | (value as u16);
                self.set_fg_color(value);
            }
            0x07 => self.fg = (self.fg & 0x00FF) | ((value as u16) << 8),
            0x08 => {
                if (self.fgbg & 0x6000) == 0 {
                    self.mask[0] = value;
                }
            }
            0x09 => {
                if (self.fgbg & 0x6000) == 0 {
                    self.mask[1] = value;
                }
            }
            0x0A => {
                self.bg = (self.bg & 0xFF00) | (value as u16);
                self.set_bg_color(value);
            }
            0x0B => self.bg = (self.bg & 0x00FF) | ((value as u16) << 8),
            0x0C => {
                self.sft = (self.sft & 0xFF00) | (value as u16);
                self.shift_reset();
                self.srcmask = [0xFF, 0xFF];
            }
            0x0D => {
                self.sft = (self.sft & 0x00FF) | ((value as u16) << 8);
                self.shift_reset();
                self.srcmask = [0xFF, 0xFF];
            }
            0x0E => {
                self.leng = (self.leng & 0xFF00) | (value as u16);
                self.shift_reset();
                self.srcmask = [0xFF, 0xFF];
            }
            0x0F => {
                self.leng = (self.leng & 0x00FF) | ((value as u16) << 8);
                self.shift_reset();
                self.srcmask = [0xFF, 0xFF];
            }
            _ => {}
        }
    }

    /// 16-bit EGC register write (even ports `0x04A0, 0x04A2, ..., 0x04AE`).
    pub fn write_port_u16(&mut self, portnum: u16, value: u16, egc_enabled: bool) {
        if !egc_enabled {
            return;
        }
        match portnum & 0x000F {
            0x00 => self.access = value,
            0x02 => self.fgbg = value,
            0x04 => self.ope = value,
            0x06 => {
                self.fg = value;
                self.set_fg_color(value as u8);
            }
            0x08 => {
                if (self.fgbg & 0x6000) == 0 {
                    self.mask = value.to_le_bytes();
                }
            }
            0x0A => {
                self.bg = value;
                self.set_bg_color(value as u8);
            }
            0x0C => {
                self.sft = value;
                self.shift_reset();
                self.srcmask = [0xFF, 0xFF];
            }
            0x0E => {
                self.leng = value;
                self.shift_reset();
                self.srcmask = [0xFF, 0xFF];
            }
            _ => {}
        }
    }

    // --- CPU G-RAM Read / Write Interface ---

    pub fn read_byte(&mut self, gram: &Pc98Gram, bank: usize, plane: usize, offset: usize) -> u8 {
        let off = offset & 0x7FFF;
        let ext = off & 1;
        let planes = &gram[bank & 1];

        for p in 0..PC98_GRAM_PLANES {
            self.lastvram[p][ext] = planes[p][off];
        }

        if (self.ope & 0x0400) == 0 {
            let bytes = [
                self.lastvram[0][ext],
                self.lastvram[1][ext],
                self.lastvram[2][ext],
                self.lastvram[3][ext],
            ];
            self.shift_input_byte(ext, bytes);
        }

        if (self.ope & 0x0300) == 0x0100 {
            for p in 0..PC98_GRAM_PLANES {
                self.patreg[p][ext] = planes[p][off];
            }
        }

        if (self.ope & 0x2000) == 0 {
            let pl = ((self.fgbg >> 8) & 3) as usize;
            if (self.ope & 0x0400) == 0 {
                self.src[pl][ext]
            } else {
                planes[pl][off]
            }
        } else {
            planes[plane & 3][off]
        }
    }

    pub fn write_byte(&mut self, gram: &mut Pc98Gram, bank: usize, offset: usize, value: u8) {
        let off = offset & 0x7FFF;
        let ext = off & 1;
        let b = bank & 1;

        if (self.ope & 0x0300) == 0x0200 {
            for p in 0..PC98_GRAM_PLANES {
                self.patreg[p][ext] = gram[b][p][off];
            }
        }

        let data = self.compute_write_data_byte(gram, b, off, value);
        let m = self.mask2[ext];
        if m != 0 {
            let inv_m = !m;
            for p in 0..PC98_GRAM_PLANES {
                if (self.access & (1u16 << p)) == 0 {
                    gram[b][p][off] = (gram[b][p][off] & inv_m) | (data[p][ext] & m);
                }
            }
        }
    }

    pub fn read_word_aligned(
        &mut self,
        gram: &Pc98Gram,
        bank: usize,
        plane: usize,
        word_off: usize,
    ) -> u16 {
        let off = word_off & 0x7FFE;
        let planes = &gram[bank & 1];

        for p in 0..PC98_GRAM_PLANES {
            self.lastvram[p] = [planes[p][off], planes[p][off + 1]];
        }

        if (self.ope & 0x0400) == 0 {
            self.shift_input_word(self.lastvram);
        }

        if (self.ope & 0x0300) == 0x0100 {
            self.patreg = self.lastvram;
        }

        if (self.ope & 0x2000) == 0 {
            let pl = ((self.fgbg >> 8) & 3) as usize;
            if (self.ope & 0x0400) == 0 {
                u16::from_le_bytes(self.src[pl])
            } else {
                u16::from_le_bytes([planes[pl][off], planes[pl][off + 1]])
            }
        } else {
            let p = plane & 3;
            u16::from_le_bytes([planes[p][off], planes[p][off + 1]])
        }
    }

    pub fn write_word_aligned(
        &mut self,
        gram: &mut Pc98Gram,
        bank: usize,
        word_off: usize,
        value: u16,
    ) {
        let off = word_off & 0x7FFE;
        let b = bank & 1;

        if (self.ope & 0x0300) == 0x0200 {
            for p in 0..PC98_GRAM_PLANES {
                self.patreg[p] = [gram[b][p][off], gram[b][p][off + 1]];
            }
        }

        let data = self.compute_write_data_word(gram, b, off, value);
        let m_lo = self.mask2[0];
        let m_hi = self.mask2[1];
        if (m_lo | m_hi) != 0 {
            let inv_lo = !m_lo;
            let inv_hi = !m_hi;
            for p in 0..PC98_GRAM_PLANES {
                if (self.access & (1u16 << p)) == 0 {
                    gram[b][p][off] = (gram[b][p][off] & inv_lo) | (data[p][0] & m_lo);
                    gram[b][p][off + 1] = (gram[b][p][off + 1] & inv_hi) | (data[p][1] & m_hi);
                }
            }
        }
    }

    pub fn read_u16(&mut self, gram: &Pc98Gram, bank: usize, plane: usize, offset: usize) -> u16 {
        if (offset & 1) == 0 {
            self.read_word_aligned(gram, bank, plane, offset)
        } else if (self.sft & 0x1000) == 0 {
            let lo = self.read_byte(gram, bank, plane, offset) as u16;
            let hi = self.read_byte(gram, bank, plane, offset + 1) as u16;
            lo | (hi << 8)
        } else {
            let hi = self.read_byte(gram, bank, plane, offset + 1) as u16;
            let lo = self.read_byte(gram, bank, plane, offset) as u16;
            lo | (hi << 8)
        }
    }

    pub fn write_u16(&mut self, gram: &mut Pc98Gram, bank: usize, offset: usize, value: u16) {
        if (offset & 1) == 0 {
            self.write_word_aligned(gram, bank, offset, value);
        } else if (self.sft & 0x1000) == 0 {
            self.write_byte(gram, bank, offset, value as u8);
            self.write_byte(gram, bank, offset + 1, (value >> 8) as u8);
        } else {
            self.write_byte(gram, bank, offset + 1, (value >> 8) as u8);
            self.write_byte(gram, bank, offset, value as u8);
        }
    }

    #[inline]
    fn set_fg_color(&mut self, color: u8) {
        self.fgc = u16s_to_quad(MASK_WORD[(color & 0x0F) as usize]);
    }

    #[inline]
    fn set_bg_color(&mut self, color: u8) {
        self.bgc = u16s_to_quad(MASK_WORD[(color & 0x0F) as usize]);
    }

    // --- Barrel Shifter (NP2 `memegc.c` / `memegc.x86`) ---

    fn shift_reset(&mut self) {
        self.remain = ((self.leng & 0x0FFF) as usize) + 1;
        self.func = ((self.sft >> 12) & 1) as u8;
        if self.func == 0 {
            self.in_idx = EGC_BUF_BASE;
            self.out_idx = EGC_BUF_BASE;
        } else {
            self.in_idx = EGC_BUF_TOP;
            self.out_idx = EGC_BUF_TOP;
        }
        self.srcbit = (self.sft & 0x0F) as u8;
        self.dstbit = ((self.sft >> 4) & 0x0F) as u8;

        let src8 = self.srcbit & 0x07;
        let dst8 = self.dstbit & 0x07;
        if src8 < dst8 {
            self.func += 2;
            self.sft8bitr = dst8 - src8;
            self.sft8bitl = 8 - self.sft8bitr;
        } else if src8 > dst8 {
            self.func += 4;
            self.sft8bitl = src8 - dst8;
            self.sft8bitr = 8 - self.sft8bitl;
        }
        self.stack = 0;
    }

    #[inline]
    fn adv_up(idx: &mut usize, delta: usize) {
        *idx = (*idx + delta).min(EGC_BUF_LEN - 2);
    }

    #[inline]
    fn adv_dn(idx: &mut usize, delta: usize) {
        *idx = idx.saturating_sub(delta).max(1);
    }

    fn shift_sub(&mut self, ext: usize) {
        if self.dstbit >= 8 {
            self.dstbit -= 8;
            self.srcmask[ext] = 0;
            return;
        }

        let is_desc = (self.func & 1) != 0;
        let mode = self.func >> 1; // 0 = aligned, 1 = src8 < dst8 (r), 2 = src8 > dst8 (l)
        let had_dstbit = self.dstbit != 0;

        if had_dstbit {
            let db = self.dstbit as usize;
            if db + self.remain >= 8 {
                let idx = db + 7 * 8;
                self.srcmask[ext] = if is_desc {
                    BYTEMASK_D0[idx]
                } else {
                    BYTEMASK_U0[idx]
                };
                self.remain -= 8 - db;
            } else {
                let idx = db + (self.remain - 1) * 8;
                self.srcmask[ext] = if is_desc {
                    BYTEMASK_D0[idx]
                } else {
                    BYTEMASK_U0[idx]
                };
                self.remain = 0;
            }
            self.dstbit = 0;
        } else if self.remain >= 8 {
            self.remain -= 8;
        } else {
            let idx = self.remain - 1;
            self.srcmask[ext] = if is_desc {
                BYTEMASK_D1[idx]
            } else {
                BYTEMASK_U1[idx]
            };
            self.remain = 0;
        }

        match (mode, is_desc) {
            (0, false) => {
                // upn
                let oi = self.out_idx;
                for p in 0..PC98_GRAM_PLANES {
                    self.src[p][ext] = self.buf[p][oi];
                }
                Self::adv_up(&mut self.out_idx, 1);
            }
            (0, true) => {
                // dnn
                let oi = self.out_idx;
                for p in 0..PC98_GRAM_PLANES {
                    self.src[p][ext] = self.buf[p][oi];
                }
                Self::adv_dn(&mut self.out_idx, 1);
            }
            (1, false) => {
                // upr (src8 < dst8, ascending)
                let oi = self.out_idx;
                if had_dstbit {
                    for p in 0..PC98_GRAM_PLANES {
                        self.src[p][ext] = self.buf[p][oi] >> self.sft8bitr;
                    }
                } else {
                    for p in 0..PC98_GRAM_PLANES {
                        self.src[p][ext] = (self.buf[p][oi] << self.sft8bitl)
                            | (self.buf[p][oi + 1] >> self.sft8bitr);
                    }
                    Self::adv_up(&mut self.out_idx, 1);
                }
            }
            (1, true) => {
                // dnr (src8 < dst8, descending)
                if had_dstbit {
                    let oi = self.out_idx;
                    for p in 0..PC98_GRAM_PLANES {
                        self.src[p][ext] = self.buf[p][oi] << self.sft8bitr;
                    }
                } else {
                    Self::adv_dn(&mut self.out_idx, 1);
                    let oi = self.out_idx;
                    for p in 0..PC98_GRAM_PLANES {
                        self.src[p][ext] = (self.buf[p][oi + 1] >> self.sft8bitl)
                            | (self.buf[p][oi] << self.sft8bitr);
                    }
                }
            }
            (2, false) => {
                // upl (src8 > dst8, ascending)
                let oi = self.out_idx;
                for p in 0..PC98_GRAM_PLANES {
                    self.src[p][ext] =
                        (self.buf[p][oi] << self.sft8bitl) | (self.buf[p][oi + 1] >> self.sft8bitr);
                }
                Self::adv_up(&mut self.out_idx, 1);
            }
            (_, true) => {
                // dnl (src8 > dst8, descending)
                Self::adv_dn(&mut self.out_idx, 1);
                let oi = self.out_idx;
                for p in 0..PC98_GRAM_PLANES {
                    self.src[p][ext] =
                        (self.buf[p][oi + 1] >> self.sft8bitl) | (self.buf[p][oi] << self.sft8bitr);
                }
            }
            _ => {}
        }
    }

    fn shift_out_byte(&mut self, ext: usize) {
        if self.dstbit >= 8 {
            self.dstbit -= 8;
            self.srcmask[ext] = 0;
            return;
        }
        let need = (8 - self.dstbit) as usize;
        if self.stack < need {
            self.srcmask[ext] = 0;
            return;
        }
        self.stack -= need;
        self.shift_sub(ext);
        if self.remain == 0 {
            self.shift_reset();
        }
    }

    fn shift_out_word(&mut self) {
        let need = (16 - self.dstbit) as usize;
        if self.stack < need {
            self.srcmask = [0, 0];
            return;
        }
        self.stack -= need;
        let is_desc = (self.func & 1) != 0;
        let (first_ext, second_ext) = if is_desc { (1, 0) } else { (0, 1) };
        self.shift_sub(first_ext);
        if self.remain > 0 {
            self.shift_sub(second_ext);
            if self.remain > 0 {
                return;
            }
        } else {
            self.srcmask[second_ext] = 0;
        }
        self.shift_reset();
    }

    fn shift_input_byte(&mut self, ext: usize, bytes: [u8; PC98_GRAM_PLANES]) {
        let ii = self.in_idx;
        for p in 0..PC98_GRAM_PLANES {
            self.buf[p][ii] = bytes[p];
        }
        if self.stack <= 16 {
            let skipped_full_byte = self.srcbit >= 8;
            if skipped_full_byte {
                self.srcbit -= 8;
            } else {
                self.stack += (8 - self.srcbit) as usize;
                self.srcbit = 0;
            }
            if (self.sft & 0x1000) == 0 {
                Self::adv_up(&mut self.in_idx, 1);
                if skipped_full_byte {
                    Self::adv_up(&mut self.out_idx, 1);
                }
            } else {
                Self::adv_dn(&mut self.in_idx, 1);
                if skipped_full_byte {
                    Self::adv_dn(&mut self.out_idx, 1);
                }
            }
        }
        self.srcmask[ext] = 0xFF;
        self.shift_out_byte(ext);
    }

    fn shift_input_word(&mut self, words: PlaneQuad) {
        let is_desc = (self.sft & 0x1000) != 0;
        let ii = self.in_idx;
        if !is_desc {
            for p in 0..PC98_GRAM_PLANES {
                self.buf[p][ii] = words[p][0];
                self.buf[p][ii + 1] = words[p][1];
            }
            if self.stack <= 16 {
                Self::adv_up(&mut self.in_idx, 2);
                if self.srcbit >= 8 {
                    Self::adv_up(&mut self.out_idx, 1);
                }
                self.stack += (16 - self.srcbit) as usize;
                self.srcbit = 0;
            }
        } else {
            for p in 0..PC98_GRAM_PLANES {
                self.buf[p][ii - 1] = words[p][0];
                self.buf[p][ii] = words[p][1];
            }
            if self.stack <= 16 {
                Self::adv_dn(&mut self.in_idx, 2);
                if self.srcbit >= 8 {
                    Self::adv_dn(&mut self.out_idx, 1);
                }
                self.stack += (16 - self.srcbit) as usize;
                self.srcbit = 0;
            }
        }
        self.srcmask = [0xFF, 0xFF];
        self.shift_out_word();
    }

    // --- 256-ROP Evaluator ---

    fn eval_rop(&self, rop: u8, gram: &Pc98Gram, bank: usize, word_off: usize) -> PlaneQuad {
        match rop {
            0x00 => return [[0x00, 0x00]; PC98_GRAM_PLANES],
            0x0F => {
                let s = quad_to_u16s(&self.src);
                return u16s_to_quad([!s[0], !s[1], !s[2], !s[3]]);
            }
            0xF0 => return self.src,
            0xFF => return [[0xFF, 0xFF]; PC98_GRAM_PLANES],
            _ => {}
        }

        let planes = &gram[bank & 1];
        let off = word_off & 0x7FFE;
        let dst = [
            u16::from_le_bytes([planes[0][off], planes[0][off + 1]]),
            u16::from_le_bytes([planes[1][off], planes[1][off + 1]]),
            u16::from_le_bytes([planes[2][off], planes[2][off + 1]]),
            u16::from_le_bytes([planes[3][off], planes[3][off + 1]]),
        ];
        let src = quad_to_u16s(&self.src);

        match rop {
            0xC0 => {
                return u16s_to_quad([
                    src[0] & dst[0],
                    src[1] & dst[1],
                    src[2] & dst[2],
                    src[3] & dst[3],
                ])
            }
            0xFC => {
                return u16s_to_quad([
                    src[0] | dst[0],
                    src[1] | dst[1],
                    src[2] | dst[2],
                    src[3] | dst[3],
                ])
            }
            _ => {}
        }

        let pat = match self.fgbg & 0x6000 {
            0x2000 => quad_to_u16s(&self.bgc),
            0x4000 => quad_to_u16s(&self.fgc),
            _ => quad_to_u16s(&self.patreg),
        };

        let mut out = [0u16; PC98_GRAM_PLANES];
        for p in 0..PC98_GRAM_PLANES {
            let pp = pat[p];
            let ss = src[p];
            let dd = dst[p];
            let mut r = 0u16;
            if (rop & 0x80) != 0 {
                r |= pp & ss & dd;
            }
            if (rop & 0x40) != 0 {
                r |= !pp & ss & dd;
            }
            if (rop & 0x20) != 0 {
                r |= pp & ss & !dd;
            }
            if (rop & 0x10) != 0 {
                r |= !pp & ss & !dd;
            }
            if (rop & 0x08) != 0 {
                r |= pp & !ss & dd;
            }
            if (rop & 0x04) != 0 {
                r |= !pp & !ss & dd;
            }
            if (rop & 0x02) != 0 {
                r |= pp & !ss & !dd;
            }
            if (rop & 0x01) != 0 {
                r |= !pp & !ss & !dd;
            }
            out[p] = r;
        }
        u16s_to_quad(out)
    }

    fn compute_write_data_byte(
        &mut self,
        gram: &Pc98Gram,
        bank: usize,
        offset: usize,
        value: u8,
    ) -> PlaneQuad {
        let ext = offset & 1;
        self.mask2 = self.mask;
        match self.ope & 0x1800 {
            0x0800 => {
                if (self.ope & 0x0400) != 0 {
                    self.shift_input_byte(ext, [value; PC98_GRAM_PLANES]);
                }
                self.mask2[0] &= self.srcmask[0];
                self.mask2[1] &= self.srcmask[1];
                self.eval_rop((self.ope & 0xFF) as u8, gram, bank, offset & !1)
            }
            0x1000 => match self.fgbg & 0x6000 {
                0x2000 => self.bgc,
                0x4000 => self.fgc,
                _ => {
                    if (self.ope & 0x0400) != 0 {
                        self.shift_input_byte(ext, [value; PC98_GRAM_PLANES]);
                    }
                    self.mask2[0] &= self.srcmask[0];
                    self.mask2[1] &= self.srcmask[1];
                    self.src
                }
            },
            _ => [[value, value]; PC98_GRAM_PLANES],
        }
    }

    fn compute_write_data_word(
        &mut self,
        gram: &Pc98Gram,
        bank: usize,
        word_off: usize,
        value: u16,
    ) -> PlaneQuad {
        self.mask2 = self.mask;
        match self.ope & 0x1800 {
            0x0800 => {
                if (self.ope & 0x0400) != 0 {
                    let b = value.to_le_bytes();
                    self.shift_input_word([b; PC98_GRAM_PLANES]);
                }
                self.mask2[0] &= self.srcmask[0];
                self.mask2[1] &= self.srcmask[1];
                self.eval_rop((self.ope & 0xFF) as u8, gram, bank, word_off)
            }
            0x1000 => match self.fgbg & 0x6000 {
                0x2000 => self.bgc,
                0x4000 => self.fgc,
                _ => {
                    if (self.ope & 0x0400) != 0 {
                        let b = value.to_le_bytes();
                        self.shift_input_word([b; PC98_GRAM_PLANES]);
                    }
                    self.mask2[0] &= self.srcmask[0];
                    self.mask2[1] &= self.srcmask[1];
                    self.src
                }
            },
            _ => {
                let b = value.to_le_bytes();
                [b; PC98_GRAM_PLANES]
            }
        }
    }
}

impl Default for Pc98Egc {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn quad_to_u16s(q: &PlaneQuad) -> [u16; PC98_GRAM_PLANES] {
    [
        u16::from_le_bytes(q[0]),
        u16::from_le_bytes(q[1]),
        u16::from_le_bytes(q[2]),
        u16::from_le_bytes(q[3]),
    ]
}

#[inline]
fn u16s_to_quad(w: [u16; PC98_GRAM_PLANES]) -> PlaneQuad {
    [
        w[0].to_le_bytes(),
        w[1].to_le_bytes(),
        w[2].to_le_bytes(),
        w[3].to_le_bytes(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::modules::video::pc98_grcg::{PC98_GRAM_PAGES, PC98_GRAM_PLANE_SIZE};

    fn make_gram() -> Box<Pc98Gram> {
        vec![[[0u8; PC98_GRAM_PLANE_SIZE]; PC98_GRAM_PLANES]; PC98_GRAM_PAGES]
            .into_boxed_slice()
            .try_into()
            .unwrap()
    }

    #[test]
    fn egc_fg_color_fill_and_plane_mask() {
        let mut egc = Pc98Egc::new();
        let mut gram = make_gram();

        // Enable all 4 planes, FG color = 13 (B=1, R=0, G=1, E=1), write mode = FG (0x1000 + fgbg 0x4000)
        egc.write_port_u16(0x04A0, 0xFFF0, true); // all 4 planes unmasked
        egc.write_port_u16(0x04A2, 0x40FF, true); // FGC source
        egc.write_port_u16(0x04A4, 0x1000, true); // write pattern/FGC/BGC directly
        egc.write_port_u16(0x04A6, 13, true); // color 13 = 0b1101 (B, G, E)
                                              // Note: 0x04A8 mask write is ignored while fgbg & 0x6000 != 0
        egc.write_port_u16(0x04A8, 0x0000, true);

        egc.write_u16(&mut gram, 0, 0x0010, 0x0000);
        assert_eq!(
            u16::from_le_bytes([gram[0][0][0x10], gram[0][0][0x11]]),
            0xFFFF
        ); // B
        assert_eq!(
            u16::from_le_bytes([gram[0][1][0x10], gram[0][1][0x11]]),
            0x0000
        ); // R
        assert_eq!(
            u16::from_le_bytes([gram[0][2][0x10], gram[0][2][0x11]]),
            0xFFFF
        ); // G
        assert_eq!(
            u16::from_le_bytes([gram[0][3][0x10], gram[0][3][0x11]]),
            0xFFFF
        ); // E

        // Mask plane B (bit0=1 -> 0xFFF1) and fill with BG color = 2 (R only)
        egc.write_port_u16(0x04A0, 0xFFF1, true);
        egc.write_port_u16(0x04A2, 0x20FF, true); // BGC source
        egc.write_port_u16(0x04AA, 2, true); // color 2 = R
        egc.write_u16(&mut gram, 0, 0x0010, 0x0000);
        assert_eq!(
            u16::from_le_bytes([gram[0][0][0x10], gram[0][0][0x11]]),
            0xFFFF
        ); // B preserved
        assert_eq!(
            u16::from_le_bytes([gram[0][1][0x10], gram[0][1][0x11]]),
            0xFFFF
        ); // R set
        assert_eq!(
            u16::from_le_bytes([gram[0][2][0x10], gram[0][2][0x11]]),
            0x0000
        ); // G cleared
        assert_eq!(
            u16::from_le_bytes([gram[0][3][0x10], gram[0][3][0x11]]),
            0x0000
        ); // E cleared
    }

    #[test]
    fn egc_vram_to_vram_bit_shifted_blit_ascending_and_descending() {
        let mut egc = Pc98Egc::new();
        let mut gram = make_gram();

        // Source at 0x0000..0x0002: B=[0xF0, 0x00] (first 4 pixels on), R=[0x0F, 0xF0]
        // In PC-98 VRAM, byte 0 holds x=0..7 (MSB=x0), byte 1 holds x=8..15 (MSB=x8).
        gram[0][0][0] = 0xF0;
        gram[0][0][1] = 0x00;
        gram[0][1][0] = 0x0F;
        gram[0][1][1] = 0xF0;

        // Blit 16 bits from srcbit=0 to dstbit=4 (shift right by 4 pixels), ascending, ROP=0xF0 (copy src)
        egc.write_port_u16(0x04A0, 0xFFF0, true);
        egc.write_port_u16(0x04A2, 0x00FF, true);
        egc.write_port_u16(0x04A4, 0x08F0, true); // ROP=0xF0, shifter from VRAM read (bit10=0)
        egc.write_port_u16(0x04A8, 0xFFFF, true);
        egc.write_port_u16(0x04AC, 0x0040, true); // dir=asc, dstbit=4, srcbit=0
        egc.write_port_u16(0x04AE, 15, true); // 16 bits

        // Destination at 0x0100: needs 2 words (bits 4..15 in word 0, bits 0..3 in word 1)
        let _ = egc.read_u16(&gram, 0, 0, 0x0000);
        egc.write_u16(&mut gram, 0, 0x0100, 0);
        let _ = egc.read_u16(&gram, 0, 0, 0x0002);
        egc.write_u16(&mut gram, 0, 0x0102, 0);

        // B plane: 0xF0, 0x00 shifted right by 4 -> 0x0F, 0x00, 0x00
        assert_eq!(gram[0][0][0x0100], 0x0F);
        assert_eq!(gram[0][0][0x0101], 0x00);
        assert_eq!(gram[0][0][0x0102], 0x00);
        // R plane: 0x0F, 0xF0 shifted right by 4 -> 0x00, 0xFF, 0x00
        assert_eq!(gram[0][1][0x0100], 0x00);
        assert_eq!(gram[0][1][0x0101], 0xFF);
        assert_eq!(gram[0][1][0x0102], 0x00);

        // Descending 16-bit aligned copy (dir=1, srcbit=0, dstbit=0, leng=15)
        egc.write_port_u16(0x04AC, 0x1000, true); // dir=desc
        egc.write_port_u16(0x04AE, 15, true);
        let _ = egc.read_u16(&gram, 0, 0, 0x0000);
        egc.write_u16(&mut gram, 0, 0x0200, 0);
        assert_eq!(gram[0][0][0x0200], 0xF0);
        assert_eq!(gram[0][0][0x0201], 0x00);
        assert_eq!(gram[0][1][0x0200], 0x0F);
        assert_eq!(gram[0][1][0x0201], 0xF0);
    }

    #[test]
    fn egc_cpu_to_vram_rop_transparent_fg_mask_blit() {
        let mut egc = Pc98Egc::new();
        let mut gram = make_gram();

        // Pre-fill destination with color 1 (B=0xFF, R=0x00, G=0x00, E=0x00)
        gram[0][0][0x0050] = 0xFF;
        gram[0][0][0x0051] = 0xFF;

        // Draw CPU 1bpp sprite mask 0x00F0 in FG color 6 (R+G) keeping background where CPU bit=0:
        // ROP = (src & pat) | (!src & dst) -> minterms: pat=1,src=1 (0x80|0x20=0xA0) + src=0,dst=1 (0x08|0x04=0x0C) => 0xAC
        egc.write_port_u16(0x04A0, 0xFFF0, true);
        egc.write_port_u16(0x04A2, 0x40FF, true); // pat = FGC
        egc.write_port_u16(0x04A4, 0x0CAC, true); // ROP(0x0800) | CPU->shifter(0x0400) | rop=0xAC
        egc.write_port_u16(0x04A6, 6, true); // FG = 6 (R=1, G=1)
        egc.write_port_u16(0x04AC, 0x0000, true);
        egc.write_port_u16(0x04AE, 15, true);

        // Write 16-bit mask: byte 0 = 0xF0 (left 4px drawn), byte 1 = 0x0F (right 4px drawn)
        egc.write_u16(&mut gram, 0, 0x0050, 0x0FF0);

        // Where mask=1 -> FG color 6 (B=0, R=1, G=1, E=0); where mask=0 -> dst color 1 (B=1, R=0, G=0, E=0)
        assert_eq!(gram[0][0][0x0050], 0x0F); // B cleared on 0xF0, kept on 0x0F
        assert_eq!(gram[0][1][0x0050], 0xF0); // R set on 0xF0
        assert_eq!(gram[0][2][0x0050], 0xF0); // G set on 0xF0
        assert_eq!(gram[0][3][0x0050], 0x00);

        assert_eq!(gram[0][0][0x0051], 0xF0); // B cleared on 0x0F, kept on 0xF0
        assert_eq!(gram[0][1][0x0051], 0x0F); // R set on 0x0F
        assert_eq!(gram[0][2][0x0051], 0x0F); // G set on 0x0F
        assert_eq!(gram[0][3][0x0051], 0x00);
    }

    #[test]
    fn egc_left_shift_descending_shift_and_patreg_modes() {
        let mut egc = Pc98Egc::new();
        let mut gram = make_gram();

        // Source at 0x0000..0x0002: B = [0x0F, 0xF0] (pixels 4..12 set)
        gram[0][0][0] = 0x0F;
        gram[0][0][1] = 0xF0;

        // 1. Ascending left shift: srcbit=4, dstbit=0, leng=7 (8 bits) -> extracts pixels 4..12 -> 0xFF at dst byte 0.
        // Because srcbit > dstbit, 16-bit EGC requires a priming read before the first full 16-bit shift output.
        egc.write_port_u16(0x04A0, 0xFFF0, true);
        egc.write_port_u16(0x04A2, 0x00FF, true);
        egc.write_port_u16(0x04A4, 0x08F0, true); // ROP=0xF0 (copy src), VRAM->shifter
        egc.write_port_u16(0x04A8, 0xFFFF, true);
        egc.write_port_u16(0x04AC, 0x0004, true); // asc, dstbit=0, srcbit=4 (upl)
        egc.write_port_u16(0x04AE, 7, true); // 8 bits

        let _ = egc.read_u16(&gram, 0, 0, 0x0000); // priming read (12 bits buffered < 16)
        let _ = egc.read_u16(&gram, 0, 0, 0x0002); // second read (28 bits >= 16 -> outputs shifted byte)
        egc.write_u16(&mut gram, 0, 0x0100, 0);
        assert_eq!(gram[0][0][0x0100], 0xFF);
        assert_eq!(gram[0][0][0x0101], 0x00);

        // 2. Descending right-to-left shift (dnr: dir=1, srcbit=0, dstbit=4, leng=7)
        // In descending mode, byte 1 (high byte) is processed first from bit 0 (LSB of byte 1).
        // Source at 0x0010..0x0012: B = [0x00, 0x0F] (lowest 4 bits of byte 1 set)
        gram[0][0][0x0010] = 0x00;
        gram[0][0][0x0011] = 0x0F;
        egc.write_port_u16(0x04AC, 0x1040, true); // desc, dstbit=4, srcbit=0 (dnr)
        egc.write_port_u16(0x04AE, 7, true); // 8 bits
        let _ = egc.read_u16(&gram, 0, 0, 0x0010);
        egc.write_u16(&mut gram, 0, 0x0200, 0);
        // Shifted left by 4 inside high byte -> 0xF0 in byte 0x0201
        assert_eq!(gram[0][0][0x0201], 0xF0);

        // 3. Pattern register loaded on VRAM read (ope bits 9..8 = 01 -> 0x0100) then ROP=0xAA (copy pat)
        gram[0][2][0x0020] = 0xC3;
        gram[0][2][0x0021] = 0x3C;
        egc.write_port_u16(0x04A2, 0x00FF, true); // pat = patreg (not FG/BG)
        egc.write_port_u16(0x04A4, 0x09AA, true); // ROP(0x0800) | load pat on read(0x0100) | ROP=0xAA (pat)
        egc.write_port_u16(0x04AC, 0x0000, true);
        egc.write_port_u16(0x04AE, 15, true);
        let _ = egc.read_u16(&gram, 0, 0, 0x0020);
        egc.write_u16(&mut gram, 0, 0x0300, 0);
        assert_eq!(gram[0][2][0x0300], 0xC3);
        assert_eq!(gram[0][2][0x0301], 0x3C);
    }

    #[test]
    fn egc_eval_rop_uses_patreg_not_shifted_src_when_ope_0100() {
        let mut egc = Pc98Egc::new();
        let mut gram = [[[0u8; 0x8000]; PC98_GRAM_PLANES]; 2];
        // Source VRAM at offset 0: plane 0 = 0xAA55
        gram[0][0][0] = 0x55;
        gram[0][0][1] = 0xAA;

        // ope: 0x0800 (ROP mode) | 0x0400 (CPU data as src) | 0x0100 (load patreg on VRAM read)
        // ROP 0xAA = P (pattern only: bits 7,5,3,1 => 0b1010_1010 = 0xAA)
        egc.write_port_u16(0x04A4, 0x0800 | 0x0400 | 0x0100 | 0x00AA, true);
        egc.write_port_u16(0x04A2, 0x0000, true); // fgbg: use patreg
        egc.write_port_u16(0x04A0, 0xFFF0, true); // enable all 4 planes
        egc.write_port_u16(0x04A8, 0xFFFF, true); // mask all bits
        egc.write_port_u16(0x04AC, 0x0000, true); // no shift
        egc.write_port_u16(0x04AE, 0x000F, true); // 16-bit length

        // VRAM read loads patreg = 0xAA55 (plane 0)
        let _ = egc.read_word_aligned(&gram, 0, 0, 0);
        // Write with CPU data 0x1234 -> src = 0x1234, patreg = 0xAA55
        // ROP 0xAA must output patreg (0xAA55), NOT src (0x1234).
        egc.write_word_aligned(&mut gram, 0, 2, 0x1234);
        assert_eq!(u16::from_le_bytes([gram[0][0][2], gram[0][0][3]]), 0xAA55);
    }
}
