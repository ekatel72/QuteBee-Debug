// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC PC-9801 Slave uPD7220 GDC drawing engine (VECTE, TEXTE, WDAT).
// Behavior referenced from NP2 (`io/gdc_sub.c`, `io/gdc_pset.c`) and MAME (`upd7220.cpp`).

use super::{
    pc98_egc::Pc98Egc,
    pc98_gdc::SlaveDrawOp,
    pc98_grcg::{Pc98Gram, Pc98Grcg, PC98_GRAM_PLANES},
};

/// Mapping from uPD7220 CSRW bits 15..14 to PC-98 G-RAM plane index (0=B, 1=R, 2=G, 3=E).
/// NP2: `gdcplaneseg[4] = { VRAM_E, VRAM_B, VRAM_R, VRAM_G }`.
const GDC_PLANE_MAP: [usize; 4] = [3, 0, 1, 2];

#[derive(Clone, Copy)]
struct VectDir {
    x: i32,
    y: i32,
    x2: i32,
    y2: i32,
}

const VECT_DIR: [VectDir; 16] = [
    VectDir {
        x: 0,
        y: 1,
        x2: 1,
        y2: 0,
    },
    VectDir {
        x: 1,
        y: 1,
        x2: 1,
        y2: -1,
    },
    VectDir {
        x: 1,
        y: 0,
        x2: 0,
        y2: -1,
    },
    VectDir {
        x: 1,
        y: -1,
        x2: -1,
        y2: -1,
    },
    VectDir {
        x: 0,
        y: -1,
        x2: -1,
        y2: 0,
    },
    VectDir {
        x: -1,
        y: -1,
        x2: -1,
        y2: 1,
    },
    VectDir {
        x: -1,
        y: 0,
        x2: 0,
        y2: 1,
    },
    VectDir {
        x: -1,
        y: 1,
        x2: 1,
        y2: 1,
    },
    // Slanted (SL = 1)
    VectDir {
        x: 0,
        y: 1,
        x2: 1,
        y2: 1,
    },
    VectDir {
        x: 1,
        y: 1,
        x2: 1,
        y2: 0,
    },
    VectDir {
        x: 1,
        y: 0,
        x2: 1,
        y2: -1,
    },
    VectDir {
        x: 1,
        y: -1,
        x2: 0,
        y2: -1,
    },
    VectDir {
        x: 0,
        y: -1,
        x2: -1,
        y2: -1,
    },
    VectDir {
        x: -1,
        y: -1,
        x2: -1,
        y2: 0,
    },
    VectDir {
        x: -1,
        y: 0,
        x2: -1,
        y2: 1,
    },
    VectDir {
        x: -1,
        y: 1,
        x2: 0,
        y2: 1,
    },
];

struct GdcPset<'a> {
    gram: &'a mut Pc98Gram,
    grcg: &'a Pc98Grcg,
    egc: Option<&'a mut Pc98Egc>,
    bank: usize,
    plane: usize,
    op: u8,
    pattern: u16,
    x: i32,
    y: i32,
}

impl<'a> GdcPset<'a> {
    fn new(
        gram: &'a mut Pc98Gram,
        bank: usize,
        grcg: &'a Pc98Grcg,
        egc: Option<&'a mut Pc98Egc>,
        csrw: u32,
        pattern: u16,
        write_cmd: u8,
    ) -> Self {
        let word_addr = (csrw & 0x3FFF) as i32;
        let dot_off = ((csrw >> 20) & 0x0F) as i32;
        let x = (word_addr % 40) * 16 + dot_off;
        let y = word_addr / 40;
        let plane = GDC_PLANE_MAP[((csrw >> 14) & 3) as usize];
        Self {
            gram,
            grcg,
            egc,
            bank: bank & 1,
            plane,
            op: write_cmd & 3,
            pattern,
            x,
            y,
        }
    }

