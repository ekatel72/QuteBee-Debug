// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC PC-9801 GRCG (Graphic Charger) emulation (ports 0x7C mode, 0x7E tile).
// Behavior referenced from NP2 (`io/crtc.c`, `mem/memvram.c`).

use crate::machine::snapshot::GrcgSnapshot;

pub const PC98_GRAM_PLANE_SIZE: usize = 0x8000; // 32KB per plane
pub const PC98_GRAM_PLANES: usize = 4; // 0=B, 1=R, 2=G, 3=E
pub const PC98_GRAM_PAGES: usize = 2; // 2 display/access banks

pub type Pc98GramBank = [[u8; PC98_GRAM_PLANE_SIZE]; PC98_GRAM_PLANES];
pub type Pc98Gram = [Pc98GramBank; PC98_GRAM_PAGES];

#[derive(Debug, Clone)]
pub struct Pc98Grcg {
    modereg: u8,
    tile: [u8; PC98_GRAM_PLANES],
    tile_counter: usize,
}

impl Default for Pc98Grcg {
    fn default() -> Self {
        Self::new()
    }
}

impl Pc98Grcg {
    pub const PC98_PORTS: &'static [u16] = &[0x7C, 0x7E];

    pub fn new() -> Self {
        Self {
            modereg: 0,
            tile: [0; PC98_GRAM_PLANES],
            tile_counter: 0,
        }
    }

    pub fn reset(&mut self) {
        self.modereg = 0;
        self.tile = [0; PC98_GRAM_PLANES];
        self.tile_counter = 0;
    }

    pub fn snapshot(&self) -> GrcgSnapshot {
        GrcgSnapshot {
            modereg: self.modereg,
            tile: self.tile,
            tile_counter: self.tile_counter as u8,
            _pad: 0,
        }
    }

    #[inline]
    pub fn is_enabled(&self) -> bool {
        (self.modereg & 0x80) != 0
    }

    /// True when GRCG is enabled in RMW mode (bit7=1, bit6=1).
    /// False when disabled or in TDW/TCR mode (bit7=1, bit6=0).
    #[inline]
    pub fn is_rmw(&self) -> bool {
        (self.modereg & 0xC0) == 0xC0
    }

    /// True when GRCG is enabled in TDW/TCR mode (bit7=1, bit6=0).
    #[inline]
    pub fn is_tdw_tcr(&self) -> bool {
        (self.modereg & 0xC0) == 0x80
    }

    #[inline]
    pub fn plane_enabled(&self, plane: usize) -> bool {
        (self.modereg & (1u8 << (plane & 3))) == 0
    }

    #[inline]
    pub fn tile(&self, plane: usize) -> u8 {
        self.tile[plane & 3]
    }

    pub fn read_port(&self, portnum: u16) -> u8 {
        match portnum {
            0x7C => self.modereg,
            _ => 0xFF,
        }
    }

    pub fn write_port(&mut self, portnum: u16, value: u8) {
        match portnum {
            0x7C => {
                self.modereg = value;
                self.tile_counter = 0;
            }
            0x7E => {
                self.tile[self.tile_counter] = value;
                self.tile_counter = (self.tile_counter + 1) & 3;
            }
            _ => {}
        }
    }

    /// CPU 8-bit read from G-RAM (handles normal read and GRCG TCR mode).
    pub fn read_gram_u8(&self, gram: &Pc98Gram, bank: usize, plane: usize, offset: usize) -> u8 {
        let off = offset & 0x7FFF;
        let bank_planes = &gram[bank & 1];
        if self.is_tdw_tcr() {
            // TCR (Tile Compare Read): returns bitmask of pixels matching all enabled plane tiles.
            let mut diff = 0u8;
            for p in 0..PC98_GRAM_PLANES {
                if self.plane_enabled(p) {
                    diff |= bank_planes[p][off] ^ self.tile[p];
                }
            }
            !diff
        } else {
            // Normal VRAM read (GRCG OFF or RMW mode)
            bank_planes[plane & 3][off]
        }
    }

