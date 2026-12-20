// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/cpu/cpu.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).

use super::{
    cpu_state::{
        Cpu, TimingType, REG_AH, REG_AL, REG_AX, REG_BH, REG_BL, REG_BP, REG_BX, REG_CH, REG_CL,
        REG_CS, REG_CX, REG_DH, REG_DI, REG_DL, REG_DX, REG_SI, REG_SP, REG_SS, REP_C, REP_E,
        REP_NC, REP_NE, REP_NONE,
    },
    i286_types::{CpuFault, CpuModel, RepResumeState},
};
use crate::machine::data_bus::DataBus;

pub const BYTE_REG_TABLE: [u8; 8] = [
    REG_AL as u8,
    REG_CL as u8,
    REG_DL as u8,
    REG_BL as u8,
    REG_AH as u8,
    REG_CH as u8,
    REG_DH as u8,
    REG_BH as u8,
];

const PARITY: [u8; 0x100] = [
    1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0,
    0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1,
    0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1,
    1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0,
    0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1,
    1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0,
    1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0,
    0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1,
];

impl Cpu {
    pub(crate) fn mod_reg_rm(&mut self, data_bus: &mut DataBus) {
        let addr_byte = self.fetch_code_u8(data_bus);
        if self.faulted {
            return;
        }
        self.mode = addr_byte >> 6;
        self.reg = (addr_byte >> 3) & 7;
        self.rm = addr_byte & 7;
        match self.mode {
            0 => {
                if self.rm == 6 {
                    self.disp_16 = self.fetch_code_u16(data_bus);
                }
                if ((self.rm == 2) || (self.rm == 3)) && !self.seg_override {
                    self.set_use_seg_id(REG_SS);
                }
            }
            1 => {
                let d8 = self.fetch_code_u8(data_bus);
                self.disp_16 = Self::sign_ext(d8) as u16;
                if ((self.rm == 2) || (self.rm == 3) || (self.rm == 6)) && !self.seg_override {
                    self.set_use_seg_id(REG_SS);
                }
            }
            2 => {
                self.disp_16 = self.fetch_code_u16(data_bus);
                if ((self.rm == 2) || (self.rm == 3) || (self.rm == 6)) && !self.seg_override {
                    self.set_use_seg_id(REG_SS);
                }
            }
            _ => {
                self.disp_16 = 0;
            }
        }
    }

    pub(crate) fn int_call(&mut self, data_bus: &mut DataBus, int_num: u8) {
        if self.cpu_model == CpuModel::I286 {
            self.deliver_hardware_int(data_bus, int_num, false);
            return;
        }
        self.add_cycles_type(TimingType::Exception);
        let flags = self.build_flags_word();
        let cs_old = self.seg_regs(REG_CS);
        let ip_old = self.ip();
        self.push(data_bus, flags);
        self.push(data_bus, cs_old);
        self.push(data_bus, ip_old);
        let addr = (int_num as u16).wrapping_mul(4).wrapping_add(2);
        let cs = data_bus.read_segment_u16(0, addr);
        self.set_seg_regs(REG_CS, cs);
        let ip = data_bus.read_segment_u16(0, (int_num as u16).wrapping_mul(4));
        self.set_ip(ip);
        self.set_ifl(0);
        self.set_tf(0);
        self.md = 1; // V30: interrupt always enters Native V30 mode
    }

    pub(crate) fn push(&mut self, data_bus: &mut DataBus, push_val: u16) {
        if self.faulted {
            return;
        }
        let new_sp = self.regs[REG_SP].wrapping_sub(2);
        if self.cpu_model == CpuModel::V30 {
            self.regs[REG_SP] = new_sp;
            self.mem_write16(data_bus, REG_SS, new_sp, push_val);
            return;
        }
        self.mem_write16(data_bus, REG_SS, new_sp, push_val);
        if !self.faulted {
            self.regs[REG_SP] = new_sp;
        }
    }

    pub(crate) fn pop(&mut self, data_bus: &mut DataBus) -> u16 {
        if self.faulted {
            return 0;
        }
        let sp = self.regs[REG_SP];
        if self.cpu_model == CpuModel::V30 {
            let temp_val =
                data_bus.read16(((self.seg_regs[REG_SS] as u32) << 4).wrapping_add(sp as u32));
            self.regs[REG_SP] = sp.wrapping_add(2);
            return temp_val;
        }
        let val = self.mem_read16(data_bus, REG_SS, sp);
        if !self.faulted {
            self.regs[REG_SP] = sp.wrapping_add(2);
        }
        val
    }