    #[inline]
    fn plot(&mut self, x: i32, y: i32) {
        let dot = (self.pattern & 1) != 0;
        self.pattern = (self.pattern >> 1) | ((dot as u16) << 15);

        let ux = (x as u16) as usize;
        let uy = (y as u16) as usize;
        if uy > 409 || (uy == 409 && ux >= 384) || ux >= 640 {
            return;
        }
        let addr = uy * 80 + (ux >> 3);
        let bit_mask = 0x80u8 >> (ux & 7);

        if let Some(egc) = self.egc.as_deref_mut() {
            if !dot {
                return;
            }
            let mut data = bit_mask as u16;
            let aligned = if (addr & 1) != 0 {
                data <<= 8;
                addr & !1
            } else {
                addr
            };
            egc.write_word_aligned(self.gram, self.bank, aligned, data);
            return;
        }

        if self.grcg.is_enabled() {
            if !dot {
                return;
            }
            if self.grcg.is_rmw() {
                let clear_mask = !bit_mask;
                for p in 0..PC98_GRAM_PLANES {
                    if self.grcg.plane_enabled(p) {
                        let cell = &mut self.gram[self.bank][p][addr];
                        *cell = (*cell & clear_mask) | (bit_mask & self.grcg.tile(p));
                    }
                }
            } else {
                // TDW with GDC writes 16-bit word aligned tile data (NP2 `withtdw`).
                let aligned = addr & !1;
                for p in 0..PC98_GRAM_PLANES {
                    if self.grcg.plane_enabled(p) {
                        let t = self.grcg.tile(p);
                        self.gram[self.bank][p][aligned] = t;
                        self.gram[self.bank][p][aligned + 1] = t;
                    }
                }
            }
            return;
        }

        let cell = &mut self.gram[self.bank][self.plane][addr];
        match self.op {
            0 => {
                // Replace
                if dot {
                    *cell |= bit_mask;
                } else {
                    *cell &= !bit_mask;
                }
            }
            1 => {
                // Complement (XOR)
                if dot {
                    *cell ^= bit_mask;
                }
            }
            2 => {
                // Clear (reset to 0)
                if dot {
                    *cell &= !bit_mask;
                }
            }
            _ => {
                // Set (set to 1)
                if dot {
                    *cell |= bit_mask;
                }
            }
        }
    }
}

pub fn execute_op(
    gram: &mut Pc98Gram,
    bank: usize,
    grcg: &Pc98Grcg,
    mut egc: Option<&mut Pc98Egc>,
    op: SlaveDrawOp,
) {
    match op {
        SlaveDrawOp::VectE {
            csrw,
            vect,
            textw,
            write_cmd,
            zoom,
        } => {
            let vope = vect[0];
            if (vope & 0x08) != 0 {
                draw_vectl(
                    gram,
                    bank,
                    grcg,
                    egc.as_deref_mut(),
                    csrw,
                    &vect,
                    textw,
                    write_cmd,
                );
            }
            if (vope & 0x10) != 0 {
                draw_vectt(
                    gram,
                    bank,
                    grcg,
                    egc.as_deref_mut(),
                    csrw,
                    &vect,
                    textw,
                    write_cmd,
                    zoom,
                );
            }
            if (vope & 0x20) != 0 {
                draw_vectc(
                    gram,
                    bank,
                    grcg,
                    egc.as_deref_mut(),
                    csrw,
                    &vect,
                    textw,
                    write_cmd,
                );
            }
            if (vope & 0x40) != 0 {
                draw_vectr(
                    gram,
                    bank,
                    grcg,
                    egc.as_deref_mut(),
                    csrw,
                    &vect,
                    textw,
                    write_cmd,
                );
            }
        }
        SlaveDrawOp::TextE {
            csrw,
            vect,
            pattern,
            write_cmd,
            zoom,
        } => {
            let vope = vect[0];
            let pat16 = u16::from_le_bytes([pattern[7], pattern[7]]);
            if (vope & 0x08) != 0 {
                draw_vectl(
                    gram,
                    bank,
                    grcg,
                    egc.as_deref_mut(),
                    csrw,
                    &vect,
                    pat16,
                    write_cmd,
                );
            }
            if (vope & 0x10) != 0 {
                draw_text(
                    gram,
                    bank,
                    grcg,
                    egc.as_deref_mut(),
                    csrw,
                    &vect,
                    &pattern,
                    write_cmd,
                    zoom,
                );
            }
            if (vope & 0x20) != 0 {
                draw_vectc(
                    gram,
                    bank,
                    grcg,
                    egc.as_deref_mut(),
                    csrw,
                    &vect,
                    pat16,
                    write_cmd,
                );
            }
            if (vope & 0x40) != 0 {
                draw_vectr(gram, bank, grcg, egc, csrw, &vect, pat16, write_cmd);
            }
        }
        SlaveDrawOp::WDat {
            csrw,
            cmd,
            mask,
            data,
            dc,
        } => {
            draw_wdat(gram, bank, csrw, cmd, mask, data, dc);
        }
    }
}

#[inline]
fn read_le_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

