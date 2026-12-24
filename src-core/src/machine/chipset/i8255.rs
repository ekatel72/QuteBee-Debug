// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 8255A System Port (0x31-0x37) and Printer Port (0x40-0x46).
// Behavior referenced from NP2 (`io/sysport.c`, `io/printif.c`).

#[derive(Debug, Clone)]
pub struct Pc98SysPort8255 {
    port_c: u8,
}

impl Pc98SysPort8255 {
    pub const PC98_PORTS: &'static [u16] = &[0x31, 0x33, 0x35, 0x37];

    pub fn new() -> Self {
        Self { port_c: 0xF9 }
    }

    pub fn reset(&mut self) {
        self.port_c = 0xF9;
    }

    pub fn beep_muted(&self) -> bool {
        (self.port_c & 0x08) != 0
    }

    #[inline]
    pub fn port_c(&self) -> u8 {
        self.port_c
    }

    pub fn read_port(&self, portnum: u16, dipsw: &[u8; 3], rtc_cdat: u8, rs232c_stat: u8) -> u8 {
        match (portnum >> 1) & 3 {
            // 0x31: Port A (DIPSW2)
            0 => dipsw[1],
            // 0x33: Port B (bit0=RTC CDAT, bit3=DIPSW1-1反転, bit4-7=RS-232C)
            1 => {
                let sw1_b0_inv = ((!dipsw[0]) & 0x01) << 3;
                sw1_b0_inv | (rs232c_stat & 0xF0) | (rtc_cdat & 0x01)
            }
            // 0x35: Port C
            2 => self.port_c,
            _ => 0xFF,
        }
    }

    pub fn write_port(&mut self, portnum: u16, value: u8) {
        match (portnum >> 1) & 3 {
            // 0x35: Port C direct write
            2 => {
                self.port_c = value;
            }
            // 0x37: Control Word
            3 if (value & 0x80) == 0 => {
                let bit = 1u8 << ((value >> 1) & 0x07);
                if (value & 0x01) != 0 {
                    self.port_c |= bit;
                } else {
                    self.port_c &= !bit;
                }
            }
            _ => {}
        }
    }
}

impl Default for Pc98SysPort8255 {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct Pc98Printer8255 {
    data_latch: u8,
    port_c: u8,
    is_8mhz: bool,
    is_v30: bool,
}

impl Pc98Printer8255 {
    pub const PC98_PORTS: &'static [u16] = &[0x40, 0x42, 0x44, 0x46];

    pub fn new() -> Self {
        Self {
            data_latch: 0,
            port_c: 0,
            is_8mhz: false, // V30 10MHz (5/10MHz)
            is_v30: true,   // NEC V30
        }
    }

    pub fn reset(&mut self) {
        self.data_latch = 0;
        self.port_c = 0;
    }

    pub fn set_v30(&mut self, is_v30: bool) {
        self.is_v30 = is_v30;
    }

    pub fn set_8mhz(&mut self, is_8mhz: bool) {
        self.is_8mhz = is_8mhz;
    }

    #[inline]
    pub fn data_latch(&self) -> u8 {
        self.data_latch
    }

    #[inline]
    pub fn port_c(&self) -> u8 {
        self.port_c
    }

    #[inline]
    pub fn is_v30(&self) -> bool {
        self.is_v30
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_8mhz(&self) -> bool {
        self.is_8mhz
    }

    pub fn read_port(&self, portnum: u16, dipsw: &[u8; 3]) -> u8 {
        match (portnum >> 1) & 3 {
            // 0x40: Port A
            0 => self.data_latch,
            // 0x42: Port B  — NP2 `prt_i42`
            1 => {
                let mut ret = 0x84u8;
                if self.is_8mhz {
                    ret |= 0x20;
                }
                if (dipsw[0] & 0x04) != 0 {
                    ret |= 0x10;
                }
                if (dipsw[0] & 0x80) != 0 {
                    ret |= 0x08;
                }
                if self.is_v30 {
                    ret |= 0x02;
                }
                ret
            }
            // 0x44: Port C
            2 => self.port_c,
            _ => 0xFF,
        }
    }

    pub fn write_port(&mut self, portnum: u16, value: u8) {
        match (portnum >> 1) & 3 {
            0 => self.data_latch = value,
            2 => self.port_c = value,
            3 if (value & 0x80) == 0 => {
                let bit = 1u8 << ((value >> 1) & 0x07);
                if (value & 0x01) != 0 {
                    self.port_c |= bit;
                } else {
                    self.port_c &= !bit;
                }
            }
            _ => {}
        }
    }
}

impl Default for Pc98Printer8255 {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod pc98_tests {
    use super::*;

    #[test]
    fn pc98_sysport_reset_bsr_and_reads() {
        let mut sys = Pc98SysPort8255::new();
        let dipsw = [0x3E, 0xE3, 0x7B];

        assert_eq!(sys.read_port(0x31, &dipsw, 0, 0xF0), 0xE3);
        assert_eq!(sys.read_port(0x35, &dipsw, 0, 0xF0), 0xF9);
        assert!(sys.beep_muted());

        assert_eq!(sys.read_port(0x33, &dipsw, 1, 0xF0), 0xF9);
        assert_eq!(sys.read_port(0x33, &dipsw, 0, 0xF0), 0xF8);

        sys.write_port(0x37, 0x06);
        assert!(!sys.beep_muted());
        sys.write_port(0x37, 0x0A);
        assert_eq!(sys.read_port(0x35, &dipsw, 0, 0xF0), 0xD1);
    }

    #[test]
    fn pc98_printer_port42_reflects_8mhz_clock_flag() {
        let mut prt = Pc98Printer8255::new();
        let dipsw = [0x3E, 0xE3, 0x7B];
        assert_eq!(prt.read_port(0x42, &dipsw) & 0x20, 0x00);
        prt.set_8mhz(true);
        assert_eq!(prt.read_port(0x42, &dipsw) & 0x20, 0x20);
        assert_eq!(prt.read_port(0x42, &dipsw), 0xB6);
    }
}
