// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 Bus Mouse interface (uPD8255-based, ports 0x7FD9/0x7FDB/0x7FDD/0x7FDF,
// IRQ rate 0xBFDB, IRQ 13 = INT 15h).
// Ported to Rust and modified from NP2 (`io/mouseif.c`, `io/lsidef.h`).

// uPD8255 mode-control flag bits (NP2 `io/lsidef.h`)
const UPD8255_PORTCL: u8 = 0x01;
const UPD8255_PORTB: u8 = 0x02;
const UPD8255_PORTCH: u8 = 0x08;
const UPD8255_PORTA: u8 = 0x10;
const UPD8255_CTRL: u8 = 0x80;

/// Base interrupt frequency for port 0xBFDB (`timing` = 0..3, halved per step).
const IRQ_BASE_HZ: u32 = 120;

#[derive(Debug, Default, Clone, Copy)]
pub struct Pc98MouseAction {
    /// Raise IRQ 13 immediately (Port C bit4 mask 1->0 edge; NP2 `setportc`).
    pub raise_irq13: bool,
    /// New interrupt frequency in Hz (port 0xBFDB write).
    pub set_irq_hz: Option<u32>,
}

pub struct Pc98Mouse {
    porta: u8,
    portb: u8,
    portc: u8,
    mode: u8,
    lastc: u64,
    x: i16,
    y: i16,
    rx: i16,
    ry: i16,
    sx: i16,
    sy: i16,
    latch_x: i16,
    latch_y: i16,
    timing: u8,
    /// True while the recurring interrupt mechanism is active
    /// (NP2 `nevent_iswork(NEVENT_MOUSE)` equivalent).
    irq_armed: bool,
    /// bit7=left, bit6=middle, bit5=right, bit4=1 (active low buttons).
    btn: u8,
}

impl Pc98Mouse {
    pub const PC98_PORTS: &'static [u16] = &[0x7FD9, 0x7FDB, 0x7FDD];
    pub const PC98_CTRL_PORT: u16 = 0x7FDF; // 8255 control / BSR (write-only)
    pub const PC98_IRQRATE_PORT: u16 = 0xBFDB; // IRQ frequency (write-only)
    pub const IRQ_NUMBER: u8 = 13; // INT 15h (slave PIC ICW2 = 0x10)