    /// Computes the 16-bit segment-relative effective address offset from ModRM/disp16.
    pub(super) fn calc_ea_offset(&self, rm_val: u8) -> u16 {
        let disp = self.disp_16;
        match self.mode {
            0 => match rm_val {
                0 => self.regs[REG_BX].wrapping_add(self.regs[REG_SI]),
                1 => self.regs[REG_BX].wrapping_add(self.regs[REG_DI]),
                2 => self.regs[REG_BP].wrapping_add(self.regs[REG_SI]),
                3 => self.regs[REG_BP].wrapping_add(self.regs[REG_DI]),
                4 => self.regs[REG_SI],
                5 => self.regs[REG_DI],
                6 => disp,
                7 => self.regs[REG_BX],
                _ => 0,
            },
            1 | 2 => match rm_val {
                0 => self.regs[REG_BX]
                    .wrapping_add(self.regs[REG_SI])
                    .wrapping_add(disp),
                1 => self.regs[REG_BX]
                    .wrapping_add(self.regs[REG_DI])
                    .wrapping_add(disp),
                2 => self.regs[REG_BP]
                    .wrapping_add(self.regs[REG_SI])
                    .wrapping_add(disp),
                3 => self.regs[REG_BP]
                    .wrapping_add(self.regs[REG_DI])
                    .wrapping_add(disp),
                4 => self.regs[REG_SI].wrapping_add(disp),
                5 => self.regs[REG_DI].wrapping_add(disp),
                6 => self.regs[REG_BP].wrapping_add(disp),
                7 => self.regs[REG_BX].wrapping_add(disp),
                _ => 0,
            },
            _ => 0,
        }
    }

    pub(super) fn read_rm_8(&mut self, data_bus: &mut DataBus, rm_val: u8) -> u8 {
        if self.faulted {
            return 0;
        }
        if self.mode < 3 {
            let off = self.calc_ea_offset(rm_val);
            return self.mem_read8(data_bus, self.use_seg_id, off);
        }
        self.reg8(BYTE_REG_TABLE[rm_val as usize] as usize)
    }

    pub(super) fn write_rm_8(&mut self, data_bus: &mut DataBus, rm_val: u8, value: u8) {
        if self.faulted {
            return;
        }
        if self.mode < 3 {
            let off = self.calc_ea_offset(rm_val);
            self.mem_write8(data_bus, self.use_seg_id, off, value);
        } else {
            self.set_reg8(BYTE_REG_TABLE[rm_val as usize] as usize, value);
        }
    }

    pub(super) fn write_rm_16(&mut self, data_bus: &mut DataBus, rm_val: u8, value: u16) {
        if self.faulted {
            return;
        }
        if self.mode < 3 {
            let off = self.calc_ea_offset(rm_val);
            self.mem_write16(data_bus, self.use_seg_id, off, value);
        } else {
            self.regs[rm_val as usize] = value;
        }
    }

    pub(super) fn read_rm_16(&mut self, data_bus: &mut DataBus, rm_val: u8) -> u16 {
        if self.faulted {
            return 0;
        }
        if self.mode < 3 {
            let off = self.calc_ea_offset(rm_val);
            return self.mem_read16(data_bus, self.use_seg_id, off);
        }
        self.regs[rm_val as usize]
    }

    pub(super) fn flag_add8(&mut self, v1: u8, v2: u8) {
        let dst = v1 as u16 + v2 as u16;
        self.flag_szp8(dst as u8);
        self.cf = ((dst & 0xFF00) != 0) as u8;
        self.of = (((dst ^ v1 as u16) & (dst ^ v2 as u16) & 0x80) == 0x80) as u8;
        self.af = (((v1 as u16 ^ v2 as u16 ^ dst) & 0x10) == 0x10) as u8;
    }

    #[inline]
    pub(super) fn flag_szp8(&mut self, value: u8) {
        self.zf = (value == 0) as u8;
        self.sf = ((value & 0x80) != 0) as u8;
        self.pf = PARITY[value as usize];
    }

