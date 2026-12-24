// SPDX-License-Identifier: GPL-2.0-or-later

use super::DataBus;
use crate::{
    machine::{
        modules::disk::{
            hdd::{HddError, MAX_HDD_SECTOR_SIZE},
            sasi::SASI_DMACH,
        },
        observer::{BusEvent, DmaDirection, DmaTransferEvent, OBS_DMA},
    },
    types::{PC98_FDC_INT_DELAY_CYCLES, PC98_SASI_INT_DELAY_CYCLES},
};

impl DataBus {
    /// Executes SASI `INT 1Bh` BIOS call trapped from `DEFAULT_SASI_BIOS_ROM` (`0x07EF`).
    /// Stack layout at `SS:BP` matches PC-98 BIOS `INT 1Bh` (`bios_ux.rom` 0xFF282 / NP2 `B1BREG`).
    pub fn exec_pc98_sasi_bios(&mut self, ss: u16, bp: u16) {
        let stack_addr = |off: u16| ((ss as u32) << 4) + (bp.wrapping_add(off) as u32);
        let ax = self.read16(stack_addr(0x00));
        let bx = self.read16(stack_addr(0x02));
        let cx = self.read16(stack_addr(0x04));
        let dx = self.read16(stack_addr(0x06));
        let caller_bp = self.read16(stack_addr(0x08));
        let es = self.read16(stack_addr(0x0A));
        let mut flags_lo = self.read8(stack_addr(0x16));

        let al = ax as u8;
        let ah = (ax >> 8) as u8;
        let cmd = ah & 0x0F;

        let ret: u8 = if cmd == 0x03 {
            // SASI 3: Initialize — update MEMW_DISK_EQUIP (0x055C..0x055D) and unmask Slave IRQ 9.
            let mut equip = self.read16(0x0055C);
            equip = (equip & 0xF0FF) | self.cbus.sasi_mut().bios_disk_equip_bits();
            self.write16(0x0055C, equip);
            if self.cbus.sasi_mut().has_any_drive() {
                let slave_imr = self.pic_pc98.read(0x0A);
                self.pic_pc98.write(0x0A, slave_imr & !0x02);
            }
            0x00
        } else {
            let unit = (al & 0x0F) as usize;
            match self.cbus.sasi_mut().drive_geometry(unit) {
                None => 0x60,
                Some(geom) => {
                    let sec_size = geom.sector_size as usize;
                    let calc_pos = || -> std::result::Result<u32, u8> {
                        let dl = dx as u8;
                        let dh = (dx >> 8) as u8;
                        if (al & 0x80) != 0 {
                            if dl >= geom.sectors || dh >= geom.surfaces || cx >= geom.cylinders {
                                return Err(0xD0);
                            }
                            let pos = (((cx as u32) * (geom.surfaces as u32)) + (dh as u32))
                                * (geom.sectors as u32)
                                + (dl as u32);
                            Ok(pos)
                        } else {
                            // Full 24-bit LBA (DL:CX) for >40MB drives; standard SASI fits in 21 bits.
                            let pos = ((dl as u32) << 16) | (cx as u32);
                            if pos >= geom.total_sectors {
                                return Err(0xD0);
                            }
                            Ok(pos)
                        }
                    };

                    match cmd {
                        0x01 | 0x07 | 0x0E | 0x0F => 0x00,
                        0x04 => {
                            // Sense: AH=84h (New Sense) returns BX=sector_size, CX=cylinders, DH=surfaces, DL=sectors.
                            if (ah & 0x80) != 0 {
                                self.write16(stack_addr(0x02), geom.sector_size);
                                self.write16(stack_addr(0x04), geom.cylinders);
                                self.write16(
                                    stack_addr(0x06),
                                    ((geom.surfaces as u16) << 8) | (geom.sectors as u16),
                                );
                            }
                            geom.sasi_media_type.map(|m| m & 0x07).unwrap_or(0x0F)
                        }
                        0x05 => match calc_pos() {
                            Err(e) => e,
                            Ok(mut pos) => {
                                let mut remain = if bx == 0 { 0x1_0000usize } else { bx as usize };
                                let mut addr = ((es as u32) << 4) + (caller_bp as u32);
                                let mut status = 0x00u8;
                                let mut work = [0u8; MAX_HDD_SECTOR_SIZE];
                                while remain > 0 {
                                    let r = remain.min(sec_size);
                                    if r < sec_size {
                                        let _ = self.cbus.sasi_mut().read_sector_direct(
                                            unit,
                                            pos,
                                            &mut work[..sec_size],
                                        );
                                    }
                                    for slot in work.iter_mut().take(r) {
                                        *slot = self.read8(addr);
                                        addr = addr.wrapping_add(1);
                                    }
                                    match self.cbus.sasi_mut().write_sector_direct(
                                        unit,
                                        pos,
                                        &work[..sec_size],
                                    ) {
                                        Ok(()) => {
                                            remain -= r;
                                            pos = pos.wrapping_add(1);
                                        }
                                        Err(HddError::WriteProtected) => {
                                            status = 0x70;
                                            break;
                                        }
                                        Err(HddError::OutOfRange) => {
                                            status = 0x40;
                                            break;
                                        }
                                        Err(HddError::NotReady) => {
                                            status = 0x60;
                                            break;
                                        }
                                        Err(HddError::IoError) => {
                                            status = 0xD0;
                                            break;
                                        }
                                    }
                                }
                                status
                            }
                        },
                        0x06 => match calc_pos() {
                            Err(e) => e,
                            Ok(mut pos) => {
                                let mut remain = if bx == 0 { 0x1_0000usize } else { bx as usize };
                                let mut addr = ((es as u32) << 4) + (caller_bp as u32);
                                let mut status = 0x00u8;
                                let mut work = [0u8; MAX_HDD_SECTOR_SIZE];
                                while remain > 0 {
                                    let r = remain.min(sec_size);
                                    match self.cbus.sasi_mut().read_sector_direct(
                                        unit,
                                        pos,
                                        &mut work[..sec_size],
                                    ) {
                                        Ok(()) => {
                                            for &b in work.iter().take(r) {
                                                self.write8(addr, b);
                                                addr = addr.wrapping_add(1);
                                            }
                                            remain -= r;
                                            pos = pos.wrapping_add(1);
                                        }
                                        Err(HddError::OutOfRange) => {
                                            status = 0x40;
                                            break;
                                        }
                                        Err(HddError::NotReady) => {
                                            status = 0x60;
                                            break;
                                        }
                                        Err(_) => {
                                            status = 0xD0;
                                            break;
                                        }
                                    }
                                }
                                status
                            }
                        },
                        0x0D => {
                            if (ah & 0x80) != 0 {
                                0xD0
                            } else if (dx as u8) != 0 {
                                0x30
                            } else {
                                match calc_pos() {
                                    Err(e) => e,
                                    Ok(pos) => {
                                        match self.cbus.sasi_mut().format_track_direct(unit, pos) {
                                            Ok(()) => 0x00,
                                            Err(HddError::WriteProtected) => 0x70,
                                            Err(HddError::OutOfRange) => 0x40,
                                            Err(HddError::NotReady) => 0x60,
                                            Err(HddError::IoError) => 0xD0,
                                        }
                                    }
                                }
                            }
                        }
                        _ => 0x40,
                    }
                }
            }
        };

        let new_ax = (ax & 0x00FF) | ((ret as u16) << 8);
        self.write16(stack_addr(0x00), new_ax);
        if ret >= 0x20 {
            flags_lo |= 0x01;
        } else {
            flags_lo &= !0x01;
        }
        self.write8(stack_addr(0x16), flags_lo);
    }