    pub fn new() -> Pc98Mouse {
        Pc98Mouse {
            porta: 0x00,
            portb: 0x00,
            portc: 0xF0, // NP2 ver0.82: HC=1, mask=1 on reset
            mode: 0x93,
            lastc: 0,
            x: 0,
            y: 0,
            rx: 0,
            ry: 0,
            sx: 0,
            sy: 0,
            latch_x: -1,
            latch_y: -1,
            timing: 0,
            irq_armed: false,
            btn: 0xF0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Host mouse movement input (NP2 `mouseif_sync` per-frame equivalent).
    /// Adds back the undelivered remainder of the previous event, then takes
    /// the new movement as the amount to distribute over time.
    pub fn sync_event(&mut self, dx: i32, dy: i32, cycles: u64) {
        self.x = self.x.wrapping_add(self.rx);
        self.y = self.y.wrapping_add(self.ry);
        self.sx = dx.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        self.sy = dy.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        self.rx = self.sx;
        self.ry = self.sy;
        self.lastc = cycles;
    }

    /// Host mouse button input (`left = true` for the left button).
    pub fn button_event(&mut self, left: bool, pressed: bool) {
        if left {
            if pressed {
                self.btn &= 0x7F;
            } else {
                self.btn |= 0x80;
            }
        } else if pressed {
            self.btn &= 0xDF;
        } else {
            self.btn |= 0x20;
        }
    }

    /// Timing timer tick: raise IRQ 13 while the interrupt is not masked.
    /// Returns `true` when IRQ 13 must be raised.
    pub fn tick(&mut self) -> bool {
        if (self.portc & 0x10) == 0 {
            self.irq_armed = true;
            true
        } else {
            self.irq_armed = false;
            false
        }
    }

    pub fn interrupt_hz(&self) -> u32 {
        IRQ_BASE_HZ >> self.timing
    }

    pub fn read_port(&mut self, portnum: u16, cycles: u64, freq: u64, dipsw: &[u8; 3]) -> u8 {
        match portnum {
            0x7FD9 => self.read_port_a(cycles, freq),
            0x7FDB => self.read_port_b(),
            0x7FDD => self.read_port_c(dipsw),
            _ => 0xFF,
        }
    }

    pub fn write_port(
        &mut self,
        portnum: u16,
        value: u8,
        cycles: u64,
        freq: u64,
    ) -> Pc98MouseAction {
        let mut action = Pc98MouseAction::default();
        match portnum {
            0x7FD9 => self.porta = value,
            0x7FDB => self.portb = value,
            0x7FDD => {
                if self.set_port_c(value, cycles, freq) {
                    action.raise_irq13 = true;
                }
            }
            0x7FDF => {
                // NP2 `mouseif_o7fdf`: control word sets the mode register,
                // BSR (bit7=0) updates a single Port C bit. Note that NP2
                // calls setportc(0) in control-word mode; replicated here.
                let mut portc = 0u8;
                if (value & UPD8255_CTRL) != 0 {
                    self.mode = value;
                } else {
                    let sft = (value >> 1) & 7;
                    portc = self.portc & !(1 << sft) | ((value & 1) << sft);
                }
                if self.set_port_c(portc, cycles, freq) {
                    action.raise_irq13 = true;
                }
            }
            0xBFDB => {
                self.timing = value & 3;
                action.set_irq_hz = Some(self.interrupt_hz());
            }
            _ => {}
        }
        action
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "portA={:02X} portB={:02X} portC={:02X}(mask={}) mode={:02X} timing={} irq_armed={} btn={:02X} xy=({},{}) latch=({},{})",
            self.porta,
            self.portb,
            self.portc,
            (self.portc & 0x10) != 0,
            self.mode,
            self.timing,
            self.irq_armed,
            self.btn,
            self.x,
            self.y,
            self.latch_x,
            self.latch_y,
        )
    }

    // --- NP2 `setportc` ---
    fn set_port_c(&mut self, value: u8, cycles: u64, freq: u64) -> bool {
        let mut raise_irq = false;
        // HC (bit7) rising edge: latch and clear the accumulated displacement.
        if (value & 0x80) != 0 && (self.portc & 0x80) == 0 {
            self.calc_mousexy(cycles, freq);
            self.latch_x = self.x.clamp(-128, 127);
            self.latch_y = self.y.clamp(-128, 127);
            self.x = 0;
            self.y = 0;
        }
        // Interrupt mask (bit4) 1->0 edge: request IRQ 13 at once unless the
        // recurring interrupt is already armed (NP2 `nevent_iswork` gate).
        if ((value ^ self.portc) & 0x10) != 0 && (value & 0x10) == 0 && !self.irq_armed {
            raise_irq = true;
            self.irq_armed = true;
        }
        self.portc = value;
        raise_irq
    }

    // --- NP2 `calc_mousexy`: distribute the pending movement over elapsed
    // --- cycles so slow-polling games do not truncate large displacements.
    fn calc_mousexy(&mut self, cycles: u64, freq: u64) {
        let diff = cycles.saturating_sub(self.lastc);
        if diff < 2000 {
            return;
        }
        let diff_ms = (diff / 1000) as i64;
        let moveclock = (freq / 56400).max(1) as i64;

        let mut dx: i64 = self.sx as i64;
        if dx > 0 {
            dx = dx * diff_ms / moveclock;
            if dx > self.rx as i64 {
                dx = self.rx as i64;
            }
        } else if dx < 0 {
            dx = -dx;
            dx = dx * diff_ms / moveclock;
            dx = -dx;
            if dx < self.rx as i64 {
                dx = self.rx as i64;
            }
        }
        self.x = self.x.wrapping_add(dx as i16);
        self.rx = (self.rx as i64 - dx) as i16;

        let mut dy: i64 = self.sy as i64;
        if dy > 0 {
            dy = dy * diff_ms / moveclock;
            if dy > self.ry as i64 {
                dy = self.ry as i64;
            }
        } else if dy < 0 {
            dy = -dy;
            dy = dy * diff_ms / moveclock;
            dy = -dy;
            if dy < self.ry as i64 {
                dy = self.ry as i64;
            }
        }
        self.y = self.y.wrapping_add(dy as i16);
        self.ry = (self.ry as i64 - dy) as i16;

        self.lastc += (diff_ms as u64) * 1000;
    }

    // --- NP2 `mouseif_i7fd9` ---
    fn read_port_a(&mut self, cycles: u64, freq: u64) -> u8 {
        if (self.mode & UPD8255_PORTA) != 0 {
            self.calc_mousexy(cycles, freq);
            let mut ret = self.btn & 0xF0;
            ret |= 0x40; // NP2 "for shizuku": force middle button released
            let (x, y) = if (self.portc & 0x80) != 0 {
                (self.latch_x, self.latch_y)
            } else {
                (self.x, self.y)
            };
            let v: i16 = if (self.portc & 0x40) != 0 { y } else { x };
            if (self.portc & 0x20) == 0 {
                ret |= (v & 0x0F) as u8;
            } else {
                ret |= ((v >> 4) & 0x0F) as u8;
            }
            ret
        } else {
            self.porta
        }
    }

    // --- NP2 `mouseif_i7fdb` ---
    fn read_port_b(&self) -> u8 {
        if (self.mode & UPD8255_PORTB) != 0 {
            0x40
        } else {
            self.portb
        }
    }

    // --- NP2 `mouseif_i7fdd` ---
    fn read_port_c(&self, dipsw: &[u8; 3]) -> u8 {
        let mut ret = self.portc;
        if (self.mode & UPD8255_PORTCH) != 0 {
            ret &= 0x1F;
        }
        if (self.mode & UPD8255_PORTCL) != 0 {
            ret &= 0xF0;
            ret |= 0x08;
            ret |= (dipsw[2] >> 5) & 0x04;
            ret |= ((!dipsw[0]) >> 4) & 0x03;
        }
        ret
    }
}

impl Default for Pc98Mouse {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREQ: u64 = 10_000_000;