    pub(super) fn flag_add16(&mut self, v1: u16, v2: u16) {
        let dst = v1 as u32 + v2 as u32;
        self.flag_szp16(dst as u16);
        self.cf = ((dst & 0xFFFF0000) != 0) as u8;
        self.of = (((dst ^ v1 as u32) & (dst ^ v2 as u32) & 0x8000) == 0x8000) as u8;
        self.af = (((v1 as u32 ^ v2 as u32 ^ dst) & 0x10) == 0x10) as u8;
    }

    #[inline]
    pub(super) fn flag_szp16(&mut self, value: u16) {
        self.zf = (value == 0) as u8;
        self.sf = ((value & 0x8000) != 0) as u8;
        self.pf = PARITY[(value & 255) as usize];
    }

    #[inline]
    pub(super) fn modrm_reg_16(&self, reg_id: u8) -> u16 {
        self.regs[reg_id as usize]
    }

    #[inline]
    pub(super) fn modrm_reg_8(&self, reg_id: u8) -> u8 {
        self.reg8(BYTE_REG_TABLE[reg_id as usize] as usize)
    }

    #[inline]
    pub(super) fn sign_ext(value: u8) -> i16 {
        value as i8 as i16
    }

    #[inline]
    pub(super) fn set_modrm_reg_8(&mut self, reg_id: u8, write_val: u16) {
        if self.faulted {
            return;
        }
        self.set_reg8(BYTE_REG_TABLE[reg_id as usize] as usize, write_val as u8);
    }

    #[inline]
    pub(super) fn set_modrm_reg_16(&mut self, reg_id: u8, write_val: u16) {
        if self.faulted {
            return;
        }
        self.regs[reg_id as usize] = write_val;
    }

    #[inline]
    pub(super) fn flag_log8(&mut self, value: u8) {
        self.flag_szp8(value);
        self.cf = 0;
        self.of = 0;
    }

    #[inline]
    pub(super) fn flag_log16(&mut self, value: u16) {
        self.flag_szp16(value);
        self.cf = 0;
        self.of = 0;
    }

    #[inline]
    pub(super) fn flag_adc8(&mut self, v1: u8, v2: u8, v3: u8) {
        let dst: u16 = v1 as u16 + v2 as u16 + v3 as u16;
        self.flag_szp8(dst as u8);
        self.of = (((dst ^ v1 as u16) & (dst ^ v2 as u16) & 0x80) == 0x80) as u8;
        self.cf = ((dst & 0xFF00) != 0) as u8;
        self.af = (((v1 as u16 ^ v2 as u16 ^ dst) & 0x10) == 0x10) as u8;
    }

    #[inline]
    pub(super) fn flag_adc16(&mut self, v1: u16, v2: u16, v3: u16) {
        let dst: u32 = v1 as u32 + v2 as u32 + v3 as u32;
        self.flag_szp16(dst as u16);
        self.of = ((((dst ^ v1 as u32) & (dst ^ v2 as u32)) & 0x8000) == 0x8000) as u8;
        self.cf = ((dst & 0xFFFF0000) != 0) as u8;
        self.af = (((v1 as u32 ^ v2 as u32 ^ dst) & 0x10) == 0x10) as u8;
    }

    pub(super) fn flag_sbb8(&mut self, v1: u8, v2: u8, v3: u8) {
        let sub = v2 as u16 + v3 as u16;
        let dst = (v1 as u16).wrapping_sub(sub);
        self.flag_szp8(dst as u8);
        self.cf = ((dst & 0xFF00) != 0) as u8;
        self.of = (((dst ^ v1 as u16) & (v1 as u16 ^ v2 as u16) & 0x80) != 0) as u8;
        self.af = ((v1 & 0x0F) < (v2 & 0x0F) + v3) as u8;
    }

    pub(super) fn flag_sbb16(&mut self, v1: u16, v2: u16, v3: u16) {
        let sub = v2 as u32 + v3 as u32;
        let dst = (v1 as u32).wrapping_sub(sub);
        self.flag_szp16(dst as u16);
        self.cf = ((dst & 0xFFFF0000) != 0) as u8;
        self.of = (((dst ^ v1 as u32) & (v1 as u32 ^ v2 as u32) & 0x8000) != 0) as u8;
        self.af = ((v1 & 0x0F) < (v2 & 0x0F) + v3) as u8;
    }