    pub(super) fn sync_pc98_fdc_dreq_and_irq(&mut self) {
        let ch = self.pc98_fdc.active_dma_channel();
        let other = if ch == 2 { 3 } else { 2 };
        self.i8237.set_dreq(other, false);
        self.i8237.set_dreq(ch, self.pc98_fdc.dma_ready());

        if self.pc98_fdc.take_irq_schedule().is_some() {
            if let Some(id) = self.pc98_fdc_timer_id {
                self.timing.schedule_after(id, PC98_FDC_INT_DELAY_CYCLES);
            }
        }
    }

    pub(super) fn pump_pc98_fdc_dma(&mut self) {
        self.sync_pc98_fdc_dreq_and_irq();
        let ch = self.pc98_fdc.active_dma_channel();
        let mut transferred = 0usize;
        while self.pc98_fdc.dma_ready() && self.i8237.can_transfer(ch) && transferred < 0x1_0000 {
            let mode = self.i8237.channel_mode(ch) & 0x0C;
            let (addr, is_tc) = self.i8237.next_address(ch);
            if is_tc {
                self.pc98_fdc.set_tc();
            }
            let (byte_val, dir) = match mode {
                0x00 => (self.pc98_fdc.dma_read_byte(), DmaDirection::Verify),
                0x04 => {
                    let byte = self.pc98_fdc.dma_read_byte();
                    self.write_dma_u8(addr, byte);
                    (byte, DmaDirection::WriteToMemory)
                }
                _ => {
                    let byte = self.read_dma_u8(addr);
                    self.pc98_fdc.dma_write_byte(byte);
                    (byte, DmaDirection::ReadFromMemory)
                }
            };
            if (self.observe_mask & OBS_DMA) != 0 {
                self.observed_events.push(BusEvent::Dma(DmaTransferEvent {
                    ch,
                    phys_addr24: addr & 0xFF_FFFF,
                    byte_val,
                    dir,
                    is_tc,
                }));
            }
            transferred += 1;
        }
        if transferred > 0 {
            let hold = (transferred as u64).saturating_mul(self.dma_cycles_per_byte());
            self.pending_bus_cycles = self.pending_bus_cycles.saturating_add(hold);
        }
        self.sync_pc98_fdc_dreq_and_irq();
    }

