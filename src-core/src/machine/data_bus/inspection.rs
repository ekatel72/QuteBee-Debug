// SPDX-License-Identifier: GPL-2.0-or-later

use super::DataBus;
use crate::machine::{
    modules::video::pc98_grcg::PC98_GRAM_PLANE_SIZE,
    snapshot::{
        CbusSnapshot, DmacSnapshot, GdcSnapshot, PicSnapshot, PitSnapshot, PpiSnapshot,
        SysIoSnapshot,
    },
};

impl DataBus {
    pub fn pic_irq_counts(&self) -> ([u64; 16], [u64; 16]) {
        self.pic_pc98.irq_counts()
    }

    /// Side-effect-free physical 24-bit single-byte read (bypasses A20 mask, GRCG/EGC, and observer hooks).
    pub fn peek_phys_u8(&self, addr24: u32) -> u8 {
        match self.mem_map.read_phys(addr24) {
            Ok((value, false)) => value,
            Ok((_, true)) => {
                let addr = addr24 & 0x0F_FFFF;
                if (0xA4000..0xA5000).contains(&addr) {
                    self.pc98_video.read_cg_window(addr24)
                } else {
                    self.pc98_video.peek_gram_u8(addr24)
                }
            }
            Err(_) => 0xFF,
        }
    }

    /// Side-effect-free physical 24-bit memory read into `dst`.
    pub fn peek_phys(&self, addr24: u32, dst: &mut [u8]) {
        for (i, slot) in dst.iter_mut().enumerate() {
            *slot = self.peek_phys_u8(addr24.wrapping_add(i as u32) & 0xFF_FFFF);
        }
    }

    /// Side-effect-free physical 24-bit memory write from `src`.
    /// Writes conventional RAM, TVRAM, extended RAM, and G-RAM without triggering observer or EGC/GRCG hooks.
    pub fn poke_phys(&mut self, addr24: u32, src: &[u8]) {
        for (i, &byte) in src.iter().enumerate() {
            let addr = addr24.wrapping_add(i as u32) & 0xFF_FFFF;
            if let Ok(true) = self.mem_map.poke_phys_u8(addr, byte) {
                let lo = addr & 0x0F_FFFF;
                if (0xA4000..0xA5000).contains(&lo) {
                    self.pc98_video.write_cg_window(addr, byte);
                } else {
                    self.pc98_video.poke_gram_u8(addr, byte);
                }
            }
        }
    }

    /// Side-effect-free real-mode `seg:off` read (wraps offset within 64KB segment, respects A20 via `peek_u8`).
    pub fn peek_seg_off(&self, seg: u16, off: u16, dst: &mut [u8]) {
        let base = Self::segment_base(seg);
        for (i, slot) in dst.iter_mut().enumerate() {
            let cur_off = off.wrapping_add(i as u16);
            *slot = self.peek_u8(base.wrapping_add(cur_off as u32));
        }
    }

    /// Side-effect-free real-mode `seg:off` write (wraps offset within 64KB segment, respects A20).
    pub fn poke_seg_off(&mut self, seg: u16, off: u16, src: &[u8]) {
        let base = Self::segment_base(seg);
        for (i, &byte) in src.iter().enumerate() {
            let cur_off = off.wrapping_add(i as u16);
            let phys = self
                .mem_map
                .resolve_addr24(base.wrapping_add(cur_off as u32));
            self.poke_phys(phys, &[byte]);
        }
    }

    pub fn peek_u8(&self, addr32: u32) -> u8 {
        let phys = self.mem_map.resolve_addr24(addr32);
        self.peek_phys_u8(phys)
    }

    pub fn peek_segment_u8(&self, seg: u16, off: u16) -> u8 {
        self.peek_u8(Self::segment_base(seg) + off as u32)
    }