    pub(super) fn flag_sub8(&mut self, v1: u8, v2: u8) {
        let dst = (v1 as u16).wrapping_sub(v2 as u16);
        self.flag_szp8(dst as u8);
        self.cf = ((dst & 0xFF00) != 0) as u8;
        self.of = (((dst ^ v1 as u16) & (v1 as u16 ^ v2 as u16) & 0x80) == 0x80) as u8;
        self.af = (((v1 as u16 ^ v2 as u16 ^ dst) & 0x10) == 0x10) as u8;
    }

    pub(super) fn flag_sub16(&mut self, v1: u16, v2: u16) {
        let dst = (v1 as u32).wrapping_sub(v2 as u32);
        self.flag_szp16(dst as u16);
        self.cf = ((dst & 0xFFFF0000) != 0) as u8;
        self.of = (((dst ^ v1 as u32) & (v1 as u32 ^ v2 as u32) & 0x8000) == 0x8000) as u8;
        self.af = (((v1 as u32 ^ v2 as u32 ^ dst) & 0x10) == 0x10) as u8;
    }

    pub(super) fn op_group2_16(&mut self, val: u16, count: u8) -> u16 {
        if count == 0 {
            return val;
        }
        let mut s: u32 = val as u32;
        let mut old_cf: u32;
        let mut msb: u32;

        match self.reg {
            0 => {
                for _ in 0..count {
                    self.cf = ((s & 0x8000) != 0) as u8;
                    s = ((s << 1) | (self.cf as u32)) & 0xFFFF;
                }
                if count == 1 {
                    self.of = (self.cf as u32 ^ ((s >> 15) & 1)) as u8;
                }
            }
            1 => {
                for _ in 0..count {
                    self.cf = (s & 1) as u8;
                    s = (s >> 1) | ((self.cf as u32) << 15);
                }
                if count == 1 {
                    self.of = (((s >> 15) ^ ((s >> 14) & 1)) & 1) as u8;
                }
            }
            2 => {
                for _ in 0..count {
                    old_cf = self.cf as u32;
                    self.cf = ((s & 0x8000) != 0) as u8;
                    s = ((s << 1) | old_cf) & 0xFFFF;
                }
                if count == 1 {
                    self.of = (self.cf as u32 ^ ((s >> 15) & 1)) as u8;
                }
            }
            3 => {
                for _ in 0..count {
                    old_cf = self.cf as u32;
                    self.cf = (s & 1) as u8;
                    s = (s >> 1) | (old_cf << 15);
                }
                if count == 1 {
                    self.of = (((s >> 15) ^ ((s >> 14) & 1)) & 1) as u8;
                }
            }
            4 | 6 => {
                for _ in 0..count {
                    self.cf = ((s & 0x8000) != 0) as u8;
                    s = (s << 1) & 0xFFFF;
                }
                if count == 1 {
                    self.of = (self.cf as u32 != ((s >> 15) & 1)) as u8;
                }
                self.flag_szp16(s as u16);
            }
            5 => {
                if count == 1 {
                    self.of = ((s & 0x8000) != 0) as u8;
                }
                for _ in 0..count {
                    self.cf = (s & 1) as u8;
                    s >>= 1;
                }
                self.flag_szp16(s as u16);
            }
            7 => {
                for _ in 0..count {
                    msb = s & 0x8000;
                    self.cf = (s & 1) as u8;
                    s = (s >> 1) | msb;
                }
                if count == 1 {
                    self.of = 0;
                }
                self.flag_szp16(s as u16);
            }
            _ => {}
        }
        (s & 0xFFFF) as u16
    }