/// Straight line drawing (NP2 `gdcsub_vectl`).
#[allow(clippy::too_many_arguments)]
fn draw_vectl(
    gram: &mut Pc98Gram,
    bank: usize,
    grcg: &Pc98Grcg,
    egc: Option<&mut Pc98Egc>,
    csrw: u32,
    vect: &[u8; 11],
    pat: u16,
    write_cmd: u8,
) {
    let mut pset = GdcPset::new(gram, bank, grcg, egc, csrw, pat, write_cmd);
    let dc = (read_le_u16(vect, 1) & 0x3FFF) as usize;
    if dc == 0 {
        let (x, y) = (pset.x, pset.y);
        pset.plot(x, y);
        return;
    }

    let d1 = read_le_u16(vect, 7) as usize;
    let mut x = pset.x;
    let mut y = pset.y;
    let dir = vect[0] & 7;

    for i in 0..=dc {
        let step = (((d1 * i) / dc + 1) >> 1) as i32;
        match dir {
            0 => {
                pset.plot(x + step, y);
                y += 1;
            }
            1 => {
                pset.plot(x, y + step);
                x += 1;
            }
            2 => {
                pset.plot(x, y - step);
                x += 1;
            }
            3 => {
                pset.plot(x + step, y);
                y -= 1;
            }
            4 => {
                pset.plot(x - step, y);
                y -= 1;
            }
            5 => {
                pset.plot(x, y - step);
                x -= 1;
            }
            6 => {
                pset.plot(x, y + step);
                x -= 1;
            }
            _ => {
                pset.plot(x - step, y);
                y += 1;
            }
        }
    }
}

/// Patterned / zoomed vector strip (NP2 `gdcsub_vectt`).
#[allow(clippy::too_many_arguments)]
fn draw_vectt(
    gram: &mut Pc98Gram,
    bank: usize,
    grcg: &Pc98Grcg,
    egc: Option<&mut Pc98Egc>,
    csrw: u32,
    vect: &[u8; 11],
    mut pat: u16,
    write_cmd: u8,
    zoom: u8,
) {
    if (vect[0] & 0x80) != 0 {
        let lo = (pat as u8).reverse_bits();
        let hi = ((pat >> 8) as u8).reverse_bits();
        pat = ((lo as u16) << 8) | (hi as u16);
    }
    let mut pset = GdcPset::new(gram, bank, grcg, egc, csrw, 0xFFFF, write_cmd);
    let multiple = ((zoom & 0x0F) as usize) + 1;
    let d_raw = read_le_u16(vect, 3);
    let sx = (((d_raw.wrapping_sub(1)) & 0x3FFF) as usize + 1).min(768);
    let dir = VECT_DIR[(vect[0] & 7) as usize];

    for _ in 0..multiple {
        let mut cx = pset.x;
        let mut cy = pset.y;
        for _ in 0..sx {
            let bit_set = (pat & 1) != 0;
            pat = pat.rotate_right(1);
            for _ in 0..multiple {
                if bit_set {
                    pset.plot(cx, cy);
                }
                cx += dir.x;
                cy += dir.y;
            }
        }
        pset.x += dir.x2;
        pset.y += dir.y2;
    }
}

/// Circle / arc drawing (NP2 `gdcsub_vectc`).
#[allow(clippy::too_many_arguments)]
fn draw_vectc(
    gram: &mut Pc98Gram,
    bank: usize,
    grcg: &Pc98Grcg,
    egc: Option<&mut Pc98Egc>,
    csrw: u32,
    vect: &[u8; 11],
    pat: u16,
    write_cmd: u8,
) {
    let mut pset = GdcPset::new(gram, bank, grcg, egc, csrw, pat, write_cmd);
    let r = (read_le_u16(vect, 3) & 0x3FFF) as usize;
    let m = (r * 10000).div_ceil(14142);
    if m == 0 {
        let (x, y) = (pset.x, pset.y);
        pset.plot(x, y);
        return;
    }
    let start_i = (read_le_u16(vect, 9) & 0x3FFF) as usize;
    let end_i = ((read_le_u16(vect, 1) & 0x3FFF) as usize).min(m);
    let x = pset.x;
    let y = pset.y;
    let dir = vect[0] & 7;
    let r_f = r as f64;
    let m_f = m as f64;
    const INV_SQRT2: f64 = std::f64::consts::FRAC_1_SQRT_2;

    for i in start_i..=end_i {
        let ratio = (INV_SQRT2 * (i as f64)) / m_f;
        let s = (r_f * (1.0 - (1.0 - ratio * ratio).max(0.0).sqrt())).round() as i32;
        let ii = i as i32;
        match dir {
            0 => pset.plot(x + s, y + ii),
            1 => pset.plot(x + ii, y + s),
            2 => pset.plot(x + ii, y - s),
            3 => pset.plot(x + s, y - ii),
            4 => pset.plot(x - s, y - ii),
            5 => pset.plot(x - ii, y - s),
            6 => pset.plot(x - ii, y + s),
            _ => pset.plot(x - s, y + ii),
        }
    }
}

