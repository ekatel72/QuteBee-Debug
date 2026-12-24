// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 CRTC (uPD52611) register emulation (ports 0x70-0x7A).
// Behavior referenced from NP2 (`io/crtc.c`).

#[derive(Debug, Clone)]
pub struct Pc98Crtc {
    pub pl: u8,  // 0x70: Plain Line
    pub bl: u8,  // 0x72: Bottom Line
    pub cl: u8,  // 0x74: Character Line
    pub ssl: u8, // 0x76: Smooth Scroll Line
    pub sur: u8, // 0x78: Scroll Upper Region
    pub sdr: u8, // 0x7A: Scroll Down Region
}

impl Pc98Crtc {
    pub const PC98_PORTS: &'static [u16] = &[0x70, 0x72, 0x74, 0x76, 0x78, 0x7A];

    pub fn new() -> Self {
        let mut crtc = Self {
            pl: 0,
            bl: 0x0F,
            cl: 0x10,
            ssl: 0,
            sur: 0,
            sdr: 0,
        };
        crtc.reset(false);
        crtc
    }

    pub fn reset(&mut self, is_15khz: bool) {
        self.pl = 0;
        self.ssl = 0;
        self.sur = 0;
        self.sdr = 0;
        if is_15khz {
            self.bl = 0x07;
            self.cl = 0x08;
        } else {
            self.bl = 0x0F;
            self.cl = 0x10;
        }
    }

    pub fn write_port(&mut self, portnum: u16, value: u8) {
        let v = value & 0x1F;
        match (portnum & 0x0E) >> 1 {
            0 => self.pl = v,
            1 => self.bl = v,
            2 => self.cl = v,
            3 => self.ssl = v,
            4 => self.sur = v,
            5 => self.sdr = v,
            _ => {}
        }
    }
}

impl Default for Pc98Crtc {
    fn default() -> Self {
        Self::new()
    }
}