    pub(super) fn op_group2_8(&mut self, val: u8, count: u8) -> u8 {
        if count == 0 {
            return val;
        }
        let mut s: u16 = val as u16;
        let mut old_cf: u16;
        let mut msb: u16;

        match self.reg {
            0 => {
                for _ in 0..count {
                    self.cf = ((s & 0x80) != 0) as u8;
                    s = ((s << 1) | (self.cf as u16)) & 0xFF;
                }
                if count == 1 {
                    self.of = (self.cf as u16 ^ ((s >> 7) & 1)) as u8;
                }
            }
            1 => {
                for _ in 0..count {
                    self.cf = (s & 1) as u8;
                    s = (s >> 1) | ((self.cf as u16) << 7);
                }
                if count == 1 {
                    self.of = (((s >> 7) ^ ((s >> 6) & 1)) & 1) as u8;
                }
            }
            2 => {
                for _ in 0..count {
                    old_cf = self.cf as u16;
                    self.cf = ((s & 0x80) != 0) as u8;
                    s = ((s << 1) | old_cf) & 0xFF;
                }
                if count == 1 {
                    self.of = (self.cf as u16 ^ ((s >> 7) & 1)) as u8;
                }
            }
            3 => {
                for _ in 0..count {
                    old_cf = self.cf as u16;
                    self.cf = (s & 1) as u8;
                    s = (s >> 1) | (old_cf << 7);
                }
                if count == 1 {
                    self.of = (((s >> 7) ^ ((s >> 6) & 1)) & 1) as u8;
                }
            }
            4 | 6 => {
                for _ in 0..count {
                    self.cf = ((s & 0x80) != 0) as u8;
                    s = (s << 1) & 0xFF;
                }
                if count == 1 {
                    self.of = (self.cf as u16 != ((s >> 7) & 1)) as u8;
                }
                self.flag_szp8(s as u8);
            }
            5 => {
                if count == 1 {
                    self.of = ((s & 0x80) != 0) as u8;
                }
                for _ in 0..count {
                    self.cf = (s & 1) as u8;
                    s >>= 1;
                }
                self.flag_szp8(s as u8);
            }
            7 => {
                for _ in 0..count {
                    msb = s & 0x80;
                    self.cf = (s & 1) as u8;
                    s = (s >> 1) | msb;
                }
                if count == 1 {
                    self.of = 0;
                }
                self.flag_szp8(s as u8);
            }
            _ => {}
        }

        (s & 0xFF) as u8
    }

    #[inline]
    fn raise_divide_error(&mut self, data_bus: &mut DataBus) {
        if self.is_i286() {
            // Intel 80286: #DE (INT 0) is a fault pushing `first_ip`.
            self.raise_fault(data_bus, CpuFault::de());
        } else {
            // NEC V30: pushes next IP.
            self.int_call(data_bus, 0);
        }
    }

    pub(super) fn op_idiv_8(&mut self, data_bus: &mut DataBus, val_div: u16, divisor: u8) {
        if divisor == 0 {
            self.raise_divide_error(data_bus);
            return;
        }
        let dividend = val_div as i16 as i32;
        let divisor = divisor as i8 as i32;
        let quotient = dividend / divisor;
        let remainder = dividend % divisor;
        if !(-128..=127).contains(&quotient) {
            self.raise_divide_error(data_bus);
            return;
        }
        self.set_reg8(REG_AH, (remainder as i8) as u8);
        self.set_reg8(REG_AL, (quotient as i8) as u8);
    }

    pub(super) fn op_div_8(&mut self, data_bus: &mut DataBus, val_div: u16, divisor: u8) {
        if divisor == 0 {
            self.raise_divide_error(data_bus);
            return;
        }
        if (val_div / divisor as u16) > 0xFF {
            self.raise_divide_error(data_bus);
            return;
        }
        self.set_reg8(REG_AH, (val_div % divisor as u16) as u8);
        self.set_reg8(REG_AL, (val_div / divisor as u16) as u8);
    }

    pub(super) fn op_idiv_16(&mut self, data_bus: &mut DataBus, val_div: u32, divisor: u16) {
        if divisor == 0 {
            self.raise_divide_error(data_bus);
            return;
        }
        let dividend = val_div as i32;
        let divisor = divisor as i16 as i32;
        if dividend == i32::MIN && divisor == -1 {
            self.raise_divide_error(data_bus);
            return;
        }
        let quotient = dividend / divisor;
        if !(-32768..=32767).contains(&quotient) {
            self.raise_divide_error(data_bus);
            return;
        }
        self.regs[REG_AX] = (quotient & 0xFFFF) as u16;
        self.regs[REG_DX] = (dividend % divisor) as u16;
    }