/// Rectangle outline drawing (NP2 `gdcsub_vectr`).
#[allow(clippy::too_many_arguments)]
fn draw_vectr(
    gram: &mut Pc98Gram,
    bank: usize,
    grcg: &Pc98Grcg,
    egc: Option<&mut Pc98Egc>,
    csrw: u32,
    vect: &[u8; 11],
    pat: u16,
    write_cmd: u8,
) {
    let mut pset = GdcPset::new(gram, bank, grcg, egc, csrw, pat, write_cmd);
    let d = (read_le_u16(vect, 3) & 0x3FFF) as usize;
    let d2 = (read_le_u16(vect, 5) & 0x3FFF) as usize;
    let mut x = pset.x;
    let mut y = pset.y;
    let dir = VECT_DIR[(vect[0] & 7) as usize];

    for _ in 0..d {
        pset.plot(x, y);
        x += dir.x;
        y += dir.y;
    }
    for _ in 0..d2 {
        pset.plot(x, y);
        x += dir.x2;
        y += dir.y2;
    }
    for _ in 0..d {
        pset.plot(x, y);
        x -= dir.x;
        y -= dir.y;
    }
    for _ in 0..d2 {
        pset.plot(x, y);
        x -= dir.x2;
        y -= dir.y2;
    }
}

/// 8x8 pattern / graphic character transfer (NP2 `gdcsub_text`).
#[allow(clippy::too_many_arguments)]
fn draw_text(
    gram: &mut Pc98Gram,
    bank: usize,
    grcg: &Pc98Grcg,
    egc: Option<&mut Pc98Egc>,
    csrw: u32,
    vect: &[u8; 11],
    pat: &[u8; 8],
    write_cmd: u8,
    zoom: u8,
) {
    let mut pset = GdcPset::new(gram, bank, grcg, egc, csrw, 0xFFFF, write_cmd);
    let multiple = ((zoom & 0x0F) as usize) + 1;
    let sy = ((read_le_u16(vect, 1) & 0x3FFF) as usize + 1).min(768);
    let sx = (((read_le_u16(vect, 3).wrapping_sub(1)) & 0x3FFF) as usize + 1).min(768);
    let dir_idx = (((vect[0] & 0x80) >> 4) | (vect[0] & 7)) as usize;
    let dir = VECT_DIR[dir_idx];

    let mut patnum: usize = 0;
    for _ in 0..sy {
        patnum = patnum.wrapping_sub(1);
        let row_bits = pat[patnum & 7];
        for _ in 0..multiple {
            let mut cx = pset.x;
            let mut cy = pset.y;
            let mut bits = row_bits;
            for _ in 0..sx {
                let bit_set = (bits & 1) != 0;
                bits = bits.rotate_right(1);
                for _ in 0..multiple {
                    if bit_set {
                        pset.plot(cx, cy);
                    }
                    cx += dir.x;
                    cy += dir.y;
                }
            }
            pset.x += dir.x2;
            pset.y += dir.y2;
        }
    }
}