    #[test]
    fn hc_rising_edge_latches_clamps_and_clears() {
        let mut m = Pc98Mouse::new();
        m.write_port(0x7FDD, 0x00, 1_000_000, FREQ); // HC=0
        m.sync_event(300, -300, 1_000_000);
        let action = m.write_port(0x7FDD, 0x80, 1_100_000, FREQ); // HC rising edge
        assert!(!action.raise_irq13);

        // Latched x = 127 (clamped), lower nibble select (bit5=0).
        let pa = m.read_port(0x7FD9, 1_200_000, FREQ, &[0xFF, 0x05, 0x00]);
        assert_eq!(pa & 0x0F, 127 & 0x0F);
        // Upper nibble select (bit5=1), still HC=1 so the latch is stable.
        m.write_port(0x7FDD, 0xA0, 1_200_000, FREQ);
        let pa = m.read_port(0x7FD9, 1_200_000, FREQ, &[0xFF, 0x05, 0x00]);
        assert_eq!(pa & 0x0F, (127 >> 4) & 0x0F);
        // Y select (bit6=1) + upper nibble: -128 -> (0xFF80 >> 4) & 0x0F = 8.
        m.write_port(0x7FDD, 0xE0, 1_200_000, FREQ);
        let pa = m.read_port(0x7FD9, 1_200_000, FREQ, &[0xFF, 0x05, 0x00]);
        assert_eq!(pa & 0x0F, 0x08);
    }

    #[test]
    fn irq13_on_unmask_edge_and_tick_while_unmasked() {
        let mut m = Pc98Mouse::new();
        // Mask on (bit4=1): ticks are silent.
        m.write_port(0x7FDD, 0x10, 1_000, FREQ);
        assert!(!m.tick());
        // Unmask via BSR (bit4 1->0) -> immediate IRQ 13.
        let action = m.write_port(0x7FDF, 0x08, 2_000, FREQ);
        assert!(action.raise_irq13);
        assert!(m.tick());
        // Repeated unmask (no edge) -> no extra IRQ.
        let action = m.write_port(0x7FDF, 0x08, 3_000, FREQ);
        assert!(!action.raise_irq13);
        // Mask again, then unmask directly on Port C.
        m.write_port(0x7FDD, 0x10, 4_000, FREQ);
        assert!(!m.tick());
        let action = m.write_port(0x7FDD, 0x00, 5_000, FREQ);
        assert!(action.raise_irq13);
    }

    #[test]
    fn irqrate_port_sets_frequency() {
        let mut m = Pc98Mouse::new();
        assert_eq!(m.interrupt_hz(), 120);
        let action = m.write_port(0xBFDB, 2, 0, FREQ);
        assert_eq!(action.set_irq_hz, Some(30));
        assert_eq!(m.interrupt_hz(), 30);
        let action = m.write_port(0xBFDB, 0x83, 0, FREQ);
        assert_eq!(action.set_irq_hz, Some(15));
        assert_eq!(m.interrupt_hz(), 15);
    }

    #[test]
    fn buttons_active_low_in_upper_nibble() {
        let mut m = Pc98Mouse::new();
        let dipsw = [0xFF, 0x05, 0x00];
        let pa = m.read_port(0x7FD9, 1_000_000, FREQ, &dipsw);
        assert_eq!(pa & 0xF0, 0xF0);
        m.button_event(true, true); // left press
        m.button_event(false, true); // right press
        let pa = m.read_port(0x7FD9, 1_000_000, FREQ, &dipsw);
        assert_eq!(pa & 0xF0, 0x50);
        m.button_event(true, false);
        m.button_event(false, false);
        let pa = m.read_port(0x7FD9, 1_000_000, FREQ, &dipsw);
        assert_eq!(pa & 0xF0, 0xF0);
    }

    #[test]
    fn port_c_reports_dipsw_in_low_nibble_when_input_mode() {
        let mut m = Pc98Mouse::new(); // mode 0x93: PORTCL input, PORTCH output
        m.write_port(0x7FDD, 0x00, 0, FREQ);
        let pc = m.read_port(0x7FDD, 0, FREQ, &[0xFF, 0x05, 0x80]);
        // (0x00 & 0xF0) | 0x08 | ((0x80 >> 5) & 0x04) | ((!0xFF >> 4) & 0x03)
        assert_eq!(pc, 0x0C);
    }
}