    pub(super) fn op_div_16(&mut self, data_bus: &mut DataBus, val_div: u32, divisor: u16) {
        if divisor == 0 {
            self.raise_divide_error(data_bus);
            return;
        }
        if (val_div / divisor as u32) > 0xFFFF {
            self.raise_divide_error(data_bus);
            return;
        }
        self.regs[REG_DX] = (val_div % divisor as u32) as u16;
        self.regs[REG_AX] = (val_div / divisor as u32) as u16;
    }

    pub(super) fn parse_flags_word(&mut self, y: u16) {
        if self.is_protected_mode() {
            let cpl = self.cpl;
            let iopl = self.iopl;
            self.parse_flags_word_pm(y, cpl, iopl);
            return;
        }
        self.cf = (y & 1) as u8;
        self.pf = ((y >> 2) & 1) as u8;
        self.af = ((y >> 4) & 1) as u8;
        self.zf = ((y >> 6) & 1) as u8;
        self.sf = ((y >> 7) & 1) as u8;
        self.tf = ((y >> 8) & 1) as u8;
        self.ifl = ((y >> 9) & 1) as u8;
        self.df = ((y >> 10) & 1) as u8;
        self.of = ((y >> 11) & 1) as u8;
        self.iopl = 0;
        self.nt = 0;
        self.md = 1;
    }

    /// Protected Mode FLAGS update obeying `CPL`/`IOPL` privilege rules.
    pub(super) fn parse_flags_word_pm(&mut self, y: u16, old_cpl: u8, old_iopl: u8) {
        self.cf = (y & 1) as u8;
        self.pf = ((y >> 2) & 1) as u8;
        self.af = ((y >> 4) & 1) as u8;
        self.zf = ((y >> 6) & 1) as u8;
        self.sf = ((y >> 7) & 1) as u8;
        self.tf = ((y >> 8) & 1) as u8;
        if old_cpl <= old_iopl {
            self.ifl = ((y >> 9) & 1) as u8;
        }
        self.df = ((y >> 10) & 1) as u8;
        self.of = ((y >> 11) & 1) as u8;
        if old_cpl == 0 {
            self.iopl = ((y >> 12) & 3) as u8;
        }
        self.nt = ((y >> 14) & 1) as u8;
    }

    #[inline]
    pub(super) fn seg_reg(&self, reg_id: u8) -> u16 {
        self.seg_regs[reg_id as usize]
    }

    #[inline]
    pub(super) fn alu_add8(&mut self, a: u8, b: u8) -> u8 {
        self.flag_add8(a, b);
        a.wrapping_add(b)
    }
    #[inline]
    pub(super) fn alu_add16(&mut self, a: u16, b: u16) -> u16 {
        self.flag_add16(a, b);
        a.wrapping_add(b)
    }
    #[inline]
    pub(super) fn alu_or8(&mut self, a: u8, b: u8) -> u8 {
        let r = a | b;
        self.flag_log8(r);
        r
    }
    #[inline]
    pub(super) fn alu_or16(&mut self, a: u16, b: u16) -> u16 {
        let r = a | b;
        self.flag_log16(r);
        r
    }
    #[inline]
    pub(super) fn alu_adc8(&mut self, a: u8, b: u8) -> u8 {
        let c = self.cf;
        self.flag_adc8(a, b, c);
        a.wrapping_add(b).wrapping_add(c)
    }
    #[inline]
    pub(super) fn alu_adc16(&mut self, a: u16, b: u16) -> u16 {
        let c = self.cf as u16;
        self.flag_adc16(a, b, c);
        a.wrapping_add(b).wrapping_add(c)
    }
    #[inline]
    pub(super) fn alu_sbb8(&mut self, a: u8, b: u8) -> u8 {
        let c = self.cf;
        self.flag_sbb8(a, b, c);
        a.wrapping_sub(b.wrapping_add(c))
    }
    #[inline]
    pub(super) fn alu_sbb16(&mut self, a: u16, b: u16) -> u16 {
        let c = self.cf as u16;
        self.flag_sbb16(a, b, c);
        a.wrapping_sub(b.wrapping_add(c))
    }
    #[inline]
    pub(super) fn alu_and8(&mut self, a: u8, b: u8) -> u8 {
        let r = a & b;
        self.flag_log8(r);
        r
    }
    #[inline]
    pub(super) fn alu_and16(&mut self, a: u16, b: u16) -> u16 {
        let r = a & b;
        self.flag_log16(r);
        r
    }
    #[inline]
    pub(super) fn alu_sub8(&mut self, a: u8, b: u8) -> u8 {
        self.flag_sub8(a, b);
        a.wrapping_sub(b)
    }
    #[inline]
    pub(super) fn alu_sub16(&mut self, a: u16, b: u16) -> u16 {
        self.flag_sub16(a, b);
        a.wrapping_sub(b)
    }
    #[inline]
    pub(super) fn alu_xor8(&mut self, a: u8, b: u8) -> u8 {
        let r = a ^ b;
        self.flag_log8(r);
        r
    }
    #[inline]
    pub(super) fn alu_xor16(&mut self, a: u16, b: u16) -> u16 {
        let r = a ^ b;
        self.flag_log16(r);
        r
    }