/// Immediate word/byte pattern write (WDAT 0x20..=0x3F).
fn draw_wdat(
    gram: &mut Pc98Gram,
    bank: usize,
    csrw: u32,
    cmd: u8,
    mut mask: u16,
    mut data: u16,
    dc: u16,
) {
    match cmd & 0x18 {
        0x00 => {}
        0x10 => {
            mask &= 0x00FF;
            data &= 0x00FF;
        }
        0x18 => {
            mask &= 0xFF00;
            data = (data & 0x00FF) << 8;
        }
        _ => return,
    }

    let plane = GDC_PLANE_MAP[((csrw >> 14) & 3) as usize];
    let mut addr = ((csrw & 0x3FFF) as usize) << 1;
    let count = ((dc & 0x3FFF) as usize) + 1;
    let plane_mem = &mut gram[bank & 1][plane];
    let masked_data = data & mask;
    let inv_mask = !mask;

    for _ in 0..count {
        let cur = u16::from_le_bytes([plane_mem[addr], plane_mem[addr + 1]]);
        let next = match cmd & 0x03 {
            0 => (cur & inv_mask) | masked_data,
            1 => cur ^ masked_data,
            2 => cur & !masked_data,
            _ => cur | masked_data,
        };
        let bytes = next.to_le_bytes();
        plane_mem[addr] = bytes[0];
        plane_mem[addr + 1] = bytes[1];
        addr = (addr + 2) & 0x7FFE;
    }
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
    fn gdc_vectl_draws_horizontal_line_on_plane_b() {
        let mut gram = make_gram();
        let grcg = Pc98Grcg::new();

        // CSRW: plane 1 (B = GDC_PLANE_MAP[1]=0), word_addr = 0 (x=0, y=0)
        let csrw = 1u32 << 14;
        // VECTW: line (0x08) | dir 1 (+x), DC = 7 (8 pixels: x=0..=7), D1 = 0
        let mut vect = [0u8; 11];
        vect[0] = 0x08 | 0x01;
        vect[1] = 7;

        execute_op(
            &mut gram,
            0,
            &grcg,
            None,
            SlaveDrawOp::VectE {
                csrw,
                vect,
                textw: 0xFFFF,
                write_cmd: 0x20, // replace
                zoom: 0,
            },
        );
        assert_eq!(gram[0][0][0], 0xFF);
        assert_eq!(gram[0][0][1], 0x00);
    }

    #[test]
    fn gdc_vectr_draws_rectangle_and_texte_draws_pattern() {
        let mut gram = make_gram();
        let grcg = Pc98Grcg::new();

        // CSRW: plane 2 (R = GDC_PLANE_MAP[2]=1), word_addr = 0 (x=0, y=0)
        let csrw = 2u32 << 14;
        // Rectangle (0x40) | dir 0 (down +y, right +x): D=4, D2=4
        let mut vect = [0u8; 11];
        vect[0] = 0x40;
        vect[3] = 4; // D (height)
        vect[5] = 4; // D2 (width)
        execute_op(
            &mut gram,
            0,
            &grcg,
            None,
            SlaveDrawOp::VectE {
                csrw,
                vect,
                textw: 0xFFFF,
                write_cmd: 0x20,
                zoom: 0,
            },
        );
        // Top edge (y=0, x=0..=4): bits 7..3 set -> 0xF8
        assert_eq!(gram[0][1][0], 0xF8);
        // Bottom edge (y=4, x=0..=4): 0xF8
        assert_eq!(gram[0][1][4 * 80], 0xF8);
        // Left & right vertical edges at y=2: bits 7 and 3 -> 0x88
        assert_eq!(gram[0][1][2 * 80], 0x88);

        // TEXTE: 8x2 solid block at (x=16, y=0) on plane G (3 -> GDC_PLANE_MAP[3]=2)
        let csrw_g = (3u32 << 14) | 1; // word_addr=1 -> x=16, y=0
        let mut tvect = [0u8; 11];
        tvect[0] = 0x10; // char + dir 0: x2=+1, y=+1
        tvect[1] = 1; // sy = 2
        tvect[3] = 8; // sx = 8
        let pattern = [0xFFu8; 8];
        execute_op(
            &mut gram,
            0,
            &grcg,
            None,
            SlaveDrawOp::TextE {
                csrw: csrw_g,
                vect: tvect,
                pattern,
                write_cmd: 0x20,
                zoom: 0,
            },
        );
        // Vertical 8 pixels at x=16 and x=17 (bit 7 and bit 6 of byte 2 = 0xC0)
        assert_eq!(gram[0][2][2], 0xC0);
        assert_eq!(gram[0][2][7 * 80 + 2], 0xC0);
    }

    #[test]
    fn gdc_wdat_replace_xor_clear_set() {
        let mut gram = make_gram();
        let grcg = Pc98Grcg::new();
        let csrw = 1u32 << 14; // Plane B, addr 0

        // Replace 2 words with 0xA55A
        execute_op(
            &mut gram,
            0,
            &grcg,
            None,
            SlaveDrawOp::WDat {
                csrw,
                cmd: 0x20,
                mask: 0xFFFF,
                data: 0xA55A,
                dc: 1,
            },
        );
        assert_eq!(&gram[0][0][0..4], &[0x5A, 0xA5, 0x5A, 0xA5]);

        // Clear lower byte bits 0x0F on word 0
        execute_op(
            &mut gram,
            0,
            &grcg,
            None,
            SlaveDrawOp::WDat {
                csrw,
                cmd: 0x32, // low byte + clear (0x20 | 0x10 | 0x02)
                mask: 0xFFFF,
                data: 0x000F,
                dc: 0,
            },
        );
        assert_eq!(gram[0][0][0], 0x50);
        assert_eq!(gram[0][0][1], 0xA5);
    }
}
