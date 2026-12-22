// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/chipset/i8259.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).
// PC-98 dual 8259A cascade wiring referenced from NP2 (`io/pic.c`).

use crate::machine::snapshot::{PicSnapshot, PicUnitSnapshot};

#[derive(Debug, Default)]
struct Pic8259A {
    imr: u8,
    irr: u8,
    isr: u8,
    /// Physical IRQ input line states (bit i == 1 while line i is asserted).
    irq_line: u8,
    icw_step: u8,
    icw: [u8; 5usize],
    int_offset: u8,
    read_mode: u8,
    priority_base: u8,
    special_mask_mode: bool,
    poll_mode: bool,
}

impl Pic8259A {
    fn snapshot(&self) -> PicUnitSnapshot {
        PicUnitSnapshot {
            imr: self.imr,
            irr: self.irr,
            isr: self.isr,
            irq_line: self.irq_line,
            icw: self.icw,
            icw_step: self.icw_step,
            int_offset: self.int_offset,
            read_mode: self.read_mode,
            priority_base: self.priority_base,
            special_mask_mode: u8::from(self.special_mask_mode),
            poll_mode: u8::from(self.poll_mode),
            _pad: 0,
        }
    }

    fn reset_common(&mut self) {
        self.imr = 0;
        self.irr = 0;
        self.isr = 0;
        self.irq_line = 0;
        self.icw = [0; 5];
        self.int_offset = 8;
        self.icw_step = 5;
        self.read_mode = 0;
        self.priority_base = 0;
        self.special_mask_mode = false;
        self.poll_mode = false;
    }

    #[inline]
    fn is_level_triggered(&self) -> bool {
        (self.icw[1] & 0x08) != 0
    }

    #[inline]
    fn is_sfnm(&self) -> bool {
        (self.icw[4] & 0x10) != 0
    }

    #[inline]
    fn sync_level_irr(&mut self) {
        if self.is_level_triggered() {
            self.irr |= self.irq_line;
        }
    }

    fn init_pc98_master(&mut self) {
        self.reset_common();
        // NP2 def_master: ICW1=0x11, ICW2=0x08, ICW3=0x80 (slave on IR7), ICW4=0x1D (SFNM+8086)
        self.icw = [0, 0x11, 0x08, 0x80, 0x1D];
        self.int_offset = 0x08;
        self.imr = 0x7D;
    }

    fn init_pc98_slave(&mut self) {
        self.reset_common();
        // NP2 def_slave: ICW1=0x11, ICW2=0x10, ICW3=0x07 (cascade ID=7), ICW4=0x09
        self.icw = [0, 0x11, 0x10, 0x07, 0x09];
        self.int_offset = 0x10;
        self.imr = 0x71;
    }

    fn highest_pending_irq(&self) -> Option<u8> {
        let pending = self.irr & !self.imr;
        if pending == 0 {
            return None;
        }
        for offset in 0..8u8 {
            let irq = (self.priority_base + offset) & 7;
            let bit = 1u8 << irq;
            if (self.isr & bit) != 0 {
                if self.special_mask_mode {
                    continue;
                } else {
                    return None;
                }
            }
            if (pending & bit) != 0 {
                return Some(irq);
            }
        }
        None
    }

    fn highest_in_service_irq(&self) -> Option<u8> {
        if self.isr == 0 {
            return None;
        }
        for offset in 0..8u8 {
            let irq = (self.priority_base + offset) & 7;
            if (self.isr & (1u8 << irq)) != 0 {
                return Some(irq);
            }
        }
        None
    }

    #[cfg(test)]
    fn is_in_service(&self, irqnum: u8) -> bool {
        irqnum < 8 && (self.isr >> irqnum) & 1 != 0
    }