    #[inline]
    pub(crate) fn inc_reg16(&mut self, reg: usize) {
        let old_cf = self.cf;
        let res = self.alu_add16(self.regs[reg], 1);
        self.cf = old_cf;
        self.regs[reg] = res;
        self.add_cycles_type(TimingType::IncdecR16);
    }

    #[inline]
    pub(crate) fn dec_reg16(&mut self, reg: usize) {
        let old_cf = self.cf;
        let res = self.alu_sub16(self.regs[reg], 1);
        self.cf = old_cf;
        self.regs[reg] = res;
        self.add_cycles_type(TimingType::IncdecR16);
    }

    #[inline]
    pub(crate) fn push_reg16(&mut self, databus: &mut DataBus, reg: usize) {
        let val = if reg == REG_SP && !self.is_i286() {
            // 8086/V30: PUSH SP pushes the decremented SP value (SP - 2)
            self.regs[REG_SP].wrapping_sub(2)
        } else {
            // 80286+: PUSH SP pushes the original SP value before decrementing
            self.regs[reg]
        };
        self.push(databus, val);
        self.add_cycles_type(TimingType::PushR16);
    }

    #[inline]
    pub(crate) fn pop_reg16(&mut self, databus: &mut DataBus, reg: usize) {
        let val = self.pop(databus);
        if !self.faulted {
            self.regs[reg] = val;
        }
        self.add_cycles_type(TimingType::PopR16);
    }

    #[inline]
    pub(crate) fn xchg_ax_reg16(&mut self, reg: usize) {
        self.regs.swap(REG_AX, reg);
        self.add_cycles_type(TimingType::XchgAr16);
    }

    #[inline]
    pub(crate) fn mov_reg8_imm(&mut self, databus: &mut DataBus, reg: usize) {
        let imm = self.fetch_code_u8(databus);
        if !self.faulted {
            self.set_reg8(reg, imm);
        }
        self.add_cycles_type(TimingType::MovRi8);
    }

    #[inline]
    pub(crate) fn mov_reg16_imm(&mut self, databus: &mut DataBus, reg: usize) {
        let imm = self.fetch_code_u16(databus);
        if !self.faulted {
            self.regs[reg] = imm;
        }
        self.add_cycles_type(TimingType::MovRi16);
    }

    #[inline]
    pub(super) fn alu_rm8_r8(&mut self, databus: &mut DataBus, op: fn(&mut Self, u8, u8) -> u8) {
        self.mod_reg_rm(databus);
        let lhs = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        let rhs = self.modrm_reg_8(self.reg);
        let res = op(self, lhs, rhs);
        self.write_rm_8(databus, self.rm, res);
        self.add_cycles_type_m(TimingType::AluRr8, TimingType::AluMr8);
    }

    #[inline]
    pub(super) fn alu_rm16_r16(
        &mut self,
        databus: &mut DataBus,
        op: fn(&mut Self, u16, u16) -> u16,
    ) {
        self.mod_reg_rm(databus);
        let lhs = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        let rhs = self.modrm_reg_16(self.reg);
        let res = op(self, lhs, rhs);
        self.write_rm_16(databus, self.rm, res);
        self.add_cycles_type_m(TimingType::AluRr16, TimingType::AluMr16);
    }

