// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 system control I/O (NMI, CPU control, DIPSW, NEC 0x0439/0x043D, ARTIC)
// and minimal RS-232C stub so ITF POST advances cleanly.
// Behavior referenced from NP2 (`io/nmiio.c`, `cpuio.c`, `dipsw.c`, `necio.c`, `artic.c`).

pub const PC98_DEFAULT_DIPSW: [u8; 3] = [0x3E, 0xE3, 0x7B];

#[derive(Debug, Default, Clone)]
pub struct Pc98Nmi {
    pub enabled: bool,
}

impl Pc98Nmi {
    pub const PC98_PORTS: &'static [u16] = &[0x50, 0x52];

    pub fn reset(&mut self) {
        self.enabled = false;
    }

    pub fn write(&mut self, portnum: u16, _value: u8) {
        match portnum & 0x02 {
            0x00 => self.enabled = false, // 0x50
            _ => self.enabled = true,     // 0x52
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Pc98CpuCtrl {
    pub a20_enabled: bool,
    reset_requested: bool,
    is_i286: bool,
}

impl Pc98CpuCtrl {
    pub const PC98_PORTS: &'static [u16] = &[0xF0, 0xF2, 0xF6];

    pub fn set_i286(&mut self, is_i286: bool) {
        self.is_i286 = is_i286;
    }

    pub fn reset(&mut self) {
        self.a20_enabled = false;
        self.reset_requested = false;
    }

    pub fn disable_a20(&mut self) {
        self.a20_enabled = false;
    }

    pub fn read(&self, portnum: u16, nmi_enabled: bool) -> u8 {
        match portnum {
            0xF0 => 0x00,
            // 0xF2: bit0=0 when A20 enabled (0xFE), bit0=1 when A20 masked (0xFF)
            0xF2 => 0xFFu8.wrapping_sub(u8::from(self.a20_enabled)),
            // 0xF6 (80286+): bit0=!a20_enabled, bit1=nmi_enabled (V30: unmapped 0xFF)
            0xF6 if self.is_i286 => u8::from(!self.a20_enabled) | (u8::from(nmi_enabled) << 1),
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, portnum: u16, value: u8) {
        match portnum {
            0xF0 => {
                // CPU-only reset + mask A20 (preserves RAM, itf_bank, and 0x35 SHUT0/SHUT1)
                self.a20_enabled = false;
                self.reset_requested = true;
            }
            0xF2 => {
                // Unmask A20 line (enable 24-bit addressing)
                self.a20_enabled = true;
            }
            0xF6 if self.is_i286 => match value {
                0x02 => self.a20_enabled = true,
                0x03 => self.a20_enabled = false,
                _ => {}
            },
            _ => {}
        }
    }

    pub fn take_reset_request(&mut self) -> bool {
        std::mem::take(&mut self.reset_requested)
    }
}

#[derive(Debug, Clone)]
pub struct Pc98DipSw {
    pub sw: [u8; 3],
    pub beep_vol: u8,
}

impl Pc98DipSw {
    pub fn new(sw: [u8; 3]) -> Self {
        Self { sw, beep_vol: 3 }
    }

    pub fn matches_port(portnum: u16) -> bool {
        (portnum & 0xF0FF) == 0x801E
    }

    pub fn read(&self, portnum: u16) -> u8 {
        match portnum & 0x0F00 {
            0x0400 => {
                let mut ret = self.sw[0] & 0xFC;
                if has_even_parity(ret) {
                    ret |= 0x01;
                }
                ret
            }
            0x0500 => {
                let mut ret = self.sw[1] & 0xEF;
                if has_even_parity(ret) {
                    ret |= 0x10;
                }
                ret
            }
            0x0600 => {
                let mut ret = self.sw[2] & 0x7F;
                if has_even_parity(ret) {
                    ret |= 0x80;
                }
                ret
            }
            0x0700 => {
                let mut ret = ((self.sw[1] & 0x10) << 1) | ((self.beep_vol & 0x03) << 2);
                if has_even_parity(ret) {
                    ret |= 0x80;
                }
                ret
            }
            0x0E00 => {
                let mut ret = (self.sw[2] & 0x80) >> 3;
                if has_even_parity(ret) {
                    ret |= 0x80;
                }
                ret
            }
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, portnum: u16, value: u8) {
        if has_even_parity(value) {
            return;
        }
        match portnum & 0x0F00 {
            0x0400 => {
                self.sw[0] = (self.sw[0] & !0xFC) | (value & 0xFC);
            }
            0x0500 => {
                self.sw[1] = (self.sw[1] & !0xEF) | (value & 0xEF);
            }
            0x0600 => {
                self.sw[2] = (self.sw[2] & !0x7F) | (value & 0x7F);
            }
            0x0700 => {
                let b4 = (value & 0x20) >> 1;
                self.sw[1] = (self.sw[1] & !0x10) | b4;
                self.beep_vol = (value >> 2) & 0x03;
            }
            0x0E00 => {
                let b7 = (value & 0x10) << 3;
                self.sw[2] = (self.sw[2] & !0x80) | b7;
            }
            _ => {}
        }
    }
}

impl Default for Pc98DipSw {
    fn default() -> Self {
        Self::new(PC98_DEFAULT_DIPSW)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pc98NecIoAction {
    pub itf_bank: Option<bool>,
    pub dma_1mb_boundary: Option<bool>,
    pub mem_hole_15m: Option<bool>,
    pub bank_80000: Option<u8>,
    pub bank_a0000: Option<u8>,
}

#[derive(Debug, Clone)]
pub struct Pc98NecIo {
    pub port0439: u8,
    pub port043b: u8,
    pub itf_bank: bool,
    pub bank_80000: u8,
    pub bank_a0000: u8,
    pub port0467: u8,
    initial_mem_hole_15m: bool,
}

impl Pc98NecIo {
    pub const PC98_PORTS: &'static [u16] = &[0x0439, 0x043B, 0x043D, 0x0461, 0x0463, 0x0467];

    pub fn new() -> Self {
        Self {
            port0439: 0xFF,
            port043b: 0x00,
            itf_bank: true,
            bank_80000: 0x08,
            bank_a0000: 0x0A,
            port0467: 0x00,
            initial_mem_hole_15m: false,
        }
    }

    pub fn set_initial_mem_hole_15m(&mut self, enabled: bool) {
        self.initial_mem_hole_15m = enabled;
        self.port043b = if enabled { 0x04 } else { 0x00 };
    }

    pub fn reset(&mut self) {
        self.port0439 = 0xFF;
        self.port043b = if self.initial_mem_hole_15m {
            0x04
        } else {
            0x00
        };
        self.itf_bank = true;
        self.bank_80000 = 0x08;
        self.bank_a0000 = 0x0A;
        self.port0467 = 0x00;
    }

    pub fn dma_1mb_boundary(&self) -> bool {
        (self.port0439 & 0x04) != 0
    }

    #[cfg(test)]
    #[inline]
    pub fn mem_hole_15m(&self) -> bool {
        (self.port043b & 0x04) != 0
    }

    pub fn read(&self, portnum: u16) -> u8 {
        match portnum {
            0x0439 => self.port0439,
            0x043B => self.port043b,
            0x0461 => self.bank_80000,
            0x0463 => self.bank_a0000,
            0x0467 => self.port0467,
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, portnum: u16, value: u8) -> Pc98NecIoAction {
        let mut action = Pc98NecIoAction::default();
        match portnum {
            0x0439 => {
                self.port0439 = value;
                action.dma_1mb_boundary = Some((value & 0x04) != 0);
            }
            0x043B => {
                self.port043b = value;
                action.mem_hole_15m = Some((value & 0x04) != 0);
            }
            0x043D => match value {
                0x10 => {
                    self.itf_bank = true;
                    action.itf_bank = Some(true);
                }
                0x12 => {
                    self.itf_bank = false;
                    action.itf_bank = Some(false);
                }
                _ => {}
            },
            0x0461 => {
                self.bank_80000 = value & 0xFE;
                action.bank_80000 = Some(self.bank_80000);
            }
            0x0463 => {
                self.bank_a0000 = value & 0xFE;
                action.bank_a0000 = Some(self.bank_a0000);
            }
            0x0467 => {
                self.port0467 = value;
            }
            _ => {}
        }
        action
    }
}

impl Default for Pc98NecIo {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Default, Clone)]
pub struct Pc98Artic;

impl Pc98Artic {
    pub const PC98_PORTS: &'static [u16] = &[0x5C, 0x5D, 0x5E, 0x5F];

    const ARTIC_HZ: f64 = 307_200.0;

    pub fn read(&self, portnum: u16, cpu_cycles: u64, cpu_freq: u64) -> u8 {
        let cnt = Self::counter(cpu_cycles, cpu_freq);
        match portnum {
            0x5C => cnt as u8,
            0x5D | 0x5E => (cnt >> 8) as u8,
            0x5F => (cnt >> 16) as u8,
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, _portnum: u16, _value: u8) {}

    fn counter(cpu_cycles: u64, cpu_freq: u64) -> u32 {
        if cpu_freq == 0 {
            return 0;
        }
        ((cpu_cycles as f64 * Self::ARTIC_HZ) / cpu_freq as f64) as u32
    }
}

/// Minimal RS-232C (8251A) I/O stub (`0x30`/`0x32`).
#[derive(Debug, Clone)]
pub struct Pc98P3Stubs {
    rs232c_status: u8,
}

impl Pc98P3Stubs {
    pub const RS232C_STUB_PORTS: &'static [u16] = &[0x30, 0x32];

    pub fn new() -> Self {
        Self {
            rs232c_status: 0x05, // TxRDY | TxE
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn rs232c_stat(&self) -> u8 {
        0xF0
    }

    pub fn read_rs232c(&self, portnum: u16) -> u8 {
        match portnum {
            0x30 => 0xFF,
            0x32 => self.rs232c_status,
            _ => 0xFF,
        }
    }

    pub fn write_rs232c(&mut self, _portnum: u16, _value: u8) {}
}

impl Default for Pc98P3Stubs {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Default, Clone)]
pub struct Pc98SystemIo {
    pub nmi: Pc98Nmi,
    pub cpu_ctrl: Pc98CpuCtrl,
    pub dipsw: Pc98DipSw,
    pub necio: Pc98NecIo,
    pub artic: Pc98Artic,
    pub stubs: Pc98P3Stubs,
}

impl Pc98SystemIo {
    pub fn new(dipsw: [u8; 3]) -> Self {
        Self {
            nmi: Pc98Nmi::default(),
            cpu_ctrl: Pc98CpuCtrl::default(),
            dipsw: Pc98DipSw::new(dipsw),
            necio: Pc98NecIo::new(),
            artic: Pc98Artic,
            stubs: Pc98P3Stubs::new(),
        }
    }

    pub fn reset(&mut self, dipsw: [u8; 3]) {
        self.nmi.reset();
        self.cpu_ctrl.reset();
        self.dipsw = Pc98DipSw::new(dipsw);
        self.necio.reset();
        self.stubs.reset();
    }
}

#[inline]
fn has_even_parity(v: u8) -> bool {
    (v.count_ones() & 1) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pc98_dipsw_parity_and_defaults() {
        let mut dip = Pc98DipSw::default();
        assert_eq!(dip.sw, [0x3E, 0xE3, 0x7B]);
        assert!(!has_even_parity(dip.read(0x841E)));
        assert!(!has_even_parity(dip.read(0x851E)));
        assert!(!has_even_parity(dip.read(0x861E)));

        dip.write(0x841E, 0x00);
        assert_eq!(dip.sw[0], 0x3E);
        dip.write(0x841E, 0x04);
        assert_eq!(dip.sw[0], (0x3E & 0x03) | 0x04);
    }

    #[test]
    fn pc98_necio_bank_switch_and_cpu_ctrl() {
        let mut nec = Pc98NecIo::new();
        assert!(nec.itf_bank);
        assert!(nec.dma_1mb_boundary());
        assert!(!nec.mem_hole_15m());
        assert_eq!(nec.write(0x043D, 0x12).itf_bank, Some(false));
        assert!(!nec.itf_bank);
        assert_eq!(nec.write(0x043D, 0x10).itf_bank, Some(true));
        assert!(nec.itf_bank);

        assert_eq!(nec.write(0x0439, 0xFB).dma_1mb_boundary, Some(false));
        assert!(!nec.dma_1mb_boundary());
        assert_eq!(nec.write(0x043B, 0x04).mem_hole_15m, Some(true));
        assert!(nec.mem_hole_15m());
        assert_eq!(nec.read(0x043B), 0x04);
        assert_eq!(nec.write(0x0461, 0x13).bank_80000, Some(0x12));
        assert_eq!(nec.read(0x0461), 0x12);
        assert_eq!(nec.write(0x0463, 0x14).bank_a0000, Some(0x14));
        assert_eq!(nec.read(0x0463), 0x14);

        let mut cpu = Pc98CpuCtrl::default();
        assert_eq!(cpu.read(0xF2, false), 0xFF);
        assert_eq!(cpu.read(0xF6, false), 0xFF); // V30 mode: 0xF6 unmapped
        cpu.set_i286(true);
        assert_eq!(cpu.read(0xF6, false), 0x01); // A20 OFF, NMI OFF
        assert_eq!(cpu.read(0xF6, true), 0x03); // A20 OFF, NMI ON
        cpu.write(0xF6, 0x02);
        assert_eq!(cpu.read(0xF6, false), 0x00); // A20 ON
        assert_eq!(cpu.read(0xF2, false), 0xFE);
        cpu.write(0xF6, 0x03);
        assert_eq!(cpu.read(0xF6, false), 0x01); // A20 OFF
        cpu.write(0xF2, 0x00);
        assert_eq!(cpu.read(0xF2, false), 0xFE);
        cpu.write(0xF0, 0x00);
        assert_eq!(cpu.read(0xF2, false), 0xFF);
        assert!(cpu.take_reset_request());
        assert!(!cpu.take_reset_request());
    }
}