    /// CPU 8-bit write to G-RAM (handles normal write, GRCG TDW, and GRCG RMW).
    pub fn write_gram_u8(
        &self,
        gram: &mut Pc98Gram,
        bank: usize,
        plane: usize,
        offset: usize,
        value: u8,
    ) {
        let off = offset & 0x7FFF;
        let bank_planes = &mut gram[bank & 1];
        if !self.is_enabled() {
            bank_planes[plane & 3][off] = value;
            return;
        }
        if self.is_rmw() {
            // RMW (Read-Modify-Write): bits set in `value` take tile data, 0-bits keep VRAM.
            let mask = !value;
            for p in 0..PC98_GRAM_PLANES {
                if self.plane_enabled(p) {
                    let cur = bank_planes[p][off];
                    bank_planes[p][off] = (cur & mask) | (value & self.tile[p]);
                }
            }
        } else {
            // TDW (Tile Data Write): ignore CPU `value` and write tile registers directly.
            for p in 0..PC98_GRAM_PLANES {
                if self.plane_enabled(p) {
                    bank_planes[p][off] = self.tile[p];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_gram() -> Box<Pc98Gram> {
        vec![[[0u8; PC98_GRAM_PLANE_SIZE]; PC98_GRAM_PLANES]; PC98_GRAM_PAGES]
            .into_boxed_slice()
            .try_into()
            .unwrap()
    }

    #[test]
    fn grcg_tdw_tcr_rmw_and_plane_masking() {
        let mut grcg = Pc98Grcg::new();
        let mut gram = make_gram();

        // Enable TDW/TCR on all 4 planes (0x80: CG=1, MODE=0, masks=0000)
        grcg.write_port(0x7C, 0x80);
        assert_eq!(grcg.read_port(0x7C), 0x80);
        // Load tiles for B=0xFF, R=0x0F, G=0xF0, E=0xAA
        grcg.write_port(0x7E, 0xFF);
        grcg.write_port(0x7E, 0x0F);
        grcg.write_port(0x7E, 0xF0);
        grcg.write_port(0x7E, 0xAA);

        // TDW write ignores CPU value (0x00) and writes tiles to all 4 planes
        grcg.write_gram_u8(&mut gram, 0, 0, 0x10, 0x00);
        assert_eq!(gram[0][0][0x10], 0xFF);
        assert_eq!(gram[0][1][0x10], 0x0F);
        assert_eq!(gram[0][2][0x10], 0xF0);
        assert_eq!(gram[0][3][0x10], 0xAA);

        // TCR read matches all 8 bits -> 0xFF
        assert_eq!(grcg.read_gram_u8(&gram, 0, 0, 0x10), 0xFF);

        // Change tile[1] (R) to 0x00 -> only lower 4 bits differ -> match upper 4 bits (0xF0)
        grcg.write_port(0x7C, 0x80);
        grcg.write_port(0x7E, 0xFF);
        grcg.write_port(0x7E, 0x00);
        grcg.write_port(0x7E, 0xF0);
        grcg.write_port(0x7E, 0xAA);
        assert_eq!(grcg.read_gram_u8(&gram, 0, 0, 0x10), 0xF0);

        // Switch to RMW mode, mask Plane E (bit3=1 -> 0xC8), tiles = [0x00, 0xFF, 0x00, 0x00]
        grcg.write_port(0x7C, 0xC8);
        grcg.write_port(0x7E, 0x00);
        grcg.write_port(0x7E, 0xFF);
        grcg.write_port(0x7E, 0x00);
        grcg.write_port(0x7E, 0x00);

        // RMW write with mask 0x0F: lower nibble updated from tiles, upper nibble preserved; Plane E untouched
        grcg.write_gram_u8(&mut gram, 0, 0, 0x10, 0x0F);
        assert_eq!(gram[0][0][0x10], 0xF0); // 0xFF -> upper kept, lower 0
        assert_eq!(gram[0][1][0x10], 0x0F); // 0x0F -> upper 0, lower F
        assert_eq!(gram[0][2][0x10], 0xF0); // 0xF0 -> upper F, lower 0
        assert_eq!(gram[0][3][0x10], 0xAA); // masked! untouched

        // RMW mode read returns normal plane data
        assert_eq!(grcg.read_gram_u8(&gram, 0, 0, 0x10), 0xF0);
        assert_eq!(grcg.read_gram_u8(&gram, 0, 3, 0x10), 0xAA);
    }
}