    pub(super) fn sync_pc98_sasi_dreq_and_irq(&mut self) {
        self.i8237
            .set_dreq(SASI_DMACH, self.cbus.sasi().dma_ready());
        if self.cbus.sasi_mut().take_irq_schedule() {
            if let Some(id) = self.pc98_sasi_timer_id {
                self.timing.schedule_after(id, PC98_SASI_INT_DELAY_CYCLES);
            }
        }
    }

    pub(super) fn pump_pc98_sasi_dma(&mut self) {
        self.sync_pc98_sasi_dreq_and_irq();
        let mut transferred = 0usize;
        while self.cbus.sasi().dma_ready()
            && self.i8237.can_transfer(SASI_DMACH)
            && transferred < 0x1_0000
        {
            let mode = self.i8237.channel_mode(SASI_DMACH) & 0x0C;
            let (addr, is_tc) = self.i8237.next_address(SASI_DMACH);
            let (byte_val, dir) = match mode {
                0x00 => (self.cbus.sasi_mut().dma_read_byte(), DmaDirection::Verify),
                0x04 => {
                    let byte = self.cbus.sasi_mut().dma_read_byte();
                    self.write_dma_u8(addr, byte);
                    (byte, DmaDirection::WriteToMemory)
                }
                _ => {
                    let byte = self.read_dma_u8(addr);
                    self.cbus.sasi_mut().dma_write_byte(byte);
                    (byte, DmaDirection::ReadFromMemory)
                }
            };
            if (self.observe_mask & OBS_DMA) != 0 {
                self.observed_events.push(BusEvent::Dma(DmaTransferEvent {
                    ch: SASI_DMACH,
                    phys_addr24: addr & 0xFF_FFFF,
                    byte_val,
                    dir,
                    is_tc,
                }));
            }
            transferred += 1;
        }
        if transferred > 0 {
            let hold = (transferred as u64).saturating_mul(self.dma_cycles_per_byte());
            self.pending_bus_cycles = self.pending_bus_cycles.saturating_add(hold);
        }
        self.sync_pc98_sasi_dreq_and_irq();
    }

    /// Bus-hold CPU cycles per DMA byte transferred (~0.8us = 4-5 DMAC clocks, min 4 cycles).
    #[inline]
    fn dma_cycles_per_byte(&self) -> u64 {
        if !self.io_wait_enabled {
            return 0;
        }
        self.wait_cycles_for_ns(800, 4)
    }

    fn read_dma_u8(&mut self, addr24: u32) -> u8 {
        match self.mem_map.read_phys(addr24) {
            Ok((value, is_vram)) => {
                if is_vram {
                    let addr = addr24 & 0x0F_FFFF;
                    if (0xA4000..0xA5000).contains(&addr) {
                        return self.pc98_video.read_cg_window(addr24);
                    }
                    return self.pc98_video.read_gram_u8(addr24);
                }
                value
            }
            Err(_) => 0xFF,
        }
    }

    fn write_dma_u8(&mut self, addr24: u32, value: u8) {
        if let Ok(true) = self.mem_map.write_phys(addr24, value) {
            let addr = addr24 & 0x0F_FFFF;
            if (0xA4000..0xA5000).contains(&addr) {
                self.pc98_video.write_cg_window(addr24, value);
            } else {
                self.pc98_video.write_gram_u8(addr24, value);
            }
        }
    }
}