    fn write_reg(&mut self, is_data: bool, value: u8) {
        if !is_data {
            if (value & 0x10) != 0 {
                // ICW1
                self.imr = 0x00;
                self.irr = 0x00;
                self.isr = 0x00;
                self.icw[1] = value;
                self.icw[4] = 0x00;
                self.icw_step = 2;
                self.read_mode = 0;
                self.priority_base = 0;
                self.special_mask_mode = false;
                self.poll_mode = false;
                self.sync_level_irr();
            } else if (value & 0x08) == 0 {
                // OCW2
                match value & 0xE0 {
                    0x20 => {
                        if let Some(highest) = self.highest_in_service_irq() {
                            self.isr &= !(1 << highest);
                        }
                    }
                    0x60 => {
                        self.isr &= !(1 << (value & 0x07));
                    }
                    0xA0 => {
                        if let Some(highest) = self.highest_in_service_irq() {
                            self.isr &= !(1 << highest);
                            self.priority_base = (highest + 1) & 7;
                        }
                    }
                    0xC0 => {
                        self.priority_base = ((value & 0x07) + 1) & 7;
                    }
                    0xE0 => {
                        let lvl = value & 0x07;
                        self.isr &= !(1 << lvl);
                        self.priority_base = (lvl + 1) & 7;
                    }
                    _ => {}
                }
                self.sync_level_irr();
            } else {
                // OCW3
                if (value & 0x04) != 0 {
                    self.poll_mode = true;
                }
                if (value & 0x40) != 0 {
                    self.special_mask_mode = (value & 0x20) != 0;
                }
                if (value & 0x02) != 0 {
                    self.read_mode = value & 1;
                }
            }
            return;
        }
        match self.icw_step {
            2 => {
                self.icw[2] = value;
                self.int_offset = value & 0xF8;
                if (self.icw[1] & 0x02) != 0 {
                    self.icw_step = if (self.icw[1] & 0x01) != 0 { 4 } else { 5 };
                } else {
                    self.icw_step = 3;
                }
            }
            3 => {
                self.icw[3] = value;
                self.icw_step = if (self.icw[1] & 0x01) != 0 { 4 } else { 5 };
            }
            4 => {
                self.icw[4] = value;
                self.icw_step = 5;
            }
            5 => {
                self.imr = value;
            }
            _ => {}
        }
    }

    fn read_reg(&mut self, is_data: bool) -> u8 {
        if !is_data {
            if self.poll_mode {
                self.poll_mode = false;
                if let Some(irq) = self.highest_pending_irq() {
                    let bit = 1u8 << irq;
                    self.irr &= !bit;
                    if (self.icw[4] & 0x02) == 0 {
                        self.isr |= bit;
                    }
                    return 0x80 | irq;
                }
                return 0x00;
            }
            if self.read_mode == 0 {
                self.irr
            } else {
                self.isr
            }
        } else {
            self.imr
        }
    }
}

#[derive(Debug, Default)]
pub struct DualPic8259 {
    master: Pic8259A,
    slave: Pic8259A,
    irq_raised: [u64; 16],
    irq_delivered: [u64; 16],
}

impl DualPic8259 {
    pub const PC98_PORTS: &'static [u16] = &[0x00, 0x02, 0x08, 0x0A];

    pub fn new() -> Self {
        let mut pic = Self::default();
        pic.init();
        pic
    }

    pub fn init(&mut self) {
        self.master.init_pc98_master();
        self.slave.init_pc98_slave();
        self.irq_raised = [0; 16];
        self.irq_delivered = [0; 16];
    }

    /// Asserts `irqnum` (edge pulse compatible: always latches IRR even if already high).
    pub fn doirq(&mut self, irqnum: u8) {
        if (irqnum as usize) < 16 {
            self.irq_raised[irqnum as usize] += 1;
        }
        if irqnum < 8 {
            let bit = 1u8 << irqnum;
            self.master.irq_line |= bit;
            self.master.irr |= bit;
        } else if irqnum < 16 {
            let bit = 1u8 << (irqnum - 8);
            self.slave.irq_line |= bit;
            self.slave.irr |= bit;
        }
    }