    #[inline]
    pub(super) fn alu_r8_rm8(&mut self, databus: &mut DataBus, op: fn(&mut Self, u8, u8) -> u8) {
        self.mod_reg_rm(databus);
        let rhs = self.read_rm_8(databus, self.rm);
        if self.faulted {
            return;
        }
        let lhs = self.modrm_reg_8(self.reg);
        let res = op(self, lhs, rhs);
        self.set_modrm_reg_8(self.reg, res as u16);
        self.add_cycles_type_m(TimingType::AluRr8, TimingType::AluRm8);
    }

    #[inline]
    pub(super) fn alu_r16_rm16(
        &mut self,
        databus: &mut DataBus,
        op: fn(&mut Self, u16, u16) -> u16,
    ) {
        self.mod_reg_rm(databus);
        let rhs = self.read_rm_16(databus, self.rm);
        if self.faulted {
            return;
        }
        let lhs = self.modrm_reg_16(self.reg);
        let res = op(self, lhs, rhs);
        self.set_modrm_reg_16(self.reg, res);
        self.add_cycles_type_m(TimingType::AluRr16, TimingType::AluRm16);
    }

    #[inline]
    pub(super) fn alu_al_imm8(&mut self, databus: &mut DataBus, op: fn(&mut Self, u8, u8) -> u8) {
        let rhs = self.fetch_code_u8(databus);
        if self.faulted {
            return;
        }
        let lhs = self.reg8(REG_AL);
        let res = op(self, lhs, rhs);
        self.set_reg8(REG_AL, res);
        self.add_cycles_type(TimingType::AluRi8);
    }

    #[inline]
    pub(super) fn alu_ax_imm16(
        &mut self,
        databus: &mut DataBus,
        op: fn(&mut Self, u16, u16) -> u16,
    ) {
        let rhs = self.fetch_code_u16(databus);
        if self.faulted {
            return;
        }
        let lhs = self.regs[REG_AX];
        let res = op(self, lhs, rhs);
        self.regs[REG_AX] = res;
        self.add_cycles_type(TimingType::AluRi16);
    }

    #[inline]
    pub(super) fn add_rep_zero_cycles(&mut self, rep_base: TimingType) {
        let rem = self
            .cycle_cost(rep_base)
            .saturating_sub(self.cycle_cost(TimingType::Override));
        self.add_cycles(rem);
    }

    #[inline]
    pub(super) fn add_string_cycles(&mut self, single: TimingType, rep_count: TimingType) {
        if self.rep_type != REP_NONE {
            let per_iter = self
                .cycle_cost(rep_count)
                .saturating_sub(self.cycle_cost(TimingType::Override));
            self.add_cycles(per_iter.max(1));
        } else {
            self.add_cycles_type(single);
        }
    }

    #[inline]
    pub(super) fn finish_rep_step(&mut self, check_zf: bool) {
        if self.faulted || self.rep_type == REP_NONE {
            return;
        }
        self.regs[REG_CX] = self.regs[REG_CX].wrapping_sub(1);
        if self.regs[REG_CX] == 0 {
            return;
        }
        match self.rep_type {
            REP_E => {
                if check_zf && self.zf == 0 {
                    return;
                }
            }
            REP_NE => {
                if check_zf && self.zf != 0 {
                    return;
                }
            }
            REP_NC => {
                if self.cf != 0 {
                    return;
                }
            }
            REP_C => {
                if self.cf == 0 {
                    return;
                }
            }
            _ => return,
        }
        // Keep the 6-byte prefetch queue intact across REP iterations on both NEC V30
        // and Intel 80286; Machine::fetch_next_opcode resumes directly via RepResumeState
        // without re-fetching prefix/opcode bytes from the queue.
        // Also rewind `self.ip = self.first_ip` (without flushing prefetch) so that
        // architectural IP between iterations points at the first prefix byte.
        self.rep_resume = Some(RepResumeState {
            opcode: self.current_opcode,
            rep_type: self.rep_type,
            seg_override: self.seg_override,
            use_seg_id: self.use_seg_id,
            first_ip: self.first_ip,
            next_ip: self.ip,
        });
        self.ip = self.first_ip;
    }
}