    pub fn peek_segment_u16(&self, seg: u16, off: u16) -> u16 {
        let lo = self.peek_segment_u8(seg, off) as u16;
        let hi = self.peek_segment_u8(seg, off.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    /// Side-effect-free copy of the 16KB PC-9801 TVRAM (`0xA0000..=0xA3FFF`).
    pub fn read_tvram(&self) -> [u8; 0x4000] {
        let mut out = [0u8; 0x4000];
        out.copy_from_slice(self.mem_map.pc98_tvram());
        out
    }

    /// Side-effect-free copy of a 32KB G-RAM plane (`bank`: 0..2, `plane`: 0=B, 1=R, 2=G, 3=E).
    pub fn read_gram_plane(&self, bank: usize, plane: usize) -> Option<[u8; PC98_GRAM_PLANE_SIZE]> {
        self.pc98_video.read_gram_plane(bank, plane).copied()
    }

    /// Extracts visible PC-9801 text screen rows as UTF-8 strings without side effects.
    pub fn read_text_screen_lines(&self, include_when_display_off: bool) -> Vec<String> {
        self.pc98_video
            .read_text_screen_lines(self.mem_map.pc98_tvram(), include_when_display_off)
    }

    /// Extracts the visible PC-9801 text screen as a `\n`-joined UTF-8 string without side effects.
    pub fn read_text_screen_utf8(&self) -> String {
        self.pc98_video
            .read_text_screen_utf8(self.mem_map.pc98_tvram())
    }

    pub fn palette_raw(&self) -> (bool, [u8; 4], [[u8; 3]; 16]) {
        (
            self.pc98_video.gdc.analog_16color(),
            self.pc98_video.gdc.palette.degpal,
            self.pc98_video.gdc.palette.anapal_grb,
        )
    }

    pub fn pic_snapshot(&self) -> PicSnapshot {
        self.pic_pc98.snapshot()
    }

    pub fn pit_snapshot(&self) -> PitSnapshot {
        self.pit8253.snapshot()
    }

    pub fn dmac_snapshot(&self) -> DmacSnapshot {
        self.i8237.snapshot()
    }

    pub fn ppi_snapshot(&self) -> PpiSnapshot {
        PpiSnapshot {
            sys_port_c: self.sysport_pc98.port_c(),
            beep_muted: u8::from(self.sysport_pc98.beep_muted()),
            printer_data_latch: self.printer_pc98.data_latch(),
            printer_port_c: self.printer_pc98.port_c(),
            printer_is_8mhz: u8::from(self.printer_pc98.is_8mhz()),
            printer_is_v30: u8::from(self.printer_pc98.is_v30()),
            _pad: 0,
        }
    }

    pub fn sys_io_snapshot(&self) -> SysIoSnapshot {
        SysIoSnapshot {
            dipsw: self.pc98_sys.dipsw.sw,
            beep_vol: self.pc98_sys.dipsw.beep_vol,
            memsw: self.mem_map.read_memsw(),
            nmi_enabled: u8::from(self.pc98_sys.nmi.enabled),
            a20_enabled: u8::from(self.mem_map.a20_enabled()),
            itf_bank: u8::from(self.mem_map.is_itf_bank()),
            mem_hole_15m: u8::from(self.mem_map.mem_hole_15m()),
            bank_80000: self.mem_map.bank_80000(),
            bank_a0000: self.mem_map.bank_a0000(),
            port0439: self.pc98_sys.necio.port0439,
            port043b: self.pc98_sys.necio.port043b,
            port0467: self.pc98_sys.necio.port0467,
            ext_mem_128k_blocks: self.mem_map.effective_ext_mem_128k_blocks(),
            msw_accessable: u8::from(self.mem_map.msw_accessable()),
            _pad: 0,
            ext_mem_kb: self.mem_map.ext_ram_kb(),
        }
    }

    pub fn gdc_snapshot(&self) -> GdcSnapshot {
        self.pc98_video
            .snapshot(self.timing.cycles(), self.timing.freq())
    }

    pub fn cbus_snapshot(&self) -> CbusSnapshot {
        self.cbus.snapshot(&self.mem_map)
    }

    pub fn debug_devices_summary(&self) -> String {
        format!(
            "  PIC     : {}\n  GDC     : {}\n  FDC     : {}\n  DMAC    : {}\n  PIT     : {}\n  KBD     : {}\n  Mouse   : {}\n  Sound86 : enabled={} {}\n  MPU98II : enabled={} {}\n  C-Bus   : {}\n  ITF/A20 : itf_bank={} a20={}",
            self.pic_pc98.debug_summary(),
            self.pc98_video.gdc.debug_summary(),
            self.pc98_fdc.debug_summary(),
            self.i8237.debug_summary(),
            self.pit8253.debug_summary(),
            self.pc98_kbd.debug_summary(),
            self.pc98_mouse.debug_summary(),
            self.cbus.sound86_enabled(),
            self.cbus.sound86().debug_summary(),
            self.cbus.mpu98ii_enabled(),
            self.cbus.mpu98ii().debug_summary(),
            self.cbus.debug_summary(&self.mem_map),
            self.mem_map.is_itf_bank(),
            self.pc98_sys.cpu_ctrl.a20_enabled,
        )
    }
}

#[cfg(debug_assertions)]
#[allow(unused)]
impl DataBus {
    pub fn dump_memory(&self) -> &[u8] {
        self.mem_map.dump_memory()
    }
}