    /// Drives the physical IRQ input line level.
    /// In edge-triggered mode (`LTIM=0`), only a 0->1 transition latches IRR.
    /// In level-triggered mode (`LTIM=1`), IRR stays latched while `high == true`.
    #[allow(dead_code)]
    pub fn set_irq_line(&mut self, irqnum: u8, high: bool) {
        let pic = if irqnum < 8 {
            &mut self.master
        } else if irqnum < 16 {
            &mut self.slave
        } else {
            return;
        };
        let bit = 1u8 << (irqnum & 7);
        let was_high = (pic.irq_line & bit) != 0;
        if high {
            pic.irq_line |= bit;
            if !was_high || pic.is_level_triggered() {
                pic.irr |= bit;
                self.irq_raised[irqnum as usize] += 1;
            }
        } else {
            pic.irq_line &= !bit;
            if pic.is_level_triggered() {
                pic.irr &= !bit;
            }
        }
    }

    pub fn clear_irq(&mut self, irqnum: u8) {
        if irqnum < 8 {
            let bit = 1u8 << irqnum;
            self.master.irq_line &= !bit;
            self.master.irr &= !bit;
        } else if irqnum < 16 {
            let bit = 1u8 << (irqnum - 8);
            self.slave.irq_line &= !bit;
            self.slave.irr &= !bit;
        }
    }

    #[cfg(test)]
    pub fn is_in_service(&self, irqnum: u8) -> bool {
        if irqnum < 8 {
            self.master.is_in_service(irqnum)
        } else if irqnum < 16 {
            self.slave.is_in_service(irqnum - 8)
        } else {
            false
        }
    }

    pub fn write(&mut self, portnum: u16, value: u8) {
        let is_slave = (portnum & 0x08) != 0;
        let is_data = (portnum & 0x02) != 0;
        if is_slave {
            self.slave.write_reg(is_data, value);
        } else {
            self.master.write_reg(is_data, value);
        }
    }

    pub fn read(&mut self, portnum: u16) -> u8 {
        let is_slave = (portnum & 0x08) != 0;
        let is_data = (portnum & 0x02) != 0;
        if is_slave {
            self.slave.read_reg(is_data)
        } else {
            self.master.read_reg(is_data)
        }
    }

    /// Returns `(irq_num, vector)` for the highest-priority pending interrupt, updating ISR/IRR.
    pub fn nextintr_with_irq(&mut self) -> Option<(u8, u8)> {
        self.master.sync_level_irr();
        self.slave.sync_level_irr();

        let sir = self.slave.irr & !self.slave.imr;
        let slave_irq_line = self.slave.icw[3] & 7;
        let slave_bit = 1u8 << slave_irq_line;

        let mut mir = self.master.irr;
        if sir != 0 {
            mir |= slave_bit;
        }
        mir &= !self.master.imr;
        if mir == 0 {
            return None;
        }

        let master_cand = if self.master.special_mask_mode {
            mir
        } else {
            mir | self.master.isr
        };

        let mut m_num = self.master.priority_base & 7;
        for _ in 0..8 {
            let bit = 1u8 << m_num;
            if (master_cand & bit) != 0 {
                if (self.master.icw[3] & bit) != 0 {
                    if (self.master.isr & bit) != 0
                        && !self.master.is_sfnm()
                        && !self.master.special_mask_mode
                    {
                        return None;
                    }
                    if sir == 0 {
                        if self.master.special_mask_mode {
                            m_num = (m_num + 1) & 7;
                            continue;
                        }
                        return None;
                    }
                    let slave_cand = if self.slave.special_mask_mode {
                        sir
                    } else {
                        sir | self.slave.isr
                    };
                    let mut s_num = self.slave.priority_base & 7;
                    for _ in 0..8 {
                        let s_bit = 1u8 << s_num;
                        if (slave_cand & s_bit) != 0 {
                            if (self.slave.isr & s_bit) != 0 {
                                if self.slave.special_mask_mode {
                                    s_num = (s_num + 1) & 7;
                                    continue;
                                }
                                return None;
                            }
                            if (self.master.icw[4] & 0x02) == 0 {
                                self.master.isr |= slave_bit;
                            }
                            self.master.irr &= !slave_bit;
                            if (self.slave.icw[4] & 0x02) == 0 {
                                self.slave.isr |= s_bit;
                            }
                            if !self.slave.is_level_triggered() {
                                self.slave.irr &= !s_bit;
                            }
                            let irq = 8 + s_num;
                            self.irq_delivered[irq as usize] += 1;
                            return Some((irq, self.slave.int_offset.wrapping_add(s_num)));
                        }
                        s_num = (s_num + 1) & 7;
                    }
                    if self.master.special_mask_mode {
                        m_num = (m_num + 1) & 7;
                        continue;
                    }
                    return None;
                }
                if (self.master.isr & bit) != 0 {
                    if self.master.special_mask_mode {
                        m_num = (m_num + 1) & 7;
                        continue;
                    }
                    return None;
                }
                if (self.master.icw[4] & 0x02) == 0 {
                    self.master.isr |= bit;
                }
                if !self.master.is_level_triggered() {
                    self.master.irr &= !bit;
                }
                self.irq_delivered[m_num as usize] += 1;
                return Some((m_num, self.master.int_offset.wrapping_add(m_num)));
            }
            m_num = (m_num + 1) & 7;
        }
        None
    }

