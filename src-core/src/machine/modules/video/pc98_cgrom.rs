// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 CG-ROM / CG Window (0xA4000-0xA4FFF) and font.rom loader.
// Unified 0x84000 font layout and I/O behavior referenced from NP2
// (`font/font.c`, `font/fontv98.c`, `io/cgrom.c`, `mem/memtram.c`).

use crate::types::PC98_FONT_ROM_SIZE;

pub const FONTROM_SIZE: usize = 0x84000;
const BLANK_OFFSET: usize = 0x7FFF0;

pub struct Pc98CgRom {
    fontrom: Box<[u8; FONTROM_SIZE]>,
    code: u16,
    line: u8,
    lr: usize, // 0x000 = left half (port 0xA5 bit5=1), 0x800 = right half (bit5=0)
    window_low: usize,
    window_high: usize,
    writable: bool,
    ank16_mode: bool, // mode_ff1 bit3: true=8x16, false=8x8
}

impl Pc98CgRom {
    pub const PC98_PORTS: &'static [u16] = &[0xA1, 0xA3, 0xA5, 0xA9];

    pub fn new() -> Self {
        let fontrom: Box<[u8; FONTROM_SIZE]> = vec![0u8; FONTROM_SIZE]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        let mut cg = Self {
            fontrom,
            code: 0,
            line: 0,
            lr: 0,
            window_low: BLANK_OFFSET,
            window_high: BLANK_OFFSET,
            writable: false,
            ank16_mode: true,
        };
        cg.init_semi_graphics();
        cg.update_window();
        cg
    }

    pub fn reset_regs(&mut self) {
        self.code = 0;
        self.line = 0;
        self.lr = 0;
        self.ank16_mode = true;
        self.update_window();
    }

    pub fn set_ank16_mode(&mut self, ank16: bool) {
        if self.ank16_mode != ank16 {
            self.ank16_mode = ank16;
            self.update_window();
        }
    }

    pub fn load_v98_font(&mut self, data: &[u8]) {
        assert_eq!(
            data.len(),
            PC98_FONT_ROM_SIZE,
            "font.rom must be {} bytes (0x46800)",
            PC98_FONT_ROM_SIZE
        );

        self.fontrom.fill(0);
        self.init_semi_graphics();

        for i in 0..256 {
            let src = &data[i * 8..i * 8 + 8];
            let dst = 0x82000 + i * 16;
            self.fontrom[dst..dst + 8].copy_from_slice(src);
        }

        self.fontrom[0x80000..0x81000].copy_from_slice(&data[0x0800..0x1800]);

        self.copy_v98_kanji_range(data, 0x01, 0x30);
        self.copy_v98_kanji_range(data, 0x30, 0x56);
        self.copy_v98_kanji_range(data, 0x58, 0x5D);

        self.update_window();
    }

    #[inline]
    pub fn fontrom(&self) -> &[u8; FONTROM_SIZE] {
        &self.fontrom
    }

    #[inline]
    pub fn font_byte(&self, offset: usize) -> u8 {
        self.fontrom.get(offset).copied().unwrap_or(0)
    }

    pub fn write_port(&mut self, portnum: u16, value: u8) {
        match portnum {
            0xA1 => {
                self.code = ((value as u16) << 8) | (self.code & 0x00FF);
                self.update_window();
            }
            0xA3 => {
                self.code = (self.code & 0xFF00) | (value as u16);
                self.update_window();
            }
            0xA5 => {
                self.line = value & 0x1F;
                self.lr = (((!value) & 0x20) as usize) << 6;
                self.update_window();
            }
            0xA9 if (self.code & 0x007E) == 0x0056 => {
                let off = (((self.code & 0x7F7F) as usize) << 4)
                    + self.lr
                    + ((self.line & 0x0F) as usize);
                if off < FONTROM_SIZE {
                    self.fontrom[off] = value;
                }
            }
            _ => {}
        }
    }

    pub fn read_port(&self, portnum: u16) -> u8 {
        if portnum != 0xA9 {
            return 0xFF;
        }
        let code_lo = (self.code & 0x00FF) as usize;
        if (0x09..0x0C).contains(&code_lo) {
            if self.lr == 0 {
                let off = (((self.code & 0x7F7F) as usize) << 4) + ((self.line & 0x0F) as usize);
                return self.font_byte(off);
            }
            return 0;
        }
        if (self.code & 0xFF00) != 0 {
            let off =
                (((self.code & 0x7F7F) as usize) << 4) + self.lr + ((self.line & 0x0F) as usize);
            return self.font_byte(off);
        }
        if (self.line & 0x10) == 0 {
            let off = 0x80000 + ((self.code as usize) << 4) + (self.line as usize);
            return self.font_byte(off);
        }
        0
    }

    pub fn read_window(&self, addr32: u32) -> u8 {
        let row = ((addr32 >> 1) & 0x0F) as usize;
        if (addr32 & 1) != 0 {
            self.font_byte(self.window_high + row)
        } else {
            self.font_byte(self.window_low + row)
        }
    }