    pub fn nextintr(&mut self) -> Option<u8> {
        self.nextintr_with_irq().map(|(_, vec)| vec)
    }

    pub fn irq_counts(&self) -> ([u64; 16], [u64; 16]) {
        (self.irq_raised, self.irq_delivered)
    }

    pub fn snapshot(&self) -> PicSnapshot {
        PicSnapshot {
            master: self.master.snapshot(),
            slave: self.slave.snapshot(),
            irq_raised: self.irq_raised,
            irq_delivered: self.irq_delivered,
        }
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "Master(IMR={:02X} IRR={:02X} ISR={:02X} prio={} smm={} vec={:02X}) \
             Slave(IMR={:02X} IRR={:02X} ISR={:02X} prio={} smm={} vec={:02X})",
            self.master.imr,
            self.master.irr,
            self.master.isr,
            self.master.priority_base,
            self.master.special_mask_mode,
            self.master.int_offset,
            self.slave.imr,
            self.slave.irr,
            self.slave.isr,
            self.slave.priority_base,
            self.slave.special_mask_mode,
            self.slave.int_offset,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pc98_dual_pic_master_and_slave_cascade() {
        let mut pic = DualPic8259::new();
        pic.write(0x00, 0x11); // Master ICW1 (cascade, ICW4 needed)
        pic.write(0x02, 0x08); // Master ICW2 (INT 08h-0Fh)
        pic.write(0x02, 0x80); // Master ICW3 (slave on IR7)
        pic.write(0x02, 0x1D); // Master ICW4
        pic.write(0x02, 0x00); // Master IMR: unmask all

        pic.write(0x08, 0x11); // Slave ICW1
        pic.write(0x0A, 0x10); // Slave ICW2 (INT 10h-17h)
        pic.write(0x0A, 0x07); // Slave ICW3 (cascade ID = 7)
        pic.write(0x0A, 0x09); // Slave ICW4
        pic.write(0x0A, 0x00); // Slave IMR: unmask all

        pic.doirq(0);
        assert_eq!(pic.nextintr(), Some(0x08));
        pic.doirq(1);
        assert_eq!(pic.nextintr(), None);
        pic.write(0x00, 0x20);
        assert_eq!(pic.nextintr(), Some(0x09));
        pic.write(0x00, 0x20);

        pic.doirq(11);
        assert_eq!(pic.nextintr(), Some(0x13));
        assert!(pic.is_in_service(7));
        assert!(pic.is_in_service(11));

        pic.write(0x08, 0x20);
        pic.write(0x00, 0x20);
        pic.doirq(12); // Sound IRQ12 -> INT 14h
        assert_eq!(pic.nextintr(), Some(0x14));
    }

    #[test]
    fn pc98_dual_pic_master_ir7_mask_blocks_slave() {
        let mut pic = DualPic8259::new();
        pic.write(0x02, 0x80);
        pic.write(0x0A, 0x00);
        pic.doirq(11);
        assert_eq!(pic.nextintr(), None);
        pic.write(0x02, 0x00);
        assert_eq!(pic.nextintr(), Some(0x13));
    }

    #[test]
    fn pc98_dual_pic_sfnm_allows_higher_slave_nesting_and_non_sfnm_blocks() {
        // 1. Default PC-98 Master ICW4 = 0x1D (SFNM=1):
        let mut pic = DualPic8259::new();
        pic.write(0x02, 0x00); // unmask master
        pic.write(0x0A, 0x00); // unmask slave

        // Deliver lower-priority slave IRQ 12 (Sound86 -> INT 14h)
        pic.doirq(12);
        assert_eq!(pic.nextintr(), Some(0x14));
        assert!(pic.is_in_service(7));
        assert!(pic.is_in_service(12));

        // While IRQ 12 is in service, higher-priority slave IRQ 9 (SASI/IDE -> INT 11h) MUST nest!
        pic.doirq(9);
        assert_eq!(pic.nextintr(), Some(0x11));
        assert!(pic.is_in_service(9));

        // Lower-priority slave IRQ 13 (Mouse) while IRQ 9 & 12 are in service MUST NOT nest.
        pic.doirq(13);
        assert_eq!(pic.nextintr(), None);

        // Slave EOI for IRQ 9 -> IRQ 12 still in service on slave, so IRQ 13 still blocked.
        pic.write(0x08, 0x20);
        assert!(!pic.is_in_service(9));
        assert!(pic.is_in_service(12));
        assert_eq!(pic.nextintr(), None);

        // Slave EOI for IRQ 12 -> slave ISR empty -> Master EOI -> IRQ 13 now delivered.
        pic.write(0x08, 0x20);
        pic.write(0x00, 0x20);
        assert_eq!(pic.nextintr(), Some(0x15));

        // 2. Re-init Master with ICW4 = 0x0D (SFNM=0): slave nesting MUST be blocked.
        pic.write(0x00, 0x11);
        pic.write(0x02, 0x08);
        pic.write(0x02, 0x80);
        pic.write(0x02, 0x0D); // SFNM=0
        pic.write(0x02, 0x00);
        pic.write(0x0A, 0x00);

        pic.doirq(12);
        assert_eq!(pic.nextintr(), Some(0x14));
        pic.doirq(9);
        assert_eq!(pic.nextintr(), None, "SFNM=0 must block nested slave IRQ");
    }

    #[test]
    fn pc98_pic_level_vs_edge_trigger_mode() {
        let mut pic = DualPic8259::new();
        // Configure Master with LTIM=1 (ICW1 = 0x19: level-triggered)
        pic.write(0x00, 0x19);
        pic.write(0x02, 0x08);
        pic.write(0x02, 0x80);
        pic.write(0x02, 0x1D);
        pic.write(0x02, 0x00);

        // Assert IRQ 3 line high
        pic.set_irq_line(3, true);
        assert_eq!(pic.nextintr(), Some(0x0B));
        // EOI while line is STILL high -> level trigger must re-deliver IRQ 3!
        pic.write(0x00, 0x20);
        assert_eq!(pic.nextintr(), Some(0x0B));

        // Lower IRQ 3 line before EOI -> must NOT re-deliver
        pic.set_irq_line(3, false);
        pic.write(0x00, 0x20);
        assert_eq!(pic.nextintr(), None);
    }
}