    pub fn write_window(&mut self, addr32: u32, value: u8) {
        if (addr32 & 1) != 0 && self.writable {
            let row = ((addr32 >> 1) & 0x0F) as usize;
            let off = self.window_high + row;
            if off < FONTROM_SIZE {
                self.fontrom[off] = value;
            }
        }
    }

    fn copy_v98_kanji_range(&mut self, src: &[u8], from_ku: usize, to_ku: usize) {
        for i in from_ku..to_ku {
            let mut p = 0x1800 + (0x60 * 32 * (i - 1));
            let mut q = 0x20000 + (i << 4);
            for _j in 0x20..0x80 {
                for k in 0..16 {
                    self.fontrom[q + k] = src[p + k];
                    self.fontrom[q + 0x800 + k] = src[p + 16 + k];
                }
                p += 32;
                q += 0x1000;
            }
        }
    }

    fn init_semi_graphics(&mut self) {
        let mut p = 0x81000usize; // 8x16 semi-graphics
        let mut q = 0x82000usize; // 8x8 semi-graphics (+8..+16)
        for i in 0..256usize {
            q += 8;
            for j in 0..4usize {
                let mut byte = 0u8;
                if (i & (0x01 << j)) != 0 {
                    byte |= 0xF0;
                }
                if (i & (0x10 << j)) != 0 {
                    byte |= 0x0F;
                }
                self.fontrom[p..p + 4].fill(byte);
                p += 4;
                self.fontrom[q..q + 2].fill(byte);
                q += 2;
            }
        }
        self.fontrom[0x81000 + (0xF2 * 16)] = 0;
        self.fontrom[0x81000 + (0xF2 * 16) + 1] = 0;
        self.fontrom[0x82000 + (0xF2 * 16) + 8] = 0;
    }

    fn update_window(&mut self) {
        self.writable = false;
        let mut low = BLANK_OFFSET;

        let high = if (self.code & 0xFF00) == 0 {
            // ANK
            let mut h = 0x80000 + ((self.code as usize) << 4);
            if !self.ank16_mode {
                h += 0x2000;
            }
            h
        } else {
            let code_lo = (self.code & 0x007F) as usize;
            let mut h = ((self.code & 0x7F7F) as usize) << 4;
            if (0x56..0x58).contains(&code_lo) {
                self.writable = true;
                h += self.lr;
            } else if (0x09..0x0C).contains(&code_lo) {
                if self.lr != 0 {
                    h = low;
                }
            } else if (0x0C..0x10).contains(&code_lo) || (0x58..0x60).contains(&code_lo) {
                h += self.lr;
            } else {
                low = h;
                h += 0x800;
            }
            h
        };

        self.window_low = low;
        self.window_high = high;
    }
}

impl Default for Pc98CgRom {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cgrom_ank_kanji_gaiji_ports_and_window() {
        let mut raw = vec![0u8; PC98_FONT_ROM_SIZE];
        // ANK 'A' (0x41) row 3 = 0x18
        raw[0x0800 + 0x41 * 16 + 3] = 0x18;
        // Kanji i=0x10, j=0x21 (JIS 0x3021 '亜') row 1: left=0x3F, right=0xFE
        let kanji_off = 0x1800 + (0x60 * 32 * (0x10 - 1)) + 32;
        raw[kanji_off + 1] = 0x3F;
        raw[kanji_off + 16 + 1] = 0xFE;

        let mut cg = Pc98CgRom::new();
        cg.load_v98_font(&raw);

        cg.write_port(0xA1, 0x00);
        cg.write_port(0xA3, 0x41);
        cg.write_port(0xA5, 0x03);
        assert_eq!(cg.read_port(0xA9), 0x18);
        assert_eq!(cg.read_window(0xA4000 + 3 * 2 + 1), 0x18);

        cg.write_port(0xA1, 0x21);
        cg.write_port(0xA3, 0x10);
        cg.write_port(0xA5, 0x21); // bit5=1 (left), row=1
        assert_eq!(cg.read_port(0xA9), 0x3F);
        cg.write_port(0xA5, 0x01); // bit5=0 (right), row=1
        assert_eq!(cg.read_port(0xA9), 0xFE);
        assert_eq!(cg.read_window(0xA4000 + 2), 0x3F);
        assert_eq!(cg.read_window(0xA4000 + 2 + 1), 0xFE);

        cg.write_port(0xA1, 0x21);
        cg.write_port(0xA3, 0x56);
        cg.write_port(0xA5, 0x20);
        cg.write_window(0xA4000 + 5 * 2 + 1, 0xAA);
        assert_eq!(cg.read_window(0xA4000 + 5 * 2 + 1), 0xAA);
        cg.write_port(0xA5, 0x25);
        assert_eq!(cg.read_port(0xA9), 0xAA);
    }
}
